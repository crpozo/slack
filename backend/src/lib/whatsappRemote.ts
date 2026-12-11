import { ConditionalCheckFailedException } from "@aws-sdk/client-dynamodb";
import { InvokeCommand, LambdaClient } from "@aws-sdk/client-lambda";
import {
  DeleteCommand,
  GetCommand,
  PutCommand,
  UpdateCommand,
  paginateScan,
} from "@aws-sdk/lib-dynamodb";
import {
  channelSlug,
  dmChannelId,
  mentionHandle,
  WHATSAPP_WINDOW_MS,
  type Channel,
  type Message,
  type Role,
} from "@mindfultech/shared";
import { getAccessibleChannel, scanChannels, visibleTo } from "./channels";
import { ddb, tables } from "./ddb";
import { requireEnv } from "./env";
import { errorFields, log } from "./logger";
import { optionalSecret } from "./secret";
import { defaultDisplayName, toUserProfile } from "./users";

// ---------------------------------------------------------------------------
// WhatsApp as a remote control (BLUEPRINT 6, RC-2): what a linked person would
// get as a push notification also reaches their own WhatsApp, in one chat with
// our number. Notifications for one person wait up to a minute and go out as
// one message. What they answer there is posted in the right conversation,
// under their own name (RC-3): by the notification they swiped on, or by a
// `#channel` / `@person` prefix.
//
// Nothing in this file logs a message's text, a phone number or the token.
// ---------------------------------------------------------------------------

/**
 * `/mindfultech/meta/linked-phones`: `email=number` pairs (E.164 without the
 * `+`), separated by commas or spaces, set by hand. Missing or `none`: the
 * remote control is off.
 */
const linkedPhones = optionalSecret("WHATSAPP_LINKED_PHONES", "WHATSAPP_LINKED_PHONES_PARAMETER");

/** Tests only. */
export function resetRemote(): void {
  linkedPhones.reset();
  nudgeTemplate.reset();
}

/** Lowercased email → number (digits only). Entries that aren't `email=number` are ignored. */
export function parseLinks(raw: string | null): Map<string, string> {
  const links = new Map<string, string>();
  for (const entry of (raw ?? "").split(/[\s,;]+/)) {
    const at = entry.lastIndexOf("=");
    if (at <= 0) continue;
    const email = entry.slice(0, at).trim().toLowerCase();
    const number = entry.slice(at + 1).replace(/\D/g, "");
    if (email.includes("@") && /^\d{8,15}$/.test(number)) links.set(email, number);
  }
  return links;
}

export const remoteLinks = async () => parseLinks(await linkedPhones.get());

export interface LinkedUser {
  userId: string;
  waId: string;
  email: string;
  role: Role;
}

/** The linked people who have an account (the directory is a handful of rows). */
export async function linkedUsers(links: Map<string, string>): Promise<LinkedUser[]> {
  if (links.size === 0) return [];
  const found: LinkedUser[] = [];
  const pages = paginateScan({ client: ddb }, { TableName: tables.users });
  for await (const page of pages) {
    for (const item of page.Items ?? []) {
      const profile = toUserProfile(item);
      const waId = links.get(profile.email.toLowerCase());
      if (waId) {
        found.push({
          userId: profile.userId,
          waId,
          email: profile.email,
          role: profile.role ?? "member",
        });
      }
    }
  }
  return found;
}

// --- What a notification says -------------------------------------------------

/** One notification, as it waits in a batch and as a reply is later routed (RC-3). */
export interface RemoteNotice {
  channelId: string;
  sk: string;
  /** The parent's sort key, when the message is a thread reply. */
  threadSk?: string;
  /** "*#proyecto-x* · Carlos" */
  head: string;
  /** "#proyecto-x", or the sender of a DM: how a missed one is summed up. */
  where?: string;
  body: string;
}

/** A single notification never takes more than this of the WhatsApp message. */
export const NOTICE_BODY_LENGTH = 1500;
/** WhatsApp's own limit for a text is 4,096 characters. */
export const WHATSAPP_TEXT_LENGTH = 4000;
const CONTINUES = "… (continúa en la app)";

const cut = (text: string, length: number) =>
  text.length > length ? `${text.slice(0, length - CONTINUES.length).trimEnd()}${CONTINUES}` : text;

