import {
  compareIds,
  dmChannelId,
  isDmChannel,
  MAX_PINNED_CHATS,
  projectStatusOf,
  pushLevelOf,
  type BoardEvent,
  type CalendarPushEvent,
  type CallEvent,
  type ChannelVisibility,
  type ProjectBoard,
  type ProjectStatus,
  type ErrorCode,
  type Message,
  type PresignAction,
  type PresignResultEvent,
  type ReplySnapshot,
} from "@mindfultech/shared";
import { ulid } from "ulid";
import { selectName, useChat, type ChatMessage } from "../store";
import { pendingMessageId } from "../store/messages";
import { useNotifications } from "../store/notifications";
import { getIdToken, SessionExpiredError } from "./auth";
import { calls } from "./call";
import { groupCalls } from "./groupCall";
import { isAppActive, watchActivity } from "./activity";
import { channelsToPrefetch } from "./channels";
import { boardActivity, calendarActivity, musicActivity, raiseAlert } from "./alerts";
import { notificationBody, prepareDesktopNotifications, shouldNotify } from "./desktop";
import { startHeartbeat } from "./heartbeat";
import { messagesApi } from "./messagesApi";
import { notesApi } from "./notesApi";
import { playMessageSound } from "./sounds";
import { TasksApiError } from "./tasksApi";
import { useTasks } from "../store/tasks";
import { useCalendar } from "../store/calendar";
import { useNotesHub } from "../store/notesHub";
import { recordingExtension, type CallRecording } from "./callRecorder";
import type { NotesClip } from "./clipRecorder";
import { outbox, type UploadTask } from "./outbox";
import { loadRecents } from "./recents";
import { WsClient, type DistributiveOmit } from "./ws";
import { useTimeLog } from "../store/timeLog";
import { useMusic } from "../store/music";

const ERROR_TEXT: Record<ErrorCode, string> = {
  BAD_REQUEST: "That request isn't valid.",
  UNAUTHORIZED: "Your session expired. Please sign in again.",
  CHANNEL_NOT_FOUND: "That channel doesn't exist or you don't have access.",
  CHANNEL_NAME_TAKEN: "A channel with that name already exists.",
  FILE_NOT_FOUND: "That file no longer exists.",
  BOARD_NOT_FOUND: "That board doesn't exist or you can't see it.",
  CALL_FULL: "That call is full: it holds up to 6 people.",
  FORBIDDEN: "You don't have permission to do that.",
  USER_NOT_FOUND: "That person doesn't exist or has never signed in.",
  MESSAGE_NOT_FOUND: "That message no longer exists.",
  RATE_LIMITED: "Slow down a little and try again in a moment.",
  WHATSAPP_WINDOW_CLOSED:
    "Not sent: more than 24 hours since their last WhatsApp message. Only an approved template can be sent now.",
  WHATSAPP_RECIPIENT_NOT_ALLOWED:
    "Not sent: this number isn't on the test number's list of allowed recipients. Add it in Meta (WhatsApp, API Setup) or switch to the real number.",
  WHATSAPP_UNAVAILABLE:
    "Not sent: WhatsApp is turned off, or this conversation belongs to a number we no longer use.",
  WHATSAPP_SEND_FAILED: "Not sent: WhatsApp didn't take the message. Try again in a moment.",
  INTERNAL_ERROR: "Something went wrong on the server. Please try again.",
};

/** What the user sees when a DM's other person no longer has an account. */
export const DM_UNAVAILABLE_TEXT = "This user is no longer available.";

/** The server refused a DM because the other person's account is gone. */
export class DmUnavailableError extends Error {
  constructor() {
    super(DM_UNAVAILABLE_TEXT);
    this.name = "DmUnavailableError";
  }
}

/** A DM open in flight, by its channel id (one at a time per DM). */
interface PendingDm extends Deferred<void> {
  requestId: string;
  promise: Promise<void>;
}

const SEND_TIMEOUT_MS = 15_000;
const REQUEST_TIMEOUT_MS = 15_000;
/** Phase 43: a clip that failed to reach Whisper is tried this many more times… */
const CLIP_RETRIES = 2;
/** …after this long, doubling each time. */
const CLIP_RETRY_MS = 2_000;

