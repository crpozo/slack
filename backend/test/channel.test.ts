import { ConditionalCheckFailedException } from "@aws-sdk/client-dynamodb";
import {
  CognitoIdentityProviderClient,
  ListUsersCommand,
} from "@aws-sdk/client-cognito-identity-provider";
import {
  BatchGetCommand,
  BatchWriteCommand,
  DeleteCommand,
  GetCommand,
  PutCommand,
  QueryCommand,
  ScanCommand,
  UpdateCommand,
  TransactWriteCommand,
} from "@aws-sdk/lib-dynamodb";
import { dmChannelId, type ChannelListEvent, compareIds } from "@mindfultech/shared";
import { mockClient } from "aws-sdk-client-mock";
import { beforeEach, describe, expect, it } from "vitest";
import { handler } from "../src/handlers/channel";
import {
  ALICE,
  apiMock,
  BOB,
  ddbMock,
  dmRow,
  mockChannels,
  privateRow,
  resetMocks,
  sentEvents,
  wsEvent,
} from "./helpers";

const general = {
  channelId: "ch_general",
  name: "general",
  type: "public",
  createdBy: "system",
  createdAt: 1,
  archived: false,
};
const archived = {
  channelId: "ch_old",
  name: "old",
  type: "public",
  createdBy: "x",
  createdAt: 2,
  archived: true,
};
const foreignDm = {
  channelId: dmChannelId("user-x", "user-y"),
  name: "dm",
  type: "dm",
  createdBy: "user-x",
  createdAt: 3,
  archived: false,
  members: ["user-x", "user-y"],
};
const cognitoMock = mockClient(CognitoIdentityProviderClient);

const connections = [
  { connectionId: "conn-alice", userId: ALICE.userId },
  { connectionId: "conn-bob", userId: BOB.userId },
];

function mockScans(channels: object[]) {
  ddbMock.on(ScanCommand, { TableName: "slack-test-channels" }).resolves({ Items: channels });
  ddbMock.on(ScanCommand, { TableName: "slack-test-connections" }).resolves({ Items: connections });
}

/** BatchGets that check invitees exist (not the guest-role lookups). */
const existenceLookups = () =>
  ddbMock
    .commandCalls(BatchGetCommand)
    .filter(
      (c) => c.args[0].input.RequestItems?.["slack-test-users"]?.ProjectionExpression === "userId",
    );

/** Phase 63: member changes are a transaction: the list, then the system line. */
const memberWrites = () =>
  ddbMock.commandCalls(TransactWriteCommand).map((c) => c.args[0].input.TransactItems!);

