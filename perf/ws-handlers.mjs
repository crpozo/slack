// Mide las funciones del WebSocket con el código de verdad (el mismo empaquetado que
// infra/lib/lambda.ts) y un transporte HTTP falso: latencias fijas y datos inventados.
// Nada sale a la red: si algo lo intenta, el proceso aborta con código 1.
// Uso: node perf/ws-handlers.mjs [función,función…]
//      node perf/ws-handlers.mjs --prueba-corte   demuestra que el corte funciona
//      node perf/ws-handlers.mjs --tls [función,función…]
// --tls usa el transporte de verdad del SDK contra un servidor TLS en este ordenador
// (127.0.0.1; hace falta `openssl` para su certificado), con las conexiones cerradas en
// cada medida: lo que pasa en una Lambda recién arrancada o parada un rato. Cada
// conexión nueva es CPU, y una Lambda de 512 MB tiene 0,29 de un núcleo.
import { execFileSync, fork } from "node:child_process";
import { generateKeyPairSync, sign } from "node:crypto";
import dns from "node:dns";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:https";
import { createRequire } from "node:module";
import net from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Readable } from "node:stream";
import { pathToFileURL } from "node:url";

const root = join(import.meta.dirname, "..");
const args = process.argv.slice(2);
const only = args.find((a) => !a.startsWith("--"))?.split(",");
const cutTest = args.includes("--prueba-corte");
const tls = args.includes("--tls");
const serverDir = args.find((a) => a.startsWith("--servidor="))?.slice("--servidor=".length);

// --- El corte: ni sockets, ni DNS, ni claves -------------------------------
function blocked(what) {
  console.error(`CORTADO: algo intentó salir a la red (${what}). No ha salido nada.`);
  process.exit(1);
}
let localPort; // solo con --tls: el servidor falso de este ordenador
const FAKED = new Set(["dynamodb.us-east-1.amazonaws.com", "perf.invalid"]);
const realConnect = net.Socket.prototype.connect;
net.Socket.prototype.connect = function (...a) {
  const to = Array.isArray(a[0]) ? a[0][0] : a[0];
  if (localPort && FAKED.has(to?.host)) {
    const here = { ...to, host: "127.0.0.1", port: localPort };
    if (Array.isArray(a[0])) a[0][0] = here;
    else a[0] = here;
    return realConnect.apply(this, a);
  }
  blocked(`conexión a ${to?.host ?? to?.path ?? to}`);
};
for (const api of [dns, dns.promises]) {
  for (const name of Object.keys(api)) {
    if (!/^(lookup|resolve)/.test(name)) continue;
    const real = api[name];
    api[name] = (host, ...rest) =>
      host === "127.0.0.1" ? real.call(api, host, ...rest) : blocked(`DNS de ${host}`);
  }
}
globalThis.fetch = (url) => blocked(`fetch a ${url}`);
for (const key of Object.keys(process.env)) if (key.startsWith("AWS_")) delete process.env[key];

const T = (name) => `perf-${name}`;
Object.assign(process.env, {
  AWS_REGION: "us-east-1",
  AWS_ACCESS_KEY_ID: "INVENTADA",
  AWS_SECRET_ACCESS_KEY: "inventada",
  LOG_LEVEL: "error",
  MESSAGES_TABLE: T("messages"),
  CONNECTIONS_TABLE: T("connections"),
  CHANNELS_TABLE: T("channels"),
  USERS_TABLE: T("users"),
  BOARDS_TABLE: T("boards"),
  CALL_ROOMS_TABLE: T("call-rooms"),
  CHANNEL_MEDIA_TABLE: T("channel-media"),
  PUSH_SUBSCRIPTIONS_TABLE: T("push"),
  ATTACHMENTS_BUCKET: "perf-attachments",
  WS_ENDPOINT: "https://perf.invalid/prod",
  USER_POOL_ID: "us-east-1_PERF",
  USER_POOL_CLIENT_ID: "perf-client",
});

