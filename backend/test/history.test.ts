import { QueryCommand } from "@aws-sdk/lib-dynamodb";
import { dmChannelId, GENERAL_CHANNEL_ID, type HistoryPageEvent } from "@mindfultech/shared";
import { beforeEach, describe, expect, it } from "vitest";
import { decodeCursor, encodeCursor, handler } from "../src/handlers/history";
import {
  ddbMock,
  GENERAL,
  mockChannels,
  privateRow,
  resetMocks,
  sentEvents,
  wsEvent,
} from "./helpers";

const msg = (n: number) => ({
  channelId: GENERAL_CHANNEL_ID,
  sk: `${1_700_000_000_000 + n}#X`,
  text: `m${n}`,
});

describe("history", () => {
  beforeEach(() => {
    resetMocks();
    mockChannels(GENERAL);
  });

  it("returns the newest page in ascending order with a nextCursor", async () => {
    ddbMock.on(QueryCommand).resolves({
      Items: [msg(3), msg(2)],
      LastEvaluatedKey: { channelId: GENERAL_CHANNEL_ID, sk: msg(2).sk },
    });

    const result = await handler(
      wsEvent("history", { action: "history", channelId: GENERAL_CHANNEL_ID }),
    );

    expect(result.statusCode).toBe(200);
    // Top-level rows only: every thread reply sorts after "thread#".
    expect(ddbMock.commandCalls(QueryCommand)[0]?.args[0].input).toEqual({
      TableName: "slack-test-messages",
      KeyConditionExpression: "channelId = :c AND sk < :prefix",
      ExpressionAttributeValues: { ":c": GENERAL_CHANNEL_ID, ":prefix": "thread#" },
      ScanIndexForward: false,
      Limit: 50,
      ExclusiveStartKey: undefined,
    });
    const [[connectionId, event]] = sentEvents() as [[string, HistoryPageEvent]];
    expect(connectionId).toBe("conn-alice");
    expect(event.type).toBe("history.page");
    expect(event.items.map((m) => m.text)).toEqual(["m2", "m3"]);
    expect(event.nextCursor).toBe(encodeCursor({ channelId: GENERAL_CHANNEL_ID, sk: msg(2).sk }));
  });

  it("pages backwards from the cursor and ends with nextCursor null", async () => {
    ddbMock.on(QueryCommand).resolves({ Items: [msg(1)] });
    const cursor = encodeCursor({ channelId: GENERAL_CHANNEL_ID, sk: msg(2).sk });

    await handler(wsEvent("history", { action: "history", channelId: GENERAL_CHANNEL_ID, cursor }));

    expect(ddbMock.commandCalls(QueryCommand)[0]?.args[0].input.ExclusiveStartKey).toEqual({
      channelId: GENERAL_CHANNEL_ID,
      sk: msg(2).sk,
    });
    const [[, event]] = sentEvents() as [[string, HistoryPageEvent]];
    expect(event.nextCursor).toBeNull();
  });

  it("rejects a cursor from another channel or garbage", async () => {
    const foreign = encodeCursor({ channelId: "ch_other", sk: "1#X" });
    expect(decodeCursor(foreign, GENERAL_CHANNEL_ID)).toBeNull();
    expect(decodeCursor("%%%garbage", GENERAL_CHANNEL_ID)).toBeNull();

    const result = await handler(
      wsEvent("history", { action: "history", channelId: GENERAL_CHANNEL_ID, cursor: foreign }),
    );
    expect(result.statusCode).toBe(400);
    expect(ddbMock.commandCalls(QueryCommand)).toHaveLength(0);
  });

  it("names the request in its errors, so a history fetched ahead can fail quietly", async () => {
    const body = { action: "history", channelId: GENERAL_CHANNEL_ID, requestId: "r1" };
    ddbMock.on(QueryCommand).rejects(new Error("down"));
    expect((await handler(wsEvent("history", body))).statusCode).toBe(500);
    await handler(wsEvent("history", { ...body, channelId: "ch_gone" }));
    expect(sentEvents().map(([, event]) => event)).toEqual([
      expect.objectContaining({ code: "INTERNAL_ERROR", requestId: "r1" }),
      expect.objectContaining({ code: "CHANNEL_NOT_FOUND", requestId: "r1" }),
    ]);
  });

  it("rejects an invalid payload", async () => {
    const result = await handler(wsEvent("history", { action: "history" }));
    expect(result.statusCode).toBe(400);
    expect(sentEvents()[0]?.[1]).toMatchObject({ type: "error", code: "BAD_REQUEST" });
  });

  it("hides DMs the caller is not part of", async () => {
    const result = await handler(
      wsEvent("history", { action: "history", channelId: dmChannelId("user-x", "user-y") }),
    );
    expect(result.statusCode).toBe(400);
    expect(ddbMock.commandCalls(QueryCommand)).toHaveLength(0);
    expect(sentEvents()[0]?.[1]).toMatchObject({ type: "error", code: "CHANNEL_NOT_FOUND" });
  });

  it("hides private channels from non-members", async () => {
    mockChannels(privateRow("ch_team", "user-bob", ["user-bob"]));
    const result = await handler(wsEvent("history", { action: "history", channelId: "ch_team" }));
    expect(result.statusCode).toBe(400);
    expect(ddbMock.commandCalls(QueryCommand)).toHaveLength(0);
  });

  it("attaches signed download URLs to image and audio attachments, not to other files", async () => {
    ddbMock.on(QueryCommand).resolves({
      Items: [
        {
          ...msg(1),
          attachments: [
            {
              key: "attachments/ch_general/a.png",
              name: "a.png",
              size: 1,
              contentType: "image/png",
            },
            {
              key: "attachments/ch_general/b.pdf",
              name: "b.pdf",
              size: 1,
              contentType: "application/pdf",
            },
          ],
        },
      ],
    });
    await handler(wsEvent("history", { action: "history", channelId: GENERAL_CHANNEL_ID }));
    const [[, event]] = sentEvents() as [[string, HistoryPageEvent]];
    const [image, pdf] = event.items[0]!.attachments;
    expect(image?.url).toMatch(/\/attachments\/ch_general\/a\.png\?.*X-Amz-Signature=/);
    expect(pdf?.url).toBeUndefined();
  });

  it("leaves out expired secrets DynamoDB hasn't swept yet", async () => {
    const now = Math.floor(Date.now() / 1000);
    ddbMock.on(QueryCommand).resolves({
      Items: [
        { ...msg(3), isSecret: true, expiresAt: now + 60 },
        { ...msg(2), isSecret: true, expiresAt: now - 60 },
        msg(1),
      ],
    });
    await handler(wsEvent("history", { action: "history", channelId: GENERAL_CHANNEL_ID }));
    const [[, event]] = sentEvents() as [[string, HistoryPageEvent]];
    expect(event.items.map((m) => m.text)).toEqual(["m1", "m3"]);
  });

  it("leaves out secrets older than 24 hours, even ones stored with the old week-long TTL", async () => {
    const now = Date.now();
    const weekLongTtl = (sentAt: number) => Math.floor((sentAt + 7 * 86_400_000) / 1000);
    ddbMock.on(QueryCommand).resolves({
      Items: [
        {
          ...msg(3),
          isSecret: true,
          createdAt: now - 3_600_000,
          expiresAt: weekLongTtl(now - 3_600_000),
        },
        {
          ...msg(2),
          isSecret: true,
          createdAt: now - 25 * 3_600_000,
          expiresAt: weekLongTtl(now - 25 * 3_600_000),
        },
        msg(1),
      ],
    });
    await handler(wsEvent("history", { action: "history", channelId: GENERAL_CHANNEL_ID }));
    const [[, event]] = sentEvents() as [[string, HistoryPageEvent]];
    expect(event.items.map((m) => m.text)).toEqual(["m1", "m3"]);
  });

  it("reads a thread's replies oldest first, under the parent's key prefix", async () => {
    const parent = msg(1);
    ddbMock.on(QueryCommand).resolves({
      Items: [{ ...parent, sk: `thread#${parent.sk}#${1_700_000_000_005}#R`, text: "r1" }],
    });
    await handler(
      wsEvent("history", {
        action: "history",
        channelId: GENERAL_CHANNEL_ID,
        thread: { messageId: "p1", sk: parent.sk },
      }),
    );
    expect(ddbMock.commandCalls(QueryCommand)[0]?.args[0].input).toMatchObject({
      KeyConditionExpression: "channelId = :c AND begins_with(sk, :prefix)",
      ExpressionAttributeValues: { ":c": GENERAL_CHANNEL_ID, ":prefix": `thread#${parent.sk}#` },
      ScanIndexForward: true,
    });
    const [[, event]] = sentEvents() as [[string, HistoryPageEvent]];
    expect(event.thread).toEqual({ messageId: "p1", sk: parent.sk });
    expect(event.items.map((m) => m.text)).toEqual(["r1"]);
  });

  it("still reads an archived channel's history (it's read-only, not gone)", async () => {
    mockChannels({ ...GENERAL, archived: true });
    ddbMock.on(QueryCommand).resolves({ Items: [msg(1)] });
    await handler(wsEvent("history", { action: "history", channelId: GENERAL_CHANNEL_ID }));
    const [[, event]] = sentEvents() as [[string, HistoryPageEvent]];
    expect(event.items).toHaveLength(1);
  });

  it("sends reactions as sorted arrays instead of DynamoDB sets", async () => {
    ddbMock.on(QueryCommand).resolves({
      Items: [{ ...msg(1), reactions: { "👍": new Set(["u-b", "u-a"]) } }],
    });
    await handler(wsEvent("history", { action: "history", channelId: GENERAL_CHANNEL_ID }));
    const [[, event]] = sentEvents() as [[string, HistoryPageEvent]];
    expect(event.items[0]?.reactions).toEqual({ "👍": ["u-a", "u-b"] });
  });
});
