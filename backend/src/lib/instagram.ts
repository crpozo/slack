import {
  INSTAGRAM_USERNAME,
  newsSocialKey,
  type NewsSocialPost,
  type NewsSocialSourceConfig,
} from "@mindfultech/shared";
import { graphGet, type GraphUsage } from "./meta";

// ---------------------------------------------------------------------------
// Instagram Business Discovery (Phase 82): another account's public posts,
// asked for through OUR Instagram account (`META_IG_USER_ID`). It only answers
// for Business or Creator accounts without an age restriction. Its pages have
// no ready-made "next" address: only cursors, which go back inside the field
// list as `media.after(<cursor>)`.
// ---------------------------------------------------------------------------

/** Posts per page (the API's own usual page). */
export const DISCOVERY_PAGE_SIZE = 25;
/** The most pages one read follows (a first read: 100 posts). */
export const DISCOVERY_MAX_PAGES = 4;

const MEDIA_FIELDS =
  "id,caption,media_type,media_product_type,permalink,timestamp,thumbnail_url,media_url,like_count,comments_count";
/** Cursors are base64-like; anything else never reaches the field list. */
const CURSOR = /^[\w=-]{1,512}$/;

/** The `fields` of one page of `username`'s posts (after `cursor`, when given). */
export function discoveryFields(username: string, cursor?: string): string {
  if (!INSTAGRAM_USERNAME.test(username)) throw new Error("Not an Instagram username");
  if (cursor !== undefined && !CURSOR.test(cursor)) throw new Error("Not a paging cursor");
  const page = cursor
    ? `media.after(${cursor}).limit(${DISCOVERY_PAGE_SIZE})`
    : `media.limit(${DISCOVERY_PAGE_SIZE})`;
  return `business_discovery.username(${username}){username,name,profile_picture_url,followers_count,media_count,${page}{${MEDIA_FIELDS}}}`;
}

interface DiscoveryMedia {
  id?: string;
  caption?: string;
  media_type?: string;
  media_product_type?: string;
  permalink?: string;
  timestamp?: string;
  thumbnail_url?: string;
  media_url?: string;
  like_count?: number;
  comments_count?: number;
}

interface DiscoveryAnswer {
  business_discovery?: {
    username?: string;
    name?: string;
    followers_count?: number;
    media_count?: number;
    media?: { data?: DiscoveryMedia[]; paging?: { cursors?: { before?: string; after?: string } } };
  };
}

export interface DiscoveryProfile {
  name?: string;
  followers?: number;
}

export interface DiscoveryPage {
  profile: DiscoveryProfile;
  posts: NewsSocialPost[];
  /** The cursor of the next (older) page; absent on the last one. */
  after?: string;
  usage?: GraphUsage;
}

const httpsUrl = (value: unknown): string | null => {
  if (typeof value !== "string") return null;
  try {
    return new URL(value).protocol === "https:" ? value : null;
  } catch {
    return null;
  }
};
const VIDEO_FILE = /\.(?:mp4|mov|m4v|webm)(?:[?#]|$)/i;

/**
 * One post as we keep it, or `null` when it lacks what a card needs (an id,
 * a date, its link). The picture: a reel's or video's cover (`thumbnail_url`;
 * its `media_url` is the video itself, which we never keep), a picture's own
 * `media_url`. Either may be missing (music with rights, downloads turned
 * off): then the card has no picture and still links to the post.
 */
export function toPost(media: DiscoveryMedia, sourceKey: string): NewsSocialPost | null {
  const permalink = httpsUrl(media.permalink);
  const at = media.timestamp ? Date.parse(media.timestamp) : NaN;
  if (!media.id || !permalink || Number.isNaN(at)) return null;
  const isVideo = media.media_type === "VIDEO" || media.media_product_type === "REELS";
  const picture = httpsUrl(media.thumbnail_url) ?? (isVideo ? null : httpsUrl(media.media_url));
  return {
    id: media.id,
    sourceKey,
    caption: typeof media.caption === "string" ? media.caption : "",
    isVideo,
    isAlbum: media.media_type === "CAROUSEL_ALBUM",
    permalink,
    publishedAt: new Date(at).toISOString(),
    // An album whose first item is a video gives that video as `media_url`: not a picture.
    imageUrl: picture && !VIDEO_FILE.test(picture) ? picture : null,
    ...(typeof media.like_count === "number" && { likes: media.like_count }),
    ...(typeof media.comments_count === "number" && { comments: media.comments_count }),
  };
}

/** One page of a source's posts, newest first. */
export async function fetchDiscoveryPage(
  source: Pick<NewsSocialSourceConfig, "type" | "username">,
  opts: { igUserId: string; token: string; cursor?: string; fetchImpl?: typeof fetch },
): Promise<DiscoveryPage> {
  const { data, usage } = await graphGet<DiscoveryAnswer>(
    opts.igUserId,
    { fields: discoveryFields(source.username, opts.cursor) },
    opts.token,
    opts.fetchImpl,
  );
  const found = data.business_discovery;
  const key = newsSocialKey(source);
  const posts = (found?.media?.data ?? [])
    .map((media) => toPost(media, key))
    .filter((post): post is NewsSocialPost => post !== null);
  const after = found?.media?.paging?.cursors?.after;
  return {
    profile: {
      ...(found?.name && { name: found.name }),
      ...(typeof found?.followers_count === "number" && { followers: found.followers_count }),
    },
    posts,
    ...(after && posts.length > 0 && { after }),
    usage,
  };
}

/**
 * A source's newest posts: the first page always (new posts, and fresh
 * picture addresses for the ones we have: Instagram's expire), then older
 * pages only while everything on the page is new to us, up to
 * `DISCOVERY_MAX_PAGES`. So a first read goes back 100 posts, and every later
 * one costs a single call.
 */
export async function readDiscovery(
  source: Pick<NewsSocialSourceConfig, "type" | "username">,
  opts: {
    igUserId: string;
    token: string;
    isKnown: (id: string) => boolean;
    fetchImpl?: typeof fetch;
  },
): Promise<{
  profile: DiscoveryProfile;
  posts: NewsSocialPost[];
  pages: number;
  usage?: GraphUsage;
}> {
  const posts: NewsSocialPost[] = [];
  let profile: DiscoveryProfile = {};
  let usage: GraphUsage | undefined;
  let cursor: string | undefined;
  let pages = 0;
  do {
    const page = await fetchDiscoveryPage(source, { ...opts, cursor });
    pages += 1;
    if (pages === 1) profile = page.profile;
    usage = page.usage ?? usage;
    posts.push(...page.posts);
    cursor = page.posts.every((post) => !opts.isKnown(post.id)) ? page.after : undefined;
  } while (cursor && pages < DISCOVERY_MAX_PAGES);
  return { profile, posts, pages, usage };
}