// --- Datos inventados ------------------------------------------------------
const NOW = Date.now();
const uid = (i) => `00000000-0000-4000-8000-${String(i).padStart(12, "0")}`;
const ME = uid(0);
const users = Array.from({ length: 25 }, (_, i) => ({
  userId: uid(i),
  email: `persona${i}@example.test`,
  displayName: `Persona ${i}`,
  updatedAt: NOW,
  role: i < 3 ? "admin" : "member",
}));
const sk = (at) => `${at}#01K${String(at).padStart(23, "0")}`;
const channels = Array.from({ length: 60 }, (_, i) => {
  const dm = i >= 36;
  const lastMessageAt = NOW - i * 3_600_000;
  const members = dm ? [ME, uid(i - 35)] : users.map((u) => u.userId);
  return {
    channelId: i === 0 ? "ch_general" : dm ? `dm_${members.join("_")}` : `ch_${i}`,
    name: `Proyecto ${i}`,
    slug: `proyecto-${i}`,
    type: dm ? "dm" : i % 3 === 1 ? "private" : "public",
    createdBy: ME,
    createdAt: NOW - 90 * 86_400_000 + i,
    lastMessageAt,
    archived: false,
    ...((dm || i % 3 === 1) && { members }),
    // Quien ha leído: todo el mundo en un canal, los dos en un DM.
    reads: Object.fromEntries(members.map((u) => [u, { sk: sk(lastMessageAt), at: NOW }])),
  };
});
const connections = Array.from({ length: 30 }, (_, i) => ({
  connectionId: `conn-${i}`,
  userId: uid(i % 25),
  role: i < 3 ? "admin" : "member",
  activeAt: NOW,
}));
const messages = Array.from({ length: 50 }, (_, i) => {
  const at = NOW - i * 60_000;
  const key = `attachments/ch_general/${i}`;
  return {
    channelId: "ch_general",
    sk: sk(at),
    messageId: sk(at).split("#")[1],
    userId: uid(i % 25),
    userEmail: `persona${i % 25}@example.test`,
    text: "He revisado el documento entero y hay un par de cosas que cambiar antes de enviarlo.",
    createdAt: at,
    clientId: `c-${i}`,
    reactions: {},
    attachments:
      i % 5 === 0
        ? [
            {
              key: `${key}/foto.jpg`,
              thumbKey: `${key}/foto-thumb.webp`,
              name: "foto.jpg",
              contentType: "image/jpeg",
              size: 400_000,
            },
          ]
        : [],
  };
});

// --- Transporte falso ------------------------------------------------------
const LATENCY = { ddb: 6, post: 12, postSlow: 250, jwks: 60 };
let scale = 1; // 0: sin esperas, para medir solo la CPU
let run; // la medida en curso

// setTimeout en Windows redondea a ~15 ms: esto espera lo justo.
const due = [];
let ticking = false;
function tick() {
  const now = performance.now();
  for (let i = due.length - 1; i >= 0; i--) if (due[i].at <= now) due.splice(i, 1)[0].resolve();
  if (due.length) setImmediate(tick);
  else ticking = false;
}
const wait = (ms) =>
  ms === 0
    ? Promise.resolve()
    : new Promise((resolve) => {
        due.push({ at: performance.now() + ms, resolve });
        if (!ticking) setImmediate(tick);
        ticking = true;
      });

const marshal = (v) => {
  if (v === undefined || v === null) return { NULL: true };
  if (typeof v === "string") return { S: v };
  if (typeof v === "number") return { N: String(v) };
  if (typeof v === "boolean") return { BOOL: v };
  if (Array.isArray(v)) return { L: v.map(marshal) };
  return { M: marshalItem(v) };
};
const marshalItem = (o) =>
  Object.fromEntries(
    Object.entries(o)
      .filter(([, v]) => v !== undefined)
      .map(([k, v]) => [k, marshal(v)]),
  );
const rows = {
  users: users.map(marshalItem),
  channels: channels.map(marshalItem),
  connections: connections.map(marshalItem),
  messages: messages.map(marshalItem),
};

