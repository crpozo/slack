import { createHmac, timingSafeEqual } from "node:crypto";
import { ConditionalCheckFailedException } from "@aws-sdk/client-dynamodb";
import {
  DeleteCommand,
  GetCommand,
  paginateScan,
  PutCommand,
  UpdateCommand,
} from "@aws-sdk/lib-dynamodb";
import {
  compareIds,
  formatWaNumber,
  whatsappChannelId,
  whatsappContactName,
  type Channel,
} from "@mindfultech/shared";
import { ddb, tables } from "./ddb";
import { requireEnv } from "./env";
import { GRAPH_TIMEOUT_MS, graphGet, graphPost, MetaError } from "./meta";
import { optionalSecret } from "./secret";

// ---------------------------------------------------------------------------
// WhatsApp bridge (Phase 83): WhatsApp Cloud API on one side, a private
// channel per contact on the other.
//
// Everything that says WHICH number we are is configuration, read at run
// time and cached five minutes: Parameter Store for the number's id, the
// account's id, who sees the conversations and the on/off switch, as plain
// Strings; the system user's token, the app secret and the webhook's verify
// token as SecureStrings (`/mindfultech/meta/*`, one set for both stages).
// Changing the number is changing those parameters: no code, no deploy.
// None of the three secrets is ever logged, nor a delivery's whole body.
// ---------------------------------------------------------------------------

/** `/slack/<stage>/whatsapp-phone-number-id`: OUR number's id on Meta. */
const phoneNumberId = optionalSecret(
  "WHATSAPP_PHONE_NUMBER_ID",
  "WHATSAPP_PHONE_NUMBER_ID_PARAMETER",
);
/** `/slack/<stage>/whatsapp-waba-id`: the WhatsApp Business Account (templates, later). */
const wabaId = optionalSecret("WHATSAPP_WABA_ID", "WHATSAPP_WABA_ID_PARAMETER");
/** `/slack/<stage>/whatsapp-members`: emails or user ids, separated by commas or spaces. */
const members = optionalSecret("WHATSAPP_MEMBERS", "WHATSAPP_MEMBERS_PARAMETER");
/** `/slack/<stage>/whatsapp-enabled`: "true" turns the bridge on; anything else is off. */
const enabled = optionalSecret("WHATSAPP_ENABLED", "WHATSAPP_ENABLED_PARAMETER");

/** Meta's app secret: signs every webhook delivery (`X-Hub-Signature-256`). */
export const metaAppSecret = optionalSecret("META_APP_SECRET", "META_APP_SECRET_PARAMETER");
/** The token Meta sends back when the webhook is registered. */
export const webhookVerifyToken = optionalSecret(
  "META_WEBHOOK_VERIFY_TOKEN",
  "META_VERIFY_TOKEN_PARAMETER",
);
/** The system user's token every call to the WhatsApp Cloud API carries. */
export const whatsappToken = optionalSecret(
  "META_SYSTEM_USER_TOKEN",
  "META_SYSTEM_USER_TOKEN_PARAMETER",
);

export interface WhatsAppConfig {
  /** On, and with a number to run on. */
  enabled: boolean;
  phoneNumberId: string | null;
  wabaId: string | null;
  /** Lowercased emails or user ids. Empty: the admins. */
  members: string[];
}

/** Parameter Store keeps no empty values: a placeholder stands for "none". */
const NONE = new Set(["", "-", "none", "null", "[]"]);
const valueOf = (raw: string | null) =>
  raw && !NONE.has(raw.trim().toLowerCase()) ? raw.trim() : null;

export async function whatsappConfig(): Promise<WhatsAppConfig> {
  const [on, number, waba, who] = await Promise.all([
    enabled.get(),
    phoneNumberId.get(),
    wabaId.get(),
    members.get(),
  ]);
  const id = valueOf(number);
  return {
    enabled: on?.trim().toLowerCase() === "true" && id !== null,
    phoneNumberId: id,
    wabaId: valueOf(waba),
    members: (valueOf(who) ?? "")
      .split(/[\s,;]+/)
      .map((entry) => entry.trim().toLowerCase())
      .filter(Boolean),
  };
}

