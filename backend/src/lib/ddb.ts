import type { Role } from "@mindfultech/shared";
import { DynamoDBClient } from "@aws-sdk/client-dynamodb";
import { BatchWriteCommand, DynamoDBDocumentClient } from "@aws-sdk/lib-dynamodb";
import { requireEnv } from "./env";

/**
 * Connections to DynamoDB at once (the SDK's default is 50). Each new one is a
 * TLS handshake, which is CPU, and a 512 MB Lambda has 0.29 of a core: after a
 * quiet while, `channel.list` (one unread Query per channel) opened 50 of them
 * to send 60 requests of a few milliseconds. The rest wait their turn on a
 * connection already open.
 */
const MAX_SOCKETS = 8;

export const ddb = DynamoDBDocumentClient.from(
  new DynamoDBClient({ requestHandler: { httpsAgent: { maxSockets: MAX_SOCKETS } } }),
  { marshallOptions: { removeUndefinedValues: true } },
);

/** Table names, read lazily so tests can set the environment first. */
export const tables = {
  get messages() {
    return requireEnv("MESSAGES_TABLE");
  },
  get connections() {
    return requireEnv("CONNECTIONS_TABLE");
  },
  get channels() {
    return requireEnv("CHANNELS_TABLE");
  },
  get users() {
    return requireEnv("USERS_TABLE");
  },
  get boards() {
    return requireEnv("BOARDS_TABLE");
  },
  get tasks() {
    return requireEnv("TASKS_TABLE");
  },
  get pushSubscriptions() {
    return requireEnv("PUSH_SUBSCRIPTIONS_TABLE");
  },
  get events() {
    return requireEnv("EVENTS_TABLE");
  },
  /** Phase 29: one pointer per person to each notes card (`userId` + the card's `sk`). */
  get meetingNotes() {
    return requireEnv("MEETING_NOTES_TABLE");
  },
  /**
   * Phase 40: a call's full notes by `callId` + `sk`: `raw` (the transcript),
   * `polished` (the minutes) and `qa#<userId>#<askedAt>` (each person's own
   * questions about it).
   */
  get noteDetails() {
    return requireEnv("NOTE_DETAILS_TABLE");
  },
  get vacationBalances() {
    return requireEnv("VACATION_BALANCES_TABLE");
  },
  /** Phase 36: one row per channel with a call going on. */
  get callRooms() {
    return requireEnv("CALL_ROOMS_TABLE");
  },
  /**
   * Phase 42: the message search index: per conversation, one row per term
   * of each message (`<term>#<message sk>`), kept by the stream processor.
   */
  get messageSearch() {
    return requireEnv("MESSAGE_SEARCH_TABLE");
  },
  /** Phase 78: the music rooms (one row each). */
  get music() {
    return requireEnv("MUSIC_TABLE");
  },
  /** Phase 73: Ventas (accounts, opportunities, meetings, results, changes). */
  get sales() {
    return requireEnv("SALES_TABLE");
  },
  /** Phase 60: per channel, its time entries and hourly rates. */
  get timeLog() {
    return requireEnv("TIME_LOG_TABLE");
  },
  /** Phase 38: per conversation, one row per shared file, link and pinned message. */
  get channelMedia() {
    return requireEnv("CHANNEL_MEDIA_TABLE");
  },
  /** Phase 39: one row per day with the morning's AI Insights on the news. */
  get newsInsights() {
    return requireEnv("NEWS_INSIGHTS_TABLE");
  },
  /**
   * Phase 44: the AI Skills catalog, by `skillId` + `sk`: `meta` (everything
   * but the companion files) and `file#<path>` (one per file).
   */
  get skills() {
    return requireEnv("SKILLS_TABLE");
  },
  /** Phase 45: the Vault, by `secretId`; `byChannel` lists a channel's (metadata only). */
  get vault() {
    return requireEnv("VAULT_TABLE");
  },
};

/** Row of the `connections` table. */
export interface ConnectionItem {
  connectionId: string;
  userId: string;
  userEmail: string;
  /** Epoch milliseconds. */
  connectedAt: number;
  /** Epoch seconds (DynamoDB TTL). */
  ttl: number;
  /** Epoch milliseconds of the last `ping` with `active: true` (absent while in the background). */
  activeAt?: number;
  /** From the token's Cognito groups; absent on rows from before roles (members). */
  role?: Role;
  /** Phase 36: the channel whose call this connection sits in (freed on `$disconnect`). */
  callRoom?: string;
  /**
   * Phase 59: an external (a call link, no account). Their connection is tied
   * to one call: `callScope` (its channel) and `callRoomId`; `name` is what
   * they typed. Their `role` is `guest`, so every guest restriction applies too.
   */
  external?: true;
  callScope?: string;
  callRoomId?: string;
  name?: string;
}

/** DynamoDB caps BatchWriteItem at 25 requests. */
const BATCH_SIZE = 25;

type WriteRequest = Record<string, unknown>;

/** One BatchWriteItem, re-sending what DynamoDB left unprocessed (throttling) up to `retries` times. */
async function writeBatch(table: string, requests: WriteRequest[], retries = 2): Promise<void> {
  const { UnprocessedItems } = await ddb.send(
    new BatchWriteCommand({ RequestItems: { [table]: requests } }),
  );
  const left = (UnprocessedItems?.[table] ?? []) as WriteRequest[];
  if (left.length === 0) return;
  if (retries <= 0) throw new Error(`Couldn't write ${left.length} items to ${table}`);
  return writeBatch(table, left, retries - 1);
}

/** Deletes `keys` from `table` in concurrent batches of 25; throws if any item is left. */
export async function batchDelete(table: string, keys: Record<string, unknown>[]): Promise<void> {
  const batches: WriteRequest[][] = [];
  for (let i = 0; i < keys.length; i += BATCH_SIZE) {
    batches.push(keys.slice(i, i + BATCH_SIZE).map((Key) => ({ DeleteRequest: { Key } })));
  }
  await Promise.all(batches.map((batch) => writeBatch(table, batch)));
}

/** Puts `items` into `table` in concurrent batches of 25; throws if any item is left. */
export async function batchPut(table: string, items: Record<string, unknown>[]): Promise<void> {
  const batches: WriteRequest[][] = [];
  for (let i = 0; i < items.length; i += BATCH_SIZE) {
    batches.push(items.slice(i, i + BATCH_SIZE).map((Item) => ({ PutRequest: { Item } })));
  }
  await Promise.all(batches.map((batch) => writeBatch(table, batch)));
}
