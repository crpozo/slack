// Mide lo que cuesta una llamada en Windows: dos personas inventadas en este ordenador, con cámara falsa.
// Uso: node perf/calls.mjs <carpeta dist> <vídeo .mjpeg de cámara> [escenarios separados por comas]
//   escenarios: sin, audio, camara, ventana (la llamada en la ventana "Call"), pantalla, minimizada, colgar
//   SEGUNDOS=60   lo que se mide cada uno        OUT=fichero.json   además, a un fichero
//   ARGS="--..."  opciones de más para el navegador que se mide; OTRO_ARGS, para el de la otra persona
//   TRAZA=carpeta graba además 8 s de Performance en cada escenario
// Corre en Edge, el mismo motor que WebView2; de Tauri solo se imita su puente (`SHELL`), así que la
// ventana "Call" es la de verdad (lib/pipTauri.ts) en otra ventana de Edge. Lo que cueste el cristal de
// Windows (Mica) no se ve aquí. 100 = un hilo del procesador. Nada sale de este ordenador salvo STUN.
import { execFile, spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { BROWSER, ME, seed, wait } from "./browser.mjs";

process.env.NET ??= "0"; // antes de cargar el servidor: aquí la red no se mide
const { start } = await import("./server.mjs");

const [dist, camera, only = "sin,audio,camara,ventana,pantalla,minimizada,colgar"] =
  process.argv.slice(2);
const SECONDS = Number(process.env.SEGUNDOS ?? 60);
const PORT = 4300;
const PEER = "00000000-0000-4000-8000-000000000001";
const DM = `/app/dm_${ME}_${PEER}`;
const run = promisify(execFile);
const ps = async (args) =>
  (
    await run("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", ...args], {
      maxBuffer: 1e8,
    })
  ).stdout.trim();

/** Apunta cada conexión, pista y AudioContext que crea la página, para poder preguntarles. */
const SPY = `(() => {
  const w = (window.__spy = { pcs: [], tracks: [], contexts: [] });
  const PC = window.RTCPeerConnection;
  window.RTCPeerConnection = class extends PC { constructor(...a) { super(...a); w.pcs.push(this); } };
  const AC = window.AudioContext;
  window.AudioContext = class extends AC { constructor(...a) { super(...a); w.contexts.push(this); } };
  for (const m of ["getUserMedia", "getDisplayMedia"]) {
    const real = navigator.mediaDevices?.[m]?.bind(navigator.mediaDevices);
    if (real) navigator.mediaDevices[m] = async (c) => { const s = await real(c); w.tracks.push(...s.getTracks()); return s; };
  }
})()`;

/** Lo que la app usa de `window.__TAURI__`: eventos entre las dos ventanas, abrir la pequeña y el foco. */
const SHELL = `(() => {
  const label = location.pathname === "/call/pip" ? "call-pip" : "main";
  const bus = new BroadcastChannel("tauri"); const handlers = new Map(); const focus = new Set();
  const on = (event, h) => { const l = handlers.get(event) ?? new Set(); l.add(h); handlers.set(event, l); return async () => () => l.delete(h); };
  const fire = (event, payload) => handlers.get(event)?.forEach((h) => h({ payload }));
  bus.onmessage = ({ data }) => {
    if (data.close === label) return window.close();
    if (data.target === label) fire(data.event, data.payload);
  };
  if (label === "call-pip") addEventListener("pagehide", () => bus.postMessage({ target: "main", event: "gone" }));
  window.__setFocus = (v) => focus.forEach((h) => h({ payload: v }));
  const here = { label, isFocused: async () => true, isMinimized: async () => false,
    onFocusChanged: async (h) => (focus.add(h), () => focus.delete(h)),
    close: async () => window.close(), setFocus: async () => {}, unminimize: async () => {}, startDragging: async () => {} };
  class WebviewWindow {
    constructor(name, o) { this.label = name; window.open(o.url, "_blank", "popup,noopener,width=" + o.width + ",height=" + o.height + ",left=" + o.x + ",top=" + o.y); }
    static async getByLabel() { return null; }
    async once(event, h) { if (event === "tauri://created") setTimeout(() => h({}), 50); return on(event === "tauri://destroyed" ? "gone" : event, h)(); }
    async close() { bus.postMessage({ close: this.label }); }
  }
  window.__TAURI__ = { core: { invoke: async () => {} }, window: { getCurrentWindow: () => here }, webviewWindow: { WebviewWindow },
    notification: { isPermissionGranted: async () => true, requestPermission: async () => "granted" },
    event: { emitTo: async (target, event, payload) => bus.postMessage({ target, event, payload }), listen: (event, h) => on(event, h)() } };
})()`;

