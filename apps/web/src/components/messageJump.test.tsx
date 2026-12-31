// @vitest-environment jsdom
import type { Message } from "@mindfultech/shared";
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useChat } from "../store";

const chat = vi.hoisted(() => ({
  loadHistory: vi.fn(),
  sendReadMark: vi.fn(),
  viewed: vi.fn(),
}));
vi.mock("../lib/chat", () => ({ chat }));

const { MessageList } = await import("./MessageList");

const CH = "ch_general";
const msg = (n: number): Message => ({
  messageId: `m${n}`,
  channelId: CH,
  sk: `${1_700_000_000_000 + n}#x`,
  userId: "u-ana",
  userEmail: "ana@mt.ec",
  text: `m${n}`,
  attachments: [],
  createdAt: 1_700_000_000_000 + n,
});
const range = (from: number, to: number) =>
  Array.from({ length: to - from + 1 }, (_, i) => msg(from + i));
const store = useChat.getState;
const page = (kind: "initial" | "older", items: Message[], nextCursor: string | null) =>
  act(() => {
    store().historyRequested(CH, kind);
    store().receiveHistory(CH, items, nextCursor);
  });

beforeEach(() => {
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  Element.prototype.scrollTo = vi.fn() as never;
  chat.loadHistory.mockClear();
  store().setSession({ userId: "u-me", email: "me@mt.ec", role: "member" }, []);
  // As the app starts: the newest messages it had, from the browser's storage.
  store().hydrate({
    version: 2,
    savedAt: 1,
    channels: [],
    pinned: [],
    users: {},
    directory: {},
    messagesByChannel: { [CH]: range(51, 100) },
    cursors: { [CH]: "stale" },
    reads: {},
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("jumping to a message while the newest page is on its way", () => {
  it("waits for it, instead of saying that the message isn't there", () => {
    act(() => store().setJumpTarget({ channelId: CH, sk: msg(20).sk }));
    render(<MessageList channelId={CH} title="general" />);
    expect(store().toast).toBeNull();
    expect(store().jumpTarget).not.toBeNull();

    page("initial", range(51, 100), "c51");
    expect(chat.loadHistory).toHaveBeenCalledWith(CH, "older");
    page("older", range(1, 50), null);
    expect(store().highlightSk).toBe(msg(20).sk);
    expect(store().jumpTarget).toBeNull();
    expect(store().toast).toBeNull();
  });

  it("goes back to it if that page replaced what was here", () => {
    act(() => store().setJumpTarget({ channelId: CH, sk: msg(60).sk }));
    render(<MessageList channelId={CH} title="general" />);
    expect(store().highlightSk).toBe(msg(60).sk); // shown at once, from what was here
    act(() => store().setHighlight(null));

    page("initial", range(151, 200), "c151");
    expect(chat.loadHistory).toHaveBeenCalledWith(CH, "older");
    page("older", range(101, 150), "c101");
    page("older", range(51, 100), "c51");
    expect(store().highlightSk).toBe(msg(60).sk);
    expect(store().jumpTarget).toBeNull();
  });

  it("still says so when the message really is gone", () => {
    act(() => store().setJumpTarget({ channelId: CH, sk: msg(20).sk }));
    render(<MessageList channelId={CH} title="general" />);
    page("initial", range(51, 100), null);
    expect(store().jumpTarget).toBeNull();
    expect(store().toast?.message).toBe("That message isn't there any more.");
  });
});
