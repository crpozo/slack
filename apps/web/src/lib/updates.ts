import { loadedRuntimeConfig } from "./config";

// ---------------------------------------------------------------------------
// "A new version is available" (Phase 39b). Every deploy uploads a fresh
// `index.html` (never cached) whose module script points at the new, hashed
// app bundle. A tab that was open before the deploy keeps running the old
// one, so now and then the app downloads `index.html` again and compares the
// bundle it names with the one it is running: a different name means a new
// version is up, and a banner offers a reload.
//
// The app opens from the copy the service worker saved (public/sw.js), so the
// first launch after a deploy still runs the previous version. The worker looks
// for a newer one behind it, and the app asks it for the outcome on opening: the
// banner shows as soon as the new version is saved, not 15 minutes later.
// ---------------------------------------------------------------------------

/** How often an open tab checks while visible. */
export const UPDATE_CHECK_INTERVAL_MS = 15 * 60_000;
/** Two checks closer than this (a tab shown twice in a row) are one. */
export const UPDATE_CHECK_MIN_GAP_MS = 30_000;

const SCRIPT_TAG = /<script\b[^>]*>/gi;
const MODULE_TYPE = /\btype\s*=\s*["']module["']/i;
const SRC = /\bsrc\s*=\s*["']([^"']+)["']/i;

/** The module script `html` loads (the app bundle), or `null` when there is none. */
export function entryScriptOf(html: string): string | null {
  for (const [tag] of html.matchAll(SCRIPT_TAG)) {
    if (!MODULE_TYPE.test(tag)) continue;
    const src = SRC.exec(tag)?.[1];
    if (src) return src;
  }
  return null;
}

/** The bundle this tab is running: the module script in the live document. */
export function runningEntryScript(doc: Document = document): string | null {
  const script = doc.querySelector<HTMLScriptElement>('script[type="module"][src]');
  return script?.getAttribute("src") ?? null;
}

/**
 * Whether the server's `index.html` names a different bundle than this tab
 * runs. `false` when either can't be read (a flaky network must never nag).
 */
export async function newVersionAvailable(
  fetchImpl: typeof fetch = fetch,
  running: string | null = runningEntryScript(),
): Promise<boolean> {
  if (!running) return false;
  try {
    const response = await fetchImpl("/index.html", {
      cache: "no-store",
      headers: { accept: "text/html" },
    });
    if (!response.ok) return false;
    const latest = entryScriptOf(await response.text());
    return latest !== null && latest !== running;
  } catch {
    return false;
  }
}

/** Where public/sw.js keeps the saved `/index.html` and `/config.json` (same name there). */
const SHELL_CACHE = "slack-shell-v1";
const SYNC_TIMEOUT_MS = 15_000;
const RELOAD_SYNC_TIMEOUT_MS = 5_000;
const RELOAD_CHECK_TIMEOUT_MS = 3_000;

const within = <T>(promise: Promise<T>, ms: number, otherwise: T): Promise<T> =>
  Promise.race([promise, new Promise<T>((resolve) => setTimeout(resolve, ms, otherwise))]);

/**
 * Asks the service worker to bring the saved app up to date and waits for the
 * outcome: "ok", "incomplete" (the deploy lacks a file), "failed" or "off";
 * `null` without a worker, or with one that doesn't answer in time.
 */
export async function syncSavedApp(
  fresh: boolean,
  timeoutMs = SYNC_TIMEOUT_MS,
): Promise<string | null> {
  try {
    const worker = (await navigator.serviceWorker?.getRegistration())?.active;
    if (!worker) return null;
    const { port1, port2 } = new MessageChannel();
    const answer = new Promise<string>((resolve) => {
      port1.onmessage = (event: MessageEvent<string>) => resolve(event.data);
    });
    worker.postMessage({ type: "app.sync", fresh }, [port2]);
    const result = await within<string | null>(answer, timeoutMs, null);
    port1.close();
    return result;
  } catch {
    return null;
  }
}

/** A file of the saved version as text, or `null`. */
async function savedText(path: string): Promise<string | null> {
  try {
    if (!(await caches.has(SHELL_CACHE))) return null;
    const response = await (await caches.open(SHELL_CACHE)).match(path, { ignoreVary: true });
    return response ? await response.text() : null;
  } catch {
    return null;
  }
}

/**
 * On opening: whether the worker has saved a newer app (or other settings) than
 * this tab runs. If it couldn't save (no room left, a dropped download), the
 * network is asked: nobody stays on an old version without being told.
 */
export async function openedOldVersion(
  running: string | null = runningEntryScript(),
  settings: unknown = loadedRuntimeConfig(),
): Promise<boolean> {
  if (!running) return false;
  const result = await syncSavedApp(false);
  if (result === "failed") return newVersionAvailable(fetch, running);
  if (result !== "ok") return false;
  const [html, config] = await Promise.all([savedText("/index.html"), savedText("/config.json")]);
  if (html === null || config === null) return false;
  const latest = entryScriptOf(html);
  if (latest !== null && latest !== running) return true;
  return settings !== null && JSON.stringify(JSON.parse(config)) !== JSON.stringify(settings);
}

/**
 * The banner's Reload: always lands on the new version. The worker saves it
 * first; if it couldn't, the saved page is dropped so that the reload goes to
 * the network. It is kept without a connection, or when the deploy is missing
 * files: better the previous version than a blank page. (A connection that
 * doesn't answer in time counts as one: the reload waits for it, as any page.)
 */
export async function reloadToLatest(
  reload: () => void = () => location.reload(),
  running: string | null = runningEntryScript(),
): Promise<void> {
  try {
    const result = await syncSavedApp(true, RELOAD_SYNC_TIMEOUT_MS);
    const html = await savedText("/index.html");
    if (
      result !== "incomplete" &&
      html !== null &&
      entryScriptOf(html) === running &&
      (await within(newVersionAvailable(fetch, running), RELOAD_CHECK_TIMEOUT_MS, true))
    ) {
      await caches.delete(SHELL_CACHE);
    }
  } finally {
    reload();
  }
}

/** The watcher's check; a version found is saved right away, so Reload has it ready. */
async function checkAndSave(): Promise<boolean> {
  const found = await newVersionAvailable();
  if (found) void syncSavedApp(true);
  return found;
}

/** What the watcher needs from the page: visibility and its two events (fakes in tests). */
export interface UpdateWatchPage {
  readonly visibilityState: "visible" | "hidden";
  addEventListener(type: "visibilitychange" | "online", listener: () => void): void;
  removeEventListener(type: "visibilitychange" | "online", listener: () => void): void;
}

/** The browser's page: `visibilitychange` lives on `document`, `online` on `window`. */
function browserPage(): UpdateWatchPage {
  return {
    get visibilityState() {
      return document.visibilityState;
    },
    addEventListener: (type, listener) =>
      (type === "online" ? window : document).addEventListener(type, listener),
    removeEventListener: (type, listener) =>
      (type === "online" ? window : document).removeEventListener(type, listener),
  };
}

/**
 * Checks once on opening (the saved copy may be the previous version), when the
 * tab is shown, when the browser comes back online and every
 * `UPDATE_CHECK_INTERVAL_MS` while visible; calls `onUpdate` once, the first
 * time a new version is found, then stops. Returns the function that stops it.
 */
export function watchForUpdates(
  onUpdate: () => void,
  options: {
    check?: () => Promise<boolean>;
    checkOnOpen?: () => Promise<boolean>;
    intervalMs?: number;
    minGapMs?: number;
    now?: () => number;
    page?: UpdateWatchPage;
  } = {},
): () => void {
  const check = options.check ?? checkAndSave;
  const checkOnOpen = options.checkOnOpen ?? (() => openedOldVersion());
  const intervalMs = options.intervalMs ?? UPDATE_CHECK_INTERVAL_MS;
  const minGapMs = options.minGapMs ?? UPDATE_CHECK_MIN_GAP_MS;
  const now = options.now ?? Date.now;
  const page = options.page ?? browserPage();
  let lastCheck = now();
  let stopped = false;
  let checking = false;

  const found = () => {
    if (stopped) return;
    stop();
    onUpdate();
  };
  const run = async () => {
    if (stopped || checking || page.visibilityState === "hidden") return;
    if (now() - lastCheck < minGapMs) return;
    lastCheck = now();
    checking = true;
    try {
      if (await check()) found();
    } finally {
      checking = false;
    }
  };
  const onVisible = () => {
    if (page.visibilityState === "visible") void run();
  };
  const onOnline = () => void run();
  const timer = setInterval(() => void run(), intervalMs);
  page.addEventListener("visibilitychange", onVisible);
  page.addEventListener("online", onOnline);
  void checkOnOpen().then(
    (old) => old && found(),
    () => {},
  );

  function stop() {
    stopped = true;
    clearInterval(timer);
    page.removeEventListener("visibilitychange", onVisible);
    page.removeEventListener("online", onOnline);
  }
  return stop;
}
