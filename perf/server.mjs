// Banco de pruebas: hace de CloudFront, API Gateway y WebSocket con datos inventados.
// No toca nada real. Uso: node perf/server.mjs <carpeta dist> <puerto>
// Los retardos imitan un móvil en 4G (ver NET). El puerto+1 hace de fonts.googleapis.com.
import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { extname, join, relative } from "node:path";
import { brotliCompressSync, constants } from "node:zlib";

const require = createRequire(import.meta.url);
const { WebSocketServer } = require(
  join(import.meta.dirname, "../node_modules/.pnpm/ws@8.22.0/node_modules/ws"),
);

/** Milisegundos. Por variable de entorno: NET=0, sin retardos; NET=mala, poca cobertura. */
export const NET =
  process.env.NET === "0"
    ? { entry: 0, asset: 0, font: 0, api: 0, wsConnect: 0, wsReply: 0, bytesPerMs: Infinity }
    : process.env.NET === "mala"
      ? // Unos 400 ms por viaje y 1 Mbit/s.
        {
          entry: 900,
          asset: 450,
          font: 1700,
          api: 900,
          wsConnect: 2000,
          wsReply: 650,
          bytesPerMs: 125,
        }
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

/** Respuestas de las pantallas que no son el chat. Solo ve la ruta (sin `?…`): el calendario responde siempre igual. */
function api(path) {
  const DAY = 86_400_000;
  const now = Date.now();
  const day = (ms) => new Date(ms).toISOString().slice(0, 10);
  const many = (n, fn) => Array.from({ length: n }, (_, i) => fn(i));
  const name = (i) => users[i % USERS].displayName;
  if (path === "/boards") return { boards };
  const tasks = /^\/boards\/([^/]+)\/tasks$/.exec(path);
  if (tasks) {
    return {
      tasks: many(80, (i) => ({
        taskId: `t${i}`,
        boardId: tasks[1],
        title: `Tarea ${i}`,
        description: "Una descripción normal",
        status: ["TODO", "IN_PROGRESS", "DONE"][i % 3],
        assigneeId: uid(i % USERS),
        project: "Web",
        notes: "",
        attachments: [],
        createdBy: ME,
        createdAt: T0 - (80 - i) * 1000,
        updatedAt: T0 - i * 1000,
        doneAt: i % 3 === 2 ? now - DAY : null,
        isArchived: false,
      })),
    };
  }
  if (path === "/calendar/events") {
    const base = (i, from) => ({
      eventId: `ev_${i}`,
      title: `Reunión ${i}`,
      description: "Seguimiento",
      startAt: from,
      endAt: from + 3_600_000,
      createdBy: ME,
      createdAt: T0,
      updatedAt: T0,
    });
    return {
      events: many(60, (i) => {
        const from = Math.floor(now / DAY) * DAY + (i - 20) * DAY + 15 * 3_600_000;
        const people = [ME, uid(1 + (i % 20))];
        if (i % 10 === 5)
          return {
            ...base(i, from),
            title: `Vacaciones de ${name(i)}`,
            type: "vacation",
            allDay: true,
            startDate: day(from),
            endDate: day(from + 2 * DAY),
            endAt: from + 3 * DAY,
            participants: [uid(i % USERS)],
            status: "approved",
            days: 3,
            note: "",
          };
        return {
          ...base(i, from),
          type: "meeting",
          allDay: false,
          participants: people,
          ...(i % 15 === 0 && { recurrence: { freq: "weekly", interval: 1 } }),
        };
      }),
    };
  }
  if (path === "/calendar/balances") {
    const year = day(now).slice(0, 4);
    const balances = users.map((u, i) => ({
      userId: u.userId,
      year,
      allowance: 15,
      used: i % 9,
      pending: i % 3,
    }));
    return { year, mine: balances[0], balances };
  }
  if (path === "/notes/topics")
    return {
      topics: ["Daily Sync", "Client Call", "Planning"].map((topic, i) => ({
        topic,
        count: 9 - i,
      })),
    };
  if (path === "/notes")
    return {
      notes: many(20, (i) => {
        const at = now - i * 20 * 3_600_000;
        const peer = uid(1 + (i % 8));
        const summary = `## Resumen\n${TEXTS[5]}\n\n## Decisiones\n- Cerrar el diseño\n- Enviar el presupuesto\n\n## Acciones\n- [ ] ${name(i)}: revisar el anexo`;
        return {
          messageId: `note-${i}`,
          channelId: `dm_${[ME, peer].sort(cmp).join("_")}`,
          sk: `${at}#${ulidish(i)}`,
          userId: ME,
          userEmail: users[0].email,
          text: summary,
          attachments: [],
          createdAt: at,
          kind: "ai_notes",
          aiNotes: {
            callId: `call-${i}`,
            status: "ready",
            summary,
            startedAt: at - 1_800_000,
            endedAt: at,
            participants: [ME, peer].sort(cmp),
            category: ["project", "client", "planning"][i % 3],
            topics: ["Diseño", "Presupuesto", `Tema ${i % 5}`],
            title: `Reunión de seguimiento ${i}`,
            details: true,
          },
        };
      }),
      nextCursor: null,
    };
  const story = (i) => ({
    title: `Un modelo nuevo para programar, número ${i}`,
    link: `https://example.test/noticia/${i}`,
    snippet: TEXTS[5].slice(0, 200),
    pubDate: new Date(now - i * 3_600_000).toISOString(),
    imageUrl: null,
    sourceName: `Fuente ${i % 12}`,
  });
  if (path === "/news")
    return {
      articles: many(40, story),
      sources: many(20, (i) => ({ name: `Fuente ${i}`, connected: true, stories: 2 })),
      source: "Fuente 0, Fuente 1",
      // Horas que tenía la lista (perf/screens.mjs: la que el navegador guardó otro día).
      fetchedAt: now - Number(process.env.NEWS_HOURS ?? 0) * 3_600_000,
    };
  if (path === "/news/insights")
    return {
      insights: {
        day: day(now),
        generatedAt: now - 6 * 3_600_000,
        storyCount: 40,
        stories: many(6, (i) => ({
          headline: `Titular en español ${i}`,
          summary: TEXTS[5],
          whyItMatters: TEXTS[5],
          sourceName: `Fuente ${i}`,
          link: story(i).link,
          thumbnailUrl: null,
          pubDate: story(i).pubDate,
        })),
        trends: many(4, (i) => ({ topic: `Tendencia ${i}`, text: `**Clave**: ${TEXTS[5]}` })),
        takeaways: many(5, (i) => ({
          lead: `Probar ${i}`,
          body: TEXTS[5],
          horizon: ["ahora", "trimestre", "vigilar"][i % 3],
        })),
        watchlist: many(4, (i) => ({ topic: `Seguir ${i}`, text: TEXTS[5] })),
        articles: many(40, (i) => ({ title: story(i).title, link: story(i).link })),
        source: "Fuente 0, Fuente 1",
      },
    };
  if (path === "/news/social") {
    const key = "instagram#cuenta.prueba";
    return {
      sources: [
        {
          key,
          type: "instagram",
          username: "cuenta.prueba",
          displayName: "Cuenta de prueba",
          active: true,
          status: "ok",
          updatedAt: now,
        },
      ],
      posts: many(30, (i) => ({
        id: `p${i}`,
        sourceKey: key,
        caption: TEXTS[5],
        isVideo: i % 2 === 0,
        isAlbum: false,
        permalink: `https://example.test/p/${i}`,
        publishedAt: new Date(now - i * DAY).toISOString(),
        imageUrl: null,
      })),
    };
  }
  if (path === "/skills")
    return {
      skills: many(25, (i) => ({
        id: `sk_${i}`,
        slug: `habilidad-${i}`,
        name: `habilidad-${i}`,
        description: TEXTS[5],
        sourceType: i % 2 ? "github" : "team",
        category: ["Security", "Frontend", "Backend"][i % 3],
        ...(i % 2 && { repoUrl: "https://github.com/ejemplo/skills", repoPath: `skills/${i}` }),
        files: many(12, (k) => ({ path: `references/${k}.md`, size: 9000 })),
        authorId: ME,
        authorName: name(0),
        createdAt: T0,
        updatedAt: T0,
      })),
    };
  if (path === "/vault/pin") return { hasPin: true, attemptsLeft: 5, passkeys: [] };
  if (path === "/vault/pin/verify") return { token: "sesion-inventada", expiresAt: now + 900_000 };
  if (path === "/vault")
    return {
      secrets: many(40, (i) => ({
        secretId: `vs_${ulidish(i)}`,
        channelId: channels[1 + (i % 10)].channelId,
        name: `Secreto inventado ${i}`,
        username: `usuario${i}`,
        website: "https://example.test",
        createdBy: ME,
        createdByName: name(0),
        allowedUserIds: [uid(1)],
        createdAt: T0 - i * DAY,
      })),
    };
  if (path === "/music")
    return {
      rooms: many(4, (i) => ({
        roomId: `mr_${i}`,
        name: `Sala ${i}`,
        djId: uid(i + 1),
        djName: name(i + 1),
        createdAt: T0,
        queue: many(8, (k) => ({
          id: `c${k}`,
          videoId: "aaaaaaaaaaa",
          title: `Canción ${k}`,
          addedBy: uid(i + 1),
          addedByName: name(i + 1),
        })),
        trackId: "c0",
        playing: false,
        positionMs: 0,
        at: now,
        listeners: [{ userId: uid(i + 1), name: name(i + 1) }],
      })),
      serverNow: now,
    };
  if (path === "/sales") {
    const own = {
      ownerId: ME,
      ownerName: name(0),
      source: "",
      sourceDate: "",
      createdAt: T0 - 30 * DAY,
      updatedAt: T0,
    };
    const at = (i) => new Date(now + (i - 20) * DAY).toISOString();
    return {
      records: [
        ...many(60, (i) => ({
          ...own,
          id: `acct_${i}`,
          kind: "account",
          name: `Cliente ${i}`,
          domain: "example.test",
          industry: "Salud",
          size: "50",
          country: "Ecuador",
          segment: "",
          status: "prospecto",
          strategic: i % 9 === 0,
          watchers: [],
          notes: TEXTS[5],
          channelId: "",
        })),
        ...many(80, (i) => ({
          ...own,
          id: `opp_${i}`,
          kind: "opportunity",
          accountId: `acct_${i % 60}`,
          name: `Oportunidad ${i}`,
          type: "nueva",
          service: "",
          amount: 1000 * (i + 1),
          currency: "USD",
          stage: "prospeccion",
          forecastCategory: "pipeline",
          closeDate: at(40 + i).slice(0, 10),
          nextStep: "Llamar",
          nextStepDate: at(21 + i).slice(0, 10),
          criteria: "",
          process: "",
          risks: "",
        })),
        ...many(40, (i) => ({
          ...own,
          id: `mt_${i}`,
          kind: "meeting",
          accountId: `acct_${i}`,
          opportunityId: `opp_${i}`,
          title: `Reunión con el cliente ${i}`,
          date: at(i),
          attendees: "",
          goal: "",
          notes: TEXTS[5].repeat(20),
        })),
      ],
      artifacts: [],
      changes: many(100, (i) => ({
        id: `chg_${i}`,
        recordKind: "opportunity",
        recordId: `opp_${i % 80}`,
        accountId: `acct_${i % 60}`,
        label: `Oportunidad ${i % 80}`,
        field: "amount",
        from: "1",
        to: "2",
        by: ME,
        byName: name(0),
        at: now - i * 7_200_000,
      })),
      people: users.map((u) => ({ userId: u.userId, name: u.displayName })),
      projects: [],
    };
  }
  if (path === "/platform-insights/access") return { allowed: true };
  if (path === "/platform-insights")
    return {
      report: {
        generatedAt: now - DAY,
        metrics: {
          from: day(now - 30 * DAY),
          to: day(now),
          days: 30,
          people: {
            total: USERS,
            active: 20,
            guests: 2,
            list: users.map((u, i) => ({
              name: u.displayName,
              role: "member",
              messages: 100 - i,
              activeDays: 20,
              lastActive: day(now),
              openTasks: 3,
              tasksDone: 4,
              hoursLogged: 10,
            })),
          },
          messages: {
            total: 2400,
            previous: 2000,
            inChannels: 1500,
            inDirectMessages: 900,
            replies: 300,
            withFiles: 120,
            voice: 40,
            perDay: many(30, (i) => ({ date: day(now - (29 - i) * DAY), count: 60 + (i % 7) * 9 })),
            perHour: many(24, (i) => (i > 7 && i < 19 ? 180 : 10)),
            perWeekday: [500, 480, 470, 450, 400, 60, 40],
            outsideHours: 200,
          },
          channels: {
            total: 24,
            active: 18,
            list: many(18, (i) => ({
              name: `Proyecto ${i}`,
              type: "public",
              messages: 90 - i,
              people: 8,
              lastMessage: day(now),
              hasExternals: false,
            })),
            quiet: ["Proyecto 20", "Proyecto 21"],
          },
          tasks: {
            boards: 12,
            open: 90,
            byStatus: { TODO: 50, IN_PROGRESS: 40, DONE: 60 },
            created: 70,
            done: 60,
            unassigned: 5,
            stale: 8,
            medianDaysToDone: 3,
          },
          calls: { withNotes: 30, minutes: 900 },
          time: { hours: 300, cost: null, byChannel: [] },
        },
        analysis: {
          summary: TEXTS[5],
          wins: ["Va bien", "Se responde pronto"],
          risks: ["Hay tareas sin tocar"],
          recommendations: many(4, (i) => ({
            title: `Mejora ${i}`,
            why: TEXTS[5],
            how: TEXTS[5],
            impact: "alto",
          })),
          questions: ["¿Falta algo?"],
        },
      },
    };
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

/** Los ficheros de `dist`, por su URL: solo se sirve lo que está en esta lista. */
const filesOf = (dist) =>
  new Map(
    readdirSync(dist, { recursive: true, withFileTypes: true })
      .filter((f) => f.isFile())
      .map((f) => join(f.parentPath, f.name))
      .map((file) => [`/${relative(dist, file).replaceAll("\\", "/")}`, file]),
  );

export function start(dist, port, stats = { requests: [] }) {
  const cache = new Map();
  let files = filesOf(dist);
  const load = (path) => {
    if (cache.has(path)) return cache.get(path);
    let body = readFileSync(files.get(path));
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
      etag: `"${createHash("sha256").update(body).digest("hex")}"`,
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
        etag: `"${createHash("sha256").update(config).digest("hex")}"`,
      });
    } else if (!files.has(path)) file = "/index.html";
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
  /** De quién es cada socket, por el `sub` de su token: las llamadas van de una persona a otra. */
  const whoIs = (req) => {
    try {
      const token = new URL(req.url, "http://x").searchParams.get("token") ?? "";
      return JSON.parse(Buffer.from(token.split(".")[1], "base64url").toString()).sub;
    } catch {
      return ME;
    }
  };
  server.on("upgrade", async (req, socket, head) => {
    await wait(NET.wsConnect);
    if (socket.destroyed) return;
    wss.handleUpgrade(req, socket, head, (ws) => {
      ws.userId = whoIs(req);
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
        else if (m.action === "call" && m.to) {
          // Como backend/src/handlers/call.ts: la señal, con quién la manda, a la otra persona.
          const { signal, to, candidates, ...rest } = m;
          const event = { ...rest, action: undefined, from: ws.userId };
          const events =
            signal === "ice_candidates"
              ? candidates.map((candidate) => ({ ...event, type: "call.ice_candidate", candidate }))
              : [{ ...event, type: `call.${signal}` }];
          for (const s of sockets)
            if (s.userId === to && s.readyState === 1)
              for (const e of events) s.send(JSON.stringify(e));
        } else if (m.action === "message")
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
            files = filesOf(d);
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
