import {
  canDeleteMessage,
  canPinMessage,
  imageAtOf,
  isDmChannel,
  readBy,
  replyPreview,
  SECRET_PREVIEW,
  SECRET_TTL_MS,
  secretExpiresAt,
  type ReplySnapshot,
} from "@mindfultech/shared";
import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { create } from "zustand";
import { chat } from "../lib/chat";
import { secretParts } from "../lib/credentials";
import { outbox } from "../lib/outbox";
import { formatDay, formatTime, seenByLine } from "../lib/channels";
import { countEmoji, QUICK_REACTIONS_SHOWN, quickReactions } from "../lib/emoji";
import type { MenuContext } from "../lib/contextMenu";
import { useMessageGestures } from "../lib/gestures";
import { copyableCode, looksLikeCode } from "../lib/codeDetect";
import { escapeHtml, renderMessageMarkdown, type MentionMarks } from "../lib/markdown";
import { previewLinkIn } from "../lib/linkPreview";
import { LinkPreviewCard } from "./LinkPreviewCard";
import { handlesOf } from "../lib/mentions";
import { youTubeVideosIn } from "../lib/youtube";
import { selectName, useChat, useNameOf, type ChatMessage } from "../store";
import { Attachment } from "./Attachment";
import { VoiceTranscript } from "./VoiceTranscript";
import { OutgoingFiles, SendStatus } from "./OutgoingFiles";
import { MeetingCard } from "./MeetingCard";
import { AiNotesCard } from "./AiNotesCard";
import { VaultSecretCard } from "./VaultSecretCard";
import { DeleteMessageModal } from "./DeleteMessageModal";
import { MessageContextMenu } from "./MessageContextMenu";
import { Avatar } from "./Avatar";
import { GuestBadge } from "./UserPicker";
import {
  CheckCheckIcon,
  CheckIcon,
  CopyIcon,
  EyeIcon,
  EyeOffIcon,
  LockIcon,
  MessageIcon,
  PencilIcon,
  PinIcon,
  PinOffIcon,
  ReplyIcon,
  SmilePlusIcon,
  TrashIcon,
} from "./icons";
import { ReactionPicker, Reactions } from "./Reactions";
import { YouTubePreview } from "./YouTubePreview";

/**
 * Phase 56: the handles that mention someone in the directory, and yours, for
 * highlighting. One object per directory change (all messages share it).
 */
let marksCache: { users: unknown; me: unknown; marks: MentionMarks } | null = null;
function useMentionMarks(): MentionMarks {
  const users = useChat((s) => s.users);
  const me = useChat((s) => s.me);
  if (marksCache && marksCache.users === users && marksCache.me === me) return marksCache.marks;
  const known = new Set<string>();
  for (const u of Object.values(users)) for (const h of handlesOf(u)) known.add(h);
  const mine = new Set<string>();
  const myProfile = me ? users[me.userId] : undefined;
  if (myProfile) for (const h of handlesOf(myProfile)) mine.add(h);
  else if (me) mine.add((me.email.split("@")[0] ?? "").toLowerCase());
  for (const h of mine) known.add(h);
  marksCache = { users, me, marks: { known, mine } };
  return marksCache.marks;
}
/** The message whose toolbar a long press opened (touch screens; one at a time). */
const usePressed = create<{ id: string | null; set: (id: string | null) => void }>((set) => ({
  id: null,
  set: (id) => set({ id }),
}));

const hoverQuery = () => window.matchMedia?.("(hover: hover)");
const canHover = () => hoverQuery()?.matches ?? true;
/** A mouse plugged into a tablet (or taken away) changes the answer. */
function watchHover(onChange: () => void): () => void {
  const query = hoverQuery();
  query?.addEventListener?.("change", onChange);
  return () => query?.removeEventListener?.("change", onChange);
}

/**
 * Whether a message needs its toolbar at all: with a mouse it shows on hover;
 * on a touch screen it is hidden until a long press, so until the first one its
 * dozen buttons aren't built (a screenful of messages opens with half the
 * elements). Once built it stays: its reaction picker outlives the press.
 */
function useToolbar(pressed: boolean): boolean {
  const hovers = useSyncExternalStore(watchHover, canHover);
  const [built, setBuilt] = useState(false);
  if (pressed && !built) setBuilt(true);
  return hovers || pressed || built;
}

