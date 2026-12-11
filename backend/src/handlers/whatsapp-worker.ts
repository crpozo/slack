import { PutCommand } from "@aws-sdk/lib-dynamodb";
import {
  newMessageSk,
  textTooLong,
  threadSkPrefix,
  whatsappAuthorId,
  type Attachment,
  type Message,
  type MessageThreadUpdatedEvent,
  type ServerEvent,
} from "@mindfultech/shared";
import { ulid } from "ulid";
import { deliver, listConnections } from "../lib/broadcast";
import { channelAudience, touchChannel } from "../lib/channels";
import { ddb, tables } from "../lib/ddb";
import { errorFields, log } from "../lib/logger";
import { MetaError } from "../lib/meta";
import { findSentMessage, storedMessage } from "../lib/messages";
import { announceMessage, storeMessage, storeReply } from "../lib/postMessage";
import { putAttachment } from "../lib/s3";
import {
  claimMessage,
  ensureContactChannel,
  fetchWhatsAppMedia,
  markWhatsAppRead,
  parseWebhook,
  REENGAGEMENT_REQUIRED,
  releaseMessage,
  resolveMembers,
  sendWhatsAppTemplate,
  sendWhatsAppText,
  whatsappConfig,
  whatsappToken,
  type InboundMessage,
} from "../lib/whatsapp";
import {
  addMissed,
  appendBatch,
  claimNudge,
  commandAnswer,
  flushDelayMs,
  formatBatch,
  getRemote,
  KEEP_RECEIVING,
  linkedUsers,
  missedNote,
  notifiedBy,
  nudgeConfig,
  parseCommand,
  recordNotified,
  routeRemote,
  remoteLinks,
  remoteWindowOpen,
  scheduleFlush,
  setPaused,
  takeBatch,
  touchInbound,
  windowEndsSoon,
  type LinkedUser,
  type RemoteEvent,
  type RemoteRoute,
} from "../lib/whatsappRemote";

/** What one delivery did, for the logs and the tests. */
export interface WebhookRun {
  posted: number;
  /** Delivered before (Meta's retry): not posted again. */
  duplicates: number;
  /** For a number that isn't the configured one, or while the bridge is off. */
  discarded: number;
  /** From a linked person's own phone (the remote control): a command, or their answer. */
  remote?: number;
}

/** What a notification or a flush did. */
export interface RemoteRun {
  /** People whose batch got the notification. */
  queued?: number;
  /** Not sent: paused, or their 24-hour window is closed. */
  skipped?: number;
  /** Notifications that went out in one WhatsApp message. */
  sent?: number;
}

/**
 * Sends a person's batch as one WhatsApp message. A second flush finds no
 * batch. A failure is logged with Meta's code and not retried: the web push
 * went out anyway.
 */
async function flush(userId: string): Promise<RemoteRun> {
  const items = await takeBatch(userId);
  if (items.length === 0) return { sent: 0 };
  const [config, token, links] = await Promise.all([
    whatsappConfig(),
    whatsappToken.get(),
    remoteLinks(),
  ]);
  const to = (await linkedUsers(links)).find((user) => user.userId === userId)?.waId;
  if (!config.enabled || !config.phoneNumberId || !token || !to) {
    log.warn("whatsapp notifications dropped", { userId, count: items.length, reason: "off" });
    return { sent: 0 };
  }
  const now = Date.now();
  const places = items.map((item) => item.where);
  try {
    // Near the end of their 24 hours, the message says how to keep them open.
    const state = await getRemote(userId).catch(() => ({}));
    const wamid = await sendWhatsAppText({
      fromPhoneNumberId: config.phoneNumberId,
      to,
      text: windowEndsSoon(state, now)
        ? `${formatBatch(items)}\n\n${KEEP_RECEIVING}`
        : formatBatch(items),
      token,
    });
    await recordNotified(wamid, userId, items, now).catch((err: unknown) =>
      log.warn("whatsapp notification not recorded", errorFields(err)),
    );
    log.info("whatsapp notifications sent", { userId, count: items.length });
    return { sent: items.length };
  } catch (err) {
    const code = err instanceof MetaError ? err.code : undefined;
    // Meta's own check of the 24 hours: ours was wrong, so it is closed from now on.
    const closed = code === REENGAGEMENT_REQUIRED;
    await addMissed(userId, items.length, places, closed).catch(() => undefined);
    log.warn("whatsapp notifications not sent", {
      userId,
      count: items.length,
      metaCode: code,
      ...(code === undefined && errorFields(err)),
    });
    return { sent: 0 };
  }
}

