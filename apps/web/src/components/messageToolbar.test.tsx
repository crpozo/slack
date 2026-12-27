// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useChat } from "../store";
import type { ChatMessage } from "../store/messages";
import { MessageItem } from "./MessageItem";

// On touch screens a message's toolbar is built by its first long press; with a
// mouse it's always there, waiting for the hover.

const message = {
  messageId: "m1",
  channelId: "ch_1",
  sk: "0001",
  userId: "u-rene",
  userEmail: "rene@x.test",
  text: "hello",
  attachments: [],
  createdAt: Date.now(),
} as unknown as ChatMessage;

/** jsdom has no PointerEvent: a MouseEvent that carries what the gestures read. */
class FakePointerEvent extends MouseEvent {
  pointerType: string;
  pointerId: number;
  constructor(type: string, init: PointerEventInit = {}) {
    super(type, init);
    this.pointerType = init.pointerType ?? "mouse";
    this.pointerId = init.pointerId ?? 1;
  }
}

const show = (hover: boolean) => {
  vi.stubGlobal("PointerEvent", FakePointerEvent);
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query === "(hover: hover)" && hover,
    addEventListener() {},
    removeEventListener() {},
  }));
  return render(
    <MemoryRouter>
      <MessageItem message={message} grouped={false} mine={false} />
    </MemoryRouter>,
  );
};
const toolbar = () => screen.queryByRole("toolbar", { name: "Message actions", hidden: true });

beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  useChat.setState({ me: { userId: "u-me", email: "me@x.test", role: "member" }, replyTo: {} });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("a message's toolbar", () => {
  it("is there from the start with a mouse", () => {
    show(true);
    expect(toolbar()).not.toBeNull();
  });

  it("on a touch screen, a long press brings it, and it works", () => {
    const { container } = show(false);
    expect(toolbar()).toBeNull();
    const row = container.querySelector("[data-message-id]")!;
    const finger = { pointerType: "touch", pointerId: 1, clientX: 100, clientY: 50 };
    fireEvent.pointerDown(row, finger);
    act(() => void vi.advanceTimersByTime(1000));
    fireEvent.pointerUp(row, finger);
    act(() => void vi.advanceTimersByTime(1000));
    expect(toolbar()?.className).toContain("flex");
    expect(screen.getByRole("button", { name: "Copy text" })).toBeTruthy();
    const reply = screen.getByRole("button", { name: "Reply" });
    fireEvent.pointerDown(reply, finger);
    fireEvent.pointerUp(reply, finger);
    fireEvent.click(reply);
    expect(useChat.getState().replyTo.ch_1?.messageId).toBe("m1");
    // Closed, but kept: hidden like it always was.
    expect(toolbar()?.className).toMatch(/(^| )hidden( |$)/);
  });
});
