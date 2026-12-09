// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatMessage } from "../store/messages";
import { useChat } from "../store";
import { MessageItem } from "./MessageItem";

// Phase 88: a message that is code shows as a block, spaces kept, with a copy button;
// and the bar next to a message offers three reactions.

const CODE = `~ $ aws sso-admin list-instances --region us-east-2
{
    "Instances": [
        {
            "Status": "ACTIVE"
        }
    ]
}
~ $`;
const message = (text: string): ChatMessage =>
  ({
    messageId: "m1",
    channelId: "ch_1",
    sk: "0001",
    userId: "u-rene",
    userEmail: "rene@x.test",
    text,
    attachments: [],
    createdAt: Date.now(),
    reactions: {},
  }) as unknown as ChatMessage;
const show = (text: string) =>
  render(
    <MemoryRouter>
      <ul>
        <MessageItem message={message(text)} grouped={false} mine={false} />
      </ul>
    </MemoryRouter>,
  );

let written = "";
beforeEach(() => {
  written = "";
  localStorage.clear();
  useChat.setState({ me: { userId: "u-me", email: "me@x.test", role: "member" } });
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText: vi.fn((t: string) => ((written = t), Promise.resolve())) },
    configurable: true,
  });
});
afterEach(() => cleanup());

describe("code in a message", () => {
  it("pasted terminal output becomes a code block that keeps its indentation and copies in one click", async () => {
    show(CODE);
    const pre = document.querySelector("pre")!;
    expect(pre.textContent).toBe(CODE);
    expect(pre.textContent).toContain('\n    "Instances": [');
    fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Copied" })).toBeTruthy());
    expect(written).toBe(CODE);
  });

  it("a fenced block copies just its code; ordinary chat has no button", () => {
    show("mira esto:\n```\nconst a = 1;\n```");
    fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
    expect(written).toBe("const a = 1;");
    cleanup();
    show("Hola equipo,\nya está subido todo.\nAvísenme si ven algo raro.");
    expect(screen.queryByRole("button", { name: "Copy code" })).toBeNull();
    expect(document.querySelector("pre")).toBeNull();
  });

  it("offers three quick reactions next to the message", () => {
    show("hola");
    expect(screen.getAllByRole("button", { name: /^React with / })).toHaveLength(3);
  });
});