function dynamo(op, input) {
  const table = input.TableName?.replace("perf-", "");
  if (op === "Scan") return { Items: rows[table] ?? [], Count: rows[table]?.length ?? 0 };
  if (op === "GetItem") {
    const [name, value] = Object.entries(input.Key)[0];
    const Item = rows[table]?.find((r) => r[name]?.S === value.S);
    return Item ? { Item } : {};
  }
  if (op === "Query") {
    // Todo está leído: los no leídos (la única Query con BETWEEN) vuelven vacíos.
    if (input.KeyConditionExpression.includes("BETWEEN")) return { Items: [], Count: 0 };
    return { Items: (rows[table] ?? []).slice(0, input.Limit) };
  }
  if (op === "UpdateItem" && input.ReturnValues === "ALL_NEW")
    return { Attributes: rows.messages[1] };
  if (["PutItem", "UpdateItem", "DeleteItem", "TransactWriteItems"].includes(op)) return {};
  throw new Error(`DynamoDB ${op}: el doble no lo conoce`);
}

const inUse = {};
const queue = {};
/** Lo que contestan DynamoDB y API Gateway: estado, cuerpo y cuánto tardan. */
function answer(host, headers, path, body) {
  if (host.startsWith("dynamodb.")) {
    const op = headers["x-amz-target"].split(".")[1];
    return { statusCode: 200, body: JSON.stringify(dynamo(op, JSON.parse(body))), ms: LATENCY.ddb };
  }
  if (host !== "perf.invalid") throw new Error(`${host}: el doble no lo conoce`);
  const n = Number(path.split("-").pop());
  // Una conexión de cada diez es lenta y una de las treinta está muerta (410).
  return {
    statusCode: n === 17 ? 410 : 200,
    body: "{}",
    ms: n % 10 === 9 ? LATENCY.postSlow : LATENCY.post,
  };
}
const headersFor = (statusCode) => ({
  "content-type": "application/x-amz-json-1.0",
  ...(statusCode === 410 && { "x-amzn-errortype": "GoneException" }),
});

globalThis.__perfTransport = async (request, maxSockets) => {
  const host = request.hostname;
  const mine = run;
  const step = mine.finished + 1;
  mine.requests++;
  if ((inUse[host] ??= 0) >= maxSockets) await new Promise((r) => (queue[host] ??= []).push(r));
  else inUse[host]++;
  mine.peak = Math.max(mine.peak, inUse[host]);
  const { statusCode, body, ms } = answer(host, request.headers, request.path, request.body);
  await wait(ms * scale);
  if (request.path.endsWith("/conn-0")) {
    mine.replyAt ??= performance.now() - mine.start;
    mine.bytes += Buffer.byteLength(request.body);
  }
  const next = queue[host]?.shift();
  if (next) next();
  else inUse[host]--;
  // Un paso termina cuando algo que empezó en él responde: cuenta los que van en fila.
  mine.finished = Math.max(mine.finished, step);
  return {
    response: {
      statusCode,
      headers: headersFor(statusCode),
      body: Readable.from([Buffer.from(body)]),
    },
  };
};

if (serverDir) {
  const server = createServer(
    { key: readFileSync(join(serverDir, "k.pem")), cert: readFileSync(join(serverDir, "c.pem")) },
    async (req, res) => {
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      const reply = answer(
        req.headers.host,
        req.headers,
        req.url,
        Buffer.concat(chunks).toString(),
      );
      await wait(reply.ms);
      res.writeHead(reply.statusCode, headersFor(reply.statusCode)).end(reply.body);
    },
  );
  server.on("secureConnection", () => process.send("conexión"));
  server.listen(0, "127.0.0.1", () => process.send(server.address().port));
  process.on("disconnect", () => process.exit(0));
  await new Promise(() => {}); // sirve hasta que el banco termine
}

const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
const jwks = {
  keys: [{ ...publicKey.export({ format: "jwk" }), kid: "k", alg: "RS256", use: "sig" }],
};
const issuer = "https://cognito-idp.us-east-1.amazonaws.com/us-east-1_PERF";
const b64 = (o) => Buffer.from(JSON.stringify(o)).toString("base64url");
const claims = {
  sub: ME,
  aud: "perf-client",
  iss: issuer,
  token_use: "id",
  email: users[0].email,
  iat: Math.floor(NOW / 1000),
  exp: Math.floor(NOW / 1000) + 3600,
  "cognito:groups": ["admins"],
};
const unsigned = `${b64({ alg: "RS256", kid: "k" })}.${b64(claims)}`;
const jwt = `${unsigned}.${sign("RSA-SHA256", Buffer.from(unsigned), privateKey).toString("base64url")}`;
globalThis.__perfJwks = async (uri) => {
  if (!String(uri).startsWith(issuer)) blocked(`JWKS en ${uri}`);
  const mine = run;
  mine.requests++;
  await wait(LATENCY.jwks * scale);
  mine.finished++;
  return Buffer.from(JSON.stringify(jwks));
};

