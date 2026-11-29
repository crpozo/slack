import { createHmac } from "node:crypto";
import { ConditionalCheckFailedException } from "@aws-sdk/client-dynamodb";
import { InvokeCommand, LambdaClient } from "@aws-sdk/client-lambda";
import { GetParameterCommand, ParameterNotFound, SSMClient } from "@aws-sdk/client-ssm";
import {
  DeleteCommand,
  GetCommand,
  PutCommand,
  QueryCommand,
  ScanCommand,
  UpdateCommand,
} from "@aws-sdk/lib-dynamodb";
import {
  WHATSAPP_WINDOW_MS,
  whatsappChannelId,
  whatsappWindowOpen,
  type Channel,
  type ServerEvent,
} from "@mindfultech/shared";
import type { APIGatewayProxyEventV2 } from "aws-lambda";
import { mockClient } from "aws-sdk-client-mock";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { handler as sendMessage } from "../src/handlers/message";
import { handler as webhook } from "../src/handlers/whatsapp-webhook";
import { handler as worker } from "../src/handlers/whatsapp-worker";
import { metaToken } from "../src/lib/meta";
import {
  parseWebhook,
  resetWhatsAppConfig,
  resolveMembers,
  validSignature,
  verifyChallenge,
  whatsappConfig,
} from "../src/lib/whatsapp";
import { ALICE, BOB, ddbMock, resetMocks, sentEvents, wsEvent } from "./helpers";

const ssmMock = mockClient(SSMClient);
const lambdaMock = mockClient(LambdaClient);

const APP_SECRET = "app-secret-for-tests";
const VERIFY_TOKEN = "verify-token-for-tests";
const TOKEN = "EAAtest-token-value";
/** Our number (Meta's test number) and another one that isn't ours any more. */
const OUR_NUMBER = "1426359027232021";
const OTHER_NUMBER = "999000111222333";
const CONTACT = "593991234567";
const NOW = Date.parse("2026-11-30T15:00:00Z");
const CHANNEL_ID = whatsappChannelId(OUR_NUMBER, CONTACT);

/** What Parameter Store and Secrets Manager hold; a test changes it to change the config. */
let parameters: Record<string, string>;
const mockParameters = () =>
  ssmMock.on(GetParameterCommand).callsFake(({ Name }: { Name: string }) => {
    const value = parameters[Name];
    if (value === undefined) throw new ParameterNotFound({ message: "none", $metadata: {} });
    return { Parameter: { Value: value } };
  });

const sign = (body: string, secret = APP_SECRET) =>
  `sha256=${createHmac("sha256", secret).update(body).digest("hex")}`;

/** A delivery as Meta sends it: one text message from `from` to our number `to`. */
const delivery = (
  opts: { id?: string; from?: string; to?: string; text?: string; at?: number; type?: string } = {},
) => ({
  object: "whatsapp_business_account",
  entry: [
    {
      id: "998887046627903",
      changes: [
        {
          field: "messages",
          value: {
            messaging_product: "whatsapp",
            metadata: {
              display_phone_number: "15556306726",
              phone_number_id: opts.to ?? OUR_NUMBER,
            },
            contacts: [{ profile: { name: "Ana Pérez" }, wa_id: opts.from ?? CONTACT }],
            messages: [
              {
                from: opts.from ?? CONTACT,
                id: opts.id ?? "wamid.A1",
                timestamp: String(Math.floor((opts.at ?? NOW) / 1000)),
                type: opts.type ?? "text",
                ...((opts.type ?? "text") === "text" && { text: { body: opts.text ?? "Hola" } }),
              },
            ],
          },
        },
      ],
    },
  ],
});

const httpEvent = (
  method: "GET" | "POST",
  opts: { body?: string; headers?: Record<string, string>; query?: Record<string, string> } = {},
): APIGatewayProxyEventV2 =>
  ({
    version: "2.0",
    routeKey: `${method} /webhooks/whatsapp`,
    rawPath: "/webhooks/whatsapp",
    rawQueryString: "",
    headers: opts.headers ?? {},
    queryStringParameters: opts.query,
    body: opts.body,
    isBase64Encoded: false,
    requestContext: { http: { method, path: "/webhooks/whatsapp" } },
  }) as unknown as APIGatewayProxyEventV2;

