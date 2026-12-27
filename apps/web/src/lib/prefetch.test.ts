// @vitest-environment jsdom
import { dmChannelId, type Channel, type Message } from "@mindfultech/shared";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useChat } from "../store";
import { useNotifications } from "../store/notifications";
import { channelsToPrefetch, MAX_PREFETCH } from "./channels";
import { recordVisit } from "./recents";

/** A WebSocket client that records what is sent and lets the test play server events. */
const fake = vi.hoisted(() => {
  const handlers = new Map<string, Set<(event: unknown) => void>>();
  const open = new Set<(info: { reconnected: boolean }) => void>();
  const sent: Array<{ action: string; payload: Record<string, unknown> }> = [];
  return {
    handlers,
    open,
    sent,
    status: "open",
    emit(type: string, event: Record<string, unknown>) {
      for (const h of handlers.get(type) ?? []) h({ type, ...event });
    },
  };
});

vi.mock("./ws", () => ({
  WsClient: class {
    get status() {
      return fake.status;
    }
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
      fake.sent.push({ action, payload });
    }
    ping() {}
    connect() {}
    disconnect() {}
  },
}));

const { chat, PREFETCH_DELAY_MS, PREFETCH_TIMEOUT_MS } = await import("./chat");

const ME = { userId: "u-me", email: "me@mt.ec", role: "member" as const };
const T = 1_700_000_000_000;
const row = (channelId: string, at: number | undefined, extra: Partial<Channel> = {}): Channel => ({
  channelId,
  name: channelId,
  type: "private",
  createdBy: "u-ana",
  createdAt: 1,
  archived: false,
  members: ["u-ana", ME.userId],
  ...(at !== undefined && { lastMessageAt: at }),
  ...extra,
});
const msg = (channelId: string, at: number): Message => ({
  messageId: `${channelId}-${at}`,
  channelId,
  sk: `${at}#x`,
  userId: "u-ana",
  userEmail: "ana@mt.ec",
  text: "hi",
  attachments: [],
  createdAt: at,
});
const asked = () =>
  fake.sent.filter((s) => s.action === "history").map((s) => s.payload.channelId as string);
const page = (channelId: string, ...ats: number[]) =>
  fake.emit("history.page", {
    channelId,
    items: ats.map((at) => msg(channelId, at)),
    nextCursor: null,
  });
const connect = (reconnected = false) => fake.open.forEach((h) => h({ reconnected }));
const list = (channels: Channel[], unread: Record<string, number> = {}) =>
  fake.emit("channel.list", { channels, unread });
/** Answers each request ahead as it comes, `ms` in all. */
const settle = (ms = PREFETCH_DELAY_MS + 5000) => {
  let answered = asked().length;
  for (let t = 0; t < ms; t += 50) {
    vi.advanceTimersByTime(50);
    const now = asked();
    for (; answered < now.length; answered++) page(now[answered]!, T);
  }
};
const active = (value: boolean) => vi.spyOn(document, "hasFocus").mockReturnValue(value);

beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  fake.handlers.clear();
  fake.open.clear();
  fake.sent.length = 0;
  fake.status = "open";
  active(true);
  useChat.getState().setSession(ME, []);
  chat.start("wss://test", () => {});
});

