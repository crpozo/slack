// Mide la app de verdad en Edge/Chrome sin ventana, como un móvil (390x844, CPU 4 veces más lenta).
// Uso: node perf/bench.mjs <carpeta dist> [repeticiones=3] [móvil|escritorio] [escenarios separados por comas]
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { launchBrowser, ME, median, wait } from "./browser.mjs";
import { start } from "./server.mjs";

const [dist, runsArg = "3", device = "móvil", only = ""] = process.argv.slice(2);
const RUNS = Number(runsArg);
const PORT = Number(process.env.PORT ?? 4300);
const CPU = Number(process.env.CPU ?? (device === "móvil" ? 4 : 1));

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

const browser = await launchBrowser({
  port: PORT,
  cpu: CPU,
  mobile: device === "móvil",
  probe: PROBE,
});
const { open } = browser;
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
  await browser.signIn();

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
  await browser.close();
}
process.exit(0);