/**
 * The one message WhatsApp lets us send to someone whose 24 hours are over:
 * an approved template that asks them to write. Once per closed window, and
 * only if a template is configured. Best effort: never throws.
 */
async function nudge(
  userId: string,
  to: string,
  fromPhoneNumberId: string | null,
  now: number,
): Promise<void> {
  try {
    const template = await nudgeConfig();
    if (!template || !fromPhoneNumberId) return;
    const token = await whatsappToken.get();
    if (!token || !(await claimNudge(userId, now))) return;
    await sendWhatsAppTemplate({ fromPhoneNumberId, to, ...template, token });
    log.info("whatsapp nudge sent", { userId });
  } catch (err) {
    log.warn("whatsapp nudge not sent", {
      userId,
      metaCode: err instanceof MetaError ? err.code : undefined,
    });
  }
}

/**
 * A message's notification for the people who aren't in front of the app:
 * each linked one who isn't paused and whose window is open gets it in their
 * batch; the first of a batch starts the run that sends it a minute later.
 */
async function notify(
  event: Extract<RemoteEvent, { kind: "notify" }>,
  worker: string,
): Promise<RemoteRun> {
  const run = { queued: 0, skipped: 0 };
  const config = await whatsappConfig();
  if (!config.enabled) return run;
  const wanted = new Set(event.userIds);
  const users = (await linkedUsers(await remoteLinks())).filter((user) => wanted.has(user.userId));
  for (const { userId, waId } of users) {
    const now = Date.now();
    const state = await getRemote(userId);
    if (state.paused) {
      run.skipped += 1;
      continue;
    }
    if (!remoteWindowOpen(state, now)) {
      await addMissed(userId, 1, [event.notice.where]);
      run.skipped += 1;
      await nudge(userId, waId, config.phoneNumberId, now);
      continue;
    }
    const first = await appendBatch(userId, event.notice, now);
    run.queued += 1;
    if (!first) continue;
    try {
      await scheduleFlush(userId, now, worker);
    } catch (err) {
      // No schedule, no waiting: this one goes out on its own.
      log.warn("whatsapp flush not scheduled", { userId, ...errorFields(err) });
      await flush(userId);
    }
  }
  return run;
}

/** Tells a linked person something on their WhatsApp. Best effort: never throws. */
async function answer(user: LinkedUser, fromPhoneNumberId: string, lines: string[]): Promise<void> {
  if (lines.length === 0) return;
  try {
    const token = await whatsappToken.get();
    if (!token) throw new Error("no token");
    await sendWhatsAppText({
      fromPhoneNumberId,
      to: user.waId,
      text: lines.join("\n\n"),
      token,
    });
  } catch (err) {
    log.warn("whatsapp remote answer not sent", {
      userId: user.userId,
      metaCode: err instanceof MetaError ? err.code : undefined,
    });
  }
}

const EXTENSIONS: Record<string, string> = {
  "image/jpeg": "jpg",
  "image/png": "png",
  "image/webp": "webp",
  "audio/ogg": "ogg",
  "audio/mpeg": "mp3",
  "audio/mp4": "m4a",
  "audio/aac": "aac",
  "video/mp4": "mp4",
  "application/pdf": "pdf",
};
const NAMES: Record<string, string> = {
  image: "foto",
  sticker: "sticker",
  audio: "nota-de-voz",
  video: "video",
  document: "documento",
};

