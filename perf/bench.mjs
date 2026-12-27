// Mide la app de verdad en Edge/Chrome sin ventana, como un móvil (390x844, CPU 4 veces más lenta).
// Uso: node perf/bench.mjs <carpeta dist> [repeticiones=3] [móvil|escritorio] [escenarios separados por comas]
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { start } from "./server.mjs";

const [dist, runsArg = "3", device = "móvil", only = ""] = process.argv.slice(2);
const RUNS = Number(runsArg);
const PORT = Number(process.env.PORT ?? 4300);
const CPU = Number(process.env.CPU ?? (device === "móvil" ? 4 : 1));
const BROWSER = [
  process.env.BROWSER_EXE,
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
].find((p) => p && existsSync(p));
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const median = (xs) => [...xs].sort((a, b) => a - b)[Math.floor(xs.length / 2)];

const profile = mkdtempSync(join(tmpdir(), "perf-slack-"));
const browser = spawn(
  BROWSER,
  [
    "--headless=new",
    "--remote-debugging-port=0",
    `--user-data-dir=${profile}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-extensions",
    "--disable-background-networking",
    "--disable-sync",
    "--mute-audio",
    // Nada sale de este ordenador: cualquier otro nombre no resuelve.
    "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE localhost , EXCLUDE 127.0.0.1",
    "about:blank",
  ],
  { stdio: ["ignore", "ignore", "pipe"] },
);
const endpoint = await new Promise((resolve, reject) => {
  let text = "";
  browser.stderr.on("data", (d) => {
    text += d;
    const m = /DevTools listening on (ws:\S+)/.exec(text);
    if (m) resolve(m[1]);
  });
  setTimeout(() => reject(new Error(`el navegador no arrancó: ${text}`)), 15_000);
});
const ws = new WebSocket(endpoint);
await new Promise((r) => (ws.onopen = r));
let id = 0;
const pending = new Map();
const listeners = new Set();
ws.onmessage = ({ data }) => {
  const m = JSON.parse(data);
  if (m.id) {
    const p = pending.get(m.id);
    pending.delete(m.id);
    if (m.error) p.reject(new Error(`${p.method}: ${m.error.message}`));
    else p.resolve(m.result);
  } else for (const l of listeners) l(m);
};
const cdp = (method, params = {}, sessionId) =>
  new Promise((resolve, reject) => {
    pending.set(++id, { resolve, reject, method });
    ws.send(JSON.stringify({ id, method, params, sessionId }));
  });

const CLIENT = "clienteprueba";
const ME = "00000000-0000-4000-8000-000000000000";
const b64 = (o) => Buffer.from(JSON.stringify(o)).toString("base64url");
export const jwt = (expiresIn) => {
  const now = Math.floor(Date.now() / 1000);
  const common = { sub: ME, iat: now - 60, exp: now + expiresIn, "cognito:groups": ["admins"] };
  const id = { ...common, email: "persona0@example.test", token_use: "id", aud: CLIENT };
  return {
    id: `${b64({ alg: "RS256", kid: "x" })}.${b64(id)}.firma`,
    access: `${b64({ alg: "RS256", kid: "x" })}.${b64({ ...common, token_use: "access", username: ME, client_id: CLIENT })}.firma`,
  };
};
const seed = (expiresIn) => {
  const t = jwt(expiresIn);
  const p = `CognitoIdentityServiceProvider.${CLIENT}`;
  return `
    localStorage.setItem("${p}.LastAuthUser", "${ME}");
    localStorage.setItem("${p}.${ME}.idToken", "${t.id}");
    localStorage.setItem("${p}.${ME}.accessToken", "${t.access}");
    localStorage.setItem("${p}.${ME}.refreshToken", "refresco");
    localStorage.setItem("${p}.${ME}.clockDrift", "0");
    localStorage.setItem("slack.session", JSON.stringify({userId:"${ME}",email:"persona0@example.test",role:"admin"}));`;
};

/** Apunta el primer fotograma en que cada cosa está en pantalla. */
const PROBE = `(() => {
  const t = (window.__perf = { marks: {}, long: 0 });
  const seen = {
    lista: () => [...document.querySelectorAll("nav button, nav a, aside button, main button")].some((e) => /Proyecto \\d/.test(e.textContent)),
    alDia: () => !!document.querySelector('[aria-label*="unread"]'),
    mensajes: () => !!document.querySelector('[role=log] [data-index]'),
  };
  const tick = () => {
    for (const k in seen) if (!(k in t.marks) && document.body && seen[k]()) t.marks[k] = performance.now();
    if (Object.keys(t.marks).length < 3) requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
  new PerformanceObserver((l) => { for (const e of l.getEntries()) t.long += e.duration; }).observe({ type: "longtask", buffered: true });
})()`;

async function open(path, { clearCache = false } = {}) {
  const { targetId } = await cdp("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await cdp("Target.attachToTarget", { targetId, flatten: true });
  const send = (method, params) => cdp(method, params, sessionId);
  const errors = [];
  const listen = (m) => {
    if (m.sessionId !== sessionId) return;
    if (m.method === "Runtime.exceptionThrown")
      errors.push(
        m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text,
      );
  };
  listeners.add(listen);
  await send("Page.enable");
  await send("Runtime.enable");
  await send("Network.enable");
  if (clearCache) await send("Network.clearBrowserCache");
  if (device === "móvil") {
    await send("Emulation.setDeviceMetricsOverride", {
      width: 390,
      height: 844,
      deviceScaleFactor: 3,
      mobile: true,
    });
    await send("Emulation.setTouchEmulationEnabled", { enabled: true });
  } else
    await send("Emulation.setDeviceMetricsOverride", {
      width: 1440,
      height: 900,
      deviceScaleFactor: 1,
      mobile: false,
    });
  if (CPU > 1) await send("Emulation.setCPUThrottlingRate", { rate: CPU });
  await send("Page.addScriptToEvaluateOnNewDocument", { source: PROBE });
  const evaluate = async (expression) => {
    const r = await send("Runtime.evaluate", {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    if (r.exceptionDetails)
      throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  };
  const shot = async (file) => {
    const { data } = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(file, Buffer.from(data, "base64"));
  };
  const until = async (expression, ms = 12_000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      if (await evaluate(expression).catch(() => false)) return true;
      await wait(25);
    }
    if (process.env.SHOT) await shot(join(process.env.SHOT, "fallo.png"));
    throw new Error(`no llegó: ${expression}\n${errors.join("\n")}`);
  };
  await send("Page.navigate", { url: `http://localhost:${PORT}${path}` });
  return {
    send,
    evaluate,
    until,
    errors,
    shot,
    close: async () => {
      listeners.delete(listen);
      await cdp("Target.closeTarget", { targetId });
    },
  };
}

const server = await start(dist, PORT);
const results = {};
const put = (scenario, metric, value) =>
  ((results[scenario] ??= {})[metric] ??= []).push(Math.round(value * 10) / 10);
const wants = (s) => !only || only.split(",").includes(s);
const HOME = "/app";
const READ = `(() => { const p = window.__perf; return {
  fcp: performance.getEntriesByName("first-contentful-paint")[0]?.startTime ?? 0,
  ...p.marks, long: p.long,
  js: performance.getEntriesByType("resource").filter((r) => /\\.js/.test(r.name)).length }; })()`;

async function launch(scenario, options, record = true) {
  server.stats.requests.length = 0;
  const page = await open(HOME, options);
  await page.until(`window.__perf && "lista" in __perf.marks && "alDia" in __perf.marks`);
  await wait(300);
  const m = await page.evaluate(READ);
  if (record) {
    put(scenario, "primer pintado", m.fcp);
    put(scenario, "canales en pantalla", m.lista);
    put(scenario, "datos al día", m.alDia);
    put(scenario, "hilo ocupado", m.long);
    const net = server.stats.requests.filter((r) => !r.path.startsWith("ws:"));
    put(scenario, "peticiones", net.length);
    put(scenario, "KB descargados", net.reduce((n, r) => n + r.bytes, 0) / 1024);
    if (page.errors.length) put(scenario, "errores", page.errors.length);
  }
  if (process.env.SHOT && record) await page.shot(join(process.env.SHOT, `${scenario}.png`));
  return page;
}

/** Tiempo desde el toque hasta el primer fotograma con los mensajes del canal pedido. */
async function tapChannel(page, scenario, name) {
  await page.until(
    `[...document.querySelectorAll("button, a")].some((e) => /${name}(?!\\d)/.test(e.textContent) && e.offsetParent)`,
  );
  await wait(400);
  const r = await page.evaluate(`new Promise((resolve, reject) => {
    const row = [...document.querySelectorAll("button, a")].find((e) => new RegExp("${name}(?!\\\\d)").test(e.textContent) && e.offsetParent);
    if (!row) return reject(new Error("no está ${name}"));
    const t0 = performance.now(); let shell = 0; let first = 0;
    row.click();
    const tick = () => {
      const now = performance.now();
      const log = document.querySelector('[role=log][aria-label*="${name}"]');
      if (log && !shell) shell = now - t0;
      if (log && log.querySelector("[data-index]") && !first) first = now - t0;
      if (first) return requestAnimationFrame(() => resolve({ shell, first }));
      if (now - t0 > 15000) return reject(new Error("sin mensajes"));
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  })`);
  put(scenario, "pantalla del canal", r.shell);
  put(scenario, "mensajes a la vista", r.first);
}
const back = (page) =>
  page.evaluate(
    `document.querySelector('button[aria-label^="Back"]').click(); new Promise((r) => setTimeout(r, 700))`,
  );

try {
  // Sesión iniciada: se siembra una vez en el perfil del navegador.
  const setup = await open("/icons/favicon-16.png");
  await setup.until(`location.port === "${PORT}"`);
  await setup.evaluate(seed(6 * 3600));
  await setup.close();

  if (wants("primera")) {
    for (let i = 0; i < RUNS; i++) {
      const wipe = await open("/icons/favicon-16.png");
      await wipe.until(`location.port === "${PORT}"`);
      await wipe.send("Storage.clearDataForOrigin", {
        origin: `http://localhost:${PORT}`,
        storageTypes: "indexeddb,cache_storage,service_workers",
      });
      await wipe.evaluate(`localStorage.removeItem("slack.directory.${ME}")`);
      await wipe.close();
      await (await launch("primera", { clearCache: true })).close();
    }
  }
  // Calentar: foto de IndexedDB, service worker y código compilado, como en un móvil que ya la usó.
  for (let i = 0; i < Number(process.env.CALENTAR ?? 3); i++) {
    const page = await launch("calentar", {}, false);
    await wait(2500);
    await page.close();
  }
  if (wants("reabrir")) for (let i = 0; i < RUNS; i++) await (await launch("reabrir", {})).close();
  if (wants("desalojada"))
    for (let i = 0; i < RUNS; i++) await (await launch("desalojada", { clearCache: true })).close();
  if (wants("canal")) {
    const page = await launch("canal", {}, false);
    await wait(500);
    const names = [3, 6, 7, 8, 10, 11, 12, 14].slice(0, RUNS);
    for (const n of names) {
      await tapChannel(page, "canal nuevo", `Proyecto ${n}`);
      await back(page);
    }
    for (const n of names) {
      await tapChannel(page, "canal ya visto", `Proyecto ${n}`);
      await back(page);
    }
    if (page.errors.length) put("canal nuevo", "errores", page.errors.length);
    await page.close();
  }
  const table = Object.entries(results).flatMap(([scenario, metrics]) =>
    Object.entries(metrics).map(([metric, xs]) => ({
      escenario: scenario,
      medida: metric,
      mediana: median(xs),
      todas: xs.join(" / "),
    })),
  );
  console.table(table);
  if (process.env.OUT) writeFileSync(process.env.OUT, JSON.stringify(results, null, 2));
} finally {
  server.close();
  await cdp("Browser.close").catch(() => {});
  await wait(500);
  browser.kill();
  try {
    rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  } catch {
    // Windows suelta el perfil tarde; queda en la carpeta temporal.
  }
}
process.exit(0);
