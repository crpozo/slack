import {
  MAX_ROOM_PARTICIPANTS,
  type CallRoom,
  type ParticipantKind,
  type WaitingGuest,
} from "@mindfultech/shared";
import { useEffect, useState, type ReactNode } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { useSpeakerControl } from "../lib/audioRoute";
import { useCall } from "../lib/call";
import { groupCalls, useGroupCall, type GroupCallView, type GroupPeerView } from "../lib/groupCall";
import { supportsScreenShare } from "../lib/media";
import { useChat, useNameOf } from "../store";
import { Avatar } from "./Avatar";
import {
  CheckIcon,
  CloseIcon,
  LinkIcon,
  MaximizeIcon,
  MinimizeIcon,
  MicIcon,
  MicOffIcon,
  PhoneIcon,
  PhoneOffIcon,
  SpeakerIcon,
  ScreenShareIcon,
  VideoIcon,
  VideoOffIcon,
} from "./icons";
import { useCallLayout } from "./CallLayer";
import { ReconnectingOverlay, useSecondsLeft } from "./Reconnecting";
import { StreamMedia } from "./StreamMedia";

// ---------------------------------------------------------------------------
// Channel calls (Phase 36): the header's Start/Join, the call panel above the
// channel's messages (a grid of everyone, or a shared screen on stage), the
// floating window elsewhere in the app, everyone's audio, and the notice when
// someone starts a call. The logic is `groupCalls` (lib/groupCall.ts).
// ---------------------------------------------------------------------------

const ICON_BUTTON =
  "rounded-md p-2 text-ink-secondary hover:bg-surface-hover hover:text-ink disabled:opacity-40";

function useElapsed(since: number | null): string {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (since === null) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [since]);
  if (since === null) return "";
  const total = Math.max(0, Math.floor((now - since) / 1000));
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
}

/** Phase 59: someone's name in a call: the seat's (guests, externals), else the directory's. */
const seatName = (p: { userId: string; name?: string }, nameOf: (id: string) => string) =>
  p.name ?? nameOf(p.userId);

/** "You", "Ana", "Ana and Luis", "Ana, Luis and 2 more". */
function namesOf(room: CallRoom, nameOf: (id: string) => string, me: string | undefined): string {
  const names = room.participants.map((p) => (p.userId === me ? "You" : seatName(p, nameOf)));
  if (names.length <= 2) return names.join(" and ");
  if (names.length === 3) return `${names[0]}, ${names[1]} and ${names[2]}`;
  return `${names[0]}, ${names[1]} and ${names.length - 2} more`;
}

/**
 * In a channel's header: Start a voice/video call, or, while one goes on,
 * who's in it and Join. Nothing rings: this is how people see it.
 */
export function ChannelCallButtons({
  channelId,
  label,
}: Readonly<{ channelId: string; label: string }>) {
  const room = useGroupCall((s) => s.rooms[channelId]);
  const inThisCall = useGroupCall((s) => s.call?.channelId === channelId);
  const inOtherCall = useGroupCall((s) => !!s.call && s.call.channelId !== channelId);
  const inDmCall = useCall((s) => s.call !== null);
  const me = useChat((s) => s.me?.userId);
  const nameOf = useNameOf();
  const busy = inOtherCall || inDmCall;

  if (room && !inThisCall) {
    const full = room.participants.length >= MAX_ROOM_PARTICIPANTS;
    return (
      <div className="flex items-center gap-1" data-room={room.roomId}>
        <span className="hidden -space-x-1 sm:flex" aria-hidden="true">
          {room.participants.slice(0, 4).map((p) => (
            <span key={p.userId} className="rounded-lg ring-2 ring-surface">
              <Avatar name={seatName(p, nameOf)} size="xs" mine={p.userId === me} />
            </span>
          ))}
        </span>
        <button
          type="button"
          onClick={() => void groupCalls.join(channelId, "audio")}
          disabled={busy || full}
          title={
            full
              ? `The call is full (${MAX_ROOM_PARTICIPANTS} people)`
              : `In the call: ${namesOf(room, nameOf, me)}`
          }
          aria-label={`Join the call in ${label} (${room.participants.length} in it)`}
          className="flex items-center gap-1.5 rounded-full bg-success px-3 py-1 text-sm font-semibold text-on-accent hover:brightness-95 disabled:opacity-50"
        >
          <PhoneIcon /> Join
          <span className="tabular-nums">· {room.participants.length}</span>
        </button>
        <button
          type="button"
          onClick={() => void groupCalls.join(channelId, "video")}
          disabled={busy || full}
          aria-label={`Join the call in ${label} with video`}
          title="Join with video"
          className={ICON_BUTTON}
        >
          <VideoIcon />
        </button>
      </div>
    );
  }
  if (inThisCall) {
    return (
      <span className="flex items-center gap-1.5 rounded-full bg-success/15 px-3 py-1 text-sm font-semibold text-ink">
        <span className="h-2 w-2 rounded-full bg-success" aria-hidden="true" /> In the call
      </span>
    );
  }
  return (
    <>
      <button
        type="button"
        onClick={() => void groupCalls.join(channelId, "audio")}
        disabled={busy}
        aria-label={`Start a voice call in ${label}`}
        title="Start a call"
        className={ICON_BUTTON}
      >
        <PhoneIcon />
      </button>
      <button
        type="button"
        onClick={() => void groupCalls.join(channelId, "video")}
        disabled={busy}
        aria-label={`Start a video call in ${label}`}
        title="Start a video call"
        className={ICON_BUTTON}
      >
        <VideoIcon />
      </button>
    </>
  );
}

