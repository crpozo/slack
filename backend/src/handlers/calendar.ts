import {
  ConditionalCheckFailedException,
  TransactionCanceledException,
} from "@aws-sdk/client-dynamodb";
import {
  DeleteCommand,
  PutCommand,
  TransactWriteCommand,
  UpdateCommand,
} from "@aws-sdk/lib-dynamodb";
import {
  allDaySpan,
  CancelOccurrenceSchema,
  cancelledCard,
  canSeeEvent,
  cardRefsOf,
  countVacationDays,
  CreateEventSchema,
  dateInZone,
  datesOverlap,
  describeEventWhen,
  describeRecurrence,
  isCalendarEventId,
  isDirectVacation,
  isSeriesDate,
  ListEventsQuerySchema,
  remainingDays,
  UpdateBalanceSchema,
  UpdateEventSchema,
  VacationDecisionSchema,
  vacationOwner,
  YearSchema,
  yearOf,
  type CalendarEvent,
  dmMembers,
  meetingCardOf,
  meetingCardText,
  meetingStartDate,
  MAX_RECURRENCE_EXCEPTIONS,
  newMessageSk,
  type CalendarPushEvent,
  type HolidayEvent,
  type MeetingEvent,
  type Message,
  type UpdateEventPatch,
  type VacationBalance,
  type VacationEvent,
} from "@mindfultech/shared";
import { ulid } from "ulid";
import { activeUserIds, deliver, listConnections, type LiveConnection } from "../lib/broadcast";
import {
  balancesOfYear,
  ensureBalance,
  eventAudience,
  eventsBetween,
  getBalance,
  getEvent,
  holidayDatesBetween,
  toBalance,
  toItem,
  vacationsOf,
} from "../lib/calendar";
import { channelAudience, getAccessibleChannel } from "../lib/channels";
import { adminUserIds } from "../lib/cognito";
import { ddb, tables } from "../lib/ddb";
import {
  forbidden,
  HttpError,
  httpHandler,
  json,
  notFound,
  parseBody,
  pathParam,
  type HttpCaller,
  type HttpEvent,
  type HttpResult,
} from "../lib/http";
import { errorFields, log } from "../lib/logger";
import {
  announceCards,
  announcePosted,
  plannedCards,
  postCards,
  reconcileCards,
  rewriteCards,
  saveWithCards,
} from "../lib/meetingCards";
import { findSentMessage } from "../lib/messages";
import { displayNameOf } from "../lib/notify";
import { sendPush } from "../lib/push";
import { guestsAmong, unknownUsers } from "../lib/users";

/**
 * Company calendar HTTP API: meetings, vacation requests and national
 * holidays in the `events` table, the yearly vacation allowance in the
 * `vacation-balances` ledger (one row per person and year).
 *
 * The ledger is the authority on the 15 days: a request reserves its days
 * (`pending`) in the same transaction that writes the event, on the condition
 * that the row still holds the numbers the days were checked against
 * (DynamoDB conditions can't add), so two requests can't both squeeze in; approving moves them to `used`, rejecting or cancelling gives
 * them back. Days registered directly (already agreed outside the app) go
 * to `used` at once, on the same condition. Every write is pushed over the chat WebSocket (`calendar.*`) to
 * whoever may see the event, like the Task Manager's `board.*` pushes.
 */

const CALENDAR_PATH = "/app/calendar";

// --- Helpers ---------------------------------------------------------------------

const isAdmin = (caller: HttpCaller) => caller.role === "admin";

function requireMember(caller: HttpCaller): void {
  if (caller.role === "guest") throw forbidden("Guests don't have a calendar");
}

function requireAdmin(caller: HttpCaller, what: string): void {
  if (!isAdmin(caller)) throw forbidden(`Only an admin can ${what}`);
}

/** The event if it exists and `caller` may see it; a 404 otherwise. */
async function visibleEvent(eventId: string, caller: HttpCaller): Promise<CalendarEvent> {
  const event = isCalendarEventId(eventId) ? await getEvent(eventId) : null;
  if (!event || !canSeeEvent(event, caller)) throw notFound("Event not found");
  return event;
}

/**
 * Pushes `push` to every live connection allowed to see `event`. The write
 * already succeeded: a failed push is logged, never a failed request.
 */
async function notify(event: CalendarEvent, push: CalendarPushEvent): Promise<LiveConnection[]> {
  try {
    const connections = await listConnections();
    await deliver(connections.filter(eventAudience(event)), () => push);
    return connections;
  } catch (err) {
    log.error("calendar broadcast failed", { eventId: event.eventId, ...errorFields(err) });
    return [];
  }
}