/** Tests only: forget every cached parameter and secret. */
export function resetWhatsAppConfig(): void {
  for (const secret of [
    phoneNumberId,
    wabaId,
    members,
    enabled,
    metaAppSecret,
    webhookVerifyToken,
    whatsappToken,
  ]) {
    secret.reset();
  }
}

// --- The webhook --------------------------------------------------------------

/** Same length, same bytes, compared in constant time. */
function safeEqual(a: string, b: string): boolean {
  const left = Buffer.from(a);
  const right = Buffer.from(b);
  return left.length === right.length && timingSafeEqual(left, right);
}

/**
 * Whether `signature` (the `X-Hub-Signature-256` header, `sha256=<hex>`) is
 * the HMAC-SHA256 of the request's raw bytes under our app secret. Anything
 * else didn't come from Meta.
 */
export function validSignature(
  rawBody: Buffer,
  signature: string | undefined,
  appSecret: string,
): boolean {
  if (!signature?.startsWith("sha256=")) return false;
  const expected = createHmac("sha256", appSecret).update(rawBody).digest("hex");
  return safeEqual(signature.slice("sha256=".length).toLowerCase(), expected);
}

/** Meta's `GET` when the webhook is registered: the challenge to echo, or `null` to refuse. */
export function verifyChallenge(
  query: Record<string, string | undefined>,
  verifyToken: string,
): string | null {
  const token = query["hub.verify_token"];
  const challenge = query["hub.challenge"];
  if (query["hub.mode"] !== "subscribe" || !token || !challenge) return null;
  return safeEqual(token, verifyToken) ? challenge : null;
}

/** One message someone sent us, as the worker needs it. */
export interface InboundMessage {
  wamid: string;
  /** Our number's id it arrived on. */
  phoneNumberId: string;
  /** Who wrote. */
  waId: string;
  name?: string;
  /** Epoch ms (WhatsApp's own clock). */
  at: number;
  type: string;
  /** A text message's text. */
  text?: string;
  /** The WhatsApp id of the message this one answers (they swiped on it). */
  quotedWamid?: string;
  /** A photo, voice note, video or document: Meta's id of the file, to download it. */
  media?: { id: string; mimeType?: string; filename?: string };
  /** What they wrote under a photo, video or document. */
  caption?: string;
}

/** The kinds of message that carry a file. */
const MEDIA_TYPES = new Set(["image", "audio", "video", "document", "sticker"]);

/** A delivery report of something we sent (shown from the next phase on). */
export interface StatusUpdate {
  wamid: string;
  phoneNumberId: string;
  status: string;
  errorCode?: number;
}

const str = (value: unknown) => (typeof value === "string" && value ? value : undefined);
const list = (value: unknown) => (Array.isArray(value) ? (value as Record<string, unknown>[]) : []);

/**
 * The messages and delivery reports of a webhook delivery, whatever else it
 * carries. A delivery can batch several numbers, contacts and messages.
 */