export function ControlButton({
  label,
  highlight = false,
  danger = false,
  small = false,
  onClick,
  children,
}: Readonly<{
  label: string;
  highlight?: boolean;
  danger?: boolean;
  small?: boolean;
  onClick: () => void;
  children: ReactNode;
}>) {
  let tone = "bg-white/15 text-white hover:bg-white/25";
  if (danger) tone = "bg-error text-white hover:bg-error/85";
  else if (highlight) tone = "bg-white text-[#0E0D12] hover:bg-white/85";
  return (
    <button
      type="button"
      onClick={onClick}
      aria-label={label}
      title={label}
      className={`flex items-center justify-center rounded-full transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary ${
        small ? "h-9 w-9 text-lg" : "h-11 w-11 text-xl"
      } ${tone}`}
    >
      {children}
    </button>
  );
}

/**
 * Phase 59: copies the call's link (team only). Whoever opens it gives a name
 * and waits until someone in the call lets them in.
 */
function CopyLinkButton({ small = false }: Readonly<{ small?: boolean }>) {
  const [state, setState] = useState<"idle" | "busy" | "copied">("idle");
  const showToast = useChat((s) => s.showToast);
  useEffect(() => {
    if (state !== "copied") return;
    const timer = setTimeout(() => setState("idle"), 2000);
    return () => clearTimeout(timer);
  }, [state]);
  async function copy() {
    if (state === "busy") return;
    setState("busy");
    const url = await groupCalls.shareLink();
    try {
      if (!url) throw new Error("no link");
      await navigator.clipboard.writeText(url);
      setState("copied");
      showToast(
        "Call link copied. Whoever opens it waits until someone here lets them in.",
        "success",
      );
    } catch {
      setState("idle");
      showToast("Couldn't copy the call link. Try again.", "error");
    }
  }
  return (
    <ControlButton
      label={state === "copied" ? "Call link copied" : "Copy call link"}
      small={small}
      onClick={() => void copy()}
    >
      {state === "copied" ? <CheckIcon /> : <LinkIcon />}
    </ControlButton>
  );
}

export function Controls({
  call,
  small = false,
  canInvite = false,
}: Readonly<{ call: GroupCallView; small?: boolean; canInvite?: boolean }>) {
  // On a phone: moves the call between the earpiece and the loudspeaker.
  const speaker = useSpeakerControl();
  return (
    <>
      <ControlButton
        label={call.micOn ? "Mute microphone" : "Unmute microphone"}
        highlight={!call.micOn}
        small={small}
        onClick={() => groupCalls.toggleMic()}
      >
        {call.micOn ? <MicIcon /> : <MicOffIcon />}
      </ControlButton>
      {speaker && (
        <ControlButton
          label={speaker.label}
          highlight={speaker.on}
          small={small}
          onClick={speaker.toggle}
        >
          <SpeakerIcon />
        </ControlButton>
      )}
      <ControlButton
        label={call.camOn ? "Turn camera off" : "Turn camera on"}
        highlight={!call.camOn}
        small={small}
        onClick={() => void groupCalls.toggleCamera()}
      >
        {call.camOn ? <VideoIcon /> : <VideoOffIcon />}
      </ControlButton>
      {!small && supportsScreenShare() && (
        <ControlButton
          label={call.sharing ? "Stop sharing screen" : "Share screen"}
          highlight={call.sharing}
          onClick={() => void groupCalls.toggleScreenShare()}
        >
          <ScreenShareIcon />
        </ControlButton>
      )}
      {canInvite && call.roomId && <CopyLinkButton small={small} />}
    </>
  );
}