/** Web Push to `userIds` who aren't in front of the app; best effort. */
async function pushOffline(
  userIds: string[],
  connections: LiveConnection[],
  payload: { title: string; body: string; tag: string },
): Promise<void> {
  try {
    const active = activeUserIds(connections);
    const offline = [...new Set(userIds)].filter((id) => !active.has(id));
    if (offline.length === 0) return;
    const sent = await sendPush(offline, { ...payload, url: CALENDAR_PATH, sound: "default" });
    log.info("calendar push sent", { tag: payload.tag, recipients: offline.length, sent });
  } catch (err) {
    log.error("calendar push failed", { tag: payload.tag, ...errorFields(err) });
  }
}

/** Members among `userIds` other than the caller; they must exist and not be guests. */
async function checkParticipants(userIds: string[], caller: HttpCaller): Promise<string[]> {
  const others = [...new Set(userIds)].filter((id) => id !== caller.userId);
  if (others.length === 0) return [];
  const missing = await unknownUsers(others);
  if (missing.length > 0) throw new HttpError(400, `Unknown users: ${missing.join(", ")}`);
  const guests = await guestsAmong(others);
  if (guests.length > 0) throw new HttpError(400, "Guests can't be invited to meetings");
  return others;
}

/** `[startAt, endAt)` and the dates of a meeting from its (validated) input. */
function meetingSpan(input: {
  allDay: boolean;
  startAt?: number;
  endAt?: number;
  startDate?: string;
  endDate?: string;
}): Pick<MeetingEvent, "allDay" | "startAt" | "endAt" | "startDate" | "endDate"> {
  if (input.allDay) {
    const { startDate, endDate } = input as { startDate: string; endDate: string };
    return { allDay: true, ...allDaySpan(startDate, endDate), startDate, endDate };
  }
  return { allDay: false, startAt: input.startAt!, endAt: input.endAt! };
}

const isTransactionFailure = (err: unknown) => err instanceof TransactionCanceledException;

/**
 * The ledger row is as it was read: DynamoDB conditions compare, they can't
 * do `used + pending + days <= allowance`, so the sum is checked in code and
 * the write is conditional on the numbers it was checked against.
 */
const LEDGER_UNCHANGED = "used = :used AND pending = :pending AND allowance = :allowance";
/** Tries before giving up on a ledger row that keeps changing underneath. */
const LEDGER_ATTEMPTS = 3;

/** When a meeting is, for an invitation push: a series says how it repeats. */
function whenOf(meeting: MeetingEvent): string {
  const when = describeEventWhen(meeting);
  if (!meeting.recurrence) return when;
  return `${describeRecurrence(meeting.recurrence, meetingStartDate(meeting))} · from ${when}`;
}

// --- Listing ----------------------------------------------------------------------

async function listEvents(event: HttpEvent, caller: HttpCaller): Promise<HttpResult> {
  requireMember(caller);
  const parsed = ListEventsQuerySchema.safeParse(event.queryStringParameters ?? {});
  if (!parsed.success) {
    throw new HttpError(400, parsed.error.issues[0]?.message ?? "Invalid range");
  }
  const events = (await eventsBetween(parsed.data.from, parsed.data.to)).filter((e) =>
    canSeeEvent(e, caller),
  );
  return json(200, { events });
}

// --- Creating ----------------------------------------------------------------------

async function createEvent(event: HttpEvent, caller: HttpCaller): Promise<HttpResult> {
  requireMember(caller);
  const input = parseBody(CreateEventSchema, event);
  switch (input.type) {
    case "meeting":
      return createMeeting(input, caller);
    case "holiday":
      return createHoliday(input, caller);
    case "vacation":
      return createVacation(input, caller);
  }
}

async function createMeeting(
  input: Extract<ReturnType<typeof CreateEventSchema.parse>, { type: "meeting" }>,
  caller: HttpCaller,
): Promise<HttpResult> {
  if (input.channelId !== undefined) {
    return createLinkedMeeting({ ...input, channelId: input.channelId }, caller);
  }
  const invited = await checkParticipants(input.participants, caller);
  const now = Date.now();
  const meeting: MeetingEvent = {
    eventId: `ev_${ulid()}`,
    type: "meeting",
    title: input.title,
    description: input.description,
    ...meetingSpan(input),
    participants: [caller.userId, ...invited].sort((a, b) => a.localeCompare(b)),
    createdBy: caller.userId,
    createdAt: now,
    updatedAt: now,
    ...(input.recurrence && { recurrence: input.recurrence }),
  };
  // Phase 34: a card in each invitee's DM with the organizer; the event lists them first.
  const refs = plannedCards(meeting, now);
  if (refs.length > 0) meeting.cards = refs;
  await putNew(meeting);
  log.info("meeting created", {
    eventId: meeting.eventId,
    userId: caller.userId,
    series: !!meeting.recurrence,
  });
  const posted = await postCards(meeting, refs, caller);
  const connections = await notify(meeting, {
    type: "calendar.event_created",
    event: meeting,
    by: caller.userId,
  });
  await announcePosted(posted, connections);
  if (invited.length > 0) {
    const organizer = await displayNameOf(caller.userId, caller.email);
    await pushOffline(invited, connections, {
      title: `${organizer} invited you to “${meeting.title}”`,
      body: whenOf(meeting),
      tag: meeting.eventId,
    });
  }
  return json(201, { event: meeting });
}

