import { GetParameterCommand, ParameterNotFound, SSMClient } from "@aws-sdk/client-ssm";
import { BatchWriteCommand, PutCommand, QueryCommand, UpdateCommand } from "@aws-sdk/lib-dynamodb";
import type { NewsSocialResponse } from "@mindfultech/shared";
import { mockClient } from "aws-sdk-client-mock";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { handler as api } from "../src/handlers/news-social";
import { handler as worker, useSocialFetch } from "../src/handlers/news-social-worker";
import type { HttpEvent } from "../src/lib/http";
import { DISCOVERY_MAX_PAGES, discoveryFields, readDiscovery, toPost } from "../src/lib/instagram";
import { graphGet, MetaError, metaToken, usageOf } from "../src/lib/meta";
import { backoffMs, BACKOFF_MAX_MS, socialArticle, socialArticles } from "../src/lib/newsSocial";
import { secretsManagerSecret } from "../src/lib/secret";
import { ddbMock, resetMocks } from "./helpers";

const secretsMock = mockClient(SSMClient);
const TABLE = "slack-test-news-social";
const TOKEN = "EAAtest-token-value";
const IG = "17841460003423969";
const NOW = Date.parse("2026-11-29T15:00:00Z");
const SOURCE = {
  pk: "SOURCE",
  sk: "instagram#evolving.ai",
  type: "instagram",
  username: "evolving.ai",
  displayName: "Evolving AI",
  active: true,
};

const media = (n: number, extra: object = {}) => ({
  id: `m${n}`,
  caption: `Post ${n}`,
  media_type: "IMAGE",
  media_product_type: "FEED",
  permalink: `https://www.instagram.com/p/m${n}/`,
  timestamp: `2026-11-${String(28 - Math.floor(n / 30)).padStart(2, "0")}T10:00:${String(59 - (n % 60)).padStart(2, "0")}+0000`,
  media_url: `https://scontent.cdninstagram.com/m${n}.jpg`,
  like_count: n,
  comments_count: 1,
  ...extra,
});

/** A Graph answer: one page of `items`, with the cursor of the next when there is one. */
const page = (items: object[], after?: string, headers: Record<string, string> = {}) =>
  new Response(
    JSON.stringify({
      business_discovery: {
        username: "evolving.ai",
        name: "Evolving AI",
        followers_count: 4_900_000,
        media_count: 5000,
        media: { data: items, ...(after && { paging: { cursors: { before: "b", after } } }) },
      },
      id: IG,
    }),
    { status: 200, headers },
  );
const graphError = (code: number, message: string, status = 400, headers = {}) =>
  new Response(JSON.stringify({ error: { message, type: "OAuthException", code } }), {
    status,
    headers,
  });

/** What each call asked for: its `fields`, and how it carried the token. */
const calls = (fetchMock: ReturnType<typeof vi.fn>) =>
  fetchMock.mock.calls.map(([url, init]) => ({
    url: String(url),
    fields: new URL(String(url)).searchParams.get("fields") ?? "",
    auth: (init as RequestInit).headers as Record<string, string>,
  }));