/** Phase 59: "Guest" (a client's account) or "External" (via a link) next to a name. */
export function KindBadge({ kind }: Readonly<{ kind?: ParticipantKind }>) {
  if (!kind) return null;
  return (
    <span
      className={`shrink-0 rounded px-1 text-[9px] font-semibold uppercase tracking-wide ${
        kind === "external" ? "bg-warning/80 text-[#0E0D12]" : "bg-primary/80 text-white"
      }`}
      data-badge={kind}
    >
      {kind === "external" ? "External" : "Guest"}
    </span>
  );
}

/**
 * Phase 59: people with the call's link, waiting in its lobby: "Ana wants to
 * join · Let in · Deny", for the team in the call (never guests).
 */
function WaitingPrompts({
  waiting,
  small = false,
}: Readonly<{ waiting: WaitingGuest[]; small?: boolean }>) {
  if (waiting.length === 0) return null;
  return (
    <ul
      className={`flex flex-col gap-1.5 ${small ? "px-3 pt-2" : "px-3 pb-1"}`}
      aria-label="Waiting to join"
    >
      {waiting.map((w) => (
        <li
          key={w.userId}
          className="flex items-center gap-2 rounded-lg bg-white/10 px-2.5 py-1.5 text-xs"
          data-waiting={w.userId}
        >
          <span className="min-w-0 flex-1 truncate">
            <strong className="font-semibold">{w.name}</strong> wants to join
          </span>
          <KindBadge kind="external" />
          <button
            type="button"
            onClick={() => groupCalls.admit(w.userId, true)}
            className="rounded-full bg-success px-2.5 py-0.5 font-semibold text-on-accent hover:brightness-95"
          >
            Let in
          </button>
          <button
            type="button"
            onClick={() => groupCalls.admit(w.userId, false)}
            aria-label={`Deny ${w.name}`}
            className="rounded-full px-2 py-0.5 text-white/80 hover:bg-white/15 hover:text-white"
          >
            Deny
          </button>
        </li>
      ))}
    </ul>
  );
}

const PEER_STATE: Record<GroupPeerView["state"], string> = {
  waiting: "Joining…",
  connecting: "Connecting…",
  connected: "",
  reconnecting: "Reconnecting…",
};

/** One person: their camera, or their avatar; muted and connection state on top. */
function Tile({
  name,
  kind,
  stream,
  camOn,
  micOn,
  mine = false,
  status,
  reconnectingUntil,
}: Readonly<{
  name: string;
  kind?: ParticipantKind;
  stream: MediaStream | null;
  camOn: boolean;
  micOn: boolean;
  mine?: boolean;
  status?: string;
  reconnectingUntil?: number | null;
}>) {
  return (
    <div
      className="relative flex min-h-0 items-center justify-center overflow-hidden rounded-xl bg-white/5"
      data-tile={name}
    >
      {camOn && stream ? (
        <StreamMedia
          kind="video"
          stream={stream}
          muted
          label={mine ? "Your camera" : `Video from ${name}`}
          className={`h-full w-full object-cover ${mine ? "-scale-x-100" : ""}`}
        />
      ) : (
        <Avatar name={name} size="md" mine={mine} />
      )}
      <span className="absolute bottom-1.5 left-1.5 flex max-w-[calc(100%-0.75rem)] items-center gap-1 truncate rounded bg-black/55 px-1.5 py-0.5 text-[11px] text-white">
        {!micOn && <MicOffIcon aria-label="Muted" />}
        <span className="truncate">{name}</span>
        <KindBadge kind={kind} />
        {status && <span className="text-white/70">· {status}</span>}
      </span>
      {reconnectingUntil ? <ReconnectingOverlay deadline={reconnectingUntil} compact /> : null}
    </div>
  );
}

/** Grid columns for `n` tiles: 1, 2, 2×2, then three across. */
const gridCols = (n: number) =>
  n <= 1 ? "grid-cols-1" : n <= 4 ? "grid-cols-2" : "grid-cols-2 sm:grid-cols-3";

