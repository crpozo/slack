// @vitest-environment jsdom
import type { Channel, Message } from "@mindfultech/shared";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useChat } from "../store";
import { snapshotOf } from "./cache";

/** A WebSocket client answered by a small server with the real `history` rules. */
const fake = vi.hoisted(() => {
  const handlers = new Map<string, Set<(event: unknown) => void>>();
  const open = new Set<(info: { reconnected: boolean }) => void>();
  return {
    handlers,
    open,
    onSend: (_action: string, _payload: Record<string, unknown>) => {},
    emit(type: string, event: Record<string, unknown>) {
      for (const h of handlers.get(type) ?? []) h({ type, ...event });
    },
  };
});

vi.mock("./ws", () => ({
  WsClient: class {
    status = "open";
    on(type: string, handler: (event: unknown) => void) {
      const set = fake.handlers.get(type) ?? new Set();
      set.add(handler);
      fake.handlers.set(type, set);
      return () => set.delete(handler);
    }
    onStatus() {
      return () => {};
    }
    onOpen(handler: (info: { reconnected: boolean }) => void) {
      fake.open.add(handler);
      return () => fake.open.delete(handler);
    }
    send(action: string, payload: Record<string, unknown>) {
      fake.onSend(action, payload);
    }
    ping() {}
    connect() {}
    disconnect() {}
  },
}));

vi.mock("./sounds", () => ({
  playMessageSound: vi.fn(),
  soundsEnabled: () => false,
  startRinging: vi.fn(),
  stopRinging: vi.fn(),
}));

const { chat } = await import("./chat");

const ME = { userId: "u-me", email: "me@mt.ec", role: "member" as const };
const CH = "ch_general";
const OTHER = "ch_other";
const PAGE = 50;
const T = 1_700_000_000_000;
const channel = (channelId: string): Channel => ({
  channelId,
  name: channelId,
  type: "public",
  createdBy: "u-ana",
  createdAt: 1,
  archived: false,
});
const msg = (n: number): Message => ({
  messageId: `m${n}`,
  channelId: CH,
  sk: `${T + n}#x`,
  userId: "u-ana",
  userEmail: "ana@mt.ec",
  text: `m${n}`,
  attachments: [],
  createdAt: T + n,
});

/** What the server has of `CH`, oldest first. */
let server: Message[] = [];
/** Messages `m<from>` to `m<to>`, written while nobody here was listening. */
const written = (from: number, to: number) => {
  for (let n = from; n <= to; n++) server.push(msg(n));
};
/** One that arrives over the open socket. */
const live = (n: number) => {
  server.push(msg(n));
  fake.emit("message.new", { message: msg(n) });
};
const shown = () => (useChat.getState().messagesByChannel[CH] ?? []).map((m) => m.messageId);
const upTo = (from: number, to: number) =>
  Array.from({ length: to - from + 1 }, (_, i) => `m${from + i}`);

/** Opens a conversation as the layout does. */
function open(channelId: string) {
  const s = useChat.getState();
  s.setActiveChannel(channelId);
  if (!(channelId in s.cursors) || s.stale[channelId]) chat.loadHistory(channelId, "initial");
}
/** Scrolls up to the very first message. */
function scrollToTheStart() {
  for (let i = 0; i < 100 && useChat.getState().cursors[CH]; i++) chat.loadHistory(CH, "older");
  expect(useChat.getState().cursors[CH]).toBeNull();
}
/** The page is loaded again: what was cached comes back, through storage. */
function reload() {
  const saved = JSON.parse(JSON.stringify(snapshotOf(useChat.getState())));
  chat.stop();
  start();
  useChat.getState().hydrate(saved);
}
function start() {
  fake.handlers.clear();
  fake.open.clear();
  useChat.getState().setSession(ME, []);
  chat.start("wss://test", () => {});
  useChat.getState().setChannels([channel(CH), channel(OTHER)], {});
}
const reconnect = () => fake.open.forEach((h) => h({ reconnected: true }));

beforeEach(() => {
  localStorage.clear();
  server = [];
  fake.onSend = (action, payload) => {
    if (action !== "history" || payload.thread) return;
    if (payload.channelId !== CH) {
      fake.emit("history.page", { channelId: payload.channelId, items: [], nextCursor: null });
      return;
    }
    const before = payload.cursor as string | undefined;
    const rows = before ? server.filter((m) => m.sk < before) : server;
    const items = rows.slice(-PAGE);
    const nextCursor = rows.length > PAGE ? items[0]!.sk : null;
    fake.emit("history.page", { channelId: CH, items, nextCursor });
  };
  start();
});

afterEach(() => chat.stop());

describe("scrolling back finds every message, whatever happened before", () => {
  it("after reading old messages and loading the page again", () => {
    written(1, 300);
    open(CH);
    chat.loadHistory(CH, "older");
    chat.loadHistory(CH, "older");
    expect(shown()).toEqual(upTo(151, 300));
    reload();
    open(CH);
    scrollToTheStart();
    expect(shown()).toEqual(upTo(1, 300));
  });

  it("after new messages arrived and the page was loaded again", () => {
    written(1, 200);
    open(CH);
    for (let n = 201; n <= 210; n++) live(n);
    reload();
    open(CH);
    scrollToTheStart();
    expect(shown()).toEqual(upTo(1, 210));
  });

  it("when a conversation never opened got a message before the page was loaded again", () => {
    written(1, 200);
    open(OTHER);
    live(201);
    reload();
    open(CH);
    expect(useChat.getState().cursors[CH]).not.toBeNull(); // not "the start of the conversation"
    scrollToTheStart();
    expect(shown()).toEqual(upTo(1, 201));
  });

  it("when more than a page was written while the app was closed", () => {
    written(1, 50);
    open(CH);
    reload();
    written(51, 200);
    open(CH);
    expect(shown()).toEqual(upTo(151, 200)); // nothing shown as if it followed m50
    scrollToTheStart();
    expect(shown()).toEqual(upTo(1, 200));
  });

  it("when messages arrived in it after a long absence, before it was opened", () => {
    written(1, 50);
    open(CH);
    reload();
    written(51, 200);
    open(OTHER);
    for (let n = 201; n <= 260; n++) live(n);
    open(CH);
    scrollToTheStart();
    expect(shown()).toEqual(upTo(1, 260));
  });

  it("when the page is loaded again with that conversation still not opened", () => {
    written(1, 50);
    open(CH);
    reload();
    written(51, 200);
    open(OTHER);
    for (let n = 201; n <= 249; n++) live(n);
    reload(); // cached: m50, then m201 on
    live(250);
    open(CH);
    scrollToTheStart();
    expect(shown()).toEqual(upTo(1, 250));
  });

  it("when more than a page was written while the connection was down", () => {
    written(1, 100);
    open(CH);
    written(101, 200);
    reconnect();
    expect(shown()).toEqual(upTo(151, 200));
    scrollToTheStart();
    expect(shown()).toEqual(upTo(1, 200));
  });

  it("keeps the older pages already loaded across a short cut", () => {
    written(1, 200);
    open(CH);
    chat.loadHistory(CH, "older");
    written(201, 205);
    reconnect();
    expect(shown()).toEqual(upTo(101, 205)); // the person may be reading them
    scrollToTheStart();
    expect(shown()).toEqual(upTo(1, 205));
  });
});