/** What `message` reads as in WhatsApp. A secret or a Vault card never shows its content. */
export function remoteNotice(channel: Channel, message: Message, senderName: string): RemoteNotice {
  const dm = channel.type === "dm";
  const thread = message.parentSk ? " (hilo)" : "";
  const head = dm ? `*${senderName}* (DM)${thread}` : `*#${channel.name}* · ${senderName}${thread}`;
  let body: string;
  if (message.isSecret || message.vault) {
    body = dm
      ? `Tienes un mensaje protegido de ${senderName}`
      : `Tienes un mensaje protegido en #${channel.name}`;
  } else {
    const files = message.attachments.map((a) =>
      a.contentType.startsWith("audio/") ? "🎤 Mensaje de voz" : `📎 ${a.name}`,
    );
    body = cut([message.text.trim(), ...files].filter(Boolean).join("\n"), NOTICE_BODY_LENGTH);
    if (!body) body = "Mensaje nuevo";
  }
  return {
    channelId: message.channelId,
    sk: message.sk,
    ...(message.parentSk && { threadSk: message.parentSk }),
    head,
    where: dm ? senderName : `#${channel.name}`,
    body,
  };
}

/** One WhatsApp text for a batch: a block per conversation, in the order they arrived. */
export function formatBatch(items: RemoteNotice[]): string {
  const blocks: Array<{ head: string; lines: string[] }> = [];
  for (const item of items) {
    const last = blocks[blocks.length - 1];
    if (last?.head === item.head) last.lines.push(item.body);
    else blocks.push({ head: item.head, lines: [item.body] });
  }
  return cut(
    blocks.map((block) => `${block.head}\n${block.lines.join("\n")}`).join("\n\n"),
    WHATSAPP_TEXT_LENGTH,
  );
}

// --- Starting the worker (the message handler's side) --------------------------

let lambda: LambdaClient | undefined;

/** The worker's events that aren't a webhook delivery. */
export type RemoteEvent =
  | { kind: "notify"; userIds: string[]; notice: RemoteNotice }
  | { kind: "flush"; userId: string; at?: number };

/**
 * Hands a notification for `userIds` (already the people who aren't in front
 * of the app) to the worker, without waiting for it: sending a message is
 * never slowed by Meta. Does nothing while nobody is linked, and never for a
 * customer's WhatsApp conversation. Best effort: never throws.
 */
export async function startRemoteNotify(
  channel: Channel,
  message: Message,
  userIds: string[],
  senderName: string,
): Promise<void> {
  try {
    const worker = process.env.WHATSAPP_WORKER_FUNCTION;
    if (!worker || userIds.length === 0 || channel.whatsapp) return;
    if ((await remoteLinks()).size === 0) return;
    const event: RemoteEvent = {
      kind: "notify",
      userIds,
      notice: remoteNotice(channel, message, senderName),
    };
    lambda ??= new LambdaClient({});
    await lambda.send(
      new InvokeCommand({
        FunctionName: worker,
        InvocationType: "Event",
        Payload: Buffer.from(JSON.stringify(event)),
      }),
    );
  } catch (err) {
    log.error("whatsapp notification not started", {
      channelId: channel.channelId,
      ...errorFields(err),
    });
  }
}

// --- A linked person's state (`remote#<userId>`) ---------------------------------

const table = () => requireEnv("WHATSAPP_TABLE");
const remoteKey = (userId: string) => ({ id: `remote#${userId}` });
const batchKey = (userId: string) => ({ id: `batch#${userId}` });

export interface RemoteState {
  /** When they last wrote to our number: the 24-hour window. */
  lastInboundAt?: number;
  paused?: boolean;
  /** Notifications not sent because the window was closed. */
  missed?: number;
  /** Where those were: "#proyecto-x", "Carlos". */
  missedIn?: Set<string>;
  /** When the template that asks them to write was sent, since they last wrote. */
  nudgedAt?: number;
}

export async function getRemote(userId: string): Promise<RemoteState> {
  const { Item } = await ddb.send(new GetCommand({ TableName: table(), Key: remoteKey(userId) }));
  return (Item ?? {}) as RemoteState;
}

/** How long before the window's end we stop adding to a batch (it is sent up to a minute later). */
export const WINDOW_MARGIN_MS = 2 * 60_000;

