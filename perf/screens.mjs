// Mide cuánto tarda cada pantalla que no es el chat, navegando dentro de la app ya abierta,
// como un móvil (390x844, CPU 4 veces más lenta). Datos inventados: perf/server.mjs.
// Uso: PORT=4350 node perf/screens.mjs <carpeta dist> [repeticiones=3] [pantallas separadas por comas]
// Primera vez: sin su código en la caché y sin datos. Segunda: volver a ella en la misma sesión.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { launchBrowser, median, wait } from "./browser.mjs";
import { NET, start } from "./server.mjs";

const [dist, runsArg = "3", only = ""] = process.argv.slice(2);
const RUNS = Number(runsArg);
const PORT = Number(process.env.PORT ?? 4350);
const CPU = Number(process.env.CPU ?? 4);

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

const browser = await launchBrowser({ port: PORT, cpu: CPU });
const { open } = browser;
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
    const before = await open("/app/news", { clearCache: true });
    await before.until(SCREENS[names[0]].ready);
    await wait(500);
    await before.close();
    process.env.NEWS_HOURS = "0";
  }
  slowFeeds = later;
  const page = await open("/app", { clearCache: !later });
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
  await browser.signIn();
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
  await browser.close();
}
process.exit(0);
