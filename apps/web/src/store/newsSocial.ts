import { NEWS_SOCIAL_CACHE_SECONDS, type NewsSocialResponse } from "@mindfultech/shared";
import { create } from "zustand";
import { newsSocialApi, type NewsSocialApi } from "../lib/newsApi";

/**
 * AI News' social sources (Phase 82): the Instagram accounts it follows and
 * their posts, from our own server (a job reads Instagram every 20 minutes).
 * Loaded with the view and kept for the session. A failure here never
 * touches the rest of AI News: the tab shows that it couldn't load.
 */
export interface NewsSocialState {
  status: "idle" | "loading" | "ready" | "error";
  data: NewsSocialResponse | null;
  loadedAt: number;
  load: (force?: boolean) => Promise<void>;
  reset: () => void;
}

export function createNewsSocialStore(api: NewsSocialApi, now: () => number = Date.now) {
  return create<NewsSocialState>((set, get) => ({
    status: "idle",
    data: null,
    loadedAt: 0,
    load: async (force = false) => {
      const s = get();
      if (s.status === "loading") return;
      if (!force && s.data && now() - s.loadedAt < NEWS_SOCIAL_CACHE_SECONDS * 1000) return;
      set({ status: "loading" });
      try {
        set({ status: "ready", data: await api.list(force), loadedAt: now() });
      } catch {
        // What we had stays on screen.
        set({ status: get().data ? "ready" : "error" });
      }
    },
    reset: () => set({ status: "idle", data: null, loadedAt: 0 }),
  }));
}

export const useNewsSocial = createNewsSocialStore(newsSocialApi);