/**
 * A meeting scheduled into a conversation, its card posted there. The event
 * and the message are written in one transaction, so the calendar and the
 * chat never disagree; the pushes afterwards are best effort, as everywhere
 * (a reload shows both).
 * - A direct message: its participants are the DM's two people (from the
 *   channel id, never the body).
 * - A channel (Phase 36): any channel the organizer may post in; the
 *   invitees are the body's, and get no DM cards (the channel's card is the
 *   one everyone joins from: its Join opens the channel's call).
 */
async function createLinkedMeeting(
  input: Extract<ReturnType<typeof CreateEventSchema.parse>, { type: "meeting" }> & {
    channelId: string;
  },
  caller: HttpCaller,
): Promise<HttpResult> {
  const { channelId } = input;
  const members = dmMembers(channelId);
  const channel = await getAccessibleChannel(channelId, caller);
  if (!channel || (members ? channel.type !== "dm" : channel.type === "dm")) {
    throw notFound("Conversation not found");
  }
  // Who it's for (besides the organizer): the DM's other person, or the invitees.
  const peers = members
    ? [...new Set(members)].filter((id) => id !== caller.userId)
    : await checkParticipants(input.participants, caller);
  if (members && (await guestsAmong(peers)).length > 0) {
    throw new HttpError(400, "Guests can't be invited to meetings");
  }

  // A retry of a request that did go through: hand back what it created.
  if (input.clientId) {
    const sent = await findSentMessage(channelId, caller.userId, input.clientId);
    if (sent?.meeting) {
      const event = await getEvent(sent.meeting.eventId);
      log.info("duplicate meeting request ignored", { channelId, eventId: sent.meeting.eventId });
      return json(201, { event, message: sent });
    }
  }

  const now = Date.now();
  const span = meetingSpan(input);
  const participants = [...new Set([caller.userId, ...peers])].sort((a, b) => a.localeCompare(b));
  const messageId = ulid(now);
  const messageSk = newMessageSk(now);
  // The event remembers its card, so an edit of the meeting rewrites the card.
  const meeting: MeetingEvent = {
    eventId: `ev_${ulid()}`,
    type: "meeting",
    title: input.title,
    description: input.description,
    ...span,
    participants,
    createdBy: caller.userId,
    createdAt: now,
    updatedAt: now,
    channelId,
    messageId,
    messageSk,
    ...(input.recurrence && { recurrence: input.recurrence }),
  };
  const card = meetingCardOf(meeting);
  const message: Message = {
    messageId,
    channelId,
    sk: messageSk,
    userId: caller.userId,
    userEmail: caller.email,
    text: meetingCardText(card),
    attachments: [],
    createdAt: now,
    reactions: {},
    kind: "meeting",
    meeting: card,
    ...(input.clientId && { clientId: input.clientId }),
  };
  await ddb.send(
    new TransactWriteCommand({
      TransactItems: [
        {
          Put: {
            TableName: tables.events,
            Item: toItem(meeting),
            ConditionExpression: "attribute_not_exists(eventId)",
          },
        },
        {
          Put: {
            TableName: tables.messages,
            Item: message,
            ConditionExpression: "attribute_not_exists(sk)",
          },
        },
      ],
    }),
  );
  log.info(members ? "meeting scheduled from DM" : "meeting scheduled in a channel", {
    eventId: meeting.eventId,
    channelId,
    userId: caller.userId,
  });

  // The calendar push to the participants, the chat push to the conversation.
  let connections: LiveConnection[] = [];
  try {
    connections = await listConnections();
    const inAudience = channelAudience(channel);
    const sees = eventAudience(meeting);
    await deliver(
      connections.filter((c) => sees(c) || inAudience(c)),
      (c) =>
        sees(c) ? { type: "calendar.event_created", event: meeting, by: caller.userId } : null,
    );
    await deliver(connections, (c) =>
      inAudience(c) ? { type: "message.new", message, clientId: input.clientId ?? "" } : null,
    );
  } catch (err) {
    log.error("calendar broadcast failed", { eventId: meeting.eventId, ...errorFields(err) });
  }
  if (peers.length > 0) {
    const organizer = await displayNameOf(caller.userId, caller.email);
    await pushOffline(peers, connections, {
      title: `${organizer} invited you to “${meeting.title}”`,
      body: whenOf(meeting),
      tag: meeting.eventId,
    });
  }
  return json(201, { event: meeting, message });
}

