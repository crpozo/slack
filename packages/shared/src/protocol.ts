import * as z from "zod";
import { schema } from "./schema";
import type { AiNotes } from "./callNotes";
import { compareIds, GENERAL_CHANNEL_ID } from "./ids";
import type { Role } from "./roles";
import type { Board, Task, TaskStatus } from "./tasks";
import type { CalendarPushEvent } from "./calendar";
import type { Recurrence } from "./recurrence";
import type { VaultCard } from "./vault";
import type { WhatsAppContact, WhatsAppMessageInfo } from "./whatsapp";
import type { MusicUpdatedEvent } from "./music";
import type { TimeLogUpdatedEvent } from "./timelog";

// ---------------------------------------------------------------------------
// Limits & constants
// ---------------------------------------------------------------------------

/**
 * A message's text (Phase 55: 10,000 characters, was 4,000, so a long brief
 * pasted from a doc fits). Also capped in bytes (`MAX_TEXT_BYTES`): a frame on
 * the WebSocket API must stay under 32 KB, and emoji take 4 bytes each.
 */
export const MAX_TEXT_LENGTH = 10_000;
/** UTF-8 bytes a message's text may take (see `MAX_TEXT_LENGTH`). */
export const MAX_TEXT_BYTES = 24_000;

/** Whether `text` is over either limit (the composer says so instead of failing to send). */
export function textTooLong(text: string): boolean {
  return text.length > MAX_TEXT_LENGTH || new TextEncoder().encode(text).length > MAX_TEXT_BYTES;
}
export const MAX_ATTACHMENT_SIZE = 500 * 1024 * 1024; // 500 MB (videos, datasets)
export const MAX_ATTACHMENTS_PER_MESSAGE = 10;
/** Channel slug: what names must be unique on (see `slugifyChannelName`). */
export const CHANNEL_NAME_PATTERN = /^[a-z0-9-]{1,32}$/;
/** Human-readable channel name ("Web Design"), shown in the sidebar and header. */
export const MAX_CHANNEL_NAME_LENGTH = 40;
/** The one-liner under the channel's name in its header. */
export const MAX_CHANNEL_TOPIC_LENGTH = 120;
/** What the channel is for; may span lines. */
export const MAX_CHANNEL_DESCRIPTION_LENGTH = 500;
export const HISTORY_PAGE_SIZE = 50;
/**
 * Download URLs are signed against a quantized clock: every URL minted in the
 * same `PRESIGN_GET_WINDOW_SECONDS` window (by the same Lambda credentials) is
 * byte-identical, so the browser's cache keeps serving an image it already
 * has instead of re-fetching it under a fresh signature. Each URL stays valid
 * for `PRESIGN_GET_EXPIRES_SECONDS` from the start of its window: at least an
 * hour after the window ends.
 */
export const PRESIGN_GET_WINDOW_SECONDS = 2 * 60 * 60;
export const PRESIGN_GET_EXPIRES_SECONDS = 3 * 60 * 60;
/** @deprecated Kept for older clients' expectations; download URLs now last `PRESIGN_GET_EXPIRES_SECONDS`. */
export const PRESIGN_EXPIRES_SECONDS = PRESIGN_GET_EXPIRES_SECONDS;
/**
 * Stored on every upload (the presigned PUT signs it): keys are unique ULIDs,
 * so an object never changes and the browser may keep it for a year.
 */
export const ATTACHMENT_CACHE_CONTROL = "private, max-age=31536000, immutable";
/** Image previews: the longest side of the thumbnail the client uploads next to the original. */
export const THUMBNAIL_MAX_SIDE = 1280;
/** Largest dimension an attachment may declare (sanity bound, not a limit on the file). */
export const MAX_IMAGE_DIMENSION = 20_000;
/** Upload URLs: long enough for 500 MB on a slow connection. */
export const PRESIGN_PUT_EXPIRES_SECONDS = 30 * 60;
export const MAX_DISPLAY_NAME_LENGTH = 40;
export const MAX_EMOJI_LENGTH = 16;
export const MAX_INVITES_PER_REQUEST = 50;
/** SDP offers/answers are a few KB; API Gateway frames cap at 32 KB. */
export const MAX_SDP_LENGTH = 20_000;
export const MAX_ICE_CANDIDATE_LENGTH = 2048;
/** Keeps a batched `ice_candidates` signal under API Gateway's 32 KB frame. */
export const MAX_ICE_CANDIDATES_PER_SIGNAL = 10;

/** Route keys of the WebSocket API (`$request.body.action`). */
export const CLIENT_ACTIONS = [
  "message",
  "history",
  "channel",
  "presign",
  "typing",
  "user",
  "react",
  "call",
  "ping",
  "read",
  "edit",
  "pin",
] as const;
export type ClientActionName = (typeof CLIENT_ACTIONS)[number];

// ---------------------------------------------------------------------------
// Domain models
// ---------------------------------------------------------------------------

const channelId = /* @__PURE__ */ schema(() => z.string().min(1).max(256));
const requestId = /* @__PURE__ */ schema(() => z.string().min(1).max(64));

export const AttachmentSchema = /* @__PURE__ */ schema(() =>
  z.object({
    key: z.string().min(1).max(1024),
    name: z.string().min(1).max(255),
    size: z.number().int().positive().max(MAX_ATTACHMENT_SIZE),
    contentType: z.string().min(1).max(255),
    /** Voice messages: length in milliseconds, shown before the audio loads. */
    durationMs: z
      .number()
      .int()
      .positive()
      .max(60 * 60 * 1000)
      .optional(),
    /** Images: a downscaled copy (≤ `THUMBNAIL_MAX_SIDE`) uploaded next to the original. */
    thumbKey: z.string().min(1).max(1024).optional(),
    /** Images: pixel size of what the list shows (the thumbnail when there is one), for layout. */
    width: z.number().int().positive().max(MAX_IMAGE_DIMENSION).optional(),
    height: z.number().int().positive().max(MAX_IMAGE_DIMENSION).optional(),
  }),
);
/**
 * An attachment as stored and sent by clients, plus the signed download URLs
 * the server attaches to image, audio and video attachments on the way out
 * (`history.page`, `message.new`); never stored, never accepted from a client.
 */
export type Attachment = z.infer<typeof AttachmentSchema> & { url?: string; thumbUrl?: string };

/** Whether the server attaches download URLs to this attachment (shown inline in the list). */
export const isInlineAttachment = (a: Pick<Attachment, "contentType">) =>
  a.contentType.startsWith("image/") ||
  a.contentType.startsWith("audio/") ||
  a.contentType.startsWith("video/");

/** Longest quoted text kept with a reply. */
export const REPLY_PREVIEW_LENGTH = 140;

/**
 * Secret messages (passwords, API keys) expire 24 hours after they're sent:
 * hidden everywhere from then on, and deleted by DynamoDB (its TTL) soon after.
 */
export const SECRET_TTL_MS = 24 * 60 * 60 * 1000;

// ---------------------------------------------------------------------------
// Threads (Phase 23). A reply lives in its channel's partition under a sort
// key prefixed by its parent's: `thread#<parentSk>#<epochMs>#<ulid>`. Every
// top-level sort key starts with a digit, so replies sort after all of them:
// the channel's history is `sk < "thread#"`, a thread's is `begins_with`.
// ---------------------------------------------------------------------------
export const THREAD_SK_PREFIX = "thread#";
/** Prefix of every reply of the message with sort key `parentSk`. */
export const threadSkPrefix = (parentSk: string) => `${THREAD_SK_PREFIX}${parentSk}#`;
export const isThreadSk = (sk: string) => sk.startsWith(THREAD_SK_PREFIX);
/** How many repliers' avatars a parent carries (the newest ones). */
export const MAX_THREAD_AVATARS = 5;
/** What a secret looks like anywhere but its own body: previews, quotes, notifications. */
export const SECRET_PREVIEW = "🔒 Secret";

/**
 * When a secret expires (epoch ms): its TTL, and never later than
 * `SECRET_TTL_MS` after it was sent (secrets stored when the TTL was a week
 * expire on the 24-hour rule too). `undefined` for anything that isn't a secret.
 */