export const remoteWindowOpen = (state: RemoteState, now: number) =>
  typeof state.lastInboundAt === "number" &&
  now - state.lastInboundAt < WHATSAPP_WINDOW_MS - WINDOW_MARGIN_MS;

/** They wrote: the window reopens. @returns how many notifications they missed while it was closed. */
export async function touchInbound(
  userId: string,
  at: number,
): Promise<{ missed: number; where: string[] }> {
  const { Attributes } = await ddb.send(
    new UpdateCommand({
      TableName: table(),
      Key: remoteKey(userId),
      UpdateExpression: "SET lastInboundAt = :at REMOVE missed, missedIn, nudgedAt",
      ExpressionAttributeValues: { ":at": at },
      ReturnValues: "UPDATED_OLD",
    }),
  );
  return {
    missed: typeof Attributes?.missed === "number" ? Attributes.missed : 0,
    where:
      Attributes?.missedIn instanceof Set
        ? [...(Attributes.missedIn as Set<string>)].sort((a, b) => a.localeCompare(b, "es"))
        : [],
  };
}

/** How long before the window's end a notification says so. */
export const WINDOW_WARNING_MS = 3 * 60 * 60_000;
export const KEEP_RECEIVING = "_Responde cualquier cosa para seguir recibiendo avisos._";

/** Whether their 24 hours end within `WINDOW_WARNING_MS`. */
export const windowEndsSoon = (state: RemoteState, now: number) =>
  typeof state.lastInboundAt === "number" &&
  state.lastInboundAt + WHATSAPP_WINDOW_MS - now < WINDOW_WARNING_MS;

export async function setPaused(userId: string, paused: boolean): Promise<void> {
  await ddb.send(
    new UpdateCommand({
      TableName: table(),
      Key: remoteKey(userId),
      UpdateExpression: "SET paused = :paused",
      ExpressionAttributeValues: { ":paused": paused },
    }),
  );
}

/** Counts notifications that weren't sent; `closed` also shuts the window (Meta said so). */
export async function addMissed(
  userId: string,
  count: number,
  where: Array<string | undefined> = [],
  closed = false,
): Promise<void> {
  const places = new Set(where.filter((place): place is string => Boolean(place)));
  await ddb.send(
    new UpdateCommand({
      TableName: table(),
      Key: remoteKey(userId),
      UpdateExpression:
        (places.size > 0 ? "ADD missed :n, missedIn :where" : "ADD missed :n") +
        (closed ? " REMOVE lastInboundAt" : ""),
      ExpressionAttributeValues: { ":n": count, ...(places.size > 0 && { ":where": places }) },
    }),
  );
}

// --- The nudge: one template when their window is closed --------------------------

/**
 * `/mindfultech/meta/nudge-template`: the name of an approved Utility template
 * with no variables (`name` or `name:language`, Spanish by default). Missing
 * or `none`: no nudge. It is the only message here Meta charges for.
 */
const nudgeTemplate = optionalSecret(
  "WHATSAPP_NUDGE_TEMPLATE",
  "WHATSAPP_NUDGE_TEMPLATE_PARAMETER",
);

export async function nudgeConfig(): Promise<{ name: string; language: string } | null> {
  const raw = (await nudgeTemplate.get())?.trim() ?? "";
  const [name = "", language = "es"] = raw.split(":").map((part) => part.trim());
  return /^[a-z0-9_]{1,512}$/.test(name) && name !== "none"
    ? { name, language: language || "es" }
    : null;
}

/** Takes the one nudge of this closed window. `false`: it was sent already. */
export async function claimNudge(userId: string, now: number): Promise<boolean> {
  try {
    await ddb.send(
      new UpdateCommand({
        TableName: table(),
        Key: remoteKey(userId),
        UpdateExpression: "SET nudgedAt = :now",
        ConditionExpression: "attribute_not_exists(nudgedAt)",
        ExpressionAttributeValues: { ":now": now },
      }),
    );
    return true;
  } catch (err) {
    if (err instanceof ConditionalCheckFailedException) return false;
    throw err;
  }
}

// --- The batch (`batch#<userId>`) -------------------------------------------------

/** How long notifications for one person wait to go out together. */
export const BATCH_SECONDS = 60;

