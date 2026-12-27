// Banco de pruebas: hace de CloudFront, API Gateway y WebSocket con datos inventados.
// No toca nada real. Uso: node perf/server.mjs <carpeta dist> <puerto>
// Los retardos imitan un móvil en 4G (ver NET). El puerto+1 hace de fonts.googleapis.com.
import { createHash } from "node:crypto";
import { existsSync, readFileSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { extname, join } from "node:path";
import { brotliCompressSync, constants } from "node:zlib";

const require = createRequire(import.meta.url);
const { WebSocketServer } = require(
  join(import.meta.dirname, "../node_modules/.pnpm/ws@8.22.0/node_modules/ws"),
);

/** Milisegundos. Ajustables por variable de entorno (NET=0: sin retardos). */
export const NET =
  process.env.NET === "0"
    ? { entry: 0, asset: 0, font: 0, api: 0, wsConnect: 0, wsReply: 0, bytesPerMs: Infinity }
    : {
        entry: 250, // index.html, config.json, sw.js: no-cache, el edge revalida con S3
        asset: 120, // /assets/*: un viaje al edge
        font: 480, // otro origen: DNS + TCP + TLS + respuesta
        api: 300, // API Gateway + Lambda caliente
        wsConnect: 700, // TLS + authorizer + $connect
        wsReply: 220, // ruta del WebSocket con la Lambda caliente
        bytesPerMs: 1250, // 10 Mbit/s
      };

const CHANNELS = Number(process.env.CHANNELS ?? 40);
const USERS = 25;
const MESSAGES = 50;
export const ME = "00000000-0000-4000-8000-000000000000";
const uid = (i) => `00000000-0000-4000-8000-${String(i).padStart(12, "0")}`;
const T0 = Date.UTC(2026, 11, 20, 12);
const ulidish = (n) => `01K${String(n).padStart(23, "0")}`;

const users = Array.from({ length: USERS }, (_, i) => ({
  userId: uid(i),
  email: `persona${i}@example.test`,
  displayName: `Persona ${i}`,
  updatedAt: T0,
  role: i < 3 ? "admin" : "member",
}));
const TEXTS = [
  "Listo, ya está subido.",
  "**Resumen de hoy**\n- Cerrado el diseño\n- Falta revisar el `login`\n- Mañana a las 10:00 reunión",
  "¿Alguien puede mirar https://example.com/informe/2026 cuando tenga un momento?",
  "Perfecto 👍 gracias @Persona 3",
  "```\nconst total = items.reduce((a, b) => a + b.price, 0);\nconsole.log(total);\n```",
  "He revisado el documento entero y creo que hay un par de cosas que cambiar antes de enviarlo al cliente: el presupuesto de la segunda página no cuadra con el anexo y faltan las fechas de entrega.",
];
const cmp = (a, b) => (a < b ? -1 : 1);
const channels = Array.from({ length: CHANNELS }, (_, i) => {
  const dm = i >= CHANNELS * 0.6;
  const peer = uid(1 + (i % (USERS - 1)));
  const channelId =
    i === 0 ? "ch_general" : dm ? `dm_${[ME, peer].sort(cmp).join("_")}` : `ch_${i}`;
  const lastMessageAt = T0 - i * 3_600_000;
  return {
    channelId,
    name: i === 0 ? "general" : dm ? channelId : `Proyecto ${i}`,
    slug: i === 0 ? "general" : dm ? undefined : `proyecto-${i}`,
    type: dm ? "dm" : i % 3 === 1 ? "private" : "public",
    createdBy: ME,
    createdAt: T0 - 90 * 86_400_000 + i,
    lastMessageAt,
    archived: false,
    ...(dm ? { members: [ME, peer] } : i % 3 === 1 && { members: users.map((u) => u.userId) }),
    topic: dm ? undefined : "Todo lo del proyecto",
    ...(!dm && i > 0 && i % 2 === 0 && { isProject: true, linkedBoardId: `b${i}` }),
    projectStatus: "active",
    reads: Object.fromEntries(
      users
        .slice(0, 12)
        .map((u) => [
          u.userId,
          { sk: `${lastMessageAt - 60_000}#${ulidish(1)}`, at: lastMessageAt },
        ]),
    ),
  };
}).filter((c, i, all) => all.findIndex((x) => x.channelId === c.channelId) === i);

function history(channelId, count = MESSAGES, before = Infinity) {
  const c = channels.findIndex((x) => x.channelId === channelId);
  if (c < 0) return [];
  const last = Math.min(channels[c].lastMessageAt, before);
  return Array.from({ length: count }, (_, k) => {
    const n = count - 1 - k;
    const createdAt = last - n * 420_000;
    const u = users[(c + Math.floor(k / 2)) % USERS];
    return {
      messageId: `m-${c}-${createdAt}`,
      channelId,
      sk: `${createdAt}#${ulidish(k)}`,
      userId: u.userId,
      userEmail: u.email,
      text: TEXTS[(k + c) % TEXTS.length],
      attachments: [],
      createdAt,
      ...(k % 7 === 0 && { reactions: { "👍": [uid(1), uid(2)] } }),
    };
  });
}

const boards = channels
  .filter((c) => c.linkedBoardId)
  .map((c) => ({
    boardId: c.linkedBoardId,
    name: c.name,
    ownerId: ME,
    members: users.map((u) => u.userId),
    createdAt: c.createdAt,
  }));

function api(path) {
  if (path === "/boards") return { boards };
  const tasks = /^\/boards\/([^/]+)\/tasks$/.exec(path);
  if (tasks) {
    return {
      tasks: Array.from({ length: 80 }, (_, i) => ({
        taskId: `t${i}`,
        boardId: tasks[1],
        title: `Tarea ${i}`,
        description: "Una descripción normal",
        status: ["todo", "in_progress", "done"][i % 3],
        priority: ["low", "medium", "high"][i % 3],
        assigneeId: uid(i % USERS),
        order: i,
        createdBy: ME,
        createdAt: T0 - i * 1000,
        updatedAt: T0 - i * 1000,
      })),
    };
  }
  return null;
}

const MIME = {
  ".html": "text/html",
  ".js": "text/javascript",
  ".css": "text/css",
  ".json": "application/json",
  ".webmanifest": "application/manifest+json",
  ".png": "image/png",
  ".webp": "image/webp",
  ".wav": "audio/wav",
};
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

export function start(dist, port, stats = { requests: [] }) {
  const cache = new Map();
  const load = (path) => {
    if (cache.has(path)) return cache.get(path);
    let body = readFileSync(join(dist, path));
    if (path === "/index.html") {
      body = Buffer.from(
        body
          .toString()
          .replaceAll("https://fonts.googleapis.com", `http://127.0.0.1:${port + 1}`)
          .replaceAll("https://fonts.gstatic.com", `http://127.0.0.1:${port + 1}`),
      );
    }
    const text = /\.(html|js|css|json|webmanifest)$/.test(path);
    const entry = {
      body: text
        ? brotliCompressSync(body, { params: { [constants.BROTLI_PARAM_QUALITY]: 5 } })
        : body,
      br: text,
      etag: `"${createHash("sha1").update(body).digest("hex")}"`,
    };
    cache.set(path, entry);
    return entry;
  };
  const config = Buffer.from(
    JSON.stringify({
      wsUrl: `ws://localhost:${port}/ws`,
      userPoolId: "us-east-1_PRUEBA000",
      userPoolClientId: "clienteprueba",
      tasksUrl: `http://localhost:${port}/api`,
    }),
  );

  const server = createServer(async (req, res) => {
    const path = decodeURIComponent(new URL(req.url, "http://x").pathname);
    if (path.startsWith("/api/")) {
      stats.requests.push({ path, status: 200, bytes: 0 });
      await wait(NET.api);
      const body = api(path.slice(4));
      res.writeHead(body ? 200 : 404, { "content-type": "application/json" });
      return res.end(JSON.stringify(body ?? { message: "no existe en el banco de pruebas" }));
    }
    let file = path;
    if (path === "/config.json") {
      cache.set(path, {
        body: config,
        br: false,
        etag: `"${createHash("sha1").update(config).digest("hex")}"`,
      });
    } else if (
      path === "/" ||
      !existsSync(join(dist, path)) ||
      !statSync(join(dist, path)).isFile()
    )
      file = "/index.html";
    const immutable = !["/index.html", "/config.json", "/sw.js", "/manifest.webmanifest"].includes(
      file,
    );
    const { body, br, etag } = load(file);
    await wait(immutable ? NET.asset : NET.entry);
    const headers = {
      "cache-control": immutable ? "public, max-age=31536000, immutable" : "no-cache",
      etag,
      vary: "Accept-Encoding",
    };
    if (req.headers["if-none-match"] === etag) {
      stats.requests.push({ path, status: 304, bytes: 0 });
      res.writeHead(304, headers);
      return res.end();
    }
    stats.requests.push({ path, status: 200, bytes: body.length });
    await wait(body.length / NET.bytesPerMs);
    res.writeHead(200, {
      ...headers,
      "content-type": MIME[extname(file)] ?? "application/octet-stream",
      ...(br && { "content-encoding": "br" }),
      "content-length": body.length,
    });
    res.end(body);
  });

  const fonts = createServer(async (_req, res) => {
    stats.requests.push({ path: "(google fonts css)", status: 200, bytes: 2587 });
    await wait(NET.font);
    res.writeHead(200, {
      "content-type": "text/css",
      // Google la sirve con un día de caché privada.
      "cache-control": "private, max-age=86400, stale-while-revalidate=604800",
      "access-control-allow-origin": "*",
    });
    res.end("/* Newsreader */");
  });

  const wss = new WebSocketServer({ noServer: true });
  const sockets = new Set();
  server.on("upgrade", async (req, socket, head) => {
    await wait(NET.wsConnect);
    if (socket.destroyed) return;
    wss.handleUpgrade(req, socket, head, (ws) => {
      sockets.add(ws);
      ws.on("close", () => sockets.delete(ws));
      const send = async (event, ms = NET.wsReply) => {
        await wait(ms);
        if (ws.readyState === 1) ws.send(JSON.stringify(event));
      };
      ws.on("message", (raw) => {
        const m = JSON.parse(String(raw));
        stats.requests.push({
          path: `ws:${m.action}${m.op ? `.${m.op}` : ""}`,
          status: 200,
          bytes: 0,
        });
        if (m.action === "channel" && m.op === "list")
          void send({
            type: "channel.list",
            channels,
            unread: Object.fromEntries(channels.map((c, i) => [c.channelId, i % 4 === 1 ? 3 : 0])),
          });
        else if (m.action === "user" && m.op === "list") {
          void send({ type: "user.list", users, online: users.slice(0, 8).map((u) => u.userId) });
          void send({ type: "user.prefs", pinned: [channels[2].channelId], channelOrder: [] });
        } else if (m.action === "history" && !m.thread) {
          const before = m.cursor ? Number(m.cursor) : Infinity;
          const items = history(m.channelId, MESSAGES, before);
          void send({
            type: "history.page",
            channelId: m.channelId,
            items,
            nextCursor: String(items[0].createdAt - 420_000),
          });
        } else if (m.action === "ping" && m.probe) void send({ type: "pong" });
        else if (m.action === "call" && m.signal === "rooms")
          void send({ type: "call.rooms", rooms: [] });
        else if (m.action === "message")
          void send({
            type: "message.new",
            clientId: m.clientId,
            message: {
              messageId: `n-${m.clientId}`,
              channelId: m.channelId,
              sk: `${Date.now()}#${m.clientId}`,
              userId: ME,
              userEmail: users[0].email,
              text: m.text,
              attachments: [],
              createdAt: Date.now(),
              clientId: m.clientId,
            },
          });
      });
    });
  });
  return new Promise((resolve) => {
    fonts.listen(port + 1, "127.0.0.1", () =>
      server.listen(port, () =>
        resolve({
          stats,
          setDist: (d) => {
            dist = d;
            cache.clear();
          },
          close: () => {
            for (const s of sockets) s.terminate();
            server.closeAllConnections();
            fonts.closeAllConnections();
            server.close();
            fonts.close();
          },
        }),
      ),
    );
  });
}

if (process.argv[1] === import.meta.filename) {
  const [dist, port = "4300"] = process.argv.slice(2);
  await start(dist, Number(port));
  console.log(`Banco de pruebas en http://localhost:${port}`);
}
