import { NEWS_SOCIAL_CACHE_SECONDS, type NewsSocialResponse } from "@mindfultech/shared";
import { forbidden, httpHandler, notFound, type HttpResult } from "../lib/http";
import { latestPosts, listSources, publicSource } from "../lib/newsSocial";

/**
 * `GET /news/social` (Phase 82): the social sources of AI News and their
 * newest posts, from our own table. It never calls Meta: the worker does, on
 * its schedule. A source that couldn't be read is listed with what we had.
 */
export const handler = httpHandler(async (event, caller): Promise<HttpResult> => {
  if (event.routeKey !== "GET /news/social") throw notFound(`No route for ${event.routeKey}`);
  if (caller.role === "guest") throw forbidden("Guests only have access to their boards");
  const sources = (await listSources()).filter((source) => source.active);
  const lists = await Promise.all(sources.map((source) => latestPosts(source.key)));
  const body: NewsSocialResponse = {
    sources: sources.map(publicSource),
    posts: lists.flat().sort((a, b) => b.publishedAt.localeCompare(a.publishedAt)),
  };
  return {
    statusCode: 200,
    headers: {
      "content-type": "application/json",
      "cache-control": `private, max-age=${NEWS_SOCIAL_CACHE_SECONDS}`,
    },
    body: JSON.stringify(body),
  };
});