describe("channel", () => {
  beforeEach(() => {
    resetMocks();
    // `users` lookups: nobody is a guest unless a test says so.
    ddbMock.on(BatchGetCommand).resolves({ Responses: {} });
    ddbMock.on(QueryCommand).resolves({ Items: [] }); // no unread messages
    // Everyone's Cognito account exists unless a test says otherwise.
    cognitoMock.reset();
    cognitoMock.on(ListUsersCommand).resolves({ Users: [{ Username: "x" }] });
  });

  it("list returns visible channels only to the sender, archived ones included", async () => {
    mockScans([general, archived, foreignDm]);

    const result = await handler(wsEvent("channel", { action: "channel", op: "list" }));

    expect(result.statusCode).toBe(200);
    // Archived channels stay listed (read-only, under "Archived"); someone else's DM doesn't.
    expect(sentEvents()).toEqual([
      ["conn-alice", { type: "channel.list", channels: [general, archived], unread: {} }],
    ]);
  });

  it("list counts unread messages from others after the caller's read mark", async () => {
    const read = { ...general, reads: { [ALICE.userId]: { sk: "100#a", at: 100 } } };
    const team = privateRow("ch_team", ALICE.userId, [ALICE.userId, BOB.userId]);
    mockScans([read, team]);
    // Newest first: two from Bob after Alice's mark.
    ddbMock
      .on(QueryCommand, {
        ExpressionAttributeValues: { ":c": "ch_general", ":from": "100#a\u0000" },
      })
      .resolves({ Items: [{ userId: BOB.userId }, { userId: BOB.userId }] });
    // No mark in ch_team: the last week counts, up to Alice's own latest message.
    ddbMock.on(QueryCommand, { ExpressionAttributeValues: { ":c": "ch_team" } }).resolves({
      Items: [{ userId: BOB.userId }, { userId: ALICE.userId }, { userId: BOB.userId }],
    });

    await handler(wsEvent("channel", { action: "channel", op: "list" }));

    const [[, event]] = sentEvents() as [[string, ChannelListEvent]];
    expect(event.unread).toEqual({ ch_general: 2, ch_team: 1 });
    const queries = ddbMock.commandCalls(QueryCommand).map((c) => c.args[0].input);
    expect(queries[0]).toMatchObject({ ScanIndexForward: false, Limit: 100 });
    const teamAfter = Number(String(queries[1]?.ExpressionAttributeValues?.[":from"]).slice(0, -1));
    expect(Date.now() - teamAfter).toBeGreaterThan(6 * 24 * 3600 * 1000);
  });

  it('never counts system lines ("X was removed…"): nothing to read (Phase 63)', async () => {
    const read = { ...general, reads: { [ALICE.userId]: { sk: "100#a", at: 100 } } };
    mockScans([read]);
    ddbMock.on(QueryCommand).resolves({
      Items: [
        { userId: BOB.userId },
        { userId: BOB.userId, kind: "system" },
        { userId: BOB.userId },
      ],
    });
    await handler(wsEvent("channel", { action: "channel", op: "list" }));
    const [[, event]] = sentEvents() as [[string, ChannelListEvent]];
    expect(event.unread).toEqual({ ch_general: 2 });
    expect(ddbMock.commandCalls(QueryCommand)[0]!.args[0].input).toMatchObject({
      ProjectionExpression: "userId, #kind",
      ExpressionAttributeNames: { "#kind": "kind" },
    });
  });

  it("never counts thread replies: they'd come back after every read (Phase 36)", async () => {
    const read = { ...general, reads: { [ALICE.userId]: { sk: "200#z", at: 200 } } };
    mockScans([read]);
    ddbMock.on(QueryCommand).resolves({ Items: [] });

    await handler(wsEvent("channel", { action: "channel", op: "list" }));

    const query = ddbMock.commandCalls(QueryCommand)[0]!.args[0].input;
    // From just after the mark up to where replies (`thread#…`) begin.
    expect(query.KeyConditionExpression).toBe("channelId = :c AND sk BETWEEN :from AND :before");
    expect(query.ExpressionAttributeValues).toMatchObject({
      ":from": "200#z\u0000",
      ":before": "thread#",
    });
    // The bounds as DynamoDB compares them: the mark itself and replies out, later messages in.
    const inRange = (sk: string) => sk >= "200#z\u0000" && sk <= "thread#";
    expect(inRange("200#z")).toBe(false);
    expect(inRange("200#za")).toBe(true);
    expect(inRange("201#a")).toBe(true);
    expect(inRange("thread#100#a#300#b")).toBe(false);
  });

  it("list still answers when an unread count fails", async () => {
    mockScans([general]);
    ddbMock.on(QueryCommand).rejects(new Error("throttled"));

    await handler(wsEvent("channel", { action: "channel", op: "list" }));

    expect(sentEvents()).toEqual([
      ["conn-alice", { type: "channel.list", channels: [general], unread: {} }],
    ]);
  });

  it("create makes channels private by default, with the creator as only member", async () => {
    mockScans([general]);
    ddbMock.on(PutCommand).resolves({});

    const result = await handler(
      wsEvent("channel", { action: "channel", op: "create", name: "secreto" }),
    );

    expect(result.statusCode).toBe(200);
    expect(ddbMock.commandCalls(PutCommand)[0]?.args[0].input.Item).toMatchObject({
      name: "secreto",
      type: "private",
      createdBy: ALICE.userId,
      members: [ALICE.userId],
    });
  });

  it("create stores a public channel when asked and broadcasts channel.list", async () => {
    mockScans([general]);
    ddbMock.on(PutCommand).resolves({});

    const result = await handler(
      wsEvent("channel", { action: "channel", op: "create", name: "dev", visibility: "public" }),
    );

    expect(result.statusCode).toBe(200);
    const put = ddbMock.commandCalls(PutCommand)[0]?.args[0].input;
    expect(put?.Item).toMatchObject({
      name: "dev",
      type: "public",
      createdBy: ALICE.userId,
      archived: false,
    });
    expect(put?.Item?.members).toBeUndefined();
    expect(put?.Item?.channelId).toMatch(/^ch_[0-9A-Z]{26}$/);
    expect(
      sentEvents()
        .map(([id, e]) => [id, e.type])
        .sort(([a], [b]) => compareIds(a ?? "", b ?? "")),
    ).toEqual([
      ["conn-alice", "channel.created"],
      ["conn-alice", "channel.list"],
      ["conn-bob", "channel.created"],
      ["conn-bob", "channel.list"],
    ]);
  });

  it("create answers its creator with channel.created and their requestId, before anything else", async () => {
    mockScans([general]);
    ddbMock.on(PutCommand).resolves({});

    await handler(
      wsEvent("channel", {
        action: "channel",
        op: "create",
        name: "NaturalVitality",
        requestId: "r1",
      }),
    );

    const [first, ...rest] = sentEvents();
    expect(first).toEqual([
      "conn-alice",
      {
        type: "channel.created",
        requestId: "r1",
        channel: expect.objectContaining({
          name: "NaturalVitality",
          type: "private",
          members: [ALICE.userId],
          projectStatus: "active",
        }),
      },
    ]);
    // Private: nobody else hears of it (Bob only gets his own, unchanged list).
    expect(rest.filter(([, e]) => e.type === "channel.created")).toEqual([]);
  });

  it("create still answers its creator when telling everyone else fails", async () => {
    ddbMock.on(ScanCommand, { TableName: "slack-test-channels" }).resolves({ Items: [general] });
    ddbMock
      .on(ScanCommand, { TableName: "slack-test-connections" })
      .rejects(new Error("throttled"));
    ddbMock.on(PutCommand).resolves({});

    const result = await handler(
      wsEvent("channel", { action: "channel", op: "create", name: "dev", requestId: "r2" }),
    );

    expect(result.statusCode).toBe(200);
    expect(sentEvents()).toEqual([
      ["conn-alice", expect.objectContaining({ type: "channel.created", requestId: "r2" })],
    ]);
  });

  it("create reports a failure to its creator with their requestId (never silence)", async () => {
    mockScans([general]);
    ddbMock.on(PutCommand).rejects(new Error("boom"));

    const result = await handler(
      wsEvent("channel", { action: "channel", op: "create", name: "dev", requestId: "r3" }),
    );

    expect(result.statusCode).toBe(500);
    expect(sentEvents()).toEqual([
      ["conn-alice", { type: "error", code: "INTERNAL_ERROR", requestId: "r3" }],
    ]);
  });

  it("create rejects a duplicate name", async () => {
    mockScans([general]);

    const result = await handler(
      wsEvent("channel", { action: "channel", op: "create", name: "general" }),
    );

    expect(result.statusCode).toBe(400);
    expect(ddbMock.commandCalls(PutCommand)).toHaveLength(0);
    expect(sentEvents()).toEqual([
      ["conn-alice", expect.objectContaining({ type: "error", code: "CHANNEL_NAME_TAKEN" })],
    ]);
  });

  it("create rejects names without letters or numbers, or with control characters", async () => {
    for (const name of ["!!!", "   ", "bad\u0007name", "x".repeat(41)]) {
      resetMocks();
      const result = await handler(wsEvent("channel", { action: "channel", op: "create", name }));
      expect(result.statusCode).toBe(400);
      expect(sentEvents()[0]?.[1]).toMatchObject({ code: "BAD_REQUEST" });
    }
  });

  it("create keeps the readable name and stores its slug", async () => {
    mockScans([general]);
    ddbMock.on(PutCommand).resolves({});

    await handler(wsEvent("channel", { action: "channel", op: "create", name: "  Diseño Web  " }));

    expect(ddbMock.commandCalls(PutCommand)[0]?.args[0].input.Item).toMatchObject({
      name: "Diseño Web",
      slug: "diseno-web",
    });
  });

  it("create treats names with the same slug as duplicates (old rows have no slug)", async () => {
    mockScans([general, { ...general, channelId: "ch_x", name: "Web Design", slug: "web-design" }]);
    for (const name of ["General", "web design", "WEB-DESIGN"]) {
      apiMock.resetHistory();
      const result = await handler(wsEvent("channel", { action: "channel", op: "create", name }));
      expect(result.statusCode).toBe(400);
      expect(sentEvents()[0]?.[1]).toMatchObject({ code: "CHANNEL_NAME_TAKEN" });
    }
    expect(ddbMock.commandCalls(PutCommand)).toHaveLength(0);
  });

  it("dm generates the same id regardless of who opens it", async () => {
    mockScans([general]);
    ddbMock.on(PutCommand).resolves({});

    await handler(wsEvent("channel", { action: "channel", op: "dm", withUserId: BOB.userId }));
    await handler(
      wsEvent(
        "channel",
        { action: "channel", op: "dm", withUserId: ALICE.userId },
        { user: BOB, connectionId: "conn-bob" },
      ),
    );

    const [first, second] = ddbMock.commandCalls(PutCommand).map((c) => c.args[0].input);
    expect(first?.Item?.channelId).toBe(dmChannelId(ALICE.userId, BOB.userId));
    expect(second?.Item?.channelId).toBe(first?.Item?.channelId);
    expect(first?.Item).toMatchObject({
      type: "dm",
      members: [ALICE.userId, BOB.userId].sort(compareIds),
    });
    expect(first?.ConditionExpression).toBe("attribute_not_exists(channelId)");
  });

  it("dm that already exists still broadcasts the list", async () => {
    const dm = {
      ...foreignDm,
      channelId: dmChannelId(ALICE.userId, BOB.userId),
      members: [ALICE.userId, BOB.userId],
    };
    mockScans([general, dm]);
    ddbMock
      .on(PutCommand)
      .rejects(new ConditionalCheckFailedException({ message: "exists", $metadata: {} }));

    const result = await handler(
      wsEvent("channel", { action: "channel", op: "dm", withUserId: BOB.userId }),
    );

    expect(result.statusCode).toBe(200);
    const lists = sentEvents().filter(
      (e): e is [string, ChannelListEvent] => e[1].type === "channel.list",
    );
    expect(lists.length).toBeGreaterThan(0);
    for (const [, event] of lists)
      expect(event.channels.map((c) => c.channelId)).toEqual(["ch_general", dm.channelId]);
  });

  it("dm acknowledges the open to the caller, after the list, with its requestId", async () => {
    mockScans([general]);
    ddbMock.on(PutCommand).resolves({});

    await handler(
      wsEvent("channel", { action: "channel", op: "dm", withUserId: BOB.userId, requestId: "r1" }),
    );

    const events = sentEvents();
    expect(events.at(-1)).toEqual([
      "conn-alice",
      {
        type: "channel.dm_opened",
        channelId: dmChannelId(ALICE.userId, BOB.userId),
        requestId: "r1",
      },
    ]);
    expect(events.slice(0, -1).some(([, e]) => e.type === "channel.list")).toBe(true);
    expect(cognitoMock.commandCalls(ListUsersCommand)[0]!.args[0].input).toMatchObject({
      UserPoolId: "us-east-1_TEST",
      Filter: `sub = "${BOB.userId}"`,
    });
  });

  it("dm with someone whose Cognito account was deleted: USER_NOT_FOUND, nothing created, their profile goes", async () => {
    mockScans([general]);
    cognitoMock.on(ListUsersCommand).resolves({ Users: [] });
    ddbMock.on(DeleteCommand).resolves({});

    const result = await handler(
      wsEvent("channel", { action: "channel", op: "dm", withUserId: BOB.userId, requestId: "r2" }),
    );

    expect(result.statusCode).toBe(400);
    expect(sentEvents()).toEqual([
      ["conn-alice", { type: "error", code: "USER_NOT_FOUND", requestId: "r2" }],
    ]);
    expect(ddbMock.commandCalls(PutCommand)).toHaveLength(0);
    // Cognito is the source of truth: the ghost profile is deleted at once.
    expect(ddbMock.commandCalls(DeleteCommand).map((c) => c.args[0].input)).toEqual([
      { TableName: "slack-test-users", Key: { userId: BOB.userId } },
    ]);
  });

  it("dm still opens when Cognito can't answer (a hiccup must not break DMs)", async () => {
    mockScans([general]);
    ddbMock.on(PutCommand).resolves({});
    cognitoMock.on(ListUsersCommand).rejects(new Error("throttled"));

    const result = await handler(
      wsEvent("channel", { action: "channel", op: "dm", withUserId: BOB.userId }),
    );

    expect(result.statusCode).toBe(200);
    expect(ddbMock.commandCalls(PutCommand)).toHaveLength(1);
  });

  it("a DM with yourself never asks Cognito", async () => {
    mockScans([general]);
    ddbMock.on(PutCommand).resolves({});

    await handler(wsEvent("channel", { action: "channel", op: "dm", withUserId: ALICE.userId }));

    expect(cognitoMock.commandCalls(ListUsersCommand)).toHaveLength(0);
    expect(ddbMock.commandCalls(PutCommand)).toHaveLength(1);
  });

  it("dm rejects user ids containing '_'", async () => {
    const result = await handler(
      wsEvent("channel", { action: "channel", op: "dm", withUserId: "a_b" }),
    );
    expect(result.statusCode).toBe(400);
    expect(ddbMock.commandCalls(PutCommand)).toHaveLength(0);
  });

  it("list includes private channels only for their members", async () => {
    const team = privateRow("ch_team", ALICE.userId, [ALICE.userId]);
    mockScans([general, team]);

    await handler(wsEvent("channel", { action: "channel", op: "list" }));
    await handler(
      wsEvent(
        "channel",
        { action: "channel", op: "list" },
        { user: BOB, connectionId: "conn-bob" },
      ),
    );

    const [alice, bob] = sentEvents() as Array<[string, ChannelListEvent]>;
    expect(alice?.[1].channels.map((c) => c.channelId)).toEqual(["ch_general", "ch_team"]);
    expect(bob?.[1].channels.map((c) => c.channelId)).toEqual(["ch_general"]);
  });

  it("create rejects a name already used by a private channel", async () => {
    mockScans([general, privateRow("ch_team", BOB.userId, [BOB.userId])]);
    const result = await handler(
      wsEvent("channel", { action: "channel", op: "create", name: "team", visibility: "public" }),
    );
    expect(result.statusCode).toBe(400);
    expect(sentEvents()[0]?.[1]).toMatchObject({ code: "CHANNEL_NAME_TAKEN" });
  });
});