export function Grid({ call }: Readonly<{ call: GroupCallView }>) {
  const nameOf = useNameOf();
  const sharer = call.peers.find((p) => p.sharing && p.screen);
  const tiles = [
    <Tile
      key="me"
      name="You"
      mine
      stream={call.localCamera}
      camOn={call.camOn}
      micOn={call.micOn}
      status={call.micSilent ? "no sound from your microphone" : undefined}
    />,
    ...call.peers.map((p) => (
      <Tile
        key={p.userId}
        name={seatName(p, nameOf)}
        kind={p.kind}
        stream={p.stream}
        camOn={p.camOn}
        micOn={p.micOn}
        status={PEER_STATE[p.state]}
        reconnectingUntil={p.reconnectingUntil}
      />
    )),
  ];
  const screen = sharer?.screen ?? (call.sharing ? call.localScreen : null);
  if (screen) {
    return (
      <div className="flex h-full min-h-0 flex-col gap-2 p-2 sm:flex-row">
        <div className="min-h-0 flex-1 overflow-hidden rounded-xl bg-black">
          <StreamMedia
            kind="video"
            stream={screen}
            muted
            label={sharer ? `Screen from ${seatName(sharer, nameOf)}` : "Your shared screen"}
            className="h-full w-full object-contain"
          />
        </div>
        <div className="grid shrink-0 auto-rows-[5rem] grid-flow-col gap-2 overflow-x-auto sm:w-44 sm:grid-flow-row sm:auto-rows-[6.5rem] sm:overflow-y-auto">
          {tiles}
        </div>
      </div>
    );
  }
  return (
    <div className={`grid h-full min-h-0 auto-rows-fr gap-2 p-2 ${gridCols(tiles.length)}`}>
      {tiles}
    </div>
  );
}

/** Above the channel's messages while you're in its call. */
export function GroupCallPanel({
  channelId,
  label,
}: Readonly<{ channelId: string; label: string }>) {
  const call = useGroupCall((s) => (s.call?.channelId === channelId ? s.call : null));
  const team = useChat((s) => s.me?.role !== "guest");
  const elapsed = useElapsed(call?.startedAt ?? null);
  // Phase 69: like a DM call, it fills the conversation or leaves the chat below.
  const expanded = useCallLayout((s) => s.expanded);
  const setExpanded = useCallLayout((s) => s.setExpanded);
  if (!call) return null;
  const count = call.peers.length + 1;
  return (
    <section
      data-call-panel
      aria-label={`Call in ${label}`}
      className={`flex flex-col border-b border-line bg-[#0E0D12] text-white ${
        expanded ? "min-h-0 flex-1" : "h-[min(52vh,560px)] min-h-[300px] shrink-0"
      }`}
      data-group-call={call.roomId ?? "joining"}
      data-expanded={expanded || undefined}
    >
      <header className="flex items-center gap-2 px-3 py-2 text-sm">
        <button
          type="button"
          onClick={() => setExpanded(!expanded)}
          aria-pressed={expanded}
          aria-label={expanded ? "Show the chat" : "Expand the call"}
          title={expanded ? "Show the chat" : "Expand the call"}
          className="-ml-1 rounded-md p-1.5 text-white/80 hover:bg-white/15 hover:text-white"
        >
          {expanded ? <MinimizeIcon /> : <MaximizeIcon />}
        </button>
        <span className="h-2 w-2 shrink-0 rounded-full bg-success" aria-hidden="true" />
        <p className="truncate font-semibold">{label}</p>
        <p className="truncate text-white/70" aria-live="polite">
          {call.phase === "joining"
            ? "Joining…"
            : `${count} of ${MAX_ROOM_PARTICIPANTS} · ${elapsed}`}
        </p>
      </header>
      <div className="min-h-0 flex-1">
        <Grid call={call} />
      </div>
      {team && <WaitingPrompts waiting={call.waiting} />}
      <footer className="flex items-center justify-center gap-3 px-4 py-2.5">
        <Controls call={call} canInvite={team} />
        <ControlButton label="Leave the call" danger onClick={() => groupCalls.leave()}>
          <PhoneOffIcon />
        </ControlButton>
      </footer>
    </section>
  );
}