/** Los vídeos que se codifican y decodifican, según getStats(), en los últimos 5 s. */
const STATS = `(async () => {
  const read = async () => (await Promise.all(__spy.pcs.filter((p) => p.connectionState !== "closed").map(async (p, i) => {
    const s = [...(await p.getStats()).values()];
    const codec = (id) => s.find((x) => x.id === id)?.mimeType?.replace("video/", "");
    return s.filter((x) => x.kind === "video" && /^(in|out)bound-rtp$/.test(x.type)).map((x) => ({ i, codec: codec(x.codecId), ...x }));
  }))).flat();
  const a = await read(); await new Promise((r) => setTimeout(r, 5000)); const b = await read();
  return b.map((x) => {
    const y = a.find((z) => z.i === x.i && z.id === x.id) ?? {};
    const d = (k) => (x[k] ?? 0) - (y[k] ?? 0);
    const out = x.type === "outbound-rtp"; const frames = d(out ? "framesEncoded" : "framesDecoded");
    if (frames <= 0) return null;
    return {
      conexion: x.i, sentido: out ? "envía" : "recibe", codec: x.codec, capa: x.scalabilityMode,
      implementacion: out ? x.encoderImplementation : x.decoderImplementation,
      hardware: out ? x.powerEfficientEncoder : x.powerEfficientDecoder,
      tamano: x.frameWidth + "x" + x.frameHeight, fps: +(frames / 5).toFixed(1),
      kbps: Math.round((d(out ? "bytesSent" : "bytesReceived") * 8) / 5000),
      msPorFotograma: +((1000 * d(out ? "totalEncodeTime" : "totalDecodeTime")) / frames).toFixed(2),
      qp: +(d("qpSum") / frames).toFixed(1), limite: x.qualityLimitationReason,
    };
  }).filter(Boolean);
})()`;

const LIVE = `({ pistas: __spy.tracks.filter((t) => t.readyState === "live").length,
  conexiones: __spy.pcs.filter((p) => p.connectionState !== "closed").length,
  audioContexts: __spy.contexts.filter((c) => c.state !== "closed").length })`;

async function connect(endpoint) {
  const ws = new WebSocket(endpoint);
  await new Promise((ok, no) => ((ws.onopen = ok), (ws.onerror = no)));
  let id = 0;
  const pending = new Map();
  const events = new Set();
  ws.onmessage = ({ data }) => {
    const m = JSON.parse(data);
    if (!m.id) return events.forEach((f) => f(m));
    const p = pending.get(m.id);
    pending.delete(m.id);
    if (m.error) p.no(new Error(`${p.method}: ${m.error.message}`));
    else p.ok(m.result);
  };
  const cdp = (method, params = {}, sessionId) =>
    new Promise((ok, no) => {
      pending.set(++id, { ok, no, method });
      ws.send(JSON.stringify({ id, method, params, sessionId }));
    });
  /** La página cuya URL contiene `match`. */
  const page = async (match, scripts = [SPY]) => {
    for (let i = 0; i < 60; i++) {
      const { targetInfos } = await cdp("Target.getTargets");
      const t = targetInfos.find((x) => x.type === "page" && x.url.includes(match));
      if (t) {
        const { sessionId } = await cdp("Target.attachToTarget", {
          targetId: t.targetId,
          flatten: true,
        });
        const send = (method, params) => cdp(method, params, sessionId);
        await send("Page.enable");
        await send("Runtime.enable");
        for (const source of scripts)
          await send("Page.addScriptToEvaluateOnNewDocument", { source });
        const evaluate = async (expression) => {
          const r = await send("Runtime.evaluate", {
            expression,
            awaitPromise: true,
            returnByValue: true,
            userGesture: true,
          });
          if (r.exceptionDetails)
            throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
          return r.result.value;
        };
        const until = async (expression, ms = 20_000) => {
          for (const end = Date.now() + ms; Date.now() < end; await wait(100))
            if (await evaluate(expression).catch(() => false)) return;
          throw new Error(`no llegó: ${expression}`);
        };
        const click = async (label) => {
          const q = `[...document.querySelectorAll("button")].find((b) => /${label}/.test(b.getAttribute("aria-label") ?? b.textContent) && !b.disabled)`;
          await until(`!!${q}`);
          await evaluate(`${q}.click()`);
        };
        const go = async (path) => {
          await send("Page.navigate", { url: `http://localhost:${PORT}${path}` });
          await until(`!!window.__spy && document.readyState === "complete"`);
        };
        return { targetId: t.targetId, send, evaluate, until, click, go };
      }
      await wait(250);
    }
    throw new Error(`no hay ninguna página con ${match}`);
  };
  /** Las ventanas que la página abra arrancan ya con `scripts`. */
  const prepareNew = async (scripts) => {
    events.add((m) => {
      if (m.method !== "Target.attachedToTarget" || !m.params.waitingForDebugger) return;
      const { sessionId, targetInfo } = m.params;
      // Sin esperar respuesta: una ventana en pausa no contesta hasta que sigue.
      const send = (method, params) => cdp(method, params, sessionId).catch(() => {});
      if (targetInfo.type === "page") {
        send("Page.enable");
        for (const source of scripts) send("Page.addScriptToEvaluateOnNewDocument", { source });
      }
      send("Runtime.runIfWaitingForDebugger");
    });
    await cdp("Target.setAutoAttach", {
      autoAttach: true,
      waitForDebuggerOnStart: true,
      flatten: true,
    });
  };
  return { cdp, page, prepareNew, events, close: () => ws.close() };
}