// Los registros de las funciones no son la medida.
const print = console.log;
for (const level of ["log", "warn"]) console[level] = () => {};
function show(rows) {
  console.log = print;
  console.table(rows);
}

// --- Empaquetado -----------------------------------------------------------
const cases = {
  authorizer: ["authorizer", { queryStringParameters: { token: jwt }, methodArn: "arn:perf" }],
  connect: ["connect", null],
  "channel list": ["channel", { op: "list" }],
  "user list": ["user", { op: "list" }],
  "call rooms": ["call", { signal: "rooms" }],
  history: ["history", { channelId: "ch_general" }],
  message: ["message", { channelId: "ch_general", text: "Hola", clientId: "nuevo-1" }],
  read: ["read", { channelId: "ch_general", sk: sk(NOW) }],
  react: ["react", { channelId: "ch_general", sk: messages[1].sk, emoji: "👍", op: "add" }],
  typing: ["typing", { channelId: "ch_general" }],
  "ping probe": ["ping", { active: true, probe: true }],
};
const eventFor = (fn, body) =>
  fn === "authorizer"
    ? body
    : {
        body: body && JSON.stringify({ action: fn, ...body }),
        requestContext: {
          routeKey: fn === "connect" ? "$connect" : fn,
          connectionId: "conn-0",
          authorizer: { userId: ME, email: users[0].email, role: "admin" },
        },
      };

const out = mkdtempSync(join(tmpdir(), "perf-ws-"));
async function bundle(realTransport) {
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, "package.json"), '{"type":"module"}');
  const esbuild = createRequire(join(root, "package.json"))("esbuild");
  await esbuild.build({
    entryPoints: [...new Set(Object.values(cases).map(([fn]) => fn))].map((fn) =>
      join(root, `backend/src/handlers/${fn}.ts`),
    ),
    outdir: out,
    bundle: true,
    platform: "node",
    format: "esm",
    mainFields: ["module", "main"],
    banner: {
      js: "import { createRequire } from 'node:module'; const require = createRequire(import.meta.url);",
    },
    minify: true,
    target: "node22",
    logLevel: "error",
    plugins: realTransport
      ? []
      : [
          {
            name: "transporte-falso",
            setup(build) {
              build.onLoad(
                { filter: /node-http-handler[\\/]dist-es[\\/]node-http-handler\.js$/ },
                () => ({
                  contents: `export const DEFAULT_REQUEST_TIMEOUT = 0;
export class NodeHttpHandler {
  metadata = { handlerProtocol: "http/1.1" };
  static create(o) { return typeof o?.handle === "function" ? o : new NodeHttpHandler(o); }
  constructor(o) { this.maxSockets = o?.httpsAgent?.maxSockets ?? 50; } // 50: el del SDK
  handle(request) { return globalThis.__perfTransport(request, this.maxSockets); }
  updateHttpClientConfig() {}
  httpHandlerConfigs() { return {}; }
  destroy() {}
}`,
                }),
              );
              build.onLoad(
                { filter: /aws-jwt-verify[\\/]dist[\\/]esm[\\/]https-node\.js$/ },
                () => ({
                  contents: `export const fetch = (uri) => globalThis.__perfJwks(uri);`,
                }),
              );
            },
          },
        ],
  });
}

async function once(handler, event) {
  run = {
    start: performance.now(),
    requests: 0,
    finished: 0,
    peak: 0,
    bytes: 0,
    replyAt: undefined,
  };
  const mine = run;
  const result = await handler(structuredClone(event));
  mine.ms = performance.now() - mine.start;
  const denied = result.policyDocument?.Statement[0].Effect === "Deny";
  if (denied || (result.statusCode ?? 200) !== 200) throw new Error(JSON.stringify(result));
  return mine;
}
const median = (list) => [...list].sort((a, b) => a - b)[Math.floor(list.length / 2)];