export function secretExpiresAt(
  message: Pick<Message, "expiresAt" | "createdAt">,
): number | undefined {
  if (message.expiresAt === undefined) return undefined;
  const stored = message.expiresAt * 1000;
  // A row without its creation time (never written so) keeps its own TTL.
  return Number.isFinite(message.createdAt)
    ? Math.min(stored, message.createdAt + SECRET_TTL_MS)
    : stored;
}

/** Gone (or about to be): DynamoDB deletes expired rows within a few days, so don't wait for it. */
export function isExpired(
  message: Pick<Message, "expiresAt" | "createdAt">,
  now = Date.now(),
): boolean {
  const at = secretExpiresAt(message);
  return at !== undefined && at <= now;
}

/** The quoted text of a reply: whitespace collapsed, cut at `REPLY_PREVIEW_LENGTH` with "…". */
export function replyPreview(text: string): string {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > REPLY_PREVIEW_LENGTH ? `${flat.slice(0, REPLY_PREVIEW_LENGTH - 1)}…` : flat;
}

/**
 * What a reply carries about the message it answers, copied by the server
 * when the reply is sent: renders without loading the original.
 */
export interface ReplySnapshot {
  messageId: string;
  sk: string;
  userId: string;
  /** Up to `REPLY_PREVIEW_LENGTH` chars of the original text, whitespace collapsed. */
  preview: string;
  hasAttachments: boolean;
  /**
   * The original was deleted (Phase 32): its copied text is gone from here
   * too (`preview` is "", `hasAttachments` false) and the quote says so.
   */
  deleted?: true;
}

/** `private` channels and `dm`s are visible only to their `members`. */
export type ChannelType = "public" | "private" | "dm";
export type ChannelVisibility = Extract<ChannelType, "public" | "private">;

/**
 * Where a channel's project stands (Phase 81): the sidebar shows it as a
 * colored dot after the channel's name, in whatever section it's listed.
 */
export const PROJECT_STATUSES = ["active", "standby", "completed"] as const;
export type ProjectStatus = (typeof PROJECT_STATUSES)[number];
export const DEFAULT_PROJECT_STATUS: ProjectStatus = "active";
/** A channel's status: `active` until someone says otherwise (older rows have none). */
export function projectStatusOf(channel: Pick<Channel, "projectStatus">): ProjectStatus {
  return channel.projectStatus ?? DEFAULT_PROJECT_STATUS;
}

/** A channel's project priority (Phase 84), in order: what the team works on first. */
export const CHANNEL_PRIORITIES = [
  { level: 1, label: "First" },
  { level: 2, label: "Second" },
  { level: 3, label: "Third" },
] as const;
export const channelPriorityLabel = (priority: number | undefined): string | null =>
  CHANNEL_PRIORITIES.find((p) => p.level === priority)?.label ?? null;

export interface Channel {
  channelId: string;
  /** Human-readable name as typed ("Web Design"); for DMs, the channel id. */
  name: string;
  /**
   * Unique, URL-safe form of `name` ("web-design"). Absent on channels created
   * before names became human-readable, whose `name` already is a slug.
   */
  slug?: string;
  type: ChannelType;
  createdBy: string;
  /** Epoch milliseconds. */
  createdAt: number;
  /**
   * Epoch ms of the newest message or reply (Phase 24): the sidebar orders
   * conversations by it. Kept by the server; clients bump it on `message.new`.
   * Absent on a conversation nobody has written in.
   */
  lastMessageAt?: number;
  archived: boolean;
  /** How many messages are pinned in it (Phase 38); absent when none ever were. */
  pinCount?: number;
  /** `private` and `dm` channels: user ids allowed to see the channel. */
  members?: string[];
  /** Short line shown in the channel header ("" or absent: none). */
  topic?: string;
  /** What the channel is for ("" or absent: none). */
  description?: string;
  /** A project channel: its work is tracked on `linkedBoardId` (Task Manager). */
  isProject?: boolean;
  /** The Kanban board of a project channel (`/app/tasks/<boardId>`). */
  linkedBoardId?: string;
  /**
   * Informational, not a project (Phase 53): news, tools, announcements. The
   * sidebar lists it in its own section (Knowledge), away from the project channels.
   * Absent: the app guesses from the name (see the web's `isInformational`).
   */
  informational?: boolean;
  /**
   * A marketing channel (Phase 80): the sidebar lists it under Marketing
   * (campaigns, content, leads), apart from the project channels.
   */
  marketing?: boolean;
  /**
   * How much its project matters right now (Phase 84): 1 first, 2 second, 3
   * third; absent or 0: none. A coloured bubble after its name, for everyone.
   */
  priority?: number;
  /**
   * Where its project stands (Phase 81); absent means `active`. Read it with
   * `projectStatusOf`.
   */
  projectStatus?: ProjectStatus;
  /**
   * A WhatsApp conversation (Phase 83): the person on the other side, and our
   * number it runs on. Written by the server only; what's sent in it goes to
   * their WhatsApp.
   */
  whatsapp?: WhatsAppContact;
  /**
   * Read watermarks: per user, the newest message `sk` they have seen (and
   * when). One row per channel, however many messages: a message is read by
   * someone iff their watermark is >= its `sk` (sort keys order by time).
   */
  reads?: Record<string, ReadMark>;
}

export interface ReadMark {
  sk: string;
  /** Epoch milliseconds. */
  at: number;
}

/** Everyone (but the author) whose watermark covers `message`, sorted. */
export function readBy(message: Pick<Message, "sk" | "userId">, reads: Channel["reads"]): string[] {
  if (!reads) return [];
  return Object.entries(reads)
    .filter(([userId, mark]) => userId !== message.userId && mark.sk >= message.sk)
    .map(([userId]) => userId)
    .sort(compareIds);
}

export const MESSAGE_KINDS = ["meeting", "ai_notes", "vault", "system"] as const;
export type MessageKind = (typeof MESSAGE_KINDS)[number];

/**
 * Phase 63: a line the server writes into a conversation when its members
 * change (`kind: "system"`), in the same transaction as the change. Clients
 * render it small, centered and gray, naming people as they're called now
 * (`systemNoteText`); its `text` is the same line with the names at the time,
 * for previews, search and older clients. Never edited, reacted to or quoted.
 */
export const SYSTEM_EVENTS = ["member_removed", "members_added"] as const;
export type SystemEvent = (typeof SYSTEM_EVENTS)[number];

export interface SystemNote {
  event: SystemEvent;
  /** Who was removed or added. */
  userIds: string[];
  /** Who did it. */
  by: string;
}