const snapshotOf = (message: ChatMessage): ReplySnapshot => ({
  messageId: message.messageId,
  sk: message.sk,
  userId: message.userId,
  preview: message.isSecret ? SECRET_PREVIEW : replyPreview(message.text),
  hasAttachments: message.attachments.length > 0,
});

/**
 * Goes to the quoted message: the list scrolls to it and highlights it,
 * loading older pages first when it's further back (the same "Jump to
 * message" as pins and Files & Links, Phase 38). Nothing to say in a toast.
 */
function jumpTo(channelId: string, sk: string) {
  chat.jumpTo({ channelId, sk });
}

const actionButton =
  "flex h-7 w-7 items-center justify-center rounded-md text-ink-secondary hover:bg-surface-hover hover:text-ink";

/**
 * Toolbar: one-tap reactions, the full picker, Reply and (touch) Copy text.
 * With a mouse it shows on hover; on touch screens only after a long press —
 * a plain tap never opens it (iOS emulates hover on tap, hence `hover:hover`).
 */
function MessageActions({
  message,
  pressed,
  mine,
  onOpenThread,
  onDelete,
  canPin = false,
}: Readonly<{
  message: ChatMessage;
  pressed: boolean;
  mine: boolean;
  onOpenThread?: (message: ChatMessage) => void;
  /** Pin to channel / Unpin (Phase 38). */
  canPin?: boolean;
  /** Yours, or you're an admin (Phase 32): touch screens get Delete in the long-press bar. */
  onDelete?: () => void;
}>) {
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const close = usePressed((s) => s.set);
  const setReplyTo = useChat((s) => s.setReplyTo);
  const setEditing = useChat((s) => s.setEditing);
  const ref = useRef<HTMLDivElement>(null);

  // A long-press toolbar closes on the next touch anywhere else.
  useEffect(() => {
    if (!pressed) return;
    const outside = (e: PointerEvent) => {
      if (!ref.current?.contains(e.target as Node)) close(null);
    };
    document.addEventListener("pointerdown", outside);
    return () => document.removeEventListener("pointerdown", outside);
  }, [pressed, close]);

  const done = () => close(null);
  let visibility =
    "hidden [@media(hover:hover)]:group-hover:flex [@media(hover:hover)]:group-focus-within:flex";
  if (anchor || pressed) visibility = "flex";
  return (
    <div
      ref={ref}
      role="toolbar"
      aria-label="Message actions"
      className={`absolute -top-4 right-4 z-10 items-center gap-0.5 rounded-lg glass-strong border border-white/10 p-0.5 ${visibility}`}
    >
      {quickReactions(QUICK_REACTIONS_SHOWN).map((emoji) => (
        <button
          key={emoji}
          type="button"
          onClick={() => {
            countEmoji(emoji);
            chat.toggleReaction(message, emoji);
            done();
          }}
          className="flex h-7 w-7 items-center justify-center rounded-md text-base hover:bg-surface-hover"
          aria-label={`React with ${emoji}`}
        >
          {emoji}
        </button>
      ))}
      <button
        type="button"
        onClick={(e) => setAnchor(anchor ? null : e.currentTarget)}
        className="flex h-7 w-7 items-center justify-center rounded-md text-ink-secondary hover:bg-surface-hover hover:text-ink"
        aria-label="More reactions"
        title="More reactions"
      >
        <SmilePlusIcon />
      </button>
      <button
        type="button"
        onClick={() => {
          setReplyTo(message.channelId, snapshotOf(message));
          done();
        }}
        className={actionButton}
        aria-label="Reply"
        title="Reply"
      >
        <ReplyIcon />
      </button>
      {onOpenThread && !message.isSecret && (
        <button
          type="button"
          onClick={() => {
            onOpenThread(message);
            done();
          }}
          className={actionButton}
          aria-label="Reply in thread"
          title="Reply in thread"
        >
          <MessageIcon />
        </button>
      )}
      {canPin && (
        <button
          type="button"
          onClick={() => {
            chat.pinMessage(message, !message.pinnedAt);
            done();
          }}
          className={actionButton}
          aria-label={message.pinnedAt ? "Unpin from channel" : "Pin to channel"}
          title={message.pinnedAt ? "Unpin from channel" : "Pin to channel"}
        >
          {message.pinnedAt ? <PinOffIcon /> : <PinIcon />}
        </button>
      )}
      {mine && message.text && !message.isSecret && !message.kind && (
        <button
          type="button"
          onClick={() => {
            setEditing(message.channelId, {
              sk: message.sk,
              messageId: message.messageId,
              text: message.text,
            });
            done();
          }}
          className={actionButton}
          aria-label="Edit message"
          title="Edit message"
        >
          <PencilIcon />
        </button>
      )}
      {pressed && message.text && !message.isSecret && !message.kind && (
        <button
          type="button"
          onClick={() => {
            void navigator.clipboard?.writeText(message.text).then(
              () => useChat.getState().showToast("Copied", "success"),
              () => {},
            );
            done();
          }}
          className={actionButton}
          aria-label="Copy text"
          title="Copy text"
        >
          <CopyIcon />
        </button>
      )}
      {/* Delete: in the hover bar too, not only behind right-click (Phase 52). */}
      {onDelete && (
        <button
          type="button"
          onClick={() => {
            onDelete();
            done();
          }}
          className="flex h-7 w-7 items-center justify-center rounded-md text-error hover:bg-error/10"
          aria-label="Delete message"
          title="Delete message"
        >
          <TrashIcon />
        </button>
      )}
      {anchor && (
        <ReactionPicker
          message={message}
          anchor={anchor}
          onClose={() => {
            setAnchor(null);
            done();
          }}
        />
      )}
    </div>
  );
}