process.on("exit", () => rmSync(out, { recursive: true, force: true }));
await bundle(cutTest || tls);
if (cutTest) {
  // El mismo código con el transporte de verdad del SDK: tiene que morir aquí.
  run = { requests: 0, finished: 0 };
  const { handler } = await import(pathToFileURL(join(out, "connect.js")).href);
  await handler(eventFor("connect", null));
  console.error("EL CORTE NO FUNCIONA: la función terminó sin que nada la parase.");
  process.exit(2);
}

if (tls) {
  const openssl =
    "req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=perf -keyout k.pem -out c.pem";
  const exe = [
    process.env.OPENSSL_EXE,
    "C:/Program Files/Git/usr/bin/openssl.exe",
    "/usr/bin/openssl",
  ].find((p) => p && existsSync(p));
  execFileSync(exe, openssl.split(" "), {
    cwd: out,
    stdio: "ignore",
    env: { ...process.env, MSYS_NO_PATHCONV: "1" },
  });
  process.env.NODE_TLS_REJECT_UNAUTHORIZED = "0"; // certificado inventado, solo 127.0.0.1
  process.removeAllListeners("warning");
  const server = fork(import.meta.filename, [`--servidor=${out}`]);
  let opened = 0;
  localPort = await new Promise((resolve) =>
    server.on("message", (m) => (m === "conexión" ? opened++ : resolve(m))),
  );
  const results = [];
  const each = 5;
  for (const [name, [fn, body]] of Object.entries(cases)) {
    if (fn === "authorizer" || (only && !only.includes(fn))) continue;
    const passes = [];
    for (let pass = -1; pass < 3; pass++) {
      const walls = [];
      let cpu = 0;
      opened = 0;
      for (let i = 0; i < each; i++) {
        // Un módulo nuevo es un cliente nuevo del SDK: sin conexiones abiertas.
        const { handler } = await import(`${pathToFileURL(join(out, `${fn}.js`))}?${pass}-${i}`);
        const event = eventFor(fn, body);
        const before = process.cpuUsage();
        const start = performance.now();
        const { statusCode } = await handler(event);
        walls.push(performance.now() - start);
        const used = process.cpuUsage(before);
        cpu += (used.user + used.system) / 1000;
        if (statusCode !== 200) throw new Error(`${name}: ${statusCode}`);
      }
      // La pasada -1 calienta el motor y no cuenta.
      if (pass >= 0) passes.push({ ms: median(walls), cpu: cpu / each, opened: opened / each });
    }
    const cpu = median(passes.map((p) => p.cpu));
    results.push({
      función: name,
      ms: Math.round(median(passes.map((p) => p.ms))),
      "conexiones nuevas": Math.round(median(passes.map((p) => p.opened))),
      "CPU aquí": Math.round(cpu),
      "CPU a 0,29 núcleos": Math.round((cpu * 1769) / 512),
    });
  }
  show(results);
  server.disconnect();
  process.exit(0);
}

const table = [];
for (const [name, [fn, body]] of Object.entries(cases)) {
  if (only && !only.includes(fn)) continue;
  const { handler } = await import(`${pathToFileURL(join(out, `${fn}.js`)).href}?${name}`);
  const event = eventFor(fn, body);
  scale = 0;
  const first = await once(handler, event); // la primera vez en un proceso: sin compilar en caliente
  const cpu = [];
  for (let i = 0; i < 5; i++) cpu.push((await once(handler, event)).ms);
  scale = 1;
  const passes = [];
  for (let i = 0; i < 3; i++) passes.push(await once(handler, event));
  const last = passes[2];
  table.push({
    función: name,
    ms: Math.round(median(passes.map((p) => p.ms))),
    "ms hasta mi respuesta": last.replyAt && Math.round(median(passes.map((p) => p.replyAt))),
    "CPU 1.ª vez": Math.round(first.ms),
    "CPU después": Number(median(cpu).toFixed(1)),
    "pasos en fila": last.finished,
    peticiones: last.requests,
    "a la vez": last.peak,
    "KB a mí": Math.round(last.bytes / 102.4) / 10,
  });
}
show(table);
