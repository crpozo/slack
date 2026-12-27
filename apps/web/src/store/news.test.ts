import type { NewsResponse } from "@mindfultech/shared";
import { describe, expect, it, vi } from "vitest";
import type { NewsApi } from "../lib/newsApi";
import { createNewsStore } from "./news";

const response = (title = "Story", fetchedAt = 1, pubDate: string | null = null): NewsResponse => ({
  source: "TechCrunch",
  fetchedAt,
  articles: [
    {
      title,
      link: "https://techcrunch.com/a",
      snippet: "s",
      pubDate,
      imageUrl: null,
      sourceName: "TechCrunch",
    },
  ],
});

describe("news store", () => {
  it("loads once, then again only when older than 30 minutes or forced", async () => {
    let t = 1_000;
    const kept = vi.fn(async () => response("Story", t));
    const api: NewsApi = { list: vi.fn(async () => response()), kept };
    const store = createNewsStore(api, () => t);
    await store.getState().load();
    expect(store.getState()).toMatchObject({ status: "ready", error: null });
    await store.getState().load();
    expect(kept).toHaveBeenCalledTimes(1);
    expect(api.list).not.toHaveBeenCalled(); // just read: one request was enough
    t += 30 * 60_000;
    await store.getState().load();
    expect(api.list).toHaveBeenCalledTimes(1);
    await store.getState().load(true);
    expect(api.list).toHaveBeenCalledTimes(2);
    expect(kept).toHaveBeenCalledTimes(1);
    // Only the forced load (the Refresh button) asks the server to read the feed again.
    expect(vi.mocked(api.list).mock.calls.map(([refresh]) => refresh)).toEqual([false, true]);
  });

  describe("the list this browser got last time", () => {
    const now = Date.parse("2026-12-26T12:00:00Z");
    const hoursAgo = (h: number) => new Date(now - h * 3_600_000).toISOString();
    function opened(kept: NewsResponse) {
      let answer!: (r: NewsResponse) => void;
      const list = vi.fn(() => new Promise<NewsResponse>((resolve) => (answer = resolve)));
      const store = createNewsStore({ list, kept: vi.fn(async () => kept) }, () => now);
      const loading = store.getState().load();
      return { store, list, loading, answer: (r: NewsResponse) => answer(r) };
    }

    it("is on screen while the server reads the feeds, then the new one replaces it", async () => {
      const old = { ...response("Old", now - 3 * 3_600_000, hoursAgo(5)), stale: true };
      const { store, list, loading, answer } = opened(old);
      await vi.waitFor(() => expect(list).toHaveBeenCalledWith(false));
      expect(store.getState()).toMatchObject({ status: "loading", loadedAt: 0 });
      expect(store.getState().data?.articles.map((a) => a.title)).toEqual(["Old"]);
      expect(store.getState().data?.stale).toBeUndefined();
      answer(response("New", now, hoursAgo(1)));
      await loading;
      expect(store.getState()).toMatchObject({ status: "ready", loadedAt: now });
      expect(store.getState().data?.articles.map((a) => a.title)).toEqual(["New"]);
    });

    it("isn't shown when its stories are no longer news", async () => {
      const { store, list } = opened(response("Ancient", now - 72 * 3_600_000, hoursAgo(73)));
      await vi.waitFor(() => expect(list).toHaveBeenCalled());
      expect(store.getState().data).toBeNull();
    });

    it("doesn't come back after signing out", async () => {
      const { store, list, loading } = opened(response("Old", now - 3_600_000, hoursAgo(2)));
      store.getState().reset();
      await loading;
      expect(list).not.toHaveBeenCalled();
      expect(store.getState().data).toBeNull();
    });
  });

  it("an error with nothing loaded is an error; with articles on screen, they stay", async () => {
    const down = vi.fn(async () => Promise.reject(new Error("Couldn't reach TechCrunch")));
    const api: NewsApi = { list: down, kept: down };
    const store = createNewsStore(api);
    await store.getState().load();
    expect(store.getState()).toMatchObject({ status: "error", error: "Couldn't reach TechCrunch" });

    const flaky: NewsApi = {
      kept: vi.fn(async () => response("Story", Date.now())),
      list: vi.fn().mockRejectedValueOnce(new Error("offline")),
    };
    const kept = createNewsStore(flaky);
    await kept.getState().load();
    await kept.getState().load(true);
    expect(kept.getState()).toMatchObject({ status: "ready", error: "offline" });
    expect(kept.getState().data?.articles).toHaveLength(1);
  });
});
