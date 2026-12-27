// Service worker (Phase 8): shows Web Push notifications and opens the
// conversation when one is clicked. Served with Cache-Control: no-cache so
// updates reach every browser. It also keeps the app's own files on the device
// (see "The app, saved on the device" below); never anything of a person.
//
// Debugging on iPhone: Settings → Safari → Advanced → Web Inspector, then on a
// Mac, Safari → Develop → <phone> → Service Workers. Every step logs as `[sw]`.

const log = (...args) => console.log("[sw]", ...args);
const logError = (...args) => console.error("[sw]", ...args);

/**
 * Off switch for the saved app: set it to `false` and deploy. Every device picks
 * up the new sw.js on its next launch, deletes what it had saved and goes back
 * to loading everything from the network. Notifications don't depend on it.
 */
const SAVE_APP = true;

self.addEventListener("install", () => {
  log("installed");
  self.skipWaiting();
});
self.addEventListener("activate", (event) => {
  log("activated");
  event.waitUntil(Promise.all([self.clients.claim(), SAVE_APP ? undefined : forgetApp()]));
  // Not waited for: until `activate` ends, every request of the page is on hold.
  if (SAVE_APP) void syncApp();
});

// ---------------------------------------------------------------------------
// The app, saved on the device. Opening the installed app used to wait for
// index.html and config.json over the network every time. Now a launch gets the
// saved copy at once and the worker checks for a newer one behind it:
//   - SHELL holds one version: /index.html and /config.json (both public, the
//     same for everyone). Every launch checks them, and a change replaces them
//     for the next launch (or the banner's Reload). After a week without a check
//     the launch waits for it a few seconds, so nobody opens a very old app.
//   - ASSETS holds /assets/* files, whose names carry a hash of their content,
//     so a copy can never be out of date. Unused ones go when a version changes.
// A new version replaces the saved one only once all the files its index.html
// names are saved. Anything else (API, WebSocket, attachments, call links,
// icons, Range requests) never goes through here, and any Cache Storage error
// falls back to the network. The names are also in src/lib/updates.ts.
// ---------------------------------------------------------------------------
const SHELL = "slack-shell-v1";
const ASSETS = "slack-assets-v1";
/** When the saved version was last found to be the current one (a time, in `SHELL`). */
const CHECKED = "/checked-at";
const MAX_AGE_MS = 7 * 24 * 60 * 60 * 1000;
const OLD_COPY_WAIT_MS = 4_000;
/** A launch's own check and the page's question a moment later are one. */
const SYNC_REUSE_MS = 30_000;

const isAsset = (path) => path.startsWith("/assets/");
/** The app's screens. Not /call/*: links for outsiders and the desktop's call window. */
const isAppPath = (path) => path === "/" || path === "/login" || /^\/app(\/|$)/.test(path);

/** CloudFront answers a missing file with index.html and a 200: that is not the file. */
const isRealAsset = (res) => res.ok && !/text\/html/i.test(res.headers.get("content-type") ?? "");

/** A saved response, or `undefined` (also when Cache Storage fails). */
async function saved(cacheName, path) {
  try {
    return await (await caches.open(cacheName)).match(path, { ignoreVary: true });
  } catch (err) {
    logError("saved copy unreadable", err);
    return undefined;
  }
}

