import { ConditionalCheckFailedException } from "@aws-sdk/client-dynamodb";
import { PutCommand, QueryCommand, UpdateCommand } from "@aws-sdk/lib-dynamodb";
import {
  DEFAULT_NEWS_SOCIAL_SOURCES,
  INSTAGRAM_USERNAME,
  NEWS_SOCIAL_POSTS_PER_SOURCE,
  newsSocialKey,
  type NewsArticle,
  type NewsSocialPost,
  type NewsSocialSource,
  type NewsSocialSourceConfig,
} from "@mindfultech/shared";
import { batchPut, ddb } from "./ddb";
import { requireEnv } from "./env";

// ---------------------------------------------------------------------------
// The `news-social` table (Phase 82), two kinds of rows:
//   pk "SOURCE",        sk "<type>#<username>": an account we follow
//   pk "POST#<source>", sk "<publishedAt>#<id>": one of its posts
// A post's date never changes, so writing it again lands on the same row: an
// upsert by its id. Posts expire (`expiresAt`) two months after we last saw
// them on the account's first pages.
// ---------------------------------------------------------------------------

const table = () => requireEnv("NEWS_SOCIAL_TABLE");
const SOURCES = "SOURCE";
const postsPk = (sourceKey: string) => `POST#${sourceKey}`;
/** A post is kept this long after it was last read from the account. */
export const POST_TTL_SECONDS = 60 * 24 * 60 * 60;
/** After a rate limit: 30 minutes, doubling with each failure in a row, up to 6 hours. */
export const BACKOFF_BASE_MS = 30 * 60_000;
export const BACKOFF_MAX_MS = 6 * 60 * 60_000;

/** A source's row: its config, and how its last reads went. */
export interface SourceRow extends NewsSocialSourceConfig {
  key: string;
  lastOkAt?: number;
  /** The last failure (Meta's code and text), cleared by the next good read. */
  lastError?: { code: number; message: string; at: number };
  /** Failed reads in a row. */
  failures?: number;
  /** Not read again before this (epoch ms): a rate limit's backoff. */
  retryAfter?: number;
  profileName?: string;
  followers?: number;
}

function toSourceRow(item: Record<string, unknown>): SourceRow | null {
  const { type, username, displayName } = item;
  if (type !== "instagram" || typeof username !== "string") return null;
  // A row typed by hand: a handle that isn't one is skipped, never sent to the API.
  if (!INSTAGRAM_USERNAME.test(username)) return null;
  return {
    ...(item as unknown as SourceRow),
    type,
    username,
    displayName: typeof displayName === "string" && displayName ? displayName : `@${username}`,
    active: item.active !== false,
    key: newsSocialKey({ type, username }),
  };
}

/** Every source, in the table's order. */
export async function listSources(): Promise<SourceRow[]> {
  const { Items = [] } = await ddb.send(
    new QueryCommand({
      TableName: table(),
      KeyConditionExpression: "pk = :pk",
      ExpressionAttributeValues: { ":pk": SOURCES },
    }),
  );
  return Items.map(toSourceRow).filter((row): row is SourceRow => row !== null);
}

/** Writes the default sources when the table has none yet (never over an existing row). */
export async function ensureDefaultSources(): Promise<void> {
  for (const source of DEFAULT_NEWS_SOCIAL_SOURCES) {
    try {
      await ddb.send(
        new PutCommand({
          TableName: table(),
          Item: { pk: SOURCES, sk: newsSocialKey(source), ...source },
          ConditionExpression: "attribute_not_exists(pk)",
        }),
      );
    } catch (err) {
      if (!(err instanceof ConditionalCheckFailedException)) throw err;
    }
  }
}

const postSk = (post: Pick<NewsSocialPost, "publishedAt" | "id">) =>
  `${post.publishedAt}#${post.id}`;

/** Writes (or rewrites) each post's row. */
export async function upsertPosts(posts: NewsSocialPost[], now: number): Promise<void> {
  const expiresAt = Math.floor(now / 1000) + POST_TTL_SECONDS;
  // One row per id: a batch can't write the same key twice.
  const byId = new Map(posts.map((post) => [post.id, post]));
  await batchPut(
    table(),
    [...byId.values()].map((post) => ({
      pk: postsPk(post.sourceKey),
      sk: postSk(post),
      ...post,
      expiresAt,
    })),
  );
}

function toPost(item: Record<string, unknown>): NewsSocialPost {
  const post = { ...item };
  // The row's own keys and its expiry are ours, not the post's.
  for (const key of ["pk", "sk", "expiresAt"]) delete post[key];
  return post as unknown as NewsSocialPost;
}

/** A source's newest posts, newest first. */
export async function latestPosts(
  sourceKey: string,
  limit = NEWS_SOCIAL_POSTS_PER_SOURCE,
): Promise<NewsSocialPost[]> {
  const { Items = [] } = await ddb.send(
    new QueryCommand({
      TableName: table(),
      KeyConditionExpression: "pk = :pk",
      ExpressionAttributeValues: { ":pk": postsPk(sourceKey) },
      ScanIndexForward: false,
      Limit: limit,
    }),
  );
  return Items.map(toPost);
}