describe("channel invite", () => {
  const invite = (userIds: string[], user = ALICE, channelId = "ch_team") =>
    handler(
      wsEvent(
        "channel",
        { action: "channel", op: "invite", channelId, userIds },
        { user, connectionId: user === ALICE ? "conn-alice" : "conn-bob" },
      ),
    );

  beforeEach(() => {
    resetMocks();
    ddbMock.on(BatchGetCommand).resolves({ Responses: {} });
    mockChannels(
      general as never,
      privateRow("ch_team", ALICE.userId, [ALICE.userId, "user-carol"]),
    );
    ddbMock.on(ScanCommand, { TableName: "slack-test-channels" }).resolves({ Items: [general] });
    ddbMock
      .on(ScanCommand, { TableName: "slack-test-connections" })
      .resolves({ Items: connections });
    ddbMock.on(BatchGetCommand).resolves({
      Responses: { "slack-test-users": [{ userId: BOB.userId }, { userId: "user-dave" }] },
    });
    ddbMock.on(UpdateCommand).resolves({});
  });

  it("lets the creator add existing users and broadcasts the new lists", async () => {
    const result = await invite([BOB.userId, BOB.userId, "user-dave"]);

    expect(result.statusCode).toBe(200);
    expect(existenceLookups()[0]?.args[0].input.RequestItems).toEqual({
      "slack-test-users": {
        Keys: [{ userId: BOB.userId }, { userId: "user-dave" }],
        ProjectionExpression: "userId",
      },
    });
    const [write, note] = memberWrites()[0]!;
    const update = write?.Update;
    expect(update?.Key).toEqual({ channelId: "ch_team" });
    expect(update?.ExpressionAttributeValues?.[":members"]).toEqual(
      [ALICE.userId, BOB.userId, "user-carol", "user-dave"].sort(compareIds),
    );
    // Only if nobody changed the list meanwhile (no lost invite), and still private.
    expect(update?.ConditionExpression).toBe("#type = :private AND members = :before");
    expect(update?.ExpressionAttributeValues?.[":before"]).toEqual([ALICE.userId, "user-carol"]);
    // Phase 63: one line for the people actually added, in the same transaction.
    expect(note?.Put?.Item).toMatchObject({
      channelId: "ch_team",
      kind: "system",
      system: { event: "members_added", userIds: [BOB.userId, "user-dave"], by: ALICE.userId },
    });
    expect(sentEvents().every(([, e]) => ["channel.list", "message.new"].includes(e.type))).toBe(
      true,
    );
    expect(sentEvents().some(([, e]) => e.type === "message.new")).toBe(true);
  });

  it("retries keys BatchGet left unprocessed once before accepting the invitees", async () => {
    ddbMock
      .on(BatchGetCommand)
      .resolvesOnce({
        Responses: { "slack-test-users": [{ userId: BOB.userId }] },
        UnprocessedKeys: { "slack-test-users": { Keys: [{ userId: "user-dave" }] } },
      })
      .resolvesOnce({ Responses: { "slack-test-users": [{ userId: "user-dave" }] } })
      .resolvesOnce({ Responses: { "slack-test-users": [] } }) // the system line's names
      .resolvesOnce({ Responses: { "slack-test-users": [] } }); // nobody is a guest

    const result = await invite([BOB.userId, "user-dave"]);

    expect(result.statusCode).toBe(200);
    const calls = existenceLookups();
    expect(calls).toHaveLength(2);
    expect(calls[1]?.args[0].input.RequestItems?.["slack-test-users"]?.Keys).toEqual([
      { userId: "user-dave" },
    ]);
    expect(memberWrites()).toHaveLength(1);
  });

  it("treats keys still unprocessed after the retry as unknown users", async () => {
    const unprocessed = { "slack-test-users": { Keys: [{ userId: "user-dave" }] } };
    ddbMock
      .on(BatchGetCommand)
      .resolvesOnce({ Responses: { "slack-test-users": [] }, UnprocessedKeys: unprocessed })
      .resolvesOnce({ Responses: { "slack-test-users": [] }, UnprocessedKeys: unprocessed });

    const result = await invite(["user-dave"]);

    expect(result.statusCode).toBe(400);
    expect(existenceLookups()).toHaveLength(2);
    expect(sentEvents()[0]?.[1]).toMatchObject({ code: "USER_NOT_FOUND" });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
  });

  it("answers FORBIDDEN to members who did not create the channel", async () => {
    mockChannels(privateRow("ch_team", ALICE.userId, [ALICE.userId, BOB.userId]));
    const result = await invite(["user-dave"], BOB);
    expect(result.statusCode).toBe(400);
    expect(sentEvents()[0]?.[1]).toMatchObject({ code: "FORBIDDEN" });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
  });

  it("hides the channel from non-members", async () => {
    const result = await invite(["user-dave"], BOB);
    expect(sentEvents()[0]?.[1]).toMatchObject({ code: "CHANNEL_NOT_FOUND" });
    expect(result.statusCode).toBe(400);
  });

  it("refuses unknown users", async () => {
    const result = await invite([BOB.userId, "user-ghost"]);
    expect(result.statusCode).toBe(400);
    expect(sentEvents()[0]?.[1]).toMatchObject({ code: "USER_NOT_FOUND" });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
  });

  it("refuses invitations to public channels", async () => {
    const result = await invite([BOB.userId], ALICE, "ch_general");
    expect(result.statusCode).toBe(400);
    expect(sentEvents()[0]?.[1]).toMatchObject({ code: "BAD_REQUEST" });
  });
});