/** The /assets/ files index.html names: the app can't start without them. */
const assetsNamedBy = (html) => [
  ...new Set([...html.matchAll(/\b(?:src|href)="(\/assets\/[^"]+)"/g)].map((m) => m[1])),
];

class MissingFile extends Error {}

async function saveAsset(cache, path) {
  if (await cache.match(path, { ignoreVary: true })) return;
  const res = await fetch(path);
  if (!isRealAsset(res)) throw new MissingFile(path);
  await cache.put(path, res);
}

/**
 * Deletes the saved files that neither of the two versions (`htmls`: the new
 * one and the one it replaces, still open in some tab) can reach. A lazy piece
 * is named in the text of the file that loads it, so names are followed from
 * index.html down. One deleted too many only costs a download: S3 keeps them all.
 */
async function prune(cache, htmls) {
  const left = new Map(
    (await cache.keys()).map((req) => [new URL(req.url).pathname.split("/").pop(), req]),
  );
  const texts = [...htmls];
  while (texts.length > 0 && left.size > 0) {
    const text = texts.pop();
    for (const [name, req] of left) {
      if (!text.includes(name)) continue;
      left.delete(name);
      if (/\.(js|css)$/.test(name)) texts.push(await (await cache.match(req)).text());
    }
  }
  await Promise.all([...left.values()].map((req) => cache.delete(req)));
}

/** Brings the saved version up to date: "ok", "incomplete" (a file is missing) or "failed". */
async function checkApp() {
  try {
    const [page, config] = await Promise.all(
      ["/index.html", "/config.json"].map((path) => fetch(path, { cache: "no-cache" })),
    );
    if (!page.ok || !config.ok) return "failed";
    const [html, settings] = await Promise.all([page.clone().text(), config.clone().text()]);
    JSON.parse(settings); // Not JSON (a host without one answers with a page): throws, nothing is saved.
    const named = assetsNamedBy(html);
    if (!named.some((path) => path.endsWith(".js"))) return "failed"; // Not a build (`pnpm dev`).

    const shell = await caches.open(SHELL);
    const [oldPage, oldConfig] = await Promise.all([
      shell.match("/index.html", { ignoreVary: true }),
      shell.match("/config.json", { ignoreVary: true }),
    ]);
    const oldHtml = await oldPage?.text();
    if (oldHtml !== html) {
      const assets = await caches.open(ASSETS);
      await Promise.all(named.map((path) => saveAsset(assets, path)));
    }
    // The settings first: a saved page always has settings at least as new as itself.
    if ((await oldConfig?.text()) !== settings) await shell.put("/config.json", config);
    if (oldHtml !== html) {
      await shell.put("/index.html", page);
      log("version saved", { files: named.length });
      if (oldHtml) {
        await prune(await caches.open(ASSETS), [html, oldHtml]).catch((err) =>
          logError("clean-up failed", err),
        );
      }
    }
    await shell.put(CHECKED, new Response(String(Date.now())));
    return "ok";
  } catch (err) {
    logError("saving the app failed", err);
    return err instanceof MissingFile ? "incomplete" : "failed";
  }
}

let syncing = null;
let lastSync = { at: 0, result: "failed" };
function syncApp() {
  syncing ??= checkApp().then((result) => {
    lastSync = { at: Date.now(), result };
    syncing = null;
    return result;
  });
  return syncing;
}

async function forgetApp() {
  await Promise.all([SHELL, ASSETS].map((name) => caches.delete(name))).catch((err) =>
    logError("deleting the saved app failed", err),
  );
}

/** The saved page; one not checked in a week waits for `sync` first (and still opens offline). */
async function pageFor(event, sync) {
  const [copy, checked] = await Promise.all([saved(SHELL, "/index.html"), saved(SHELL, CHECKED)]);
  if (!copy) return fetch(event.request);
  const checkedAt = checked ? Number(await checked.text()) : 0;
  if (Date.now() - checkedAt < MAX_AGE_MS) return copy;
  await Promise.race([sync, new Promise((resolve) => setTimeout(resolve, OLD_COPY_WAIT_MS))]);
  return (await saved(SHELL, "/index.html")) ?? copy;
}

/** Settings go with the page: only a page opened from the saved copy gets the saved ones. */
async function configFor(event) {
  const client = await self.clients.get(event.clientId).catch(() => undefined);
  const page = client?.url || event.request.referrer; // Without a client, the page that asks.
  const own = page && isAppPath(new URL(page).pathname);
  const copy = own && (await saved(SHELL, "/index.html")) && (await saved(SHELL, "/config.json"));
  return copy || fetch(event.request);
}

async function assetFor(event, path) {
  const copy = await saved(ASSETS, path);
  if (copy) return copy;
  const res = await fetch(event.request);
  if (isRealAsset(res)) {
    const copyToSave = res.clone();
    event.waitUntil(
      caches
        .open(ASSETS)
        .then((cache) => cache.put(path, copyToSave))
        .catch((err) => logError("file not saved", err)),
    );
  }
  return res;
}

if (SAVE_APP) {
  self.addEventListener("fetch", (event) => {
    const { request } = event;
    if (request.method !== "GET" || request.headers.has("range")) return;
    const url = new URL(request.url);
    if (url.origin !== self.location.origin) return;
    if (request.mode === "navigate") {
      if (!isAppPath(url.pathname)) return;
      const sync = syncApp();
      event.respondWith(pageFor(event, sync));
      event.waitUntil(sync);
    } else if (url.pathname === "/config.json") {
      event.respondWith(configFor(event));
    } else if (isAsset(url.pathname)) {
      event.respondWith(assetFor(event, url.pathname));
    }
  });
}

// The page asks for the saved version to be brought up to date (lib/updates.ts):
// right after opening, and (`fresh`) when its Reload button is pressed.
self.addEventListener("message", (event) => {
  if (event.origin && event.origin !== self.location.origin) return;
  if (event.data?.type !== "app.sync") return;
  const reply = (result) => event.ports[0]?.postMessage(result);
  if (!SAVE_APP) return reply("off");
  if (!event.data.fresh && !syncing && Date.now() - lastSync.at < SYNC_REUSE_MS) {
    return reply(lastSync.result);
  }
  event.waitUntil(syncApp().then(reply));
});

/**
 * Where a tap goes: the payload's `url`, else (Phase 53) the conversation of a
 * message push (`channelId`), else the app's home.
 */
function targetPath(data) {
  if (typeof data.url === "string" && data.url.startsWith("/")) return data.url;
  if (typeof data.channelId === "string" && data.channelId) {
    return `/app/${encodeURIComponent(data.channelId)}`;
  }
  return "/";
}

/** The payload sent by the server (`PushPayload`), or a plain-text fallback. */
function parsePayload(event) {
  if (!event.data) return {};
  try {
    return event.data.json();
  } catch {
    return { body: event.data.text() };
  }
}

self.addEventListener("push", (event) => {
  const data = parsePayload(event);
  const title = typeof data.title === "string" && data.title ? data.title : "MindfulTech Slack";
  // One notification per conversation (the tag is the channel/DM id): a newer
  // message replaces the older one of the same chat and re-announces it, while
  // notifications from different chats stack.
  const tag =
    typeof data.tag === "string" && data.tag
      ? data.tag
      : typeof data.channelId === "string" && data.channelId
        ? data.channelId
        : undefined;
  log("push received", { tag, kind: data.kind, channelType: data.channelType });
  // iOS (and Chrome) revoke the subscription when a push shows no notification:
  // always show one, even for an unparseable payload.
  event.waitUntil(
    self.registration
      .showNotification(title, {
        body: typeof data.body === "string" ? data.body : "",
        tag,
        renotify: tag !== undefined,
        // Never a silent notification: the server asks for the device's native
        // alert tone (`sound: "default"`), which iOS plays unless `silent` is set.
        silent: false,
        vibrate: [120, 60, 120],
        icon: "/icons/icon-192.png?v=b0ae91fbc6",
        badge: "/icons/badge-96.png?v=b0ae91fbc6",
        data: {
          url: targetPath(data),
          ...(typeof data.channelId === "string" && { channelId: data.channelId }),
        },
      })
      .then(
        () => log("notification shown", { tag }),
        (err) => logError("showNotification failed", err),
      ),
  );
});

// The push service replaced this device's subscription (iOS does so after a
// while, Chrome after a key change). Re-subscribe with the same key right away
// so the device keeps a working endpoint; the app saves it on its next launch
// (it always re-sends the current subscription after sign-in).
self.addEventListener("pushsubscriptionchange", (event) => {
  const key = event.oldSubscription?.options?.applicationServerKey ?? null;
  log("subscription changed", { hadKey: key !== null });
  if (!key) return;
  event.waitUntil(
    self.registration.pushManager
      .subscribe({ userVisibleOnly: true, applicationServerKey: key })
      .then(async (subscription) => {
        log("re-subscribed", { host: new URL(subscription.endpoint).host });
        const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
        for (const client of windows) client.postMessage({ type: "push.resubscribed" });
      })
      .catch((err) => logError("re-subscribe failed", err)),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const target = new URL(event.notification.data?.url ?? "/", self.location.origin);
  log("notification clicked", { path: target.pathname });
  // Only ever open pages of this app.
  if (target.origin !== self.location.origin) return;
  event.waitUntil(
    (async () => {
      try {
        const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
        const open = windows.find((client) => new URL(client.url).origin === target.origin);
        if (open) {
          await open.focus();
          // The SPA navigates itself (keeps its WebSocket and state).
          open.postMessage({ type: "navigate", path: target.pathname });
          return;
        }
        await self.clients.openWindow(target.href);
      } catch (err) {
        logError("notificationclick failed", err);
      }
    })(),
  );
});