/** The message a reply answers, above the reply; tap to jump to it. */
/** "in 23 hours", "in 40 minutes", "soon": how long until the secret expires. */
function expiresIn(message: Pick<ChatMessage, "expiresAt" | "createdAt">): string {
  const at = secretExpiresAt(message) ?? message.createdAt + SECRET_TTL_MS;
  const left = at - Date.now();
  const minutes = Math.ceil(left / 60_000);
  if (minutes <= 1) return "soon";
  if (minutes < 60) return `in ${minutes} minutes`;
  const hours = Math.round(left / 3_600_000);
  return `in ${hours} hour${hours === 1 ? "" : "s"}`;
}

const secretButton =
  "shrink-0 rounded-md p-1.5 text-ink-secondary hover:bg-surface-hover hover:text-ink focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary";

/** Copies `value`; the icon turns into a check for a moment. */
function CopyButton({ value, what }: Readonly<{ value: string; what: string }>) {
  const showToast = useChat((s) => s.showToast);
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const t = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(t);
  }, [copied]);
  const copy = () =>
    void navigator.clipboard?.writeText(value).then(
      () => {
        setCopied(true);
        showToast(`Copied ${what.toLowerCase()}`, "success");
      },
      () => showToast("Couldn't copy"),
    );
  return (
    <button
      type="button"
      onClick={copy}
      className={secretButton}
      aria-label={`Copy ${what.toLowerCase()}`}
      title={`Copy ${what.toLowerCase()}`}
      data-copy={what}
    >
      {copied ? <CheckIcon className="text-success" /> : <CopyIcon />}
    </button>
  );
}

/**
 * Copies a message's code in one click (Phase 88): in the corner of the
 * bubble, there on hover with a mouse and always on touch screens, with a tick
 * for a moment once it's on the clipboard.
 */
function CopyCodeButton({ code }: Readonly<{ code: string }>) {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const t = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(t);
  }, [copied]);
  return (
    <button
      type="button"
      onClick={() =>
        void navigator.clipboard?.writeText(code).then(
          () => setCopied(true),
          () => useChat.getState().showToast("Couldn't copy"),
        )
      }
      aria-label={copied ? "Copied" : "Copy code"}
      title={copied ? "Copied" : "Copy code"}
      data-copy-code
      className="absolute right-2 top-2.5 flex h-7 w-7 items-center justify-center rounded-md border border-white/10 bg-surface text-ink-secondary opacity-0 shadow transition-opacity hover:text-ink focus-visible:opacity-100 group-hover/code:opacity-100 [@media(hover:none)]:opacity-100"
    >
      {copied ? <CheckIcon className="text-success" /> : <CopyIcon />}
    </button>
  );
}

