import { readFileSync } from "node:fs";
import { beforeEach, describe, expect, it, vi } from "vitest";

// Runs the real public/sw.js against an in-memory Cache Storage and "server".
const SOURCE = readFileSync(new URL("../../public/sw.js", import.meta.url), "utf8");
const ORIGIN = "https://app.test";
const pathOf = (input: string | Request) =>
  new URL(typeof input === "string" ? input : input.url, ORIGIN).pathname;

function fakeCaches() {
  const stores = new Map<string, Map<string, Response>>();
  const open = (name: string) => {
    const store = stores.get(name) ?? new Map<string, Response>();
    stores.set(name, store);
    return {
      match: async (key: string | Request) => store.get(pathOf(key))?.clone(),
      put: async (key: string | Request, res: Response) => void store.set(pathOf(key), res),
      delete: async (key: string | Request) => store.delete(pathOf(key)),
      keys: async () => [...store.keys()].map((path) => new Request(ORIGIN + path)),
    };
  };
  return {
    stores,
    broken: false,
    async open(name: string) {
      if (this.broken) throw new DOMException("no quota", "QuotaExceededError");
      return open(name);
    },
    delete: async (name: string) => stores.delete(name),
  };
}

const html = (v: string) =>
  `<html><script type="module" crossorigin src="/assets/index-${v}.js"></script>` +
  `<link rel="stylesheet" crossorigin href="/assets/index-${v}.css"></html>`;
const typed = (body: string, type: string) =>
  new Response(body, { headers: { "content-type": type } });

/** What S3 holds: every file of every version so far (nothing is ever pruned there). */
function deploy(files: Record<string, string>, v: string, config = `{"userPoolId":"pool-1"}`) {
  files["/index.html"] = html(v);
  files["/config.json"] = config;
  files[`/assets/index-${v}.js`] = `import("./Tasks-${v}.js")`;
  files[`/assets/Tasks-${v}.js`] = "tasks";
  files[`/assets/index-${v}.css`] = "body{}";
}

function worker(source = SOURCE) {
  const files: Record<string, string> = {};
  const net = { online: true };
  const caches = fakeCaches();
  const listeners: Record<string, (event: unknown) => void> = {};
  // Like CloudFront: a path that doesn't exist answers index.html with a 200.
  const fetchMock = vi.fn(async (input: string | Request) => {
    if (!net.online) throw new TypeError("offline");
    const path = pathOf(input);
    const body = files[path];
    if (body === undefined || path.endsWith(".html"))
      return typed(files["/index.html"]!, "text/html");
    const type = path.endsWith(".json") ? "application/json" : "text/javascript";
    return typed(body, type);
  });
  const clientPath = { value: "/app" };
  const self = {
    addEventListener: (type: string, l: (event: unknown) => void) => (listeners[type] = l),
    skipWaiting: () => {},
    location: new URL(`${ORIGIN}/sw.js`),
    clients: {
      claim: async () => {},
      get: async () => ({ url: ORIGIN + clientPath.value }),
    },
  };
  const quiet = { log: () => {}, error: () => {} };
  new Function("self", "caches", "fetch", "console", source)(self, caches, fetchMock, quiet);

  /** Sends a request through the worker: the answer's text, or `null` if it lets it pass. */
  async function request(path: string, init: Partial<Request> = {}, origin = ORIGIN) {
    const pending: Promise<unknown>[] = [];
    let answer: Promise<Response> | null = null;
    listeners.fetch?.({
      request: { method: "GET", mode: "cors", headers: new Headers(), url: origin + path, ...init },
      clientId: "c",
      respondWith: (r: Promise<Response>) => (answer = r),
      waitUntil: (p: Promise<unknown>) => pending.push(p),
    });
    const text = answer ? await (await (answer as Promise<Response>)).text() : null;
    await Promise.all(pending);
    return text;
  }
  const launch = (path = "/app") => request(path, { mode: "navigate" });
  async function sync(fresh = true) {
    const pending: Promise<unknown>[] = [];
    let result: unknown;
    listeners.message!({
      data: { type: "app.sync", fresh },
      ports: [{ postMessage: (r: unknown) => (result = r) }],
      waitUntil: (p: Promise<unknown>) => pending.push(p),
    });
    await Promise.all(pending);
    return result;
  }
  const savedAssets = () => [...(caches.stores.get("slack-assets-v1")?.keys() ?? [])].sort();
  return {
    files,
    net,
    caches,
    listeners,
    fetchMock,
    clientPath,
    request,
    launch,
    sync,
    savedAssets,
  };
}