const contactChannel = (
  extra: Partial<Channel["whatsapp"]> = {},
  number = OUR_NUMBER,
): Channel => ({
  channelId: whatsappChannelId(number, CONTACT),
  name: "Ana Pérez · +593991234567",
  type: "private",
  createdBy: "whatsapp",
  createdAt: 1,
  archived: false,
  members: [ALICE.userId, BOB.userId],
  whatsapp: {
    waId: CONTACT,
    phoneNumberId: number,
    name: "Ana Pérez",
    lastInboundAt: NOW - 60_000,
    ...extra,
  },
});

beforeEach(() => {
  resetMocks();
  ssmMock.reset();
  lambdaMock.reset();
  resetWhatsAppConfig();
  metaToken.reset();
  Object.assign(process.env, {
    WHATSAPP_TABLE: "slack-test-whatsapp",
    WHATSAPP_WORKER_FUNCTION: "slack-test-whatsapp-worker",
    WHATSAPP_PHONE_NUMBER_ID_PARAMETER: "/slack/test/whatsapp-phone-number-id",
    WHATSAPP_WABA_ID_PARAMETER: "/slack/test/whatsapp-waba-id",
    WHATSAPP_MEMBERS_PARAMETER: "/slack/test/whatsapp-members",
    WHATSAPP_ENABLED_PARAMETER: "/slack/test/whatsapp-enabled",
    META_APP_SECRET_NAME: "mindfultech/meta/app-secret",
    META_WEBHOOK_VERIFY_TOKEN_NAME: "mindfultech/meta/webhook-verify-token",
    META_TOKEN_SECRET_NAME: "mindfultech/whatsapp/token",
  });
  parameters = {
    "/slack/test/whatsapp-phone-number-id": OUR_NUMBER,
    "/slack/test/whatsapp-waba-id": "998887046627903",
    "/slack/test/whatsapp-members": "none",
    "/slack/test/whatsapp-enabled": "true",
    "/aws/reference/secretsmanager/mindfultech/meta/app-secret": APP_SECRET,
    "/aws/reference/secretsmanager/mindfultech/meta/webhook-verify-token": VERIFY_TOKEN,
    "/aws/reference/secretsmanager/mindfultech/whatsapp/token": TOKEN,
  };
  mockParameters();
  lambdaMock.on(InvokeCommand).resolves({});
  vi.useFakeTimers({ now: NOW, toFake: ["Date"] });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("the webhook's signature (X-Hub-Signature-256)", () => {
  const body = JSON.stringify(delivery());

  it("accepts only the HMAC-SHA256 of the raw bytes under our app secret", () => {
    const raw = Buffer.from(body);
    expect(validSignature(raw, sign(body), APP_SECRET)).toBe(true);
    expect(
      validSignature(raw, sign(body).toUpperCase().replace("SHA256=", "sha256="), APP_SECRET),
    ).toBe(true);
    expect(validSignature(raw, sign(body, "another-secret"), APP_SECRET)).toBe(false);
    expect(validSignature(Buffer.from(`${body} `), sign(body), APP_SECRET)).toBe(false);
    expect(validSignature(raw, sign(body).slice("sha256=".length), APP_SECRET)).toBe(false);
    expect(validSignature(raw, `sha1=${sign(body).slice(7)}`, APP_SECRET)).toBe(false);
    expect(validSignature(raw, "sha256=", APP_SECRET)).toBe(false);
    expect(validSignature(raw, undefined, APP_SECRET)).toBe(false);
  });

  it("POST: a signed delivery is handed to the worker and acknowledged at once", async () => {
    const result = await webhook(
      httpEvent("POST", { body, headers: { "x-hub-signature-256": sign(body) } }),
    );
    expect(result).toMatchObject({ statusCode: 200 });
    const invoke = lambdaMock.commandCalls(InvokeCommand)[0]?.args[0].input;
    expect(invoke).toMatchObject({
      FunctionName: "slack-test-whatsapp-worker",
      InvocationType: "Event",
    });
    expect(JSON.parse(new TextDecoder().decode(invoke?.Payload as Uint8Array))).toEqual({ body });
    // The webhook itself reads and writes no table.
    expect(ddbMock.calls()).toHaveLength(0);
  });

  it("POST: an unsigned or wrongly signed delivery is refused and never reaches the worker", async () => {
    const attempts: Array<Record<string, string>> = [
      {},
      { "x-hub-signature-256": sign(body, "not-our-secret") },
      { "x-hub-signature-256": sign(`${body}x`) },
    ];
    for (const headers of attempts) {
      const result = await webhook(httpEvent("POST", { body, headers }));
      expect(result).toMatchObject({ statusCode: 401 });
    }
    expect(lambdaMock.commandCalls(InvokeCommand)).toHaveLength(0);
  });

  it("POST: checks the bytes Meta sent, also when API Gateway hands them base64-encoded", async () => {
    const event = {
      ...httpEvent("POST", { headers: { "x-hub-signature-256": sign(body) } }),
      body: Buffer.from(body).toString("base64"),
      isBase64Encoded: true,
    };
    expect(await webhook(event)).toMatchObject({ statusCode: 200 });
  });

  it("POST: without the app secret nothing is accepted (Meta delivers it again later)", async () => {
    delete parameters["/aws/reference/secretsmanager/mindfultech/meta/app-secret"];
    const result = await webhook(
      httpEvent("POST", { body, headers: { "x-hub-signature-256": sign(body) } }),
    );
    expect(result).toMatchObject({ statusCode: 503 });
    expect(lambdaMock.commandCalls(InvokeCommand)).toHaveLength(0);
  });

  it("never logs a delivery's contents, the secret or the verify token", async () => {
    await webhook(httpEvent("POST", { body, headers: { "x-hub-signature-256": "sha256=00" } }));
    await webhook(httpEvent("POST", { body, headers: { "x-hub-signature-256": sign(body) } }));
    await webhook(
      httpEvent("GET", { query: { "hub.mode": "subscribe", "hub.verify_token": "x" } }),
    );
    const logged = [console.log, console.warn, console.error]
      .flatMap((fn) => vi.mocked(fn).mock.calls)
      .map((args) => args.join(" "))
      .join("\n");
    expect(logged).toContain("signature refused");
    for (const secret of [APP_SECRET, VERIFY_TOKEN, CONTACT, "Hola"]) {
      expect(logged).not.toContain(secret);
    }
  });
});

describe("the webhook's verification (GET)", () => {
  const query = (extra: Record<string, string> = {}) => ({
    "hub.mode": "subscribe",
    "hub.verify_token": VERIFY_TOKEN,
    "hub.challenge": "1158201444",
    ...extra,
  });

  it("echoes the challenge as plain text when the verify token is ours", async () => {
    const result = await webhook(httpEvent("GET", { query: query() }));
    expect(result).toEqual({
      statusCode: 200,
      headers: { "content-type": "text/plain" },
      body: "1158201444",
    });
  });

  it("refuses another token, another mode or a missing challenge", async () => {
    const attempts: Array<Record<string, string>> = [
      query({ "hub.verify_token": "guess" }),
      query({ "hub.verify_token": `${VERIFY_TOKEN}x` }),
      query({ "hub.mode": "unsubscribe" }),
      { "hub.mode": "subscribe", "hub.verify_token": VERIFY_TOKEN },
      {},
    ];
    for (const q of attempts) {
      expect(await webhook(httpEvent("GET", { query: q }))).toMatchObject({ statusCode: 403 });
    }
    expect(verifyChallenge(query(), VERIFY_TOKEN)).toBe("1158201444");
    expect(verifyChallenge(query(), "")).toBeNull();
  });

  it("answers 503 while the verify token isn't readable, and 405 to other methods", async () => {
    delete parameters["/aws/reference/secretsmanager/mindfultech/meta/webhook-verify-token"];
    expect(await webhook(httpEvent("GET", { query: query() }))).toMatchObject({ statusCode: 503 });
    expect(await webhook(httpEvent("PUT" as "POST"))).toMatchObject({ statusCode: 405 });
  });
});

describe("the configuration, read at run time", () => {
  it("comes from Parameter Store: the number, the account, who sees it and the switch", async () => {
    parameters["/slack/test/whatsapp-members"] = " Ana@MindfulTech.ec, user-bob ";
    expect(await whatsappConfig()).toEqual({
      enabled: true,
      phoneNumberId: OUR_NUMBER,
      wabaId: "998887046627903",
      members: ["ana@mindfultech.ec", "user-bob"],
    });
  });

  it("is off unless enabled says true and there is a number; an empty list is 'none'", async () => {
    parameters["/slack/test/whatsapp-enabled"] = "false";
    expect((await whatsappConfig()).enabled).toBe(false);
    resetWhatsAppConfig();
    parameters["/slack/test/whatsapp-enabled"] = "TRUE";
    delete parameters["/slack/test/whatsapp-phone-number-id"];
    expect(await whatsappConfig()).toMatchObject({
      enabled: false,
      phoneNumberId: null,
      members: [],
    });
    resetWhatsAppConfig();
    delete parameters["/slack/test/whatsapp-enabled"];
    parameters["/slack/test/whatsapp-phone-number-id"] = OUR_NUMBER;
    expect((await whatsappConfig()).enabled).toBe(false);
  });

  it("picks up a new number within five minutes, with no deploy", async () => {
    expect((await whatsappConfig()).phoneNumberId).toBe(OUR_NUMBER);
    parameters["/slack/test/whatsapp-phone-number-id"] = OTHER_NUMBER;
    expect((await whatsappConfig()).phoneNumberId).toBe(OUR_NUMBER); // still cached
    vi.setSystemTime(NOW + 5 * 60_000 + 1);
    expect((await whatsappConfig()).phoneNumberId).toBe(OTHER_NUMBER);
  });
});

describe("a delivery's contents", () => {
  it("reads each message with the number it arrived on, who wrote and their name", () => {
    expect(parseWebhook(delivery({ text: "Buenos días" })).messages).toEqual([
      {
        wamid: "wamid.A1",
        phoneNumberId: OUR_NUMBER,
        waId: CONTACT,
        name: "Ana Pérez",
        at: NOW,
        type: "text",
        text: "Buenos días",
      },
    ]);
    const image = parseWebhook(delivery({ type: "image" })).messages[0];
    expect(image).toMatchObject({ type: "image" });
    expect(image).not.toHaveProperty("text");
  });

  it("reads delivery reports, and ignores what isn't a WhatsApp message delivery", () => {
    const report = {
      object: "whatsapp_business_account",
      entry: [
        {
          changes: [
            {
              field: "messages",
              value: {
                metadata: { phone_number_id: OUR_NUMBER },
                statuses: [
                  { id: "wamid.S1", status: "delivered" },
                  { id: "wamid.S2", status: "failed", errors: [{ code: 131030 }] },
                ],
              },
            },
            { field: "account_update", value: { metadata: { phone_number_id: OUR_NUMBER } } },
          ],
        },
      ],
    };
    expect(parseWebhook(report)).toEqual({
      messages: [],
      statuses: [
        { wamid: "wamid.S1", phoneNumberId: OUR_NUMBER, status: "delivered" },
        { wamid: "wamid.S2", phoneNumberId: OUR_NUMBER, status: "failed", errorCode: 131030 },
      ],
    });
    for (const junk of [
      null,
      {},
      { object: "page", entry: [] },
      { object: "whatsapp_business_account" },
    ]) {
      expect(parseWebhook(junk)).toEqual({ messages: [], statuses: [] });
    }
    // A sender that isn't a phone number never becomes a channel id.
    expect(parseWebhook(delivery({ from: "../etc" })).messages).toEqual([]);
  });
});

describe("the worker: WhatsApp → the platform", () => {
  const connections = [
    { connectionId: "conn-alice", userId: ALICE.userId, role: "admin" },
    { connectionId: "conn-bob", userId: BOB.userId },
    { connectionId: "conn-carol", userId: "user-carol" },
  ];
  const users = [
    { userId: ALICE.userId, email: ALICE.email, role: "admin" },
    { userId: BOB.userId, email: BOB.email },
    { userId: "user-carol", email: "carol@example.com" },
    { userId: "user-guest", email: "guest@example.com", role: "guest" },
  ];
  /** The channel rows the fake table holds, by id. */
  let channels: Map<string, Channel>;
  /** The message ids already claimed. */
  let claimed: Set<string>;

  beforeEach(() => {
    channels = new Map();
    claimed = new Set();
    ddbMock.on(ScanCommand, { TableName: "slack-test-users" }).resolves({ Items: users });
    ddbMock
      .on(ScanCommand, { TableName: "slack-test-connections" })
      .resolves({ Items: connections });
    ddbMock
      .on(GetCommand, { TableName: "slack-test-channels" })
      .callsFake(({ Key }: { Key: { channelId: string } }) => ({
        Item: channels.get(Key.channelId),
      }));
    ddbMock.on(PutCommand, { TableName: "slack-test-channels" }).callsFake(({ Item }) => {
      const row = Item as Channel;
      if (channels.has(row.channelId)) {
        throw new ConditionalCheckFailedException({ message: "exists", $metadata: {} });
      }
      channels.set(row.channelId, row);
      return {};
    });
    ddbMock
      .on(UpdateCommand, { TableName: "slack-test-channels" })
      .callsFake(({ Key, ExpressionAttributeValues: v }) => {
        const row = channels.get((Key as { channelId: string }).channelId);
        if (!row) return {};
        // `touchChannel` (lastMessageAt) or the contact's own update.
        const next = { ...row } as Channel & Record<string, unknown>;
        if (v?.[":whatsapp"])
          Object.assign(next, { whatsapp: v[":whatsapp"], members: v[":members"] });
        if (v?.[":at"]) next.lastMessageAt = v[":at"] as number;
        channels.set(row.channelId, next);
        return { Attributes: next };
      });
    ddbMock.on(PutCommand, { TableName: "slack-test-whatsapp" }).callsFake(({ Item }) => {
      const id = String((Item as { id: string }).id);
      if (claimed.has(id)) {
        throw new ConditionalCheckFailedException({ message: "claimed", $metadata: {} });
      }
      claimed.add(id);
      return {};
    });
    ddbMock.on(DeleteCommand, { TableName: "slack-test-whatsapp" }).callsFake(({ Key }) => {
      claimed.delete(String((Key as { id: string }).id));
      return {};
    });
    ddbMock.on(PutCommand, { TableName: "slack-test-messages" }).resolves({});
  });

  const run = (payload: object) => worker({ body: JSON.stringify(payload) });
  const storedMessages = () =>
    ddbMock
      .commandCalls(PutCommand)
      .map((c) => c.args[0].input)
      .filter((i) => i.TableName === "slack-test-messages")
      .map((i) => i.Item as Record<string, unknown>);
  const eventsOf = (type: ServerEvent["type"]) => sentEvents().filter(([, e]) => e.type === type);

  it("maps a number to its channel: created on their first message, reused after", async () => {
    expect(await run(delivery({ id: "wamid.A1", text: "Hola" }))).toEqual({
      posted: 1,
      duplicates: 0,
      discarded: 0,
    });
    const channel = channels.get(CHANNEL_ID)!;
    expect(channel).toMatchObject({
      channelId: `wa_${OUR_NUMBER}_${CONTACT}`,
      name: "Ana Pérez · +593991234567",
      type: "private",
      createdBy: "whatsapp",
      archived: false,
      // Nobody configured: the admins see it.
      members: [ALICE.userId],
      whatsapp: { waId: CONTACT, phoneNumberId: OUR_NUMBER, name: "Ana Pérez", lastInboundAt: NOW },
    });
    expect(storedMessages()).toEqual([
      expect.objectContaining({
        channelId: CHANNEL_ID,
        userId: `whatsapp:${CONTACT}`,
        text: "Hola",
        attachments: [],
        whatsapp: {
          direction: "in",
          wamid: "wamid.A1",
          // Kept on the message: which of our numbers it arrived on.
          phoneNumberId: OUR_NUMBER,
          waId: CONTACT,
          name: "Ana Pérez",
        },
      }),
    ]);
    // Its members (the admin here) get the new channel and the message, live; nobody else.
    expect(eventsOf("channel.created").map(([id]) => id)).toEqual(["conn-alice"]);
    expect(eventsOf("message.new").map(([id]) => id)).toEqual(["conn-alice"]);

    // Their next message, later: the same channel, its window moved forward.
    vi.setSystemTime(NOW + 3_600_000);
    await run(delivery({ id: "wamid.A2", text: "¿Siguen ahí?", at: NOW + 3_600_000 }));
    expect([...channels.keys()]).toEqual([CHANNEL_ID]);
    expect(channels.get(CHANNEL_ID)?.whatsapp?.lastInboundAt).toBe(NOW + 3_600_000);
    expect(storedMessages().map((m) => m.channelId)).toEqual([CHANNEL_ID, CHANNEL_ID]);
    expect(eventsOf("channel.created")).toHaveLength(1);
    expect(eventsOf("channel.updated").map(([id]) => id)).toEqual(["conn-alice"]);
  });

  it("gives another person, and the same person on another of our numbers, a channel of their own", async () => {
    await run(delivery({ id: "wamid.A1" }));
    await run(delivery({ id: "wamid.B1", from: "593987654321" }));
    // We change number: the same contact starts a new conversation; the old one stays as it was.
    parameters["/slack/test/whatsapp-phone-number-id"] = OTHER_NUMBER;
    resetWhatsAppConfig();
    const before = { ...channels.get(CHANNEL_ID)! };
    await run(delivery({ id: "wamid.C1", to: OTHER_NUMBER }));
    expect([...channels.keys()]).toEqual([
      whatsappChannelId(OUR_NUMBER, CONTACT),
      whatsappChannelId(OUR_NUMBER, "593987654321"),
      whatsappChannelId(OTHER_NUMBER, CONTACT),
    ]);
    expect(channels.get(CHANNEL_ID)).toEqual(before);
    expect(storedMessages().at(-1)?.whatsapp).toMatchObject({ phoneNumberId: OTHER_NUMBER });
  });

  it("is idempotent by messages[].id: Meta's retry of a delivery posts nothing again", async () => {
    const payload = delivery({ id: "wamid.SAME" });
    expect((await run(payload)).posted).toBe(1);
    expect(await run(payload)).toEqual({ posted: 0, duplicates: 1, discarded: 0 });
    expect(await run(payload)).toEqual({ posted: 0, duplicates: 1, discarded: 0 });
    expect(storedMessages()).toHaveLength(1);
    expect(eventsOf("message.new")).toHaveLength(1);
    const claim = ddbMock
      .commandCalls(PutCommand)
      .map((c) => c.args[0].input)
      .find((i) => i.TableName === "slack-test-whatsapp");
    expect(claim).toMatchObject({
      Item: { id: "msg#wamid.SAME", expiresAt: Math.floor(NOW / 1000) + 7 * 24 * 3600 },
      ConditionExpression: "attribute_not_exists(id)",
    });
  });

  it("lets the retry post a message whose first try failed (the claim is released)", async () => {
    ddbMock
      .on(PutCommand, { TableName: "slack-test-messages" })
      .rejectsOnce(new Error("throttled"));
    await expect(run(delivery({ id: "wamid.R1" }))).rejects.toThrow("throttled");
    expect(claimed.has("msg#wamid.R1")).toBe(false);
    ddbMock.on(PutCommand, { TableName: "slack-test-messages" }).resolves({});
    expect((await run(delivery({ id: "wamid.R1" }))).posted).toBe(1);
  });

  it("logs and discards a delivery for a phone_number_id that isn't the configured one", async () => {
    expect(await run(delivery({ id: "wamid.X1", to: OTHER_NUMBER }))).toEqual({
      posted: 0,
      duplicates: 0,
      discarded: 1,
    });
    expect(channels.size).toBe(0);
    expect(storedMessages()).toEqual([]);
    expect(sentEvents()).toEqual([]);
    // Not even claimed: nothing of it is kept.
    expect(claimed.size).toBe(0);
    const warned = vi.mocked(console.warn).mock.calls.map((args) => String(args[0]));
    expect(
      warned.some((line) => line.includes("another number") && line.includes(OTHER_NUMBER)),
    ).toBe(true);
  });

  it("discards everything while the bridge is off, and posts again once it's on", async () => {
    parameters["/slack/test/whatsapp-enabled"] = "false";
    expect(await run(delivery())).toEqual({ posted: 0, duplicates: 0, discarded: 1 });
    expect(storedMessages()).toEqual([]);
    parameters["/slack/test/whatsapp-enabled"] = "true";
    resetWhatsAppConfig();
    expect((await run(delivery())).posted).toBe(1);
  });

  it("shows the configured members the conversations, and follows the list when it changes", async () => {
    parameters["/slack/test/whatsapp-members"] =
      `${BOB.email.toUpperCase()}, user-carol, guest@example.com`;
    await run(delivery({ id: "wamid.M1" }));
    // By email or by id; a guest is never added.
    expect(channels.get(CHANNEL_ID)?.members).toEqual([BOB.userId, "user-carol"]);
    expect(
      eventsOf("message.new")
        .map(([id]) => id)
        .sort(),
    ).toEqual(["conn-bob", "conn-carol"]);
    parameters["/slack/test/whatsapp-members"] = "none";
    resetWhatsAppConfig();
    await run(delivery({ id: "wamid.M2" }));
    expect(channels.get(CHANNEL_ID)?.members).toEqual([ALICE.userId]);
    // Configured people who don't exist: the admins, never an empty conversation.
    expect(await resolveMembers(["nobody@example.com"])).toEqual([ALICE.userId]);
  });

  it("posts a placeholder for what isn't text yet, and only logs delivery reports", async () => {
    await run(delivery({ id: "wamid.I1", type: "image" }));
    expect(storedMessages()[0]).toMatchObject({
      text: "[image] This kind of WhatsApp message can't be shown here yet.",
      whatsapp: { type: "image" },
    });
    expect(
      await run({
        object: "whatsapp_business_account",
        entry: [
          {
            changes: [
              {
                field: "messages",
                value: {
                  metadata: { phone_number_id: OUR_NUMBER },
                  statuses: [{ id: "wamid.S", status: "failed", errors: [{ code: 131030 }] }],
                },
              },
            ],
          },
        ],
      }),
    ).toEqual({ posted: 0, duplicates: 0, discarded: 0 });
    expect(await worker({ body: "not json" })).toEqual({ posted: 0, duplicates: 0, discarded: 0 });
  });
});

describe("the 24-hour window", () => {
  it("is open for 24 hours after their last message, and closed if they never wrote", () => {
    const at = { lastInboundAt: NOW };
    expect(whatsappWindowOpen(at, NOW)).toBe(true);
    expect(whatsappWindowOpen(at, NOW + WHATSAPP_WINDOW_MS - 1)).toBe(true);
    expect(whatsappWindowOpen(at, NOW + WHATSAPP_WINDOW_MS)).toBe(false);
    expect(whatsappWindowOpen({}, NOW)).toBe(false);
    expect(whatsappWindowOpen(undefined, NOW)).toBe(false);
  });
});

describe("the platform → WhatsApp (the message action)", () => {
  let fetchMock: ReturnType<typeof vi.fn>;
  const send = (text = "Hola, ¿en qué te ayudamos?", extra: object = {}, channelId = CHANNEL_ID) =>
    sendMessage(
      wsEvent("message", { action: "message", channelId, text, clientId: "c1", ...extra }),
    );
  const mockChannel = (channel: Channel) =>
    ddbMock
      .on(GetCommand, { TableName: "slack-test-channels", Key: { channelId: channel.channelId } })
      .resolves({ Item: channel });
  const stored = () =>
    ddbMock
      .commandCalls(PutCommand)
      .map((c) => c.args[0].input)
      .filter((i) => i.TableName === "slack-test-messages")
      .map((i) => i.Item as Record<string, unknown>);
  const lastError = () => sentEvents().at(-1)?.[1];

  beforeEach(() => {
    ddbMock.on(GetCommand).resolves({});
    mockChannel(contactChannel());
    ddbMock.on(QueryCommand).resolves({ Items: [] });
    ddbMock.on(PutCommand).resolves({});
    ddbMock.on(UpdateCommand).resolves({});
    ddbMock.on(ScanCommand).resolves({
      Items: [
        { connectionId: "conn-alice", userId: ALICE.userId },
        { connectionId: "conn-bob", userId: BOB.userId },
      ],
    });
    fetchMock = vi
      .fn()
      .mockImplementation(() =>
        Promise.resolve(
          new Response(JSON.stringify({ messages: [{ id: "wamid.OUT1" }] }), { status: 200 }),
        ),
      );
    vi.stubGlobal("fetch", fetchMock);
  });

  it("sends the text from the configured number, then stores and shows it", async () => {
    expect((await send()).statusCode).toBe(200);
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe(`https://graph.facebook.com/v23.0/${OUR_NUMBER}/messages`);
    expect(url).not.toContain(TOKEN);
    expect((init.headers as Record<string, string>).authorization).toBe(`Bearer ${TOKEN}`);
    expect(JSON.parse(String(init.body))).toEqual({
      messaging_product: "whatsapp",
      recipient_type: "individual",
      to: CONTACT,
      type: "text",
      text: { preview_url: false, body: "Hola, ¿en qué te ayudamos?" },
    });
    expect(stored()).toEqual([
      expect.objectContaining({
        userId: ALICE.userId,
        text: "Hola, ¿en qué te ayudamos?",
        whatsapp: {
          direction: "out",
          wamid: "wamid.OUT1",
          phoneNumberId: OUR_NUMBER,
          waId: CONTACT,
        },
      }),
    ]);
    expect(
      sentEvents()
        .filter(([, e]) => e.type === "message.new")
        .map(([id]) => id)
        .sort(),
    ).toEqual(["conn-alice", "conn-bob"]);
    // Where its delivery reports will find it.
    const record = ddbMock
      .commandCalls(PutCommand)
      .map((c) => c.args[0].input)
      .find((i) => i.TableName === "slack-test-whatsapp");
    expect(record?.Item).toMatchObject({ id: "out#wamid.OUT1", channelId: CHANNEL_ID });
  });

  it("refuses free text once 24 hours have passed since their last message, without calling Meta", async () => {
    mockChannel(contactChannel({ lastInboundAt: NOW - WHATSAPP_WINDOW_MS }));
    expect((await send()).statusCode).toBe(400);
    expect(lastError()).toMatchObject({
      type: "error",
      code: "WHATSAPP_WINDOW_CLOSED",
      // Tied to the message, so the app marks that one as not sent.
      requestId: "c1",
    });
    expect(fetchMock).not.toHaveBeenCalled();
    expect(stored()).toEqual([]);
    // One millisecond inside the window, it goes.
    mockChannel(contactChannel({ lastInboundAt: NOW - WHATSAPP_WINDOW_MS + 1 }));
    expect((await send()).statusCode).toBe(200);
    // A conversation they never wrote in has no window.
    mockChannel(contactChannel({ lastInboundAt: undefined }));
    await send();
    expect(lastError()).toMatchObject({ code: "WHATSAPP_WINDOW_CLOSED" });
  });

  it("says so clearly when the test number can't deliver to this recipient (131030)", async () => {
    fetchMock.mockImplementation(() =>
      Promise.resolve(
        new Response(
          JSON.stringify({
            error: {
              message: "(#131030) Recipient phone number not in allowed list",
              code: 131030,
            },
          }),
          { status: 400 },
        ),
      ),
    );
    expect((await send()).statusCode).toBe(400);
    expect(lastError()).toMatchObject({ code: "WHATSAPP_RECIPIENT_NOT_ALLOWED", requestId: "c1" });
    expect(stored()).toEqual([]);
  });

  it("maps Meta's own 24-hour refusal (131047) and any other failure, storing nothing", async () => {
    const fail = (code: number) =>
      fetchMock.mockImplementation(() =>
        Promise.resolve(
          new Response(JSON.stringify({ error: { message: "nope", code } }), { status: 400 }),
        ),
      );
    fail(131047);
    await send();
    expect(lastError()).toMatchObject({ code: "WHATSAPP_WINDOW_CLOSED" });
    fail(131000);
    await send();
    expect(lastError()).toMatchObject({ code: "WHATSAPP_SEND_FAILED" });
    fetchMock.mockRejectedValue(new Error("network down"));
    await send();
    expect(lastError()).toMatchObject({ code: "WHATSAPP_SEND_FAILED" });
    expect(stored()).toEqual([]);
  });

  it("always sends from the number configured now: an earlier number's conversation is read-only", async () => {
    mockChannel(contactChannel({}, OTHER_NUMBER));
    await send("hola", {}, whatsappChannelId(OTHER_NUMBER, CONTACT));
    expect(lastError()).toMatchObject({ code: "WHATSAPP_UNAVAILABLE" });
    expect(fetchMock).not.toHaveBeenCalled();
    // The number changes in Parameter Store: that conversation answers, this one stops.
    parameters["/slack/test/whatsapp-phone-number-id"] = OTHER_NUMBER;
    resetWhatsAppConfig();
    await send("hola", {}, whatsappChannelId(OTHER_NUMBER, CONTACT));
    expect(String(fetchMock.mock.calls[0]?.[0])).toContain(`/${OTHER_NUMBER}/messages`);
    await send();
    expect(lastError()).toMatchObject({ code: "WHATSAPP_UNAVAILABLE" });
  });

  it("sends nothing while the bridge is off or the token is missing", async () => {
    parameters["/slack/test/whatsapp-enabled"] = "false";
    await send();
    expect(lastError()).toMatchObject({ code: "WHATSAPP_UNAVAILABLE" });
    parameters["/slack/test/whatsapp-enabled"] = "true";
    delete parameters["/aws/reference/secretsmanager/mindfultech/whatsapp/token"];
    resetWhatsAppConfig();
    await send();
    expect(lastError()).toMatchObject({ code: "WHATSAPP_UNAVAILABLE" });
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("takes plain text only: no files, secrets or thread replies", async () => {
    const key = `attachments/${CHANNEL_ID}/01-a.png`;
    for (const extra of [
      { attachments: [{ key, name: "a.png", size: 1, contentType: "image/png" }] },
      { isSecret: true },
      { thread: { messageId: "m1", sk: "1700000000000#01HZZZZZZZZZZZZZZZZZZZZZZZ" } },
    ]) {
      await send("hola", extra);
      expect(lastError()).toMatchObject({ code: "BAD_REQUEST", requestId: "c1" });
    }
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("leaves every other channel exactly as it was: Meta is never called", async () => {
    mockChannel({
      channelId: "ch_team",
      name: "team",
      type: "private",
      createdBy: ALICE.userId,
      createdAt: 1,
      archived: false,
      members: [ALICE.userId],
    });
    expect((await send("hola", {}, "ch_team")).statusCode).toBe(200);
    expect(fetchMock).not.toHaveBeenCalled();
    expect(ssmMock.commandCalls(GetParameterCommand)).toHaveLength(0);
    expect(stored()[0]).not.toHaveProperty("whatsapp");
  });
});