beforeEach(() => {
  resetMocks();
  secretsMock.reset();
  metaToken.reset();
  Object.assign(process.env, {
    NEWS_SOCIAL_TABLE: TABLE,
    META_IG_USER_ID: IG,
    META_TOKEN_SECRET_NAME: "mindfultech/whatsapp/token",
  });
  delete process.env.META_ACCESS_TOKEN;
  delete process.env.META_GRAPH_VERSION;
  secretsMock.on(GetParameterCommand).resolves({ Parameter: { Value: TOKEN } });
  vi.useFakeTimers({ now: NOW, toFake: ["Date"] });
});
afterEach(() => {
  useSocialFetch(null);
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("a secret in Secrets Manager", () => {
  it("is read by name once and cached for a few minutes", async () => {
    process.env.SOME_SECRET_NAME = "mindfultech/meta/app-secret";
    const secret = secretsManagerSecret("SOME_SECRET", "SOME_SECRET_NAME");
    secretsMock.on(GetParameterCommand).resolves({ Parameter: { Value: " s3cret\n" } });
    expect(await secret.get()).toBe("s3cret");
    expect(await secret.get()).toBe("s3cret");
    const sent = secretsMock.commandCalls(GetParameterCommand);
    expect(sent).toHaveLength(1);
    expect(sent[0]?.args[0].input).toEqual({
      Name: "/aws/reference/secretsmanager/mindfultech/meta/app-secret",
      WithDecryption: true,
    });
    // Replaced in Secrets Manager: picked up after the cache's five minutes.
    secretsMock.on(GetParameterCommand).resolves({ Parameter: { Value: "rotated" } });
    vi.setSystemTime(NOW + 5 * 60_000 + 1);
    expect(await secret.get()).toBe("rotated");
  });

  it("is null when it doesn't exist or can't be read, and never throws", async () => {
    process.env.SOME_SECRET_NAME = "missing";
    const secret = secretsManagerSecret("SOME_SECRET", "SOME_SECRET_NAME");
    secretsMock
      .on(GetParameterCommand)
      .rejects(new ParameterNotFound({ message: "no", $metadata: {} }));
    expect(await secret.get()).toBeNull();
    secret.reset();
    secretsMock.on(GetParameterCommand).rejects(new Error("AccessDenied"));
    expect(await secret.get()).toBeNull();
    // A failure isn't cached: the next call asks again.
    secretsMock.on(GetParameterCommand).resolves({ Parameter: { Value: "now" } });
    expect(await secret.get()).toBe("now");
  });
});

describe("the Graph API client", () => {
  it("pins the version, sends the token as a header and never in the address", async () => {
    const fetchMock = vi.fn().mockImplementation(() => Promise.resolve(page([])));
    await graphGet(IG, { fields: "id" }, TOKEN, fetchMock);
    const [call] = calls(fetchMock);
    expect(call?.url).toBe(`https://graph.facebook.com/v23.0/${IG}?fields=id`);
    expect(call?.url).not.toContain(TOKEN);
    expect(call?.auth.authorization).toBe(`Bearer ${TOKEN}`);
    process.env.META_GRAPH_VERSION = "v24.0";
    await graphGet(IG, { fields: "id" }, TOKEN, fetchMock);
    expect(calls(fetchMock)[1]?.url).toContain("/v24.0/");
  });

  it("turns Meta's errors into MetaError: rate limits by code, the token cut out of the text", async () => {
    for (const code of [4, 17, 32, 613]) {
      const fetchMock = vi.fn().mockResolvedValue(graphError(code, "Application request limit"));
      await expect(graphGet(IG, {}, TOKEN, fetchMock)).rejects.toMatchObject({
        code,
        rateLimited: true,
      });
    }
    const other = vi
      .fn()
      .mockResolvedValue(graphError(110, `Bad user, token ${TOKEN} was used`, 400));
    const err = await graphGet(IG, {}, TOKEN, other).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(MetaError);
    expect((err as MetaError).rateLimited).toBe(false);
    expect((err as MetaError).message).not.toContain(TOKEN);
    // The network failing is an error of ours, with no code.
    const down = vi.fn().mockRejectedValue(new Error(`connect failed ${TOKEN}`));
    const net = (await graphGet(IG, {}, TOKEN, down).catch((e: unknown) => e)) as MetaError;
    expect(net).toMatchObject({ code: 0, rateLimited: false });
    expect(net.message).not.toContain(TOKEN);
  });

  it("reads how close the limit is from the usage headers", () => {
    const headers = new Headers({
      "x-business-use-case-usage": JSON.stringify({
        "123": [
          {
            type: "instagram",
            call_count: 12,
            total_cputime: 95,
            total_time: 40,
            estimated_time_to_regain_access: 30,
          },
        ],
      }),
      "x-app-usage": JSON.stringify({ call_count: 20, total_cputime: 1, total_time: 2 }),
    });
    expect(usageOf(headers)).toEqual({ percent: 95, regainMinutes: 30 });
    expect(usageOf(new Headers())).toBeUndefined();
    expect(usageOf(new Headers({ "x-app-usage": "not json" }))).toBeUndefined();
  });
});

describe("Business Discovery", () => {
  it("builds the field list, with the cursor inside media.after(…) for later pages", () => {
    expect(discoveryFields("evolving.ai")).toBe(
      "business_discovery.username(evolving.ai){username,name,profile_picture_url,followers_count,media_count,media.limit(25){id,caption,media_type,media_product_type,permalink,timestamp,thumbnail_url,media_url,like_count,comments_count}}",
    );
    expect(discoveryFields("evolving.ai", "QVFIabc_-=")).toContain(
      "media.after(QVFIabc_-=).limit(25){id,",
    );
    // Nothing that could change the query ever gets into it.
    expect(() => discoveryFields("a){id},x(")).toThrow();
    expect(() => discoveryFields("evolving.ai", "x){id}")).toThrow();
  });

  it("keeps a reel's cover and a picture's own address, never a video file", () => {
    const key = "instagram#evolving.ai";
    const reel = toPost(
      media(1, {
        media_type: "VIDEO",
        media_product_type: "REELS",
        thumbnail_url: "https://cdn.example/cover.jpg",
        media_url: "https://cdn.example/video.mp4",
      }),
      key,
    );
    expect(reel).toMatchObject({ isVideo: true, imageUrl: "https://cdn.example/cover.jpg" });
    // A reel with no cover (and no media_url: music with rights): a card without a picture.
    const bare = toPost(
      media(2, { media_type: "VIDEO", media_url: undefined, thumbnail_url: undefined }),
      key,
    );
    expect(bare).toMatchObject({ isVideo: true, imageUrl: null });
    expect(toPost(media(3, { media_type: "VIDEO" }), key)?.imageUrl).toBeNull();
    // A feed picture has media_url and no thumbnail_url.
    expect(toPost(media(4), key)).toMatchObject({
      id: "m4",
      sourceKey: key,
      isVideo: false,
      isAlbum: false,
      imageUrl: "https://scontent.cdninstagram.com/m4.jpg",
      publishedAt: "2026-11-28T10:00:55.000Z",
      likes: 4,
      comments: 1,
    });
    // An album whose first item is a video.
    const album = toPost(
      media(5, { media_type: "CAROUSEL_ALBUM", media_url: "https://cdn.example/a.mp4?x=1" }),
      key,
    );
    expect(album).toMatchObject({ isAlbum: true, imageUrl: null });
    // Without an id, a date or a link there is no card.
    expect(toPost(media(6, { permalink: "javascript:alert(1)" }), key)).toBeNull();
    expect(toPost(media(7, { timestamp: "soon" }), key)).toBeNull();
    expect(toPost({ ...media(8), id: undefined }, key)).toBeNull();
  });

  const range = (from: number, to: number) =>
    Array.from({ length: to - from + 1 }, (_, i) => media(from + i));
  const source = { type: "instagram" as const, username: "evolving.ai" };

  it("a first read follows the cursors page by page, up to the limit", async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(page(range(1, 25), "c1"))
      .mockResolvedValueOnce(page(range(26, 50), "c2"))
      .mockResolvedValueOnce(page(range(51, 75), "c3"))
      .mockResolvedValueOnce(page(range(76, 100), "c4"))
      .mockResolvedValueOnce(page(range(101, 125), "c5"));
    const read = await readDiscovery(source, {
      igUserId: IG,
      token: TOKEN,
      isKnown: () => false,
      fetchImpl: fetchMock,
    });
    expect(read.pages).toBe(DISCOVERY_MAX_PAGES);
    expect(read.posts.map((p) => p.id)).toEqual(range(1, 100).map((m) => m.id));
    expect(read.profile).toEqual({ name: "Evolving AI", followers: 4_900_000 });
    const asked = calls(fetchMock).map((c) => c.fields);
    expect(asked[0]).toContain("media.limit(25){");
    expect(asked.slice(1).map((f) => /media\.after\((\w+)\)\.limit\(25\)/.exec(f)?.[1])).toEqual([
      "c1",
      "c2",
      "c3",
    ]);
  });

  it("stops at the first page with a post we already have", async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(page(range(1, 25), "c1"))
      .mockResolvedValueOnce(page(range(26, 50), "c2"));
    // Nothing new since the last read: one call.
    const same = await readDiscovery(source, {
      igUserId: IG,
      token: TOKEN,
      isKnown: (id) => id === "m3",
      fetchImpl: fetchMock,
    });
    expect(same.pages).toBe(1);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    // A whole page of new posts: the next one too, where the known ones begin.
    const again = vi
      .fn()
      .mockResolvedValueOnce(page(range(1, 25), "c1"))
      .mockResolvedValueOnce(page(range(26, 50), "c2"));
    const more = await readDiscovery(source, {
      igUserId: IG,
      token: TOKEN,
      isKnown: (id) => id === "m30",
      fetchImpl: again,
    });
    expect(more.pages).toBe(2);
    expect(more.posts).toHaveLength(50);
  });

  it("ends where the account does: no cursor, or an empty page", async () => {
    const last = vi.fn().mockResolvedValueOnce(page(range(1, 7)));
    const read = await readDiscovery(source, {
      igUserId: IG,
      token: TOKEN,
      isKnown: () => false,
      fetchImpl: last,
    });
    expect(read.pages).toBe(1);
    expect(read.posts).toHaveLength(7);
    const empty = vi
      .fn()
      .mockResolvedValueOnce(page(range(1, 25), "c1"))
      .mockResolvedValueOnce(page([], "c2"));
    const done = await readDiscovery(source, {
      igUserId: IG,
      token: TOKEN,
      isKnown: () => false,
      fetchImpl: empty,
    });
    expect(done.pages).toBe(2);
    expect(empty).toHaveBeenCalledTimes(2);
  });
});

