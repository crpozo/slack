// Mide cuánto tarda cada pantalla que no es el chat, navegando dentro de la app ya abierta,
// como un móvil (390x844, CPU 4 veces más lenta). Datos inventados: perf/server.mjs.
// Uso: PORT=4350 node perf/screens.mjs <carpeta dist> [repeticiones=3] [pantallas separadas por comas]
// Primera vez: sin su código en la caché y sin datos. Segunda: volver a ella en la misma sesión.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { NET, start } from "./server.mjs";

const [dist, runsArg = "3", only = ""] = process.argv.slice(2);
const RUNS = Number(runsArg);
const PORT = Number(process.env.PORT ?? 4350);
const CPU = Number(process.env.CPU ?? 4);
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
const jwt = (expiresIn) => {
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

/** Cada pantalla: su ruta y cuándo está su contenido de verdad (no el esqueleto). */
const has = (selector) => `!!document.querySelector(${JSON.stringify(selector)})`;
const says = (text) =>
  `document.querySelector("main").textContent.includes(${JSON.stringify(text)})`;
const SCREENS = {
  // Aparte: el tablero se abre desde su canal, con la app recién abierta.
  tablero: { path: "/app/tasks/b4", ready: says("Tarea 0"), alone: true },
  tareas: { path: "/app/tasks", ready: says("Tarea 0") },
  calendario: { path: "/app/calendar", ready: says("Reunión 20") },
  "notas de IA": { path: "/app/notes", ready: has("[data-hub-note]") },
  noticias: { path: "/app/news", ready: has("[data-news-card]") },
  // Las abrió hace 3 horas; ahora el servidor vuelve a leer los 23 feeds (4 a 5 s medidos de verdad).
  "noticias otro día": { path: "/app/news", ready: has("[data-news-card]"), alone: true },
  habilidades: { path: "/app/skills", ready: has("[data-skill-card]") },
  // La segunda vez el Vault sigue abierto (15 minutos) y enseña la lista.
  Vault: { path: "/app/vault", ready: `${has("[data-pin-input]")} || ${has("[data-vault-row]")}` },
  música: { path: "/app/music", ready: has("[data-music-room]") },
  ventas: { path: "/app/sales", ready: has("[data-sales-tab]") },
  insights: { path: "/app/insights", ready: has('[aria-label="Resumen en números"]') },
};

async function open(path, clearCache = false) {
  const { targetId } = await cdp("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await cdp("Target.attachToTarget", { targetId, flatten: true });
  const send = (method, params) => cdp(method, params, sessionId);
  const errors = [];
  const listen = (m) => {
    if (m.sessionId === sessionId && m.method === "Runtime.exceptionThrown")
      errors.push(
        m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text,
      );
  };
  listeners.add(listen);
  for (const domain of ["Page", "Runtime", "Network"]) await send(`${domain}.enable`);
  if (clearCache) await send("Network.clearBrowserCache");
  await send("Emulation.setDeviceMetricsOverride", {
    width: 390,
    height: 844,
    deviceScaleFactor: 3,
    mobile: true,
  });
  await send("Emulation.setTouchEmulationEnabled", { enabled: true });
  if (CPU > 1) await send("Emulation.setCPUThrottlingRate", { rate: CPU });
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
      if (await evaluate(expression).catch(() => false)) return;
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
const FEEDS_MS = 4300;
let slowFeeds = false;
// El servidor apunta la petición y acto seguido espera NET.api: aquí se decide cuánto.
const apiMs = NET.api;
server.stats.requests.push = function (r) {
  NET.api = slowFeeds && r.path === "/api/news" ? FEEDS_MS : apiMs;
  return Array.prototype.push.call(this, r);
};
const results = {};
const put = (screen, metric, value) =>
  ((results[screen] ??= {})[metric] ??= []).push(Math.round(value));

/** De dar la orden de ir a `path` al primer fotograma con su contenido pintado. */
const go = (page, path, ready) =>
  page.evaluate(`new Promise((resolve, reject) => {
    const t0 = performance.now();
    history.pushState(null, "", ${JSON.stringify(path)});
    dispatchEvent(new PopStateEvent("popstate"));
    const tick = () => {
      if (${ready}) return requestAnimationFrame(() => resolve(performance.now() - t0));
      if (performance.now() - t0 > 15000) return reject(new Error("no pintó ${path}"));
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  })`);
const HOME = `[...document.querySelectorAll("main button, main a")].some((e) => /Proyecto \\d/.test(e.textContent))`;

async function measure(page, name, turn) {
  const { path, ready } = SCREENS[name];
  server.stats.requests.length = 0;
  try {
    put(name, `${turn}: ms`, await go(page, path, ready));
  } catch (err) {
    if (process.env.SHOT) await page.shot(join(process.env.SHOT, `fallo-${name}.png`));
    throw new Error(`${name}: ${err.message}\n${page.errors.join("\n")}`);
  }
  await wait(350); // lo que aún esté llegando también cuenta como descarga
  const net = server.stats.requests.filter((r) => !r.path.startsWith("ws:"));
  put(name, `${turn}: peticiones`, net.length);
  put(name, `${turn}: KB`, net.reduce((n, r) => n + r.bytes, 0) / 1024);
  if (process.env.LOG) console.log(name, turn, net.map((r) => r.path).join(" "));
  if (process.env.SHOT) await page.shot(join(process.env.SHOT, `${name}-${turn}.png`));
  if (name === "Vault" && turn === "1ª") {
    // El PIN inventado: de la última cifra a la lista.
    await page.evaluate(`document.querySelector("[data-pin-input]").focus()`);
    await page.send("Input.insertText", { text: "2580" });
    const t0 = Date.now();
    // La primera vez ofrece la huella: "Not now" (y queda dicho en este perfil).
    await page.until(`(() => {
      [...document.querySelectorAll("[data-vault-passkey-offer] button")].at(-1)?.click();
      return ${has("[data-vault-row]")};
    })()`);
    put("Vault, tras el PIN", "1ª: ms", Date.now() - t0);
  }
  await go(page, "/app/home", HOME);
  await wait(150);
}

async function session(names) {
  const later = names[0] === "noticias otro día";
  if (later) {
    process.env.NEWS_HOURS = "3";
    const before = await open("/app/news", true);
    await before.until(SCREENS[names[0]].ready);
    await wait(500);
    await before.close();
    process.env.NEWS_HOURS = "0";
  }
  slowFeeds = later;
  const page = await open("/app", !later);
  await page.until(`document.querySelector("main") && ${HOME}`);
  await page.until(`!!document.querySelector('[aria-label*="unread"]')`);
  await wait(300);
  for (const turn of later ? ["1ª"] : ["1ª", "2ª"])
    for (const name of names) await measure(page, name, turn);
  if (page.errors.length) console.error(page.errors.join("\n"));
  await page.close();
  slowFeeds = false;
}

try {
  const setup = await open("/icons/favicon-16.png");
  await setup.until(`location.port === "${PORT}"`);
  await setup.evaluate(seed(6 * 3600));
  await setup.close();
  const names = Object.keys(SCREENS).filter((n) => !only || only.split(",").includes(n));
  const groups = [
    ...names.filter((n) => SCREENS[n].alone).map((n) => [n]),
    names.filter((n) => !SCREENS[n].alone),
  ].filter((g) => g.length);
  for (let i = 0; i < RUNS; i++) for (const group of groups) await session(group);
  const cell = (m, k) => (m[k] ? median(m[k]) : "");
  console.table(
    Object.fromEntries(
      Object.entries(results).map(([name, m]) => [
        name,
        {
          ...Object.fromEntries(
            ["1ª", "2ª"].flatMap((t) =>
              ["ms", "KB", "peticiones"].map((k) => [`${t}: ${k}`, cell(m, `${t}: ${k}`)]),
            ),
          ),
          "todas (1ª)": m["1ª: ms"].join(" / "),
          "todas (2ª)": (m["2ª: ms"] ?? []).join(" / "),
        },
      ]),
    ),
  );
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