interface Deferred<T> {
  resolve: (value: T) => void;
  reject: (err: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

type PresignRequest = DistributiveOmit<PresignAction, "action" | "requestId">;

/** In front of the person (in the desktop app, per Tauri: see `activity.ts`). */
const isFocused = isAppActive;
/**
 * The directory is re-read, silently, whenever the app comes back to the
 * front (at most this often): an account deleted meanwhile leaves the DM
 * list without anyone clicking on it. It is also read on every connect.
 */
export const DIRECTORY_REFRESH_MS = 30_000;
/** Starts the `requestId` of a history fetched ahead. */
const AHEAD = "ahead:";
/** Histories are fetched ahead once the app has been connected this long (opening it comes first)… */
export const PREFETCH_DELAY_MS = 1500;
/** …one at a time, this long apart… */
export const PREFETCH_GAP_MS = 150;
/** …and an answer that takes longer than this ends it until the next connection. */
export const PREFETCH_TIMEOUT_MS = 10_000;
/** Keystrokes send `typing` at most this often… */
export const TYPING_INTERVAL_MS = 3000;
/** …and the indicator stays this long after the last one (slightly more than the interval). */
export const TYPING_SHOW_MS = 5000;

/** Fields of a channel its creator or an admin can edit. */
export interface ChannelEdit {
  /** Admins: archive (read-only, out of the sidebar) or restore. */
  archived?: boolean;
  name?: string;
  topic?: string;
  description?: string;
  /** `false` unlinks the board; `true` needs `board` unless the channel already has one. */
  isProject?: boolean;
  /** Informational (its own sidebar section), or a regular channel again. */
  informational?: boolean;
  /** In the Marketing section, or a regular channel again. */
  marketing?: boolean;
  /** Its project's priority: 1 first, 2 second, 3 third; 0 clears it. */
  priority?: number;
  /** Where its project stands: the colored dot after its name in the sidebar. */
  projectStatus?: ProjectStatus;
  board?: ProjectBoard;
}

/** Glue between the WebSocket and the store; one instance per signed-in session. */
class ChatController {
  private client: WsClient | null = null;
  private usersFetchedAt = 0;
  private readonly cleanups: Array<() => void> = [];
  private readonly presigns = new Map<string, Deferred<PresignResultEvent>>();
  private pendingCreate: (Deferred<string> & { name: string; requestId: string }) | null = null;
  /** Project statuses shown before the server confirmed them, by channel. */
  private readonly unconfirmedStatus = new Set<string>();
  private pendingName: (Deferred<void> & { name: string }) | null = null;
  /** A sent message's timeout, and how its `transmit` settles (confirmed, or not). */
  private readonly sendTimers = new Map<
    string,
    { timer: ReturnType<typeof setTimeout>; settle: (confirmed: boolean) => void }
  >();
  private readonly deletedListeners = new Set<(channelId: string, by: string) => void>();
  private readonly pendingDms = new Map<string, PendingDm>();
  private readonly dmFailedListeners = new Set<(channelId: string, userId: string) => void>();
  /** Phase 40: each ended call's notes request (whether its card was posted), by `callId`. */
  private readonly notesRequests = new Map<string, Promise<boolean>>();
  /** Phase 43: each call's clips on their way to Whisper, one after another, by `callId`. */
  private readonly clipUploads = new Map<string, Promise<void>>();
  /** Calls whose clips stopped being accepted (the call's limit, notes already requested). */
  private readonly clipsRefused = new Set<string>();
  /** Histories to fetch ahead since the last connection: `due` until it can start. */
  private readonly prefetch = {
    due: false,
    queue: [] as string[],
    /** `outdated`: a message of it changed since it was asked for, so its page may be older. */
    current: null as { channelId: string; requestId: string; outdated?: boolean } | null,
    /** How long the queue has waited for what the user opened. */
    waited: 0,
  };
  private prefetchTimer: ReturnType<typeof setTimeout> | undefined;
  /** The `lastMessageAt` each history was fetched ahead at: not again until it moves. */
  private readonly prefetchedAt = new Map<string, number>();
  /**
   * Messages only a history fetched ahead has brought, by channel: the page can
   * win the race against their own `message.new`, which must still count them as
   * unread (and does, once). Forgotten when the channel is opened.
   */
  private readonly unannounced = new Map<string, Set<string>>();
  /** Clips and notes requests not done yet: leaving the page now would lose them. */
  private notesInFlight = 0;

  constructor() {
    // The outbox sends a message through here once its files are up.
    outbox.attach((message) => this.transmit(message));
  }

  /**
   * Called when a channel or DM you can see is deleted (by anyone, you included),
   * before it leaves the store, so the UI can navigate away first.
   */
  onChannelDeleted(listener: (channelId: string, by: string) => void): () => void {
    this.deletedListeners.add(listener);
    return () => this.deletedListeners.delete(listener);
  }

  /**
   * Called when a DM couldn't be opened (the person's account is gone, or the
   * server didn't answer), so the UI can leave the conversation it was waiting on.
   */
  onDmFailed(listener: (channelId: string, userId: string) => void): () => void {
    this.dmFailedListeners.add(listener);
    return () => this.dmFailedListeners.delete(listener);
  }

  /** `socket`: the native app's call window goes through the app's own connection. */
  start(wsUrl: string, onSessionExpired: () => void, socket?: typeof WebSocket): void {
    if (this.client) return;
    const client = new WsClient({
      url: wsUrl,
      getToken: getIdToken,
      isSessionExpired: (err) => err instanceof SessionExpiredError,
      onSessionExpired,
      ...(socket && { WebSocketImpl: socket }),
    });
    this.client = client;
    const store = useChat.getState;
    prepareDesktopNotifications();
    useNotifications.getState().load(store().me?.userId ?? null);

    this.cleanups.push(
      client.onStatus((status) => store().setStatus(status)),

      client.onOpen(({ reconnected }) => {
        // Guests (externals) have their boards, since Phase 55 their private
        // channels, and since Phase 59 those channels' calls: never DM calls.
        const guest = store().me?.role === "guest";
        this.stopPrefetch();
        this.prefetch.due = true;
        client.send("channel", { op: "list" });
        client.send("user", { op: "list" });
        // The channel calls going on (Phase 36); after a reconnect, `groupCalls` asks.
        if (!reconnected) client.send("call", { signal: "rooms" });
        if (reconnected) {
          // A call being restored after a network drop can restart ICE now.
          if (!guest) calls.signalingReconnected();
          groupCalls.signalingReconnected();
          // A read mark sent on the dead socket never arrived: send it again.
          this.readSent.clear();
          const viewing = store().activeChannelId;
          if (viewing) this.sendReadMark(viewing);
          // Catch up on whatever happened while we were offline.
          store().invalidateInactive();
          const active = store().activeChannelId;
          if (active) this.loadHistory(active, "initial");
        }
      }),

      client.on("message.new", ({ message, clientId }) => {
        this.settleSend(clientId, true);
        outbox.confirmed(clientId);
        const s = store();
        const known =
          s.messagesByChannel[message.channelId]?.some((m) => m.messageId === message.messageId) &&
          !this.unannounced.get(message.channelId)?.delete(message.messageId);
        s.receiveMessage(message, clientId);
        useNotesHub.getState().upsert(message);
        if (!s.channels.some((c) => c.channelId === message.channelId)) {
          client.send("channel", { op: "list" }); // e.g. someone just opened a DM with us
        }
        const parentSk = message.parentSk ?? null;
        const viewing =
          message.channelId === s.activeChannelId &&
          isFocused() &&
          (parentSk === null || parentSk === this.activeThread);
        if (viewing) this.viewed(message.channelId);
        // Their message arrived: whatever they were typing is sent.
        s.setTyping(message.channelId, message.userId, null);
        this.incoming(message, viewing, known);
      }),

      client.on("history.page", ({ channelId, thread, items, nextCursor }) => {
        const s = store();
        if (thread) return s.receiveThreadHistory(thread.sk, items, nextCursor);
        const ahead = channelId === this.prefetch.current?.channelId;
        if (ahead && this.prefetch.current?.outdated && channelId !== s.activeChannelId) {
          s.historyFailed(channelId); // It could bring back what was just deleted.
          return this.prefetchNext(PREFETCH_GAP_MS);
        }
        if (ahead && channelId !== s.activeChannelId) {
          const had = new Set(s.messagesByChannel[channelId]?.map((m) => m.messageId));
          const fresh = items.map((m) => m.messageId).filter((id) => !had.has(id));
          this.unannounced.set(channelId, new Set(fresh));
        }
        s.receiveHistory(channelId, items, nextCursor);
        // Shown at once when tapped, and still read again then, as always: an event
        // of a conversation nobody has open may be lost, or overtake its page.
        if (ahead && channelId !== s.activeChannelId) s.markStale(channelId);
        if (channelId === s.activeChannelId && isFocused()) this.viewed(channelId);
        if (ahead) this.prefetchNext(PREFETCH_GAP_MS);
      }),
      client.on("message.thread_updated", (event) => store().applyThreadUpdate(event)),

      client.on("user.list", ({ users, online }) => {
        this.usersFetchedAt = Date.now();
        store().setUsers(users, online);
      }),

      // Presence (Phase 7).
      client.on("user.connected", ({ userId }) => store().setPresence(userId, true)),
      client.on("user.disconnected", ({ userId }) => store().setPresence(userId, false)),

      client.on("channel.deleted", ({ channelId, by }) => {
        // Listeners first (they move off the channel), then forget it.
        this.deletedListeners.forEach((fn) => fn(channelId, by));
        store().removeChannel(channelId);
      }),

      client.on("user.updated", ({ user }) => {
        store().upsertUser(user);
        const pending = this.pendingName;
        if (pending && user.userId === store().me?.userId && user.displayName === pending.name) {
          clearTimeout(pending.timer);
          this.pendingName = null;
          pending.resolve();
        }
      }),

      client.on("message.reaction", ({ channelId, sk, reactions }) =>
        store().setReactions(channelId, sk, reactions),
      ),
      client.on("message.updated", (event) => {
        this.outdatePrefetch(event.channelId);
        const { channelId, sk, text, editedAt, meeting, aiNotes, deletedAt, replyTo } = event;
        if (deletedAt) {
          store().applyTombstone(channelId, sk, deletedAt);
          useNotesHub.getState().remove(channelId, sk);
        } else if (replyTo) store().applyQuote(channelId, sk, replyTo);
        else if (meeting) store().updateMeetingCard(channelId, sk, meeting, text);
        else if (aiNotes) {
          store().updateAiNotes(channelId, sk, aiNotes, text);
          useNotesHub.getState().update(channelId, sk, aiNotes, text);
        } else store().applyEdit(channelId, sk, text, editedAt ?? Date.now());
      }),
      // Deleted by its author or an admin (Phase 32): gone at once, everywhere.
      client.on("message.deleted", ({ channelId, sk }) => {
        this.outdatePrefetch(channelId);
        if (this.activeThread === sk) store().showToast("This thread's message was deleted.");
        store().removeMessage(channelId, sk);
        useNotesHub.getState().remove(channelId, sk);
      }),
      client.on("channel.read", ({ channelId, userId, sk, at }) => {
        const s = store();
        s.setReadMark(channelId, userId, { sk, at });
        // You read it on another device: this one's badge follows, and the
        // bell too once nothing in it is unread any more.
        if (userId === s.me?.userId) {
          s.recountUnread(channelId, sk);
          if (!store().unread[channelId]) useNotifications.getState().markChannelRead(channelId);
        }
      }),
      // You opened the bell on another device: this one's badge goes too.
      client.on("notifications.read", () => useNotifications.getState().markAllRead()),
      client.on("user.typing", ({ channelId, userId }) => {
        const s = store();
        if (userId === s.me?.userId) return;
        s.setTyping(channelId, userId, Date.now() + TYPING_SHOW_MS);
      }),

      // A channel someone created (or yours, on another device): into the
      // sidebar now. With your `requestId`, it's the answer to your create.
      client.on("channel.created", ({ channel, requestId }) => {
        store().addChannel(channel);
        const pending = this.pendingCreate;
        if (pending && requestId === pending.requestId) {
          clearTimeout(pending.timer);
          this.pendingCreate = null;
          pending.resolve(channel.channelId);
        }
      }),
      client.on("channel.updated", ({ channel }) => {
        this.unconfirmedStatus.delete(channel.channelId);
        store().updateChannel(channel);
      }),
      client.on("user.prefs", ({ pinned, channelOrder }) => {
        store().setPinned(pinned);
        // Older servers don't send it: keep what we have.
        if (channelOrder) store().setChannelOrder(channelOrder);
      }),
      client.on("message.pinned", (event) => store().applyPin(event)),

      client.on("channel.list", ({ channels, unread }) => {
        const s = store();
        s.setChannels(channels, unread);
        // The server counted from your read mark; what's on screen is read.
        if (s.activeChannelId && isFocused()) s.markRead(s.activeChannelId);
        this.startPrefetch();
        const pending = this.pendingCreate;
        const created = pending && channels.find((c) => c.type !== "dm" && c.name === pending.name);
        if (pending && created) {
          clearTimeout(pending.timer);
          this.pendingCreate = null;
          pending.resolve(created.channelId);
        }
      }),

      client.on("channel.dm_opened", ({ channelId, requestId }) => {
        const pending = this.pendingDms.get(channelId);
        if (!pending || (requestId && pending.requestId !== requestId)) return;
        clearTimeout(pending.timer);
        this.pendingDms.delete(channelId);
        pending.resolve();
      }),

      client.on("presign.result", (event) => {
        const deferred = this.presigns.get(event.requestId);
        if (!deferred) return;
        clearTimeout(deferred.timer);
        this.presigns.delete(event.requestId);
        deferred.resolve(event);
      }),

      client.on("error", ({ code, message, requestId }) => {
        // Of a history fetched ahead: nobody asked for it, however late it comes.
        if (requestId?.startsWith(AHEAD)) {
          if (requestId === this.prefetch.current?.requestId) this.prefetchFailed();
          return;
        }
        const text = ERROR_TEXT[code] ?? message ?? "Unknown error.";
        // Phase 83: an error tied to a message being sent (WhatsApp refused it):
        // that message is marked as not sent now, not after the send's timeout.
        if (requestId && this.sendTimers.has(requestId)) this.failSend(requestId);
        const presign = requestId ? this.presigns.get(requestId) : undefined;
        const dm = requestId ? this.pendingDmByRequest(requestId) : undefined;
        if (dm) {
          clearTimeout(dm.pending.timer);
          this.pendingDms.delete(dm.channelId);
          dm.pending.reject(code === "USER_NOT_FOUND" ? new DmUnavailableError() : new Error(text));
        } else if (requestId && presign) {
          clearTimeout(presign.timer);
          this.presigns.delete(requestId);
          presign.reject(new Error(text));
        } else if (
          this.pendingCreate &&
          // Its own error; a server from before `requestId` only names the taken name.
          (requestId === this.pendingCreate.requestId || code === "CHANNEL_NAME_TAKEN")
        ) {
          clearTimeout(this.pendingCreate.timer);
          this.pendingCreate.reject(new Error(text));
          this.pendingCreate = null;
        } else if (code === "UNAUTHORIZED") {
          onSessionExpired();
        } else {
          store().showToast(text, "error");
          // A project status shown ahead of the server may be the one refused:
          // back to what the server has.
          if (this.unconfirmedStatus.size > 0) {
            this.unconfirmedStatus.clear();
            client.send("channel", { op: "list" });
          }
        }
      }),
    );

    // WebRTC signaling: the call managers own everything about calls.
    const routeCall = (event: CallEvent) =>
      isDmChannel(event.channelId) ? calls.handle(event) : groupCalls.handle(event);
    groupCalls.attach({
      send: (payload, key) => client.send("call", payload, key),
      myUserId: () => store().me?.userId ?? null,
      nameOf: (userId) => selectName(store(), userId),
      notify: (text) => store().showToast(text),
      postMessage: (channelId, text) => this.sendMessage(channelId, text, []),
      dmCallActive: () => calls.busy,
      onStarted: ({ channelId, by }) => {
        const s = store();
        const channel = s.channels.find((c) => c.channelId === channelId);
        raiseAlert(
          {
            kind: "message",
            title: `${selectName(s, by)} started a call${channel ? ` in #${channel.name}` : ""}`,
            body: "Join it from the channel's header.",
            url: `/app/${encodeURIComponent(channelId)}`,
            channelId,
          },
          { sound: false }, // no ringing for channel calls
        );
      },
    });
    calls.attach({
      send: (payload, key) => client.send("call", payload, key),
      busyElsewhere: () => groupCalls.busy,
      postMessage: (channelId, text) => this.sendMessage(channelId, text, []),
      myUserId: () => store().me?.userId ?? null,
      nameOf: (userId) => selectName(store(), userId),
      notify: (text) => store().showToast(text),
      uploadNotesClip: (call, clip) => this.queueClip(call, clip),
      submitNotes: (input, ready) => {
        // Phase 43: the notes are written from the clips, so all of them go first.
        // The ✨ card itself arrives over the socket (`message.new`, then `message.updated`).
        const requested = this.trackNotes(
          (async () => {
            await ready;
            await this.clipUploads.get(input.callId);
            this.clipUploads.delete(input.callId);
            this.clipsRefused.delete(input.callId);
            return notesApi.summarizeCall(input);
          })(),
        );
        this.notesRequests.set(
          input.callId,
          requested.then(
            () => true,
            () => false,
          ),
        );
        requested.catch((err: unknown) => {
          const why = err instanceof TasksApiError ? ` ${err.message}` : "";
          store().showToast(`✨ The AI notes couldn't be requested.${why}`);
        });
      },
      submitRecording: (call, recording) => void this.attachRecording(call, recording),
    });
    // Phase 43: clips still on their way to Whisper (or the notes request) would be lost.
    const onBeforeUnload = (event: BeforeUnloadEvent) => {
      if (this.notesInFlight === 0) return;
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", onBeforeUnload);
    this.cleanups.push(() => window.removeEventListener("beforeunload", onBeforeUnload));
    this.cleanups.push(
      // DM calls ring (`calls`); channel calls are rooms (`groupCalls`, Phase 36).
      client.on("call.offer", routeCall),
      client.on("call.answer", routeCall),
      client.on("call.ice_candidate", routeCall),
      client.on("call.decline", routeCall),
      client.on("call.end", routeCall),
      client.on("call.renegotiate", routeCall),
      client.on("call.room", (event) => groupCalls.onRoom(event)),
      client.on("call.rooms", ({ rooms }) => groupCalls.setRooms(rooms)),
      client.on("call.link", (event) => groupCalls.onLink(event)),
      // Phase 60: a channel's time log changed: an open one reads it again.
      client.on("time.updated", ({ channelId }) => useTimeLog.getState().changed(channelId)),
      // Phase 78: a music room changed (what plays, who listens) or was deleted.
      client.on("music.updated", (event) => {
        useMusic.getState().apply(event);
        // Phase 81: a new room or a new DJ is worth telling everyone.
        const me = useChat.getState().me;
        const alert = me ? musicActivity(event, me.userId) : null;
        if (alert) raiseAlert(alert);
      }),
    );

    // Back online: a dead socket reconnects now, an "open" one must prove it's alive.
    const onOnline = () => client.ping({ active: isAppActive() });
    window.addEventListener("online", onOnline);

    // Task Manager pushes (sent by the HTTP API's Lambda through this socket).
    const applyBoardEvent = (event: BoardEvent) => {
      const me = store().me;
      if (!me) return;
      useTasks.getState().applyEvent(event, me.userId);
      const activity = boardActivity(event, me.userId);
      if (activity) raiseAlert(activity);
    };
    // Company calendar pushes, the same way.
    const applyCalendarEvent = (event: CalendarPushEvent) => {
      const me = store().me;
      if (!me) return;
      useCalendar.getState().applyEvent(event, me);
      const activity = calendarActivity(event, me.userId, me.role);
      if (activity) raiseAlert(activity);
    };
    this.cleanups.push(
      client.on("board.task_created", applyBoardEvent),
      client.on("board.task_updated", applyBoardEvent),
      client.on("board.task_deleted", applyBoardEvent),
      client.on("board.updated", applyBoardEvent),
      client.on("board.deleted", applyBoardEvent),
      client.on("calendar.event_created", applyCalendarEvent),
      client.on("calendar.event_updated", applyCalendarEvent),
      client.on("calendar.event_deleted", applyCalendarEvent),
      // Keep the connection alive (API Gateway drops idle sockets after 10 minutes)
      // and tell the server whether we're in front of the person: it pushes to
      // their devices only while none of them is active.
      startHeartbeat(client, isAppActive),
      watchActivity((active) => {
        // Back in front (woken laptop, unlocked phone, focused desktop app): the
        // socket may have died silently meanwhile. The probe reconnects (and
        // catches up) if it did; a reconnect in backoff starts at once.
        if (client.status !== "open") {
          if (active) client.reconnectNow();
          return;
        }
        client.ping({ active });
        if (active) this.startPrefetch();
        // Back in front: re-read the directory in the background (the DM list
        // follows it), so names changed and accounts deleted elsewhere show here.
        if (active && Date.now() - this.usersFetchedAt > DIRECTORY_REFRESH_MS) {
          this.usersFetchedAt = Date.now();
          client.send("user", { op: "list" });
        }
      }),
      () => window.removeEventListener("online", onOnline),
    );

    client.connect();
  }

  stop(): void {
    this.stopPrefetch();
    this.prefetch.due = false;
    this.prefetchedAt.clear();
    this.unannounced.clear();
    // Hang up while the socket can still tell the other side.
    calls.detach();
    groupCalls.detach();
    this.client?.disconnect();
    this.client = null;
    // Requests in flight died with the socket; let the next session re-issue them.
    useChat.setState({ historyRequests: {} });
    useNotifications.getState().load(null); // saved alerts stay for the next sign-in
    this.cleanups.forEach((fn) => fn());
    this.cleanups.length = 0;
    for (const clientId of [...this.sendTimers.keys()]) this.settleSend(clientId, false);
    outbox.clear();
    for (const d of this.presigns.values()) {
      clearTimeout(d.timer);
      d.reject(new Error("Signed out"));
    }
    this.presigns.clear();
    for (const pending of [this.pendingCreate, this.pendingName]) {
      if (!pending) continue;
      clearTimeout(pending.timer);
      pending.reject(new Error("Signed out"));
    }
    this.pendingCreate = null;
    this.pendingName = null;
    // Dropped quietly (no toast on sign-out): nobody is waiting on them any more.
    for (const pending of this.pendingDms.values()) clearTimeout(pending.timer);
    this.pendingDms.clear();
  }

  /** Requests the newest page (`initial`) or the next older one (`older`). */
  loadHistory(channelId: string, kind: "initial" | "older", requestId?: string): void {
    const s = useChat.getState();
    if (!this.client || s.historyRequests[channelId]) return;
    // A DM that isn't in the list yet has no history to ask for: the server
    // would answer CHANNEL_NOT_FOUND (with nothing to tie it to this request)
    // and the list would wait forever. The layout loads it once the DM exists,
    // or leaves it when the open fails.
    if (isDmChannel(channelId) && !s.channels.some((c) => c.channelId === channelId)) return;
    const cursor = kind === "older" ? s.cursors[channelId] : undefined;
    // "stale" is the offline cache saying "there's more"; the next page's cursor
    // only arrives with a fresh first page, which `initial` fetches.
    if (kind === "older" && (!cursor || cursor === "stale")) return;
    s.historyRequested(channelId, kind);
    this.client.send("history", {
      channelId,
      ...(cursor && { cursor }),
      ...(requestId && { requestId }),
    });
  }

  /**
   * After each connection, the newest page of the conversations likeliest to be
   * opened next (`channelsToPrefetch`), so tapping one shows it at once. Only
   * what's missing or behind, a handful, one request at a time, and never ahead
   * of anything the user asked for. It only fills the store: nothing is marked
   * read, counted or notified. Not when the phone is saving data, nor in the
   * background (it starts when the app comes back to the front).
   */
  private startPrefetch(): void {
    if (!this.prefetch.due || !useChat.getState().channelsLoaded || !isFocused()) return;
    const { connection } = navigator as Navigator & { connection?: { saveData?: boolean } };
    if (connection?.saveData) return;
    this.prefetch.due = false;
    clearTimeout(this.prefetchTimer);
    this.prefetchTimer = setTimeout(() => {
      const s = useChat.getState();
      if (!s.me) return;
      this.prefetch.queue = channelsToPrefetch(
        s,
        loadRecents(s.me.userId).map((r) => r.channelId),
        (c) => this.needsHistory(c.channelId),
      );
      this.prefetch.waited = 0;
      this.prefetchNext(0);
    }, PREFETCH_DELAY_MS);
  }

  /** Whether `channelId`'s newest messages aren't all here (as far as its `lastMessageAt` tells). */
  private needsHistory(channelId: string): boolean {
    const s = useChat.getState();
    const at = s.channels.find((c) => c.channelId === channelId)?.lastMessageAt;
    if (at === undefined || channelId === s.activeChannelId) return false;
    if (!(channelId in s.cursors)) return true;
    if (!s.stale[channelId] || this.prefetchedAt.get(channelId) === at) return false;
    const newest = s.messagesByChannel[channelId]?.filter((m) => !m.status).at(-1);
    return !newest || newest.createdAt < at;
  }

  private prefetchNext(afterMs: number): void {
    clearTimeout(this.prefetchTimer);
    this.prefetch.current = null;
    if (this.prefetch.queue.length === 0) return;
    this.prefetchTimer = setTimeout(() => {
      const s = useChat.getState();
      if (this.client?.status !== "open") return;
      // Something the user opened is on its way: that first.
      if (Object.values(s.historyRequests).some(Boolean)) {
        this.prefetch.waited += PREFETCH_GAP_MS;
        // Never answered (it failed): no point in looking until the next connection.
        if (this.prefetch.waited > PREFETCH_TIMEOUT_MS) return this.stopPrefetch();
        return this.prefetchNext(PREFETCH_GAP_MS);
      }
      const channelId = this.prefetch.queue.shift()!;
      if (!this.needsHistory(channelId)) return this.prefetchNext(0);
      const at = s.channels.find((c) => c.channelId === channelId)?.lastMessageAt;
      if (at !== undefined) this.prefetchedAt.set(channelId, at);
      const requestId = AHEAD + crypto.randomUUID();
      this.prefetch.current = { channelId, requestId };
      this.loadHistory(channelId, "initial", requestId);
      this.prefetchTimer = setTimeout(() => this.prefetchFailed(), PREFETCH_TIMEOUT_MS);
    }, afterMs);
  }

  /**
   * A history fetched ahead was refused or never came: nobody asked for it, so
   * nothing is said, and the rest waits for the next connection. If its
   * conversation was opened meanwhile, it's asked for as usual.
   */
  private prefetchFailed(): void {
    const channelId = this.prefetch.current?.channelId;
    this.stopPrefetch();
    if (!channelId) return;
    useChat.getState().historyFailed(channelId);
    if (useChat.getState().activeChannelId === channelId) this.loadHistory(channelId, "initial");
  }

  private outdatePrefetch(channelId: string): void {
    const { current } = this.prefetch;
    if (current?.channelId === channelId) current.outdated = true;
  }

  private stopPrefetch(): void {
    clearTimeout(this.prefetchTimer);
    this.prefetch.queue = [];
    this.prefetch.current = null;
  }

  /** The thread the user is looking at (its replies count as seen on arrival). */
  private activeThread: string | null = null;

  setActiveThread(parentSk: string | null): void {
    this.activeThread = parentSk;
  }

  /** A page of a thread's replies: the first one, or older ones from its cursor. */
  loadThread(
    channelId: string,
    parent: { messageId: string; sk: string },
    kind: "initial" | "older",
  ): void {
    const s = useChat.getState();
    if (!this.client || s.threadRequests[parent.sk]) return;
    const cursor = kind === "older" ? s.threadCursors[parent.sk] : undefined;
    if (kind === "older" && !cursor) return;
    s.threadRequested(parent.sk, kind);
    this.client.send("history", {
      channelId,
      thread: { messageId: parent.messageId, sk: parent.sk },
      ...(cursor && { cursor }),
    });
  }

  /**
   * Shows the message at once (optimistic) and hands it to the outbox, which
   * sends it when its `files` are up, after the conversation's earlier
   * messages (as a reply when `replyTo` is set).
   */
  sendMessage(
    channelId: string,
    text: string,
    files: UploadTask[] = [],
    replyTo?: ReplySnapshot,
    /** A password or API key: masked for readers, deleted by the server after a week. */
    isSecret = false,
    /** A reply in this top-level message's thread. */
    thread?: { messageId: string; sk: string },
  ): void {
    const { me, addPending } = useChat.getState();
    if (!me) return;
    const clientId = ulid();
    const message: ChatMessage = {
      messageId: pendingMessageId(clientId),
      channelId,
      sk: "",
      userId: me.userId,
      userEmail: me.email,
      text,
      attachments: [],
      createdAt: Date.now(),
      clientId,
      status: "pending",
      ...(replyTo && { replyTo }),
      ...(isSecret && { isSecret: true as const }),
      ...(thread && { parentId: thread.messageId, parentSk: thread.sk }),
    };
    addPending(message);
    outbox.enqueue(message, files);
  }

  /**
   * Sends a failed message again, under the same `clientId`: only from the
   * `failed` state (a double tap, or a retry racing a late confirmation, does
   * nothing). The outbox uploads again whatever file failed and queues it
   * after the conversation's other messages; the server ignores a clientId it
   * already stored, so one message, however it raced.
   */
  retry(message: ChatMessage): void {
    const { clientId, channelId } = message;
    if (!clientId) return;
    const s = useChat.getState();
    const id = pendingMessageId(clientId);
    const current =
      s.messagesByChannel[channelId]?.find((m) => m.messageId === id) ??
      (message.parentSk ? s.threads[message.parentSk]?.find((m) => m.messageId === id) : undefined);
    if (current?.status !== "failed") return;
    if (outbox.retry(clientId)) return;
    // Not the outbox's (sent before this page loaded it): straight out again.
    s.setPendingStatus(channelId, clientId, "pending");
    void this.transmit(current);
  }

  /**
   * Sends one message (its files already up). Resolves `true` when the server
   * confirms it (`message.new`), `false` when it doesn't in `SEND_TIMEOUT_MS`
   * (it turns "failed": Retry) or the session ends.
   */
  private transmit({
    channelId,
    text,
    attachments,
    clientId,
    replyTo,
    isSecret,
    parentId,
    parentSk,
  }: ChatMessage): Promise<boolean> {
    if (!this.client || !clientId) return Promise.resolve(false);
    this.client.send(
      "message",
      {
        channelId,
        text,
        attachments: attachments.length ? attachments : undefined,
        clientId,
        ...(replyTo && { replyTo: { messageId: replyTo.messageId, sk: replyTo.sk } }),
        ...(isSecret && { isSecret }),
        ...(parentId && parentSk && { thread: { messageId: parentId, sk: parentSk } }),
      },
      clientId,
    );
    this.settleSend(clientId, false);
    return new Promise<boolean>((settle) => {
      const timer = setTimeout(() => {
        this.sendTimers.delete(clientId);
        useChat.getState().setPendingStatus(channelId, clientId, "failed");
        settle(false);
      }, SEND_TIMEOUT_MS);
      this.sendTimers.set(clientId, { timer, settle });
    });
  }

  /** The server refused the message sent as `clientId`: shown as failed, in whichever conversation. */
  private failSend(clientId: string): void {
    const s = useChat.getState();
    for (const [channelId, messages] of Object.entries(s.messagesByChannel)) {
      if (messages.some((m) => m.clientId === clientId && m.status)) {
        s.setPendingStatus(channelId, clientId, "failed");
      }
    }
    this.settleSend(clientId, false);
  }

  /** Ends a send's wait: confirmed by the server, or given up on. */
  private settleSend(clientId: string, confirmed: boolean): void {
    const pending = this.sendTimers.get(clientId);
    if (!pending) return;
    clearTimeout(pending.timer);
    this.sendTimers.delete(clientId);
    pending.settle(confirmed);
  }

  /** A finished call's AI notes are still on their way: closing the page now would lose them. */
  get writingNotes(): boolean {
    return this.notesInFlight > 0;
  }

  /** Counts `work` as in flight (see `notesInFlight`) until it settles. */
  private trackNotes<T>(work: Promise<T>): Promise<T> {
    this.notesInFlight++;
    void work.then(
      () => this.notesInFlight--,
      () => this.notesInFlight--,
    );
    return work;
  }

  /** Phase 43: sends a call's clip after the ones before it (never rejects). */
  private queueClip(
    call: { callId: string; channelId: string },
    clip: NotesClip & { speaker: string },
  ): void {
    const before = this.clipUploads.get(call.callId) ?? Promise.resolve();
    this.clipUploads.set(
      call.callId,
      this.trackNotes(before.then(() => this.uploadClip(call, clip))),
    );
  }

  /**
   * One clip to Whisper, retried a couple of times when the network or the
   * service fails (a clip lost is a gap in the notes). A refusal (the call's
   * limit) stops the call's later clips, with one toast.
   */
  private async uploadClip(
    { callId, channelId }: { callId: string; channelId: string },
    clip: NotesClip & { speaker: string },
  ): Promise<void> {
    if (this.clipsRefused.has(callId)) return;
    const query = {
      channelId,
      speaker: clip.speaker,
      startedAt: Math.round(clip.startedAt),
      durationMs: Math.max(1, Math.round(clip.durationMs)),
    };
    for (let attempt = 0; ; attempt++) {
      try {
        await notesApi.uploadClip(callId, query, clip.blob);
        return;
      } catch (err) {
        const status = err instanceof TasksApiError ? err.status : 0;
        const retry = status === 0 || status === 429 || status >= 500;
        if (status === 429 && err instanceof TasksApiError && /no more audio/i.test(err.message)) {
          this.clipsRefused.add(callId);
          useChat
            .getState()
            .showToast("✨ This call reached the AI notes limit: the rest won't be in the notes.");
          return;
        }
        if (!retry || attempt >= CLIP_RETRIES) {
          if (status === 409) this.clipsRefused.add(callId);
          useChat
            .getState()
            .showToast(
              `✨ Part of the call couldn't be transcribed.${
                err instanceof TasksApiError ? ` ${err.message}` : ""
              }`,
            );
          return;
        }
        await new Promise((r) => setTimeout(r, CLIP_RETRY_MS * 2 ** attempt));
      }
    }
  }

  /**
   * Phase 40: once a call's notes card is posted and its recording is ready,
   * uploads the recording (like any attachment of the conversation) and
   * attaches it to the card. No card, no recording: it's dropped.
   */
  private async attachRecording(
    { callId, channelId }: { callId: string; channelId: string },
    recording: Promise<CallRecording | null>,
  ): Promise<void> {
    const [posted, clip] = await Promise.all([
      this.notesRequests.get(callId) ?? Promise.resolve(false),
      recording,
    ]);
    this.notesRequests.delete(callId);
    if (!posted || !clip) return;
    try {
      // Loaded on demand: `upload` itself uses this module.
      const { startUpload } = await import("./upload");
      const day = new Date().toISOString().slice(0, 10);
      const file = new File([clip.blob], `call-${day}.${recordingExtension(clip.mimeType)}`, {
        type: clip.mimeType,
      });
      const task = startUpload(file, channelId);
      const uploaded = await task.start();
      task.dispose();
      await notesApi.attachAudio(callId, {
        key: uploaded.key,
        contentType: clip.mimeType,
        size: uploaded.size,
        durationMs: Math.max(1, Math.round(clip.durationMs)),
      });
    } catch {
      useChat
        .getState()
        .showToast("✨ The call's recording couldn't be saved. The notes are fine.");
    }
  }

  /**
   * Creates a channel (private by default) and invites `invitees` to it;
   * resolves with the new channel id once the updated list arrives.
   */
  async createChannel(
    rawName: string,
    visibility: ChannelVisibility = "private",
    invitees: string[] = [],
    /** Makes it a project channel: link this board, or create one named after the channel. */
    board?: ProjectBoard,
  ): Promise<string> {
    const client = this.client;
    if (!client) throw new Error("Not connected");
    if (this.pendingCreate) throw new Error("A channel is already being created");
    const name = rawName.trim(); // stored trimmed; `channel.list` is matched on it
    const channelId = await new Promise<string>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingCreate = null;
        reject(new Error("The server didn't respond. Please try again."));
      }, REQUEST_TIMEOUT_MS);
      const requestId = ulid();
      this.pendingCreate = { name, requestId, resolve, reject, timer };
      client.send("channel", {
        op: "create",
        requestId,
        name,
        visibility,
        ...(board && { isProject: true, board }),
      });
    });
    if (visibility === "private" && invitees.length > 0) this.invite(channelId, invitees);
    return channelId;
  }

  /**
   * Deletes a channel you created, or a DM you're in, with all its messages.
   * Everyone who could see it gets `channel.deleted`; errors arrive as toasts.
   */
  deleteChannel(channelId: string): void {
    this.client?.send("channel", { op: "delete", channelId });
  }

  /** Renames a channel (its creator or an admin); everyone sees `channel.updated`. */
  /** Name, topic and/or description; everyone in the channel gets `channel.updated`. */
  updateChannel(channelId: string, fields: ChannelEdit): void {
    const trimmed = Object.fromEntries(
      Object.entries(fields).map(([k, v]) => [k, typeof v === "string" ? v.trim() : v]),
    ) as ChannelEdit;
    this.client?.send("channel", { op: "update", channelId, ...trimmed });
  }

  /**
   * Sets where a channel's project stands (any member of it). Applied
   * at once, so the sidebar's dot changes with the click; the server's
   * `channel.updated` confirms it, for you and everyone else.
   */
  setProjectStatus(channelId: string, projectStatus: ProjectStatus): void {
    const s = useChat.getState();
    const channel = s.channels.find((c) => c.channelId === channelId);
    if (!channel || projectStatusOf(channel) === projectStatus) return;
    s.updateChannel({ ...channel, projectStatus });
    this.unconfirmedStatus.add(channelId);
    this.updateChannel(channelId, { projectStatus });
  }

  /**
   * Pins (or unpins) a conversation, channel or DM, to the sidebar's Pinned
   * section. Applied at once; the server's `user.prefs` (also sent to your
   * other devices) confirms it.
   */
  setPinned(channelId: string, pinned: boolean): void {
    const s = useChat.getState();
    const rest = s.pinned.filter((id) => id !== channelId);
    // The server would drop the oldest pin past the limit: say so instead.
    if (pinned && rest.length >= MAX_PINNED_CHATS) {
      s.showToast(`You can pin up to ${MAX_PINNED_CHATS} conversations. Unpin one first.`);
      return;
    }
    s.setPinned(pinned ? [channelId, ...rest] : rest);
    this.client?.send("user", { op: "pin", channelId, pinned });
  }

  /**
   * The bell's alerts were seen on this device (the bell or the Activity
   * screen was opened). Read here at once, without waiting for anything: the
   * badge goes the moment they are looked at. Then your other devices are
   * told (`notifications.read`), so their bells clear too.
   */
  markAlertsRead(): void {
    const alerts = useNotifications.getState();
    if (!alerts.alerts.some((a) => !a.read)) return;
    alerts.markAllRead();
    this.client?.send("user", { op: "alerts_read" });
  }

  /**
   * Your own order for the sidebar's channels, top to bottom (Phase 53).
   * Applied at once; the server keeps it and syncs your other devices.
   */
  setChannelOrder(channelOrder: string[]): void {
    useChat.getState().setChannelOrder(channelOrder);
    this.client?.send("user", { op: "order", channelOrder });
  }

  /**
   * A message arrived where you aren't looking: the pop, the unread count
   * (unless `known`: already in the list), and for DMs, private channels and
   * @mentions the bell (and the desktop app's notification while it's in the
   * background). Your own messages mark the conversation read instead.
   */
  private incoming(message: Message, viewing: boolean, known: boolean | undefined): void {
    const s = useChat.getState();
    const mine = message.userId === s.me?.userId;
    if (mine) {
      s.markRead(message.channelId); // you wrote: you read
      return;
    }
    if (viewing) return;
    // Phase 63: "X was removed…" lines: no sound, no badge, no notification.
    if (message.kind === "system") return;
    playMessageSound();
    // A brand-new DM isn't in the channel list yet; its id says what it is.
    const channel =
      s.channels.find((c) => c.channelId === message.channelId) ??
      (isDmChannel(message.channelId) ? ({ type: "dm" } as const) : undefined);
    const me = s.me && { ...s.me, displayName: s.users[s.me.userId]?.displayName };
    const notify = !!channel && !!me && shouldNotify(channel, message, me);
    // Thread replies show on their parent's counter, not the channel's badge
    // (like Slack, and like the server's count since Phase 36).
    if (!known && !message.parentSk) {
      s.bumpUnread(message.channelId, notify && channel?.type === "public");
    }
    if (!channel || !notify) return;
    const sender = selectName(s, message.userId, message.userEmail);
    const dm = channel.type === "dm";
    raiseAlert(
      {
        kind: pushLevelOf(channel.type) === "all" ? "message" : "mention",
        title: dm || !("name" in channel) ? sender : `${sender} in #${channel.name}`,
        body: notificationBody(message),
        url: `/app/${encodeURIComponent(message.channelId)}`,
        channelId: message.channelId,
      },
      { sound: false }, // the pop above already played
    );
  }

  /**
   * The user is looking at `channelId`: marks it read locally and, when the
   * list is scrolled to the bottom, tells the channel how far they've read.
   */
  viewed(channelId: string): void {
    const s = useChat.getState();
    this.unannounced.delete(channelId);
    s.markRead(channelId);
    // The bell follows the badge: this conversation's alerts are read too.
    useNotifications.getState().markChannelRead(channelId);
    this.sendReadMark(channelId);
  }

  /**
   * The newest `sk` sent as a read mark per channel (don't repeat it while the
   * echo is in flight). Cleared when the socket reconnects: a mark sent on a
   * socket that had silently died never reached the server, and keeping it
   * here would stop it from ever being sent again (Phase 36).
   */
  private readSent = new Map<string, string>();

  /**
   * Sends `read` for the newest message someone else wrote, at most once per
   * message: only while focused and scrolled to the bottom, and only if it is
   * past your current watermark. One write per "caught up", not per message.
   * (Your own messages need no mark, but replying must not leave theirs unread.)
   */
  sendReadMark(channelId: string): void {
    const s = useChat.getState();
    if (!this.client || !s.me || !isFocused() || !s.listAtBottom) return;
    if (channelId !== s.activeChannelId) return;
    const me = s.me.userId;
    const latest = [...(s.messagesByChannel[channelId] ?? [])]
      .reverse()
      .find((m) => !m.status && m.userId !== me);
    if (!latest) return;
    const mine = s.reads[channelId]?.[me];
    if (mine && mine.sk >= latest.sk) return;
    if (this.readSent.get(channelId) === latest.sk) return;
    this.readSent.set(channelId, latest.sk);
    this.client.send("read", { channelId, sk: latest.sk });
  }

  private typingSentAt = new Map<string, number>();

  /** Re-reads the directory (e.g. after inviting someone new to a board). */
  refreshUsers(): void {
    this.client?.send("user", { op: "list" });
  }

  /** Called on every keystroke; actually sends `typing` at most every `TYPING_INTERVAL_MS`. */
  typing(channelId: string): void {
    const now = Date.now();
    if (now - (this.typingSentAt.get(channelId) ?? 0) < TYPING_INTERVAL_MS) return;
    this.typingSentAt.set(channelId, now);
    this.client?.send("typing", { channelId });
  }

  /**
   * Deletes a message (yours, or anyone's as an admin; Phase 32). It goes
   * from the screen at once (a parent with replies becomes "This message was
   * deleted"); if the server refuses, it comes back with the reason.
   */
  async deleteMessage(message: ChatMessage): Promise<void> {
    const store = () => useChat.getState();
    const s = store();
    const keepsThread = !message.parentSk && (message.replyCount ?? 0) > 0;
    if (keepsThread) s.applyTombstone(message.channelId, message.sk, Date.now());
    else s.removeMessage(message.channelId, message.sk);
    try {
      await messagesApi.delete(message.channelId, message.sk);
    } catch (err) {
      if (err instanceof TasksApiError && err.status === 404) return; // already gone
      store().restoreMessage(message);
      store().showToast(
        err instanceof TasksApiError ? err.message : "Couldn't delete the message. Try again.",
      );
    }
  }

  /**
   * Pins a message to its channel or unpins it (Phase 38). Everyone in it,
   * you included, hears `message.pinned`; refusals arrive as toasts.
   */
  pinMessage(message: { channelId: string; sk: string }, pinned: boolean): void {
    this.client?.send("pin", { channelId: message.channelId, sk: message.sk, pinned });
  }

  /**
   * "Jump to message" (Phase 38): the conversation's list scrolls to it,
   * loading older pages until it's there (see MessageList). A thread reply
   * jumps to its parent and opens the thread. The caller navigates.
   */
  jumpTo(target: { channelId: string; sk: string; parentSk?: string }): void {
    useChat
      .getState()
      .setJumpTarget(
        target.parentSk
          ? { channelId: target.channelId, sk: target.parentSk, openThread: true }
          : { channelId: target.channelId, sk: target.sk },
      );
  }

  /** Replaces the text of one of your messages; the server answers with `message.updated`. */
  editMessage(channelId: string, sk: string, text: string): void {
    this.client?.send("edit", { channelId, sk, text });
  }

  /** Adds people to a private channel you created; errors arrive as toasts. */
  invite(channelId: string, userIds: string[]): void {
    if (userIds.length === 0) return;
    this.client?.send("channel", { op: "invite", channelId, userIds });
  }

  /**
   * Takes someone out of a private channel (Phase 55; its creator or an
   * admin). An external loses it at once; everyone gets the new lists.
   */
  removeMember(channelId: string, userId: string): void {
    this.client?.send("channel", { op: "remove", channelId, userId });
  }

  /** Sets your display name; resolves when the server confirms it. */
  updateDisplayName(displayName: string): Promise<void> {
    const client = this.client;
    if (!client) return Promise.reject(new Error("Not connected"));
    const name = displayName.trim();
    this.pendingName?.reject(new Error("Replaced by a newer change"));
    if (this.pendingName) clearTimeout(this.pendingName.timer);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingName = null;
        reject(new Error("The server didn't respond. Please try again."));
      }, REQUEST_TIMEOUT_MS);
      this.pendingName = { name, resolve, reject, timer };
      client.send("user", { op: "update", displayName: name });
    });
  }

  /** Adds or removes your `emoji` reaction, updating the UI right away. */
  toggleReaction(message: ChatMessage, emoji: string): void {
    const s = useChat.getState();
    const me = s.me;
    if (!me || !this.client || message.status) return;
    const current = message.reactions ?? {};
    const mine = current[emoji]?.includes(me.userId) ?? false;
    const users = mine
      ? (current[emoji] ?? []).filter((id) => id !== me.userId)
      : [...(current[emoji] ?? []), me.userId].sort(compareIds);
    const next = { ...current };
    if (users.length > 0) next[emoji] = users;
    else delete next[emoji];
    // Optimistic; the server's `message.reaction` broadcast is the source of truth.
    s.setReactions(message.channelId, message.sk, next);
    this.client.send("react", {
      channelId: message.channelId,
      sk: message.sk,
      emoji,
      op: mine ? "remove" : "add",
    });
  }

  /**
   * Opens (or creates) the DM with `userId` and returns its channel id right
   * away; the open itself settles in the background (`initDm`). If it fails,
   * nothing is left hanging: a toast says why, and `onDmFailed` listeners
   * (the layout) take the user out of the conversation.
   */
  openDm(userId: string): string | null {
    const me = useChat.getState().me;
    if (!me || !this.client) return null;
    const channelId = dmChannelId(me.userId, userId);
    void this.initDm(channelId, userId);
    return channelId;
  }

  /** Waits for the server to open the DM; any failure is handled here, never thrown. */
  private async initDm(channelId: string, userId: string): Promise<void> {
    try {
      await this.requestDm(channelId, userId);
    } catch (err) {
      const s = useChat.getState();
      // Nothing more will arrive for it: no spinner may keep waiting.
      s.historyFailed(channelId);
      if (err instanceof DmUnavailableError) {
        // The server has just removed their profile: a fresh directory drops them.
        this.refreshUsers();
        s.showToast(DM_UNAVAILABLE_TEXT, "info");
      } else {
        s.showToast(
          err instanceof Error ? err.message : "Couldn't open the conversation.",
          "error",
        );
      }
      for (const listener of this.dmFailedListeners) listener(channelId, userId);
    }
  }

  /**
   * Asks the server to open the DM; resolves on its `channel.dm_opened`,
   * rejects on its error (`DmUnavailableError` for USER_NOT_FOUND) or after
   * REQUEST_TIMEOUT_MS. Two opens of the same DM share one request.
   */
  private requestDm(channelId: string, userId: string): Promise<void> {
    const client = this.client;
    if (!client) return Promise.reject(new Error("Not connected"));
    const inFlight = this.pendingDms.get(channelId);
    if (inFlight) return inFlight.promise;
    const requestId = ulid();
    let settle!: Pick<Deferred<void>, "resolve" | "reject">;
    const promise = new Promise<void>((resolve, reject) => (settle = { resolve, reject }));
    const timer = setTimeout(() => {
      if (this.pendingDms.get(channelId)?.requestId !== requestId) return;
      this.pendingDms.delete(channelId);
      settle.reject(new Error("The server didn't respond. Please try again."));
    }, REQUEST_TIMEOUT_MS);
    this.pendingDms.set(channelId, { ...settle, timer, requestId, promise });
    client.send("channel", { op: "dm", withUserId: userId, requestId });
    return promise;
  }

  private pendingDmByRequest(requestId: string) {
    for (const [channelId, pending] of this.pendingDms) {
      if (pending.requestId === requestId) return { channelId, pending };
    }
    return undefined;
  }

  presign(request: PresignRequest): Promise<PresignResultEvent> {
    const client = this.client;
    if (!client) return Promise.reject(new Error("Not connected"));
    const requestId = ulid();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.presigns.delete(requestId);
        reject(new Error("The server didn't respond. Please try again."));
      }, REQUEST_TIMEOUT_MS);
      this.presigns.set(requestId, { resolve, reject, timer });
      client.send("presign", { ...request, requestId });
    });
  }
}

export const chat = new ChatController();