afterEach(() => {
  chat.stop();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("channelsToPrefetch", () => {
  it("puts unread first, then the ones opened last, pinned, and the rest by activity", () => {
    const channels = ["a", "b", "c", "d", "e", "f"].map((id, i) => row(id, T - i));
    expect(
      channelsToPrefetch(
        { channels, unread: { f: 1, d: 2, a: 0 }, pinned: ["c"] },
        ["e"],
        () => true,
      ),
    ).toEqual(["d", "f", "e", "c", "a", "b"]);
  });

  it("leaves out archived, never written in, unknown and up-to-date ones, and stops at the limit", () => {
    const channels = [
      row("old", T, { archived: true }),
      row("empty", undefined),
      row("fine", T),
      ...Array.from({ length: 20 }, (_, i) => row(`c${i}`, T - i - 1)),
    ];
    const picked = channelsToPrefetch(
      { channels, unread: {}, pinned: ["gone"] },
      ["left"],
      (c) => c.channelId !== "fine",
    );
    expect(picked).toEqual(Array.from({ length: MAX_PREFETCH }, (_, i) => `c${i}`));
  });
});

describe("fetching histories ahead", () => {
  it("asks one at a time after the list arrives, and is shown at once and read again when tapped", () => {
    connect();
    list([row("a", T), row("b", T - 1)]);
    expect(asked()).toEqual([]);
    vi.advanceTimersByTime(PREFETCH_DELAY_MS + 100);
    expect(asked()).toEqual(["a"]);
    vi.advanceTimersByTime(1000); // still unanswered: the next one waits
    expect(asked()).toEqual(["a"]);
    page("a", T);
    vi.advanceTimersByTime(1000);
    expect(asked()).toEqual(["a", "b"]);
    expect(useChat.getState().messagesByChannel.a).toHaveLength(1);
    // What happens in a channel nobody has open may be lost on the way: opening it checks.
    expect(useChat.getState().stale.a).toBe(true);
  });

  it("discards a page that may bring back a message deleted on its way", () => {
    connect();
    list([row("a", T), row("b", T - 1)]);
    vi.advanceTimersByTime(PREFETCH_DELAY_MS + 100);
    fake.emit("message.deleted", { channelId: "a", messageId: `a-${T}`, sk: `${T}#x` });
    page("a", T - 1, T);
    expect(useChat.getState().messagesByChannel.a ?? []).toEqual([]);
    expect("a" in useChat.getState().cursors).toBe(false); // read when opened, as always
    vi.advanceTimersByTime(1000);
    expect(asked()).toEqual(["a", "b"]);
  });

  it("says nothing when one is refused, and leaves the rest for the next connection", () => {
    connect();
    list([row("a", T), row("b", T - 1)]);
    vi.advanceTimersByTime(PREFETCH_DELAY_MS + 100);
    const { requestId } = fake.sent.at(-1)!.payload;
    fake.emit("error", { code: "CHANNEL_NOT_FOUND", requestId });
    vi.advanceTimersByTime(PREFETCH_TIMEOUT_MS * 2);
    fake.emit("error", { code: "INTERNAL_ERROR", requestId }); // and again, long after giving up
    expect(useChat.getState().toast).toBeNull();
    expect(useChat.getState().historyRequests.a).toBeUndefined();
    expect(asked()).toEqual(["a"]);
  });

  it("asks as usual, and says so if it fails, when the refused one had been opened", () => {
    connect();
    list([row("a", T)]);
    vi.advanceTimersByTime(PREFETCH_DELAY_MS + 100);
    useChat.getState().setActiveChannel("a");
    const { requestId } = fake.sent.at(-1)!.payload;
    fake.emit("error", { code: "INTERNAL_ERROR", requestId });
    expect(asked()).toEqual(["a", "a"]);
    expect(fake.sent.at(-1)!.payload.requestId).toBeUndefined();
    fake.emit("error", { code: "INTERNAL_ERROR" });
    expect(useChat.getState().toast).not.toBeNull();
  });

  it("never marks anything read, counts, moves or notifies", () => {
    const dm = dmChannelId(ME.userId, "u-ana");
    connect();
    list([row("a", T), row(dm, T - 1, { type: "dm" })], { a: 3, [dm]: 1 });
    const viewed = vi.spyOn(chat, "viewed");
    const bell = useNotifications.getState().alerts;
    const { channels, unread, reads } = useChat.getState();
    settle();
    expect(asked()).toEqual(["a", dm]);
    expect(viewed).not.toHaveBeenCalled();
    expect(fake.sent.some((s) => s.action === "read")).toBe(false);
    const after = useChat.getState();
    expect(after.unread).toBe(unread);
    expect(after.channels).toBe(channels);
    expect(after.reads).toBe(reads);
    expect(after.toast).toBeNull();
    expect(useNotifications.getState().alerts).toBe(bell);
  });

  it("gives its page to someone who opens the channel meanwhile, without asking twice", () => {
    connect();
    list([row("a", T)], { a: 1 });
    vi.advanceTimersByTime(PREFETCH_DELAY_MS + 100);
    const viewed = vi.spyOn(chat, "viewed");
    useChat.getState().setActiveChannel("a");
    chat.loadHistory("a", "initial");
    expect(asked()).toEqual(["a"]);
    page("a", T);
    expect(useChat.getState().messagesByChannel.a).toHaveLength(1);
    expect(viewed).toHaveBeenCalledWith("a");
    expect(useChat.getState().unread.a).toBe(0);
  });

  it("lets what the user opened go first", () => {
    connect();
    list([row("a", T), row("b", T - 1)]);
    useChat.getState().setActiveChannel("b");
    chat.loadHistory("b", "initial");
    vi.advanceTimersByTime(PREFETCH_DELAY_MS + 1000);
    expect(asked()).toEqual(["b"]);
    page("b", T);
    vi.advanceTimersByTime(1000);
    expect(asked()).toEqual(["b", "a"]);
  });

  it("still counts as unread a message whose page won the race against its own event", () => {
    connect();
    list([row("a", T)]);
    settle();
    connect(true);
    list([row("a", T + 5)], { a: 0 });
    vi.advanceTimersByTime(PREFETCH_DELAY_MS + 100);
    page("a", T, T + 9);
    fake.emit("message.new", { message: msg("a", T + 9) });
    expect(useChat.getState().unread.a).toBe(1);
    fake.emit("message.new", { message: msg("a", T + 9) }); // delivered twice: once
    expect(useChat.getState().unread.a).toBe(1);
    expect(useChat.getState().messagesByChannel.a).toHaveLength(2);
  });

  it("after a reconnect, only asks for the ones that moved", () => {
    connect();
    list([row("a", T), row("b", T)]);
    settle();
    fake.sent.length = 0;
    connect(true);
    expect(useChat.getState().stale.a).toBe(true);
    list([row("a", T), row("b", T + 5)]);
    settle();
    expect(asked()).toEqual(["b"]);
    expect(useChat.getState().stale.a).toBe(true); // refreshed when opened, as always
  });

  it("does nothing in the background until the app is back in front", () => {
    active(false);
    window.dispatchEvent(new Event("blur"));
    connect();
    list([row("a", T)]);
    settle();
    expect(asked()).toEqual([]);
    active(true);
    window.dispatchEvent(new Event("focus"));
    settle();
    expect(asked()).toEqual(["a"]);
  });

  it("does nothing when the phone is saving data", () => {
    vi.stubGlobal("navigator", { ...navigator, connection: { saveData: true } });
    connect();
    list([row("a", T)]);
    settle();
    vi.unstubAllGlobals();
    expect(asked()).toEqual([]);
  });

  it("gives up on an answer that never comes, and asks again if that channel is open", () => {
    connect();
    list([row("a", T), row("b", T - 1)]);
    vi.advanceTimersByTime(PREFETCH_DELAY_MS + 100);
    useChat.getState().setActiveChannel("a");
    vi.advanceTimersByTime(PREFETCH_TIMEOUT_MS);
    expect(asked()).toEqual(["a", "a"]);
    page("a", T);
    vi.advanceTimersByTime(5000);
    expect(asked()).toEqual(["a", "a"]); // the rest is left for the next connection
  });

  it("stops at sign-out", () => {
    connect();
    list([row("a", T), row("b", T - 1)]);
    vi.advanceTimersByTime(PREFETCH_DELAY_MS + 100);
    chat.stop();
    useChat.getState().setSession(null);
    settle();
    expect(asked()).toEqual(["a"]);
    expect(useChat.getState().messagesByChannel).toEqual({});
  });

  it("starts from the conversations opened last on this device", () => {
    recordVisit(ME.userId, "z", 1);
    connect();
    list([row("a", T), row("z", T - 50)]);
    settle();
    expect(asked()).toEqual(["z", "a"]);
  });
});