async function createHoliday(
  input: Extract<ReturnType<typeof CreateEventSchema.parse>, { type: "holiday" }>,
  caller: HttpCaller,
): Promise<HttpResult> {
  requireAdmin(caller, "add national holidays");
  const endDate = input.endDate ?? input.startDate;
  const now = Date.now();
  const holiday: HolidayEvent = {
    eventId: `ev_${ulid()}`,
    type: "holiday",
    title: input.title,
    description: input.description,
    allDay: true,
    ...allDaySpan(input.startDate, endDate),
    startDate: input.startDate,
    endDate,
    createdBy: caller.userId,
    createdAt: now,
    updatedAt: now,
  };
  await putNew(holiday);
  log.info("holiday created", { eventId: holiday.eventId, userId: caller.userId });
  await notify(holiday, { type: "calendar.event_created", event: holiday, by: caller.userId });
  return json(201, { event: holiday });
}

/**
 * A vacation request: its cost in days is fixed now (working days, minus the
 * national holidays already on the calendar), reserved in the ledger by the
 * same transaction that writes the event.
 *
 * With `direct`, the days were already agreed outside the app (say, over
 * WhatsApp): the same checks and the same charge, but the event is born
 * approved (`origin: "direct"`), its days go straight to `used`, and it may
 * be in the past. The admins are told, and can still cancel it.
 */
async function createVacation(
  input: Extract<ReturnType<typeof CreateEventSchema.parse>, { type: "vacation" }>,
  caller: HttpCaller,
): Promise<HttpResult> {
  const { startDate, endDate, direct } = input;
  if (!direct && startDate < dateInZone(Date.now())) {
    throw new HttpError(400, "A vacation can't start in the past");
  }
  const days = countVacationDays(startDate, endDate, await holidayDatesBetween(startDate, endDate));
  if (days === 0) throw new HttpError(400, "Those dates have no working days");
  const clash = (await vacationsOf(caller.userId, startDate, endDate)).find((v) =>
    datesOverlap(v, { startDate, endDate }),
  );
  if (clash) {
    throw new HttpError(
      400,
      isDirectVacation(clash)
        ? "You already have vacation registered on those dates"
        : `You already have a ${clash.status} request on those dates`,
    );
  }

  const year = yearOf(startDate);
  await ensureBalance(caller.userId, year);
  const now = Date.now();
  const vacation: VacationEvent = {
    eventId: `ev_${ulid()}`,
    type: "vacation",
    title: "Vacation",
    description: "",
    allDay: true,
    ...allDaySpan(startDate, endDate),
    startDate,
    endDate,
    participants: [caller.userId],
    status: direct ? "approved" : "pending",
    days,
    note: input.note,
    ...(direct && { origin: "direct" as const }),
    createdBy: caller.userId,
    createdAt: now,
    updatedAt: now,
  };
  // A request reserves its days; registered days are taken already.
  const field = direct ? "used" : "pending";
  // The days must fit what the ledger says now, and the write only goes through
  // if the ledger still says so: a request that slipped in between means a retry.
  for (let attempt = 1; ; attempt++) {
    const balance = await getBalance(caller.userId, year);
    const left = remainingDays(balance);
    if (days > left) {
      throw new HttpError(
        400,
        `Those dates need ${days} working ${days === 1 ? "day" : "days"} but you have ${left} left in ${year}`,
      );
    }
    try {
      await ddb.send(
        new TransactWriteCommand({
          TransactItems: [
            {
              Put: {
                TableName: tables.events,
                Item: toItem(vacation),
                ConditionExpression: "attribute_not_exists(eventId)",
              },
            },
            {
              Update: {
                TableName: tables.vacationBalances,
                Key: { userId: caller.userId, year },
                UpdateExpression: `SET ${field} = ${field} + :days, updatedAt = :now`,
                ConditionExpression: LEDGER_UNCHANGED,
                ExpressionAttributeValues: {
                  ":days": days,
                  ":now": now,
                  ":used": balance.used,
                  ":pending": balance.pending,
                  ":allowance": balance.allowance,
                },
              },
            },
          ],
        }),
      );
      break;
    } catch (err) {
      if (!isTransactionFailure(err)) throw err;
      if (attempt >= LEDGER_ATTEMPTS) {
        throw new HttpError(409, "Your balance changed meanwhile; try again");
      }
    }
  }
  log.info(direct ? "vacation registered directly" : "vacation requested", {
    eventId: vacation.eventId,
    userId: caller.userId,
    days,
    year,
  });
  const connections = await notify(vacation, {
    type: "calendar.event_created",
    event: vacation,
    by: caller.userId,
  });
  const admins = (await adminUserIds()).filter((id) => id !== caller.userId);
  if (admins.length > 0) {
    const who = await displayNameOf(caller.userId, caller.email);
    await pushOffline(admins, connections, {
      title: direct ? `${who} registered vacation` : `${who} requested vacation`,
      body: `${describeEventWhen(vacation)} · ${days} ${days === 1 ? "day" : "days"}`,
      tag: vacation.eventId,
    });
  }
  return json(201, { event: vacation, balance: await getBalance(caller.userId, year) });
}

