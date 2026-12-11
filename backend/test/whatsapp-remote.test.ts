import { ConditionalCheckFailedException } from "@aws-sdk/client-dynamodb";
import { InvokeCommand, LambdaClient } from "@aws-sdk/client-lambda";
import { PutObjectCommand, S3Client } from "@aws-sdk/client-s3";
import { GetParameterCommand, ParameterNotFound, SSMClient } from "@aws-sdk/client-ssm";
import {
  DeleteCommand,
  GetCommand,
  PutCommand,
  QueryCommand,
  ScanCommand,
  TransactWriteCommand,
  UpdateCommand,
} from "@aws-sdk/lib-dynamodb";
import { WHATSAPP_WINDOW_MS, type Channel, type Message } from "@mindfultech/shared";
import { mockClient } from "aws-sdk-client-mock";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { handler as worker } from "../src/handlers/whatsapp-worker";
import { MAX_WHATSAPP_MEDIA_BYTES, parseWebhook, resetWhatsAppConfig } from "../src/lib/whatsapp";
import {
  BATCH_SECONDS,
  flushDelayMs,
  formatBatch,
  HOW_TO_ADDRESS,
  KEEP_RECEIVING,
  parseAddress,
  parseCommand,
  parseLinks,
  remoteNotice,
  remoteWindowOpen,
  resetRemote,
  startRemoteNotify,
  WINDOW_MARGIN_MS,
  type RemoteEvent,
  type RemoteNotice,
} from "../src/lib/whatsappRemote";
import {
  ALICE,
  BOB,
  ddbMock,
  dmRow,
  GENERAL,
  mockChannels,
  privateRow,
  resetMocks,
} from "./helpers";

const ssmMock = mockClient(SSMClient);
const lambdaMock = mockClient(LambdaClient);
const s3Mock = mockClient(S3Client);

const TOKEN = "EAAtest-token-value";
const OUR_NUMBER = "1510038015524325";
const ALICE_PHONE = "593991234567";
const CUSTOMER = "593987654321";
const NOW = Date.parse("2026-12-11T15:00:00Z");
const WORKER = "slack-test-whatsapp-worker";
const TABLE = "slack-test-whatsapp";

let parameters: Record<string, string>;
/** The `slack-<stage>-whatsapp` table: claims, routing rows, a person's state and batch. */
let rows: Map<string, Record<string, unknown>>;
let fetchMock: ReturnType<typeof vi.fn>;

/** What Meta was asked to send: `[to, text]` per call. */
const sent = () =>
  fetchMock.mock.calls.map(([, init]) => {
    const body = JSON.parse(String((init as RequestInit).body)) as {
      to: string;
      text: { body: string };
    };
    return [body.to, body.text.body] as const;
  });
/** The worker runs the message handler or the worker itself started. */
const started = () =>
  lambdaMock.commandCalls(InvokeCommand).map((call) => {
    const { FunctionName, InvocationType, Payload } = call.args[0].input;
    return {
      FunctionName,
      InvocationType,
      event: JSON.parse(new TextDecoder().decode(Payload as Uint8Array)) as RemoteEvent,
    };
  });
const logged = () =>
  [console.log, console.warn, console.error]
    .flatMap((fn) => vi.mocked(fn).mock.calls)
    .map((args) => args.join(" "))
    .join("\n");

const message = (extra: Partial<Message> = {}): Message => ({
  messageId: "m1",
  channelId: GENERAL.channelId,
  sk: "0001#m1",
  userId: BOB.userId,
  userEmail: BOB.email,
  text: "¿Revisaste el PR?",
  attachments: [],
  createdAt: NOW,
  reactions: {},
  ...extra,
});
const notice = (extra: Partial<RemoteNotice> = {}): RemoteNotice => ({
  channelId: "c-proyecto",
  sk: "0001#m1",
  head: "*#proyecto-x* · Bob",
  body: "¿Revisaste el PR?",
  ...extra,
});
const notify = (userIds: string[], item = notice()) =>
  worker({ kind: "notify", userIds, notice: item }, { functionName: WORKER });
/** A delivery from Meta: one message from `from` to our number. */
const delivery = (from: string, text: string, id = "wamid.IN1", quoted?: string) => ({
  body: JSON.stringify({
    object: "whatsapp_business_account",
    entry: [
      {
        id: "1999405527699760",
        changes: [
          {
            field: "messages",
            value: {
              messaging_product: "whatsapp",
              metadata: { display_phone_number: "14406911446", phone_number_id: OUR_NUMBER },
              contacts: [{ profile: { name: "Alice" }, wa_id: from }],
              messages: [
                {
                  from,
                  id,
                  timestamp: String(Math.floor(Date.now() / 1000)),
                  type: "text",
                  text: { body: text },
                  ...(quoted && { context: { from: "14406911446", id: quoted } }),
                },
              ],
            },
          },
        ],
      },
    ],
  }),
});

type Update = {
  Key: { id: string };
  UpdateExpression: string;
  ExpressionAttributeValues: Record<string, unknown>;
};