/** "a", "a and b", "a, b and c". */
function listNames(names: string[]): string {
  if (names.length <= 1) return names[0] ?? "";
  return `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

/**
 * The line a system note reads: "@Luis was removed from the channel by Ana",
 * "@Luis and @Eva were added to the channel by Ana", "@Ana left the channel".
 */
export function systemNoteText(note: SystemNote, nameOf: (userId: string) => string): string {
  const who = listNames(note.userIds.map((id) => `@${nameOf(id)}`));
  const plural = note.userIds.length > 1;
  const self = note.userIds.length === 1 && note.userIds[0] === note.by;
  if (note.event === "member_removed") {
    return self
      ? `${who} left the channel`
      : `${who} was removed from the channel by ${nameOf(note.by)}`;
  }
  return self
    ? `${who} joined the channel`
    : `${who} ${plural ? "were" : "was"} added to the channel by ${nameOf(note.by)}`;
}

/** What a "meeting scheduled" message carries (see `Message.meeting`). */
export interface MeetingCard {
  /** The calendar event this card points at. */
  eventId: string;
  title: string;
  description: string;
  /** A DM meeting is scheduled timed; the organizer may make it all-day later. */
  allDay: boolean;
  /** Epoch ms. */
  startAt: number;
  endAt: number;
  /** Inclusive `YYYY-MM-DD` bounds; only when `allDay`. */
  startDate?: string;
  endDate?: string;
  /** Both people of the DM (and anyone invited since), sorted. */
  participants: string[];
  /** Phase 34: a series; the app shows its next meeting. */
  recurrence?: Recurrence;
  /** Cancelled dates of the series. */
  exceptions?: string[];
  /** The meeting was deleted (Phase 34): the card stays, marked cancelled. */
  cancelled?: boolean;
}

export interface Message {
  messageId: string;
  channelId: string;
  /** Sort key: `${epochMs}#${ulid}`. */
  sk: string;
  userId: string;
  userEmail: string;
  text: string;
  attachments: Attachment[];
  /**
   * Phase 58: what a voice message says, written by the server the first time
   * someone asks (`POST /messages/{channelId}/{sk}/transcribe`, Whisper) and
   * kept, so nobody pays for it twice. `""`: no speech was heard. Absent until
   * someone asks; never accepted from a client.
   */
  transcript?: string;
  /** Epoch milliseconds. */
  createdAt: number;
  /** emoji → user ids who reacted with it (absent or empty when none). */
  reactions?: Record<string, string[]>;
  /** Set when this message answers another one in the same channel. */
  replyTo?: ReplySnapshot;
  /** The author changed the text after sending (`editedAt`: epoch ms of the last edit). */
  isEdited?: boolean;
  editedAt?: number;
  /**
   * Who has read it, for the UI. Derived by clients from the channel's read
   * watermarks (`readBy()`): never stored per message.
   */
  readBy?: string[];
  /**
   * The sender's id for this send (stored, so a retry of the same message is
   * recognized, and a reloaded history settles a "failed" optimistic copy).
   */
  clientId?: string;
  /**
   * A password or API key: shown masked until the reader reveals it, never
   * quoted or previewed, can't be edited, and deleted after `SECRET_TTL_MS`.
   */
  isSecret?: true;
  /** Absent for ordinary messages; `"meeting"` renders `meeting` as a card. */
  kind?: MessageKind;
  /** Phase 63: what a `kind: "system"` line says (members removed or added). */
  system?: SystemNote;
  /** A thread reply: the parent message's id and sort key (see `threadSkPrefix`). */
  parentId?: string;
  parentSk?: string;
  /** A parent with replies: counters kept by the server when replies are written. */
  replyCount?: number;
  /** Epoch ms of the newest reply. */
  lastReplyAt?: number;
  /** Up to `MAX_THREAD_AVATARS` people who replied, newest last. */
  replyUserIds?: string[];
  /**
   * A meeting scheduled from this conversation (Phase 21): the calendar event
   * as it stands, written by the server (the `message` action never accepts
   * it) and rewritten whenever the organizer edits the meeting, announced as
   * `message.updated` (Phase 23.1). The event itself is the source of truth;
   * the card's button opens it. Cards can't be edited by hand.
   */
  meeting?: MeetingCard;
  /**
   * AI notes of a call in this conversation (Phase 28): written by the server
   * (pending at once, then the summary), never accepted from the `message`
   * action, never editable by hand.
   */
  aiNotes?: AiNotes;
  /**
   * A Vault secret shared in this conversation (Phase 45, `/secret`): its
   * name and id, never the password, which members reveal from the Vault.
   * Written by the server only, never editable by hand.
   */
  vault?: VaultCard;
  /**
   * Phase 83: it came from, or was sent to, WhatsApp. Written by the server
   * only, never accepted from the `message` action.
   */
  whatsapp?: WhatsAppMessageInfo;
  /**
   * Written by its author from their own WhatsApp (the remote control,
   * BLUEPRINT 6): an ordinary message of theirs, marked. Set by the server
   * only, never accepted from the `message` action.
   */
  via?: "whatsapp";
  /** DynamoDB TTL (epoch **seconds**): set by the server on secret messages only. */
  expiresAt?: number;
  /**
   * Deleted while it had thread replies (Phase 32): kept as a tombstone so
   * the thread stays reachable. Its text, files and reactions are gone; it
   * reads "This message was deleted". Messages without replies are removed
   * outright (`message.deleted`).
   */
  deletedAt?: number;
  /** Pinned to its channel (Phase 38): when (epoch ms) and by whom. */
  pinnedAt?: number;
  pinnedBy?: string;
}

/**
 * Who may delete a message (Phase 32): its author, or a workspace admin
 * moderating. Never twice (a tombstone stays), never a message still being
 * sent.
 */
export function canDeleteMessage(
  message: Pick<Message, "userId" | "deletedAt">,
  userId: string,
  role: Role | undefined,
): boolean {
  if (message.deletedAt) return false;
  return message.userId === userId || role === "admin";
}

export interface UserProfile {
  userId: string;
  email: string;
  /** Primary identifier in the UI; defaults to the local part of the email. */
  displayName: string;
  /** Epoch milliseconds. */
  updatedAt: number;
  /** Absent for rows written before roles existed: a member. */
  role?: Role;
}

/** Whether `userId` may see `channel`: public channels are open, others need membership. */
export function isChannelMember(
  channel: Pick<Channel, "type" | "members">,
  userId: string,
): boolean {
  return channel.type === "public" || (channel.members ?? []).includes(userId);
}

/**
 * Whether someone may see `channel`, by role (Phase 55). Externals (guests)
 * see only the private channels they were invited to: never a public channel,
 * a DM or anything else of the team's. Everyone else: `isChannelMember`.
 * The server decides every channel read and delivery with this.
 */
export function canSeeChannel(
  channel: Pick<Channel, "type" | "members">,
  userId: string,
  role: Role | undefined,
): boolean {
  if (role === "guest") {
    return channel.type === "private" && (channel.members ?? []).includes(userId);
  }
  return isChannelMember(channel, userId);
}

/**
 * Who may invite people to a private channel, or remove them (Phase 55): its
 * creator or an admin, members of it; never a guest, never another kind of
 * conversation. Externals can only come in this way.
 */
export function canManageMembers(
  channel: Pick<Channel, "channelId" | "type" | "createdBy" | "members">,
  userId: string,
  role: Role | undefined,
): boolean {
  if (channel.type !== "private" || role === "guest") return false;
  if (!(channel.members ?? []).includes(userId)) return false;
  return channel.createdBy === userId || role === "admin";
}

/**
 * Lowercase, hyphenated, accent-free form of a channel name (`^[a-z0-9-]{1,32}$`
 * when non-empty): "Diseño Web!" → "diseno-web". Uniqueness is checked on this.
 */
export function slugifyChannelName(input: string): string {
  const collapsed = input
    .trim()
    .toLowerCase()
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/^#/, "")
    .replace(/[\s_]+/g, "-")
    .replace(/[^a-z0-9-]/g, "")
    .replace(/-+/g, "-");
  return trimHyphens(trimHyphens(collapsed).slice(0, 32));
}

/** Strips leading/trailing hyphens without a regex (`-+$` backtracks super-linearly). */
function trimHyphens(value: string): string {
  let start = 0;
  let end = value.length;
  while (start < end && value[start] === "-") start++;
  while (end > start && value[end - 1] === "-") end--;
  return value.slice(start, end);
}

/** A channel's slug, also for rows from before `slug` existed. */
export const channelSlug = (channel: Pick<Channel, "name" | "slug">): string =>
  channel.slug ?? slugifyChannelName(channel.name);

/**
 * Channels from before Phase 7 (no `slug`) or without a usable creator: any
 * member may delete them, so old test data can be cleaned up.
 */
export function isLegacyChannel(channel: Pick<Channel, "type" | "slug" | "createdBy">): boolean {
  return channel.type !== "dm" && (!channel.slug || !channel.createdBy?.trim());
}

/**
 * Who may delete `channel`: never `#general`; either member of a DM; a
 * channel's creator — or any member when the channel is legacy or its creator
 * isn't a known user (`creatorKnown`, checked against the users directory).
 */
export function canDeleteChannel(
  channel: Pick<Channel, "channelId" | "type" | "slug" | "createdBy" | "members">,
  userId: string,
  creatorKnown: boolean,
  role?: Role,
): boolean {
  // `#general` (Phase 54): admins only; it isn't recreated, the app moves on to another channel.
  if (channel.channelId === GENERAL_CHANNEL_ID) return role === "admin";
  if (!isChannelMember(channel, userId)) return false;
  if (channel.type === "dm" || channel.createdBy === userId) return true;
  return isLegacyChannel(channel) || !creatorKnown;
}

/** What the channel permission rules read. */
type ChannelRuleFields = Pick<Channel, "channelId" | "type" | "createdBy" | "members">;

/**
 * Who may edit `channel`'s topic and description: its creator or an admin (a
 * member of it); `#general` (created by the system) only by admins; never a DM.
 */
