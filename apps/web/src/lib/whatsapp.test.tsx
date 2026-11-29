// @vitest-environment jsdom
import { WHATSAPP_WINDOW_MS, type Channel } from "@mindfultech/shared";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChannelIcon } from "../components/ChannelIcon";
import { WhatsAppNotice } from "../components/WhatsAppNotice";
import { selectName, useChat } from "../store";

// Phase 83: a WhatsApp conversation in the app.

/** A WebSocket client that records what is sent and lets the test play server events. */
const fake = vi.hoisted(() => {
  const handlers = new Map<string, Set<(event: unknown) => void>>();
  const sent: Array<{ action: string; payload: Record<string, unknown> }> = [];
  return {
    handlers,
    sent,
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
    onOpen() {
      return () => {};
    }
    send(action: string, payload: Record<string, unknown>) {
      fake.sent.push({ action, payload });
      return true;
    }
    ping() {}
    connect() {}
    disconnect() {}
  },
}));

const { chat } = await import("./chat");

const NOW = Date.parse("2026-11-30T15:00:00Z");
const ME = { userId: "u-me", email: "me@mt.ec", role: "member" as const };
const channel = (lastInboundAt?: number): Channel => ({
  channelId: "wa_1426359027232021_593991234567",
  name: "Ana Pérez · +593991234567",
  type: "private",
  createdBy: "whatsapp",
  createdAt: 1,
  archived: false,
  members: [ME.userId],
  whatsapp: {
    waId: "593991234567",
    phoneNumberId: "1426359027232021",
    name: "Ana Pérez",
    ...(lastInboundAt && { lastInboundAt }),
  },
});

beforeEach(() => {
  fake.handlers.clear();
  fake.sent.length = 0;
  useChat.getState().setSession(ME, []);
  useChat.setState({ toast: null, channels: [channel(NOW)], messagesByChannel: {} });
  chat.start("wss://test", () => {});
});
afterEach(() => {
  chat.stop();
  cleanup();
});

describe("the notice above a WhatsApp conversation's composer", () => {
  it("says where the reply goes while the 24 hours are open", () => {
    render(<WhatsAppNotice channel={channel(NOW)} open />);
    const note = screen.getByRole("note");
    expect(note.getAttribute("data-whatsapp-notice")).toBe("open");
    expect(note.textContent).toContain("sent to Ana Pérez (+593991234567) on WhatsApp");
    expect(note.textContent).toContain("until");
  });

  it("says why replies are closed after 24 hours, or before they ever wrote", () => {
    render(<WhatsAppNotice channel={channel(NOW - WHATSAPP_WINDOW_MS)} open={false} />);
    expect(screen.getByRole("note").getAttribute("data-whatsapp-notice")).toBe("closed");
    expect(screen.getByRole("note").textContent).toMatch(
      /More than 24 hours since their last message.*approved template/,
    );
    cleanup();
    render(<WhatsAppNotice channel={channel()} open={false} />);
    expect(screen.getByRole("note").textContent).toContain("They haven't written yet");
  });
});

describe("who and what a WhatsApp conversation looks like", () => {
  it("names the person by their number, and marks the channel", () => {
    expect(selectName(useChat.getState(), "whatsapp:593991234567")).toBe("+593991234567");
    render(<ChannelIcon channel={channel(NOW)} />);
    expect(screen.getByLabelText("WhatsApp conversation")).toBeTruthy();
  });
});

describe("a reply WhatsApp refused", () => {
  /** Sends a reply and waits for it to leave (the outbox hands it over a moment later). */
  const sendOne = async () => {
    chat.sendMessage(channel().channelId, "Hola", []);
    const sent = await vi.waitFor(() => {
      const message = fake.sent.find((s) => s.action === "message");
      if (!message) throw new Error("not sent yet");
      return message;
    });
    return String(sent.payload.clientId);
  };
  const statusOf = (clientId: string) =>
    useChat.getState().messagesByChannel[channel().channelId]?.find((m) => m.clientId === clientId)
      ?.status;

  it("is marked as not sent at once, with the reason: outside the 24 hours", async () => {
    const clientId = await sendOne();
    expect(statusOf(clientId)).toBe("pending");
    fake.emit("error", { code: "WHATSAPP_WINDOW_CLOSED", requestId: clientId });
    expect(statusOf(clientId)).toBe("failed");
    expect(useChat.getState().toast).toMatchObject({ tone: "error" });
    expect(useChat.getState().toast?.message).toMatch(/24 hours.*template/);
  });

  it("explains Meta's test number: the recipient isn't on its allowed list (131030)", async () => {
    const clientId = await sendOne();
    fake.emit("error", { code: "WHATSAPP_RECIPIENT_NOT_ALLOWED", requestId: clientId });
    expect(statusOf(clientId)).toBe("failed");
    expect(useChat.getState().toast?.message).toMatch(/allowed recipients/);
  });

  it("leaves other pending messages alone when the error isn't theirs", async () => {
    const clientId = await sendOne();
    fake.emit("error", { code: "FORBIDDEN" });
    fake.emit("error", { code: "WHATSAPP_SEND_FAILED", requestId: "someone-elses" });
    expect(statusOf(clientId)).toBe("pending");
  });
});