describe("the social news worker", () => {
  const mockTable = (sources: object[], known: string[] = []) => {
    ddbMock
      .on(QueryCommand, { ExpressionAttributeValues: { ":pk": "SOURCE" } })
      .resolves({ Items: sources });
    ddbMock
      .on(QueryCommand, { ExpressionAttributeValues: { ":pk": "POST#instagram#evolving.ai" } })
      .resolves({ Items: known.map((id) => ({ id })) });
    ddbMock.on(BatchWriteCommand).resolves({});
    ddbMock.on(UpdateCommand).resolves({});
    ddbMock.on(PutCommand).resolves({});
  };
  const written = () =>
    ddbMock
      .commandCalls(BatchWriteCommand)
      .flatMap((c) => c.args[0].input.RequestItems?.[TABLE] ?? [])
      .map((r) => r.PutRequest?.Item as Record<string, unknown>);
  const update = () => ddbMock.commandCalls(UpdateCommand).at(-1)?.args[0].input;

  it("upserts each post by its id and marks the source read", async () => {
    mockTable([SOURCE], ["m2"]);
    useSocialFetch(vi.fn().mockResolvedValue(page([media(1), media(2), media(1)], "c1")));
    const run = await worker();
    expect(run).toEqual({ read: ["instagram#evolving.ai"], skipped: [], failed: [], posts: 3 });
    const rows = written();
    // The same id twice in one answer is one row.
    expect(rows.map((r) => r.id).sort()).toEqual(["m1", "m2"]);
    expect(rows.find((r) => r.id === "m1")).toMatchObject({
      pk: "POST#instagram#evolving.ai",
      sk: "2026-11-28T10:00:58.000Z#m1",
      permalink: "https://www.instagram.com/p/m1/",
      expiresAt: Math.floor(NOW / 1000) + 60 * 24 * 3600,
    });
    expect(update()).toMatchObject({
      Key: { pk: "SOURCE", sk: "instagram#evolving.ai" },
      UpdateExpression:
        "SET lastOkAt = :now, failures = :zero, profileName = :name, followers = :followers REMOVE lastError, retryAfter",
    });
  });

  it("writes the first source when the table has none", async () => {
    ddbMock
      .on(QueryCommand, { ExpressionAttributeValues: { ":pk": "SOURCE" } })
      .resolvesOnce({ Items: [] })
      .resolves({ Items: [SOURCE] });
    ddbMock.on(QueryCommand, { ProjectionExpression: "id" }).resolves({ Items: [] });
    ddbMock.on(BatchWriteCommand).resolves({});
    ddbMock.on(UpdateCommand).resolves({});
    ddbMock.on(PutCommand).resolves({});
    useSocialFetch(vi.fn().mockResolvedValue(page([media(1)])));
    const run = await worker();
    const put = ddbMock.commandCalls(PutCommand)[0]?.args[0].input;
    expect(put).toMatchObject({
      Item: { pk: "SOURCE", sk: "instagram#evolving.ai", displayName: "Evolving AI" },
      ConditionExpression: "attribute_not_exists(pk)",
    });
    expect(run.read).toEqual(["instagram#evolving.ai"]);
  });

  it("backs off after a rate limit and leaves the source alone until then", async () => {
    mockTable([{ ...SOURCE, failures: 1 }]);
    const fetchMock = vi.fn().mockResolvedValue(graphError(4, "Application request limit reached"));
    useSocialFetch(fetchMock);
    const run = await worker();
    expect(run).toMatchObject({ read: [], failed: ["instagram#evolving.ai"] });
    expect(written()).toEqual([]);
    const failed = update();
    expect(failed?.UpdateExpression).toContain("retryAfter = :retry");
    expect(failed?.ExpressionAttributeValues).toMatchObject({
      ":error": { code: 4, message: "Application request limit reached", at: NOW },
      // The second failure in a row: an hour.
      ":retry": NOW + 60 * 60_000,
    });
    // The next run, still inside the backoff: Meta isn't called.
    mockTable([{ ...SOURCE, failures: 2, retryAfter: NOW + 60 * 60_000 }]);
    fetchMock.mockClear();
    expect(await worker()).toMatchObject({ skipped: ["instagram#evolving.ai"], read: [] });
    expect(fetchMock).not.toHaveBeenCalled();
    // And after it: read again.
    vi.setSystemTime(NOW + 61 * 60_000);
    fetchMock.mockResolvedValue(page([media(1)]));
    expect((await worker()).read).toEqual(["instagram#evolving.ai"]);
  });

  it("waits as long as Meta says when the usage header is near the limit", async () => {
    mockTable([SOURCE]);
    const usage = JSON.stringify({
      "1": [
        { call_count: 96, total_cputime: 5, total_time: 5, estimated_time_to_regain_access: 45 },
      ],
    });
    useSocialFetch(
      vi
        .fn()
        .mockResolvedValue(page([media(1)], undefined, { "x-business-use-case-usage": usage })),
    );
    await worker();
    // The read counted; the next ones wait 45 minutes.
    expect(written()).toHaveLength(1);
    expect(update()?.ExpressionAttributeValues).toMatchObject({ ":retry": NOW + 45 * 60_000 });
  });

  it("records any other error and tries again next run, without stopping other sources", async () => {
    const other = { ...SOURCE, sk: "instagram#openai", username: "openai", displayName: "OpenAI" };
    mockTable([SOURCE, other, { ...SOURCE, sk: "instagram#off", username: "off", active: false }]);
    ddbMock
      .on(QueryCommand, { ExpressionAttributeValues: { ":pk": "POST#instagram#openai" } })
      .resolves({ Items: [] });
    useSocialFetch(
      vi
        .fn()
        .mockResolvedValueOnce(graphError(110, "The user is not an Instagram Business account"))
        .mockResolvedValueOnce(page([media(9)])),
    );
    const run = await worker();
    expect(run).toEqual({
      read: ["instagram#openai"],
      skipped: ["instagram#off"],
      failed: ["instagram#evolving.ai"],
      posts: 1,
    });
    const failed = ddbMock
      .commandCalls(UpdateCommand)
      .map((c) => c.args[0].input)
      .find((i) => String(i.UpdateExpression).includes("lastError = :error"));
    expect(failed?.UpdateExpression).not.toContain("retryAfter");
    expect(failed?.ExpressionAttributeValues?.[":error"]).toMatchObject({ code: 110 });
  });

  it("does nothing without the token, and never logs it", async () => {
    mockTable([SOURCE]);
    secretsMock.on(GetParameterCommand).resolves({});
    const fetchMock = vi.fn();
    useSocialFetch(fetchMock);
    expect(await worker()).toEqual({ read: [], skipped: [], failed: [], posts: 0 });
    expect(fetchMock).not.toHaveBeenCalled();
    // With it: nothing written to the logs carries the token, whatever happens.
    metaToken.reset();
    secretsMock.on(GetParameterCommand).resolves({ Parameter: { Value: TOKEN } });
    useSocialFetch(vi.fn().mockResolvedValue(graphError(190, `Invalid token ${TOKEN}`, 401)));
    await worker();
    const logged = [console.log, console.warn, console.error]
      .flatMap((fn) => vi.mocked(fn).mock.calls)
      .map((args) => args.join(" "))
      .join("\n");
    expect(logged).toContain("social source failed");
    expect(logged).not.toContain(TOKEN);
    expect(JSON.stringify(update()?.ExpressionAttributeValues)).not.toContain(TOKEN);
  });

  it("backs off for longer each time, up to six hours", () => {
    expect([1, 2, 3, 4].map((n) => backoffMs(n) / 60_000)).toEqual([30, 60, 120, 240]);
    expect(backoffMs(10)).toBe(BACKOFF_MAX_MS);
  });
});