export function canEditChannel(
  channel: ChannelRuleFields,
  userId: string,
  role: Role | undefined,
): boolean {
  if (channel.type === "dm" || !isChannelMember(channel, userId)) return false;
  return channel.createdBy === userId || role === "admin";
}

/**
 * Who may set `channel`'s project status (the sidebar's dot): anyone on the
 * team who is in it (a public channel: everyone). Never a DM, never a guest.
 */
export function canSetProjectStatus(
  channel: ChannelRuleFields,
  userId: string,
  role: Role | undefined,
): boolean {
  return channel.type !== "dm" && role !== "guest" && isChannelMember(channel, userId);
}

/**
 * Who may turn the Task Manager on for `channel` (mark it a project and link
 * or create its board) while it has none yet: anyone on the team who is in
 * it, like the project status. Changing the linked board or turning it off
 * stays with its creator or an admin (`canEditChannel`).
 */
export function canSetUpProject(
  channel: ChannelRuleFields & Pick<Channel, "isProject" | "linkedBoardId">,
  userId: string,
  role: Role | undefined,
): boolean {
  if (channel.isProject && channel.linkedBoardId) return false;
  return canSetProjectStatus(channel, userId, role);
}

/** Who may rename `channel`: its creator or an admin (a member of it); never `#general` or a DM. */
export function canRenameChannel(
  channel: ChannelRuleFields,
  userId: string,
  role: Role | undefined,
): boolean {
  if (channel.channelId === GENERAL_CHANNEL_ID || channel.type === "dm") return false;
  if (!isChannelMember(channel, userId)) return false;
  return channel.createdBy === userId || role === "admin";
}

/**
 * Who may archive or restore a channel (Phase 32): the same people who may
 * rename it (its creator or an admin), never `#general` or a DM. Its own
 * name so the two rules can part ways without touching their callers.
 */
export function canArchiveChannel(
  channel: ChannelRuleFields,
  userId: string,
  role: Role | undefined,
): boolean {
  return canRenameChannel(channel, userId, role);
}

// ---------------------------------------------------------------------------
// Client → server actions
// ---------------------------------------------------------------------------

export const MessageActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("message"),
    channelId,
    text: z
      .string()
      .max(MAX_TEXT_LENGTH)
      .refine((t) => !textTooLong(t), "text is too long"),
    attachments: z.array(AttachmentSchema).max(MAX_ATTACHMENTS_PER_MESSAGE).optional(),
    clientId: z.string().min(1).max(64),
    /** A secret (text only): stored with a 24-hour TTL and shown masked. */
    isSecret: z.boolean().optional(),
    /** Answers this message of the same channel (the server copies a snapshot of it). */
    replyTo: z
      .object({ messageId: z.string().min(1).max(64), sk: z.string().min(1).max(128) })
      .optional(),
    /** A reply in the thread of this top-level message of the same channel. */
    thread: z
      .object({ messageId: z.string().min(1).max(64), sk: z.string().min(1).max(128) })
      .optional(),
  }),
);

export const HistoryActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("history"),
    channelId,
    cursor: z.string().min(1).max(2048).optional(),
    /** The replies of this message (oldest first) instead of the channel's messages. */
    thread: z
      .object({ messageId: z.string().min(1).max(64), sk: z.string().min(1).max(128) })
      .optional(),
    /** Echoed in the error, if any: tells a history fetched ahead from one someone opened. */
    requestId: z.string().min(1).max(64).optional(),
  }),
);

export const ChannelListActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("channel"),
    op: z.literal("list"),
  }),
);

/** Trimmed, 1–40 chars, no control characters, and must yield a non-empty slug. */
export const ChannelNameSchema = /* @__PURE__ */ schema(() =>
  z
    .string()
    .trim()
    .min(1)
    .max(MAX_CHANNEL_NAME_LENGTH)
    .refine((v) => !/\p{Cc}/u.test(v), "channel name cannot contain control characters")
    .refine(
      (v) => slugifyChannelName(v).length > 0,
      "channel name needs at least one letter or number",
    ),
);

/**
 * The board of a project channel: link one the caller can see, or have the
 * server create one named after the channel (in the same transaction as the
 * channel, so neither exists without the other).
 */
export const ProjectBoardSchema = /* @__PURE__ */ schema(() =>
  z.discriminatedUnion("mode", [
    z.object({ mode: z.literal("link"), boardId: z.string().min(1).max(128) }),
    z.object({ mode: z.literal("create") }),
  ]),
);
export type ProjectBoard = z.infer<typeof ProjectBoardSchema>;

export const ChannelCreateActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("channel"),
    op: z.literal("create"),
    /** Human-readable; the server derives the unique slug from it. */
    name: ChannelNameSchema,
    /** Defaults to `private`: only the creator (and later invitees) can see it. */
    visibility: z.enum(["public", "private"]).default("private"),
    /** Marks the channel as a project; `board` says which board (required then). */
    isProject: z.boolean().default(false),
    board: ProjectBoardSchema.optional(),
    /** Echoed in the creator's `channel.created`, or in the error if it fails. */
    requestId: z.string().min(1).max(64).optional(),
  }),
);

export const ChannelDmActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("channel"),
    op: z.literal("dm"),
    withUserId: z.string().min(1).max(128),
    /**
     * Echoed on the reply (`channel.dm_opened`, or an `error` such as
     * USER_NOT_FOUND when the person's account is gone), so the client can
     * settle the open instead of waiting on a conversation that never comes.
     */
    requestId: z.string().min(1).max(64).optional(),
  }),
);

/** Cognito `sub`s; `_` is excluded because DM ids are `dm_<a>_<b>`. */
export const UserIdSchema = /* @__PURE__ */ schema(() =>
  z
    .string()
    .min(1)
    .max(128)
    .regex(/^[^_\s]+$/, "user ids cannot contain '_' or whitespace"),
);
const userId = UserIdSchema;

export const ChannelInviteActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("channel"),
    op: z.literal("invite"),
    channelId,
    userIds: z.array(userId).min(1).max(MAX_INVITES_PER_REQUEST),
  }),
);

/**
 * Removes someone from a private channel (Phase 55): what takes an external's
 * access away. Its creator or an admin (`canManageMembers`); never the creator.
 */
export const ChannelRemoveActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("channel"),
    op: z.literal("remove"),
    channelId,
    userId,
  }),
);

/** Invites someone to a private channel by email (Phase 55): a new address becomes an external. */
export const InviteByEmailSchema = /* @__PURE__ */ schema(() =>
  z.object({
    email: z.string().trim().toLowerCase().pipe(z.email().max(254)),
  }),
);
export type InviteByEmailInput = z.infer<typeof InviteByEmailSchema>;

/**
 * Deletes a channel (its creator only; never `#general`) or a DM (either member),
 * together with its messages.
 */
export const ChannelDeleteActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("channel"),
    op: z.literal("delete"),
    channelId,
  }),
);

/**
 * Renames a channel (its creator or an admin; never `#general`). The slug, and
 * so the channel id, stays: links and history keep working.
 */
/** Older clients' rename; same as `update` with only a name. */
export const ChannelRenameActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("channel"),
    op: z.literal("rename"),
    channelId,
    name: ChannelNameSchema,
  }),
);

/** Edits the given fields (at least one); `""` clears the topic or description. */
export const ChannelUpdateActionSchema = /* @__PURE__ */ schema(() =>
  z
    .object({
      action: z.literal("channel"),
      op: z.literal("update"),
      channelId,
      name: ChannelNameSchema.optional(),
      topic: z
        .string()
        .trim()
        .max(MAX_CHANNEL_TOPIC_LENGTH)
        .refine((v) => !/\p{Cc}/u.test(v), "topic cannot contain control characters")
        .optional(),
      description: z
        .string()
        .trim()
        .max(MAX_CHANNEL_DESCRIPTION_LENGTH)
        // Line breaks are fine; other control characters are not.
        .refine((v) => !/[^\P{Cc}\n]/u.test(v), "description cannot contain control characters")
        .optional(),
      /** `true` needs `board` (unless the channel already has one); `false` unlinks the board. */
      isProject: z.boolean().optional(),
      board: ProjectBoardSchema.optional(),
      /** Admins: archive (read-only, out of the sidebar) or restore the channel. */
      archived: z.boolean().optional(),
      /** Informational (its own sidebar section) or a regular channel again. */
      informational: z.boolean().optional(),
      /** In the Marketing section, or a regular channel again. */
      marketing: z.boolean().optional(),
      /** Its project's priority: 1 first, 2 second, 3 third; 0 clears it. */
      priority: z.number().int().min(0).max(CHANNEL_PRIORITIES.length).optional(),
      /** Where its project stands: the colored dot after its name in the sidebar. */
      projectStatus: z.enum(PROJECT_STATUSES).optional(),
    })
    .refine(
      (a) =>
        a.name !== undefined ||
        a.topic !== undefined ||
        a.description !== undefined ||
        a.isProject !== undefined ||
        a.board !== undefined ||
        a.archived !== undefined ||
        a.informational !== undefined ||
        a.marketing !== undefined ||
        a.priority !== undefined ||
        a.projectStatus !== undefined,
      "nothing to update",
    ),
);