/**
 * A password or key: masked until the reader presses the eye (this device
 * only, and only until the conversation is reopened). Plain text, not
 * Markdown, so nothing in it is ever turned into a link or formatting.
 * Revealed, each part (an email, a password, each line) has its own Copy
 * button, so the password can be copied without the email around it.
 */
function SecretBody({ message, mine }: Readonly<{ message: ChatMessage; mine: boolean }>) {
  const [revealed, setRevealed] = useState(false);
  // Masked again if the conversation re-renders this message anew (e.g. after a reload).
  useEffect(() => setRevealed(false), [message.messageId]);
  const parts = useMemo(() => secretParts(message.text), [message.text]);
  const single = parts.length === 1 && !parts[0]!.label;
  return (
    <div
      className={`mt-0.5 inline-flex max-w-full flex-col gap-1 rounded-2xl rounded-tl-sm border border-warning/40 px-3 py-2 text-sm ${
        mine ? "bg-primary/15" : "bg-surface-sidebar"
      } ${message.status === "failed" ? "ring-1 ring-error" : ""}`}
      data-secret
    >
      <div className="flex min-w-0 items-center gap-2">
        <LockIcon className="shrink-0 text-warning" aria-label="Secret" />
        {revealed && single ? (
          <code className="min-w-0 select-all whitespace-pre-wrap break-all font-mono text-ink">
            {message.text}
          </code>
        ) : revealed ? (
          <span className="min-w-0 flex-1 text-xs font-semibold uppercase tracking-wide text-ink-secondary">
            Secret · {parts.filter((p) => !p.heading).length} parts
          </span>
        ) : (
          <span className="font-mono tracking-widest text-ink" aria-label="Hidden secret">
            ••••••••
          </span>
        )}
        <button
          type="button"
          onClick={() => setRevealed((v) => !v)}
          className={secretButton}
          aria-pressed={revealed}
          aria-label={revealed ? "Hide secret" : "Reveal secret"}
          title={revealed ? "Hide" : "Reveal"}
        >
          {revealed ? <EyeOffIcon /> : <EyeIcon />}
        </button>
        {revealed && <CopyButton value={message.text} what={single ? "Secret" : "All"} />}
      </div>
      {revealed && !single && (
        <ul className="flex min-w-0 flex-col gap-1" aria-label="Secret parts" data-secret-parts>
          {parts.map((part, i) => {
            // A heading ("Acme Store:") names the account below it: a title, nothing to copy.
            if (part.heading) {
              return (
                <li
                  key={`${i}:${part.value}`}
                  className={`min-w-0 break-words px-1 text-[13px] font-bold text-ink ${
                    i > 0 ? "mt-2" : ""
                  }`}
                  data-secret-heading
                >
                  {part.value}
                </li>
              );
            }
            const what = part.label ?? `Line ${i + 1}`;
            return (
              <li
                key={`${i}:${part.value}`}
                className="flex min-w-0 items-center gap-2 rounded-lg bg-surface/60 py-0.5 pl-2.5 pr-0.5"
              >
                {part.label && (
                  <span className="w-20 shrink-0 truncate text-xs text-ink-secondary">
                    {part.label}
                  </span>
                )}
                <code className="min-w-0 flex-1 select-all break-all font-mono text-ink">
                  {part.value}
                </code>
                <CopyButton value={part.value} what={what} />
              </li>
            );
          })}
        </ul>
      )}
      <p className="text-xs text-ink-secondary">Secret · deleted {expiresIn(message)}</p>
    </div>
  );
}