beforeEach(() => {
  resetMocks();
  ssmMock.reset();
  lambdaMock.reset();
  s3Mock.reset();
  s3Mock.on(PutObjectCommand).resolves({});
  resetWhatsAppConfig();
  resetRemote();
  Object.assign(process.env, {
    WHATSAPP_TABLE: TABLE,
    WHATSAPP_WORKER_FUNCTION: WORKER,
    WHATSAPP_PHONE_NUMBER_ID_PARAMETER: "/slack/test/whatsapp-phone-number-id",
    WHATSAPP_WABA_ID_PARAMETER: "/slack/test/whatsapp-waba-id",
    WHATSAPP_MEMBERS_PARAMETER: "/slack/test/whatsapp-members",
    WHATSAPP_ENABLED_PARAMETER: "/slack/test/whatsapp-enabled",
    WHATSAPP_LINKED_PHONES_PARAMETER: "/mindfultech/meta/linked-phones",
    WHATSAPP_NUDGE_TEMPLATE_PARAMETER: "/mindfultech/meta/nudge-template",
    ATTACHMENTS_BUCKET: "slack-test-attachments",
    META_SYSTEM_USER_TOKEN_PARAMETER: "/mindfultech/meta/system-user-token",
  });
  parameters = {
    "/slack/test/whatsapp-phone-number-id": OUR_NUMBER,
    "/slack/test/whatsapp-waba-id": "1999405527699760",
    "/slack/test/whatsapp-members": "none",
    "/slack/test/whatsapp-enabled": "true",
    "/mindfultech/meta/linked-phones": `Alice@Example.com=+${ALICE_PHONE}`,
    "/mindfultech/meta/system-user-token": TOKEN,
  };
  ssmMock.on(GetParameterCommand).callsFake(({ Name }: { Name: string }) => {
    const value = parameters[Name];
    if (value === undefined) throw new ParameterNotFound({ message: "none", $metadata: {} });
    return { Parameter: { Value: value } };
  });
  lambdaMock.on(InvokeCommand).resolves({});

  rows = new Map();
  ddbMock.on(ScanCommand, { TableName: "slack-test-users" }).resolves({
    Items: [
      { userId: ALICE.userId, email: ALICE.email, role: "admin" },
      { userId: BOB.userId, email: BOB.email, role: "member" },
    ],
  });
  ddbMock.on(ScanCommand, { TableName: "slack-test-connections" }).resolves({ Items: [] });
  ddbMock.on(GetCommand, { TableName: TABLE }).callsFake(({ Key }: { Key: { id: string } }) => ({
    Item: rows.get(Key.id),
  }));
  ddbMock.on(PutCommand, { TableName: TABLE }).callsFake(({ Item }: { Item: { id: string } }) => {
    rows.set(Item.id, Item);
    return {};
  });
  ddbMock.on(DeleteCommand, { TableName: TABLE }).callsFake(({ Key }: { Key: { id: string } }) => {
    const old = rows.get(Key.id);
    rows.delete(Key.id);
    return { Attributes: old };
  });
  ddbMock.on(UpdateCommand, { TableName: TABLE }).callsFake((input: Update) => {
    const old = { ...(rows.get(input.Key.id) ?? {}) };
    const row: Record<string, unknown> = { id: input.Key.id, ...old };
    const values = input.ExpressionAttributeValues;
    const expression = input.UpdateExpression;
    if (expression.includes("list_append")) {
      row.items = [...((old.items as unknown[]) ?? []), ...(values[":item"] as unknown[])];
      row.openedAt = old.openedAt ?? values[":now"];
      row.expiresAt = old.expiresAt ?? values[":expires"];
    } else if (expression.startsWith("SET lastInboundAt")) {
      row.lastInboundAt = values[":at"];
      delete row.missed;
      delete row.missedIn;
      delete row.nudgedAt;
    } else if (expression.startsWith("SET nudgedAt")) {
      if (old.nudgedAt !== undefined) {
        throw new ConditionalCheckFailedException({ message: "nudged", $metadata: {} });
      }
      row.nudgedAt = values[":now"];
    } else if (expression.startsWith("SET paused")) {
      row.paused = values[":paused"];
    } else if (expression.startsWith("ADD missed")) {
      row.missed = ((old.missed as number) ?? 0) + (values[":n"] as number);
      if (values[":where"]) {
        row.missedIn = new Set([
          ...((old.missedIn as Set<string>) ?? []),
          ...(values[":where"] as Set<string>),
        ]);
      }
      if (expression.includes("REMOVE lastInboundAt")) delete row.lastInboundAt;
    } else {
      throw new Error(`unexpected update: ${expression}`);
    }
    rows.set(input.Key.id, row);
    return { Attributes: old };
  });

  let n = 0;
  fetchMock = vi.fn(() =>
    Promise.resolve(
      new Response(JSON.stringify({ messages: [{ id: `wamid.OUT${(n += 1)}` }] }), {
        status: 200,
      }),
    ),
  );
  vi.stubGlobal("fetch", fetchMock);
  vi.useFakeTimers({ now: NOW, toFake: ["Date"] });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

/** Alice wrote to the number `ago` ms ago: her window. */
const aliceWrote = (ago = 60_000, extra: Record<string, unknown> = {}) =>
  rows.set(`remote#${ALICE.userId}`, {
    id: `remote#${ALICE.userId}`,
    lastInboundAt: NOW - ago,
    ...extra,
  });

describe("linked phones (/mindfultech/meta/linked-phones)", () => {
  it("reads email=number pairs, whatever the separators, capitals or a leading +", () => {
    expect([
      ...parseLinks(" Ana@MindfulTech.ec=+593 99, carlos@mindfultech.ec=593987654321\n"),
    ]).toEqual([["carlos@mindfultech.ec", "593987654321"]]);
    expect([...parseLinks("ana@mindfultech.ec=+593991234567;bob@x.io=0991234567")]).toEqual([
      ["ana@mindfultech.ec", "593991234567"],
      ["bob@x.io", "0991234567"],
    ]);
  });

  it("is nobody when it is missing, 'none' or not pairs", () => {
    for (const raw of [null, "", "none", "ana@mindfultech.ec", "=593991234567", "ana=123"]) {
      expect(parseLinks(raw).size).toBe(0);
    }
  });
});

describe("what a notification says", () => {
  const proyecto: Channel = { ...privateRow("c-proyecto", ALICE.userId, []), name: "proyecto-x" };

  it("names the channel and who wrote; a DM names the person; a thread says so", () => {
    expect(remoteNotice(proyecto, message({ channelId: "c-proyecto" }), "Bob")).toEqual({
      channelId: "c-proyecto",
      sk: "0001#m1",
      head: "*#proyecto-x* · Bob",
      where: "#proyecto-x",
      body: "¿Revisaste el PR?",
    });
    const dm = dmRow(ALICE.userId, BOB.userId);
    expect(remoteNotice(dm, message({ channelId: dm.channelId }), "Bob")).toMatchObject({
      head: "*Bob* (DM)",
      where: "Bob",
    });
    const reply = remoteNotice(proyecto, message({ parentSk: "0001#parent", sk: "t#1" }), "Bob");
    expect(reply).toMatchObject({ head: "*#proyecto-x* · Bob (hilo)", threadSk: "0001#parent" });
  });

  it("never carries a secret's or a Vault card's content", () => {
    const secret = message({ isSecret: true, text: "la clave es hunter2" });
    expect(remoteNotice(proyecto, secret, "Bob").body).toBe(
      "Tienes un mensaje protegido en #proyecto-x",
    );
    const card = message({ text: "hunter2", vault: {} as Message["vault"] });
    expect(remoteNotice(proyecto, card, "Bob").body).not.toContain("hunter2");
    const dm = dmRow(ALICE.userId, BOB.userId);
    expect(remoteNotice(dm, secret, "Bob").body).toBe("Tienes un mensaje protegido de Bob");
  });

  it("lists files by name, a voice message as such, and cuts a long text", () => {
    const files = message({
      text: "",
      attachments: [
        { key: "k1", name: "contrato.pdf", contentType: "application/pdf", size: 1 },
        { key: "k2", name: "nota.webm", contentType: "audio/webm", size: 1 },
      ] as Message["attachments"],
    });
    expect(remoteNotice(proyecto, files, "Bob").body).toBe("📎 contrato.pdf\n🎤 Mensaje de voz");
    const long = remoteNotice(proyecto, message({ text: "a".repeat(5000) }), "Bob").body;
    expect(long.length).toBe(1500);
    expect(long.endsWith("… (continúa en la app)")).toBe(true);
  });

  it("groups a batch: one block per conversation, in order, within WhatsApp's limit", () => {
    const text = formatBatch([
      notice(),
      notice({ sk: "0002#m2", body: "¿Y el deploy?" }),
      notice({ channelId: "dm", head: "*Ana* (DM)", body: "Te llamo en 5" }),
    ]);
    expect(text).toBe(
      "*#proyecto-x* · Bob\n¿Revisaste el PR?\n¿Y el deploy?\n\n*Ana* (DM)\nTe llamo en 5",
    );
    const many = Array.from({ length: 10 }, (_, i) =>
      notice({ head: `*#c${i}* · Bob`, body: "x".repeat(1500) }),
    );
    expect(formatBatch(many).length).toBeLessThanOrEqual(4096);
  });
});

describe("the message handler's side", () => {
  it("hands the notification to the worker without waiting, for the people it was given", async () => {
    await startRemoteNotify(GENERAL, message(), [ALICE.userId], "Bob");
    expect(started()).toEqual([
      {
        FunctionName: WORKER,
        InvocationType: "Event",
        event: {
          kind: "notify",
          userIds: [ALICE.userId],
          notice: {
            channelId: GENERAL.channelId,
            sk: "0001#m1",
            head: `*#${GENERAL.name}* · Bob`,
            where: `#${GENERAL.name}`,
            body: "¿Revisaste el PR?",
          },
        },
      },
    ]);
  });

  it("starts nothing while nobody is linked, for nobody, or in a customer's conversation", async () => {
    await startRemoteNotify(GENERAL, message(), [], "Bob");
    const customer = { ...GENERAL, whatsapp: { waId: CUSTOMER, phoneNumberId: OUR_NUMBER } };
    await startRemoteNotify(customer, message(), [ALICE.userId], "Bob");
    parameters["/mindfultech/meta/linked-phones"] = "none";
    resetRemote();
    await startRemoteNotify(GENERAL, message(), [ALICE.userId], "Bob");
    delete parameters["/mindfultech/meta/linked-phones"];
    resetRemote();
    await startRemoteNotify(GENERAL, message(), [ALICE.userId], "Bob");
    expect(started()).toEqual([]);
  });

  it("never fails the message when the worker can't be started", async () => {
    lambdaMock.on(InvokeCommand).rejects(new Error("throttled"));
    await expect(
      startRemoteNotify(GENERAL, message(), [ALICE.userId], "Bob"),
    ).resolves.toBeUndefined();
  });
});

describe("the worker: notifications wait a minute and go out together", () => {
  it("opens a batch and starts its flush a minute later; the next ones just join", async () => {
    aliceWrote();
    expect(await notify([ALICE.userId, BOB.userId])).toEqual({ queued: 1, skipped: 0 });
    expect(started()).toEqual([
      {
        FunctionName: WORKER,
        InvocationType: "Event",
        event: { kind: "flush", userId: ALICE.userId, at: NOW + BATCH_SECONDS * 1000 },
      },
    ]);
    vi.setSystemTime(NOW + 20_000);
    await notify([ALICE.userId], notice({ sk: "0002#m2", body: "¿Y el deploy?" }));
    expect(started()).toHaveLength(1);
    // Nothing went to Meta yet.
    expect(sent()).toEqual([]);

    vi.setSystemTime(NOW + 60_000);
    expect(await worker({ kind: "flush", userId: ALICE.userId, at: NOW + 60_000 })).toEqual({
      sent: 2,
    });
    expect(sent()).toEqual([
      [ALICE_PHONE, "*#proyecto-x* · Bob\n¿Revisaste el PR?\n¿Y el deploy?"],
    ]);
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe(`https://graph.facebook.com/v25.0/${OUR_NUMBER}/messages`);
    expect((init.headers as Record<string, string>).authorization).toBe(`Bearer ${TOKEN}`);
    // What that WhatsApp message was about and who got it: where a reply will go (RC-3).
    expect(rows.get("out#wamid.OUT1")).toMatchObject({
      to: ALICE.userId,
      items: [
        { channelId: "c-proyecto", sk: "0001#m1" },
        { channelId: "c-proyecto", sk: "0002#m2" },
      ],
    });
    expect(rows.has(`batch#${ALICE.userId}`)).toBe(false);

    // The flush again (Lambda's retry): nothing is sent twice.
    expect(await worker({ kind: "flush", userId: ALICE.userId })).toEqual({ sent: 0 });
    expect(sent()).toHaveLength(1);
    // The next notification opens a new batch, with its own flush.
    await notify([ALICE.userId]);
    expect(started()).toHaveLength(2);
  });

  it("waits no longer than the batch's minute, whatever the event says", () => {
    expect(flushDelayMs(NOW + 60_000, NOW)).toBe(60_000);
    expect(flushDelayMs(NOW + 20_000, NOW)).toBe(20_000);
    expect(flushDelayMs(NOW + 3_600_000, NOW)).toBe(60_000);
    expect(flushDelayMs(NOW - 5, NOW)).toBe(0);
    expect(flushDelayMs(undefined, NOW)).toBe(0);
  });

  it("sends at once when the flush can't be started", async () => {
    aliceWrote();
    lambdaMock.on(InvokeCommand).rejects(new Error("throttled"));
    await notify([ALICE.userId]);
    expect(sent()).toEqual([[ALICE_PHONE, "*#proyecto-x* · Bob\n¿Revisaste el PR?"]]);
  });

  it("only writes inside the 24 hours since they last wrote; the rest is counted as missed", async () => {
    expect(remoteWindowOpen({ lastInboundAt: NOW - 60_000 }, NOW)).toBe(true);
    expect(remoteWindowOpen({ lastInboundAt: NOW - WHATSAPP_WINDOW_MS }, NOW)).toBe(false);
    // Too close to the end for a message sent a minute later.
    expect(
      remoteWindowOpen({ lastInboundAt: NOW - WHATSAPP_WINDOW_MS + WINDOW_MARGIN_MS }, NOW),
    ).toBe(false);
    expect(remoteWindowOpen({}, NOW)).toBe(false);

    // Never wrote to the number.
    expect(await notify([ALICE.userId])).toEqual({ queued: 0, skipped: 1 });
    aliceWrote(WHATSAPP_WINDOW_MS + 1, { missed: 1 });
    await notify([ALICE.userId]);
    expect(rows.get(`remote#${ALICE.userId}`)).toMatchObject({ missed: 2 });
    expect(started()).toEqual([]);
    expect(sent()).toEqual([]);
  });

  it("sends nothing to someone who paused, who isn't linked, or while the bridge is off", async () => {
    aliceWrote(60_000, { paused: true });
    expect(await notify([ALICE.userId, BOB.userId])).toEqual({ queued: 0, skipped: 1 });
    aliceWrote();
    parameters["/slack/test/whatsapp-enabled"] = "false";
    resetWhatsAppConfig();
    expect(await notify([ALICE.userId])).toEqual({ queued: 0, skipped: 0 });
    expect(started()).toEqual([]);
    expect(rows.has(`batch#${ALICE.userId}`)).toBe(false);
  });

  it("takes Meta's word when it says the 24 hours are over (131047): closed, counted, not retried", async () => {
    aliceWrote();
    await notify([ALICE.userId]);
    fetchMock.mockResolvedValueOnce(
      new Response(JSON.stringify({ error: { code: 131047, message: "Re-engagement message" } }), {
        status: 400,
      }),
    );
    expect(await worker({ kind: "flush", userId: ALICE.userId })).toEqual({ sent: 0 });
    const state = rows.get(`remote#${ALICE.userId}`);
    expect(state).toMatchObject({ missed: 1 });
    expect(state).not.toHaveProperty("lastInboundAt");
    expect([...rows.keys()].filter((id) => id.startsWith("out#"))).toEqual([]);
  });

  it("logs ids and counts only: no text, no phone number, no token", async () => {
    aliceWrote();
    await notify([ALICE.userId]);
    await worker({ kind: "flush", userId: ALICE.userId });
    await worker(delivery(ALICE_PHONE, "pausa"));
    expect(logged()).toContain("whatsapp notifications sent");
    for (const secret of [TOKEN, ALICE_PHONE, "Revisaste", "proyecto-x"]) {
      expect(logged()).not.toContain(secret);
    }
  });
});

describe("the worker: a linked person writes to the number", () => {
  it("reads the commands, accents and capitals aside", () => {
    expect(parseCommand(" Pausa ")).toBe("pause");
    expect(parseCommand("REANUDAR.")).toBe("resume");
    expect(parseCommand("ayuda")).toBe("help");
    expect(parseCommand("?")).toBe("help");
    expect(parseCommand("pausa el deploy")).toBeNull();
    expect(parseCommand(undefined)).toBeNull();
  });

  it("reopens their window and answers; nothing is posted in any channel", async () => {
    vi.setSystemTime(NOW + 5_000);
    expect(await worker(delivery(ALICE_PHONE, "ayuda"))).toEqual({
      posted: 0,
      duplicates: 0,
      discarded: 0,
      remote: 1,
    });
    expect(rows.get(`remote#${ALICE.userId}`)).toMatchObject({ lastInboundAt: NOW + 5_000 });
    expect(sent()).toHaveLength(1);
    expect(sent()[0]?.[0]).toBe(ALICE_PHONE);
    expect(sent()[0]?.[1]).toContain("*pausa*");
    const written = ddbMock.commandCalls(PutCommand).map((call) => call.args[0].input.TableName);
    expect(written).toEqual([TABLE]); // the claim of its wamid, and nothing else
    // From now on notifications reach them.
    expect(await notify([ALICE.userId])).toEqual({ queued: 1, skipped: 0 });
  });

  it("pauses and resumes", async () => {
    await worker(delivery(ALICE_PHONE, "Pausa", "wamid.IN1"));
    expect(rows.get(`remote#${ALICE.userId}`)).toMatchObject({ paused: true });
    expect(sent()[0]?.[1]).toContain("Avisos en pausa");
    expect(await notify([ALICE.userId])).toEqual({ queued: 0, skipped: 1 });
    await worker(delivery(ALICE_PHONE, "reanudar", "wamid.IN2"));
    expect(rows.get(`remote#${ALICE.userId}`)).toMatchObject({ paused: false });
    expect(await notify([ALICE.userId])).toEqual({ queued: 1, skipped: 0 });
  });

  it("tells them how many notifications they missed, once", async () => {
    aliceWrote(WHATSAPP_WINDOW_MS + 1, { missed: 3 });
    await worker(delivery(ALICE_PHONE, "hola", "wamid.IN1"));
    expect(sent()[0]?.[1]).toContain("3 avisos");
    expect(sent()[0]?.[1]).toContain("*#canal tu mensaje*");
    await worker(delivery(ALICE_PHONE, "hola otra vez", "wamid.IN2"));
    expect(sent()[1]?.[1]).not.toContain("avisos que no");
  });

  it("handles Meta's retry of the same message once", async () => {
    await worker(delivery(ALICE_PHONE, "pausa"));
    ddbMock
      .on(PutCommand, { TableName: TABLE })
      .rejects(new ConditionalCheckFailedException({ message: "exists", $metadata: {} }));
    expect(await worker(delivery(ALICE_PHONE, "pausa"))).toMatchObject({ duplicates: 1 });
    expect(sent()).toHaveLength(1);
  });

  it("keeps the command when the answer can't be sent", async () => {
    fetchMock.mockRejectedValueOnce(new Error("network"));
    expect(await worker(delivery(ALICE_PHONE, "pausa"))).toMatchObject({ remote: 1 });
    expect(rows.get(`remote#${ALICE.userId}`)).toMatchObject({ paused: true });
  });
});

describe("the worker: an answer from WhatsApp is posted in the right conversation", () => {
  const MESSAGES = "slack-test-messages";
  const proyecto: Channel = {
    ...privateRow("ch_proyecto-x", BOB.userId, [ALICE.userId, BOB.userId]),
    slug: "proyecto-x",
  };
  const ventas: Channel = { ...privateRow("ch_ventas", BOB.userId, [BOB.userId]), slug: "ventas" };
  const dm = dmRow(ALICE.userId, BOB.userId);
  const customer: Channel = {
    ...privateRow("wa_customer", "whatsapp", [ALICE.userId]),
    whatsapp: { waId: CUSTOMER, phoneNumberId: OUR_NUMBER, lastInboundAt: NOW },
  };
  /** The notification Alice got as WhatsApp message `wamid`, about these messages. */
  const notified = (
    wamid: string,
    items: Array<{ channelId: string; sk: string; threadSk?: string }>,
    to = ALICE.userId,
  ) => rows.set(`out#${wamid}`, { id: `out#${wamid}`, to, items });
  /** What was stored in the messages table. */
  const stored = () => [
    ...ddbMock
      .commandCalls(PutCommand)
      .map((call) => call.args[0].input)
      .filter((input) => input.TableName === MESSAGES)
      .map((input) => input.Item as Message),
    ...ddbMock
      .commandCalls(TransactWriteCommand)
      .flatMap((call) => call.args[0].input.TransactItems ?? [])
      .filter((item) => item.Put?.TableName === MESSAGES)
      .map((item) => item.Put?.Item as Message),
  ];
  /** Texts the bot answered with (the read mark is not one). */
  const answers = () =>
    fetchMock.mock.calls
      .map(([, init]) => JSON.parse(String((init as RequestInit).body)) as Record<string, unknown>)
      .filter((body) => body.type === "text")
      .map((body) => (body.text as { body: string }).body);
  const readMarks = () =>
    fetchMock.mock.calls
      .map(([, init]) => JSON.parse(String((init as RequestInit).body)) as Record<string, unknown>)
      .filter((body) => body.status === "read")
      .map((body) => body.message_id);

  beforeEach(() => {
    aliceWrote();
    mockChannels(GENERAL, proyecto, ventas, dm, customer);
    ddbMock
      .on(ScanCommand, { TableName: "slack-test-channels" })
      .resolves({ Items: [GENERAL, proyecto, ventas, dm, customer] });
    ddbMock.on(ScanCommand, { TableName: "slack-test-users" }).resolves({
      Items: [
        { userId: ALICE.userId, email: ALICE.email, displayName: "Alice Liddell" },
        { userId: BOB.userId, email: BOB.email, displayName: "Bob Esponja" },
      ],
    });
    ddbMock.on(GetCommand, { TableName: "slack-test-users" }).resolves({});
    ddbMock.on(GetCommand, { TableName: MESSAGES }).resolves({});
    ddbMock.on(QueryCommand).resolves({ Items: [] });
    ddbMock.on(PutCommand, { TableName: MESSAGES }).resolves({});
    ddbMock.on(TransactWriteCommand).resolves({});
    ddbMock.on(UpdateCommand, { TableName: "slack-test-channels" }).resolves({});
  });

  it("reads which message a reply answers (context.id) from Meta's delivery", () => {
    const body = JSON.parse(delivery(ALICE_PHONE, "ok", "wamid.IN1", "wamid.OUT9").body) as unknown;
    expect(parseWebhook(body).messages[0]).toMatchObject({
      wamid: "wamid.IN1",
      text: "ok",
      quotedWamid: "wamid.OUT9",
    });
    const plain = JSON.parse(delivery(ALICE_PHONE, "ok").body) as unknown;
    expect(parseWebhook(plain).messages[0]).not.toHaveProperty("quotedWamid");
  });

  it("reads #channel and @person prefixes", () => {
    expect(parseAddress("#General  ya subí el build")).toEqual({
      kind: "channel",
      name: "general",
      text: "ya subí el build",
    });
    expect(parseAddress("@Bob.\nte llamo en 5")).toEqual({
      kind: "person",
      name: "bob",
      text: "te llamo en 5",
    });
    expect(parseAddress("#general")).toMatchObject({ text: "" });
    expect(parseAddress("hola #general")).toBeNull();
    expect(parseAddress("# general hola")).toBeNull();
  });

  it("a swipe on a notification posts in its conversation, as them, marked via WhatsApp", async () => {
    notified("wamid.OUT1", [{ channelId: proyecto.channelId, sk: "0001#m1" }]);
    expect(
      await worker(delivery(ALICE_PHONE, "Sí, ya lo aprobé", "wamid.IN1", "wamid.OUT1")),
    ).toMatchObject({ remote: 1, posted: 0 });
    expect(stored()).toEqual([
      expect.objectContaining({
        channelId: proyecto.channelId,
        userId: ALICE.userId,
        userEmail: ALICE.email,
        text: "Sí, ya lo aprobé",
        attachments: [],
        via: "whatsapp",
        clientId: "wa:wamid.IN1",
      }),
    ]);
    expect(stored()[0]).not.toHaveProperty("parentSk");
    // Their blue ticks say it was posted; no words.
    expect(readMarks()).toEqual(["wamid.IN1"]);
    expect(answers()).toEqual([]);
  });

  it("an answer to a thread's notification stays in that thread", async () => {
    notified("wamid.OUT1", [
      { channelId: proyecto.channelId, sk: "thread#0001#p1#0002#r1", threadSk: "0001#p1" },
    ]);
    ddbMock
      .on(GetCommand, { TableName: MESSAGES })
      .resolves({ Item: { messageId: "p1", sk: "0001#p1", replyCount: 1, replyUserIds: [] } });
    await worker(delivery(ALICE_PHONE, "de acuerdo", "wamid.IN1", "wamid.OUT1"));
    expect(stored()).toHaveLength(1);
    expect(stored()[0]).toMatchObject({ parentId: "p1", parentSk: "0001#p1", via: "whatsapp" });
    expect(stored()[0]?.sk.startsWith("thread#0001#p1#")).toBe(true);
  });

  it("#channel and @person start a conversation; a unique beginning of the name is enough", async () => {
    await worker(delivery(ALICE_PHONE, "#general ya subí el build", "wamid.IN1"));
    await worker(delivery(ALICE_PHONE, "#proy ¿lo vemos mañana?", "wamid.IN2"));
    await worker(delivery(ALICE_PHONE, "@bobesponja te llamo en 5", "wamid.IN3"));
    await worker(delivery(ALICE_PHONE, "@bob y otra cosa", "wamid.IN4"));
    expect(stored().map((m) => [m.channelId, m.text])).toEqual([
      [GENERAL.channelId, "ya subí el build"],
      [proyecto.channelId, "¿lo vemos mañana?"],
      [dm.channelId, "te llamo en 5"],
      [dm.channelId, "y otra cosa"],
    ]);
    expect(answers()).toEqual([]);
  });

  it("posts nothing without a destination, and says how to give one", async () => {
    await worker(delivery(ALICE_PHONE, "ya subí el build", "wamid.IN1"));
    await worker(delivery(ALICE_PHONE, "#general", "wamid.IN2"));
    expect(stored()).toEqual([]);
    expect(answers()).toEqual([HOW_TO_ADDRESS, HOW_TO_ADDRESS]);
    expect(readMarks()).toEqual([]);
  });

  it("posts nothing in a channel that isn't found or that they aren't in, and lists theirs", async () => {
    await worker(delivery(ALICE_PHONE, "#ventas hola", "wamid.IN1"));
    await worker(delivery(ALICE_PHONE, "@carla hola", "wamid.IN2"));
    expect(stored()).toEqual([]);
    expect(answers()[0]).toContain("No encuentro el canal #ventas");
    expect(answers()[0]).toContain("#general, #proyecto-x");
    // Never the name of a channel they can't see, nor a customer's conversation.
    expect(answers()[0]).not.toContain("wa_customer");
    expect(answers()[1]).toBe("No encuentro a @carla.");
  });

  it("asks for a destination when the quoted notification is unknown, someone else's or groups several", async () => {
    await worker(delivery(ALICE_PHONE, "ok", "wamid.IN1", "wamid.OLD"));
    notified("wamid.OUT2", [{ channelId: proyecto.channelId, sk: "0001#m1" }], BOB.userId);
    await worker(delivery(ALICE_PHONE, "ok", "wamid.IN2", "wamid.OUT2"));
    notified("wamid.OUT3", [
      { channelId: proyecto.channelId, sk: "0001#m1" },
      { channelId: dm.channelId, sk: "0002#m2" },
    ]);
    await worker(delivery(ALICE_PHONE, "ok", "wamid.IN3", "wamid.OUT3"));
    expect(stored()).toEqual([]);
    expect(answers().map((text) => text.slice(0, 20))).toEqual([
      "No sé a qué conversa",
      "No sé a qué conversa",
      "Ese aviso agrupa var",
    ]);
    // With the prefix, the same swipe goes where it says.
    await worker(delivery(ALICE_PHONE, "#proyecto-x ok", "wamid.IN4", "wamid.OUT3"));
    expect(stored().map((m) => m.channelId)).toEqual([proyecto.channelId]);
  });

  it("refuses a conversation they lost access to, an archived one and a customer's", async () => {
    notified("wamid.OUT1", [{ channelId: ventas.channelId, sk: "0001#m1" }]);
    await worker(delivery(ALICE_PHONE, "ok", "wamid.IN1", "wamid.OUT1"));
    mockChannels({ ...proyecto, archived: true });
    notified("wamid.OUT2", [{ channelId: proyecto.channelId, sk: "0001#m1" }]);
    await worker(delivery(ALICE_PHONE, "ok", "wamid.IN2", "wamid.OUT2"));
    mockChannels(customer);
    notified("wamid.OUT3", [{ channelId: customer.channelId, sk: "0001#m1" }]);
    await worker(delivery(ALICE_PHONE, "ok", "wamid.IN3", "wamid.OUT3"));
    expect(stored()).toEqual([]);
    expect(answers()).toEqual([
      "Ya no puedes escribir en esa conversación (no existe o se archivó).",
      "Ya no puedes escribir en esa conversación (no existe o se archivó).",
      "Las conversaciones con clientes se responden desde la app por ahora.",
    ]);
  });

  it("stores nothing twice when the same WhatsApp message is processed again", async () => {
    ddbMock
      .on(QueryCommand, { TableName: MESSAGES })
      .resolves({ Items: [{ clientId: "wa:wamid.IN1", userId: ALICE.userId, messageId: "m9" }] });
    await worker(delivery(ALICE_PHONE, "#general hola", "wamid.IN1"));
    expect(stored()).toEqual([]);
    expect(readMarks()).toEqual(["wamid.IN1"]);
  });

  it("a quoted command is an answer, not a command; a bare one still is", async () => {
    notified("wamid.OUT1", [{ channelId: proyecto.channelId, sk: "0001#m1" }]);
    await worker(delivery(ALICE_PHONE, "pausa", "wamid.IN1", "wamid.OUT1"));
    expect(stored().map((m) => m.text)).toEqual(["pausa"]);
    expect(rows.get(`remote#${ALICE.userId}`)).not.toHaveProperty("paused");
  });

  it("still logs no text and no number", async () => {
    await worker(delivery(ALICE_PHONE, "#general texto-privado-123", "wamid.IN1"));
    await worker(delivery(ALICE_PHONE, "texto-privado-456", "wamid.IN2"));
    expect(logged()).toContain("message stored");
    for (const secret of [TOKEN, ALICE_PHONE, "texto-privado"]) {
      expect(logged()).not.toContain(secret);
    }
  });
});

describe("RC-4: what was missed, the nudge and failed notifications", () => {
  /** Every body sent to Meta's messages endpoint. */
  const bodies = () =>
    fetchMock.mock.calls.map(
      ([, init]) => JSON.parse(String((init as RequestInit).body)) as Record<string, unknown>,
    );
  const templates = () => bodies().filter((body) => body.type === "template");
  const failed = (wamid: string, code: number) => ({
    body: JSON.stringify({
      object: "whatsapp_business_account",
      entry: [
        {
          id: "1999405527699760",
          changes: [
            {
              field: "messages",
              value: {
                messaging_product: "whatsapp",
                metadata: { display_phone_number: "14406911446", phone_number_id: OUR_NUMBER },
                statuses: [{ id: wamid, status: "failed", errors: [{ code }] }],
              },
            },
          ],
        },
      ],
    }),
  });

  it("says where the missed notifications were, the next time they write", async () => {
    aliceWrote(WHATSAPP_WINDOW_MS + 1);
    await notify([ALICE.userId], notice({ where: "#proyecto-x" }));
    await notify([ALICE.userId], notice({ where: "#proyecto-x" }));
    await notify([ALICE.userId], notice({ where: "Bob" }));
    expect(sent()).toEqual([]);
    await worker(delivery(ALICE_PHONE, "ayuda"));
    expect(sent()[0]?.[1]).toContain("hubo 3 avisos que no te llegaron (#proyecto-x, Bob)");
    expect(rows.get(`remote#${ALICE.userId}`)).not.toHaveProperty("missedIn");
  });

  it("near the end of the 24 hours, a notification says how to keep them open", async () => {
    aliceWrote(WHATSAPP_WINDOW_MS - 2 * 60 * 60_000);
    await notify([ALICE.userId]);
    await worker({ kind: "flush", userId: ALICE.userId });
    expect(sent()[0]?.[1]).toBe(`*#proyecto-x* · Bob\n¿Revisaste el PR?\n\n${KEEP_RECEIVING}`);
    // With hours to spare, it doesn't.
    aliceWrote();
    await notify([ALICE.userId]);
    await worker({ kind: "flush", userId: ALICE.userId });
    expect(sent()[1]?.[1]).not.toContain(KEEP_RECEIVING);
  });

  it("counts a notification Meta reports as failed, and closes the window on 131047", async () => {
    aliceWrote();
    await notify([ALICE.userId], notice({ where: "#proyecto-x" }));
    await worker({ kind: "flush", userId: ALICE.userId });
    await worker(failed("wamid.OUT1", 131026));
    expect(rows.get(`remote#${ALICE.userId}`)).toMatchObject({
      missed: 1,
      lastInboundAt: NOW - 60_000,
    });
    await worker(failed("wamid.OUT1", 131047));
    const state = rows.get(`remote#${ALICE.userId}`);
    expect(state).toMatchObject({ missed: 2 });
    expect(state).not.toHaveProperty("lastInboundAt");
    // A failed message that isn't one of our notifications changes nothing.
    await worker(failed("wamid.UNKNOWN", 131026));
    expect(rows.get(`remote#${ALICE.userId}`)).toMatchObject({ missed: 2 });
  });

  it("sends no template unless one is configured", async () => {
    aliceWrote(WHATSAPP_WINDOW_MS + 1);
    await notify([ALICE.userId]);
    parameters["/mindfultech/meta/nudge-template"] = "none";
    resetRemote();
    await notify([ALICE.userId]);
    expect(bodies()).toEqual([]);
  });

  it("nudges once per closed window with the approved template, and again after they wrote", async () => {
    parameters["/mindfultech/meta/nudge-template"] = "slack_mensajes_nuevos";
    aliceWrote(WHATSAPP_WINDOW_MS + 1);
    await notify([ALICE.userId]);
    await notify([ALICE.userId]);
    expect(templates()).toEqual([
      {
        messaging_product: "whatsapp",
        recipient_type: "individual",
        to: ALICE_PHONE,
        type: "template",
        template: { name: "slack_mensajes_nuevos", language: { code: "es" } },
      },
    ]);
    // Paused: never.
    rows.set(`remote#${BOB.userId}`, { id: `remote#${BOB.userId}`, paused: true });
    // They write (the window reopens), it closes again: one more.
    await worker(delivery(ALICE_PHONE, "ayuda"));
    vi.setSystemTime(Date.now() + WHATSAPP_WINDOW_MS + 1);
    parameters["/mindfultech/meta/nudge-template"] = "slack_mensajes_nuevos:es_EC";
    resetRemote();
    await notify([ALICE.userId]);
    expect(templates()).toHaveLength(2);
    expect(templates()[1]).toMatchObject({
      template: { name: "slack_mensajes_nuevos", language: { code: "es_EC" } },
    });
  });
});

describe("RC-4: photos, voice notes and documents from WhatsApp", () => {
  const MESSAGES = "slack-test-messages";
  const proyecto: Channel = {
    ...privateRow("ch_proyecto-x", BOB.userId, [ALICE.userId, BOB.userId]),
    slug: "proyecto-x",
  };
  /** A delivery of a message that carries a file. */
  const media = (
    type: string,
    file: Record<string, unknown>,
    opts: { id?: string; quoted?: string } = {},
  ) => ({
    body: JSON.stringify({
      object: "whatsapp_business_account",
      entry: [
        {
          id: "1999405527699760",
          changes: [
            {
              field: "messages",
              value: {
                messaging_product: "whatsapp",
                metadata: { display_phone_number: "14406911446", phone_number_id: OUR_NUMBER },
                contacts: [{ profile: { name: "Alice" }, wa_id: ALICE_PHONE }],
                messages: [
                  {
                    from: ALICE_PHONE,
                    id: opts.id ?? "wamid.IN1",
                    timestamp: String(Math.floor(Date.now() / 1000)),
                    type,
                    [type]: file,
                    ...(opts.quoted && { context: { id: opts.quoted } }),
                  },
                ],
              },
            },
          ],
        },
      ],
    }),
  });
  /** Meta's two steps for a file: its address by id, then its bytes. */
  const serveMedia = (mimeType: string, bytes: number, declared = bytes) =>
    fetchMock.mockImplementation((url: string, init?: RequestInit) => {
      if (String(url).includes("lookaside.test")) {
        expect((init?.headers as Record<string, string>).authorization).toBe(`Bearer ${TOKEN}`);
        return Promise.resolve(new Response(new Uint8Array(bytes), { status: 200 }));
      }
      if (init?.method === "POST") {
        return Promise.resolve(new Response(JSON.stringify({ messages: [{ id: "wamid.OUT" }] })));
      }
      return Promise.resolve(
        new Response(
          JSON.stringify({
            url: "https://lookaside.test/file",
            mime_type: mimeType,
            file_size: declared,
          }),
        ),
      );
    });
  const stored = () =>
    ddbMock
      .commandCalls(TransactWriteCommand)
      .flatMap((call) => call.args[0].input.TransactItems ?? [])
      .filter((item) => item.Put?.TableName === MESSAGES)
      .map((item) => item.Put?.Item as Message)
      .concat(
        ddbMock
          .commandCalls(PutCommand)
          .map((call) => call.args[0].input)
          .filter((input) => input.TableName === MESSAGES)
          .map((input) => input.Item as Message),
      );
  const texts = () =>
    fetchMock.mock.calls
      .filter(([, init]) => (init as RequestInit | undefined)?.method === "POST")
      .map(([, init]) => JSON.parse(String((init as RequestInit).body)) as Record<string, unknown>)
      .filter((body) => body.type === "text")
      .map((body) => (body.text as { body: string }).body);

  beforeEach(() => {
    aliceWrote();
    mockChannels(GENERAL, proyecto);
    ddbMock
      .on(ScanCommand, { TableName: "slack-test-channels" })
      .resolves({ Items: [GENERAL, proyecto] });
    ddbMock.on(GetCommand, { TableName: "slack-test-users" }).resolves({});
    ddbMock.on(GetCommand, { TableName: MESSAGES }).resolves({});
    ddbMock.on(QueryCommand).resolves({ Items: [] });
    ddbMock.on(PutCommand, { TableName: MESSAGES }).resolves({});
    ddbMock.on(TransactWriteCommand).resolves({});
    ddbMock.on(UpdateCommand, { TableName: "slack-test-channels" }).resolves({});
  });

  it("reads a file's id, type, name and caption from Meta's delivery", () => {
    const body = JSON.parse(
      media("document", {
        id: "MEDIA1",
        mime_type: "application/pdf",
        filename: "c.pdf",
        caption: "#general va",
      }).body,
    ) as unknown;
    expect(parseWebhook(body).messages[0]).toMatchObject({
      type: "document",
      media: { id: "MEDIA1", mimeType: "application/pdf", filename: "c.pdf" },
      caption: "#general va",
    });
    expect(parseWebhook(body).messages[0]).not.toHaveProperty("text");
  });

  it("a photo with '#channel text' under it is posted there with the photo attached", async () => {
    serveMedia("image/jpeg", 1234);
    await worker(
      media("image", { id: "MEDIA1", mime_type: "image/jpeg", caption: "#general mira esto" }),
    );
    const put = s3Mock.commandCalls(PutObjectCommand)[0]?.args[0].input;
    expect(put).toMatchObject({ Bucket: "slack-test-attachments", ContentType: "image/jpeg" });
    expect(put?.Key).toMatch(
      new RegExp(`^attachments/${GENERAL.channelId}/wa-[0-9A-Z]+-foto\\.jpg$`),
    );
    expect(stored()).toHaveLength(1);
    expect(stored()[0]).toMatchObject({
      channelId: GENERAL.channelId,
      userId: ALICE.userId,
      text: "mira esto",
      via: "whatsapp",
      attachments: [{ key: put?.Key, name: "foto.jpg", size: 1234, contentType: "image/jpeg" }],
    });
    expect(texts()).toEqual([]);
  });

  it("a voice note sent as an answer to a notification lands in that conversation", async () => {
    rows.set("out#wamid.OUT1", {
      id: "out#wamid.OUT1",
      to: ALICE.userId,
      items: [{ channelId: proyecto.channelId, sk: "0001#m1" }],
    });
    serveMedia("audio/ogg; codecs=opus", 500);
    await worker(
      media(
        "audio",
        { id: "MEDIA2", mime_type: "audio/ogg; codecs=opus", voice: true },
        { quoted: "wamid.OUT1" },
      ),
    );
    expect(stored()[0]).toMatchObject({
      channelId: proyecto.channelId,
      text: "",
      attachments: [{ name: "nota-de-voz.ogg", size: 500, contentType: "audio/ogg" }],
    });
  });

  it("downloads nothing for a file with no destination", async () => {
    serveMedia("image/jpeg", 10);
    await worker(media("image", { id: "MEDIA1", mime_type: "image/jpeg" }));
    expect(s3Mock.commandCalls(PutObjectCommand)).toHaveLength(0);
    expect(stored()).toEqual([]);
    expect(texts()).toEqual([HOW_TO_ADDRESS]);
    expect(fetchMock.mock.calls.some(([url]) => String(url).includes("lookaside"))).toBe(false);
  });

  it("posts nothing when the file is too large or can't be downloaded, and says so", async () => {
    serveMedia("video/mp4", 10, MAX_WHATSAPP_MEDIA_BYTES + 1);
    await worker(
      media("video", { id: "MEDIA1", mime_type: "video/mp4", caption: "#general demo" }),
    );
    fetchMock.mockImplementation((url: string, init?: RequestInit) =>
      Promise.resolve(
        init?.method === "POST"
          ? new Response(JSON.stringify({ messages: [{ id: "wamid.OUT" }] }))
          : new Response(JSON.stringify({ error: { code: 100, message: "gone" } }), {
              status: 400,
            }),
      ),
    );
    await worker(
      media(
        "image",
        { id: "MEDIA2", mime_type: "image/jpeg", caption: "#general x" },
        { id: "wamid.IN2" },
      ),
    );
    expect(stored()).toEqual([]);
    expect(s3Mock.commandCalls(PutObjectCommand)).toHaveLength(0);
    expect(texts()[0]).toContain("demasiado grande");
    expect(texts()[1]).toContain("No pude descargar");
  });

  it("says what it can post when the message is neither text nor a file", async () => {
    await worker(media("location", { latitude: 1, longitude: 2 }));
    expect(stored()).toEqual([]);
    expect(texts()[0]).toContain("solo texto, fotos, notas de voz");
  });
});