/** At most `max` characters, counted as zod does: by code point (an emoji may be one or several). */
const atMost = (text: string, max: number) => text.length <= max || [...text].length <= max;

const fits = (text: string, max: number, refused: RegExp) =>
  atMost(text, max) && !refused.test(text);

/**
 * `ChannelNameSchema` as a plain check, for the web app's forms: the schema
 * would bring zod to every phone at launch. The server validates with the
 * schemas; `protocol.test.ts` holds both to the same answers.
 */
export function isChannelName(input: string): boolean {
  const name = input.trim();
  return (
    fits(name, MAX_CHANNEL_NAME_LENGTH, /\p{Cc}/u) &&
    name.length > 0 &&
    slugifyChannelName(name).length > 0
  );
}

/** `ChannelUpdateActionSchema` as a plain check (see `isChannelName`). */
export function isChannelUpdate({
  channelId: id,
  ...fields
}: Omit<z.input<typeof ChannelUpdateActionSchema>, "action" | "op">): boolean {
  const { name, topic, description, board, priority, projectStatus } = fields;
  return (
    id.length > 0 &&
    atMost(id, 256) &&
    Object.values(fields).some((v) => v !== undefined) &&
    (name === undefined || isChannelName(name)) &&
    (topic === undefined || fits(topic.trim(), MAX_CHANNEL_TOPIC_LENGTH, /\p{Cc}/u)) &&
    (description === undefined ||
      fits(description.trim(), MAX_CHANNEL_DESCRIPTION_LENGTH, /[^\P{Cc}\n]/u)) &&
    (board === undefined ||
      board.mode === "create" ||
      (board.boardId.length > 0 && atMost(board.boardId, 128))) &&
    (priority === undefined ||
      (Number.isInteger(priority) && priority >= 0 && priority <= CHANNEL_PRIORITIES.length)) &&
    (projectStatus === undefined || PROJECT_STATUSES.includes(projectStatus))
  );
}

export const ChannelActionSchema = /* @__PURE__ */ schema(() =>
  z.discriminatedUnion("op", [
    ChannelListActionSchema,
    ChannelRenameActionSchema,
    ChannelUpdateActionSchema,
    ChannelCreateActionSchema,
    ChannelDmActionSchema,
    ChannelInviteActionSchema,
    ChannelRemoveActionSchema,
    ChannelDeleteActionSchema,
  ]),
);

export const PresignPutActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("presign"),
    op: z.literal("put"),
    requestId,
    channelId,
    name: z.string().min(1).max(255),
    contentType: z.string().min(1).max(255),
    size: z.number().int().positive().max(MAX_ATTACHMENT_SIZE),
  }),
);

export const PresignGetActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("presign"),
    op: z.literal("get"),
    requestId,
    key: z.string().min(1).max(1024),
    /**
     * Phase 47: a URL that saves the file under this name instead of showing
     * it (`Content-Disposition: attachment`). Without it, the file opens inline.
     */
    download: z.string().trim().min(1).max(255).optional(),
  }),
);

export const PresignActionSchema = /* @__PURE__ */ schema(() =>
  z.discriminatedUnion("op", [PresignPutActionSchema, PresignGetActionSchema]),
);

export const TypingActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("typing"),
    channelId,
  }),
);

/** "I have seen up to this message": moves the caller's watermark forward (never back). */
export const ReadActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("read"),
    channelId,
    sk: z.string().min(1).max(128),
  }),
);

/** Replace the text of one of the caller's own messages (attachments stay as they are). */
export const EditActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("edit"),
    channelId,
    sk: z.string().min(1).max(128),
    text: z
      .string()
      .trim()
      .min(1)
      .max(MAX_TEXT_LENGTH)
      .refine((t) => !textTooLong(t), "text is too long"),
  }),
);

/**
 * Pins a message to its channel, or unpins it (Phase 38). Any member can, up
 * to `MAX_PINS_PER_CHANNEL`; never a secret or a deleted message, never in an
 * archived channel. Everyone in the channel hears `message.pinned`.
 */
export const PinActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("pin"),
    channelId,
    sk: z.string().min(1).max(128),
    pinned: z.boolean(),
  }),
);

/** Trimmed, 1–40 chars, no control characters. */
export const DisplayNameSchema = /* @__PURE__ */ schema(() =>
  z
    .string()
    .trim()
    .min(1)
    .max(MAX_DISPLAY_NAME_LENGTH)
    .refine((v) => !/\p{Cc}/u.test(v), "display name cannot contain control characters"),
);

export const UserListActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("user"),
    op: z.literal("list"),
  }),
);

export const UserUpdateActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("user"),
    op: z.literal("update"),
    displayName: DisplayNameSchema,
  }),
);

/** Most conversations (channels and DMs) one person can pin to the top of their sidebar. */
export const MAX_PINNED_CHATS = 30;

/**
 * Pins (or unpins) a conversation, channel or DM, for the caller only; synced
 * to their other devices. Pinned ones sit in the sidebar's Pinned section.
 */
export const UserPinActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("user"),
    op: z.literal("pin"),
    channelId,
    pinned: z.boolean(),
  }),
);

/** Most channels one person's own order can list (Phase 53); plenty for a team. */
export const MAX_ORDERED_CHANNELS = 300;

/**
 * The caller's own order for the sidebar's channels (Phase 53), top to bottom,
 * synced to their other devices. Channels not in it follow, by activity.
 */
export const UserOrderActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("user"),
    op: z.literal("order"),
    channelOrder: z.array(channelId).max(MAX_ORDERED_CHANNELS),
  }),
);

/**
 * The caller has seen the alerts behind their bell (opened it, or the Activity
 * screen on a phone). Alerts are kept per device, so nothing is stored: the
 * server only tells the caller's other devices (`notifications.read`), whose
 * bells clear without a reload.
 */
export const UserAlertsReadActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("user"),
    op: z.literal("alerts_read"),
  }),
);

export const UserActionSchema = /* @__PURE__ */ schema(() =>
  z.discriminatedUnion("op", [
    UserListActionSchema,
    UserUpdateActionSchema,
    UserPinActionSchema,
    UserOrderActionSchema,
    UserAlertsReadActionSchema,
  ]),
);

/** A single emoji (possibly a multi-code-point sequence): no whitespace or control chars. */
export const EmojiSchema = /* @__PURE__ */ schema(() =>
  z
    .string()
    .min(1)
    .max(MAX_EMOJI_LENGTH)
    .refine((v) => !/[\s\p{Cc}]/u.test(v), "invalid emoji"),
);

/** Adds or removes the caller's reaction on the message `channelId` + `sk`. */
export const ReactActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("react"),
    channelId,
    sk: z.string().min(1).max(128),
    emoji: EmojiSchema,
    op: z.enum(["add", "remove"]),
  }),
);

// --- WebRTC signaling (1:1 calls in DMs; the server only relays, media is P2P) ---

export const CALL_MEDIA = ["audio", "video"] as const;
export type CallMedia = (typeof CALL_MEDIA)[number];

/** Why a call ended or was declined, as shown to the other side. */
export const CALL_END_REASONS = [
  "hangup",
  "cancelled",
  "declined",
  "busy",
  "no_answer",
  "unavailable",
  "failed",
] as const;
export type CallEndReason = (typeof CALL_END_REASONS)[number];