function ReplyQuote({ reply, channelId }: Readonly<{ reply: ReplySnapshot; channelId: string }>) {
  const author = useChat((s) => selectName(s, reply.userId));
  if (reply.deleted) {
    return (
      <p className="mb-0.5 mt-0.5 flex max-w-full items-center gap-1.5 rounded-md border-l-2 border-line bg-surface-sidebar/80 px-2 py-1 text-xs italic text-ink-secondary">
        <ReplyIcon className="shrink-0 not-italic" aria-hidden="true" />
        Original message deleted
      </p>
    );
  }
  return (
    <button
      type="button"
      onClick={() => jumpTo(channelId, reply.sk)}
      className="mb-0.5 mt-0.5 flex max-w-full items-start gap-1.5 rounded-md border-l-2 border-primary bg-surface-sidebar/80 px-2 py-1 text-left text-xs text-ink-secondary hover:bg-surface-hover"
      aria-label={`In reply to ${author}: ${reply.preview}`}
    >
      <ReplyIcon className="mt-0.5 shrink-0" />
      <span className="min-w-0">
        <span className="font-semibold text-ink">{author}</span>{" "}
        <span className="line-clamp-2 break-words">
          {reply.preview || (reply.hasAttachments ? "📎 Attachment" : "")}
        </span>
      </span>
    </button>
  );
}

interface MessageItemProps {
  message: ChatMessage;
  grouped: boolean;
  mine: boolean;
  /** The newest message of the conversation (where a DM shows its read receipt). */
  last?: boolean;
  /** Opens this message's thread; absent inside a thread (replies have no threads). */
  onOpenThread?: (message: ChatMessage) => void;
}

/** "3 replies · last reply 2h ago", with the repliers' avatars; opens the thread. */
function ThreadSummary({
  message,
  onOpen,
}: Readonly<{ message: ChatMessage; onOpen: (message: ChatMessage) => void }>) {
  const nameOf = useNameOf();
  const count = message.replyCount ?? 0;
  if (count === 0) return null;
  const who = message.replyUserIds ?? [];
  return (
    <button
      type="button"
      onClick={() => onOpen(message)}
      className="mt-1 flex items-center gap-2 rounded-lg px-1 py-1 text-left text-xs hover:bg-surface-hover"
      aria-label={`Open thread: ${count} ${count === 1 ? "reply" : "replies"}`}
    >
      <span className="flex -space-x-1" aria-hidden="true">
        {who.slice(-3).map((id) => (
          <span key={id} className="rounded-lg ring-2 ring-surface">
            <Avatar name={nameOf(id)} size="xs" />
          </span>
        ))}
      </span>
      <span className="font-semibold text-primary">
        {count} {count === 1 ? "reply" : "replies"}
      </span>
      {message.lastReplyAt && (
        <span className="text-ink-secondary">
          Last reply{" "}
          {formatDay(message.lastReplyAt) === "Today"
            ? formatTime(message.lastReplyAt)
            : formatDay(message.lastReplyAt)}
        </span>
      )}
    </button>
  );
}

/** "(edited)" after the time, with the edit's time on hover. */
function EditedMark({ editedAt }: Readonly<{ editedAt?: number }>) {
  return (
    <span
      className="text-xs text-ink-secondary"
      title={editedAt ? `Edited at ${formatTime(editedAt)}` : "Edited"}
    >
      (edited)
    </span>
  );
}

/** "via WhatsApp": its author wrote it from their own WhatsApp (the remote control). */
function ViaWhatsAppMark() {
  return (
    <span className="text-xs text-ink-secondary" title="Written from WhatsApp">
      via WhatsApp
    </span>
  );
}

/**
 * Read receipt of your newest message in a DM: shown once the other person's
 * watermark covers it (derived from the channel's reads, never per message).
 */
function ReadReceipt({ message }: Readonly<{ message: ChatMessage }>) {
  // A primitive from the selector: a fresh array each render would loop useSyncExternalStore.
  const read = useChat((s) => readBy(message, s.reads[message.channelId]).length > 0);
  if (!read) return null;
  return (
    <span className="mt-0.5 flex items-center gap-1 text-[11px] text-ink-secondary">
      <CheckCheckIcon className="text-primary" />
      Read
    </span>
  );
}

/** Avatars shown before "+N" in a channel's "Seen by". */
const SEEN_AVATARS = 3;

/**
 * Channels: who has caught up, under the newest message — "Seen by Ana, Luis
 * and 3 others" with their avatars (everyone's names in the tooltip). Derived
 * from each member's read watermark on the channel, like DMs' "Read".
 */