/**
 * Downloads the file of a WhatsApp message and stores it with the
 * conversation's attachments. Throws `MetaError` (code 413: too large).
 */
async function importMedia(
  inbound: InboundMessage,
  channelId: string,
  now: number,
): Promise<Attachment> {
  const token = await whatsappToken.get();
  if (!token || !inbound.media) throw new MetaError("no token", 0, 0, false);
  const { bytes, contentType } = await fetchWhatsAppMedia(inbound.media.id, token);
  const extension = EXTENSIONS[contentType] ?? contentType.split("/")[1]?.replace(/\W/g, "");
  const name = (
    inbound.media.filename ?? `${NAMES[inbound.type] ?? "archivo"}.${extension || "bin"}`
  )
    .replace(/[\\/]|\p{Cc}/gu, "_")
    .slice(0, 200);
  const key = `attachments/${channelId}/wa-${ulid(now)}-${name.replace(/[^\w.-]/g, "_")}`;
  await putAttachment(key, bytes, contentType);
  return { key, name, size: bytes.length, contentType };
}

/**
 * Posts what a linked person wrote as an ordinary message of theirs, marked
 * `via: "whatsapp"`. Its `clientId` is made of the WhatsApp id, so a second
 * run for the same message (a retry after the claim was released) finds it
 * and stores nothing.
 * @returns `false` when the thread it answered is gone.
 */
async function postAs(
  user: LinkedUser,
  inbound: InboundMessage,
  route: Extract<RemoteRoute, { ok: true }>,
  now: number,
): Promise<boolean> {
  const { channel, thread, text } = route;
  const clientId = `wa:${inbound.wamid}`;
  if (await findSentMessage(channel.channelId, user.userId, clientId, thread?.sk)) return true;
  // Only now, with a place to post it: the file they sent, into the conversation's files.
  const attachments = inbound.media ? [await importMedia(inbound, channel.channelId, now)] : [];
  const message: Message = {
    messageId: ulid(now),
    channelId: channel.channelId,
    sk: thread ? `${threadSkPrefix(thread.sk)}${newMessageSk(now)}` : newMessageSk(now),
    ...(thread && { parentId: thread.messageId, parentSk: thread.sk }),
    userId: user.userId,
    userEmail: user.email,
    text,
    attachments,
    createdAt: now,
    reactions: {},
    clientId,
    via: "whatsapp",
  };
  let parentCounters: MessageThreadUpdatedEvent | null = null;
  if (thread) {
    parentCounters = await storeReply(message, thread, user.userId, now);
    if (!parentCounters) return false;
  } else {
    await storeMessage(message);
  }
  log.info("message stored", {
    channelId: channel.channelId,
    messageId: message.messageId,
    userId: user.userId,
    via: "whatsapp",
  });
  // Stored: from here on a failure must not make the retry post it again.
  try {
    await announceMessage(channel, message, clientId, parentCounters);
  } catch (err) {
    log.error("whatsapp remote message not announced", {
      channelId: channel.channelId,
      ...errorFields(err),
    });
  }
  return true;
}

/**
 * What a linked person wrote to our number from their own phone: it reopens
 * their 24-hour window; a command is carried out; anything else is posted in
 * the conversation it names or answers, as them. What can't be placed is
 * posted nowhere, and they are told why.
 */
