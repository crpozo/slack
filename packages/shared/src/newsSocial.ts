// ---------------------------------------------------------------------------
// AI News, social sources (Phase 82): posts of other accounts' public
// profiles (Instagram first), read on a schedule into our own table and shown
// as a tab of AI News. The content is theirs: we keep the caption, a picture
// address and the link back, never the video itself.
// ---------------------------------------------------------------------------

export type NewsSocialType = "instagram";

/** One account AI News follows. A row of the table, so adding one needs no deploy. */
export interface NewsSocialSourceConfig {
  type: NewsSocialType;
  /** The account's handle, without the "@". */
  username: string;
  /** The tab's name ("Evolving AI"). */
  displayName: string;
  active: boolean;
}

/** Written when the table has no source yet. */
export const DEFAULT_NEWS_SOCIAL_SOURCES: readonly NewsSocialSourceConfig[] = [
  { type: "instagram", username: "evolving.ai", displayName: "Evolving AI", active: true },
];

/** Instagram handles: letters, digits, "." and "_", up to 30. */
export const INSTAGRAM_USERNAME = /^[a-z0-9._]{1,30}$/i;

/** `instagram#evolving.ai`: a source's id, in the table and in the app. */
export const newsSocialKey = (source: Pick<NewsSocialSourceConfig, "type" | "username">) =>
  `${source.type}#${source.username.toLowerCase()}`;

export interface NewsSocialSource extends NewsSocialSourceConfig {
  key: string;
  /** `pending`: never read yet. `error`: the last read failed (what we had stays). */
  status: "ok" | "error" | "pending";
  /** Epoch ms of the last good read. */
  updatedAt?: number;
  /** The account's own name, as it shows it. */
  profileName?: string;
  followers?: number;
}

export interface NewsSocialPost {
  id: string;
  sourceKey: string;
  caption: string;
  /** A reel or video: the picture is its cover, and it plays on Instagram. */
  isVideo: boolean;
  /** Several pictures or videos in one post. */
  isAlbum: boolean;
  /** The post on Instagram: where "see it" goes. */
  permalink: string;
  /** ISO 8601. */
  publishedAt: string;
  /** https, on Instagram's CDN (it expires; refreshed on each read). `null`: none came. */
  imageUrl: string | null;
  likes?: number;
  comments?: number;
}

export interface NewsSocialResponse {
  sources: NewsSocialSource[];
  /** Newest first, every active source together. */
  posts: NewsSocialPost[];
}

/** How many posts of each source the app shows. */
export const NEWS_SOCIAL_POSTS_PER_SOURCE = 30;
/** How long the browser keeps `GET /news/social` (the job runs every 20 minutes). */
export const NEWS_SOCIAL_CACHE_SECONDS = 300;