const callBase = /* @__PURE__ */ schema(() => ({
  action: z.literal("call"),
  /** Chosen by the caller; ties every signal of one call together. */
  callId: z.string().min(1).max(64),
  /** The DM the call belongs to: calls are 1:1 between its two members. */
  channelId,
  /** User id of the other participant. */
  to: userId,
}));

const sdp = /* @__PURE__ */ schema(() => z.string().min(1).max(MAX_SDP_LENGTH));

export const CallOfferSchema = /* @__PURE__ */ schema(() =>
  z.object({
    ...callBase,
    signal: z.literal("offer"),
    media: z.enum(CALL_MEDIA),
    sdp,
  }),
);

export const CallAnswerSchema = /* @__PURE__ */ schema(() =>
  z.object({ ...callBase, signal: z.literal("answer"), sdp }),
);

/** Mirrors `RTCIceCandidateInit`. */
export const IceCandidateSchema = /* @__PURE__ */ schema(() =>
  z.object({
    candidate: z.string().max(MAX_ICE_CANDIDATE_LENGTH),
    sdpMid: z.string().max(64).nullable().optional(),
    sdpMLineIndex: z.number().int().min(0).max(64).nullable().optional(),
    usernameFragment: z.string().max(256).nullable().optional(),
  }),
);
export type IceCandidate = z.infer<typeof IceCandidateSchema>;

export const CallIceCandidateSchema = /* @__PURE__ */ schema(() =>
  z.object({
    ...callBase,
    signal: z.literal("ice_candidate"),
    candidate: IceCandidateSchema,
  }),
);

/**
 * Several candidates in one message. ICE gathering yields a burst of 10–20
 * candidates within ~100 ms; sent one per message, each is its own Lambda
 * invocation and the burst alone can exhaust the account's concurrency, so
 * throttled candidates are silently lost and the call fails to connect.
 * The server relays each as a `call.ice_candidate` event, so receivers are
 * unchanged.
 */
export const CallIceCandidatesSchema = /* @__PURE__ */ schema(() =>
  z.object({
    ...callBase,
    signal: z.literal("ice_candidates"),
    candidates: z.array(IceCandidateSchema).min(1).max(MAX_ICE_CANDIDATES_PER_SIGNAL),
  }),
);

export const CallEndSchema = /* @__PURE__ */ schema(() =>
  z.object({
    ...callBase,
    signal: z.literal("end"),
    reason: z.enum(CALL_END_REASONS).default("hangup"),
  }),
);

export const CallDeclineSchema = /* @__PURE__ */ schema(() =>
  z.object({
    ...callBase,
    signal: z.literal("decline"),
    reason: z.enum(["declined", "busy"]).default("declined"),
  }),
);

/**
 * Phase 34: renegotiating a connected call to restart ICE after the network
 * dropped (`RTCPeerConnection.restartIce`). Not an `offer`, so the server
 * never treats it as a new call (no ringing, no "unavailable"). `restart`
 * numbers the sender's attempts: an answer echoes the offer's number, a
 * re-sent offer keeps it (a lost answer is simply sent again), and offers
 * older than one already applied are ignored. Its SDP carries every local
 * candidate gathered so far, so candidates trickled while the other side
 * was offline aren't lost.
 */
export const MAX_ICE_RESTARTS = 10_000;
export const CallRenegotiateSchema = /* @__PURE__ */ schema(() =>
  z.object({
    ...callBase,
    signal: z.literal("renegotiate"),
    kind: z.enum(["offer", "answer"]),
    sdp,
    restart: z.number().int().min(1).max(MAX_ICE_RESTARTS),
  }),
);

// --- Channel calls (Phase 36): a "room" per channel, a mesh of peer connections ---

/**
 * A channel call holds at most this many people. Each one sends their audio
 * and video to every other one (a mesh: no media server, so no media costs),
 * so upload and CPU grow with every person.
 */
export const MAX_ROOM_PARTICIPANTS = 6;

/**
 * Join the channel's call, starting it when there's none. `callId`: the room
 * this connection was in (a socket that reconnected), so its seat is kept;
 * omitted, the current room (or a new one). Signals then flow as for DM calls,
 * with `channelId` the channel and `callId` the room's id, but only between
 * people in the room and only to the connection that joined.
 */
export const CallJoinSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("call"),
    signal: z.literal("join"),
    channelId,
    callId: z.string().min(1).max(64).optional(),
    media: z.enum(CALL_MEDIA),
  }),
);

/** Leave the channel's call (the last one out ends it). */
export const CallLeaveSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("call"),
    signal: z.literal("leave"),
    channelId,
    callId: z.string().min(1).max(64),
  }),
);

/** The calls going on in the caller's channels (`call.rooms`), e.g. after connecting. */
export const CallRoomsSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("call"),
    signal: z.literal("rooms"),
  }),
);

// --- Guests and externals in channel calls (Phase 59) --------------------------

/**
 * Someone seated in a channel call asks for its shareable link (`call.link`):
 * one per call, the same for everyone who asks, valid until the call ends.
 * Team members only (not guests).
 */
export const CallLinkSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("call"),
    signal: z.literal("link"),
    channelId,
    callId: z.string().min(1).max(64),
  }),
);

/**
 * An external (someone who opened a call link, with no account) asks to be
 * let in: they wait in the lobby until someone in the call admits them. The
 * call is the one their link is for: their connection can't name another.
 */
export const CallKnockSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("call"),
    signal: z.literal("knock"),
  }),
);

/** Someone seated in the call lets an external in (`admit: true`) or turns them away. */
export const CallAdmitSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("call"),
    signal: z.literal("admit"),
    channelId,
    callId: z.string().min(1).max(64),
    userId: z.string().min(1).max(64),
    admit: z.boolean(),
  }),
);

export const CallActionSchema = /* @__PURE__ */ schema(() =>
  z.discriminatedUnion("signal", [
    CallOfferSchema,
    CallAnswerSchema,
    CallIceCandidateSchema,
    CallIceCandidatesSchema,
    CallEndSchema,
    CallDeclineSchema,
    CallRenegotiateSchema,
    CallJoinSchema,
    CallLeaveSchema,
    CallRoomsSchema,
    CallLinkSchema,
    CallKnockSchema,
    CallAdmitSchema,
  ]),
);
/** Room operations: everything that isn't a signal between two people. */
const ROOM_OPS = ["join", "leave", "rooms", "link", "knock", "admit"] as const;
type RoomOp = (typeof ROOM_OPS)[number];
/** The 1:1 signals (a DM call, or a pair inside a channel call): everything but the room ops. */
export type CallPeerSignal = Exclude<CallAction, { signal: RoomOp }>;
export type CallAction = z.infer<typeof CallActionSchema>;
export const isRoomOp = (a: CallAction): a is Extract<CallAction, { signal: RoomOp }> =>
  (ROOM_OPS as readonly string[]).includes(a.signal);
export type CallSignal = CallAction["signal"];

/**
 * Heartbeat: API Gateway drops WebSocket connections idle for 10 minutes, so
 * clients send this every few minutes. `active` says whether the app is in
 * front of the person (focused and visible); clients also send it right away
 * when that changes. The server pushes to phones only while no device of the
 * person is active (see `ACTIVE_WINDOW_MS`).
 */
export const PingActionSchema = /* @__PURE__ */ schema(() =>
  z.object({
    action: z.literal("ping"),
    active: z.boolean().optional(),
    /**
     * Asks for a `pong` back: the client's proof that the socket still reaches
     * the server (a socket can stay "open" after sleep or a network change while
     * nothing flows; Phase 25).
     */
    probe: z.boolean().optional(),
  }),
);

export type ReadAction = z.infer<typeof ReadActionSchema>;
export type EditAction = z.infer<typeof EditActionSchema>;

export const ClientActionSchema = /* @__PURE__ */ schema(() =>
  z.union([
    MessageActionSchema,
    HistoryActionSchema,
    ChannelActionSchema,
    PresignActionSchema,
    TypingActionSchema,
    UserActionSchema,
    ReactActionSchema,
    CallActionSchema,
    PingActionSchema,
    ReadActionSchema,
    EditActionSchema,
    PinActionSchema,
  ]),
);