async function remoteInbound(
  inbound: InboundMessage,
  user: LinkedUser,
  fromPhoneNumberId: string,
  now: number,
): Promise<void> {
  const { missed, where } = await touchInbound(user.userId, Math.min(inbound.at, now));
  const lines = missed > 0 ? [missedNote(missed, where)] : [];
  // A command is a message of its own, never an answer to a notification.
  const command =
    inbound.type === "text" && !inbound.quotedWamid ? parseCommand(inbound.text) : null;
  if (command) {
    if (command !== "help") await setPaused(user.userId, command === "pause");
    log.info("whatsapp remote command", { userId: user.userId, command });
    return answer(user, fromPhoneNumberId, [...lines, commandAnswer(command)]);
  }
  // Text, or a file (photo, voice note, video, document) with what they wrote under it.
  const text = inbound.type === "text" ? inbound.text : inbound.caption;
  if ((inbound.type !== "text" && !inbound.media) || textTooLong(text ?? "")) {
    return answer(user, fromPhoneNumberId, [
      ...lines,
      inbound.type === "text" || inbound.media
        ? "Ese mensaje es demasiado largo para publicarlo."
        : "Ese tipo de mensaje no se puede publicar: solo texto, fotos, notas de voz, videos y documentos.",
    ]);
  }
  const route = await routeRemote({ ...inbound, text }, user, Boolean(inbound.media));
  if (!route.ok) {
    log.info("whatsapp remote message not placed", { userId: user.userId });
    return answer(user, fromPhoneNumberId, [...lines, route.answer]);
  }
  try {
    if (!(await postAs(user, inbound, route, now))) {
      return await answer(user, fromPhoneNumberId, [...lines, "Ese hilo ya no existe."]);
    }
  } catch (err) {
    // The file couldn't be brought in: nothing was posted, and a retry wouldn't do better.
    if (!(err instanceof MetaError)) throw err;
    log.warn("whatsapp file not imported", { userId: user.userId, metaCode: err.code });
    return answer(user, fromPhoneNumberId, [
      ...lines,
      err.code === 413
        ? "Ese archivo es demasiado grande (máximo 25 MB). Súbelo desde la app."
        : "No pude descargar ese archivo de WhatsApp. Intenta de nuevo o súbelo desde la app.",
    ]);
  }
  // Their blue ticks say it was posted; words only when there is something else to say.
  try {
    const token = await whatsappToken.get();
    if (token) await markWhatsAppRead({ fromPhoneNumberId, wamid: inbound.wamid, token });
  } catch (err) {
    log.warn("whatsapp message not marked read", {
      metaCode: err instanceof MetaError ? err.code : undefined,
    });
  }
  await answer(user, fromPhoneNumberId, lines);
}

/** What a message that isn't text reads as, until its content is shown (the next phase). */
const placeholder = (type: string) =>
  `[${type}] This kind of WhatsApp message can't be shown here yet.`;

async function post(inbound: InboundMessage, memberIds: string[], now: number): Promise<void> {
  const { channel, created } = await ensureContactChannel(inbound, memberIds);
  const message: Message = {
    messageId: ulid(now),
    channelId: channel.channelId,
    sk: newMessageSk(now),
    userId: whatsappAuthorId(inbound.waId),
    userEmail: "",
    text: inbound.text ?? placeholder(inbound.type),
    attachments: [],
    createdAt: now,
    reactions: {},
    whatsapp: {
      direction: "in",
      wamid: inbound.wamid,
      phoneNumberId: inbound.phoneNumberId,
      waId: inbound.waId,
      ...(inbound.name && { name: inbound.name }),
      ...(inbound.text === undefined && { type: inbound.type }),
    },
  };
  await ddb.send(
    new PutCommand({
      TableName: tables.messages,
      Item: storedMessage(message),
      ConditionExpression: "attribute_not_exists(sk)",
    }),
  );
  await touchChannel(channel.channelId, now);
  // Stored: from here on a failure must not make the retry post it again.
  try {
    const shown = { ...channel, lastMessageAt: Math.max(now, channel.lastMessageAt ?? 0) };
    const inAudience = channelAudience(channel);
    const connections = (await listConnections()).filter(inAudience);
    const channelEvent: ServerEvent = created
      ? { type: "channel.created", channel: shown }
      : { type: "channel.updated", channel: shown };
    await deliver(connections, () => channelEvent);
    await deliver(connections, () => ({ type: "message.new", message, clientId: "" }));
  } catch (err) {
    log.error("whatsapp message not announced", {
      channelId: channel.channelId,
      ...errorFields(err),
    });
  }
  log.info("whatsapp message posted", {
    channelId: channel.channelId,
    messageId: message.messageId,
    type: inbound.type,
    newChannel: created,
  });
}