/** The ids of the posts we already have (the newest 100): where a read stops paging. */
export async function knownPostIds(sourceKey: string): Promise<Set<string>> {
  const { Items = [] } = await ddb.send(
    new QueryCommand({
      TableName: table(),
      KeyConditionExpression: "pk = :pk",
      ExpressionAttributeValues: { ":pk": postsPk(sourceKey) },
      ProjectionExpression: "id",
      ScanIndexForward: false,
      Limit: 100,
    }),
  );
  return new Set(Items.map((item) => String(item.id)));
}

/** A good read: when, the account's name and followers, and a clean slate. */
export async function markRead(
  source: SourceRow,
  now: number,
  profile: { name?: string; followers?: number },
  retryAfter?: number,
): Promise<void> {
  const sets = ["lastOkAt = :now", "failures = :zero"];
  const values: Record<string, unknown> = { ":now": now, ":zero": 0 };
  const removes = ["lastError"];
  if (profile.name) {
    sets.push("profileName = :name");
    values[":name"] = profile.name;
  }
  if (profile.followers !== undefined) {
    sets.push("followers = :followers");
    values[":followers"] = profile.followers;
  }
  if (retryAfter) {
    sets.push("retryAfter = :retry");
    values[":retry"] = retryAfter;
  } else removes.push("retryAfter");
  await ddb.send(
    new UpdateCommand({
      TableName: table(),
      Key: { pk: SOURCES, sk: source.key },
      UpdateExpression: `SET ${sets.join(", ")} REMOVE ${removes.join(", ")}`,
      ExpressionAttributeValues: values,
    }),
  );
}

/** How long to stay away after the `failures`-th rate limit in a row. */
export const backoffMs = (failures: number) =>
  Math.min(BACKOFF_MAX_MS, BACKOFF_BASE_MS * 2 ** Math.max(0, failures - 1));

/** A failed read: what Meta said, and (a rate limit) when to try again. */
export async function markFailed(
  source: SourceRow,
  now: number,
  error: { code: number; message: string },
  retryAfter?: number,
): Promise<void> {
  await ddb.send(
    new UpdateCommand({
      TableName: table(),
      Key: { pk: SOURCES, sk: source.key },
      UpdateExpression: `SET lastError = :error, failures = if_not_exists(failures, :zero) + :one${
        retryAfter ? ", retryAfter = :retry" : ""
      }`,
      ExpressionAttributeValues: {
        ":error": { code: error.code, message: error.message.slice(0, 300), at: now },
        ":zero": 0,
        ":one": 1,
        ...(retryAfter && { ":retry": retryAfter }),
      },
    }),
  );
}

/** A source as the app sees it: no error text, only how it's doing. */
export function publicSource(row: SourceRow): NewsSocialSource {
  let status: NewsSocialSource["status"] = "pending";
  if (row.lastError) status = "error";
  else if (row.lastOkAt) status = "ok";
  return {
    key: row.key,
    type: row.type,
    username: row.username,
    displayName: row.displayName,
    active: row.active,
    status,
    ...(row.lastOkAt && { updatedAt: row.lastOkAt }),
    ...(row.profileName && { profileName: row.profileName }),
    ...(row.followers !== undefined && { followers: row.followers }),
  };
}

// --- The social sources as stories for the analysis (Phase 83) -------------------------

/** How many of an account's recent posts the analysis reads. */
export const SOCIAL_STORIES_PER_SOURCE = 10;
const SOCIAL_SNIPPET_CHARS = 400;

/** A caption's first sentence or line, as a story's title. */
function captionTitle(caption: string): string {
  const first =
    caption
      .trim()
      .split(/\n|(?<=[.!?])\s/)[0]
      ?.trim() ?? "";
  const title = first.length > 140 ? `${first.slice(0, 137).trimEnd()}…` : first;
  return title || "Publicación sin texto";
}

/** A post as the analysis reads it: its caption, its link, and where it comes from. */
export function socialArticle(post: NewsSocialPost, displayName: string): NewsArticle {
  const caption = post.caption.replace(/\s+/g, " ").trim();
  return {
    title: captionTitle(post.caption),
    link: post.permalink,
    snippet:
      caption.length > SOCIAL_SNIPPET_CHARS
        ? `${caption.slice(0, SOCIAL_SNIPPET_CHARS - 1).trimEnd()}…`
        : caption,
    pubDate: post.publishedAt,
    imageUrl: post.imageUrl,
    // Said in the source's name, so a caption is never read as a newsroom's report.
    sourceName: `${displayName} (Instagram)`,
  };
}

/**
 * The active social sources' posts of the last `maxAgeMs`, as stories. Never
 * throws: the analysis goes on with the feeds when the table can't be read.
 */
export async function socialArticles(now: number, maxAgeMs: number): Promise<NewsArticle[]> {
  try {
    const sources = (await listSources()).filter((s) => s.active);
    const lists = await Promise.all(
      sources.map(async (source) =>
        (await latestPosts(source.key, SOCIAL_STORIES_PER_SOURCE))
          .filter((p) => p.caption.trim() && now - Date.parse(p.publishedAt) <= maxAgeMs)
          .map((p) => socialArticle(p, source.displayName)),
      ),
    );
    return lists.flat();
  } catch {
    return [];
  }
}
