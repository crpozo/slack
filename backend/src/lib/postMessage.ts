import { ConditionalCheckFailedException } from "@aws-sdk/client-dynamodb";
import { GetCommand, PutCommand, TransactWriteCommand } from "@aws-sdk/lib-dynamodb";
import {
  MAX_THREAD_AVATARS,
  type Channel,
  type Message,
  type MessageNewEvent,
  type MessageThreadUpdatedEvent,
} from "@mindfultech/shared";
import { activeUserIds, deliver, listConnections } from "./broadcast";
import { channelAudience, touchChannel } from "./channels";
import { ddb, tables } from "./ddb";
import { errorFields, log } from "./logger";
import { mediaPuts } from "./media";
import { storedMessage } from "./messages";
import { notifyOffline } from "./notify";
import { signAttachments } from "./s3";

// ---------------------------------------------------------------------------
// Storing a message and telling everyone about it: the part of sending that
// is the same whoever sends. The `message` action posts through it, and so
// does the WhatsApp worker when a linked person answers from their phone
// (BLUEPRINT 6, RC-3).
// ---------------------------------------------------------------------------

/**
 * Stores a thread reply and bumps its parent's counters in one transaction:
 * the parent must exist, be the message the client named, and be top-level,
 * so a reply never dangles and threads never nest. `replyUserIds` keeps the
 * newest `MAX_THREAD_AVATARS` distinct repliers (the reply's author last).
 * @returns the parent's new counters, or `null` when there is no such parent.
 */
export async function storeReply(
  message: Message,
  thread: { messageId: string; sk: string },
  userId: string,
  now: number,
): Promise<MessageThreadUpdatedEvent | null> {
  const { channelId } = message;
  const { Item } = await ddb.send(
    new GetCommand({
      TableName: tables.messages,
      Key: { channelId, sk: thread.sk },
      ProjectionExpression: "messageId, parentSk, replyCount, replyUserIds",
    }),
  );
  if (!Item || Item.messageId !== thread.messageId || Item.parentSk) return null;
  const previous = Array.isArray(Item.replyUserIds) ? (Item.replyUserIds as string[]) : [];
  const replyUserIds = [...previous.filter((id) => id !== userId), userId].slice(
    -MAX_THREAD_AVATARS,
  );
  const replyCount = (typeof Item.replyCount === "number" ? Item.replyCount : 0) + 1;
  try {
    await ddb.send(
      new TransactWriteCommand({
        TransactItems: [
          {
            Put: {
              TableName: tables.messages,
              Item: storedMessage(message),
              ConditionExpression: "attribute_not_exists(sk)",
            },
          },
          // Phase 38: its files and links in the conversation's index, with it.
          ...mediaPuts(message),
          {
            Update: {
              TableName: tables.messages,
              Key: { channelId, sk: thread.sk },
              UpdateExpression: "SET replyCount = :count, lastReplyAt = :now, replyUserIds = :ids",
              // Still the same top-level parent; another reply in between just means
              // our count is stale, so the retry below recomputes it.
              ConditionExpression:
                "attribute_exists(sk) AND messageId = :id AND attribute_not_exists(parentSk) AND (attribute_not_exists(replyCount) OR replyCount = :was)",
              ExpressionAttributeValues: {
                ":count": replyCount,
                ":now": now,
                ":ids": replyUserIds,
                ":id": thread.messageId,
                ":was": replyCount - 1,
              },
            },
          },
        ],
      }),
    );
  } catch (err) {
    if (err instanceof ConditionalCheckFailedException || isTransactionCancelled(err)) {
      // Two replies raced: read the parent again and try once more.
      log.info("reply raced another; retrying", { channelId, parentId: thread.messageId });
      return storeReplyOnce(message, thread, userId, now);
    }
    log.error("reply transaction failed", { channelId, ...errorFields(err) });
    throw err;
  }
  return {
    type: "message.thread_updated",
    channelId,
    sk: thread.sk,
    messageId: thread.messageId,
    replyCount,
    lastReplyAt: now,
    replyUserIds,
  };
}

/**
 * Stores a top-level message. One with files or links goes in a transaction
 * with its rows in the conversation's index (Phase 38), so the Files & Links
 * tab never misses one nor lists one that wasn't sent.
 */
export async function storeMessage(message: Message): Promise<void> {
  const puts = mediaPuts(message);
  if (puts.length === 0) {
    await ddb.send(new PutCommand({ TableName: tables.messages, Item: storedMessage(message) }));
    return;
  }
  await ddb.send(
    new TransactWriteCommand({
      TransactItems: [
        { Put: { TableName: tables.messages, Item: storedMessage(message) } },
        ...puts,
      ],
    }),
  );
}

const isTransactionCancelled = (err: unknown) =>
  err instanceof Error && err.name === "TransactionCanceledException";

/** One more attempt after a race; a second failure surfaces as a 500 (the client retries). */
async function storeReplyOnce(
  message: Message,
  thread: { messageId: string; sk: string },
  userId: string,
  now: number,
): Promise<MessageThreadUpdatedEvent | null> {
  const { channelId } = message;
  const { Item } = await ddb.send(
    new GetCommand({
      TableName: tables.messages,
      Key: { channelId, sk: thread.sk },
      ProjectionExpression: "messageId, parentSk, replyCount, replyUserIds",
    }),
  );
  if (!Item || Item.messageId !== thread.messageId || Item.parentSk) return null;
  const previous = Array.isArray(Item.replyUserIds) ? (Item.replyUserIds as string[]) : [];
  const replyUserIds = [...previous.filter((id) => id !== userId), userId].slice(
    -MAX_THREAD_AVATARS,
  );
  const replyCount = (typeof Item.replyCount === "number" ? Item.replyCount : 0) + 1;
  await ddb.send(
    new TransactWriteCommand({
      TransactItems: [
        { Put: { TableName: tables.messages, Item: storedMessage(message) } },
        ...mediaPuts(message),
        {
          Update: {
            TableName: tables.messages,
            Key: { channelId, sk: thread.sk },
            UpdateExpression: "SET replyCount = :count, lastReplyAt = :now, replyUserIds = :ids",
            ConditionExpression: "attribute_exists(sk) AND messageId = :id",
            ExpressionAttributeValues: {
              ":count": replyCount,
              ":now": now,
              ":ids": replyUserIds,
              ":id": thread.messageId,
            },
          },
        },
      ],
    }),
  );
  return {
    type: "message.thread_updated",
    channelId,
    sk: thread.sk,
    messageId: thread.messageId,
    replyCount,
    lastReplyAt: now,
    replyUserIds,
  };
}

/**
 * What follows storing a message: its conversation moves to the top of
 * everyone's sidebar (replies count too), the audience's open sockets get
 * `message.new` (and the parent's new counters, for a reply), and the people
 * who aren't in front of the app get a push (and their WhatsApp, if linked).
 */
export async function announceMessage(
  channel: Channel,
  message: Message,
  clientId: string,
  parentCounters: MessageThreadUpdatedEvent | null,
): Promise<void> {
  await touchChannel(channel.channelId, message.createdAt);
  // Stored without URLs; sent with them (see `signAttachments`).
  const newMessage: MessageNewEvent = {
    type: "message.new",
    message: await signAttachments(message),
    clientId,
  };
  const inAudience = channelAudience(channel);
  const connections = await listConnections();
  await deliver(connections, (connection) => (inAudience(connection) ? newMessage : null));
  if (parentCounters) {
    await deliver(connections, (connection) => (inAudience(connection) ? parentCounters : null));
  }
  await notifyOffline(channel, message, activeUserIds(connections));
}