describe("GET /news/social", () => {
  const event = (groups?: string[], routeKey = "GET /news/social"): HttpEvent =>
    ({
      version: "2.0",
      routeKey,
      rawPath: "/news/social",
      rawQueryString: "",
      headers: {},
      isBase64Encoded: false,
      requestContext: {
        http: { method: "GET", path: "/news/social" },
        authorizer: {
          jwt: {
            claims: {
              sub: "user-alice",
              email: "alice@example.com",
              ...(groups && { "cognito:groups": `[${groups.join(" ")}]` }),
            },
            scopes: [],
          },
        },
      },
    }) as unknown as HttpEvent;
  const post = (id: string, publishedAt: string) => ({
    pk: "POST#instagram#evolving.ai",
    sk: `${publishedAt}#${id}`,
    expiresAt: 1,
    id,
    sourceKey: "instagram#evolving.ai",
    caption: id,
    isVideo: false,
    isAlbum: false,
    permalink: `https://www.instagram.com/p/${id}/`,
    publishedAt,
    imageUrl: null,
  });

  it("answers from the table: active sources and their posts, newest first, no error text", async () => {
    ddbMock.on(QueryCommand, { ExpressionAttributeValues: { ":pk": "SOURCE" } }).resolves({
      Items: [
        {
          ...SOURCE,
          lastOkAt: NOW - 1000,
          lastError: { code: 4, message: "limit", at: NOW },
          failures: 1,
          followers: 4_900_000,
        },
        { ...SOURCE, sk: "instagram#off", username: "off", active: false },
        { ...SOURCE, sk: "instagram#bad", username: "not a handle!" },
      ],
    });
    ddbMock
      .on(QueryCommand, { ExpressionAttributeValues: { ":pk": "POST#instagram#evolving.ai" } })
      .resolves({
        Items: [post("b", "2026-11-28T10:00:00.000Z"), post("a", "2026-11-29T10:00:00.000Z")],
      });
    const result = (await api(event())) as { statusCode: number; body: string; headers: object };
    expect(result.statusCode).toBe(200);
    expect(result.headers).toMatchObject({ "cache-control": "private, max-age=300" });
    const body = JSON.parse(result.body) as NewsSocialResponse;
    expect(body.sources).toEqual([
      {
        key: "instagram#evolving.ai",
        type: "instagram",
        username: "evolving.ai",
        displayName: "Evolving AI",
        active: true,
        status: "error",
        updatedAt: NOW - 1000,
        followers: 4_900_000,
      },
    ]);
    expect(body.posts.map((p) => p.id)).toEqual(["a", "b"]);
    expect(body.posts[0]).not.toHaveProperty("pk");
    expect(body.posts[0]).not.toHaveProperty("expiresAt");
    const posts = ddbMock
      .commandCalls(QueryCommand)
      .map((c) => c.args[0].input)
      .find((i) => i.ExpressionAttributeValues?.[":pk"] !== "SOURCE");
    expect(posts).toMatchObject({ ScanIndexForward: false, Limit: 30 });
  });

  it("is empty, not an error, before the first read; and closed to guests", async () => {
    ddbMock.on(QueryCommand).resolves({ Items: [] });
    const empty = (await api(event())) as { statusCode: number; body: string };
    expect(JSON.parse(empty.body)).toEqual({ sources: [], posts: [] });
    expect(((await api(event(["guests"]))) as { statusCode: number }).statusCode).toBe(403);
    expect(
      ((await api(event(undefined, "POST /news/social"))) as { statusCode: number }).statusCode,
    ).toBe(404);
  });
});