describe("channel delete", () => {
  const remove = (channelId: string, user = ALICE) =>
    handler(
      wsEvent(
        "channel",
        { action: "channel", op: "delete", channelId },
        { user, connectionId: user === ALICE ? "conn-alice" : "conn-bob" },
      ),
    );
  const publicRow = {
    ...general,
    channelId: "ch_pub",
    name: "Pub",
    slug: "pub",
    createdBy: ALICE.userId,
  };
  const dm = dmRow(ALICE.userId, BOB.userId);
  const allConnections = [...connections, { connectionId: "conn-carol", userId: "user-carol" }];

  beforeEach(() => {
    resetMocks();
    mockChannels(general as never, publicRow as never, dm, {
      ...privateRow("ch_team", ALICE.userId, [ALICE.userId, BOB.userId]),
      slug: "team",
    });
    ddbMock
      .on(ScanCommand, { TableName: "slack-test-connections" })
      .resolves({ Items: allConnections });
    ddbMock.on(QueryCommand).resolves({ Items: [] });
    ddbMock.on(BatchWriteCommand).resolves({});
    ddbMock.on(DeleteCommand).resolves({});
  });

  it("deletes the creator's channel and its messages in batches of 25", async () => {
    const items = Array.from({ length: 30 }, (_, i) => ({ channelId: "ch_pub", sk: `${i}#x` }));
    // The messages; the media index (Phase 38) has nothing for this channel.
    ddbMock.on(QueryCommand).resolves({ Items: [] });
    ddbMock.on(QueryCommand, { TableName: "slack-test-messages" }).resolves({ Items: items });

    const result = await remove("ch_pub");

    expect(result.statusCode).toBe(200);
    const batches = ddbMock.commandCalls(BatchWriteCommand).map((c) => c.args[0].input);
    expect(batches.map((b) => b.RequestItems?.["slack-test-messages"]?.length)).toEqual([25, 5]);
    expect(batches[0]?.RequestItems?.["slack-test-messages"]?.[0]).toEqual({
      DeleteRequest: { Key: { channelId: "ch_pub", sk: "0#x" } },
    });
    expect(ddbMock.commandCalls(DeleteCommand)[0]?.args[0].input).toEqual({
      TableName: "slack-test-channels",
      Key: { channelId: "ch_pub" },
    });
    // Public: everyone hears about it.
    expect(sentEvents().map(([id]) => id)).toEqual(["conn-alice", "conn-bob", "conn-carol"]);
    expect(sentEvents()[0]?.[1]).toEqual({
      type: "channel.deleted",
      channelId: "ch_pub",
      by: ALICE.userId,
    });
  });

  it("retries messages BatchWrite left unprocessed", async () => {
    const items = [{ channelId: "ch_pub", sk: "1#a" }];
    // The messages; the media index (Phase 38) has nothing for this channel.
    ddbMock.on(QueryCommand).resolves({ Items: [] });
    ddbMock.on(QueryCommand, { TableName: "slack-test-messages" }).resolves({ Items: items });
    ddbMock
      .on(BatchWriteCommand)
      .resolvesOnce({
        UnprocessedItems: {
          "slack-test-messages": [{ DeleteRequest: { Key: items[0] } }],
        },
      })
      .resolves({});

    expect((await remove("ch_pub")).statusCode).toBe(200);
    expect(ddbMock.commandCalls(BatchWriteCommand)).toHaveLength(2);
  });

  it("keeps the channel when messages can't be deleted after retries", async () => {
    const items = [{ channelId: "ch_pub", sk: "1#a" }];
    // The messages; the media index (Phase 38) has nothing for this channel.
    ddbMock.on(QueryCommand).resolves({ Items: [] });
    ddbMock.on(QueryCommand, { TableName: "slack-test-messages" }).resolves({ Items: items });
    ddbMock.on(BatchWriteCommand).resolves({
      UnprocessedItems: { "slack-test-messages": [{ DeleteRequest: { Key: items[0] } }] },
    });

    expect((await remove("ch_pub")).statusCode).toBe(500);
    expect(ddbMock.commandCalls(BatchWriteCommand)).toHaveLength(3); // 1 + 2 retries
    expect(ddbMock.commandCalls(DeleteCommand)).toHaveLength(0);
    expect(sentEvents().map(([, e]) => e.type)).toEqual(["error"]);
  });

  it("lets either member delete a DM and only tells its members", async () => {
    const result = await remove(dm.channelId, BOB);

    expect(result.statusCode).toBe(200);
    expect(ddbMock.commandCalls(DeleteCommand)).toHaveLength(1);
    expect(sentEvents().map(([id, e]) => [id, e.type])).toEqual([
      ["conn-alice", "channel.deleted"],
      ["conn-bob", "channel.deleted"],
    ]);
  });

  it("only tells members of a private channel", async () => {
    await remove("ch_team");
    expect(sentEvents().map(([id]) => id)).toEqual(["conn-alice", "conn-bob"]);
  });

  it("lets any member delete legacy channels: no slug, or no creator", async () => {
    mockChannels(
      { ...publicRow, channelId: "ch_old", slug: undefined } as never,
      { ...publicRow, channelId: "ch_orphan", createdBy: "" } as never,
    );
    expect((await remove("ch_old", BOB)).statusCode).toBe(200);
    expect((await remove("ch_orphan", BOB)).statusCode).toBe(200);
    expect(ddbMock.commandCalls(DeleteCommand)).toHaveLength(2);
  });

  it("lets any member delete a channel whose creator no longer exists", async () => {
    mockChannels({ ...publicRow, createdBy: "user-gone" } as never);
    ddbMock.on(BatchGetCommand).resolves({ Responses: { "slack-test-users": [] } });

    expect((await remove("ch_pub", BOB)).statusCode).toBe(200);
  });

  it("still protects a current user's channel and #general, legacy or not", async () => {
    ddbMock.on(BatchGetCommand).resolves({
      Responses: { "slack-test-users": [{ userId: ALICE.userId }] },
    });
    expect((await remove("ch_pub", BOB)).statusCode).toBe(400);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    // ch_general has no slug (seeded before Phase 7) but stays protected.
    expect((await remove("ch_general", BOB)).statusCode).toBe(400);
    expect(ddbMock.commandCalls(DeleteCommand)).toHaveLength(0);
  });

  it("lets an admin delete #general (Phase 54), and only an admin", async () => {
    expect((await remove("ch_general", BOB)).statusCode).toBe(400);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    expect(ddbMock.commandCalls(DeleteCommand)).toHaveLength(0);

    expect((await remove("ch_general", { ...BOB, role: "admin" } as typeof BOB)).statusCode).toBe(
      200,
    );
    expect(ddbMock.commandCalls(DeleteCommand).at(-1)?.args[0].input.Key).toEqual({
      channelId: "ch_general",
    });
  });

  it("refuses #general, other people's channels and channels you can't see", async () => {
    expect((await remove("ch_general")).statusCode).toBe(400);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });

    ddbMock.on(BatchGetCommand).resolves({
      Responses: { "slack-test-users": [{ userId: ALICE.userId }] },
    });
    expect((await remove("ch_pub", BOB)).statusCode).toBe(400);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });

    mockChannels(privateRow("ch_secret", BOB.userId, [BOB.userId]));
    expect((await remove("ch_secret")).statusCode).toBe(400);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "CHANNEL_NOT_FOUND" });

    expect((await remove("ch_missing")).statusCode).toBe(400);
    expect(ddbMock.commandCalls(DeleteCommand)).toHaveLength(0);
    expect(ddbMock.commandCalls(BatchWriteCommand)).toHaveLength(0);
  });
});