describe("the app saved by the service worker", () => {
  let sw: ReturnType<typeof worker>;
  beforeEach(async () => {
    sw = worker();
    deploy(sw.files, "v1");
    await sw.launch();
  });

  it("opens without a network: page, settings and files", async () => {
    sw.net.online = false;
    expect(await sw.launch("/app/ch_1")).toBe(html("v1"));
    expect(await sw.request("/config.json")).toContain("pool-1");
    expect(await sw.request("/assets/index-v1.js")).toContain("Tasks-v1");
  });

  it("opens the previous version once after a deploy, then the new one", async () => {
    deploy(sw.files, "v2", `{"userPoolId":"pool-2"}`);
    expect(await sw.launch()).toBe(html("v1"));
    expect(await sw.launch()).toBe(html("v2"));
    expect(await sw.request("/config.json")).toContain("pool-2");
  });

  it("after a week without a check, waits for the new version instead of opening the old one", async () => {
    deploy(sw.files, "v2");
    vi.spyOn(Date, "now").mockReturnValue(Date.now() + 8 * 24 * 60 * 60 * 1000);
    expect(await sw.launch()).toBe(html("v2"));
    vi.restoreAllMocks();
  });

  it("after a week without a check, still opens offline", async () => {
    sw.net.online = false;
    vi.spyOn(Date, "now").mockReturnValue(Date.now() + 8 * 24 * 60 * 60 * 1000);
    expect(await sw.launch()).toBe(html("v1"));
    vi.restoreAllMocks();
  });

  it("picks up new settings alone, without a new build", async () => {
    sw.files["/config.json"] = `{"userPoolId":"pool-2"}`;
    await sw.launch();
    expect(await sw.request("/config.json")).toContain("pool-2");
  });

  it("keeps the whole previous version while a file of the new one is missing", async () => {
    deploy(sw.files, "v2", `{"userPoolId":"pool-2"}`);
    delete sw.files["/assets/index-v2.css"]; // CloudFront answers it with index.html and a 200
    expect(await sw.sync()).toBe("incomplete");
    expect(await sw.launch()).toBe(html("v1"));
    expect(await sw.request("/config.json")).toContain("pool-1");
    expect(sw.savedAssets()).not.toContain("/assets/index-v2.css");
    sw.files["/assets/index-v2.css"] = "body{}";
    expect(await sw.sync()).toBe("ok");
    expect(await sw.launch()).toBe(html("v2"));
  });

  it("never saves a page under the name of a file", async () => {
    expect(await sw.request("/assets/gone.js")).toBe(html("v1"));
    expect(sw.savedAssets()).not.toContain("/assets/gone.js");
  });

  it("deletes files two versions old and keeps the lazy pieces an open tab may load", async () => {
    await sw.request("/assets/Tasks-v1.js");
    deploy(sw.files, "v2");
    await sw.launch();
    expect(sw.savedAssets()).toContain("/assets/Tasks-v1.js");
    await sw.request("/assets/Tasks-v2.js");
    deploy(sw.files, "v3");
    await sw.launch();
    expect(sw.savedAssets()).toEqual(
      ["Tasks-v2.js", "index-v2.css", "index-v2.js", "index-v3.css", "index-v3.js"].map(
        (f) => `/assets/${f}`,
      ),
    );
    // A tab still on v1 gets its piece from the network.
    expect(await sw.request("/assets/Tasks-v1.js")).toBe("tasks");
  });

  it("lets everything else pass", async () => {
    for (const path of ["/call/room?t=1", "/call/pip", "/version.json", "/icons/icon-192.png"]) {
      expect(await sw.request(path, { mode: "navigate" })).toBeNull();
    }
    // The check for new versions reads the network, never the saved page.
    expect(await sw.request("/index.html")).toBeNull();
    expect(await sw.request("/assets/a.js", { method: "POST" })).toBeNull();
    expect(
      await sw.request("/assets/a.wav", { headers: new Headers({ range: "bytes=0-" }) }),
    ).toBeNull();
    expect(await sw.request("/assets/a.js", {}, "https://bucket.s3.amazonaws.com")).toBeNull();
    expect(await sw.request("/app", { mode: "navigate" }, "https://api.test")).toBeNull();
  });

  it("gives a call link, whose page comes from the network, the network's settings", async () => {
    sw.files["/config.json"] = `{"userPoolId":"pool-2"}`;
    sw.clientPath.value = "/call/room";
    expect(await sw.request("/config.json")).toContain("pool-2");
  });

  it("falls back to the network when Cache Storage fails", async () => {
    sw.caches.broken = true;
    sw.files["/config.json"] = `{"userPoolId":"pool-2"}`;
    expect(await sw.launch()).toBe(html("v1"));
    expect(await sw.request("/config.json")).toContain("pool-2");
    expect(await sw.request("/assets/index-v1.js")).toContain("Tasks-v1");
    expect(await sw.sync()).toBe("failed");
  });

  it("checks once per launch, and again when asked for a fresh one", async () => {
    sw.fetchMock.mockClear();
    await sw.sync(false);
    expect(sw.fetchMock).not.toHaveBeenCalled();
    await sw.sync(true);
    expect(sw.fetchMock).toHaveBeenCalledTimes(2);
  });
});

it("ignores messages from another origin", () => {
  const postMessage = vi.fn();
  worker().listeners.message!({
    origin: "https://evil.test",
    data: { type: "app.sync", fresh: true },
    ports: [{ postMessage }],
    waitUntil: () => expect.unreachable(),
  });
  expect(postMessage).not.toHaveBeenCalled();
});

it("saves nothing when the page isn't a build (`pnpm dev`)", async () => {
  const sw = worker();
  sw.files["/index.html"] = `<script type="module" src="/src/main.tsx"></script>`;
  sw.files["/config.json"] = "{}";
  await sw.launch();
  expect(sw.caches.stores.get("slack-shell-v1")?.size ?? 0).toBe(0);
});

it("switched off, it deletes what was saved and handles no request", async () => {
  const off = SOURCE.replace("const SAVE_APP = true", "const SAVE_APP = false");
  expect(off).not.toBe(SOURCE);
  const sw = worker(off);
  await (await sw.caches.open("slack-shell-v1")).put("/index.html", new Response("old"));
  const pending: Promise<unknown>[] = [];
  sw.listeners.activate!({ waitUntil: (p: Promise<unknown>) => pending.push(p) });
  await Promise.all(pending);
  expect(sw.caches.stores.size).toBe(0);
  expect(sw.listeners.fetch).toBeUndefined();
  expect(await sw.sync()).toBe("off");
  expect(sw.listeners.push).toBeDefined();
});
