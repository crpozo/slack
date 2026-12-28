// Lo común de bench.mjs y screens.mjs: Edge/Chrome sin ventana, manejado por CDP, con una sesión inventada.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export const wait = (ms) => new Promise((r) => setTimeout(r, ms));
export const median = (xs) => [...xs].sort((a, b) => a - b)[Math.floor(xs.length / 2)];

export const BROWSER = [
  process.env.BROWSER_EXE,
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
].find((p) => p && existsSync(p));

const CLIENT = "clienteprueba";
export const ME = "00000000-0000-4000-8000-000000000000";
const emailOf = (id) => `persona${Number(id.slice(-12))}@example.test`;
const b64 = (o) => Buffer.from(JSON.stringify(o)).toString("base64url");
const jwt = (expiresIn, me) => {
  const now = Math.floor(Date.now() / 1000);
  const common = { sub: me, iat: now - 60, exp: now + expiresIn, "cognito:groups": ["admins"] };
  const id = { ...common, email: emailOf(me), token_use: "id", aud: CLIENT };
  return {
    id: `${b64({ alg: "RS256", kid: "x" })}.${b64(id)}.firma`,
    access: `${b64({ alg: "RS256", kid: "x" })}.${b64({ ...common, token_use: "access", username: me, client_id: CLIENT })}.firma`,
  };
};
/** Deja iniciada la sesión de una persona inventada (la 0, si no se dice cuál). */
export const seed = (expiresIn, me = ME) => {
  const t = jwt(expiresIn, me);
  const p = `CognitoIdentityServiceProvider.${CLIENT}`;
  return `
    localStorage.setItem("${p}.LastAuthUser", "${me}");
    localStorage.setItem("${p}.${me}.idToken", "${t.id}");
    localStorage.setItem("${p}.${me}.accessToken", "${t.access}");
    localStorage.setItem("${p}.${me}.refreshToken", "refresco");
    localStorage.setItem("${p}.${me}.clockDrift", "0");
    localStorage.setItem("slack.session", JSON.stringify({userId:"${me}",email:"${emailOf(me)}",role:"admin"}));`;
};

/**
 * Abre el navegador. `mobile`: 390x844 y táctil; si no, 1440x900. `cpu`: cuántas veces más lenta.
 * `probe`: código que corre antes que la página.
 */
export async function launchBrowser({ port, cpu, mobile = true, probe }) {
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
    if (mobile) {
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
    if (cpu > 1) await send("Emulation.setCPUThrottlingRate", { rate: cpu });
    if (probe) await send("Page.addScriptToEvaluateOnNewDocument", { source: probe });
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
    await send("Page.navigate", { url: `http://localhost:${port}${path}` });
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

  /** Sesión iniciada: se siembra una vez en el perfil del navegador. */
  async function signIn() {
    const setup = await open("/icons/favicon-16.png");
    await setup.until(`location.port === "${port}"`);
    await setup.evaluate(seed(6 * 3600));
    await setup.close();
  }

  async function close() {
    await cdp("Browser.close").catch(() => {});
    await wait(500);
    browser.kill();
    try {
      rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
    } catch {
      // Windows suelta el perfil tarde; queda en la carpeta temporal.
    }
  }

  return { open, signIn, close };
}