export function parseWebhook(body: unknown): {
  messages: InboundMessage[];
  statuses: StatusUpdate[];
} {
  const messages: InboundMessage[] = [];
  const statuses: StatusUpdate[] = [];
  const root = body as { object?: unknown; entry?: unknown } | null;
  if (root?.object !== "whatsapp_business_account") return { messages, statuses };
  for (const entry of list(root.entry)) {
    for (const change of list(entry.changes)) {
      if (change.field !== "messages") continue;
      const value = (change.value ?? {}) as Record<string, unknown>;
      const number = str((value.metadata as Record<string, unknown> | undefined)?.phone_number_id);
      if (!number) continue;
      const names = new Map<string, string>();
      for (const contact of list(value.contacts)) {
        const name = str((contact.profile as Record<string, unknown> | undefined)?.name);
        const id = str(contact.wa_id);
        if (id && name) names.set(id, name);
      }
      for (const message of list(value.messages)) {
        const wamid = str(message.id);
        const from = str(message.from);
        if (!wamid || !from || !/^\d{5,20}$/.test(from)) continue;
        const seconds = Number(message.timestamp);
        const type = str(message.type) ?? "unknown";
        const text = str((message.text as Record<string, unknown> | undefined)?.body);
        const quoted = str((message.context as Record<string, unknown> | undefined)?.id);
        const file = MEDIA_TYPES.has(type)
          ? (message[type] as Record<string, unknown> | undefined)
          : undefined;
        const mediaId = str(file?.id);
        const mimeType = str(file?.mime_type);
        const filename = str(file?.filename);
        const caption = str(file?.caption);
        messages.push({
          wamid,
          phoneNumberId: number,
          waId: from,
          ...(names.has(from) && { name: names.get(from) }),
          at: Number.isFinite(seconds) && seconds > 0 ? seconds * 1000 : Date.now(),
          type,
          ...(type === "text" && text !== undefined && { text }),
          ...(quoted && { quotedWamid: quoted }),
          ...(mediaId && {
            media: { id: mediaId, ...(mimeType && { mimeType }), ...(filename && { filename }) },
          }),
          ...(caption && { caption }),
        });
      }
      for (const status of list(value.statuses)) {
        const wamid = str(status.id);
        const state = str(status.status);
        if (!wamid || !state) continue;
        const code = Number(list(status.errors)[0]?.code);
        statuses.push({
          wamid,
          phoneNumberId: number,
          status: state,
          ...(Number.isFinite(code) && { errorCode: code }),
        });
      }
    }
  }
  return { messages, statuses };
}

// --- Idempotency ---------------------------------------------------------------

const table = () => requireEnv("WHATSAPP_TABLE");
/** Meta retries a delivery for days; a week covers it. */
export const CLAIM_TTL_SECONDS = 7 * 24 * 60 * 60;

/**
 * Takes a WhatsApp message id for processing. `false`: it was taken before
 * (Meta delivered it again, or two deliveries raced), so it must not be
 * posted twice.
 */
export async function claimMessage(wamid: string, now: number): Promise<boolean> {
  try {
    await ddb.send(
      new PutCommand({
        TableName: table(),
        Item: {
          id: `msg#${wamid}`,
          claimedAt: now,
          expiresAt: Math.floor(now / 1000) + CLAIM_TTL_SECONDS,
        },
        ConditionExpression: "attribute_not_exists(id)",
      }),
    );
    return true;
  } catch (err) {
    if (err instanceof ConditionalCheckFailedException) return false;
    throw err;
  }
}

/** Lets a message be taken again: its processing failed, and the retry must not skip it. */
export async function releaseMessage(wamid: string): Promise<void> {
  await ddb.send(new DeleteCommand({ TableName: table(), Key: { id: `msg#${wamid}` } }));
}

/**
 * Remembers which of our messages a WhatsApp id is (sent from here), so its
 * delivery reports find it. Kept a month.
 */
export async function recordSent(
  wamid: string,
  message: { channelId: string; sk: string },
  now: number,
): Promise<void> {
  await ddb.send(
    new PutCommand({
      TableName: table(),
      Item: {
        id: `out#${wamid}`,
        channelId: message.channelId,
        sk: message.sk,
        expiresAt: Math.floor(now / 1000) + 30 * 24 * 60 * 60,
      },
    }),
  );
}

// --- A contact's channel ---------------------------------------------------------

/**
 * Who sees the WhatsApp conversations: the configured people (emails or user
 * ids) who have an account, never a guest. With nobody configured, or none
 * of them found, the admins: a conversation is never left with no one in it.
 */
export async function resolveMembers(configured: string[]): Promise<string[]> {
  const wanted = new Set(configured);
  const chosen: string[] = [];
  const admins: string[] = [];
  const pages = paginateScan(
    { client: ddb },
    {
      TableName: tables.users,
      ProjectionExpression: "userId, email, #role",
      ExpressionAttributeNames: { "#role": "role" },
    },
  );
  for await (const page of pages) {
    for (const item of page.Items ?? []) {
      const userId = String(item.userId);
      const email = typeof item.email === "string" ? item.email.toLowerCase() : "";
      if (item.role === "guest") continue;
      if (item.role === "admin") admins.push(userId);
      if (wanted.has(userId.toLowerCase()) || (email && wanted.has(email))) chosen.push(userId);
    }
  }
  return [...new Set(chosen.length > 0 ? chosen : admins)].sort(compareIds);
}