/** Edge con cámara y micrófono falsos. `shown`: el que se mide, con su ventana; el otro va sin ella. */
async function launch(port, shown) {
  const profile = mkdtempSync(join(tmpdir(), "perf-calls-"));
  const child = spawn(
    BROWSER,
    [
      `--remote-debugging-port=${port}`,
      `--user-data-dir=${profile}`,
      "--use-fake-device-for-media-stream",
      "--use-fake-ui-for-media-stream",
      `--use-file-for-fake-video-capture=${camera}`,
      "--autoplay-policy=no-user-gesture-required",
      "--mute-audio",
      "--no-first-run",
      "--no-default-browser-check",
      "--disable-extensions",
      "--disable-background-networking",
      "--disable-sync",
      "--disable-popup-blocking",
      // Tapada por otra ventana se sigue dibujando, como WebView2.
      "--disable-backgrounding-occluded-windows",
      "--disable-features=CalculateNativeWinOcclusion",
      "--window-size=1536,816",
      ...(shown ? ["--window-position=0,0"] : ["--headless=new"]),
      ...((shown ? process.env.ARGS : process.env.OTRO_ARGS)?.split(" ") ?? []),
      `--app=http://localhost:${PORT}/icons/favicon-16.png`,
    ],
    { stdio: "ignore" },
  );
  for (let i = 0; ; i++) {
    try {
      const v = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
      const conn = await connect(v.webSocketDebuggerUrl);
      return {
        ...conn,
        pid: child.pid,
        version: v.Browser,
        async stop() {
          await conn.cdp("Browser.close").catch(() => {});
          await wait(800);
          child.kill();
          rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
        },
      };
    } catch (err) {
      if (i > 60) throw err;
      await wait(500);
    }
  }
}

/** Minimiza o restaura la ventana principal del programa. */
const showWindow = (pid, how) =>
  ps([
    "-Command",
    `Add-Type -Name U -Namespace W -MemberDefinition '[DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int n);'; [W.U]::ShowWindow((Get-Process -Id ${pid}).MainWindowHandle, ${how === "minimizar" ? 6 : 9})`,
  ]);

async function trace(client, name) {
  const events = [];
  let done;
  const complete = new Promise((r) => (done = r));
  const listen = (m) => {
    if (m.method === "Tracing.dataCollected") events.push(...m.params.value);
    if (m.method === "Tracing.tracingComplete") done();
  };
  client.events.add(listen);
  await client.cdp("Tracing.start", {
    transferMode: "ReportEvents",
    traceConfig: {
      recordMode: "recordUntilFull",
      includedCategories: ["devtools.timeline", "toplevel", "webrtc", "media", "__metadata"],
    },
  });
  await wait(8000);
  await client.cdp("Tracing.end");
  await complete;
  client.events.delete(listen);
  writeFileSync(join(process.env.TRAZA, `${name}.json`), JSON.stringify({ traceEvents: events }));
}