/** The call while you're elsewhere in the app: a small window with the essentials. */
function FloatingGroupCall({ call }: Readonly<{ call: GroupCallView }>) {
  const navigate = useNavigate();
  const nameOf = useNameOf();
  const team = useChat((s) => s.me?.role !== "guest");
  const channelName = useChat(
    (s) => s.channels.find((c) => c.channelId === call.channelId)?.name ?? "channel",
  );
  const elapsed = useElapsed(call.startedAt);
  const speaker = call.peers.find((p) => p.sharing && p.screen) ?? call.peers.find((p) => p.camOn);
  return (
    <div
      role="dialog"
      aria-label={`Call in #${channelName}`}
      className="fixed bottom-4 right-4 z-50 w-64 overflow-hidden rounded-2xl border border-white/15 bg-[#0E0D12] text-white shadow-2xl sm:w-72"
    >
      <div className="relative aspect-video bg-black">
        {speaker ? (
          <StreamMedia
            kind="video"
            stream={speaker.sharing && speaker.screen ? speaker.screen : speaker.stream}
            muted
            label={`Video from ${seatName(speaker, nameOf)}`}
            className="h-full w-full object-cover"
          />
        ) : (
          <div className="flex h-full items-center justify-center gap-1.5">
            {call.peers.slice(0, 4).map((p) => (
              <Avatar key={p.userId} name={seatName(p, nameOf)} size="md" />
            ))}
            {call.peers.length === 0 && (
              <p className="text-xs text-white/70">Waiting for others…</p>
            )}
          </div>
        )}
      </div>
      <div className="flex items-center gap-2 px-3 pt-2 text-sm">
        <span className="h-2 w-2 shrink-0 rounded-full bg-success" aria-hidden="true" />
        <p className="min-w-0 flex-1 truncate font-semibold">#{channelName}</p>
        <p className="shrink-0 text-xs tabular-nums text-white/70">
          {call.peers.length + 1} · {elapsed}
        </p>
      </div>
      {team && <WaitingPrompts waiting={call.waiting} small />}
      <div className="flex items-center justify-center gap-2 px-3 py-2.5">
        <Controls call={call} small canInvite={team} />
        <ControlButton
          label="Back to the call"
          small
          onClick={() => void navigate(`/app/${encodeURIComponent(call.channelId)}`)}
        >
          <MaximizeIcon />
        </ControlButton>
        <ControlButton label="Leave the call" danger small onClick={() => groupCalls.leave()}>
          <PhoneOffIcon />
        </ControlButton>
      </div>
    </div>
  );
}

/** "Ana started a call in #proj · Join": shown for a little while, never rings. */
function StartedNotice() {
  const notice = useGroupCall((s) => s.notice);
  const room = useGroupCall((s) => (s.notice ? s.rooms[s.notice.channelId] : undefined));
  const inCall = useGroupCall((s) => !!s.call);
  const inDmCall = useCall((s) => s.call !== null);
  const nameOf = useNameOf();
  const channelName = useChat(
    (s) => s.channels.find((c) => c.channelId === notice?.channelId)?.name,
  );
  const left = useSecondsLeft(notice ? notice.at + 15_000 : null);
  const dismiss = () => useGroupCall.setState({ notice: null });
  useEffect(() => {
    if (left === 0) dismiss();
  }, [left]);
  if (!notice || !room || inCall) return null;
  return (
    <div className="pointer-events-none fixed inset-x-0 top-3 z-50 flex justify-center px-4">
      <div
        role="status"
        className="pointer-events-auto flex max-w-md items-center gap-3 rounded-xl glass-strong border border-white/10 px-4 py-2.5 text-sm text-ink"
        data-call-notice={notice.channelId}
      >
        <PhoneIcon className="shrink-0 text-success" aria-hidden="true" />
        <span className="min-w-0 flex-1">
          <strong>{nameOf(notice.by)}</strong> started a call
          {channelName ? ` in #${channelName}` : ""}
        </span>
        <button
          type="button"
          disabled={inDmCall}
          onClick={() => {
            dismiss();
            void groupCalls.join(notice.channelId, "audio");
          }}
          className="rounded-full bg-success px-3 py-1 text-sm font-semibold text-on-accent hover:brightness-95 disabled:opacity-50"
        >
          Join
        </button>
        <button
          type="button"
          onClick={dismiss}
          aria-label="Dismiss"
          className="text-ink-secondary hover:text-ink"
        >
          <CloseIcon />
        </button>
      </div>
    </div>
  );
}

/**
 * Mounted once in the layout: everyone's audio (it keeps playing wherever
 * you go), the floating window outside the call's channel, and the notice.
 */
export function GroupCallLayer() {
  const call = useGroupCall((s) => s.call);
  const { pathname } = useLocation();
  const inChannel = !!call && pathname === `/app/${call.channelId}`;
  return (
    <>
      {call?.peers.map((p) => (
        <StreamMedia key={p.userId} kind="audio" stream={p.stream} />
      ))}
      {call && !inChannel && <FloatingGroupCall call={call} />}
      <StartedNotice />
    </>
  );
}