/** "Ana Pérez · +593991234567", or the number alone. */
export const whatsappChannelName = (waId: string, name?: string) =>
  name?.trim() ? `${name.trim().slice(0, 40)} · ${formatWaNumber(waId)}` : formatWaNumber(waId);

/**
 * The channel of the conversation between our number and theirs, created the
 * first time they write. Its id is made of both numbers, so the same pair is
 * always the same channel and another of our numbers is another one. Each
 * message also brings it up to date: their profile name, when they last
 * wrote (the 24-hour window) and who sees it (the configured members now).
 * @returns the channel as it stands, and whether this call created it.
 */
export async function ensureContactChannel(
  message: Pick<InboundMessage, "phoneNumberId" | "waId" | "name" | "at">,
  memberIds: string[],
): Promise<{ channel: Channel; created: boolean }> {
  const channelId = whatsappChannelId(message.phoneNumberId, message.waId);
  const { Item } = await ddb.send(
    new GetCommand({ TableName: tables.channels, Key: { channelId } }),
  );
  if (!Item) {
    const channel: Channel = {
      channelId,
      name: whatsappChannelName(message.waId, message.name),
      slug: `whatsapp-${message.phoneNumberId}-${message.waId}`,
      type: "private",
      createdBy: "whatsapp",
      createdAt: Date.now(),
      archived: false,
      members: memberIds,
      whatsapp: {
        waId: message.waId,
        phoneNumberId: message.phoneNumberId,
        ...(message.name && { name: message.name }),
        lastInboundAt: message.at,
      },
    };
    try {
      await ddb.send(
        new PutCommand({
          TableName: tables.channels,
          Item: channel,
          ConditionExpression: "attribute_not_exists(channelId)",
        }),
      );
      return { channel, created: true };
    } catch (err) {
      // Two of their messages at once: the other one made it; bring it up to date below.
      if (!(err instanceof ConditionalCheckFailedException)) throw err;
    }
  } else if ((Item as Channel).whatsapp?.waId !== message.waId) {
    // The id is ours alone; a row under it that isn't this contact's is never written to.
    throw new Error(`channel ${channelId} isn't a WhatsApp conversation`);
  }
  const current = Item as Channel | undefined;
  const lastInboundAt = Math.max(message.at, current?.whatsapp?.lastInboundAt ?? 0);
  const name = message.name ?? current?.whatsapp?.name;
  const { Attributes } = await ddb.send(
    new UpdateCommand({
      TableName: tables.channels,
      Key: { channelId },
      UpdateExpression: "SET whatsapp = :whatsapp, members = :members",
      ConditionExpression: "attribute_exists(channelId)",
      ExpressionAttributeValues: {
        ":whatsapp": {
          waId: message.waId,
          phoneNumberId: message.phoneNumberId,
          ...(name && { name }),
          lastInboundAt,
        },
        // An archived or emptied list never locks everyone out: the configured people, again.
        ":members": memberIds,
      },
      ReturnValues: "ALL_NEW",
    }),
  );
  return { channel: Attributes as Channel, created: false };
}

// --- Sending --------------------------------------------------------------------

/** Meta's code for "this number isn't one of the test number's verified recipients". */
export const RECIPIENT_NOT_ALLOWED = 131030;
/** Meta's code for "more than 24 hours since they wrote": its own check of the window. */
export const REENGAGEMENT_REQUIRED = 131047;

/**
 * Sends a text to `to` from OUR number `fromPhoneNumberId`.
 * @returns WhatsApp's id of the message. Throws `MetaError` (its `code` says why).
 */
