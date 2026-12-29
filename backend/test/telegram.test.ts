import { GetParameterCommand, ParameterNotFound, SSMClient } from "@aws-sdk/client-ssm";
import { GetCommand } from "@aws-sdk/lib-dynamodb";
import type { Channel, Message } from "@mindfultech/shared";
import { mockClient } from "aws-sdk-client-mock";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { notifyOffline } from "../src/lib/notify";
import { sendPush } from "../src/lib/push";
import { resetTelegram } from "../src/lib/telegram";
import { resetVapidCache } from "../src/lib/vapid";
import { ALICE, BOB, ddbMock, dmRow, privateRow, resetMocks } from "./helpers";

const ssmMock = mockClient(SSMClient);
const TOKEN = "123456:ABC-DEF1234ghIkl_zyx57W2v1u123ew11";
const CONFIG = {
  botToken: TOKEN,
  appUrl: "https://slack.example.com",
  chats: { [BOB.userId]: 7001 },
};
const payload = {
  title: "Alicia in #team",
  body: "hi",
  url: "/app/ch_team",
  tag: "ch_team",
  sound: "default" as const,
};

const fetchMock = vi.fn<typeof fetch>();
const ok = () => new Response(JSON.stringify({ ok: true, result: {} }));
const sent = (call = 0) =>
  JSON.parse(String(fetchMock.mock.calls[call]?.[1]?.body)) as Record<string, unknown>;

const configure = (value: string | undefined) => {
  resetTelegram();
  if (value === undefined) delete process.env.TELEGRAM_CONFIG;
  else process.env.TELEGRAM_CONFIG = value;
};

beforeEach(() => {
  resetMocks();
  // No browser push on this deployment (no VAPID keys): what goes out here is Telegram's.
  ssmMock.reset();
  resetVapidCache();
  ssmMock.on(GetParameterCommand).rejects(new ParameterNotFound({ message: "x", $metadata: {} }));
  ddbMock.on(GetCommand, { TableName: "slack-test-users" }).resolves({
    Item: { displayName: "Alicia" },
  });
  fetchMock.mockReset();
  fetchMock.mockImplementation(async () => ok());
  vi.stubGlobal("fetch", fetchMock);
  configure(JSON.stringify(CONFIG));
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  configure(undefined);
});

describe("a push, on Telegram too", () => {
  it("reaches the linked person's chat, with who and where in bold and a button to the app", async () => {
    await sendPush([BOB.userId], payload);

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock.mock.calls[0]?.[0]).toBe(`https://api.telegram.org/bot${TOKEN}/sendMessage`);
    expect(sent()).toEqual({
      chat_id: 7001,
      text: "Alicia in #team\nhi",
      entities: [{ type: "bold", offset: 0, length: "Alicia in #team".length }],
      link_preview_options: { is_disabled: true },
      reply_markup: {
        inline_keyboard: [[{ text: "Abrir", url: "https://slack.example.com/app/ch_team" }]],
      },
    });
  });

  it("goes only to those who linked one", async () => {
    await sendPush([ALICE.userId], payload);
    expect(fetchMock).not.toHaveBeenCalled();
    await sendPush([ALICE.userId, BOB.userId], payload);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("is off without the parameter, and with one that can't be used, which is never logged", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    configure(undefined);
    await sendPush([BOB.userId], payload);
    expect(error).not.toHaveBeenCalled();

    for (const value of [
      `{"botToken":"${TOKEN}"`,
      JSON.stringify({ ...CONFIG, appUrl: "http://x" }),
    ]) {
      configure(value);
      await sendPush([BOB.userId], payload);
    }
    expect(error).toHaveBeenCalledTimes(2);
    expect(JSON.stringify(error.mock.calls)).not.toContain(TOKEN);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("never throws when Telegram refuses or is down, and never logs the token or the text", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          ok: false,
          error_code: 403,
          description: "Forbidden: bot was blocked by the user",
        }),
        { status: 403 },
      ),
    );
    await expect(sendPush([BOB.userId], { ...payload, body: "private" })).resolves.toBe(0);
    fetchMock.mockRejectedValueOnce(
      new TypeError(`can't reach https://api.telegram.org/bot${TOKEN}/sendMessage`),
    );
    await expect(sendPush([BOB.userId], { ...payload, body: "private" })).resolves.toBe(0);

    const logged = JSON.stringify(warn.mock.calls);
    expect(warn).toHaveBeenCalledTimes(2);
    expect(logged).toContain("bot was blocked by the user");
    expect(logged).toContain("[token]");
    expect(logged).not.toContain(TOKEN);
    expect(logged).not.toContain("private");
  });

  it("stays under Telegram's 4,096 characters", async () => {
    await sendPush([BOB.userId], { ...payload, title: "t".repeat(500) }, "x".repeat(10_000));
    const { text, entities } = sent() as { text: string; entities: [{ length: number }] };
    expect(text.length).toBeLessThan(4096);
    expect(text.endsWith("…")).toBe(true);
    expect(text[entities[0].length]).toBe("\n");
  });
});

describe("a message, on Telegram", () => {
  const dm: Channel = dmRow(ALICE.userId, BOB.userId);
  const message = (channel: Channel, text: string, extra: Partial<Message> = {}): Message => ({
    messageId: "m1",
    channelId: channel.channelId,
    sk: "1#m1",
    userId: ALICE.userId,
    userEmail: ALICE.email,
    text,
    attachments: [],
    createdAt: 1,
    ...extra,
  });

  it("carries the whole text, not the push's preview", async () => {
    const text = `first line\n${"y".repeat(400)}`;
    await notifyOffline(dm, message(dm, text), new Set([ALICE.userId]));
    expect(sent().text).toBe(`Alicia\n${text}`);
  });

  it("never carries a secret's content", async () => {
    const team = privateRow("ch_team", ALICE.userId, [ALICE.userId, BOB.userId]);
    await notifyOffline(team, message(team, "hunter2", { isSecret: true }), new Set());
    expect(sent().text).toBe("Alicia in #team\nTienes un mensaje protegido en #team");
  });

  it("isn't sent to someone who is in front of the app", async () => {
    await notifyOffline(dm, message(dm, "hi"), new Set([BOB.userId]));
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