/** Adds a notification to the person's batch. @returns whether it opened the batch. */
export async function appendBatch(
  userId: string,
  notice: RemoteNotice,
  now: number,
): Promise<boolean> {
  const { Attributes } = await ddb.send(
    new UpdateCommand({
      TableName: table(),
      Key: batchKey(userId),
      UpdateExpression:
        "SET #items = list_append(if_not_exists(#items, :none), :item), " +
        "openedAt = if_not_exists(openedAt, :now), expiresAt = if_not_exists(expiresAt, :expires)",
      ExpressionAttributeNames: { "#items": "items" },
      ExpressionAttributeValues: {
        ":none": [],
        ":item": [notice],
        ":now": now,
        // A batch nobody flushed is forgotten: never sent hours late.
        ":expires": Math.floor(now / 1000) + 60 * 60,
      },
      ReturnValues: "UPDATED_OLD",
    }),
  );
  return typeof Attributes?.openedAt !== "number";
}

/** Takes the person's batch, so a second flush finds nothing. */
export async function takeBatch(userId: string): Promise<RemoteNotice[]> {
  const { Attributes } = await ddb.send(
    new DeleteCommand({ TableName: table(), Key: batchKey(userId), ReturnValues: "ALL_OLD" }),
  );
  return Array.isArray(Attributes?.items) ? (Attributes.items as RemoteNotice[]) : [];
}

/**
 * Starts the run that sends the person's batch `BATCH_SECONDS` from now: the
 * worker invokes itself, without waiting, and that run waits until `at`
 * before it sends. Nothing is always on, and a minute of an idle Lambda is a
 * fraction of a cent (inside the free tier at this volume). Throws if the
 * run can't be started (the caller then sends at once).
 */
export async function scheduleFlush(userId: string, now: number, worker: string): Promise<void> {
  const event: RemoteEvent = { kind: "flush", userId, at: now + BATCH_SECONDS * 1000 };
  lambda ??= new LambdaClient({});
  await lambda.send(
    new InvokeCommand({
      FunctionName: worker,
      InvocationType: "Event",
      Payload: Buffer.from(JSON.stringify(event)),
    }),
  );
}

/** How long a flush still has to wait: never more than the batch's minute, whatever `at` says. */
export const flushDelayMs = (at: number | undefined, now: number) =>
  Math.max(0, Math.min((at ?? 0) - now, BATCH_SECONDS * 1000));

/**
 * Remembers what a WhatsApp message we sent was about and who it went to, so
 * a reply that quotes it finds its conversation (RC-3). Kept a month.
 */
export async function recordNotified(
  wamid: string,
  to: string,
  items: RemoteNotice[],
  now: number,
): Promise<void> {
  await ddb.send(
    new PutCommand({
      TableName: table(),
      Item: {
        id: `out#${wamid}`,
        to,
        items: items.map(({ channelId, sk, threadSk, where }) => ({
          channelId,
          sk,
          ...(threadSk && { threadSk }),
          ...(where && { where }),
        })),
        expiresAt: Math.floor(now / 1000) + 30 * 24 * 60 * 60,
      },
    }),
  );
}

// --- What a linked person writes to the number ------------------------------------

export type RemoteCommand = "pause" | "resume" | "help";

const COMMANDS: Record<string, RemoteCommand> = {
  pausa: "pause",
  pausar: "pause",
  pause: "pause",
  stop: "pause",
  reanudar: "resume",
  resume: "resume",
  ayuda: "help",
  help: "help",
  "?": "help",
};

/** `pausa`, `reanudar`, `ayuda` (accents, capitals and a final dot don't matter), or `null`. */
export function parseCommand(text: string | undefined): RemoteCommand | null {
  const word = (text ?? "")
    .normalize("NFD")
    .replace(/[̀-ͯ]/g, "")
    .trim()
    .toLowerCase()
    .replace(/[.!¡]+$/g, "");
  return COMMANDS[word] ?? null;
}