export type MessageAction = z.infer<typeof MessageActionSchema>;
export type HistoryAction = z.infer<typeof HistoryActionSchema>;
export type ChannelAction = z.infer<typeof ChannelActionSchema>;
export type PresignAction = z.infer<typeof PresignActionSchema>;
export type TypingAction = z.infer<typeof TypingActionSchema>;
export type UserAction = z.infer<typeof UserActionSchema>;
export type ReactAction = z.infer<typeof ReactActionSchema>;
export type PinAction = z.infer<typeof PinActionSchema>;
export type ClientAction = z.infer<typeof ClientActionSchema>;
/** What a client may send: like `ClientAction`, but fields with defaults are optional. */
export type ClientActionInput = z.input<typeof ClientActionSchema>;

/**
 * Parses a raw WebSocket frame body against `schema`.
 * Invalid JSON and schema mismatches both yield `{ success: false }`.
 */
export function parseAction<T extends z.ZodType>(
  schema: T,
  body: string | null | undefined,
): { success: true; data: z.infer<T> } | { success: false; error: string } {
  let json: unknown;
  try {
    json = JSON.parse(body ?? "");
  } catch {
    return { success: false, error: "Invalid JSON" };
  }
  const result = schema.safeParse(json);
  return result.success
    ? { success: true, data: result.data }
    : { success: false, error: z.prettifyError(result.error) };
}

// ---------------------------------------------------------------------------
// Server → client events
// ---------------------------------------------------------------------------

export type ErrorCode =
  | "BAD_REQUEST"
  | "UNAUTHORIZED"
  | "CHANNEL_NOT_FOUND"
  | "CHANNEL_NAME_TAKEN"
  | "FORBIDDEN"
  | "USER_NOT_FOUND"
  | "RATE_LIMITED"
  | "MESSAGE_NOT_FOUND"
  | "FILE_NOT_FOUND"
  | "BOARD_NOT_FOUND"
  | "CALL_FULL"
  /** Phase 83: more than 24 hours since they wrote: only a template may be sent. */
  | "WHATSAPP_WINDOW_CLOSED"
  /** Meta's test number only delivers to its verified recipients (error 131030). */
  | "WHATSAPP_RECIPIENT_NOT_ALLOWED"
  /** The bridge is off, not configured, or this conversation is on another number. */
  | "WHATSAPP_UNAVAILABLE"
  /** WhatsApp refused or couldn't take the message. */
  | "WHATSAPP_SEND_FAILED"
  | "INTERNAL_ERROR";

export interface MessageNewEvent {
  type: "message.new";
  message: Message;
  clientId: string;
}

export interface HistoryPageEvent {
  type: "history.page";
  channelId: string;
  /** Set when the page is a thread's replies (of this parent). */
  thread?: { messageId: string; sk: string };
  /** Chronological (ascending) order. */
  items: Message[];
  /** Opaque cursor for the next (older) page, `null` when there is none. */
  nextCursor: string | null;
}

/** Unread badges stop counting here (shown as "99+"). */
export const MAX_UNREAD_COUNT = 99;

export interface ChannelListEvent {
  type: "channel.list";
  channels: Channel[];
  /**
   * Your unread count per channel (messages from others after your read mark,
   * up to `MAX_UNREAD_COUNT + 1`). Only in the reply to your own `list`; the
   * lists broadcast after a change leave it out, and clients keep their counts.
   */
  unread?: Record<string, number>;
}

export interface PresignResultEvent {
  type: "presign.result";
  url: string;
  key: string;
  requestId: string;
}

/** The answer to a `ping` with `probe: true`: the socket is alive end to end. */
export interface PongEvent {
  type: "pong";
}

export interface ErrorEvent {
  type: "error";
  code: ErrorCode;
  message?: string;
  requestId?: string;
}

export interface MessageReactionEvent {
  type: "message.reaction";
  channelId: string;
  sk: string;
  messageId: string;
  /** Full, current reactions of the message. */
  reactions: Record<string, string[]>;
}

/** The author edited a message: its new text (everything else is unchanged). */
/** A reply was added: the parent's counters, for "N replies" under it. */
export interface MessageThreadUpdatedEvent {
  type: "message.thread_updated";
  channelId: string;
  sk: string;
  messageId: string;
  replyCount: number;
  lastReplyAt: number;
  replyUserIds: string[];
}

/**
 * A message changed: its text as it now stands and, when the author edited it,
 * the edit mark; when it's a meeting card the calendar rewrote (the meeting
 * was edited), the card as it now is.
 */
export interface MessageUpdatedEvent {
  type: "message.updated";
  channelId: string;
  sk: string;
  messageId: string;
  text: string;
  isEdited?: true;
  editedAt?: number;
  meeting?: MeetingCard;
  /** An AI notes card the worker filled in (or gave up on). */
  aiNotes?: AiNotes;
  /**
   * Phase 32: the message was deleted but keeps its thread (a tombstone:
   * clients drop its text, files and reactions), or the message it quotes
   * was deleted (`replyTo` with `deleted`).
   */
  deletedAt?: number;
  replyTo?: ReplySnapshot;
}

/**
 * A message was pinned to its channel or unpinned (Phase 38). `pinnedAt` and
 * `pinnedBy` are absent when it was unpinned; `pinCount` is the channel's new
 * total.
 */
export interface MessagePinnedEvent {
  type: "message.pinned";
  channelId: string;
  sk: string;
  messageId: string;
  pinnedAt?: number;
  pinnedBy?: string;
  pinCount: number;
}

/**
 * A message was deleted (Phase 32), by its author or an admin: clients drop
 * it at once. `parentSk` is set for a thread reply (the parent's counters
 * follow as `message.thread_updated`).
 */
export interface MessageDeletedEvent {
  type: "message.deleted";
  channelId: string;
  sk: string;
  messageId: string;
  parentSk?: string;
}

/** `userId` has read `channelId` up to `sk` (their watermark moved forward). */
export interface ChannelReadEvent {
  type: "channel.read";
  channelId: string;
  userId: string;
  sk: string;
  at: number;
}

/**
 * You read your bell's alerts on another device: this one's bell clears too.
 * Sent only to the reader's own other connections.
 */
export interface NotificationsReadEvent {
  type: "notifications.read";
}

/** `userId` is typing in `channelId` (sent at most every few seconds; nothing is stored). */
export interface UserTypingEvent {
  type: "user.typing";
  channelId: string;
  userId: string;
}

export interface UserListEvent {
  type: "user.list";
  users: UserProfile[];
  /** Ids of users with at least one live connection (presence snapshot). */
  online?: string[];
}

/** A user opened a connection (another tab or device counts too). */
export interface UserConnectedEvent {
  type: "user.connected";
  userId: string;
}

/** A user's last live connection closed. */
export interface UserDisconnectedEvent {
  type: "user.disconnected";
  userId: string;
}

/** Sent to everyone who could see the channel; clients drop it and leave it if open. */
/**
 * The reply to `channel` `dm` (only to whoever asked): the DM exists and is
 * in the `channel.list` sent just before this.
 */
export interface ChannelDmOpenedEvent {
  type: "channel.dm_opened";
  channelId: string;
  requestId?: string;
}

export interface ChannelDeletedEvent {
  type: "channel.deleted";
  channelId: string;
  /** Who deleted it. */
  by: string;
}

export interface UserUpdatedEvent {
  type: "user.updated";
  user: UserProfile;
}

/** The caller's own preferences (only ever sent to their own connections). */
export interface UserPrefsEvent {
  type: "user.prefs";
  /** Conversations pinned to the top of the DM list, most recent pin first. */
  pinned: string[];
  /** Their own channel order, top to bottom (Phase 53); absent or empty: by activity. */
  channelOrder?: string[];
}

/**
 * A channel was created: its row, for everyone who can see it (a private one:
 * its creator). `requestId` only on the connection that asked, as its answer.
 */
export interface ChannelCreatedEvent {
  type: "channel.created";
  channel: Channel;
  requestId?: string;
}

/** A channel changed (name, topic, project status…): its new row, for everyone who can see it. */
export interface ChannelUpdatedEvent {
  type: "channel.updated";
  channel: Channel;
}

/** Fields every relayed call signal carries; `from` is set by the server. */
interface CallEventBase {
  callId: string;
  channelId: string;
  from: string;
}