describe("guests and channels", () => {
  beforeEach(() => {
    resetMocks();
    mockChannels(general as never, privateRow("ch_team", ALICE.userId, [ALICE.userId]));
    ddbMock.on(ScanCommand, { TableName: "slack-test-channels" }).resolves({ Items: [general] });
    ddbMock.on(ScanCommand, { TableName: "slack-test-connections" }).resolves({ Items: [] });
    // Bob is a guest.
    ddbMock.on(BatchGetCommand).resolves({
      Responses: { "slack-test-users": [{ userId: BOB.userId, role: "guest" }] },
    });
  });

  it("refuses a DM with a guest, but lets the creator invite one to a private channel (Phase 55)", async () => {
    await handler(wsEvent("channel", { action: "channel", op: "dm", withUserId: BOB.userId }));
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ type: "error", code: "FORBIDDEN" });
    expect(ddbMock.commandCalls(PutCommand)).toHaveLength(0);
    ddbMock.on(UpdateCommand).resolves({});
    await handler(
      wsEvent("channel", {
        action: "channel",
        op: "invite",
        channelId: "ch_team",
        userIds: [BOB.userId],
      }),
    );
    const update = memberWrites()[0]?.[0]?.Update;
    expect(update?.ExpressionAttributeValues?.[":members"]).toEqual(
      [ALICE.userId, BOB.userId].sort(compareIds),
    );
  });

  it("a guest may only list channels: creating, DMs, invites and settings are refused", async () => {
    const asGuest = { user: { ...BOB, role: "guest" }, connectionId: "conn-bob" };
    const bodies = [
      { action: "channel", op: "create", name: "x" },
      { action: "channel", op: "dm", withUserId: ALICE.userId },
      { action: "channel", op: "invite", channelId: "ch_team", userIds: [ALICE.userId] },
      { action: "channel", op: "remove", channelId: "ch_team", userId: ALICE.userId },
      { action: "channel", op: "update", channelId: "ch_team", topic: "mine" },
      { action: "channel", op: "delete", channelId: "ch_team" },
    ];
    for (const body of bodies) {
      await handler(wsEvent("channel", body, asGuest));
      expect(sentEvents().at(-1)).toEqual([
        "conn-bob",
        expect.objectContaining({ type: "error", code: "FORBIDDEN" }),
      ]);
    }
    expect(ddbMock.commandCalls(ScanCommand)).toHaveLength(0);
    expect(ddbMock.commandCalls(PutCommand)).toHaveLength(0);
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
  });
});