async function putNew(event: CalendarEvent): Promise<void> {
  await ddb.send(
    new PutCommand({
      TableName: tables.events,
      Item: toItem(event),
      ConditionExpression: "attribute_not_exists(eventId)",
    }),
  );
}

// --- Editing -----------------------------------------------------------------------

/**
 * Meetings are edited by their organizer, holidays by an admin; a vacation
 * can't be edited (cancel and request again, so the ledger stays simple).
 * The row is rewritten whole: the span fields depend on each other.
 */
async function updateEvent(event: HttpEvent, caller: HttpCaller): Promise<HttpResult> {
  const eventId = pathParam(event, "id");
  const before = await visibleEvent(eventId, caller);
  const patch = parseBody(UpdateEventSchema, event);
  const now = Date.now();
  let updated: CalendarEvent;
  let plan: ReturnType<typeof reconcileCards> | null = null;
  if (before.type === "meeting") {
    if (before.createdBy !== caller.userId) throw forbidden("Only the organizer can edit it");
    // The cards follow the people: kept, cancelled for whoever was dropped, new for newcomers.
    plan = reconcileCards({ ...(await editedMeeting(before, patch, caller)), updatedAt: now }, now);
    updated = plan.meeting;
  } else if (before.type === "holiday") {
    requireAdmin(caller, "edit national holidays");
    updated = { ...editedHoliday(before, patch), updatedAt: now };
  } else {
    throw new HttpError(400, "A vacation request can't be edited: cancel it and request again");
  }
  // The event and the cards of everyone still invited, in one transaction.
  const rewritten = await saveWithCards(updated, before.updatedAt, plan?.keep ?? []);
  log.info("event updated", { eventId, userId: caller.userId, fields: Object.keys(patch) });
  const posted =
    plan && updated.type === "meeting" ? await postCards(updated, plan.add, caller) : [];
  const dropped =
    plan && before.type === "meeting"
      ? await rewriteCards(plan.drop, cancelledCard(meetingCardOf(before)))
      : [];
  // Whoever may still see it gets the update; anyone dropped from a meeting, a deletion.
  let connections: LiveConnection[] = [];
  try {
    connections = await listConnections();
    const sees = eventAudience(updated);
    const saw = eventAudience(before);
    await deliver(
      connections.filter((c) => saw(c) || sees(c)),
      (c) =>
        sees(c)
          ? { type: "calendar.event_updated", event: updated, by: caller.userId }
          : { type: "calendar.event_deleted", eventId, by: caller.userId },
    );
  } catch (err) {
    log.error("calendar broadcast failed", { eventId, ...errorFields(err) });
  }
  if (updated.type === "meeting" && before.type === "meeting") {
    await announceCards(rewritten, meetingCardOf(updated), connections);
    await announceCards(dropped, cancelledCard(meetingCardOf(before)), connections);
    await announcePosted(posted, connections);
    const newcomers = updated.participants.filter((id) => !before.participants.includes(id));
    if (newcomers.length > 0) {
      const organizer = await displayNameOf(caller.userId, caller.email);
      await pushOffline(newcomers, connections, {
        title: `${organizer} invited you to “${updated.title}”`,
        body: whenOf(updated),
        tag: updated.eventId,
      });
    }
  }
  return json(200, { event: updated });
}