function ChannelSeenBy({ message }: Readonly<{ message: ChatMessage }>) {
  const nameOf = useNameOf();
  // A string from the selector (stable across renders), split back into ids.
  const readers = useChat((s) =>
    readBy(message, s.reads[message.channelId])
      .filter((id) => id !== s.me?.userId)
      .join(","),
  );
  if (!readers) return null;
  const names = readers.split(",").map((id) => nameOf(id));
  const line = seenByLine(names);
  return (
    <span
      className="mt-1 flex items-center gap-1.5 text-[11px] text-ink-secondary"
      title={`Seen by ${names.join(", ")}`}
    >
      <span className="flex -space-x-1" aria-hidden="true">
        {names.slice(0, SEEN_AVATARS).map((name, i) => (
          <span key={`${name}-${i}`} className="rounded-lg ring-2 ring-surface">
            <Avatar name={name} size="xs" />
          </span>
        ))}
      </span>
      <CheckCheckIcon className="text-primary" />
      {line}
    </span>
  );
}

export const MessageItem = memo(function MessageItem({
  message,
  grouped,
  mine,
  last = false,
  onOpenThread,
}: Readonly<MessageItemProps>) {
  const mentionMarks = useMentionMarks();
  // Phase 56: Markdown (a pasted doc, README or AI answer) renders formatted.
  // Phase 88: a message that is code (pasted terminal output, JSON, a snippet)
  // shows as a code block, its spaces kept, and gets a copy button; so does one
  // with ``` blocks.
  const code = useMemo(
    () =>
      message.isSecret || message.kind || message.deletedAt ? null : copyableCode(message.text),
    [message.text, message.isSecret, message.kind, message.deletedAt],
  );
  const { html, rich } = useMemo(
    () =>
      looksLikeCode(message.text)
        ? { html: `<pre><code>${escapeHtml(message.text.trim())}</code></pre>`, rich: false }
        : renderMessageMarkdown(message.text, mentionMarks),
    [message.text, mentionMarks],
  );
  // Phase 33: YouTube links get a click-to-play player under the text (never for secrets or cards).
  const videos = useMemo(
    () =>
      message.isSecret || message.kind || message.deletedAt ? [] : youTubeVideosIn(message.text),
    [message.text, message.isSecret, message.kind, message.deletedAt],
  );
  // Phase 63: the first other link shows its page's preview (never for secrets or cards).
  const previewLink = useMemo(
    () =>
      message.isSecret || message.kind || message.deletedAt ? null : previewLinkIn(message.text),
    [message.text, message.isSecret, message.kind, message.deletedAt],
  );
  const time = formatTime(message.createdAt);
  // One string, not the whole directory: a refresh re-renders this row only if its name changed.
  const directoryName = useChat((s) => selectName(s, message.userId, message.userEmail));
  // Phase 83: the person on WhatsApp is known by their profile name there.
  const name =
    message.whatsapp?.direction === "in"
      ? message.whatsapp.name?.trim() || directoryName
      : directoryName;
  // Phase 55: the team always sees who's from outside MindfulTech (a guest doesn't need it).
  const fromOutside = useChat(
    (s) => s.me?.role !== "guest" && s.users[message.userId]?.role === "guest",
  );
  const myUserId = useChat((s) => s.me?.userId);
  const role = useChat((s) => s.me?.role);
  const sent = !message.status;
  const tombstone = !!message.deletedAt;
  // Phase 61: a sent message's images open in its conversation's gallery.
  const around = sent ? imageAtOf(message) : undefined;
  const gallery = useMemo(
    () => (around ? { channelId: message.channelId, around } : undefined),
    [around, message.channelId],
  );
  // The trash icon: only for the author and workspace admins (Phase 32).
  const canDelete = sent && !!myUserId && canDeleteMessage(message, myUserId, role);
  // Phase 38: any member pins (not in an archived channel, never a secret).
  const archived = useChat(
    (s) => s.channels.find((c) => c.channelId === message.channelId)?.archived ?? false,
  );
  const canPin = sent && !tombstone && !archived && role !== "guest" && canPinMessage(message);
  const pinnedBy = useChat((s) =>
    message.pinnedAt && message.pinnedBy ? selectName(s, message.pinnedBy, undefined) : null,
  );
  const [deleting, setDeleting] = useState(false);
  const pressed = usePressed((s) => s.id === message.messageId);
  // Phase 38: just jumped to (from Pinned, or Files & Links).
  const highlighted = useChat((s) => s.highlightSk === message.sk);
  const toolbar = useToolbar(pressed);
  const setPressed = usePressed((s) => s.set);
  const setReplyTo = useChat((s) => s.setReplyTo);
  const { offset, touchY, ref, handlers } = useMessageGestures({
    enabled: sent && !tombstone,
    onLongPress: () => setPressed(message.messageId),
    onSwipeRight: () => setReplyTo(message.channelId, snapshotOf(message)),
  });
  const setEditing = useChat((s) => s.setEditing);
  const [menu, setMenu] = useState<{ x: number; y: number; context: MenuContext } | null>(null);
  const closeMenu = useCallback(() => setMenu(null), []);

  // Right-click (or the context-menu key): our menu instead of the browser's.
  // Touch screens keep the long-press toolbar; images, media and fields keep
  // the browser's own menu (save image, spelling…).
  function onContextMenu(e: React.MouseEvent<HTMLDivElement>) {
    if (!window.matchMedia("(hover: hover)").matches || tombstone) return;
    const target = e.target as Element;
    if (target.closest("img, video, audio, input, textarea, [data-message-menu]")) return;
    e.preventDefault();
    const el = e.currentTarget;
    const selected = window.getSelection();
    const selection =
      selected && !selected.isCollapsed && el.contains(selected.anchorNode)
        ? selected.toString()
        : "";
    const anchor = target.closest("a[href]");
    const link = anchor ? new URL(anchor.getAttribute("href") ?? "", location.href).href : null;
    // From the keyboard there's no pointer: open at the message instead.
    const keyboard = e.clientX === 0 && e.clientY === 0;
    const box = el.getBoundingClientRect();
    setMenu({
      x: keyboard ? box.left + 48 : e.clientX,
      y: keyboard ? box.top + 8 : e.clientY,
      context: { mine, canThread: !!onOpenThread, selection, link, canDelete, canPin },
    });
  }

  return (
    <div
      ref={ref}
      data-message-id={message.messageId}
      {...handlers}
      onContextMenu={onContextMenu}
      className={`group relative flex gap-3 px-4 transition-colors [touch-action:pan-y] [@media(hover:hover)]:hover:bg-surface-sidebar/70 [@media(hover:none)]:select-none [@media(hover:none)]:[-webkit-touch-callout:none] ${
        pressed ? "bg-surface-sidebar" : ""
      } ${highlighted ? "bg-primary/15 ring-1 ring-inset ring-primary/50 duration-700" : ""} ${
        grouped ? "py-0.5" : "pt-3 pb-0.5"
      } ${message.status === "pending" ? "opacity-70" : ""}`}
    >
      {offset > 0 && (
        <span
          aria-hidden="true"
          // At the finger's height: on a message taller than the screen the
          // middle may be off screen.
          className="absolute left-2 -translate-y-1/2 text-primary"
          style={{ top: touchY, opacity: Math.min(1, offset / 60) }}
        >
          <ReplyIcon />
        </span>
      )}
      <div
        className="flex min-w-0 flex-1 gap-3"
        style={offset ? { transform: `translateX(${offset}px)` } : undefined}
      >
        <div className="w-9 shrink-0">
          {grouped ? (
            <time
              className="invisible block pt-1.5 text-right text-[10px] text-ink-secondary group-hover:visible"
              title={message.isEdited ? "Edited" : undefined}
            >
              {time}
            </time>
          ) : (
            <Avatar name={name} mine={mine} />
          )}
        </div>

        <div className="min-w-0 flex-1">
          {!grouped && (
            <div className="flex items-baseline gap-2">
              <span className="text-sm font-semibold text-ink" title={message.userEmail}>
                {name}
              </span>
              {fromOutside && (
                <span className="self-center">
                  <GuestBadge />
                </span>
              )}
              <time
                className="text-xs text-ink-secondary"
                dateTime={new Date(message.createdAt).toISOString()}
              >
                {time}
              </time>
              {message.via === "whatsapp" && <ViaWhatsAppMark />}
              {message.isEdited && <EditedMark editedAt={message.editedAt} />}
            </div>
          )}

          {message.pinnedAt && !tombstone && (
            <p
              className="mt-0.5 flex items-center gap-1 text-xs font-medium text-primary"
              data-pinned
            >
              <PinIcon aria-hidden="true" />
              Pinned{pinnedBy ? ` by ${pinnedBy}` : ""}
            </p>
          )}

          {tombstone && (
            <p className="mt-0.5 inline-flex items-center gap-1.5 rounded-2xl rounded-tl-sm border border-dashed border-line px-3 py-1.5 text-sm italic text-ink-secondary">
              <TrashIcon className="not-italic" aria-hidden="true" />
              This message was deleted.
            </p>
          )}

          {message.replyTo && <ReplyQuote reply={message.replyTo} channelId={message.channelId} />}

          {message.isSecret && <SecretBody message={message} mine={mine} />}

          {message.kind === "ai_notes" && message.aiNotes && (
            <AiNotesCard message={message} mine={mine} />
          )}

          {message.kind === "vault" && message.vault && (
            <VaultSecretCard card={message.vault} mine={mine} />
          )}

          {message.kind === "meeting" && message.meeting && (
            <MeetingCard
              card={message.meeting}
              channelId={message.channelId}
              mine={mine}
              myUserId={myUserId}
            />
          )}

          {message.text && !message.isSecret && !message.kind && (
            <div
              className={code === null ? "contents" : "group/code relative inline-block max-w-full"}
            >
              <div
                className={`md mt-0.5 inline-block max-w-full break-words rounded-2xl rounded-tl-sm text-sm leading-relaxed text-ink ${
                  rich ? "md-notes md-rich px-4 py-3" : "px-3 py-1.5"
                } ${mine ? "bg-primary/15" : "bg-surface-sidebar"} ${
                  message.status === "failed" ? "ring-1 ring-error" : ""
                }`}
                data-rich={rich || undefined}
                // Safe: renderMarkdown escapes all HTML before adding its own tags.
                dangerouslySetInnerHTML={{ __html: html }}
              />
              {code !== null && <CopyCodeButton code={code} />}
            </div>
          )}

          {videos.map((video) => (
            <YouTubePreview key={video.id} video={video} />
          ))}
          {previewLink && <LinkPreviewCard url={previewLink} />}

          {/* On its way (Phase 39): its files from the local copies, as they go up. */}
          {message.status && outbox.files(message.clientId).length > 0 ? (
            <OutgoingFiles message={message} />
          ) : (
            message.attachments.length > 0 && (
              <div className="mt-1.5 flex flex-wrap gap-2">
                {message.attachments.map((a) => (
                  <Attachment key={a.key} attachment={a} gallery={gallery} />
                ))}
              </div>
            )
          )}
          {/* Phase 58: a voice message's text, on demand (once it's stored on the server). */}
          {!message.status && !tombstone && <VoiceTranscript message={message} />}

          {grouped && message.via === "whatsapp" && <ViaWhatsAppMark />}
          {grouped && message.isEdited && <EditedMark editedAt={message.editedAt} />}
          {onOpenThread && sent && <ThreadSummary message={message} onOpen={onOpenThread} />}

          {!message.status && !tombstone && <Reactions message={message} />}

          {mine && last && sent && isDmChannel(message.channelId) && (
            <ReadReceipt message={message} />
          )}
          {last && sent && !isDmChannel(message.channelId) && <ChannelSeenBy message={message} />}

          {message.status && <SendStatus message={message} />}
        </div>
      </div>

      {toolbar && sent && !tombstone && (
        <MessageActions
          message={message}
          pressed={pressed}
          mine={mine}
          onOpenThread={onOpenThread}
          onDelete={canDelete ? () => setDeleting(true) : undefined}
          canPin={canPin}
        />
      )}
      {deleting && <DeleteMessageModal message={message} onClose={() => setDeleting(false)} />}
      {menu && (
        <MessageContextMenu
          message={message}
          x={menu.x}
          y={menu.y}
          context={menu.context}
          onClose={closeMenu}
          onReply={() => setReplyTo(message.channelId, snapshotOf(message))}
          onThread={() => onOpenThread?.(message)}
          onEdit={() =>
            setEditing(message.channelId, {
              sk: message.sk,
              messageId: message.messageId,
              text: message.text,
            })
          }
          onDelete={() => setDeleting(true)}
        />
      )}
    </div>
  );
});