describe("channel rename", () => {
  const team = { ...privateRow("ch_team", ALICE.userId, [ALICE.userId, BOB.userId]), slug: "team" };
  const other = { ...privateRow("ch_web", BOB.userId, [BOB.userId]), name: "Web", slug: "web" };
  const rename = (channelId: string, name: string, user: object = ALICE) =>
    handler(
      wsEvent(
        "channel",
        { action: "channel", op: "rename", channelId, name },
        {
          user: user as typeof ALICE,
        },
      ),
    );

  beforeEach(() => {
    resetMocks();
    ddbMock
      .on(ScanCommand, { TableName: "slack-test-channels" })
      .resolves({ Items: [general, team, other] });
    ddbMock.on(ScanCommand, { TableName: "slack-test-connections" }).resolves({
      Items: [
        { connectionId: "conn-alice", userId: ALICE.userId },
        { connectionId: "conn-carol", userId: "user-carol" },
      ],
    });
    ddbMock
      .on(UpdateCommand)
      .resolves({ Attributes: { ...team, name: "Core Team", slug: "core-team" } });
  });

  it("the creator renames: name and slug change, the id stays, members hear channel.updated", async () => {
    await rename("ch_team", "Core Team");
    const input = ddbMock.commandCalls(UpdateCommand)[0]?.args[0].input;
    expect(input?.Key).toEqual({ channelId: "ch_team" });
    expect(input?.ExpressionAttributeValues).toEqual({
      ":name": "Core Team",
      ":slug": "core-team",
    });
    expect(sentEvents()).toEqual([
      ["conn-alice", expect.objectContaining({ type: "channel.updated" })],
    ]);
  });

  it("refuses a taken name, #general, and non-creators unless they're admins", async () => {
    await rename("ch_team", "web");
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "CHANNEL_NAME_TAKEN" });
    await rename("ch_general", "lobby");
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    await rename("ch_team", "Bobs", BOB);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);

    await rename("ch_team", "Core Team", { ...BOB, role: "admin" });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(1);
  });

  const update = (fields: object, user: object = ALICE, channelId = "ch_team") =>
    handler(
      wsEvent(
        "channel",
        { action: "channel", op: "update", channelId, ...fields },
        { user: user as typeof ALICE },
      ),
    );

  it("edits the topic and description (and the name) in one update", async () => {
    await update({ name: "Core Team", topic: "Ship it", description: "Launch prep.\nDaily." });
    const input = ddbMock.commandCalls(UpdateCommand)[0]?.args[0].input;
    expect(input?.ExpressionAttributeValues).toEqual({
      ":name": "Core Team",
      ":slug": "core-team",
      ":topic": "Ship it",
      ":description": "Launch prep.\nDaily.",
    });
    expect(sentEvents()).toEqual([
      ["conn-alice", expect.objectContaining({ type: "channel.updated" })],
    ]);
  });

  it("clears a topic with an empty string and leaves the name alone", async () => {
    await update({ name: team.name, topic: "" });
    const input = ddbMock.commandCalls(UpdateCommand)[0]?.args[0].input;
    expect(input?.UpdateExpression).toBe("SET #topic = :topic");
    expect(input?.ExpressionAttributeValues).toEqual({ ":topic": "" });
  });

  it("sets a project's priority (Phase 84): first, second, third, or none", async () => {
    await update({ priority: 1 }, BOB);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    await update({ priority: 2 });
    const input = ddbMock.commandCalls(UpdateCommand)[0]?.args[0].input;
    expect(input?.UpdateExpression).toBe("SET #priority = :priority");
    expect(input?.ExpressionAttributeValues).toEqual({ ":priority": 2 });
    // Out of range is refused; "none" on a channel without one writes nothing.
    ddbMock.resetHistory();
    await update({ priority: 9 });
    await update({ priority: 0 });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
  });

  it("moves a channel into or out of Marketing (Phase 80), for whoever may edit it", async () => {
    await update({ marketing: true }, BOB);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    await update({ marketing: true });
    const input = ddbMock.commandCalls(UpdateCommand)[0]?.args[0].input;
    expect(input?.UpdateExpression).toBe("SET #marketing = :marketing");
    expect(input?.ExpressionAttributeValues).toEqual({ ":marketing": true });
    // Already a regular channel: nothing to write.
    ddbMock.resetHistory();
    await update({ marketing: false });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
  });

  it("sets a channel's project status (Phase 81): any member, not only whoever may edit it", async () => {
    // Bob is in the channel but neither made it nor is an admin.
    await update({ projectStatus: "completed" }, BOB);
    expect(ddbMock.commandCalls(UpdateCommand)[0]?.args[0].input.ExpressionAttributeValues).toEqual(
      { ":projectStatus": "completed" },
    );
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ type: "channel.updated" });
    // With anything else in the same update, the usual rule stands.
    ddbMock.resetHistory();
    await update({ projectStatus: "standby", topic: "Mine now" }, BOB);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    // Someone outside a private channel can't tell it exists.
    await update({ projectStatus: "standby" }, { userId: "u-carol", email: "carol@example.com" });
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "CHANNEL_NOT_FOUND" });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
    await update({ projectStatus: "paused" });
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "BAD_REQUEST" });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
    await update({ projectStatus: "standby" });
    const input = ddbMock.commandCalls(UpdateCommand)[0]?.args[0].input;
    expect(input?.UpdateExpression).toBe("SET #projectStatus = :projectStatus");
    expect(input?.ExpressionAttributeValues).toEqual({ ":projectStatus": "standby" });
    // A channel with no status stored is active already: nothing to write.
    ddbMock.resetHistory();
    await update({ projectStatus: "active" });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
  });

  it("marks a channel informational (its own sidebar section), or not, for whoever may edit it", async () => {
    await update({ informational: true }, BOB);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);

    await update({ informational: true });
    const input = ddbMock.commandCalls(UpdateCommand)[0]?.args[0].input;
    expect(input?.UpdateExpression).toBe("SET #informational = :informational");
    expect(input?.ExpressionAttributeValues).toEqual({ ":informational": true });
    expect(sentEvents().at(-1)).toEqual([
      "conn-alice",
      expect.objectContaining({ type: "channel.updated" }),
    ]);
    // `false` is stored too, so a name that looks informational can stay a regular channel.
    await update({ informational: false });
    expect(ddbMock.commandCalls(UpdateCommand)[1]?.args[0].input.ExpressionAttributeValues).toEqual(
      { ":informational": false },
    );
  });

  it("lets only admins edit #general's details, and nobody rename it", async () => {
    await update({ topic: "Hi" }, ALICE, "ch_general");
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    await update({ topic: "Hi" }, BOB, "ch_team");
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);

    await update({ topic: "Welcome" }, { ...ALICE, role: "admin" }, "ch_general");
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(1);
    await update({ name: "lobby" }, { ...ALICE, role: "admin" }, "ch_general");
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
  });
});

