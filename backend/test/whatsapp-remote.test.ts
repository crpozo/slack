import { InvokeCommand, LambdaClient } from "@aws-sdk/client-lambda";
import { GetParameterCommand, ParameterNotFound, SSMClient } from "@aws-sdk/client-ssm";
import {
  DeleteCommand,
  GetCommand,
  PutCommand,
  ScanCommand,
  UpdateCommand,
} from "@aws-sdk/lib-dynamodb";
import { WHATSAPP_WINDOW_MS, type Channel, type Message } from "@mindfultech/shared";
import { mockClient } from "aws-sdk-client-mock";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { handler as worker } from "../src/handlers/whatsapp-worker";
import { resetWhatsAppConfig } from "../src/lib/whatsapp";
import {
  BATCH_SECONDS,
  flushDelayMs,
  formatBatch,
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
import { ALICE, BOB, ddbMock, dmRow, GENERAL, privateRow, resetMocks } from "./helpers";

const ssmMock = mockClient(SSMClient);
const lambdaMock = mockClient(LambdaClient);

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
const delivery = (from: string, text: string, id = "wamid.IN1") => ({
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
    } else if (expression.startsWith("SET paused")) {
      row.paused = values[":paused"];
    } else if (expression.startsWith("ADD missed")) {
      row.missed = ((old.missed as number) ?? 0) + (values[":n"] as number);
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
      body: "¿Revisaste el PR?",
    });
    const dm = dmRow(ALICE.userId, BOB.userId);
    expect(remoteNotice(dm, message({ channelId: dm.channelId }), "Bob").head).toBe("*Bob* (DM)");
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
    expect(sent()[0]?.[1]).toContain("próxima versión");
    await worker(delivery(ALICE_PHONE, "hola otra vez", "wamid.IN2"));
    expect(sent()[1]?.[1]).not.toContain("avisos que no");
  });

  it("handles Meta's retry of the same message once", async () => {
    await worker(delivery(ALICE_PHONE, "pausa"));
    const { ConditionalCheckFailedException } = await import("@aws-sdk/client-dynamodb");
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
