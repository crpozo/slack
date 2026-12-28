import type { CallEvent, CallMedia, ServerEvent } from "@mindfultech/shared";
import { create } from "zustand";
import { useChat } from "../store";
import { takeTokensFrom, type SessionUser } from "./auth";
import { calls, useCall } from "./call";
import { chat } from "./chat";
import { groupCalls, useGroupCall } from "./groupCall";

// ---------------------------------------------------------------------------
// The call window of the native Windows app (`apps/windows`), `/call/native`:
// this app's own calls, with nothing around them. It has no session and no
// connection: both are the native app's, which passes the frames of its one
// WebSocket through WebView2's messages. So a call there is the same call,
// down to its AI notes, and the app isn't connected twice.
//
//   page ──ready──▶ app ──start──▶ page     (who you are and which call)
//   page ◀──frame──▶ app                    (the WebSocket, both ways)
//   page ──token──▶ app ──token──▶ page     (for the notes' HTTP requests)
//   page ──small, over──▶ app               (its window)
// ---------------------------------------------------------------------------

export const NATIVE_CALL_PATH = "/call/native";

export type NativeCall =
  | { type: "out"; channelId: string; peerId: string; media: CallMedia }
  /** Accepted in the app: the offer, and what arrived after it while this page loaded. */
  | { type: "in"; channelId: string; events: CallEvent[] }
  | { type: "room"; channelId: string; media: CallMedia };

export type FromApp =
  | { kind: "start"; me: SessionUser; call: NativeCall }
  | { kind: "open" }
  | { kind: "closed" }
  | { kind: "frame"; data: string }
  | { kind: "token"; token: string | null }
  /** The person closed the window. */
  | { kind: "hangup" };

export type ToApp =
  | { kind: "ready" }
  | { kind: "frame"; data: string }
  | { kind: "token" }
  | { kind: "small"; on: boolean }
  /** The call is over; `busy` while its notes are still being sent. */
  | { kind: "over"; busy: boolean };

interface WebViewPort {
  postMessage(message: ToApp): void;
  addEventListener(type: "message", listener: (event: { data: FromApp }) => void): void;
}

const port = (): WebViewPort | null =>
  (window as Window & { chrome?: { webview?: WebViewPort } }).chrome?.webview ?? null;

/** What this window needs of the chat's connection; the rest is the app's business. */
const SENDS = new Set(["call", "message", "presign", "channel", "user"]);

/** Whether the page has any use for `event`: other people's messages would only make noise here. */
export function isForTheCall(event: ServerEvent, me: string): boolean {
  if (event.type.startsWith("call.")) return true;
  if (event.type === "message.new") return event.message.userId === me;
  return ["channel.list", "user.list", "presign.result", "error"].includes(event.type);
}

let open = false;
let me = "";
const sockets = new Set<BridgeSocket>();

/** A `WebSocket` that is the app's: what `WsClient` uses of one. */
export class BridgeSocket {
  readyState = 0;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;

  constructor() {
    sockets.add(this);
    if (open) queueMicrotask(() => this.opened());
  }

  opened(): void {
    if (this.readyState !== 0) return;
    this.readyState = 1;
    this.onopen?.();
  }

  receive(data: string): void {
    if (this.readyState === 1) this.onmessage?.({ data });
  }

  send(data: string): void {
    const { action } = JSON.parse(data) as { action: string };
    // The app keeps the connection alive; asked by the page, it is.
    if (action === "ping") queueMicrotask(() => this.receive('{"type":"pong"}'));
    else if (SENDS.has(action)) port()?.postMessage({ kind: "frame", data });
  }

  close(): void {
    if (this.readyState === 3) return;
    this.readyState = 3;
    sockets.delete(this);
    this.onclose?.();
  }
}

export const useNativeCall = create<{ call: NativeCall | null; over: boolean }>(() => ({
  call: null,
  over: false,
}));

function begin(call: NativeCall): void {
  if (call.type === "out") void calls.startCall(call.channelId, call.peerId, call.media);
  else if (call.type === "room") void groupCalls.join(call.channelId, call.media);
  else {
    call.events.forEach((event) => calls.handle(event));
    void calls.accept();
  }
}

/** Tells the app when the call ends, and again when its notes are sent. */
function watchTheEnd(app: WebViewPort): void {
  let started = false;
  const look = () => {
    if (useCall.getState().call || useGroupCall.getState().call) {
      started = true;
      return;
    }
    if (!started || useNativeCall.getState().over) return;
    useNativeCall.setState({ over: true });
    const report = () => {
      app.postMessage({ kind: "over", busy: chat.writingNotes });
      if (chat.writingNotes) setTimeout(report, 1000);
    };
    // The summary message and the notes' request go out right after the call.
    setTimeout(report, 500);
  };
  useCall.subscribe(look);
  useGroupCall.subscribe(look);
}

/** The app's token, for the HTTP requests of the notes: whoever asks meanwhile shares the answer. */
function borrowTokens(app: WebViewPort): (token: string | null) => void {
  let waiting: { promise: Promise<string>; settle: (token: string | null) => void } | null = null;
  takeTokensFrom(() => {
    if (!waiting) {
      let settle: (token: string | null) => void = () => {};
      const promise = new Promise<string>((resolve, reject) => {
        settle = (token) =>
          token ? resolve(token) : reject(new Error("The app has no session right now."));
      });
      waiting = { promise, settle };
      app.postMessage({ kind: "token" });
    }
    return waiting.promise;
  });
  return (token) => {
    waiting?.settle(token);
    waiting = null;
  };
}

/** `false`: this isn't the native app. */
export function startNativeCall(): boolean {
  const app = port();
  if (!app) return false;
  const settleToken = borrowTokens(app);
  app.addEventListener("message", ({ data }) => {
    switch (data.kind) {
      case "start":
        if (me) return;
        me = data.me.userId;
        useChat.getState().setSession(data.me, []);
        // The address is never used: this socket doesn't leave the window.
        chat.start("wss://native.invalid", () => {}, BridgeSocket as unknown as typeof WebSocket);
        useNativeCall.setState({ call: data.call });
        watchTheEnd(app);
        begin(data.call);
        break;
      case "open":
        open = true;
        sockets.forEach((s) => s.opened());
        break;
      case "closed":
        open = false;
        sockets.forEach((s) => s.close());
        break;
      case "frame":
        if (isForTheCall(JSON.parse(data.data) as ServerEvent, me)) {
          sockets.forEach((s) => s.receive(data.data));
        }
        break;
      case "token":
        settleToken(data.token);
        break;
      case "hangup":
        calls.hangUp();
        groupCalls.leave();
        break;
    }
  });
  app.postMessage({ kind: "ready" });
  return true;
}

/** The app makes its window small and keeps it over the others, or gives it back its size. */
export function showSmall(on: boolean): void {
  port()?.postMessage({ kind: "small", on });
}