describe("the social sources in the analysis (Phase 83)", () => {
  const NOW_MS = Date.UTC(2026, 10, 30, 12);
  const post = (id: string, hoursAgo: number, caption: string) => ({
    pk: "POST#instagram#evolving.ai",
    sk: `x#${id}`,
    id,
    sourceKey: "instagram#evolving.ai",
    caption,
    isVideo: false,
    isAlbum: false,
    permalink: `https://www.instagram.com/p/${id}/`,
    publishedAt: new Date(NOW_MS - hoursAgo * 3_600_000).toISOString(),
    imageUrl: null,
  });

  it("a post becomes a story with its caption, its link and where it comes from", () => {
    const story = socialArticle(
      post(
        "a1",
        1,
        "Sweden is moving away from screens in classrooms.\nMore in the caption  with   spaces.",
      ) as never,
      "Evolving AI",
    );
    expect(story).toMatchObject({
      title: "Sweden is moving away from screens in classrooms.",
      link: "https://www.instagram.com/p/a1/",
      sourceName: "Evolving AI (Instagram)",
      snippet: "Sweden is moving away from screens in classrooms. More in the caption with spaces.",
    });
  });

  it("reads the active sources' recent posts only, and never fails the analysis", async () => {
    ddbMock.on(QueryCommand, { TableName: TABLE }).callsFake(({ ExpressionAttributeValues }) => {
      const pk = ExpressionAttributeValues[":pk"];
      if (pk === "SOURCE") {
        return {
          Items: [
            {
              pk: "SOURCE",
              sk: "instagram#evolving.ai",
              type: "instagram",
              username: "evolving.ai",
              displayName: "Evolving AI",
              active: true,
            },
            {
              pk: "SOURCE",
              sk: "instagram#off",
              type: "instagram",
              username: "off",
              displayName: "Off",
              active: false,
            },
          ],
        };
      }
      return pk === "POST#instagram#evolving.ai"
        ? {
            Items: [
              post("new", 3, "ChatGPT launched 4 years ago today"),
              post("old", 80, "Old news"),
              post("empty", 2, "  "),
            ],
          }
        : { Items: [post("never", 1, "From an inactive source")] };
    });
    const stories = await socialArticles(NOW_MS, 48 * 3_600_000);
    expect(stories.map((s) => s.title)).toEqual(["ChatGPT launched 4 years ago today"]);
    expect(stories[0]!.sourceName).toBe("Evolving AI (Instagram)");
    ddbMock.on(QueryCommand, { TableName: TABLE }).rejects(new Error("down"));
    expect(await socialArticles(NOW_MS, 48 * 3_600_000)).toEqual([]);
  });
});
