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

type Thread = { messageId: string; sk: string };
type Counters = { replyCount: number; replyUserIds: string[] };

/**
 * The parent's counters once `userId` has replied: one more reply, and the
 * newest `MAX_THREAD_AVATARS` distinct repliers (this one last). `null` when
 * there is no such parent: it must exist, be the message the client named
 * and be top-level, so a reply never dangles and threads never nest.
 */
async function nextCounters(
  channelId: string,
  thread: Thread,
  userId: string,
): Promise<Counters | null> {
  const { Item } = await ddb.send(
    new GetCommand({
      TableName: tables.messages,
      Key: { channelId, sk: thread.sk },
      ProjectionExpression: "messageId, parentSk, replyCount, replyUserIds",
    }),
  );
  if (!Item || Item.messageId !== thread.messageId || Item.parentSk) return null;
  const previous = Array.isArray(Item.replyUserIds) ? (Item.replyUserIds as string[]) : [];
  return {
    replyUserIds: [...previous.filter((id) => id !== userId), userId].slice(-MAX_THREAD_AVATARS),
    replyCount: (typeof Item.replyCount === "number" ? Item.replyCount : 0) + 1,
  };
}

/**
 * The reply and its parent's new counters, in one transaction. `first`: the
 * reply must be new and the parent's count the one we read (another reply in
 * between means ours is stale); the one retry after a race only asks that
 * the parent is still there.
 */
function replyTransaction(
  message: Message,
  thread: Thread,
  { replyCount, replyUserIds }: Counters,
  now: number,
  first: boolean,
): TransactWriteCommand {
  return new TransactWriteCommand({
    TransactItems: [
      {
        Put: {
          TableName: tables.messages,
          Item: storedMessage(message),
          ...(first && { ConditionExpression: "attribute_not_exists(sk)" }),
        },
      },
      // Phase 38: its files and links in the conversation's index, with it.
      ...mediaPuts(message),
      {
        Update: {
          TableName: tables.messages,
          Key: { channelId: message.channelId, sk: thread.sk },
          UpdateExpression: "SET replyCount = :count, lastReplyAt = :now, replyUserIds = :ids",
          ConditionExpression: first
            ? "attribute_exists(sk) AND messageId = :id AND attribute_not_exists(parentSk) AND (attribute_not_exists(replyCount) OR replyCount = :was)"
            : "attribute_exists(sk) AND messageId = :id",
          ExpressionAttributeValues: {
            ":count": replyCount,
            ":now": now,
            ":ids": replyUserIds,
            ":id": thread.messageId,
            ...(first && { ":was": replyCount - 1 }),
          },
        },
      },
    ],
  });
}

const isTransactionCancelled = (err: unknown) =>
  err instanceof Error && err.name === "TransactionCanceledException";

/**
 * Stores a thread reply and bumps its parent's counters in one transaction.
 * Two replies that race: the parent is read again and it is tried once more;
 * a second failure surfaces as a 500 (the client retries).
 * @returns the parent's new counters, or `null` when there is no such parent.
 */
export async function storeReply(
  message: Message,
  thread: Thread,
  userId: string,
  now: number,
): Promise<MessageThreadUpdatedEvent | null> {
  const { channelId } = message;
  let counters = await nextCounters(channelId, thread, userId);
  if (!counters) return null;
  try {
    await ddb.send(replyTransaction(message, thread, counters, now, true));
  } catch (err) {
    if (!(err instanceof ConditionalCheckFailedException) && !isTransactionCancelled(err)) {
      log.error("reply transaction failed", { channelId, ...errorFields(err) });
      throw err;
    }
    log.info("reply raced another; retrying", { channelId, parentId: thread.messageId });
    counters = await nextCounters(channelId, thread, userId);
    if (!counters) return null;
    await ddb.send(replyTransaction(message, thread, counters, now, false));
  }
  return {
    type: "message.thread_updated",
    channelId,
    sk: thread.sk,
    messageId: thread.messageId,
    replyCount: counters.replyCount,
    lastReplyAt: now,
    replyUserIds: counters.replyUserIds,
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