async function editedMeeting(
  before: MeetingEvent,
  patch: UpdateEventPatch,
  caller: HttpCaller,
): Promise<MeetingEvent> {
  const wantsSpan =
    patch.allDay !== undefined ||
    patch.startAt !== undefined ||
    patch.endAt !== undefined ||
    patch.startDate !== undefined ||
    patch.endDate !== undefined;
  // `null` turns a series back into one meeting.
  const recurrence =
    patch.recurrence === undefined ? before.recurrence : (patch.recurrence ?? undefined);
  let span: ReturnType<typeof meetingSpan> = {
    allDay: before.allDay,
    startAt: before.startAt,
    endAt: before.endAt,
    startDate: before.startDate,
    endDate: before.endDate,
  };
  if (wantsSpan || patch.recurrence) {
    // Re-validate the merged span (and rule) with the creation rules (length, order, pair).
    const merged = CreateEventSchema.safeParse({
      type: "meeting",
      title: patch.title ?? before.title,
      allDay: patch.allDay ?? before.allDay,
      startAt: patch.startAt ?? (patch.allDay ? undefined : before.startAt),
      endAt: patch.endAt ?? (patch.allDay ? undefined : before.endAt),
      startDate: patch.startDate ?? before.startDate,
      endDate: patch.endDate ?? before.endDate,
      ...(recurrence && { recurrence }),
    });
    if (!merged.success) {
      throw new HttpError(400, merged.error.issues[0]?.message ?? "Invalid dates");
    }
    span = meetingSpan(merged.data as Parameters<typeof meetingSpan>[0]);
  }
  const participants =
    patch.participants === undefined
      ? before.participants
      : [caller.userId, ...(await checkParticipants(patch.participants, caller))].sort((a, b) =>
          a.localeCompare(b),
        );
  const next: MeetingEvent = {
    ...before,
    title: patch.title ?? before.title,
    description: patch.description ?? before.description,
    allDay: span.allDay,
    startAt: span.startAt,
    endAt: span.endAt,
    participants,
  };
  if (span.allDay) {
    next.startDate = span.startDate;
    next.endDate = span.endDate;
  } else {
    delete next.startDate;
    delete next.endDate;
  }
  if (recurrence) {
    next.recurrence = recurrence;
    // Cancelled dates the new rule (or start) no longer has would cancel nothing.
    const first = meetingStartDate(next);
    const exceptions = (before.exceptions ?? []).filter((d) => isSeriesDate(first, recurrence, d));
    if (exceptions.length > 0) next.exceptions = exceptions;
    else delete next.exceptions;
  } else {
    delete next.recurrence;
    delete next.exceptions;
  }
  return next;
}

function editedHoliday(before: HolidayEvent, patch: UpdateEventPatch): HolidayEvent {
  const startDate = patch.startDate ?? before.startDate;
  const endDate = patch.endDate ?? (patch.startDate && !patch.endDate ? startDate : before.endDate);
  const check = CreateEventSchema.safeParse({
    type: "holiday",
    title: patch.title ?? before.title,
    startDate,
    endDate,
  });
  if (!check.success) throw new HttpError(400, check.error.issues[0]?.message ?? "Invalid dates");
  return {
    ...before,
    title: patch.title ?? before.title,
    description: patch.description ?? before.description,
    ...allDaySpan(startDate, endDate),
    startDate,
    endDate,
  };
}

// --- Deleting / cancelling ---------------------------------------------------------------

async function deleteEvent(event: HttpEvent, caller: HttpCaller): Promise<HttpResult> {
  const eventId = pathParam(event, "id");
  const existing = await visibleEvent(eventId, caller);
  if (event.queryStringParameters?.occurrence !== undefined) {
    return cancelOccurrence(existing, event, caller);
  }
  if (existing.type === "vacation") {
    await cancelVacation(existing, caller);
  } else {
    if (existing.type === "holiday") requireAdmin(caller, "remove national holidays");
    else if (existing.createdBy !== caller.userId && !isAdmin(caller)) {
      throw forbidden("Only the organizer can delete it");
    }
    await ddb.send(new DeleteCommand({ TableName: tables.events, Key: { eventId } }));
  }
  log.info("event deleted", { eventId, type: existing.type, userId: caller.userId });
  const connections = await notify(existing, {
    type: "calendar.event_deleted",
    eventId,
    by: caller.userId,
  });
  // Phase 34: the cards stay in the chat, marked cancelled (a whole series' too).
  if (existing.type === "meeting") {
    const card = cancelledCard(meetingCardOf(existing));
    await announceCards(await rewriteCards(cardRefsOf(existing), card), card, connections);
  }
  return json(204);
}

/**
 * `DELETE /calendar/events/{id}?occurrence=YYYY-MM-DD`: cancels one meeting
 * of a series (its organizer, or an admin); the rest stays. The cards then
 * show the series' next meeting.
 */
