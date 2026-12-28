import { useEffect, useState } from "react";
import { MemoryRouter } from "react-router-dom";
import { showSmall, startNativeCall, useNativeCall } from "../lib/nativeCall";
import { selectName, useChat } from "../store";
import { CallLayer, CallPanel, useCallLayout } from "./CallLayer";
import { GroupCallLayer, GroupCallPanel } from "./GroupCall";

function Note({ children }: Readonly<{ children: string }>) {
  return (
    <div className="flex h-full items-center justify-center bg-[#0E0D12] p-6 text-center text-sm text-white/70">
      <p aria-live="polite">{children}</p>
    </div>
  );
}

/**
 * The native Windows app's call window (`/call/native`, see lib/nativeCall.ts): the
 * call's own panel, filling it. "Show the chat" has no chat to show here: it makes
 * the window small and keeps it over the others.
 */
export function NativeCallPage() {
  const [inApp, setInApp] = useState(true);
  const call = useNativeCall((s) => s.call);
  const over = useNativeCall((s) => s.over);
  const expanded = useCallLayout((s) => s.expanded);
  const toast = useChat((s) => s.toast);
  const label = useChat((s) =>
    call?.type === "room"
      ? `#${s.channels.find((c) => c.channelId === call.channelId)?.name ?? "call"}`
      : call?.type === "out"
        ? selectName(s, call.peerId)
        : "",
  );

  useEffect(() => setInApp(startNativeCall()), []);
  useEffect(() => showSmall(!expanded), [expanded]);

  if (!inApp) return <Note>This page belongs to the MindfulTech Slack app for Windows.</Note>;
  if (over) return <Note>Call ended</Note>;
  if (!call) return <Note>Connecting to the call…</Note>;
  return (
    <MemoryRouter initialEntries={[`/app/${call.channelId}`]}>
      {/* The panel fills the window also when small, where it would keep its height in the chat. */}
      <div
        className="flex h-full min-h-0 flex-col overflow-hidden bg-[#0E0D12] [&>section]:!h-auto [&>section]:!min-h-0 [&>section]:!flex-1"
        data-native-call
      >
        <CallPanel channelId={call.channelId} />
        {call.type === "room" && <GroupCallPanel channelId={call.channelId} label={label} />}
        <CallLayer />
        <GroupCallLayer />
        {toast && (
          <p role="status" className="shrink-0 px-4 py-2 text-center text-xs text-white/80">
            {toast.message}
          </p>
        )}
      </div>
    </MemoryRouter>
  );
}