/**
 * Posts a verified webhook delivery (Phase 83), started by `whatsapp-webhook`
 * without waiting. Each message is posted once, whatever Meta retries: its
 * WhatsApp id is claimed first, and a claim that fails to post is released
 * so the retry takes it. A message for a number that isn't the configured
 * one is logged and dropped, as is everything while the bridge is off.
 */
async function delivery(event: { body?: string }): Promise<WebhookRun> {
  const run: WebhookRun = { posted: 0, duplicates: 0, discarded: 0 };
  let payload: unknown;
  try {
    payload = JSON.parse(event.body ?? "");
  } catch {
    log.warn("whatsapp delivery isn't JSON");
    return run;
  }
  const { messages, statuses } = parseWebhook(payload);
  for (const status of statuses) {
    if (status.status === "failed") {
      log.warn("whatsapp message not delivered", {
        wamid: status.wamid,
        errorCode: status.errorCode,
      });
      // One of our notifications: it counts as missed, so its person hears of it.
      try {
        const notified = await notifiedBy(status.wamid);
        if (notified) {
          await addMissed(
            notified.to,
            notified.count,
            notified.where,
            status.errorCode === REENGAGEMENT_REQUIRED,
          );
        }
      } catch (err) {
        log.warn("whatsapp failed notification not counted", errorFields(err));
      }
    }
  }
  if (messages.length === 0) return run;

  const config = await whatsappConfig();
  const mine = messages.filter((message) => {
    if (config.enabled && message.phoneNumberId === config.phoneNumberId) return true;
    run.discarded += 1;
    log.warn("whatsapp message discarded", {
      reason: config.enabled ? "another number" : "bridge off",
      phoneNumberId: message.phoneNumberId,
      wamid: message.wamid,
    });
    return false;
  });
  if (mine.length === 0) return run;

  // A linked person's own phone is the remote control; any other number is a customer.
  const linked = new Map(
    (await linkedUsers(await remoteLinks())).map((user) => [user.waId, user] as const),
  );
  const memberIds = mine.some((message) => !linked.has(message.waId))
    ? await resolveMembers(config.members)
    : [];
  let failure: unknown;
  for (const message of mine) {
    const now = Date.now();
    if (!(await claimMessage(message.wamid, now))) {
      run.duplicates += 1;
      log.info("whatsapp message already posted", { wamid: message.wamid });
      continue;
    }
    try {
      const user = linked.get(message.waId);
      if (user) {
        await remoteInbound(message, user, message.phoneNumberId, now);
        run.remote = (run.remote ?? 0) + 1;
      } else {
        await post(message, memberIds, now);
        run.posted += 1;
      }
    } catch (err) {
      failure = err;
      log.error("whatsapp message not posted", { wamid: message.wamid, ...errorFields(err) });
      await releaseMessage(message.wamid).catch((e: unknown) =>
        log.error("whatsapp claim not released", { wamid: message.wamid, ...errorFields(e) }),
      );
    }
  }
  // Thrown after the rest were handled: Lambda runs the delivery again for what failed.
  if (failure) throw failure instanceof Error ? failure : new Error("whatsapp delivery failed");
  return run;
}

/**
 * The worker's three kinds of run: a webhook delivery (above), and the remote
 * control's own (BLUEPRINT 6): a notification from the message handler, and
 * the flush this function starts for itself.
 */
export async function handler(event: { body?: string }): Promise<WebhookRun>;
export async function handler(
  event: RemoteEvent,
  context?: { functionName?: string },
): Promise<RemoteRun>;
export async function handler(
  event: { body?: string } | RemoteEvent,
  context?: { functionName?: string },
): Promise<WebhookRun | RemoteRun> {
  if (!("kind" in event)) return delivery(event);
  if (event.kind === "notify") return notify(event, context?.functionName ?? "");
  // The batch's minute: later notifications for this person join it meanwhile.
  const wait = flushDelayMs(event.at, Date.now());
  if (wait > 0) await new Promise((resolve) => setTimeout(resolve, wait));
  return flush(event.userId);
}