describe("project channels", () => {
  const board = {
    boardId: "b_01JA0000000000000000000001",
    sk: "BOARD",
    name: "Website",
    ownerId: ALICE.userId,
    members: [ALICE.userId],
    createdAt: 1,
  };
  const team = { ...privateRow("ch_team", ALICE.userId, [ALICE.userId, BOB.userId]), slug: "team" };
  const create = (fields: object, user: object = ALICE) =>
    handler(
      wsEvent(
        "channel",
        { action: "channel", op: "create", name: "Launch", visibility: "private", ...fields },
        { user: user as typeof ALICE },
      ),
    );
  const update = (fields: object, user: object = ALICE) =>
    handler(
      wsEvent(
        "channel",
        { action: "channel", op: "update", channelId: "ch_team", ...fields },
        { user: user as typeof ALICE },
      ),
    );
  const transactions = () => ddbMock.commandCalls(TransactWriteCommand);

  beforeEach(() => {
    resetMocks();
    mockScans([general, team]);
    ddbMock.on(PutCommand).resolves({});
    ddbMock.on(UpdateCommand).resolves({});
    ddbMock.on(TransactWriteCommand).resolves({});
    ddbMock.on(GetCommand, { TableName: "slack-test-boards" }).resolves({ Item: board });
    ddbMock.on(BatchGetCommand).resolves({ Responses: { "slack-test-users": [] } }); // no externals
  });

  it("creates the channel and a new board in one transaction, then announces both", async () => {
    expect((await create({ isProject: true, board: { mode: "create" } })).statusCode).toBe(200);
    expect(ddbMock.commandCalls(PutCommand)).toHaveLength(0); // never a separate write
    const items = transactions()[0]?.args[0].input.TransactItems ?? [];
    expect(items.map((i) => i.Put?.TableName)).toEqual([
      "slack-test-channels",
      "slack-test-boards",
      "slack-test-boards",
    ]);
    const channel = items[0]?.Put?.Item;
    const boardRow = items[1]?.Put?.Item;
    expect(channel).toMatchObject({ name: "Launch", isProject: true, createdBy: ALICE.userId });
    expect(channel?.linkedBoardId).toMatch(/^b_[0-9A-Z]{26}$/);
    expect(boardRow).toMatchObject({
      boardId: channel?.linkedBoardId,
      sk: "BOARD",
      name: "Launch",
      ownerId: ALICE.userId,
    });
    expect(items[0]?.Put?.ConditionExpression).toBe("attribute_not_exists(channelId)");
    expect(items[1]?.Put?.ConditionExpression).toBe("attribute_not_exists(boardId)");
    expect(items[2]?.Put?.Item).toMatchObject({ sk: `MEMBER#${ALICE.userId}` });

    const events = sentEvents().map(([to, e]) => [to, e.type]);
    expect(events).toContainEqual(["conn-alice", "board.updated"]);
    expect(events).toContainEqual(["conn-alice", "channel.list"]);
    expect(events).not.toContainEqual(["conn-bob", "board.updated"]); // not a member
  });

  it("links an existing board the caller can see; refuses one they can't", async () => {
    await create({ isProject: true, board: { mode: "link", boardId: board.boardId } });
    expect(transactions()).toHaveLength(0);
    expect(ddbMock.commandCalls(PutCommand)[0]?.args[0].input.Item).toMatchObject({
      isProject: true,
      linkedBoardId: board.boardId,
    });

    ddbMock.on(GetCommand, { TableName: "slack-test-boards" }).resolves({ Item: undefined });
    await create({
      isProject: true,
      board: { mode: "link", boardId: "b_01JA0000000000000000000002" },
    });
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "BOARD_NOT_FOUND" });
    expect(ddbMock.commandCalls(PutCommand)).toHaveLength(1); // nothing written the second time
  });

  it("a project needs a board, and guests can't create one", async () => {
    await create({ isProject: true });
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "BAD_REQUEST" });
    await create({ isProject: true, board: { mode: "create" } }, { ...ALICE, role: "guest" });
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    expect(ddbMock.commandCalls(PutCommand)).toHaveLength(0);
    expect(transactions()).toHaveLength(0);
  });

  it("update marks a channel as a project with a new board (channel members join it) in one transaction", async () => {
    await update({ isProject: true, board: { mode: "create" } });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
    const items = transactions()[0]?.args[0].input.TransactItems ?? [];
    expect(items[0]?.Update).toMatchObject({
      TableName: "slack-test-channels",
      Key: { channelId: "ch_team" },
      UpdateExpression: "SET #isProject = :isProject, #linkedBoardId = :linkedBoardId",
    });
    expect(items[1]?.Put?.Item).toMatchObject({ sk: "BOARD", name: team.name });
    // Alice (owner) and Bob (channel member) are on the new board.
    expect(
      items
        .slice(2)
        .map((i) => i.Put?.Item?.sk)
        .sort(),
    ).toEqual([`MEMBER#${ALICE.userId}`, `MEMBER#${BOB.userId}`].sort());
    const events = sentEvents().map(([to, e]) => [to, e.type]);
    expect(events).toContainEqual(["conn-bob", "board.updated"]);
    expect(events).toContainEqual(["conn-alice", "channel.updated"]);
  });

  it("never puts an external in the channel on its new board (Phase 55)", async () => {
    mockScans([general, { ...team, members: [ALICE.userId, BOB.userId, "user-client"] }]);
    ddbMock.on(BatchGetCommand).resolves({
      Responses: { "slack-test-users": [{ userId: "user-client", role: "guest" }] },
    });
    await update({ isProject: true, board: { mode: "create" } });
    const items = transactions()[0]?.args[0].input.TransactItems ?? [];
    expect(
      items
        .slice(2)
        .map((i) => i.Put?.Item?.sk)
        .sort(),
    ).toEqual([`MEMBER#${ALICE.userId}`, `MEMBER#${BOB.userId}`].sort());
  });

  it("lets any member turn the Task Manager on, but not relink or turn it off", async () => {
    // Bob is in the channel but neither made it nor is an admin.
    await update({ isProject: true, board: { mode: "create" } }, BOB);
    const items = transactions()[0]?.args[0].input.TransactItems ?? [];
    expect(items[0]?.Update?.UpdateExpression).toBe(
      "SET #isProject = :isProject, #linkedBoardId = :linkedBoardId",
    );
    expect(items[1]?.Put?.Item).toMatchObject({ sk: "BOARD", ownerId: BOB.userId });
    // With anything else in the same update, the usual rule stands.
    ddbMock.resetHistory();
    await update({ isProject: true, board: { mode: "create" }, topic: "Mine" }, BOB);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    // Once it has a board, changing or removing it isn't for every member.
    mockScans([general, { ...team, isProject: true, linkedBoardId: board.boardId }]);
    await update({ isProject: true, board: { mode: "create" } }, BOB);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    await update({ isProject: false }, BOB);
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    // Guests never.
    mockScans([general, { ...team, members: [ALICE.userId, BOB.userId, "u-guest"] }]);
    await update(
      { isProject: true, board: { mode: "create" } },
      { userId: "u-guest", email: "g@example.com", role: "guest" },
    );
    expect(sentEvents().at(-1)?.[1]).toMatchObject({ code: "FORBIDDEN" });
    expect(transactions()).toHaveLength(0);
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
  });

  it("update unlinks the board when the project is turned off", async () => {
    mockScans([general, { ...team, isProject: true, linkedBoardId: board.boardId }]);
    await update({ isProject: false });
    const input = ddbMock.commandCalls(UpdateCommand)[0]?.args[0].input;
    expect(input?.UpdateExpression).toBe("SET #isProject = :isProject REMOVE #linkedBoardId");
    expect(input?.ExpressionAttributeValues).toEqual({ ":isProject": false });
    expect(transactions()).toHaveLength(0);
  });
});

