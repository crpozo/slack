import type {
  AskNewsInput,
  AskNewsResponse,
  NewsInsightsResponse,
  NewsRefreshResponse,
  NewsResponse,
  NewsSocialResponse,
} from "@mindfultech/shared";
import { request } from "./tasksApi";

/**
 * AI News (Phase 35b), on the same HTTP API and auth as the Task Manager.
 * The server answers with `Cache-Control: max-age`, so the browser reuses a
 * response for up to 30 minutes without asking again. `refresh` ("Refresh
 * news") asks the server to read the feed again now, past both caches.
 */
export const newsApi = {
  list: (refresh = false) =>
    refresh
      ? request<NewsResponse>("GET", "/news?refresh=1", undefined, { cache: "no-store" })
      : request<NewsResponse>("GET", "/news"),
  /**
   * The last list this browser was given, however old, without waiting for the
   * server (which may have to read every feed again: 4 to 5 seconds). With none
   * kept, it's the usual request. Nothing new is stored: it's the browser's own
   * copy of `GET /news`, the same for everyone.
   */
  kept: () => request<NewsResponse>("GET", "/news", undefined, { cache: "force-cache" }),
};

export type NewsApi = typeof newsApi;

/**
 * AI Insights (Phase 39): the morning's analysis, and "Refresh news": a fresh
 * one now (members at most every 5 minutes; the answer says when otherwise).
 */
export const newsInsightsApi = {
  latest: () => request<NewsInsightsResponse>("GET", "/news/insights"),
  refresh: () => request<NewsRefreshResponse>("POST", "/news/refresh"),
};

export type NewsInsightsApi = typeof newsInsightsApi;

/** "Pregunta a la IA" (Phase 50): a question about today's news, with the chat so far. */
export const newsChatApi = {
  ask: (input: AskNewsInput) => request<AskNewsResponse>("POST", "/news/ask", input),
};

export type NewsChatApi = typeof newsChatApi;

/** AI News' social sources and their posts (Phase 82), read from our own table. */
export const newsSocialApi = {
  list: (refresh = false) =>
    request<NewsSocialResponse>(
      "GET",
      "/news/social",
      undefined,
      refresh ? { cache: "no-store" } : undefined,
    ),
};

export type NewsSocialApi = typeof newsSocialApi;