export const REMOTE_HELP = [
  "*Slack de MindfulTech en WhatsApp*",
  "Aquí llegan tus avisos cuando no tienes la app abierta.",
  "• *pausa*: dejar de recibir avisos",
  "• *reanudar*: volver a recibirlos",
  "• *ayuda*: este mensaje",
  "Para responder un aviso, desliza sobre él y escribe: se publica en esa conversación con tu nombre.",
  "Para empezar: *#canal tu mensaje* o *@persona tu mensaje*.",
  "WhatsApp solo nos deja escribirte durante 24 horas desde tu último mensaje: escribe cualquier cosa aquí para seguir recibiendo avisos.",
].join("\n");

/** "While we couldn't write to you…": what a person hears once, the next time they write. */
export function missedNote(missed: number, where: string[] = []): string {
  const places = where.length > 0 ? ` (${where.slice(0, 8).join(", ")})` : "";
  return missed === 1
    ? `Mientras no podíamos escribirte hubo 1 aviso que no te llegó${places}. Míralo en la app.`
    : `Mientras no podíamos escribirte hubo ${missed} avisos que no te llegaron${places}. Míralos en la app.`;
}

/** What a failed notification was about and who it was for (`out#<wamid>`), if it was one. */
export async function notifiedBy(
  wamid: string,
): Promise<{ to: string; count: number; where: string[] } | null> {
  const { Item } = await ddb.send(
    new GetCommand({ TableName: table(), Key: { id: `out#${wamid}` } }),
  );
  if (typeof Item?.to !== "string" || !Array.isArray(Item.items)) return null;
  const items = Item.items as Array<{ where?: string }>;
  return {
    to: Item.to,
    count: items.length,
    where: items.flatMap((item) => (item.where ? [item.where] : [])),
  };
}

/** What the bot answers to a command. */
export function commandAnswer(command: RemoteCommand): string {
  if (command === "pause") return "Avisos en pausa. Escribe *reanudar* para volver a recibirlos.";
  if (command === "resume") return "Listo: vuelves a recibir avisos.";
  return REMOTE_HELP;
}

// --- Where an answer goes ----------------------------------------------------------

export const HOW_TO_ADDRESS =
  "Para responder, desliza sobre un aviso y escribe. Para empezar una conversación: *#canal tu mensaje* o *@persona tu mensaje*.";