export interface CallOfferEvent extends CallEventBase {
  type: "call.offer";
  media: CallMedia;
  sdp: string;
}

export interface CallAnswerEvent extends CallEventBase {
  type: "call.answer";
  sdp: string;
}

export interface CallIceCandidateEvent extends CallEventBase {
  type: "call.ice_candidate";
  candidate: IceCandidate;
}

export interface CallEndEvent extends CallEventBase {
  type: "call.end";
  reason: CallEndReason;
}

export interface CallDeclineEvent extends CallEventBase {
  type: "call.decline";
  reason: "declined" | "busy";
}

/** Phase 34: an ICE-restart offer or answer for a call already connected. */
export interface CallRenegotiateEvent extends CallEventBase {
  type: "call.renegotiate";
  kind: "offer" | "answer";
  sdp: string;
  restart: number;
}

/** Someone in a channel call (connection details stay on the server). */
export interface RoomParticipant {
  userId: string;
  /** Epoch ms. */
  joinedAt: number;
  media: CallMedia;
  /**
   * Phase 59: their name as the server knows it (a guest's or an external's
   * isn't in everyone's directory, and externals see no directory at all).
   */
  name?: string;
  /** Phase 59: absent for the team; `guest` (a client's account), `external` (via a link). */
  kind?: ParticipantKind;
}

/** Who someone in a call is, for the badge next to their name (absent: the team). */
export type ParticipantKind = "guest" | "external";

/** An external waiting in a call's lobby (Phase 59) for someone to let them in. */
export interface WaitingGuest {
  userId: string;
  name: string;
  /** Epoch ms of their knock. */
  at: number;
}

/** A channel's call as everyone in the channel sees it. */
export interface CallRoom {
  channelId: string;
  roomId: string;
  /** Epoch ms. */
  startedAt: number;
  startedBy: string;
  /** In the order they joined. */
  participants: RoomParticipant[];
  /** Phase 59: externals in the lobby, oldest first (absent when nobody waits). */
  waiting?: WaitingGuest[];
}

/**
 * A channel's call changed (Phase 36), for everyone in the channel: who
 * started, joined or left it, or that it ended (`room: null`). The joiner
 * gets it too, and offers a connection to everyone already there.
 */
export interface CallRoomEvent {
  type: "call.room";
  channelId: string;
  room: CallRoom | null;
  /** `waiting`: someone knocked, or was let in or turned away (see `room.waiting`). */
  change: "started" | "joined" | "left" | "ended" | "waiting";
  /** Who joined, left or (for `ended`) left last. */
  userId: string;
  /** `ended`: when it started, for the summary the last one out posts. */
  startedAt?: number;
}

/** The calls going on in your channels, in answer to `rooms`. */
export interface CallRoomsEvent {
  type: "call.rooms";
  rooms: CallRoom[];
}

/** Phase 59: the call's shareable link, in answer to `link` (`callLinkPath` makes the URL). */
export interface CallLinkEvent {
  type: "call.link";
  channelId: string;
  roomId: string;
  token: string;
}

/**
 * Phase 59, to an external only, in answer to `knock` and when someone in
 * the call decides: `waiting` (in the lobby), `admitted` (may `join` now),
 * `denied`, `ended` (the call is over, or the link no longer works).
 */
export interface CallLobbyEvent {
  type: "call.lobby";
  status: "waiting" | "admitted" | "denied" | "ended";
  channelId: string;
  roomId: string;
  /** Their own id in the call. */
  userId: string;
}

export type CallEvent =
  | CallOfferEvent
  | CallAnswerEvent
  | CallIceCandidateEvent
  | CallEndEvent
  | CallDeclineEvent
  | CallRenegotiateEvent;

/** Task Manager pushes (Phase 6.1): sent to the board's members after an HTTP write. */
export interface BoardTaskCreatedEvent {
  type: "board.task_created";
  boardId: string;
  task: Task;
  /** Who created it (absent from older servers). */
  by?: string;
  /** For the notification text. */
  boardName?: string;
  /**
   * One of several tasks created together from AI call notes (Phase 29):
   * clients raise a single alert for the batch (on `index` 0), not one each.
   */
  batch?: { index: number; size: number };
}
export interface BoardTaskUpdatedEvent {
  type: "board.task_updated";
  boardId: string;
  task: Task;
  /** Who changed it (absent from older servers). */
  by?: string;
  boardName?: string;
  /** Set when this change moved the task to another column (`task.status` is the new one). */
  previousStatus?: TaskStatus;
}
export interface BoardTaskDeletedEvent {
  type: "board.task_deleted";
  boardId: string;
  taskId: string;
}
/** Members changed (the board itself, with its full member list). */
export interface BoardUpdatedEvent {
  type: "board.updated";
  board: Board;
}
/** The owner deleted the board (and its tasks). */
export interface BoardDeletedEvent {
  type: "board.deleted";
  boardId: string;
}
export type BoardEvent =
  | BoardTaskCreatedEvent
  | BoardTaskUpdatedEvent
  | BoardTaskDeletedEvent
  | BoardUpdatedEvent
  | BoardDeletedEvent;

export type ServerEvent =
  | MessageNewEvent
  | MessageReactionEvent
  | MessageUpdatedEvent
  | MessageDeletedEvent
  | MessagePinnedEvent
  | MessageThreadUpdatedEvent
  | ChannelReadEvent
  | NotificationsReadEvent
  | UserTypingEvent
  | HistoryPageEvent
  | ChannelListEvent
  | ChannelDeletedEvent
  | ChannelDmOpenedEvent
  | PresignResultEvent
  | UserListEvent
  | UserUpdatedEvent
  | UserPrefsEvent
  | ChannelCreatedEvent
  | ChannelUpdatedEvent
  | UserConnectedEvent
  | UserDisconnectedEvent
  | CallEvent
  | CallRoomEvent
  | CallRoomsEvent
  | CallLinkEvent
  | CallLobbyEvent
  | BoardEvent
  | CalendarPushEvent
  | TimeLogUpdatedEvent
  | MusicUpdatedEvent
  | PongEvent
  | ErrorEvent;

export type ServerEventType = ServerEvent["type"];

// ---------------------------------------------------------------------------
// Voice message transcripts (Phase 58): on demand, through the same Whisper
// integration as the AI notes of calls, kept on the message.
// ---------------------------------------------------------------------------

/** OpenAI takes files of up to 25 MB; a voice message above this isn't sent. */
export const MAX_TRANSCRIBE_BYTES = 24 * 1024 * 1024;

/** The audio a message's transcript is of: its first audio attachment, if any. */
export function transcribableAudio(message: Pick<Message, "attachments">): Attachment | undefined {
  return message.attachments.find((a) => a.contentType.startsWith("audio/"));
}

/** `POST /messages/{channelId}/{sk}/transcribe`. */
export interface MessageTranscriptResult {
  transcript: string;
  /** It was already there: nothing was sent to OpenAI. */
  cached: boolean;
}

// ---------------------------------------------------------------------------
// Call links (Phase 59): someone in a channel call shares a link; whoever
// opens it gives a name, waits in a lobby and is let in by someone in the
// call. They see the call and nothing else of MindfulTech.
// ---------------------------------------------------------------------------

/** What an external's WebSocket `token` starts with (a team token is a Cognito JWT). */
export const CALL_TOKEN_PREFIX = "call:";
/** The longest name an external may give. */
export const MAX_EXTERNAL_NAME = 40;
/** Ids of externals start with this (a team member's is a Cognito sub, a UUID). */
export const EXTERNAL_ID_PREFIX = "ext_";

export const isExternalId = (userId: string): boolean => userId.startsWith(EXTERNAL_ID_PREFIX);

/** The app path a call link opens: `/call/<roomId>?token=<token>`. */
export function callLinkPath(roomId: string, token: string): string {
  return `/call/${encodeURIComponent(roomId)}?token=${encodeURIComponent(token)}`;
}

/**
 * A name an external typed, made safe to show: control characters and
 * angle brackets out, spaces collapsed, at most `MAX_EXTERNAL_NAME`
 * characters; `null` when nothing is left.
 */
export function cleanExternalName(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const name = raw
    .replace(/[\p{C}<>]/gu, "")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, MAX_EXTERNAL_NAME)
    .trim();
  return name || null;
}