async function cancelOccurrence(
  existing: CalendarEvent,
  event: HttpEvent,
  caller: HttpCaller,
): Promise<HttpResult> {
  if (existing.type !== "meeting" || !existing.recurrence) {
    throw new HttpError(400, "Only a repeating meeting has single meetings to cancel");
  }
  if (existing.createdBy !== caller.userId && !isAdmin(caller)) {
    throw forbidden("Only the organizer can cancel it");
  }
  const parsed = CancelOccurrenceSchema.safeParse(event.queryStringParameters);
  if (!parsed.success) throw new HttpError(400, "occurrence must be YYYY-MM-DD");
  const { occurrence } = parsed.data;
  if (!isSeriesDate(meetingStartDate(existing), existing.recurrence, occurrence)) {
    throw new HttpError(400, "The series has no meeting on that date");
  }
  const exceptions = existing.exceptions ?? [];
  if (exceptions.includes(occurrence)) return json(200, { event: existing }); // a retry
  if (exceptions.length >= MAX_RECURRENCE_EXCEPTIONS) {
    throw new HttpError(400, "Too many cancelled meetings: edit the series instead");
  }
  const updated: MeetingEvent = {
    ...existing,
    exceptions: [...exceptions, occurrence].sort((a, b) => a.localeCompare(b)),
    updatedAt: Date.now(),
  };
  const rewritten = await saveWithCards(updated, existing.updatedAt, cardRefsOf(existing));
  log.info("meeting occurrence cancelled", {
    eventId: existing.eventId,
    occurrence,
    userId: caller.userId,
  });
  const connections = await notify(updated, {
    type: "calendar.event_updated",
    event: updated,
    by: caller.userId,
  });
  await announceCards(rewritten, meetingCardOf(updated), connections);
  return json(200, { event: updated });
}

/**
 * The requester cancels a pending request, or days they registered directly
 * (nobody approved those); an admin cancels any. The days go back to the
 * ledger (from `pending` or `used`) in the same transaction.
 */
async function cancelVacation(vacation: VacationEvent, caller: HttpCaller): Promise<void> {
  const owner = vacationOwner(vacation);
  if (!isAdmin(caller)) {
    if (owner !== caller.userId) throw forbidden("Only the requester can cancel it");
    if (vacation.status === "approved" && !isDirectVacation(vacation)) {
      throw forbidden("An approved vacation can only be cancelled by an admin");
    }
  }
  const field = vacation.status === "approved" ? "used" : "pending";
  const release =
    vacation.status === "rejected"
      ? [] // its days were given back when it was rejected
      : [
          {
            Update: {
              TableName: tables.vacationBalances,
              Key: { userId: owner, year: yearOf(vacation.startDate) },
              UpdateExpression: `SET ${field} = ${field} - :days, updatedAt = :now`,
              ConditionExpression: `${field} >= :days`,
              ExpressionAttributeValues: { ":days": vacation.days, ":now": Date.now() },
            },
          },
        ];
  try {
    await ddb.send(
      new TransactWriteCommand({
        TransactItems: [
          {
            Delete: {
              TableName: tables.events,
              Key: { eventId: vacation.eventId },
              ConditionExpression: "#status = :status",
              ExpressionAttributeNames: { "#status": "status" },
              ExpressionAttributeValues: { ":status": vacation.status },
            },
          },
          ...release,
        ],
      }),
    );
  } catch (err) {
    if (!isTransactionFailure(err)) throw err;
    throw new HttpError(409, "The request changed meanwhile; reload and try again");
  }
}

// --- Deciding -------------------------------------------------------------------------