export async function sendWhatsAppText(
  opts: { fromPhoneNumberId: string; to: string; text: string; token: string },
  fetchImpl: typeof fetch = fetch,
): Promise<string> {
  const { data } = await graphPost<{ messages?: Array<{ id?: string }> }>(
    `${opts.fromPhoneNumberId}/messages`,
    {
      messaging_product: "whatsapp",
      recipient_type: "individual",
      to: opts.to,
      type: "text",
      text: { preview_url: false, body: opts.text },
    },
    opts.token,
    fetchImpl,
  );
  const wamid = data.messages?.[0]?.id;
  if (!wamid) throw new MetaError("WhatsApp accepted the message without an id", 0, 200, false);
  return wamid;
}

/**
 * Sends an approved template (the only thing WhatsApp lets us send outside
 * the 24 hours), with no variables. @returns WhatsApp's id of the message.
 */
export async function sendWhatsAppTemplate(
  opts: { fromPhoneNumberId: string; to: string; name: string; language: string; token: string },
  fetchImpl: typeof fetch = fetch,
): Promise<string> {
  const { data } = await graphPost<{ messages?: Array<{ id?: string }> }>(
    `${opts.fromPhoneNumberId}/messages`,
    {
      messaging_product: "whatsapp",
      recipient_type: "individual",
      to: opts.to,
      type: "template",
      template: { name: opts.name, language: { code: opts.language } },
    },
    opts.token,
    fetchImpl,
  );
  const wamid = data.messages?.[0]?.id;
  if (!wamid) throw new MetaError("WhatsApp accepted the template without an id", 0, 200, false);
  return wamid;
}

/** The largest file taken from WhatsApp (its own limit is 16 MB for media, more for documents). */
export const MAX_WHATSAPP_MEDIA_BYTES = 25 * 1024 * 1024;

/**
 * Downloads a file someone sent us: Meta gives a short-lived address for its
 * id, readable only with the token. Throws `MetaError`; code `413` (ours)
 * when it is larger than `MAX_WHATSAPP_MEDIA_BYTES`.
 */
export async function fetchWhatsAppMedia(
  mediaId: string,
  token: string,
  fetchImpl: typeof fetch = fetch,
): Promise<{ bytes: Uint8Array; contentType: string }> {
  const { data } = await graphGet<{ url?: string; mime_type?: string; file_size?: number }>(
    mediaId,
    {},
    token,
    fetchImpl,
  );
  if (!data.url) throw new MetaError("WhatsApp gave no address for the file", 0, 200, false);
  const tooBig = () => new MetaError("file too large", 413, 413, false);
  if ((data.file_size ?? 0) > MAX_WHATSAPP_MEDIA_BYTES) throw tooBig();
  let response: Response;
  try {
    response = await fetchImpl(data.url, {
      headers: { authorization: `Bearer ${token}` },
      signal: AbortSignal.timeout(3 * GRAPH_TIMEOUT_MS),
    });
  } catch {
    throw new MetaError("the file couldn't be downloaded", 0, 0, false);
  }
  if (!response.ok) throw new MetaError(`HTTP ${response.status}`, 0, response.status, false);
  const bytes = new Uint8Array(await response.arrayBuffer());
  if (bytes.length === 0) throw new MetaError("the file is empty", 0, 200, false);
  if (bytes.length > MAX_WHATSAPP_MEDIA_BYTES) throw tooBig();
  const contentType = (data.mime_type ?? response.headers.get("content-type") ?? "")
    .split(";")[0]
    ?.trim();
  return { bytes, contentType: contentType || "application/octet-stream" };
}

/**
 * Marks a message they sent us as read (their blue ticks): how a linked
 * person sees that what they wrote was posted.
 */
export async function markWhatsAppRead(
  opts: { fromPhoneNumberId: string; wamid: string; token: string },
  fetchImpl: typeof fetch = fetch,
): Promise<void> {
  await graphPost(
    `${opts.fromPhoneNumberId}/messages`,
    { messaging_product: "whatsapp", status: "read", message_id: opts.wamid },
    opts.token,
    fetchImpl,
  );
}

export { whatsappContactName };
