import type { Template } from "aws-cdk-lib/assertions";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { botApi, waitForStart, type BotCall } from "../scripts/telegram/link";
import { synth } from "./synth";

describe("notifications on Telegram", () => {
  let template: Template;
  beforeAll(() => {
    template = synth("dev");
  }, 60_000);

  it("gives the bot's parameter, by name, to the functions that notify people and no other", () => {
    const functions = Object.values(template.findResources("AWS::Lambda::Function")).map(
      (fn) =>
        fn.Properties as {
          FunctionName?: string;
          Environment?: { Variables?: Record<string, unknown> };
          Role: { "Fn::GetAtt": [string, string] };
        },
    );
    const roles = template.findResources("AWS::IAM::Role");
    const canRead = functions.filter((fn) =>
      JSON.stringify(roles[fn.Role["Fn::GetAtt"][0]]).includes(":parameter/slack/dev/telegram"),
    );
    const isTold = functions.filter(
      (fn) => fn.Environment?.Variables?.TELEGRAM_PARAMETER === "/slack/dev/telegram",
    );
    const expected = [
      "slack-dev-calendar",
      "slack-dev-message",
      "slack-dev-tasks",
      "slack-dev-whatsapp-worker",
    ];
    expect(canRead.map((fn) => fn.FunctionName).sort()).toEqual(expected);
    expect(isTold.map((fn) => fn.FunctionName).sort()).toEqual(expected);
  });
});

describe("linking a chat", () => {
  const start = (update_id: number, text: string, chat: { id: number; type: string }) => ({
    update_id,
    message: { text, chat },
  });
  const polls = (...answers: unknown[][]) => {
    const call = vi.fn();
    for (const answer of answers) call.mockResolvedValueOnce(answer);
    return call;
  };

  it("takes the private chat that sent this run's code, whoever else writes to the bot", async () => {
    const call = polls(
      [
        start(10, "/start", { id: 1, type: "private" }),
        start(11, "/start other", { id: 2, type: "private" }),
        start(12, "/start abc", { id: -3, type: "group" }),
      ],
      [],
      [start(13, "/start abc", { id: 4, type: "private" })],
    );
    expect(await waitForStart(call as BotCall, "abc", Date.now() + 60_000)).toBe(4);
    // What was read is not asked for again.
    expect(call.mock.calls.map(([, body]) => (body as { offset: number }).offset)).toEqual([
      0, 13, 13,
    ]);
  });

  it("gives up at the deadline", async () => {
    const times = [0, 1, 2];
    const now = () => times.shift() ?? 99;
    const call = polls([], []);
    expect(await waitForStart(call as BotCall, "abc", 2, now)).toBeNull();
    expect(call).toHaveBeenCalledTimes(2);
  });

  it("says why Telegram refused, never with the token", async () => {
    const token = "123456:secret";
    const refused = botApi(token, async () =>
      Response.json({ ok: false, error_code: 401, description: "Unauthorized" }, { status: 401 }),
    );
    await expect(refused("getMe")).rejects.toThrow("Telegram getMe: Unauthorized");
    const down = botApi(token, async () => {
      throw new TypeError(`no route to https://api.telegram.org/bot${token}/getMe`);
    });
    await expect(down("getMe")).rejects.toThrow("bot[token]/getMe");
  });
});