/** `#canal texto` or `@persona texto`; `null` when the text starts with neither. */
export function parseAddress(
  text: string,
): { kind: "channel" | "person"; name: string; text: string } | null {
  const match = /^\s*([#@])([\p{L}\p{N}._-]{1,80})(?:\s+([\s\S]*))?$/u.exec(text);
  if (!match) return null;
  return {
    kind: match[1] === "#" ? "channel" : "person",
    name: (match[2] ?? "").replace(/[.]+$/, "").toLowerCase(),
    text: (match[3] ?? "").trim(),
  };
}

export type RemoteRoute =
  | { ok: true; channel: Channel; thread?: { messageId: string; sk: string }; text: string }
  /** Nothing is posted; the person is told why. */
  | { ok: false; answer: string };

const refuse = (answer: string): RemoteRoute => ({ ok: false, answer });
const names = (list: string[]) => list.slice(0, 8).join(", ");

/** The channel a `#name` means, among the ones this person may post in. */
async function channelNamed(name: string, user: LinkedUser, text: string): Promise<RemoteRoute> {
  const mine = visibleTo(await scanChannels(), user.userId, user.role).filter(
    (channel) => channel.type !== "dm" && !channel.archived && !channel.whatsapp,
  );
  const keysOf = (channel: Channel) => [channelSlug(channel), channel.name.toLowerCase()];
  const exact = mine.filter((channel) => keysOf(channel).includes(name));
  const found =
    exact.length > 0
      ? exact
      : mine.filter((channel) => keysOf(channel).some((key) => key.startsWith(name)));
  if (found.length === 1 && found[0]) return { ok: true, channel: found[0], text };
  if (found.length > 1) {
    return refuse(
      `Hay varios canales que empiezan así: ${names(found.map((c) => `#${channelSlug(c)}`))}. Escribe el nombre completo.`,
    );
  }
  return refuse(
    `No encuentro el canal #${name}. Tus canales: ${names(mine.map((c) => `#${channelSlug(c)}`))}.`,
  );
}

/** The DM with the person an `@handle` means. It must exist: nothing is created from WhatsApp. */
async function personNamed(handle: string, user: LinkedUser, text: string): Promise<RemoteRoute> {
  const people: Array<{ userId: string; name: string; keys: string[] }> = [];
  for await (const page of paginateScan({ client: ddb }, { TableName: tables.users })) {
    for (const item of page.Items ?? []) {
      const profile = toUserProfile(item);
      if (profile.userId === user.userId) continue;
      people.push({
        userId: profile.userId,
        name: profile.displayName,
        keys: [mentionHandle(profile.displayName), defaultDisplayName(profile.email).toLowerCase()],
      });
    }
  }
  const exact = people.filter((person) => person.keys.includes(handle));
  const found =
    exact.length > 0
      ? exact
      : people.filter((person) => person.keys.some((key) => key.startsWith(handle)));
  if (found.length > 1) {
    return refuse(
      `Hay varias personas que empiezan así: ${names(found.map((p) => `@${p.keys[0]}`))}. Escribe el nombre completo.`,
    );
  }
  const person = found[0];
  if (!person) return refuse(`No encuentro a @${handle}.`);
  const channel = await getAccessibleChannel(dmChannelId(user.userId, person.userId), user);
  if (!channel) {
    return refuse(
      `Todavía no tienes un mensaje directo con ${person.name}. Ábrelo una vez en la app y vuelve a escribir.`,
    );
  }
  return { ok: true, channel, text };
}

/** The conversation of the notification they swiped on (`out#<wamid>`). */
async function quotedConversation(
  wamid: string,
  user: LinkedUser,
  text: string,
): Promise<RemoteRoute> {
  const { Item } = await ddb.send(
    new GetCommand({ TableName: table(), Key: { id: `out#${wamid}` } }),
  );
  const items = Array.isArray(Item?.items)
    ? (Item.items as Array<Pick<RemoteNotice, "channelId" | "sk" | "threadSk">>)
    : [];
  // Unknown (older than a month), or a notification that went to someone else.
  if (items.length === 0 || Item?.to !== user.userId) {
    return refuse(
      "No sé a qué conversación va esa respuesta. Empieza tu mensaje con *#canal* o *@persona*.",
    );
  }
  const first = items[0];
  const conversations = new Set(items.map((item) => `${item.channelId} ${item.threadSk ?? ""}`));
  if (!first || conversations.size > 1) {
    return refuse(
      "Ese aviso agrupa varias conversaciones. Empieza tu respuesta con *#canal* o *@persona*.",
    );
  }
  const channel = await getAccessibleChannel(first.channelId, user);
  if (!channel)
    return refuse("Ya no puedes escribir en esa conversación (no existe o se archivó).");
  if (!first.threadSk) return { ok: true, channel, text };
  // A reply to a thread's notification stays in that thread, while its parent exists.
  const parent = await ddb.send(
    new GetCommand({
      TableName: tables.messages,
      Key: { channelId: first.channelId, sk: first.threadSk },
      ProjectionExpression: "messageId, sk",
    }),
  );
  return typeof parent.Item?.messageId === "string"
    ? { ok: true, channel, thread: { messageId: parent.Item.messageId, sk: first.threadSk }, text }
    : { ok: true, channel, text };
}

/**
 * Where what a linked person wrote goes: the conversation its `#channel` or
 * `@person` prefix names, else the one of the notification it answers. With
 * neither, nowhere: guessing could post it in the wrong place.
 */
export async function routeRemote(
  inbound: { text?: string; quotedWamid?: string },
  user: LinkedUser,
  /** It carries a file: the text (its caption) may be empty. */
  withFile = false,
): Promise<RemoteRoute> {
  const text = (inbound.text ?? "").trim();
  if (!text && !withFile) return refuse(HOW_TO_ADDRESS);
  const address = parseAddress(text);
  let route: RemoteRoute;
  if (address) {
    if (!address.text && !withFile) return refuse(HOW_TO_ADDRESS);
    route =
      address.kind === "channel"
        ? await channelNamed(address.name, user, address.text)
        : await personNamed(address.name, user, address.text);
  } else if (inbound.quotedWamid) {
    route = await quotedConversation(inbound.quotedWamid, user, text);
  } else {
    return refuse(HOW_TO_ADDRESS);
  }
  if (route.ok && route.channel.whatsapp) {
    return refuse("Las conversaciones con clientes se responden desde la app por ahora.");
  }
  return route;
}