if (!dist || !existsSync(camera ?? "")) throw new Error("falta la carpeta dist o el vídeo");
const server = await start(dist, PORT);
const results = {};
let app;
let peer;
try {
  app = await launch(9333, true);
  peer = await launch(9334, false);
  const me = await app.page("localhost", [SPY, SHELL]);
  const other = await peer.page("localhost");
  await app.prepareNew([SPY, SHELL]);
  for (const [page, who] of [
    [me, ME],
    [other, PEER],
  ]) {
    await page.go("/icons/favicon-16.png");
    await page.evaluate(seed(6 * 3600, who));
    await page.go(DM);
  }

  const inCall = `!!document.querySelector('section[aria-label^="Call with"]') && __spy.pcs.some((p) => p.connectionState === "connected")`;
  const call = async (kind) => {
    await me.click(`Start a ${kind} call`);
    await other.click("Accept");
    await me.until(inCall);
    await wait(12_000); // que WebRTC llegue a su resolución y su ritmo
  };
  /** La ventana "Call" ya abierta, al tamaño que le da la app (Edge no respeta el que se le pide). */
  const callWindow = async () => {
    const small = await app.page("/call/pip", []);
    const { windowId } = await app.cdp("Browser.getWindowForTarget", { targetId: small.targetId });
    const { width, height } = await small.evaluate("({ width: innerWidth, height: innerHeight })");
    const { bounds } = await app.cdp("Browser.getWindowBounds", { windowId });
    await app.cdp("Browser.setWindowBounds", {
      windowId,
      bounds: { width: 320 + bounds.width - width, height: 228 + bounds.height - height },
    });
    await small.until(`document.querySelector("video")?.videoWidth > 0`);
    await wait(8000);
    return small;
  };
  const hangUp = async () => {
    await me.click("Hang up");
    await wait(3000);
  };
  const measure = async (name, { stats = true, small } = {}) => {
    const args = ["-File", join(import.meta.dirname, "cpu.ps1")];
    const cpu = JSON.parse(
      await ps([...args, "-Root", String(app.pid), "-Seconds", String(SECONDS), "-Threads"]),
    );
    results[name] = {
      ...cpu,
      ...(stats && { video: await me.evaluate(STATS), otro: await other.evaluate(STATS) }),
      vivos: await me.evaluate(LIVE),
      ...(small && {
        pequena: await small.evaluate(
          `(() => { const v = document.querySelector("video"); return { video: v && v.videoWidth + "x" + v.videoHeight, caja: innerWidth + "x" + innerHeight, densidad: devicePixelRatio, visible: document.visibilityState }; })()`,
        ),
      }),
    };
    if (process.env.TRAZA && stats) await trace(app, name);
    const by = {};
    for (const p of cpu.processes) by[p.role] = +((by[p.role] ?? 0) + p.cpu).toFixed(1);
    console.log(
      `\n== ${name}: ${cpu.total} % de un hilo en ${cpu.seconds} s (ordenador al ${cpu.computer} %, CPU al ${cpu.speed} % de su velocidad base)`,
    );
    console.log("   procesos:", JSON.stringify(by));
    const engines = cpu.processes.filter((p) => Object.keys(p.gpu).length);
    console.log("   GPU:", engines.map((p) => `${p.role} ${JSON.stringify(p.gpu)}`).join("; "));
    const threads = cpu.threads.slice(0, 12).map((t) => `${t.name} ${t.cpu}`);
    console.log("   hilos:", threads.join(", "));
    for (const v of results[name].video ?? []) console.log("   vídeo:", JSON.stringify(v));
    console.log("   vivos:", JSON.stringify(results[name].vivos));
    if (results[name].pequena)
      console.log("   ventana Call:", JSON.stringify(results[name].pequena));
  };
  const wants = new Set(only.split(","));

  console.log(`${app.version}; ${SECONDS} s por escenario`);
  await wait(6000);
  if (wants.has("sin")) await measure("sin", { stats: false });
  if (wants.has("audio")) {
    await call("voice");
    await measure("audio");
    await hangUp();
  }
  if (["camara", "ventana", "pantalla", "minimizada", "colgar"].some((s) => wants.has(s))) {
    await call("video");
    if (wants.has("camara")) await measure("camara");
    if (wants.has("ventana")) {
      await me.click("Pop out");
      await measure("ventana", { small: await callWindow() });
      await me.click("Bring the call back");
      await wait(3000);
    }
    if (wants.has("pantalla")) {
      await me.click("Share screen");
      await wait(10_000);
      await measure("pantalla");
      await me.click("Stop sharing screen");
      await wait(3000);
    }
    if (wants.has("minimizada")) {
      await me.evaluate("__setFocus(false)"); // en la app, irse a otra ventana abre "Call"
      const small = await callWindow();
      await showWindow(app.pid, "minimizar");
      await wait(5000);
      await measure("minimizada", { small });
      await showWindow(app.pid, "restaurar");
      await me.evaluate("__setFocus(true)");
      await wait(3000);
    }
    await hangUp();
    if (wants.has("colgar")) {
      await wait(27_000); // 30 s después de colgar
      await measure("colgar", { stats: false });
    }
  }
} finally {
  if (process.env.OUT) writeFileSync(process.env.OUT, JSON.stringify(results, null, 2));
  await app?.stop();
  await peer?.stop();
  server.close();
}
process.exit(0);
