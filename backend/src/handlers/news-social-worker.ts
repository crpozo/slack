import { errorFields, log } from "../lib/logger";
import { readDiscovery } from "../lib/instagram";
import { MetaError, metaToken, USAGE_BACKOFF_PERCENT } from "../lib/meta";
import {
  backoffMs,
  ensureDefaultSources,
  knownPostIds,
  listSources,
  markFailed,
  markRead,
  upsertPosts,
  type SourceRow,
} from "../lib/newsSocial";

let fetchImpl: typeof fetch = fetch;
/** Tests swap the network. */
export function useSocialFetch(next: typeof fetch | null): void {
  fetchImpl = next ?? fetch;
}

/** What one run did, for whoever invoked it by hand (and the tests). */
export interface SocialRun {
  read: string[];
  skipped: string[];
  failed: string[];
  posts: number;
}

/** When Meta says how long, that; else the usual doubling. */
const retryAt = (now: number, failures: number, regainMinutes?: number) =>
  now + (regainMinutes ? regainMinutes * 60_000 : backoffMs(failures));

async function readSource(
  source: SourceRow,
  token: string,
  igUserId: string,
  now: number,
): Promise<number> {
  const known = await knownPostIds(source.key);
  const { profile, posts, pages, usage } = await readDiscovery(source, {
    igUserId,
    token,
    isKnown: (id) => known.has(id),
    fetchImpl,
  });
  await upsertPosts(posts, now);
  // Close to the limit: this read counted, the next ones wait.
  const near = usage && usage.percent >= USAGE_BACKOFF_PERCENT;
  await markRead(source, now, profile, near ? retryAt(now, 1, usage.regainMinutes) : undefined);
  log.info("social source read", {
    source: source.key,
    posts: posts.length,
    new: posts.filter((post) => !known.has(post.id)).length,
    pages,
    ...(usage && { usagePercent: usage.percent }),
  });
  return posts.length;
}

/**
 * Reads every active social source of AI News (Phase 82) into the table. Run
 * by an EventBridge schedule every 20 minutes; the event's contents don't
 * matter. One source failing never stops the others, and nothing here
 * throws: a failure is written on the source's row (the app shows a kind
 * empty state) and tried again on the next run, or after the backoff when
 * Meta said "too many calls".
 */
export const handler = async (): Promise<SocialRun> => {
  const run: SocialRun = { read: [], skipped: [], failed: [], posts: 0 };
  const now = Date.now();
  const igUserId = process.env.META_IG_USER_ID?.trim();
  const token = await metaToken.get();
  if (!token || !igUserId) {
    log.error("social news not configured", { token: !!token, igUserId: !!igUserId });
    return run;
  }
  let sources: SourceRow[];
  try {
    sources = await listSources();
    if (sources.length === 0) {
      await ensureDefaultSources();
      sources = await listSources();
    }
  } catch (err) {
    log.error("social sources unreadable", errorFields(err));
    return run;
  }
  for (const source of sources) {
    if (!source.active || (source.retryAfter && source.retryAfter > now)) {
      run.skipped.push(source.key);
      continue;
    }
    try {
      run.posts += await readSource(source, token, igUserId, now);
      run.read.push(source.key);
    } catch (err) {
      run.failed.push(source.key);
      const meta = err instanceof MetaError ? err : null;
      const failures = (source.failures ?? 0) + 1;
      const retryAfter = meta?.rateLimited
        ? retryAt(now, failures, meta.usage?.regainMinutes)
        : undefined;
      log.warn("social source failed", {
        source: source.key,
        code: meta?.code,
        rateLimited: meta?.rateLimited ?? false,
        ...(retryAfter && { retryAfter: new Date(retryAfter).toISOString() }),
        ...errorFields(err),
      });
      await markFailed(
        source,
        now,
        {
          code: meta?.code ?? 0,
          message: err instanceof Error ? err.message : "failed",
        },
        retryAfter,
      ).catch((e: unknown) => log.error("social source state not saved", errorFields(e)));
    }
  }
  return run;
};