/** An admin approves or rejects a pending request; the ledger moves its days accordingly. */
async function decideVacation(event: HttpEvent, caller: HttpCaller): Promise<HttpResult> {
  requireAdmin(caller, "approve or reject vacations");
  const eventId = pathParam(event, "id");
  const existing = await visibleEvent(eventId, caller);
  if (existing.type !== "vacation") throw new HttpError(400, "Not a vacation request");
  if (existing.status !== "pending") {
    throw new HttpError(409, `This request was already ${existing.status}`);
  }
  const { status, note } = parseBody(VacationDecisionSchema, event);
  const now = Date.now();
  const ledger =
    status === "approved"
      ? "SET pending = pending - :days, used = used + :days, updatedAt = :now"
      : "SET pending = pending - :days, updatedAt = :now";
  try {
    await ddb.send(
      new TransactWriteCommand({
        TransactItems: [
          {
            Update: {
              TableName: tables.events,
              Key: { eventId },
              UpdateExpression:
                "SET #status = :status, decidedBy = :by, decidedAt = :now, decisionNote = :note, updatedAt = :now",
              ConditionExpression: "#status = :pending",
              ExpressionAttributeNames: { "#status": "status" },
              ExpressionAttributeValues: {
                ":status": status,
                ":pending": "pending",
                ":by": caller.userId,
                ":now": now,
                ":note": note,
              },
            },
          },
          {
            Update: {
              TableName: tables.vacationBalances,
              Key: { userId: vacationOwner(existing), year: yearOf(existing.startDate) },
              UpdateExpression: ledger,
              ConditionExpression: "pending >= :days",
              ExpressionAttributeValues: { ":days": existing.days, ":now": now },
            },
          },
        ],
      }),
    );
  } catch (err) {
    if (!isTransactionFailure(err)) throw err;
    throw new HttpError(409, "The request changed meanwhile; reload and try again");
  }
  const decided: VacationEvent = {
    ...existing,
    status,
    decidedBy: caller.userId,
    decidedAt: now,
    decisionNote: note,
    updatedAt: now,
  };
  log.info("vacation decided", { eventId, status, userId: caller.userId });
  // Approved: now company-wide. Rejected: the requester (and admins) only.
  const connections = await notify(decided, {
    type: "calendar.event_updated",
    event: decided,
    by: caller.userId,
    decision: status,
  });
  await pushOffline([vacationOwner(existing)], connections, {
    title: `Vacation ${status}`,
    body: `${describeEventWhen(decided)}${note ? ` · ${note}` : ""}`,
    tag: eventId,
  });
  return json(200, { event: decided });
}

// --- Balances ------------------------------------------------------------------------

/** My ledger row for `year` (default: this year); an admin gets everyone's. */
async function listBalances(event: HttpEvent, caller: HttpCaller): Promise<HttpResult> {
  requireMember(caller);
  const raw = event.queryStringParameters?.year ?? yearOf(dateInZone(Date.now()));
  const year = YearSchema.safeParse(raw);
  if (!year.success) throw new HttpError(400, "year must be YYYY");
  const mine = await getBalance(caller.userId, year.data);
  const balances: VacationBalance[] = isAdmin(caller) ? await balancesOfYear(year.data) : [];
  if (isAdmin(caller) && !balances.some((b) => b.userId === caller.userId)) balances.push(mine);
  return json(200, { year: year.data, mine, balances });
}

/** An admin sets someone's allowance for a year (never below what's already used or pending). */
async function setAllowance(event: HttpEvent, caller: HttpCaller): Promise<HttpResult> {
  requireAdmin(caller, "change vacation allowances");
  const userId = pathParam(event, "userId");
  const year = YearSchema.safeParse(pathParam(event, "year"));
  if (!year.success) throw new HttpError(400, "year must be YYYY");
  const { allowance } = parseBody(UpdateBalanceSchema, event);
  if ((await unknownUsers([userId])).length > 0) throw notFound("User not found");
  await ensureBalance(userId, year.data);
  const current = await getBalance(userId, year.data);
  if (current.used + current.pending > allowance) {
    throw new HttpError(400, "The allowance can't be lower than the days already requested");
  }
  try {
    const { Attributes } = await ddb.send(
      new UpdateCommand({
        TableName: tables.vacationBalances,
        Key: { userId, year: year.data },
        UpdateExpression: "SET allowance = :allowance, updatedAt = :now",
        // Still the numbers just checked (a condition can't add them up).
        ConditionExpression: "used = :used AND pending = :pending",
        ExpressionAttributeValues: {
          ":allowance": allowance,
          ":now": Date.now(),
          ":used": current.used,
          ":pending": current.pending,
        },
        ReturnValues: "ALL_NEW",
      }),
    );
    log.info("allowance set", { userId, year: year.data, allowance, by: caller.userId });
    return json(200, { balance: toBalance(Attributes ?? { userId, year: year.data, allowance }) });
  } catch (err) {
    if (err instanceof ConditionalCheckFailedException) {
      throw new HttpError(409, "Their balance changed meanwhile; try again");
    }
    throw err;
  }
}

// --- Router ----------------------------------------------------------------------

const ROUTES: Record<string, (event: HttpEvent, caller: HttpCaller) => Promise<HttpResult>> = {
  "GET /calendar/events": listEvents,
  "POST /calendar/events": createEvent,
  "PUT /calendar/events/{id}": updateEvent,
  "DELETE /calendar/events/{id}": deleteEvent,
  "PUT /calendar/vacations/{id}/status": decideVacation,
  "GET /calendar/balances": listBalances,
  "PUT /calendar/balances/{userId}/{year}": setAllowance,
};

export const handler = httpHandler(async (event, caller) => {
  const route = ROUTES[event.routeKey];
  if (!route) throw notFound(`No route for ${event.routeKey}`);
  return route(event, caller);
});
