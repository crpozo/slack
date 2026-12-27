import { NEWS_CACHE_SECONDS, NEWS_MAX_AGE_MS, type NewsResponse } from "@mindfultech/shared";
import { create } from "zustand";
import { newsApi, type NewsApi } from "../lib/newsApi";

/**
 * The AI News view's data (Phase 35b): loaded when the view opens, kept for
 * the session, and asked for again once older than the server's cache (the
 * browser answers repeats from its own cache meanwhile).
 *
 * Opening the view with nothing loaded shows the list this browser got last
 * time while the server reads the feeds again, and then the new one: the same
 * as coming back to the view after half an hour.
 */
export interface NewsState {
  status: "idle" | "loading" | "ready" | "error";
  data: NewsResponse | null;
  error: string | null;
  /** When it was last loaded (epoch ms). */
  loadedAt: number;
  /** Loads unless what we have is still fresh (`force`: always, and the feed is read again). */
  load: (force?: boolean) => Promise<void>;
  reset: () => void;
}

/** A list read this recently was read for this very request (or as good as): no need for another. */
const JUST_READ_MS = 60_000;

/** An old list as the server would give it now: without the stories that are no longer news. */
function stillNews({ stale: _stale, ...data }: NewsResponse, now: number): NewsResponse {
  void _stale;
  const isNews = (pubDate: string | null) =>
    !!pubDate && Date.parse(pubDate) >= now - NEWS_MAX_AGE_MS;
  return { ...data, articles: data.articles.filter((a) => isNews(a.pubDate)) };
}

export function createNewsStore(api: NewsApi, now: () => number = Date.now) {
  return create<NewsState>((set, get) => ({
    status: "idle",
    data: null,
    error: null,
    loadedAt: 0,
    load: async (force = false) => {
      const s = get();
      if (s.status === "loading") return;
      if (!force && s.data && now() - s.loadedAt < NEWS_CACHE_SECONDS * 1000) return;
      set({ status: "loading", error: null });
      try {
        if (!force && !s.data) {
          const kept = await api.kept();
          if (Math.abs(now() - kept.fetchedAt) < JUST_READ_MS) {
            set({ status: "ready", data: kept, loadedAt: now() });
            return;
          }
          // Signed out meanwhile: don't bring it back.
          if (get().status !== "loading") return;
          const shown = stillNews(kept, now());
          if (shown.articles.length > 0) set({ data: shown });
        }
        const data = await api.list(force);
        set({ status: "ready", data, loadedAt: now() });
      } catch (err) {
        set({
          // What we had stays on screen; the error says why it isn't newer.
          status: get().data ? "ready" : "error",
          error: err instanceof Error ? err.message : "Couldn't load the news.",
        });
      }
    },
    reset: () => set({ status: "idle", data: null, error: null, loadedAt: 0 }),
  }));
}

export const useNews = createNewsStore(newsApi);