describe("channel archive", () => {
  const team = { ...privateRow("ch_team", ALICE.userId, [ALICE.userId, BOB.userId]), slug: "team" };
  const frozen = {
    ...privateRow("ch_old", ALICE.userId, [ALICE.userId]),
    slug: "old",
    archived: true,
  };
  const update = (fields: object, user: object = ALICE, channelId = "ch_team") =>
    handler(
      wsEvent(
        "channel",
        { action: "channel", op: "update", channelId, ...fields },
        { user: user as typeof ALICE },
      ),
    );
  const admin = { ...ALICE, role: "admin" };

  beforeEach(() => {
    resetMocks();
    ddbMock
      .on(ScanCommand, { TableName: "slack-test-channels" })
      .resolves({ Items: [general, team, frozen] });
    ddbMock.on(ScanCommand, { TableName: "slack-test-connections" }).resolves({
      Items: [{ connectionId: "conn-alice", userId: ALICE.userId }],
    });
    ddbMock.on(UpdateCommand).resolves({ Attributes: { ...team, archived: true } });
  });

  it("an admin archives a channel; members hear channel.updated with archived: true", async () => {
    await update({ archived: true }, admin);
    const input = ddbMock.commandCalls(UpdateCommand)[0]?.args[0].input;
    expect(input?.Key).toEqual({ channelId: "ch_team" });
    expect(input?.UpdateExpression).toBe("SET #archived = :archived");
    expect(input?.ExpressionAttributeValues).toEqual({ ":archived": true });
    expect(sentEvents()).toEqual([
      [
        "conn-alice",
        expect.objectContaining({
          type: "channel.updated",
          channel: expect.objectContaining({ archived: true }),
        }),
      ],
    ]);
  });

  it("an admin restores an archived channel, which is otherwise frozen", async () => {
    ddbMock.on(UpdateCommand).resolves({ Attributes: { ...frozen, archived: false } });
    await update({ archived: false }, admin, "ch_old");
    expect(
      ddbMock.commandCalls(UpdateCommand)[0]?.args[0].input?.ExpressionAttributeValues,
    ).toEqual({ ":archived": false });
    resetMocks();
    ddbMock
      .on(ScanCommand, { TableName: "slack-test-channels" })
      .resolves({ Items: [general, team, frozen] });
    await update({ topic: "Still here?" }, admin, "ch_old");
    expect(sentEvents()[0]?.[1]).toMatchObject({ type: "error", code: "CHANNEL_NOT_FOUND" });
  });

  it("the creator archives and restores too (Phase 32); other members can't", async () => {
    await update({ archived: true }); // Alice created #team
    expect(
      ddbMock.commandCalls(UpdateCommand)[0]?.args[0].input?.ExpressionAttributeValues,
    ).toEqual({ ":archived": true });
    resetMocks();
    ddbMock
      .on(ScanCommand, { TableName: "slack-test-channels" })
      .resolves({ Items: [general, team, frozen] });
    ddbMock.on(UpdateCommand).resolves({ Attributes: { ...frozen, archived: false } });
    await update({ archived: false }, ALICE, "ch_old"); // Alice created #old too
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(1);

    resetMocks();
    ddbMock
      .on(ScanCommand, { TableName: "slack-test-channels" })
      .resolves({ Items: [general, team, frozen] });
    await update({ archived: true }, BOB);
    expect(sentEvents()[0]?.[1]).toMatchObject({
      type: "error",
      code: "FORBIDDEN",
      message: "Only the channel creator or an admin can archive it",
    });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
  });

  it("refuses #general and DMs, even to admins", async () => {
    await update({ archived: true }, admin, "ch_general");
    expect(sentEvents()[0]?.[1]).toMatchObject({ type: "error", code: "FORBIDDEN" });
    expect(ddbMock.commandCalls(UpdateCommand)).toHaveLength(0);
  });
});
