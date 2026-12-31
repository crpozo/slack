# BLUEPRINT — MindfulTech internal Slack (MVP v0.1.0)

**Date:** 2026-10-08 · **MVP delivery:** 2026-10-09 · **Repo:** https://github.com/crpozo/slack.git
**How to use this document:** each "Phase" in section 4 is a self-contained prompt for Claude Opus 5.5. Give them to it in order, one at a time, and ask it not to move on to the next one until the current one builds and passes its tests.

---

## 0. Scope decisions to make it by tomorrow

The requirements document describes the full product. In 24 hours we only fit what makes the app *usable between two people*; everything else is explicitly out and scheduled for v0.2.

| In the MVP (tomorrow) | Deferred to v0.2+ |
|---|---|
| Cognito login (email + password), persistent session | Threads |
| Public channels: `#general` by default, create, list | Rename / archive channels |
| 1:1 DMs (a channel with `type=dm`) | Reactions |
| Real-time messages over WebSocket (< 1 s) | Editing and deleting messages |
| Basic formatting (bold, italic, code, links) via lightweight markdown | Text search |
| Backward-paginated history (infinite scroll) | Online/offline presence |
| Attachments: upload via presigned URL (PUT), inline image preview, download (signed GET), 25 MB limit | "Typing…" (create the `typing` route but no UI) |
| Per-channel unread badge (computed on the client, `lastReadTs` in localStorage) | System notifications, `@` mentions |
| Reconnection with backoff | WebRTC calls + TURN |
| Production deploy at `slack.mindfultech.ec` / `ws.mindfultech.ec` | Tauri desktop app (optional Phase 5 if there is time left) |
| Handler unit tests + CI on PRs | Integration tests against the dev stack, Playwright E2E |
| AWS Budgets, tags, log retention | AI agent with Bedrock |

**Golden rule:** nothing gets built that is not in the left column. If Opus proposes something from the right column, it is rejected.

---

## 1. Architecture Overview

The diagram is followed exactly: 7 components, fully serverless, region `us-east-1`.

```
Clients (browser / Tauri)
   │ https                     │ login (SRP)              │ wss?token=<idToken>
   ▼                           ▼                          ▼
S3 + CloudFront          Cognito User Pool         API Gateway WebSocket
(static SPA)             (2 users, no              ws.mindfultech.ec
slack.mindfultech.ec      self-signup)                    │ invokes
                                                          ▼
                                                   Lambda (Node 20, ARM, 256 MB)
                                                   authorizer · connect · disconnect
                                                   message · history · presign · channel
                                                     │ reads/writes         │ signs URLs
                                                     ▼                      ▼
                                                 DynamoDB              S3 attachments
                                                 messages              (private, presigned
                                                 connections (TTL)      PUT/GET)
                                                 channels
```

### Session flow

1. The browser loads the SPA from CloudFront (private bucket with OAC).
2. Login against Cognito with `aws-amplify/auth`. Amplify stores the tokens in localStorage and refreshes them on its own → persistent session.
3. The client opens **a single** WebSocket to `wss://ws.mindfultech.ec?token=<idToken>`.
4. `$connect` goes through the **Lambda REQUEST authorizer**, which validates the JWT with `aws-jwt-verify` and returns `userId`/`email` in the context. No valid JWT → 401, the connection is never opened.
5. `connect` stores `{connectionId, userId, ttl}` in `connections`.
6. Every client message is a JSON `{ "action": "...", ... }`. API Gateway routes on `$request.body.action` to the matching Lambda.
7. `message` writes to `messages` and fans out with `@connections` (PostToConnection) to every live connection. If a connection returns 410 Gone, it is deleted from `connections`.
8. `history` queries `messages` by `channelId` with `ScanIndexForward=false`, `Limit=50` and `ExclusiveStartKey` to paginate backwards.
9. `presign` generates an S3 PUT (upload) or GET (download) URL that expires in 5 min. The client uploads/downloads directly to/from S3; Lambda never touches the binary.
10. `$disconnect` deletes the row from `connections` (with a 2 h TTL as a safety net).

### Data model (DynamoDB on-demand, no GSIs, no streams, no PITR)

| Table | PK | SK | Attributes |
|---|---|---|---|
| `slack-messages` | `channelId` (S) | `sk` (S) = `${epochMs}#${ulid}` | `messageId`, `userId`, `userEmail`, `text`, `attachments[]` (`{key, name, size, contentType}`), `createdAt` |
| `slack-connections` | `connectionId` (S) | — | `userId`, `userEmail`, `connectedAt`, `ttl` (N, epoch s, +2 h) |
| `slack-channels` | `channelId` (S) | — | `name`, `type` (`public` \| `dm`), `createdBy`, `createdAt`, `archived` (bool) |

- `channelId` of a public channel: `ch_<ulid>`; `#general` has the fixed id `ch_general` (seeded on deploy).
- `channelId` of a DM: `dm_<userIdA>_<userIdB>` with the ids sorted alphabetically → always the same id for the pair.
- Attachments in S3: key `attachments/<channelId>/<ulid>-<sanitizedName>`. Bucket with a lifecycle rule to Glacier IR at 90 days and CORS for PUT from the SPA origin.

### WebSocket protocol (shared contract in `packages/shared`)

**Client → server** (`action` is the route key):

| action | payload | response |
|---|---|---|
| `message` | `{ channelId, text, attachments?, clientId }` | broadcast `message.new` to everyone (sender included) |
| `history` | `{ channelId, cursor? }` | `history.page { channelId, items[], nextCursor }` to the sender only |
| `channel` | `{ op: "list" }` \| `{ op: "create", name }` \| `{ op: "dm", withUserId }` | `channel.list { channels[] }` broadcast after create/dm |
| `presign` | `{ op: "put", channelId, name, contentType, size }` \| `{ op: "get", key }` | `presign.result { url, key, requestId }` to the sender only |
| `typing` | `{ channelId }` | (route created, no-op handler in the MVP) |

**Server → client:** `{ "type": "message.new" | "history.page" | "channel.list" | "presign.result" | "error", ...payload }`.

Every payload is validated with **zod** in the handler; invalid payload → `{type:"error", code:"BAD_REQUEST"}` to the sender.

### Cost constraints the stack must meet from the very first `cdk deploy`

- Lambda: `architecture: ARM_64`, `memorySize: 256`, `runtime: NODEJS_20_X`, esbuild bundling (`NodejsFunction`), no VPC, no provisioned concurrency.
- CloudWatch: `logRetention: 7 days`, INFO level (never DEBUG in prod).
- CloudFront: `PriceClass.PRICE_CLASS_100`, compression, 1-year cache for hashed assets, `index.html` uncached.
- DynamoDB: `BillingMode.PAY_PER_REQUEST`, TTL on `connections`, no PITR.
- Cognito: standard user pool, `selfSignUpEnabled: false`, no advanced security.
- `Tags.of(app).add("project", "slack")` across the whole CDK app.
- `aws_budgets.CfnBudget` of USD 5 with alerts at 80 % and 100 % to carlos@mindfultech.ec.
- Secrets/config in standard SSM Parameter Store (if ever needed); nothing in Secrets Manager.
- Two stacks from the same code: `SlackDev` (destroyed at the end of each session) and `SlackProd` (the only permanent one).

---

## 2. Project Structure (Scaffolding)

Monorepo with **pnpm workspaces**. A single `pnpm install`, a single `pnpm deploy:prod`.

```
slack/
├── .github/
│   └── workflows/
│       ├── ci.yml                 # lint + typecheck + unit tests on every PR
│       └── deploy.yml             # merge to main → cdk deploy SlackProd + S3 sync + CloudFront invalidation
├── apps/
│   ├── web/                       # React 18 + Vite + TypeScript + Tailwind (SPA, no SSR)
│   │   ├── index.html
│   │   ├── vite.config.ts
│   │   ├── .env.example           # VITE_WS_URL, VITE_COGNITO_USER_POOL_ID, VITE_COGNITO_CLIENT_ID
│   │   └── src/
│   │       ├── main.tsx
│   │       ├── App.tsx            # router: /login | /app/:channelId
│   │       ├── lib/
│   │       │   ├── auth.ts        # aws-amplify/auth wrapper: signIn, getToken, signOut
│   │       │   ├── ws.ts          # WebSocket client: connection, backoff, send(action), on(type)
│   │       │   ├── upload.ts      # presign → PUT to S3 → returns attachment
│   │       │   └── markdown.ts    # bold/italic/code/links (regex, no heavy lib)
│   │       ├── store/
│   │       │   └── index.ts       # zustand: user, channels, messagesByChannel, cursors, unread, activeChannel
│   │       ├── components/
│   │       │   ├── LoginPage.tsx
│   │       │   ├── Sidebar.tsx    # channel list + DMs + unread badge + create channel
│   │       │   ├── ChannelView.tsx# header + MessageList + Composer
│   │       │   ├── MessageList.tsx# upward infinite scroll, IntersectionObserver
│   │       │   ├── MessageItem.tsx# initial avatar, name, time, rendered text, attachments
│   │       │   ├── Composer.tsx   # textarea, Enter sends, Shift+Enter newline, drag&drop + paste
│   │       │   └── Attachment.tsx # inline img (signed GET) or download chip
│   │       └── styles.css
│   └── desktop/                   # (Phase 5, optional) Tauri app that loads https://slack.mindfultech.ec
├── packages/
│   └── shared/                    # protocol types + zod schemas, used by web and backend
│       └── src/
│           ├── protocol.ts        # ClientAction (zod), ServerEvent (types), constants
│           └── ids.ts             # dmChannelId(a,b), isDm(), GENERAL_CHANNEL_ID
├── backend/
│   ├── src/
│   │   ├── handlers/
│   │   │   ├── authorizer.ts      # REQUEST authorizer: validates ?token= with aws-jwt-verify
│   │   │   ├── connect.ts
│   │   │   ├── disconnect.ts
│   │   │   ├── message.ts
│   │   │   ├── history.ts
│   │   │   ├── channel.ts
│   │   │   ├── presign.ts
│   │   │   └── typing.ts          # no-op that returns 200
│   │   └── lib/
│   │       ├── ddb.ts             # DocumentClient + table names from env
│   │       ├── broadcast.ts       # postToAll(event) with 410 Gone cleanup
│   │       ├── s3.ts              # presign put/get
│   │       ├── response.ts        # ok(), badRequest(), reply(connectionId, event)
│   │       └── logger.ts          # JSON console, level from env LOG_LEVEL
│   ├── test/                      # Vitest + aws-sdk-client-mock
│   │   ├── message.test.ts
│   │   ├── history.test.ts
│   │   ├── channel.test.ts
│   │   ├── presign.test.ts
│   │   ├── connect.test.ts
│   │   └── authorizer.test.ts
│   └── vitest.config.ts
├── infra/                         # AWS CDK v2 (TypeScript)
│   ├── bin/slack.ts               # instantiates SlackStack with stage = dev | prod
│   ├── lib/
│   │   ├── slack-stack.ts         # wires up the constructs
│   │   ├── auth.ts                # Cognito User Pool + client
│   │   ├── data.ts                # 3 DynamoDB tables
│   │   ├── storage.ts             # attachments bucket (CORS, lifecycle) + web bucket
│   │   ├── api.ts                 # WebSocketApi + routes + Lambdas + authorizer + custom domain
│   │   ├── web.ts                 # CloudFront + OAC + BucketDeployment + custom domain
│   │   └── cost.ts                # USD 5 budget, tags
│   ├── cdk.json
│   └── scripts/seed-general.ts    # creates ch_general if missing (runs post-deploy)
├── docs/
│   └── requerimientos.md          # the original document
├── BLUEPRINT.md                   # this file
├── README.md                      # git clone + README = project up and running
├── package.json                   # root scripts: dev, test, lint, deploy:dev, deploy:prod, destroy:dev
├── pnpm-workspace.yaml
├── tsconfig.base.json
└── .gitignore
```

**Root scripts (package.json):**

```json
{
  "scripts": {
    "dev": "pnpm --filter web dev",
    "build": "pnpm -r build",
    "test": "pnpm --filter backend test",
    "lint": "pnpm -r lint && pnpm -r typecheck",
    "deploy:dev": "pnpm --filter infra cdk deploy SlackDev --require-approval never",
    "deploy:prod": "pnpm --filter infra cdk deploy SlackProd --require-approval never",
    "destroy:dev": "pnpm --filter infra cdk destroy SlackDev --force"
  }
}
```

---

## 3. Branching strategy (simplified trunk-based)

> **Change (Oct 8):** `develop` is removed. All `feature/*` branches start from `main` and merge straight back into `main` via PR. There are no `release/*` or `hotfix/*` branches: a version is a tag on `main`.

### Branches

| Branch | Role | Protection |
|---|---|---|
| `main` | The only permanent branch. Must always build and pass tests. Receives every PR. | Protected: PR required, green CI, 1 approval (Carlos or Rene) |
| `feature/<phase>-<name>` | One branch per Phase of the plan (section 4). Starts from `main`, dies once merged. | — |
| `fix/<issue>` | A bug found during testing. Starts from `main`, goes back to `main` via PR. | — |

### Commit timeline

```
TODAY (Oct 8)
  main ──●  "chore: initial commit"
         ├── feature/f1-scaffold-infra   ──PR──►  main   ← Phase 1
         ├── feature/f2-backend-handlers ──PR──►  main   ← Phase 2
         └── feature/f3-web-client       ──PR──►  main   ← Phase 3

TOMORROW (Oct 9)
  main ──● feature/f4-prod-deploy ──PR──► main  →  tag v0.1.0
                                                  └── GitHub Actions deploy.yml → SlackProd
```

### Working rules

1. **Conventional commits**: `feat:`, `fix:`, `chore:`, `test:`, `docs:`, `infra:`. One commit per logical unit; Opus must commit when it finishes each sub-step of a Phase.
2. **Squash merge** of `feature/*` and `fix/*` → `main` (clean history, one commit per PR).
3. **CI (`ci.yml`) runs on every PR to `main`**: `pnpm lint` + `pnpm test`. Nothing is merged while red.
4. **Deploy (`deploy.yml`) runs on push to `main`**: web build → `cdk deploy SlackProd` → `aws s3 sync` → CloudFront invalidation. Credentials via OIDC (an IAM role GitHub Actions can assume), never access keys in secrets. Since every merged PR goes to production, it is tested on `SlackDev` before being approved.
5. **Dev stack**: every work session ends with `pnpm destroy:dev`. It is on the PR checklist.
6. Carlos and Rene work on different features at the same time (e.g. Rene on F2 backend, Carlos on F3 web) and stay in sync through the `packages/shared` contract (F1 locks it down first). Before opening the PR, each of them pulls the changes from `main` into their branch.
7. Every bug found during manual testing → GitHub issue → `fix/<issue>` branch from `main`.
8. **Versions**: `git tag v0.1.0 && git push origin v0.1.0` on the `main` commit being released.

### Getting-started commands

```bash
git clone https://github.com/crpozo/slack.git && cd slack
# on GitHub: Settings → Branches → protect main (require PR + status checks)
git checkout main && git pull
git checkout -b feature/<phase>-<name>
```

---

## 4. Action Plan for Opus 5.5 — Code Phases

Each phase is a prompt. Paste it as is, preceded by: *"Read BLUEPRINT.md at the repo root. You are on the `feature/<...>` branch. Implement exactly Phase N. Do not implement anything from later phases or from the 'Deferred to v0.2+' column. When you finish, run the acceptance criteria and make conventional commits."*

Estimated times assuming Opus writes the code and you supervise: F1 2 h · F2 3 h · F3 5 h · F4 2 h · F5 2 h (optional). Total ≈ 12–14 h of actual work.

---

### PHASE 1 — Monorepo scaffold + shared contract + deployable CDK infrastructure

**Branch:** `feature/f1-scaffold-infra` · **Deliverable:** `pnpm deploy:dev` brings up the whole empty stack on AWS.

**Instructions for Opus:**

1. Create the monorepo with pnpm workspaces following the tree in section 2 (all folders, even if some files stay as stubs). Strict `tsconfig.base.json`, minimal ESLint + Prettier, Node 20.
2. `packages/shared/src/protocol.ts`: define with **zod** the schemas for each client `action` (`message`, `history`, `channel`, `presign`, `typing`) and the TypeScript types for each server event (`message.new`, `history.page`, `channel.list`, `presign.result`, `error`). Export `Message`, `Channel`, `Attachment`. Limits: `text` max 4000 chars, `size` max 25 MB, channel `name` `^[a-z0-9-]{1,32}$`.
3. `packages/shared/src/ids.ts`: `GENERAL_CHANNEL_ID = "ch_general"`, `dmChannelId(a, b)` (sorts alphabetically), `isDmChannel(id)`, `newMessageSk()` → `${Date.now()}#${ulid()}`.
4. `infra/` with CDK v2 TypeScript. A single `SlackStack` parameterized by `stage` (`dev` | `prod`). Constructs:
   - **auth.ts**: `UserPool` with `selfSignUpEnabled: false`, email sign-in, password policy of at least 8 chars, `UserPoolClient` without a secret, auth flows `USER_SRP_AUTH` and `REFRESH_TOKEN_AUTH`. No advanced security.
   - **data.ts**: tables `slack-${stage}-messages` (PK `channelId` S, SK `sk` S), `slack-${stage}-connections` (PK `connectionId` S, TTL attr `ttl`), `slack-${stage}-channels` (PK `channelId` S). All `PAY_PER_REQUEST`, `RemovalPolicy.DESTROY` in dev and `RETAIN` in prod.
   - **storage.ts**: private `attachments` bucket, `blockPublicAccess: ALL`, CORS `PUT, GET` from `*` (restricted to the domain in F4), lifecycle → `GLACIER_INSTANT_RETRIEVAL` after 90 days. Private `web` bucket for the SPA.
   - **api.ts**: `WebSocketApi` with `routeSelectionExpression: "$request.body.action"`. One `NodejsFunction` per handler in `backend/src/handlers/*.ts` (ARM_64, 256 MB, NODEJS_20_X, `logRetention: ONE_WEEK`, env with table names, bucket and `WS_ENDPOINT`). REQUEST-type `WebSocketLambdaAuthorizer` on `$connect` with `identitySource: ["route.request.querystring.token"]`. Routes: `$connect`, `$disconnect`, `message`, `history`, `channel`, `presign`, `typing`. `prod` stage with auto-deploy. Permissions: `grantManageConnections` to message/channel; table read/write as needed; bucket `grantPut`/`grantRead` to presign.
   - **web.ts**: `Distribution` with an S3 origin via **OAC**, `PriceClass.PRICE_CLASS_100`, `defaultRootObject: index.html`, 403/404 errors → `/index.html` 200 (SPA routing), compression on. `BucketDeployment` that uploads `apps/web/dist` with a 1-year `cacheControl` for `/assets/*` and `no-cache` for `index.html`. (The custom domain and certificate are added in F4.)
   - **cost.ts**: `Tags.of(this).add("project","slack")`; monthly USD 5 `CfnBudget` with notifications to `carlos@mindfultech.ec` at 80 % and 100 % (`prod` only).
   - `CfnOutput` for: `UserPoolId`, `UserPoolClientId`, `WebSocketUrl`, `CloudFrontUrl`, `AttachmentsBucket`.
5. `backend/src/handlers/*.ts`: **stubs** that return `{statusCode: 200}` so the stack builds and deploys. The real logic is F2.
6. `infra/scripts/seed-general.ts`: conditional PutItem of `ch_general` (`name: "general"`, `type: "public"`). The `deploy:dev` / `deploy:prod` scripts run it after the deploy.
7. `.github/workflows/ci.yml`: on PR to `main` → `pnpm install --frozen-lockfile`, `pnpm lint`, `pnpm test`. Node 20, pnpm cache.
8. Initial `README.md`: prerequisites (Node 20, pnpm, AWS CLI with a profile), `pnpm install`, `pnpm deploy:dev`, how to create the two Cognito users from the console (`aws cognito-idp admin-create-user` + `admin-set-user-password --permanent`), how to copy the outputs into `apps/web/.env`.

**F1 acceptance criteria:**
- `pnpm install && pnpm lint` green.
- `pnpm deploy:dev` finishes without errors and prints the 5 outputs.
- `wscat -c "<WebSocketUrl>?token=garbage"` is rejected (401/403) — the authorizer stub must return **Deny** by default.
- The two Cognito users can be created with the commands from the README.
- `pnpm destroy:dev` tears everything down without leaving orphaned resources (check that the buckets have `autoDeleteObjects` in dev).

---

### PHASE 2 — Lambda handlers with real logic + unit tests

**Branch:** `feature/f2-backend-handlers` · **Deliverable:** complete backend tested against mocks; verifiable with `wscat` against the dev stack.

**Instructions for Opus:**

1. **`lib/`** in `backend/src`:
   - `ddb.ts`: singleton `DynamoDBDocumentClient`; table names from `process.env`.
   - `response.ts`: `ok()`, `badRequest()`, `reply(connectionId, event)` (uses `ApiGatewayManagementApiClient` with `endpoint = WS_ENDPOINT`).
   - `broadcast.ts`: `broadcast(event)` → Scan of `connections` (≤ 2 rows, a Scan is fine at this scale), `PostToConnection` in parallel with `Promise.allSettled`; on `GoneException` (410) it deletes the connection.
   - `s3.ts`: `presignPut(key, contentType, size)` and `presignGet(key)` with `@aws-sdk/s3-request-presigner`, `expiresIn: 300`.
   - `logger.ts`: `log.info/warn/error` as JSON; `debug` only if `LOG_LEVEL=debug`.
2. **`authorizer.ts`**: `CognitoJwtVerifier.create({ userPoolId, tokenUse: "id", clientId })` from `aws-jwt-verify`. Reads `event.queryStringParameters.token`. Returns an `Allow` policy with `context: { userId: sub, email }`; any error → `Deny`. Caches the verifier outside the handler.
3. **`connect.ts`**: reads `userId`/`email` from `event.requestContext.authorizer`, PutItem into `connections` with `ttl = now + 2h`.
4. **`disconnect.ts`**: DeleteItem from `connections`.
5. **`message.ts`**: parses `JSON.parse(event.body)` with the zod schema from `shared`; builds a `Message` with `messageId = ulid()`, `sk = newMessageSk()`, `userId`, `userEmail` (from the authorizer context stored in `connections` — do a GetItem of the connection to get `userId`/`email`), `createdAt`; PutItem into `messages`; `broadcast({ type: "message.new", message, clientId })`. If the `channelId` does not exist in `channels` → `CHANNEL_NOT_FOUND` error.
6. **`history.ts`**: Query `channelId = :c`, `ScanIndexForward: false`, `Limit: 50`, `ExclusiveStartKey` decoded from `cursor` (base64 of the LastEvaluatedKey). Replies `history.page { channelId, items (in ascending chronological order), nextCursor }` to the sender only.
7. **`channel.ts`**: `op: "list"` → Scan of `channels` filtering `archived <> true`, includes public channels and the DMs the `userId` takes part in; `op: "create"` → validates a unique name (a GetItem on `ch_<ulid>` does not work for name uniqueness: do a Scan and compare `name`, acceptable with < 50 channels), PutItem, broadcast `channel.list`; `op: "dm"` → conditional PutItem of `dm_<a>_<b>` with `type: "dm"`, `members: [a, b]`, broadcast `channel.list`.
8. **`presign.ts`**: `op: "put"` → validates `size ≤ 25 MB`, sanitizes `name` (only `[a-zA-Z0-9._-]`), key `attachments/${channelId}/${ulid()}-${name}`, replies `presign.result { url, key, requestId }`; `op: "get"` → validates that `key` starts with `attachments/`, replies with a GET URL.
9. **`typing.ts`**: returns 200, no broadcast (enabled in v0.2).
10. **Tests (Vitest + `aws-sdk-client-mock`)** in `backend/test/`: one file per handler. Cover: invalid payload → BAD_REQUEST error; `message` persists and broadcasts; `history` paginates and returns `nextCursor`; `channel.create` rejects a duplicate name; `dm` produces the same id regardless of order; `presign.put` rejects > 25 MB; `authorizer` denies an invalid token (mock `CognitoJwtVerifier`). Goal: every handler with at least one happy path and one error case.
11. Update `infra/lib/api.ts` if any handler needs extra permissions (e.g. `message` needs `GetItem` on `connections` and `channels`).

**F2 acceptance criteria:**
- `pnpm test` green, all handlers covered.
- Against the dev stack, with two terminals running `wscat -c "<url>?token=<real idToken>"`:
  - `{"action":"channel","op":"list"}` returns `#general`.
  - `{"action":"message","channelId":"ch_general","text":"hello","clientId":"x"}` in terminal A shows up as `message.new` in terminal B in < 1 s.
  - `{"action":"history","channelId":"ch_general"}` returns the message.
  - `{"action":"presign","op":"put",...}` returns a URL for which `curl -X PUT --upload-file photo.png "<url>"` responds 200.
- CloudWatch logs in JSON at INFO level, 7-day retention.

> To get a real `idToken` for testing: `aws cognito-idp initiate-auth --auth-flow USER_PASSWORD_AUTH ...` (enable `USER_PASSWORD_AUTH` on the client in dev only) or a `backend/scripts/get-token.ts` script with `amazon-cognito-identity-js`.

---

### PHASE 3 — Web client (React + Vite): login, channels, real-time messages, history, attachments

**Branch:** `feature/f3-web-client` · **Deliverable:** the SPA works in `pnpm dev` against the dev stack and on the dev CloudFront.

**Instructions for Opus:**

1. **Setup**: Vite + React 18 + TypeScript + Tailwind. Dependencies: `aws-amplify` (only `aws-amplify/auth`), `zustand`, `react-router-dom`, `ulid`, `@mindfultech/shared` (workspace). Configure Amplify in `main.tsx` with `VITE_COGNITO_USER_POOL_ID` and `VITE_COGNITO_CLIENT_ID`.
2. **`lib/auth.ts`**: `signIn(email, password)`, `getIdToken()` (uses `fetchAuthSession`, which refreshes on its own), `signOut()`, `getCurrentUser()`. Protected route: no session → `/login`.
3. **`lib/ws.ts`** — `WsClient` class:
   - `connect()`: gets the idToken, opens `new WebSocket(`${VITE_WS_URL}?token=${token}`)`.
   - `send(action, payload)`: `JSON.stringify({ action, ...payload })`; if the socket is not open, it queues and sends on reconnect.
   - `on(type, handler)` for server events.
   - **Reconnection with exponential backoff** (1 s, 2 s, 4 s… max 30 s, with jitter) on `onclose`; never in a tight loop. On reconnect, it requests `channel.list` and the active channel's `history` again.
   - Heartbeat: none (API Gateway closes after 10 min of inactivity / 2 h max; reconnection covers it).
4. **`store/index.ts`** (zustand): `user`, `channels[]`, `activeChannelId`, `messagesByChannel: Record<id, Message[]>`, `cursors: Record<id, string|null>`, `lastReadTs: Record<id, number>` (persisted in localStorage), `unreadCount(id)` = messages with `createdAt > lastReadTs[id]` that are not mine. On receiving `message.new`: if it belongs to the active channel and the window has focus → mark as read; otherwise → increment unread.
5. **Components**:
   - `LoginPage`: email + password, Cognito errors shown in English, redirects to `/app/ch_general`.
   - `Sidebar`: "Channels" and "Direct messages" sections; each item with an unread badge; a "+" button opens a prompt to create a channel (`channel create`); the DM is created with `channel dm` towards the other user (user list: hardcode the two emails in `VITE_USERS` for now — it is a 2-person MVP). Highlights the active channel. Cmd/Ctrl+K: quick palette to jump between channels (filters by name).
   - `ChannelView`: header with `#name` or the DM's email; `MessageList`; `Composer`.
   - `MessageList`: requests `history` on mount; renders in ascending order; `IntersectionObserver` on the first element → if `cursors[id]` is not null, requests the next page and **preserves the scroll position** when prepending. When `message.new` arrives with the scroll at the bottom → auto-scroll; otherwise, shows a "↓ new messages" pill. Groups consecutive messages from the same author within < 5 min.
   - `MessageItem`: avatar = initial of the email, name (local part of the email), time `HH:mm`, text via `markdown.ts`, list of `Attachment`.
   - `Composer`: auto-height `textarea`; Enter sends, Shift+Enter inserts a newline; drag & drop and `onPaste` of images/files → `upload.ts`; shows chips for pending attachments with progress. Sends `message` with `clientId = ulid()` and does an **optimistic insert** (`pending` state), reconciled when the `message.new` with the same `clientId` arrives. (Since Phase 39 sending never waits for uploads: see the outbox.)
   - `Attachment`: if `contentType` starts with `image/` → requests `presign get` and renders an `<img>` (max 320 px tall, click opens it in a new tab); otherwise → chip with name, size and a download button (requests `presign get` on click and opens the URL).
   - `markdown.ts`: `**bold**`, `_italic_`, `` `code` ``, ``` ``` blocks, URLs → `<a target=_blank rel=noopener>`. Escape HTML **before** applying the regexes (never `dangerouslySetInnerHTML` with unescaped text). Emoji: users type them with the OS keyboard; no picker is included.
6. **`lib/upload.ts`**: `uploadFile(file, channelId)` → validates 25 MB on the client → `presign put` → `fetch(url, { method: "PUT", body: file, headers: { "Content-Type": file.type } })` → returns `Attachment { key, name, size, contentType }`.
7. **UI**: Slack-like style (dark sidebar, light message area), but without wasting time on pixel-perfection. Utility-first Tailwind, no component library.
8. **Build**: `pnpm --filter web build` produces `dist/` with hashed assets; `infra` deploys it.

**F3 acceptance criteria:**
- Login with each user; reloading the page keeps the session.
- Two browsers (Carlos / Rene): a message shows up in the other one in < 1 s.
- Scrolling up loads earlier pages without jumps.
- Dragging in a 5 MB image → it uploads and appears inline on both sides; a 20 MB PDF → downloadable chip; a 30 MB file → client-side error before uploading.
- Turning Wi-Fi off for 20 s and back on → reconnects on its own and recovers missed messages (via `history`).
- The unread badge goes up on inactive channels and clears when you open them.
- User without an account → Cognito rejects them, no socket is opened.

---

### PHASE 4 — Production: domains, certificate, deploy pipeline, final README → release v0.1.0

**Branch:** `feature/f4-prod-deploy` → `main` + tag `v0.1.0` · **Deliverable:** `https://slack.mindfultech.ec` working with `wss://ws.mindfultech.ec`.

**Instructions for Opus:**

1. **Certificate**: in `infra/lib/web.ts` and `api.ts`, for `stage === "prod"`, import an ACM certificate by ARN (`CERT_ARN` from CDK context). The certificate is created **by hand** in ACM `us-east-1` for `slack.mindfultech.ec` and `ws.mindfultech.ec` (a single cert with two SANs), DNS validation → Carlos creates the validation CNAMEs in Namecheap. Document the exact step in the README.
2. **CloudFront custom domain**: `domainNames: ["slack.mindfultech.ec"]`, `certificate`. Output `CloudFrontDomain`.
3. **API Gateway custom domain**: `DomainName` for `ws.mindfultech.ec` with the same cert, `ApiMapping` to the stage. Output `WsDomainTarget` (the `regionalDomainName`).
4. **DNS in Namecheap** (manual, Carlos): `slack` CNAME → `<dist>.cloudfront.net`; `ws` CNAME → `<regionalDomainName>`. Document it.
5. **Attachments bucket CORS**: restrict `allowedOrigins` to `https://slack.mindfultech.ec` in prod (and `http://localhost:5173` + the CloudFront domain in dev).
6. **`deploy.yml`**: on push to `main`: OIDC → `aws-actions/configure-aws-credentials` with the `GitHubDeployRole` role (create it in `infra/lib/cost.ts` or in a `ci.ts` construct: trust policy with `token.actions.githubusercontent.com`, condition `repo:crpozo/slack:ref:refs/heads/main`); `pnpm install`; `pnpm build` (web reads `.env.production` with the prod URLs); `pnpm deploy:prod`; the `BucketDeployment` already invalidates CloudFront (`distribution` + `distributionPaths: ["/*"]`).
7. **Minimal hardening**: `message` rejects empty `text` without attachments; `presign get` only if the `key` exists; `authorizer` logs the `sub` at INFO but never the token.
8. **Cost Anomaly Detection**: `CfnAnomalyMonitor` + `CfnAnomalySubscription` (email to Carlos) in `cost.ts`, prod only.
9. **Final README** with the sections: What it is · Architecture (link BLUEPRINT.md) · Prerequisites · First deploy (cert → CNAMEs → `deploy:prod` → create users) · Local development (`deploy:dev`, `.env`, `pnpm dev`, `destroy:dev`) · Git Flow · Tests · Costs and alerts · v0.2 roadmap (the right column of section 0).
10. Bump the version to `0.1.0` in every `package.json`. `CHANGELOG.md` with what is included.

**F4 acceptance criteria (= MVP acceptance criteria):**
- `https://slack.mindfultech.ec` loads with a green padlock; `wss://ws.mindfultech.ec` connects.
- A message reaches the other user in < 1 s from two different computers.
- Reloading shows the full history.
- A 25 MB attachment uploads, displays and downloads; accessing the object URL without a signature → 403.
- Connection without a JWT → rejected. Non-existent user → cannot get in.
- `git clone` + README are enough to bring up a dev stack from scratch.
- USD 5 budget and Anomaly Detection visible in the Billing console; every resource tagged `project=slack`.
- 30-min manual session between Carlos and Rene; failures logged as issues.
- Merge `feature/f4-prod-deploy` → `main`, tag `v0.1.0`, pipeline green.

---

### PHASE 5 — Feature expansion (v0.2.0)

> **Added on Oct 12**, with MVP v0.1.0 in production. It replaces the old "Phase 5 — Tauri", which becomes Phase 6. It moves these v0.2 items into the left column of section 0: **reactions**, **private channels**, **display names**, **dark mode**, **collapsible sidebar**, **emoji picker** and **voice/video calls (WebRTC)**.

**Business requirements**

1. **Voice and video calls**, P2P with WebRTC. The API Gateway WebSocket is used **for signaling only** (SDP offers/answers and ICE candidates): audio and video never go through AWS, so the extra cost is USD 0.
2. **UI/UX:** dark mode (Tailwind), resizable and collapsible sidebar (icons-only mode) and an emoji picker in the composer.
3. **Private channels:** new channels are **private by default**; whoever creates the channel invites specific members. Only members see the channel, its history and its attachments, and only they receive its messages.
4. **Emoji reactions** on individual messages.
5. **Display names:** each person sets a name in Settings, which becomes their main identifier in the UI (instead of the email or the Cognito `sub`).

It is carried out in three sub-phases, each on its own branch with its own PR to `main`:

#### 5.1 — Backend and data model

**Branch:** `feature/f5-1-backend` · **Deliverable:** protocol, handlers, tables and permissions ready and tested; the current UI keeps working the same.

1. **`slack-${stage}-users` table** (PK `userId` S; `email`, `displayName`, `createdAt`, `updatedAt`). A table was chosen over a Cognito attribute because every client reads the directory in real time with a single Scan, and the Lambda does not need Cognito admin permissions.
   - `$connect` upserts the row (email from the token; `displayName` defaults to the local part of the email, without overwriting an existing one). That way anyone who has signed in shows up in the directory, which **replaces `VITE_USERS`** for DMs and invitations.
   - New `user` action: `{ op: "list" }` → `user.list { users[] }` to the sender; `{ op: "update", displayName }` (1–40 characters, no control characters) → saves and broadcasts `user.updated { user }` to everyone.
   - Messages still store `userId`/`userEmail`; the name is resolved on the client from the directory, so a name change also shows up in the history.
2. **Private channels.** `type` becomes `public | private | dm`; `members: string[]` on `private` and `dm`.
   - `channel { op: "create", name, visibility? }`: `visibility` is `private` by default; the creator is a member. Names are unique across public and private channels.
   - `channel { op: "invite", channelId, userIds[] }`: only the channel's creator (`FORBIDDEN` otherwise), only private channels, and only users that exist in `users` (`USER_NOT_FOUND`). Broadcasts `channel.list`, filtered per person.
   - **Backend authorization:** `message`, `history`, `presign` and `react` load the channel and check access (public, or member). Without access, the response is `CHANNEL_NOT_FOUND`, without revealing that it exists. The fan-out of `message.new` and `message.reaction` goes only to members' connections. `channel.list` only includes public channels and those the user is a member of.
   - Existing public channels (including `#general`) stay public; no migration is needed.
3. **Reactions.** `reactions` on `messages` is a map of `emoji → string set of userIds`.
   - New `react { channelId, sk, emoji, op: "add" | "remove" }` action: atomic `ADD`/`DELETE` on the set, idempotent per person. Old messages without `reactions` are initialized on the fly.
   - Broadcasts `message.reaction { channelId, sk, messageId, reactions }` to members. `history.page` and `message.new` include `reactions` as `Record<emoji, userId[]>`.
   - Emoji: 1–16 characters with no spaces or control characters.
4. **New minimal permissions:**
   - `connect`: `UpdateItem` on `users`.
   - `user`: `Scan` and `UpdateItem` on `users`, plus broadcast.
   - `react`: `UpdateItem` on `messages` and `GetItem` on `channels`, plus broadcast.
   - `history` and `presign`: `GetItem` on `channels`.
   - `channel`: `UpdateItem` on `channels` and `BatchGetItem` on `users`.
5. **Tests:** `user` and `react` handlers; invitations (creator, `FORBIDDEN`, `USER_NOT_FOUND`); denied access to private channels in `message`, `history`, `presign` and `react`; fan-out to members only; user upsert in `$connect`; CDK assertions for the `users` table, the new routes and the permissions.

**5.1 acceptance criteria:** `pnpm lint` and `pnpm test` green; `cdk synth` with no replaced resources (only the `users` table, the `user`/`react` Lambdas and their routes are added); with `wscat`, a non-member neither receives a private channel's messages nor can read its history.

#### 5.2 — UI/UX

**Branch:** `feature/f5-2-ui`

1. **Dark mode:** `darkMode: "class"` in Tailwind. Light / Dark / System toggle in Settings, saved in localStorage, with light as the default theme. Dark tokens derived from the MindfulTech design system: surfaces in `ink` tones, light text and `primary`/`sky` as accents with AA contrast.
2. **Sidebar:** width resizable by dragging the edge (200–400 px, persisted) and collapsible to an icons-only mode (avatars/initials with badge). Tooltip with the name on hover. On mobile it is still the current drawer.
3. **Emoji picker** in the composer (inserts at the cursor) and for reacting. It must be a lightweight library loaded on demand (dynamic `import()`) so it does not bloat the initial bundle. It uses the English emojibase dataset (`emojibase-data/en/compact.json`) with the `en` locale, and search works in English.
4. **Reactions:** chips under each message (emoji + count, highlighted if I reacted), click to toggle and "+" for the picker.
5. **Settings:** modal with display name (`user update`) and theme. The whole UI shows `displayName` (email in a tooltip).
6. **Private channels:** when creating one you choose Public/Private (Private by default) and can invite people from the `user.list` directory; the creator sees "Invite" in the channel header. Padlock in the sidebar for private channels. DMs are opened from the directory, without `VITE_USERS`.
7. **Language:** the UI was translated to English ("Create channel", "Invite", "Typing…", etc.), with light as the default theme.

**5.2 acceptance criteria:** persistent theme with no flash on load; collapsed sidebar and width survive a reload; real-time reactions in both browsers; a private channel does not show up for a non-invited user until they are invited; the display name changes live in the other session.

#### 5.3 — WebRTC calls (P2P)

**Branch:** `feature/f5-3-webrtc`

1. **Signaling:** new `call { callId, channelId, to, signal: "offer" | "answer" | "ice_candidate" | "end" | "decline", … }` action (route `call`).
   - The Lambda only relays `call.offer | call.answer | call.ice_candidate | call.end | call.decline { callId, channelId, from, … }` to the `to` user's connections, and only between the two members of the DM named by `channelId` (checked from the DM id itself, no table read); it stores nothing. `answer`/`decline`/`end` also reach the sender's other tabs so they stop ringing. An offer that reaches nobody is answered with `call.end { reason: "unavailable" }`.
   - Limits: SDP of at most 20,000 characters (API Gateway frames cap at 32 KB), ICE candidates of at most 2 KB, all validated with zod.
2. **Media:** `RTCPeerConnection` with a free public STUN server (`stun:stun.l.google.com:19302`) and **no TURN**, because TURN would cost money. Documented limitation: behind symmetric NATs or on corporate networks the call may fail to connect. If needed, a self-hosted TURN will be evaluated in a v0.3. Both sides always negotiate one audio and one video transceiver, so turning the camera on in a voice call and screen sharing (`getDisplayMedia`) are `replaceTrack`s without renegotiation; a negotiated data channel carries mic/camera/screen state.
3. **UI:** voice and video call buttons in a DM's header; incoming-call card (accept/decline) with a synthesized ringtone; call view with remote video (large) and local preview (PIP), mute, camera on/off, screen share and hang up. 1:1 calls only; a second caller gets "busy".
4. **Devices:** Settings → Audio & Video lists microphones and cameras (`enumerateDevices`); the choice is saved in localStorage and requested as `deviceId: { exact }`, falling back to the default device if it was unplugged.
5. **Permissions:** only `ManageConnections` and `GetItem`/`Scan`/`DeleteItem` on `connections` for the `call` Lambda.

**5.3 acceptance criteria:** voice and video call between two browsers on different home networks; hanging up on one side closes the other; the AWS cost does not change (only signaling WebSocket messages).

#### 5.4 — Call polish

**Branch:** `feature/f5-4-call-polish`

1. **Call summary in the chat:** when a call that connected ends, one message is posted to the DM through the normal `message` action (so it is stored in history): `📞 Call ended • 05:23` or `📹 Video call ended • 12:45` (`h:mm:ss` from one hour on). Only the caller posts it, whoever hangs up or if the connection drops, so it never appears twice; declined, missed or cancelled calls post nothing.
2. **In-call device selection:** a chevron next to the mic and camera buttons lists the inputs (`enumerateDevices`, refreshed on `devicechange`). Picking one captures that exact device and swaps it in with `RTCRtpSender.replaceTrack()`, with no renegotiation; mute is kept, a shared screen stays on the wire until sharing stops, and the choice becomes the saved preference. With the camera off the choice is only saved.

3. **Camera preview in Settings:** below the Camera picker, a 16:9 mirrored, muted preview of the selected camera. Privacy: the camera is opened only while the preview is visible (IntersectionObserver + page visibility) and every track is stopped on close, scroll-away, tab hidden or camera change (a stream that resolves late is stopped on arrival). It starts by itself only with camera permission already granted; otherwise a "Show camera preview" button asks first.

**5.4 acceptance criteria:** one summary message in both chats whichever side hangs up; switching camera and microphone mid-call keeps the call up with no new offer signaled.

#### 5.5 — UX feedback

**Branch:** `feature/f5-5-ux-feedback`

1. **Heartbeat:** API Gateway drops WebSockets idle for 10 minutes. The client sends `{ "action": "ping" }` every 3 minutes while the socket is open (nothing while reconnecting); `ping` is its own route to a no-op Lambda (200, no reply, no table access, no permissions).
2. **New DM from the sidebar:** a `+` next to "Direct messages" opens a single-select people picker over the directory (`user.list`); picking someone opens the DM immediately.
3. **Discord-style call layout:** the call renders as an in-flow panel at the top of the DM's chat column (≈48 vh, capped), never a full-screen overlay: the sidebar and the composer stay usable. In other channels a slim "In a call with…" bar offers *Return to call* and *Hang up*; the peer's audio element is mounted globally so it keeps playing while browsing. Accepting a call navigates to its DM. The ringing card stays a fixed notification.
4. **Dual-track screen share:** three transceivers are negotiated in a fixed order, audio, camera, screen; the screen has its own `RTCRtpSender`, so sharing is `replaceTrack` on it and the camera is never replaced. Incoming tracks are told apart by m-line position (the `track` event fires inside `setRemoteDescription`, before the callee has mapped its senders). While a screen is shared it takes the stage and both cameras move to a strip on the right (a row below, on narrow screens). If both share, the remote screen takes the stage and yours becomes a tile. An older peer without the third transceiver gets "Screen sharing isn't available in this call."

**5.5 acceptance criteria:** a connection left idle for more than 10 minutes stays open; the `+` DM picker opens a DM with anyone in the directory; during a call the sidebar is clickable and a message can be sent from the composer; while sharing, both cameras are visible on both sides and no new offer is signaled.

#### 5.6 — Notification sounds

**Branch:** `feature/f5-6-sounds`

1. **Synthesis, zero cost:** all sounds are generated with the Web Audio API (oscillators + gain envelopes) in `apps/web/src/lib/sounds.ts`; no audio files, nothing in S3. One shared `AudioContext`, created lazily.
2. **Call rings:** the caller hears a soft 440/480 Hz ring every 3 s from the moment the offer is sent until the answer arrives; the callee hears an 880/660 Hz chime every 3 s while the incoming card is visible. Both stop at once on answer, decline, cancel, timeout (45 s / 50 s) or hang-up: every exit goes through `finish()` → `stopRinging()`.
3. **Message pop:** two short triangle notes on `message.new` when the message is from someone else and the user is not viewing that channel with the tab visible and focused (the same `isFocused` rule that marks messages as read).
4. **Autoplay policy:** every start goes through `unlock()` (`AudioContext.resume()` in a try/catch); a blocked context stays silent and the UI still shows the notification. `installAudioUnlock()` resumes the context on the first `pointerdown`/`keydown`, so rings and pops triggered later by network events can play. Each ring cycle re-checks the context, so nothing is queued on a suspended context (queued tones would all burst out on resume).
5. **Settings → Notifications:** a "Play notification sounds" switch (default on, `localStorage` key `slack.sounds`); turning it off stops a ring in progress and silences everything.

**5.6 acceptance criteria:** both ends ring from offer to answer and fall silent together; a message in another conversation pops and one in the open conversation does not; with sounds off nothing plays; a page the user has never interacted with shows the call card without errors.

**Phase 5 wrap-up:** `CHANGELOG.md` and versions bumped to `0.2.0`, README updated and tag `v0.2.0`.

---

### PHASE 6 — Task Manager (boards with members)

**Branch:** `feature/f6-task-manager`

1. **Data (two tables, on-demand):** `boards` with PK `boardId` + SK `sk`: the board row (`sk = "BOARD"`: `name`, `ownerId`, `members` as a string set that includes the owner, `createdAt`) is the single source of truth for access; one membership row per member (`sk = "MEMBER#<userId>"`, `userId`) feeds the `byUser` GSI so listing someone's boards is a query. `tasks` with PK `taskId` and the `byBoard` GSI (`boardId` → `createdAt`); fields `title`, `description`, `status` (`TODO | IN_PROGRESS | DONE`), `createdBy`, `createdAt`, `updatedAt`. Ids are `b_<ulid>` / `t_<ulid>`.
2. **API (API Gateway v2 HTTP API + JWT authorizer):** `GET /boards`, `POST /boards`, `POST /boards/{id}/members`, `GET /boards/{id}/tasks`, `POST /boards/{id}/tasks`, `PUT /tasks/{taskId}`, `DELETE /tasks/{taskId}`. The authorizer validates the Cognito id token (issuer = the user pool, audience = the web client), so no authorizer Lambda runs; one `tasks` Lambda serves every route and reads the caller from the JWT `sub`. CORS is limited to the app origins (CloudFront, custom domain, localhost). Bodies are validated with zod schemas in `packages/shared/src/tasks.ts`.
3. **Security:** every handler loads the board row and checks `ownerId === caller || members ∋ caller` before anything else; a board or task the caller may not see answers **404** (never 403, so nothing leaks). Adding members is owner-only (403 otherwise) and invitees must exist in the `users` directory. Creating a board and adding members write the board row and the membership rows in one `TransactWriteItems`. IAM: `GetItem/PutItem/UpdateItem/BatchGetItem/Query` on `boards`, `GetItem/PutItem/UpdateItem/DeleteItem/Query` on `tasks`, `BatchGetItem` on `users`, nothing else.
4. **Deploy:** `TasksApi` construct in `infra/lib/tasks-api.ts`, wired in `slack-stack.ts`; the URL is written to `config.json` (`tasksUrl`) and output as `TasksApiUrl`; `VITE_TASKS_URL` for `pnpm dev`.
5. **Frontend:** `APPS → Task Manager` in the sidebar; `/app/tasks[/:boardId]` renders `TaskManager` in place of the chat column (sidebar, settings, calls bar keep working). Board navigation on the left ("My boards" / "Shared with me"; a dropdown on phones), **Share board** (owner only) reusing the people picker, and a Kanban board with HTML5 drag and drop plus a "Move to…" menu for keyboard and touch. A zustand store (`store/tasks.ts`) applies every change optimistically and rolls it back with the server's message on failure.

#### 6.1 — Task details and real-time boards

**Branch:** `feature/f6-1-task-polish`

1. **Fields:** tasks gain `assigneeId` (a board member or `null`), `project` (≤ 40 chars, a free-text tag), `notes` (≤ 5000) and `attachments` (≤ 10 `{ key, name, size, contentType }`, the chat `Attachment` shape). Rows stored before these fields read back with defaults; no migration. `POST`/`PUT` validate that the assignee is on the board and that every attachment key starts with `attachments/<thisBoardId>/`.
2. **Attachments reuse the chat presign flow:** the `presign` WebSocket action now accepts a board id in `channelId`; `attachments/<boardId>/…` keys are gated by board membership for both PUT and GET, so download URLs (5-minute presigned GETs, fetched when a file is opened) never leak to non-members. The presign Lambda gains `GetItem` on `boards`.
3. **Real-time pushes without new infrastructure:** after each successful write the `tasks` Lambda scans the chat `connections` table, keeps the connections of the board's members, and posts `board.task_created | board.task_updated | board.task_deleted | board.updated` with `PostToConnection` (same `deliver()` as chat broadcasts, including 410 cleanup). The write completes before the push and the push never fails the request (logged instead). The Lambda gains `CONNECTIONS_TABLE`, `WS_ENDPOINT`, `Scan`/`DeleteItem` on `connections` and `execute-api:ManageConnections`.
4. **Client:** the chat controller forwards `board.*` events to the tasks store, which applies them idempotently (replace by id, append in creation order, drop on delete; `board.updated` adds/updates/removes the board for the current user). The actor's own echo and its HTTP response converge on one card. The Task Details modal (click a card) saves each field on blur/Enter (notes on blur), shows other members' edits live, offers status pills, an assignee dropdown of board members, a project input with the board's existing projects as suggestions, and attachments with drag-and-drop or file-picker upload, download and removal; it closes itself if the task is deleted elsewhere. Cards show the project tag (colour hashed from the name), the assignee's avatar and a paperclip with the attachment count.

5. **Rename:** `PUT /boards/{id} { name }` (owner only, 403 otherwise, 404 for non-members) with a conditional update on `ownerId`; pushed as `board.updated`. In the UI the owner clicks the board title to edit it in place (Enter/blur save, Escape cancels, optimistic with rollback).

**6.1 acceptance criteria:** a change by one member appears on another's open board within a second without a reload; a non-member cannot obtain a download URL for a board file; foreign attachment keys and non-member assignees are refused with 400; each detail field saves with its own `PUT`.

**Phase 6 acceptance criteria:** a non-member gets 404 from every board/task route and sees nothing in the UI; a member sees the board under "Shared with me" and can add/move/delete tasks but not share; dragging a card sends exactly one `PUT {status}` and survives a reload; a refused change is undone on screen.

### Phase 7 — Presence, deletion and Phase 6 cleanup

**Branch:** `feature/f7-presence-and-cleanup`

1. **Task Manager fixes:** the Kanban board is a 3-column grid spanning the whole chat area; the new-task title no longer re-focuses itself on every keystroke (which sent the first letters typed in the description, e.g. "te", into the title); Task Details is a `max-w-2xl` modal with a 14 rem Notes area and a blurred backdrop.
2. **Presence:** `$connect` sends `user.connected { userId }` to every other live connection (the new one can't receive until `$connect` returns); `$disconnect` deletes its row, does a *consistent* Scan of `connections` and sends `user.disconnected { userId }` only if that user has no other tab or device left. `user.list` carries an `online: string[]` snapshot. The sidebar's direct messages and the DM header show a green dot (online) or a hollow gray ring (offline). Both Lambdas gain `Scan`/`DeleteItem` on `connections` and `execute-api:ManageConnections`.
3. **Delete channels and DMs:** `{"action":"channel","op":"delete","channelId":…}` — a channel's creator (never `#general`) or either member of a DM. Messages are deleted first (Query + BatchWrite in 25s, retrying unprocessed items), then the row, then `channel.deleted { channelId, by }` goes to everyone who could see it. Clients drop it from the sidebar and whoever is viewing it is sent to `#general`. Attachments stay in S3 (lifecycle rules apply). The channel Lambda gains `DeleteItem` on `channels` and `Query`/`BatchWriteItem` on `messages`.
4. **Readable channel names:** `channel.create` takes the name as typed (1–40 chars, at least one letter or number) and stores it in `name`; uniqueness is checked on a derived `slug` (`slugifyChannelName`, in `packages/shared`), also stored. Rows from before keep working: their slug is derived from their (already slug-shaped) name.

**Phase 7 acceptance criteria:** closing one of two tabs keeps the user online for others, closing the last one turns their dot gray within a second; a deleted channel disappears from every member's sidebar without a reload and its viewers land on `#general`; "Web Design" shows as "Web Design" and "web design" is refused as a duplicate.

### Phase 8 — Web Push, mobile, legacy cleanup and board deletion

**Branch:** `feature/f8-mobile-and-push`

1. **VAPID keys at $0:** one SecureString parameter per stage, `/slack/<stage>/vapid` = `{ publicKey, privateKey, subject }`, created once with `pnpm --filter infra vapid <stage> [--subject mailto:…] [--rotate]` (Parameter Store standard tier, AWS-managed `aws/ssm` key; Secrets Manager would cost $0.40/month). CloudFormation can't create SecureStrings, and on purpose the stack doesn't reference the value at all: Lambdas get only `VAPID_PARAMETER` (the name) plus `ssm:GetParameter` on that one ARN, and decrypt it at cold start. The browser reads the public key from `GET /push/key`. A stage without the parameter deploys normally with push off (`/push/key` → 503, the UI says "not set up").
2. **Subscriptions:** table `slack-<stage>-push-subscriptions` (`userId` + `sk` = sha256(endpoint), one row per device). A `push` Lambda on the HTTP API serves `GET /push/key`, `POST /push/subscribe` and `DELETE /push/subscribe` behind the JWT authorizer; rows are keyed by the caller's own id. Endpoints must be https URLs of a known push service (FCM, Mozilla, Apple, WNS) — checked on save and again on send — so the message Lambda can't be pointed at arbitrary hosts.
3. **Sending:** after its broadcast the `message` Lambda computes recipients — the DM peer, or channel members `@mentioned` by display name (spaces removed) or email local part — drops anyone with a live connection, and sends `{ title, body (≤120-char preview), url, tag }` with `web-push` (TTL 1 h, high urgency, topic = conversation). Payloads are encrypted to the browser's keys. 404/410 deletes the subscription; nothing here can fail or delay the message.
4. **Client:** `public/sw.js` shows notifications (one per conversation) and on click focuses an open tab (which navigates itself) or opens one. Settings → *Push notifications* and a one-time *Enable* bar (permission prompts need a click). The subscription is re-synced on sign-in (re-subscribing after a key rotation) and dropped on sign-out. `manifest.webmanifest` + icons make the app installable (needed for push on iOS 16.4+). `sw.js` and the manifest are deployed `no-cache`.
5. **Mobile:** safe-area padding (`viewport-fit=cover`), `100dvh`, `interactive-widget=resizes-content`, 16px fields on phones (no iOS zoom), tap-to-react on messages, Kanban columns one per screen with snap scrolling.
6. **Legacy channels:** any member may delete a channel without `slug` (created before Phase 7), without `createdBy`, or whose creator isn't in the users directory (`canDeleteChannel` in `packages/shared`). `#general` stays protected.
7. **Delete boards:** `DELETE /boards/{id}` (owner only) deletes the tasks, then the membership rows, then the board row (conditional on `ownerId`), and pushes `board.deleted`. Web: gear menu next to the board title (Rename / Delete board), optimistic with rollback.

**Phase 8 acceptance criteria:** with the app closed, a DM or an `@mention` raises a system notification within seconds and clicking it opens the conversation; no push while the recipient has the app open; `cdk synth` output contains no VAPID key; the app is usable one-handed at 390 px wide; a pre-Phase-7 channel can be deleted by any member; deleting a board removes its tasks and moves every member off it.

### Phase 9 — Native gestures, voice messages, sturdier push, safer deletion

**Branch:** `feature/f9-native-gestures-and-audio`

1. **Gestures without a library** (`apps/web/src/lib/gestures.ts`): a pure classifier (10 px slop, dominant axis) and two hooks; mouse and pen keep hover and clicks. *Long press* (400 ms) opens a message's toolbar on touch — a tap no longer does (hover only on `(hover: hover)` devices, since iOS emulates hover on tap); the toolbar gains **Reply** and, on touch, **Copy text** (row text selection is off on touch). *Swipe right* on a message (rows are `touch-action: pan-y`) follows the finger up to 80 px and starts a reply past 60 px. *Edge swipe*: a touch within 24 px of the left edge drags the mobile drawer open; dragging it left closes it.
2. **Replies:** `message` takes an optional `replyTo { messageId, sk }`; the Lambda checks the original exists in the same channel and stores a `ReplySnapshot` (author, 140-char preview via the shared `replyPreview`, `hasAttachments`) so replies render without loading the original. Client: per-channel `replyTo` draft in the store, "Replying to Name: preview" banner (× / Esc), quote above the reply that scrolls to the original.
3. **Voice messages** (`lib/voice.ts`): `MediaRecorder` with `audio/mp4` (AAC, plays everywhere) when supported, else `audio/webm;codecs=opus`; red dot, timer, level meter, Cancel/Send; auto-send at 5 min, discard under 0.5 s; mic from Settings, released on send/cancel, disabled during calls. Uploaded through the existing presigned flow (bare content type, `voice-<date>.m4a`), with `durationMs` on the attachment. Played back with `<audio controls>` (URL refreshed once if expired). Push says "🎤 Voice message".
4. **Push registration** ("Registration failed - push service error"): one in-flight subscription at a time (sign-in sync and the Enable button raced); VAPID key trimmed and validated (65-byte P-256) before calling the push service; wait for an active service worker; `subscribe` retried 3× (1/3/8 s) clearing leftovers, never on a permission refusal, ending with an actionable message (incl. Brave's Google push setting); a failed silent sync is retried when the app becomes visible.
5. **Deletion and Ping:** no delete buttons in conversation headers any more. Each sidebar row has a ⋯ menu (hover with a mouse, always on touch): *Delete channel* (only for those allowed) or, for DMs, *Ping* and *Delete conversation*, confirmed by the existing modal. `nudge` WebSocket action + Lambda: a `user.nudge` toast/pop/buzz on the recipient's open tabs, or a Web Push when none is open; nothing stored; one per sender→recipient per minute (conditional write on the recipient's users row: `RATE_LIMITED`).

**Phase 9 acceptance criteria:** a tap on a message never opens the reaction bar but a long press does; swiping a message right shows the reply banner and the sent reply carries the quote; a left-edge swipe opens the drawer on a phone; a recorded voice note plays inline on iPhone and desktop; Ping reaches an open tab as a toast and a closed one as a notification; no delete control remains in any conversation header.

---

### Phase 10 — Polish and Tauri prep: swipe fix, push diagnostics, faster load, read receipts, typing, edits

**Branch:** `feature/f10-polish-and-tauri-prep`

1. **Edge swipe no longer taps `#general`** (`lib/gestures.ts`): after a horizontal touch drag the browser still synthesizes a `click` at the lift point (nothing scrolled, rows are `pan-y`), and the drawer had just slid under the finger. Fix: `swallowNextClick()` — a one-shot capture-phase `click` guard for 500 ms after the drag, shared by the edge swipe and the message swipe — plus `pointer-events-none` on the drawer while it is being dragged. Node-only unit tests with a bare `EventTarget` as `document`.
2. **iOS push diagnostics:** the service worker logs every step as `[sw]` (push received, notification shown, click, errors) and handles `pushsubscriptionchange` (re-subscribes with the same key and tells open tabs, which re-send it to the server); the app logs `[push]` breadcrumbs and shows the last failure under the Settings switch; the server logs each rejected push with the push service's status code, host and reply (a 403 from Apple is a VAPID mismatch, 410 an uninstalled app). The `tag` stays the channel/DM id (one notification per conversation, different chats stack); Pings use the DM id too.
3. **Initial load:** `index.html` starts the `/config.json` fetch before the bundle arrives (`window.__configRequest`); Task Manager, Settings and the quick switcher are `React.lazy`; vendor code (`react`, `aws-amplify`) in chunks of its own so app-only deploys don't invalidate them. The critical chunk went from 571 KB to 231 KB (+ cached vendor chunks). History for the open channel was already requested in parallel with the lists (frames queue until the socket opens).
4. **Calls:** two Google STUN servers; `[call]` console trace of ICE gathering/connection state, each local candidate's type, ICE errors and — once connected — the selected candidate pair (host/srflx/relay, RTT). Still no TURN: two peers both behind symmetric NAT (cellular) cannot connect, and the trace will show it.
5. **Read receipts as watermarks:** no per-message `readBy` in the table. The channel row carries `reads: { [userId]: { sk, at } }`; `read` (new WebSocket action + Lambda) moves the caller's mark forward with one conditional `UpdateItem` (creating the map on first use) and broadcasts `channel.read`. A message is read by someone iff their mark is ≥ its `sk` (sort keys order by time) — the shared `readBy()` derives the wire-level `Message.readBy` on the client. The client sends `read` only while focused, scrolled to the bottom, for the newest message when someone else wrote it and it is past the current mark; at most once per message. UI: "✓✓ Read" under your newest message in a DM.
6. **Typing:** the `typing` Lambda (a no-op since the MVP) now fans `user.typing` out to everyone else in the channel; the composer sends it at most every 3 s while there is text; the indicator above the composer expires 5 s after the last one and clears when that person's message arrives. Nothing stored.
7. **Edit messages:** `edit` WebSocket action + Lambda: conditional `UpdateItem` on the caller's own message (`userId = :me`, `ReturnValuesOnConditionCheckFailure` tells `FORBIDDEN` from `MESSAGE_NOT_FOUND`) sets `text`, `isEdited`, `editedAt` and broadcasts `message.updated`. Client: **Edit message** in the toolbar of your own messages, the composer switches to an "Editing message" banner with the old text (Enter saves, Esc cancels, ↑ in an empty composer edits your last message), "(edited)" next to the time.

**Phase 10 acceptance criteria:** an edge swipe on a phone opens the drawer and never changes the conversation; a push failure on a device is explained in Settings and in CloudWatch with the push service's answer; the first paint of a conversation ships ~230 KB of app code; the console traces ICE for every call; "Read" appears under your last DM message once the other person has it on screen; "Name is typing…" shows while they type; an edited message updates everywhere with "(edited)".

---

### Phase 11 — Task creation modal and louder notifications

**Branch:** `feature/f11-task-ui-and-sounds`

1. **"Add task" opens the full form** (`NewTaskModal`): the inline Title/Details box is gone; the button opens a modal with Title, Details, Project (with the board's suggestions), Assignee (board members), Notes and Attachments, and **Create** saves the fully formed task in one `POST /boards/{id}/tasks` (the API already accepted every field). Attachments are uploaded as they are added so they are ready on Create. The form pieces (`TaskForm.tsx`: status picker, project/assignee fields, uploads with drag-and-drop, attachment rows) are shared with the Task details modal, which keeps its save-as-you-go behavior. The store's `createTask(boardId, input)` takes the whole `CreateTaskInput`.
2. **Louder message sound:** `public/sounds/notify.wav` (two knocks and a bell, 0.75 s, peak-normalized to −0.2 dBFS; generated with numpy) played through one `<audio>` element at `volume = 1.0`; the synthesized pop stays as the fallback where the file can't play, itself much louder. Settings → "Play test" previews it even while sounds are off. Call rings are unchanged.
3. **Native tone for pushes:** the push payload carries `sound: "default"`, and the service worker shows every notification with `silent: false` plus a vibration pattern, so iOS plays its native alert tone instead of a silent banner. (Web Push has no sound field; the key is also there for a native wrapper that forwards the payload.)

**Phase 11 acceptance criteria:** "Add task" opens the New task modal with all fields and Create puts a task with assignee, project, notes and attachments on the board; a new message in another conversation is clearly audible on a laptop; an iPhone plays its default tone for a push.

---

### Phase 12 — Large attachments (500 MB)

**Branch:** `feature/f12-large-uploads`

Uploads already go straight to S3 with a presigned **PUT** whose signature pins `Content-Length` (the PUT equivalent of a POST policy's `content-length-range`): the size the server accepts in `presign` is the only size the object can have. So the change is the shared constant `MAX_ATTACHMENT_SIZE` (25 → 500 MB, enforced by the `presign` and `message` schemas), a separate `PRESIGN_PUT_EXPIRES_SECONDS` of 30 minutes for upload URLs (download URLs keep 5 minutes), the client check with "File must be under 500 MB.", and progress UI: "Uploading… n % of size" with a progress bar in the composer and in the task forms, Send disabled while any upload is in flight, Create reading "Uploading…". Nothing passes through API Gateway or Lambda, so no payload limits apply.

**Phase 12 acceptance criteria:** a 400 MB file attaches to a message and to a task, shows a live percentage while uploading, Send/Create stay disabled until it finishes, and a 501 MB file is refused with "File must be under 500 MB." before any request is made.

---

### Phase 17 — Project channels linked to Kanban boards

**Branch:** `feature/f17-project-channels`

1. **Schema:** `Channel.isProject?: boolean` and `linkedBoardId?: string`; `channel.create` and `channel.update` take `isProject` and `board: { mode: "link", boardId } | { mode: "create" }`; `isProject: false` unlinks (the board and its tasks stay). New error code `BOARD_NOT_FOUND`.
2. **Atomic creation:** channels and boards both live in DynamoDB (a channel row; a `BOARD` row plus `MEMBER#<user>` rows), so creating a project channel with a new board is **one `TransactWriteItems`** across both tables: the channel Put (conditional on the id) and the board rows (conditional on the board id) succeed or fail together — no orphan boards, no compensation logic. Marking an existing channel as a project with a new board is the same transaction with an `Update` instead of the Put. Linking an existing board checks `getAccessibleBoard` first; guests can't create boards (as in `POST /boards`). The new board is owned by the caller with the channel's members (private channels) on it, and its members hear `board.updated` so it shows in their Task Manager at once. The channel Lambda gets `GetItem`/`PutItem` on the boards table (asserted in the infra tests); `boardRows()` in `lib/boards.ts` is shared with `POST /boards`.
3. **UI:** Create channel and Edit channel modals gain "Mark this channel as a Project" with *Link an existing board* (dropdown of your boards; a linked board you can no longer see stays selectable as "Current board") or *Create a new board automatically* (named after the channel). The channel header shows a **📊 Board** pill that navigates to `/app/tasks/<boardId>`; the sidebar marks project channels with the board icon. Turning the project off removes the shortcut only.

**Phase 17 acceptance criteria:** creating "Launch" as a project with a new board yields a channel and a board named "Launch" in one write (none without the other); the header's 📊 Board opens that board; Edit channel can re-link or unlink without touching the board; linking a board you can't see is refused.

---

### Phase 19 — Company calendar: meetings, vacations with a ledger, national holidays

**Branch:** `feature/f19-calendar-and-vacations`

1. **Data (two tables, on-demand):** `events` with PK `eventId` (`ev_<ulid>`) and the `byYear` GSI (`year` → `startAt`, projection ALL): one row per event, `type` ∈ `meeting | vacation | holiday`, `title`, `description`, `allDay`, `startAt`/`endAt` (epoch ms, exclusive end; for all-day rows the company-timezone midnights), `startDate`/`endDate` (`YYYY-MM-DD`, inclusive, all-day rows only, so a holiday never shifts with a browser's timezone), `participants` (string set: organizer + invitees for a meeting, the requester for a vacation, absent for a holiday), `createdBy`, `createdAt`, `updatedAt`; vacations add `status` (`pending | approved | rejected`), `days` (frozen at request time), `note`, `decidedBy`, `decidedAt`, `decisionNote`. `vacation-balances` with PK `userId` + SK `year` and a `byYear` GSI: `allowance` (default 15), `used`, `pending`. A month is one query per year it spans (looking back `MAX_EVENT_DAYS` = 31 for events still running); events are capped at 31 days.
2. **The ledger:** a request computes its cost with `countVacationDays` (Monday–Friday minus the national holidays already on the calendar; `VACATION_COUNTS_WORKING_DAYS_ONLY` in `packages/shared/src/calendar.ts` flips it to calendar days), makes sure the ledger row exists, then writes the event and `pending += days` in one `TransactWriteItems` under the condition `used + pending + days <= allowance`; a cancelled transaction becomes a 400 that says how many days are left. Approve: `pending -= days, used += days`; reject: `pending -= days`; cancel (requester while pending, admin any time): the days go back from `pending` or `used`. Overlapping requests by the same person and requests in the past are refused.
3. **API (`calendar` Lambda on the tasks HTTP API):** `GET /calendar/events?from&to`, `POST /calendar/events` (body discriminated by `type`), `PUT|DELETE /calendar/events/{id}` (meetings: organizer; holidays: admin; vacations can't be edited), `PUT /calendar/vacations/{id}/status` (admin), `GET /calendar/balances?year` (mine; admins get everyone's), `PUT /calendar/balances/{userId}/{year}` (admin). Visibility, enforced before every reply: holidays and approved vacations are company-wide, pending/rejected ones are the requester's and the admins', meetings are their participants'; guests have no calendar. Writes are pushed as `calendar.*` over the chat WebSocket to whoever may see the event; invitees and requesters also get Web Push when away. IAM: `GetItem/PutItem/UpdateItem/DeleteItem/Query` on `events`, `GetItem/PutItem/UpdateItem/Query` on `vacation-balances`, `BatchGetItem/GetItem` on `users`, `cognito-idp:ListUsersInGroup` (the admins, to notify them), the push and connections grants of the tasks Lambda.
4. **Web:** _Apps → Calendar_ (`/app/calendar`) replaces the chat column with FullCalendar (month/week/day, Monday first, lazy chunk); selecting cells opens the event form (meeting / vacation / holiday for admins), clicking an event its details (edit, delete, approve/reject, cancel). The side panel shows my balance for the year, my requests, the admins' pending queue and the team's balances (allowance editable). Meetings are brand-colored, approved vacations green bars named after the person, pending ones dashed, holidays red with the day tinted.

**Phase 19 acceptance criteria:** a member requests Nov 2–8 with a holiday on Nov 2 and is charged 4 days; a request beyond the remaining days is refused with the count; approving it moves the days to `used` and shows the bar on everyone's calendar; a holiday added by an admin appears on every calendar on the right day whatever the browser's timezone; a guest gets 403 on every `/calendar/*` route.

---

### Phase 21 — Meetings scheduled from direct messages

**Branch:** `feature/f21-dm-meetings`

1. **Schema:** `Message.kind?: "meeting"` and `Message.meeting?: MeetingCard` (`eventId`, `title`, `description`, `allDay: false`, `startAt`, `endAt`, `participants`), a snapshot written by the server; `text` keeps a plain-text fallback ("📅 Meeting scheduled: …") for pushes, previews and older clients. The `message` WebSocket action's zod schema does not accept `kind`/`meeting`; `edit` refuses rows with `kind`. `CreateMeetingSchema` gains `channelId` (a DM) and `clientId`; with `channelId`, body `participants` and `allDay` are rejected.
2. **Dual write:** `POST /calendar/events` with `channelId` loads the channel (must be a DM that includes the caller, 404 otherwise; a guest peer is a 400), derives the participants from the DM id, then writes the event row and the message row in one `TransactWriteItems` (both `attribute_not_exists`). Afterwards it pushes `calendar.event_created` to the participants and `message.new` to the conversation, and a Web Push to the other person when away; all best effort, as a reload reads both tables. A retried `clientId` returns the pair already created. The calendar Lambda gains `MESSAGES_TABLE` (`PutItem`, `Query`) and `CHANNELS_TABLE` (`GetItem`).
3. **Web:** the DM composer's calendar button opens `ScheduleMeetingModal` (title, date, from/to, details, the two people shown read-only); `MessageItem` renders `kind === "meeting"` with `MeetingCard`; _View in Calendar_ opens `/app/calendar?event=<id>`, which jumps to the day and opens the event (a toast if it was cancelled since).

**Phase 21 acceptance criteria:** scheduling from a DM produces exactly one event and one card, both visible to both people at once; a card can't be edited; a request from someone outside the DM is a 404; a retried request creates nothing new.

---

### Phase 23 — Threads, mobile tabs, slash commands, archiving, offline-first start

**Branch:** `feature/f23-threads-and-chat-ux`

1. **Threads:** a reply is stored in its channel's partition with `sk = thread#<parentSk>#<epochMs>#<ulid>` plus `parentId`/`parentSk`; digits sort before `t`, so the channel's history is `sk < "thread#"` and a thread's is `begins_with(sk, "thread#<parentSk>#")` (ascending, paginated). The `message` action takes `thread: { messageId, sk }` (never with `isSecret`; a reply can't be a parent); the reply and the parent's `replyCount`, `lastReplyAt` and `replyUserIds` (newest 5, distinct) are one `TransactWriteItems`, retried once on a race. Everyone in the channel gets `message.new` for the reply and `message.thread_updated` for the parent. Web: `ThreadPanel` beside the conversation (desktop) or at `/app/:channelId/thread/:messageId` (phones), `threads` in the store keyed by the parent's sort key, reactions and edits patched wherever a message lives.
2. **Mobile tabs:** under 768 px `ChatLayout` renders Home (`Sidebar only="channels"` plus app links), DMs, Activity (the bell's list) and Search (the quick switcher's items) under a fixed `BottomTabs`; a conversation takes the screen with a back arrow. The drawer and edge swipe are off.
3. **Slash commands:** `lib/commands.ts` is the registry (`secret`, `shrug`, `clear`); `commandQuery` decides when the popover shows, `parseCommand`/`applyCommand` run a complete command on send.
4. **Archive:** `channel update { archived }` is admin-only (never `#general` or a DM); `channel.list` includes archived channels, `history` and `presign get` read them (`getAccessibleChannel(…, { allowArchived })`), every other action refuses them. Web: banner and no composer, an _Archived_ sidebar section, the edit modal's Archive/Restore.
5. **Scroll and read marks:** `MessageList` pins to the bottom in its layout effect and again two frames later, once rows are measured, and only then calls `chat.viewed`; the read mark no longer depends on a scroll event.
6. **Offline-first:** `lib/session.ts` remembers who was signed in so `App` paints before `getCurrentUser()` resolves; `lib/cache.ts` + `lib/persist.ts` keep a per-user `Snapshot` (channels, pinned, users, directory, 50 messages per channel, cursors, reads) in IndexedDB, debounced; `hydrate` applies it as `stale`, which `ChannelView` refreshes on open; `invalidateInactive` marks stale instead of wiping. A cached page never keeps a cursor that starts before it (`"stale"` until a fresh page brings one), and `syncedTo` remembers the last message from before being away: a newest page that doesn't reach it replaces what was there, so no gap is hidden.

**Phase 23 acceptance criteria:** a reply never appears in the channel's list and the parent shows the count at once for everyone; the phone shows four tabs and no drawer; `/s` lists `/secret` and `/shrug`; an archived channel is read-only with a banner and sits under _Archived_; reopening the app on a phone shows the last conversation's messages before the socket connects.


---

### Phase 23.1 — Living meeting cards

**Branch:** `feature/f23-threads-and-chat-ux` (follow-up)

1. **Link:** a meeting scheduled from a DM stores `channelId`, `messageId` and `messageSk` on its event row (`MeetingEvent`), so the card it posted can be found without a query. `meetingCardOf(event)` in `shared` is the one place a card is derived from an event; the card's `allDay` is now a boolean with optional `startDate`/`endDate`, since the organizer may make the meeting all-day later.
2. **Edit:** `PUT /calendar/events/{id}` on a linked meeting writes the event (`updatedAt = :was`) and an `UpdateItem` on the card's message (`SET meeting = :card, #text = :text`, conditioned on `kind = "meeting"`) in one `TransactWriteItems`. If the event's condition fails the edit is a 409; if the message's fails (the card was deleted), the event is written alone. The calendar Lambda gains `UpdateItem` on the messages table.
3. **Push:** after the `calendar.event_updated` pushes, the DM's audience gets `message.updated` carrying `meeting` (and the refreshed fallback `text`) with no edit mark; the `MessageUpdatedEvent` contract makes `isEdited`/`editedAt` optional and adds `meeting`.
4. **Web:** the store's `updateMeetingCard` patches the message wherever it lives (`message.updated` with `meeting` routes there; a text edit still goes to `applyEdit`), and `MeetingCard` reads the live event from the calendar store when it has one, so a `calendar.event_updated` that arrives first, or an open calendar, already shows the new time.

**Phase 23.1 acceptance criteria:** moving a DM meeting in the calendar changes the card in both people's chats without a reload; the card never shows an edit mark; deleting the card's message doesn't block editing the meeting; a stale edit is refused with a 409.

---

### Phase 24 — Pro workspace UX: priority chats, boards beside the chat, OS-level picture-in-picture

**Branch:** `feature/f24-pro-workspace-ux`

1. **Priority chats:** `Channel.lastMessageAt` is written by the `message` Lambda after every message or reply (`touchChannel`: one conditional `UpdateItem`, `lastMessageAt < :at`, so it never moves backwards; best effort). The store bumps it on `message.new` and on your own sends (`touchChannel` in `receiveMessage`/`addPending`, same array when nothing changes), so the conversation moves at once. `orderChannels` keeps `#general` first then sorts by `lastMessageAt ?? createdAt` descending; `orderDms` keeps pinned chats first, then conversations by activity, then people never written to (alphabetical).
2. **Boards beside the chat:** the right-hand pane of `ChannelView` (a `w-1/2 shrink-0 border-l` sibling of the chat column, so the split is 50/50) shows a project channel's linked board. `store/boardPane.ts` keeps which channels have it open (localStorage, desktop only). The **📊 Board** pill toggles it on desktop (`aria-pressed`) and still navigates to `/app/tasks/<boardId>` on phones. `ChannelBoardPane` loads the boards once, checks `canAccessBoard`, and renders the Task Manager's exported `BoardView` with `compact` (fixed-width columns in a snapping strip instead of the 42 rem grid), with "Open full view" and close in its header; board pushes keep it live through the shared tasks store. An open thread takes the pane (`showBoard = desktop && open && linkedBoardId && !thread`). A first version put a TipTap "canvas" document here (merged in #40); it was withdrawn with its Lambda, routes, `canvases` table, push and dependencies.
3. **OS-level picture-in-picture:** `lib/pip.ts` picks strategies by feature detection (`tauri` → `document` → `video`) and runs one controller: `popOut(reason)` tries each in order (a `background` reason, no gesture, may only use the native window), `popIn()` closes, `start()` follows the call (ends → close), the desktop window's focus (blur → open, focus → close) and the browser (`enterpictureinpicture` media-session action for Chromium's auto PiP; back in the tab → close). Document PiP renders `PipCallView` into the browser's window through a portal with the page's styles adopted; video PiP lifts an invisible on-screen `<video>` of the peer. The desktop app (`lib/pipTauri.ts`) opens a `call-pip` `WebviewWindow` (always on top, frameless, skip taskbar) on `/call/pip`, a page `main.tsx` renders before loading any config; since a second webview can't share `MediaStream`s, the main window forwards the peer's camera and screen tracks over a loopback `RTCPeerConnection` (two send-only transceivers, `replaceTrack` as the call changes) signalled with Tauri events (`call-pip:signal`), pushes the call state (`call-pip:state`) and applies the small window's buttons (`call-pip:command`: mic, camera, hangup, focus). The capability file lists both windows and the window/event permissions; the desktop app needs a new release for it, older builds fall through to the browser strategies.

**Phase 24 acceptance criteria:** a new message moves its conversation to the top of the sidebar for everyone, `#general` staying first; the order survives a reload; on desktop the 📊 Board pill splits a project channel 50/50 with its live board (tasks moved there move in the Task Manager too), a thread takes the pane until closed, and on phones the pill opens the Task Manager; a popped-out call stays visible while the browser is minimized or another app is in front, and comes back when the call ends or the person returns.

---

### Phase 25 — Live updates that survive sleep, resizable pane, bell and icon fixes

**Branch:** `fix/f25-ui-polish-and-sync`

1. **Dead-socket detection:** `PingActionSchema` gains `probe`; the `ping` Lambda answers a probe with `{ type: "pong" }` (it now has `execute-api:ManageConnections`). `WsClient.ping(payload)` sends a probing ping and, if the socket delivers no frame at all within `PROBE_TIMEOUT_MS` (10 s), drops it and reconnects at once; the reconnection path already invalidates inactive channels and reloads the active one. Frames from a dropped socket are ignored. The heartbeat probes every 3 minutes, and `chat.ts` probes when the app becomes active again (`watchActivity`) and on `online`; a socket already reconnecting is told to retry immediately. Before this, a half-open socket kept `status: "open"` forever and no `message.new` reached the store until a reload.
2. **Resizable pane:** `lib/split.ts` (30–70%, per-kind defaults thread 35% / board 50%, localStorage) and `PaneResizer` (pointer capture for mouse, pen and touch; `role="separator"` with `aria-value*`; arrows, PageUp/PageDown, Home/End; double-click resets) between the chat column and the thread or board pane on desktop. Phones keep the full-screen thread and the Task Manager route.
3. **Bell sync:** message alerts carry `channelId`; `useNotifications.markChannelRead(channelId)` marks that conversation's alerts read (older saved alerts match by url). `chat.viewed` calls it, and so does a `channel.read` of your own (another device) once the channel has nothing unread.
4. **Channel icon:** one `ChannelIcon` (private → padlock, public → hash, nothing else decides) used by the sidebar, the quick switcher and the phones' search.

**Phase 25 acceptance criteria:** after closing the laptop lid (or switching networks) and coming back, new messages appear without a reload and anything missed meanwhile is fetched; the divider resizes the thread and board panes between 30% and 70% and remembers it; opening a conversation clears its alerts in the bell; a private project channel shows a padlock.

---

### Phase 26 — Desktop UX and media: compact images, external links, message context menu

**Branch:** `feature/f26-desktop-ux-and-media`

1. **Compact image previews:** `ImageAttachment` renders at most 384 px wide (`sm:max-w-sm`; full width only on phones narrower than that) and 300 px tall (the `attachment` height token), `w-auto h-auto object-contain`, rounded with a border. `previewBox(width, height)` scales the stored thumbnail size down (never up) so the placeholder reserves the final box and nothing jumps when it loads.
2. **External links:** `lib/external.ts`. `isExternalUrl` (other origins, `mailto:`, `tel:`); `openExternal(url)` calls `plugin:opener|open_url` through `window.__TAURI__.core.invoke` in the desktop app, falls back to `window.open` (the Rust `on_new_window` routes it to the browser) and finally copies the link with a toast; on the web it opens a `noopener,noreferrer` tab. `installExternalLinks` (desktop only, installed in `main.tsx`) intercepts left and middle clicks on external `<a href>` anywhere, skipping links whose own handler called `preventDefault` and `download` links; file downloads and task files call `openExternal` directly. Markdown links keep `target="_blank" rel="noopener noreferrer"` for the web. The capability adds `opener:default` (http, https, mailto, tel), so the desktop app needs a new release; older builds take the fallbacks.
3. **Message context menu:** `MessageItem` handles `contextmenu` on pointer devices (`(hover: hover)`), except on images, media and fields, and opens `MessageContextMenu` at the pointer (or at the message for the keyboard's context-menu key), portalled and kept on screen by `placeMenu`. `menuActions` decides the items: copy selection / copy text (never for secrets), open / copy link, reply, reply in thread, edit (your own plain messages); unsent messages only copy. Quick reactions sit on top. `role="menu"` with arrow keys, Home/End, Enter and Esc; it closes on an outside click, scroll, resize or window blur. Deleting messages isn't offered because the app has no message deletion.

**Phase 26 acceptance criteria:** an image never renders wider than 384 px or taller than 300 px on any monitor; in the desktop app a link in a message opens in the default browser and the app stays where it was; right-clicking a message offers Copy text first and copies it; the menu closes on Esc or a click elsewhere.

---

### Phase 28 — AI call notes (local transcription, Claude Haiku 5.5 on Bedrock)

**Branch:** `feature/f28-ai-call-notes`

1. **Consent:** notes are off by default.
   - `CallManager.toggleNotes()` (the ✨ button, enabled once connected) sends `{type:"notes", on, at}` over the call's `control` data channel. The later `at` wins when two toggles cross.
   - Both sides show a toast naming who switched it and a "✨ AI notes" badge (call header, floating card, Document PiP, desktop PiP window via `PipCallState.notesOn`).
   - Older clients ignore the message (`parsePeerState` rejects it).
2. **Transcription:** `lib/transcriber.ts`.
   - `Transcriber` drives `SpeechRecognition ?? webkitSpeechRecognition` with `continuous` and `interimResults`. The interim results date each phrase from when it started; only final phrases are kept.
   - Browsers end sessions on their own, so `onend` restarts: at once after a healthy session (speech heard or ≥ 5 s, or a deliberate restart on a new microphone), with exponential backoff from 250 ms to 10 s after sessions that die young, and never after `not-allowed`, `service-not-allowed`, `audio-capture` or `language-not-supported`.
   - It listens only while notes are on, the call is connected and the mic is unmuted. Recognition opens its own capture, so muting must stop it.
   - `start(track)` passes the call's microphone where supported.
   - `processLocally` (on-device) is used when `SpeechRecognition.available({processLocally:true})` says so. Otherwise the browser's speech service does the work, and the badge says which.
3. **One timeline:** each side transcribes only its own voice and sends `{type:"transcript", text, at}` per phrase. The receiver clamps the peer's `at` into `[connectedAt, now]` against clock skew.
   - Limits come from `@mindfultech/shared`: 2,000 characters per phrase, 6,000 phrases, 120,000 characters per call. Past them the transcript is marked full, with a toast; it is never silently cut on the server.
   - The caller submits on `finish()` (the same rule as the duration message), with `keepalive` when the body is under 60 KB, so it survives closing the tab.
4. **Endpoint:** `POST /calls/summary` (`call-notes` Lambda, JWT).
   - Validates `SummarizeCallSchema`. The channel must be a DM you belong to, and every speaker one of its two people.
   - Idempotent per call: clientId `ai-notes:<callId>`.
   - Posts a pending `kind:"ai_notes"` message (`aiNotes: {callId, status:"pending", …}`; `text` is the plain fallback from `aiNotesText`), pushes `message.new`, and invokes the worker with `InvocationType: "Event"` (payload ≤ 240 KB, else 413).
   - Answers `202 {message}`. A failed invoke settles the card as failed (502).
5. **Worker:** `call-notes-worker` Lambda (2 min, async retries 0, max event age 1 h).
   - `AnthropicBedrock` from `@anthropic-ai/bedrock-sdk` (SigV4 with the Lambda's role, the standard Bedrock runtime of its region), model `us.anthropic.claude-haiku-5-5` (the US cross-region inference profile), `max_tokens` 4096, `output_config.effort: "low"`, no sampling parameters. Not `AnthropicBedrockMantle`: Mantle doesn't serve Haiku 5.5 for this account.
   - The system prompt treats the transcript as content only. The user turn is the requested instruction ("Summarize the following meeting transcript. Provide a brief summary paragraph and a bulleted list of Action Items. Output in markdown.") followed by `<transcript>` with `[mm:ss] Name: text` lines.
   - `stop_reason` `refusal` or `max_tokens` mark the card as failed.
   - `settleNotesCard` updates the message only while it is still pending (conditional update) and pushes `message.updated` with `aiNotes`. Errors never throw: they become a failed card with a reason.
   - The transcript is never written anywhere; only the summary is stored. (Phase 40 changes this: see below.)
6. **IAM (CDK grants only, no models provisioned):** the worker gets `bedrock:InvokeModel` on the inference profile (stack account and region) and on the foundation model in any region the profile routes to (`notesModelResources` in `infra/lib/tasks-api.ts`); the endpoint gets `lambda:InvokeFunction` on the worker.
   - Model access to Claude Haiku 5.5 is enabled once in the Bedrock console (Model catalog → Request access).
7. **Card:** `AiNotesCard`.
   - Header "✨ AI Call Notes", the two people and the duration.
   - Pending shows a skeleton; past 5 minutes it says it may not arrive. Failed shows the reason. Ready shows the notes, a copy-as-markdown button and an "AI-written, check details" line.
   - `renderNotesMarkdown` (`lib/markdown.ts`) handles block markdown:
     - headings → h3/h4;
     - `-` `*` `+` `•` and `1.`/`1)` lists, nested by indentation (capped at 4 levels, every list closed) and loose (blank lines between items);
     - `[ ]`/`[x]` items as marks, `---` rules, quotes and code fences;
     - inline `*italic*`, and `[label](https://…)` links (http(s) only).
   - Every text run is HTML-escaped before any tag is added, so no model output becomes markup.
   - Edits to cards are refused (client menu and server condition, as with meeting cards).

**Phase 28 acceptance criteria:** with notes off nothing is transcribed and nothing is sent; switching them on in a DM call shows both people who did it and the badge; muting pauses your transcription; after hanging up, a pending ✨ card appears at once in the DM and fills in with a summary paragraph and a bulleted action-item list within seconds; HTML or `javascript:` links in the model's output render as text.

---

### Phase 29 — AI notes to boards, and the AI Notes hub

**Branch:** `feature/f29-ai-board-and-hub`

Calls (and so notes cards) live in DMs while boards belong to project channels, so sending is a picker, not a fixed board.

1. **Parser** (`packages/shared/src/actionItems.ts`). `extractActionItems(markdown)` is a line pass.
   - **Section start:** a heading whose normalized text (lowercase, no accents, emoji or numbering) is or starts with an action keyword. English: action items, next steps, to do, tasks, follow ups… Spanish: tareas, acciones (a tomar), elementos/puntos de acción, próximos/siguientes pasos, pendientes, compromisos…
   - **Heading forms:** `#`–`######`, a bold-only line, or a short `Label:` line.
   - **Section end:** a heading of its level or above, a known other section at any depth (summary/resumen, decisions/decisiones, acuerdos, riesgos…), or a rule.
   - **Grouping by person:** deeper headings and short bold labels inside the section are read as a person's group.
   - **Items:** top-level bullets (`-` `*` `+` `•` `1.` `1)`) become items. Nested bullets and wrapped lines become details. `[x]` items are skipped. Code fences are ignored. Repeats are dropped.
   - **Owner hints:** `**Name**: …`, `Name: …`, `… (Responsable: Name)`, `… [@Name]`, and a dash read both ways.
   - **Drafts:** `taskDraftOf` assigns the first hint that names exactly one board member (full name, first name or email local part, accents ignored) and removes the name from the title.
     - It clips titles at a word boundary to 200 characters, keeping the full text in the description.
     - It joins details with " · ", because task fields reject control characters, newlines included.
2. **`POST /boards/{id}/tasks/from-notes`** (tasks Lambda) takes `{ channelId, sk, tasks[1..25] }`.
   - **Checks:** board access and assignee membership, as for single tasks. The card must be one you can read, `kind: "ai_notes"`, `ready`, and not sent yet (otherwise 409).
   - **Write:** one `TransactWriteItems` holds the card's conditional `SET aiNotes.sentToBoard` (`attribute_not_exists`) plus a `Put` per task. Tasks go to To Do, a millisecond apart so the board keeps the notes' order. The task's `notes` field records "From ✨ AI call notes: call with Ana on <date> (mm:ss)". A lost race is a 409.
   - **After the write:** a `board.task_created` per task carrying `batch {index, size}`; clients raise one bell alert, on index 0. Then one `describeTasksFromNotes` push to the board, and `message.updated` with `sentToBoard` to the DM.
3. **Send to Board UI.** `AiNotesCard` loads your boards once per session.
   - **Button:** shown on a ready card when you're on a board (and not a guest). It's disabled with "No action items found" when the parser finds no section.
   - **After sending:** the button becomes "N tasks sent to <Board> by <name>", linking to the board.
   - **Dialog:** `SendToBoardModal` shows the board select and the items as checkboxes with their resolved assignee.
     - `preferredBoard` preselects the board of a non-archived project channel both people are in (a public one counts); otherwise the last board used on this device, then the first.
     - The submit button reads "Add N tasks"; on success the toast says "N tasks added to the <Board> board".
4. **Hub storage:** table `slack-<stage>-meeting-notes`, keyed `userId` + the card's message `sk`.
   - **Rows:** `{ channelId, callId, endedAt }`, pointers only, one per participant. They are written in the same transaction as the pending card in `POST /calls/summary`.
   - **Reading:** `GET /notes?cursor=` runs one newest-first `Query` (20 per page) and one `BatchGetItem` of the cards, retrying unprocessed keys. The messages stay the single source of truth, so status, summary and "sent" are always live, and the worker never touches the index.
   - **Access:** DMs are checked from their id; any other channel is re-checked on read. A missing card is skipped.
   - **Cursor:** base64url `{sk}`; the user part of the key is always the caller.
   - **Backfill:** `pnpm --filter infra backfill-notes <stage> [--apply]` scans `messages` once for `kind = ai_notes` and batch-writes the pointers. It's idempotent.
5. **Hub UI:** route `/app/notes` (`NotesHub`, lazy). Entry points: "AI Notes" in the sidebar's Apps section and in the phones' More sheet.
   - **Data:** the `useNotesHub` store keeps pages, with infinite scroll by IntersectionObserver plus a "Load older notes" button.
   - **Live updates:** `message.new` and `message.updated` are applied while the hub is loaded.
   - **Layout:** day groups and a filter by person. Each entry shows "Call with X · time", the same card (Send to Board included) and _Open conversation_.
6. **IAM:**
   - The tasks Lambda gets `messages:GetItem/UpdateItem` and `channels:GetItem`.
   - The call-notes Lambda gets `meeting-notes:PutItem/Query` and `messages:BatchGetItem`.

**Phase 29 acceptance criteria:** a ready notes card whose summary has an "Action Items" or "Tareas" section offers Send to Board; the dialog preselects the shared project's board and lists the items with owners resolved; unticking one and confirming creates the rest in To Do in order, shows "N tasks added to the <Board> board", and both people's cards then say where they went; a second send (any device, either person) is refused; board members get one alert, not one per task; `/app/notes` lists every notes card newest first across DMs, pages older ones and shows new ones live; after the backfill, notes from before the deploy are there too.

---

### Phase 32 — Deleting messages and boards, archiving by channel creators

**Branch:** `feature/f32-deletion-and-archiving`

1. **Delete a message:** `DELETE /messages/{channelId}/{sk}` (new `messages` Lambda on the HTTP API, JWT; the sort key URL-encoded).
   - **Who:** the author, or an admin moderating (`canDeleteMessage`). Others get 403. A message that's gone, or already a tombstone, is 404. Archived channels are frozen (409).
   - **A thread reply** is deleted in one transaction with its parent's counters. `replyCount`, `lastReplyAt` and the reply avatars are recomputed from the replies left. A race with a new reply retries once. A tombstoned parent whose last reply goes is deleted too.
   - **A top-level message with replies** becomes a tombstone so its thread stays: `deletedAt` is set; text, files, reactions, quote, card and secret flags are removed. It reads "This message was deleted".
   - **Anything else** is deleted outright, conditioned on it still having no replies; a reply landing in between makes it a tombstone instead.
   - **Hub entries:** an AI notes card's `meeting-notes` entries go in the same transaction.
   - **Then:** the message's files (originals and thumbnails) are deleted from S3, best effort. Quotes of it (always newer, so only `sk > :sk` is read) get `replyTo.deleted` with the copied text removed.
   - **Events:** `message.deleted { channelId, sk, messageId, parentSk? }` (or `message.updated` with `deletedAt` for a tombstone, `replyTo` for a cleared quote, and `message.thread_updated`) go to the conversation's audience.
2. **Client:**
   - **Delete message** is last in the right-click menu, in red with a trash icon, and in the long-press bar on touch screens. Only the author and admins see it.
   - A confirmation modal shows the message, says when an admin deletes someone else's, and when its replies stay.
   - The message leaves at once, comes back with the reason if refused, and a 404 counts as done.
   - `message.deleted` removes it from its list or thread, the AI Notes hub, the pending reply or edit, and the unread count. A thread whose parent goes closes.
   - A refreshed newest page drops cached messages inside its span that the server no longer returns, so a device that was offline catches up on deletions.
3. **Delete a board:** owner or admin (`canDeleteBoard`; an admin even when not on the board), in two phases.
   - **Phase one:** a conditional update stamps `deletingAt` on the board row. From then on `getAccessibleBoard` and `boardsOf` treat the board as gone, so no route can add to it. Members hear `board.deleted`.
   - **Phase two:** `purgeBoard` deletes the tasks (byBoard, batches of 25) and the files under `attachments/<boardId>/` (List + DeleteObjects). It unlinks project channels (`isProject` false, `linkedBoardId` removed, `channel.updated` sent), then deletes the membership rows and the board row (only if stamped).
   - **Responses:** 204, or 202 when phase two was interrupted.
   - **Daily safety net:** the `archive-tasks` job purges boards stamped over 15 minutes ago and deletes tasks whose board row no longer exists.
   - **UI:** **Delete board** in the board's settings menu for its owner or an admin. Rename stays the owner's. A strict modal lists the tasks, files and linked channels; **Delete board** stays disabled until the exact board name is typed.
4. **Archive channels:** already present (Phase 23: the WebSocket `channel` update with `archived`, `channel.updated`, the Archived sidebar section, a read-only composer, search). The channel's **creator** may now archive and restore it as well as admins (`canArchiveChannel`), never `#general` or a DM.
5. **IAM:**
   - `messages` Lambda: messages GetItem/DeleteItem/UpdateItem/Query, channels GetItem, meeting-notes DeleteItem, `s3:DeleteObject` on `attachments/*`, connections, @connections.
   - `tasks` Lambda: adds channels Scan/UpdateItem, plus `s3:DeleteObject` on `attachments/*` and `s3:ListBucket` limited to `attachments/*`.
   - `archive-tasks` Lambda: adds boards Scan/Query/BatchGetItem/BatchWriteItem/DeleteItem, tasks Query/BatchWriteItem, channels Scan/UpdateItem, and the same S3 grants.

**Phase 32 acceptance criteria:**
- Your own message's right-click menu ends with a red "Delete message". Someone else's has none, unless you're an admin.
- Confirming removes it at once for everyone in the conversation, with its files. A message with replies stays as "This message was deleted" with its thread, and quotes of it say "Original message deleted".
- A board's owner or an admin can delete it only after typing its exact name. Its tasks, files and project links go, and the 📊 Board pill disappears from the linked channel.
- A channel's creator can archive it and the composer becomes read-only.

---

### Phase 33 — Pop-out Close, images pasted into tasks, YouTube previews

**Branch:** `feature/f33-media-and-ux-improvements`

1. **Close the pop-out:** a ✕ in the pop-out call's header (`PipCallView.onClose`), in the browser's Document Picture-in-Picture window and in the desktop app's frameless window (Tauri command `close`).
   - It calls the controller's `dismiss()`: the window closes without bringing the app forward, and the call's view in the app takes over again.
   - For the rest of that call (`dismissedCallId`), nothing pops it out on its own: neither the desktop app leaving the front (`background`) nor the browser's auto picture-in-picture (`browser`).
   - **Pop out** in the call (`user`) still works and lifts the dismissal; the next call starts fresh.
   - **Back to the app** stays as it was (brings the app forward).
2. **Line breaks in tasks:** `description` and `notes` accept `\n` and tabs (`\r\n` is stored as `\n`); other control characters are still refused, and one-line fields (title, project, board name) are unchanged.
3. **Images pasted into tasks:** `useImagePaste` on New task's Details and Notes and on Task details' Notes.
   - **When it intercepts:** images in `clipboardData.files`, unless there's also plain text (spreadsheet cells come with a picture of themselves).
   - **Upload:** each image goes through the task-file path (`uploadFile` to the board's folder, size and count limits, thumbnail) and joins the task's attachments. Screenshots named `image.png` become `pasted-<date>-<time>.png`.
   - **While it uploads:** an `![Uploading name…](uploading:<id>)` placeholder sits at the caret, on its own line, with "Uploading image…" under the field. New task's Create waits for it.
   - **When done:** the placeholder becomes `![name](attachment:<key>)`; a failure removes it and says why. Task details applies the change to the draft while the field is focused, and saves it to the task otherwise.
   - **Never a URL:** the text never holds a link. Download links expire within hours and are about a kilobyte long.
   - **Showing them:** `TaskImages` signs a fresh link per key (`getDownloadUrl`, thumbnail first, original in the lightbox), only for image files the task itself holds; `![…](https://…)` is just text. Cards show the text without references (`textWithoutImages`) and up to 3 thumbnails; the forms show previews under the field.
4. **YouTube previews in messages:** `youTubeVideosIn(text)` finds links with the renderer's own `URL_PATTERN` and parses each with `URL`.
   - **Accepted links:** hosts `youtube.com` (`www.`/`m.`/`music.`), `youtube-nocookie.com` and `youtu.be`; paths `/watch?v=`, `/shorts/`, `/embed/`, `/live/`, `/v/` and `youtu.be/<id>`; the id must match `^[A-Za-z0-9_-]{11}$`; `t=`/`start=`/`#t=` give the start time (`90`, `90s`, `1m30s`).
   - **Exclusions and limits:** none from code (inline or fenced), secrets, cards or deleted messages; at most 2 per message, each once.
   - **Click to play:** `YouTubePreview` shows only the `i.ytimg.com` thumbnail and a play button in an `aspect-video w-full max-w-md rounded-md overflow-hidden` box. A click loads `www.youtube-nocookie.com/embed/<id>?autoplay=1&rel=0&playsinline=1&start=N`, which fades in over the thumbnail once loaded. **YouTube ↗** opens the video outside.
   - **Headers:** CloudFront's managed security headers set no CSP, so the frame is allowed, and their referrer policy gives YouTube the origin it needs.
5. **Desktop app (needs a new release):** on macOS and Linux, WebKit asks the window's navigation handler about frame loads too (wry 0.57 doesn't filter to the main frame), so without the fix the player would open in the browser. `is_inline_player` lets through only `https://www.youtube-nocookie.com/embed/…`; everything else still leaves the app. Windows (WebView2) only reports main-frame navigations. Until the new build, the play button on macOS and Linux opens the video in the browser.

**Phase 33 acceptance criteria:**
- The pop-out call has a ✕ that closes it without switching windows. The call goes on in the app, and in the desktop app the pop-out doesn't come back when you switch away again during that call.
- Pasting a screenshot into a task's details or notes shows "Uploading image…", then a preview. The task card shows the thumbnail, and the image is still there a day later.
- A YouTube link in a message shows its thumbnail with a play button, and plays in place when clicked.
---

### Phase 34 — Passwords, recurring meetings with DM cards, calls that survive network drops

**Branch:** `feature/f34-customers-calendar-reconnect`

1. **Passwords (Cognito):** the "New password required" challenge already worked; its screen and the flows around it are new.
   - **Shared form:** `NewPasswordFields` (new + confirm, one show/hide toggle, the pool's rules ticked off live: 8+ characters, no space at either end, both match) is used by the first sign-in, the reset and Settings. `passwordProblem` checks the same rules before Cognito is asked.
   - **Expired challenge:** Cognito's session lasts 3 minutes; Amplify's `SignInException` or Cognito's "session is expired" become `ChallengeExpiredError`, and the screen goes back to sign-in saying so.
   - **Expired invitation:** "Temporary password has expired" (after 7 days) says to ask for a new invitation (the invite flow re-sends the email for guests still in `FORCE_CHANGE_PASSWORD`).
   - **Forgot password:** `resetPassword` emails a code (the pool already recovers by email; `preventUserExistenceErrors` keeps unknown emails indistinguishable), then `confirmResetPassword` and an automatic sign-in. A never-used invitation can't be reset: it says to use the temporary password.
   - **Change password:** `updatePassword` with the current one, in Settings (folded away under its own form) and behind a lock button in the guest header.
   - **Error messages:** `authErrorMessage(err, action)` reads the same Cognito error by what the user was doing (`NotAuthorizedException` is "incorrect email or password" at sign-in, "your current password is incorrect" when changing it).
2. **Recurring meetings (V1):** a series is one meeting row with `recurrence` (`freq` daily/weekly/monthly, `interval`, weekly `byWeekday`, `until` or `count`) and `exceptions` (cancelled dates). `packages/shared/src/recurrence.ts` is the only place the rule is expanded (server and app agree): dates in the company timezone, same wall-clock time and length as the first meeting, monthly skips months without that day, cancelled dates still count towards `count`.
   - **Validation:** the first meeting must be one of the series' dates (a weekly series repeats on its own weekday), `until` at most ten years out, `count` 2–365, repeating all-day meetings last one day.
   - **Storage:** series rows live in the `series` partition of the `byYear` index with `seriesEndAt` (their last meeting's end, or `MAX_SAFE_INTEGER`). Every listing also queries that partition (`startAt < to`, `seriesEndAt > from`) and returns the series once; the client expands it (`expandEvents`, `occurrencesOf`). No table or index change.
   - **API:** `POST`/`PUT /calendar/events` take `recurrence` (`null` on an edit makes it a single meeting again); `DELETE /calendar/events/{id}?occurrence=YYYY-MM-DD` cancels one meeting of a series (organizer or admin); a plain `DELETE` removes the whole series. Edits apply to the whole series and drop cancelled dates the new rule no longer has.
   - **UI:** a "Repeat" menu (daily, every weekday, weekly on the start's day, monthly on its date, custom: every N days/weeks/months, weekdays, ends never/on/after N) in New meeting, Edit series and Schedule meeting (DMs). The calendar draws each meeting with ↻; its details offer **Cancel this meeting**, **Edit series** and **Delete series**; `?event=<id>` opens a series on its next meeting.
3. **Meeting cards in each invitee's DM:** every invitee of a meeting gets a card in their DM with the organizer, wherever it was made (`lib/meetingCards.ts`).
   - **Creating:** the event lists its cards (`cards: MeetingCardRef[]`) before they're posted. A DM that doesn't exist yet is created like `openDm` does; the new card's `message.new` makes clients reload their channel list.
   - **Editing:** rewrites every card in one transaction with the event (`saveWithCards`: a card whose message was deleted is left out and the rest retried). People dropped from the meeting see their card cancelled; newcomers get one.
   - **Deleting:** the whole meeting or series marks every card cancelled (it stays in the chat, struck through, without a button).
   - **Series cards:** a series' card shows the rule and its next meeting, and Join opens for each meeting. Join calls the other person of that DM, not the first participant.
   - **Infra:** the calendar Lambda gained `PutItem` and `UpdateItem` on `channels`.
4. **Calls that survive network drops (ICE restarts):** the call no longer hangs up when ICE goes `disconnected`.
   - **Signal:** `renegotiate` (`kind` offer/answer, `sdp`, `restart` number) is relayed like the other call signals. It never rings, never answers "unavailable" and isn't settling.
   - **Reconnecting:** at once on `disconnected`/`failed`, with "Reconnecting…" and a countdown over the call, the floating window and both pop-outs. The 30-second limit (`RECONNECT_TIMEOUT_MS`) counts from the drop; the call keeps its phase, timer, tracks, data channel and AI notes meanwhile.
   - **Restarts:** the caller restarts after 2 seconds (`disconnected` often heals by itself) or at once on `failed` or when its network or socket comes back: `restartIce()`, then `createOffer({ iceRestart: true })`.
   - **Re-sending:** an unanswered offer is re-sent (2, 4, 8 s) with its current SDP, which carries every candidate gathered so far, so candidates trickled while the other socket was down aren't lost. Queued restart signals replace each other while offline (`ws.send` key). A restart not back within 8 s is made again with fresh candidates.
   - **The callee** answers every restart offer (a re-sent offer gets the answer again, older ones are ignored) and makes one of its own when its own network or socket comes back.
   - **Both offering at once:** perfect negotiation settles it. The callee is polite and rolls back, the caller ignores the crossing offer.
   - **Recovery:** when a path still works, Chrome keeps ICE `connected` through a restart without an event, so the state is read once the restart is applied.
   - **Before the call ever connected,** a drop still fails after the 10-second grace period.
   - **No TURN yet:** a network that blocks direct connections (some carriers, strict firewalls) can't be restored, and the call ends after 30 s as before.

**Phase 34 acceptance criteria:**
- An invited guest signs in with the emailed temporary password, chooses their own on a screen that shows the rules and catches typos, and is in. A forgotten password can be reset by email, and Settings can change it.
- A weekly standup created in the calendar for three people shows on every weekday, puts a "Repeating meeting" card in each invitee's DM with Join on each standup, can have one standup cancelled without touching the rest, and deleting it marks the cards cancelled.
- Switching Wi-Fi off and on during a call shows "Reconnecting…" and the call comes back on its own. Staying offline for more than 30 seconds ends it.

### Phase 36 — Ghost unread badges, voice note speed, channel calls (mesh)

**Branch:** `feature/f36-calls-and-ux-fixes`

1. **Ghost unread badges (fixed):**
   - **The cause:** replies live in the channel's partition under `thread#<parentSk>#…` sort keys, which sort after every `<epoch>#…` key. `unreadCount` queried `sk > <read mark>` with no upper bound, so it counted every reply in the channel (newest first, up to the first one of yours) on every `channel.list`. Read marks are top-level keys and can never pass them, so badges came back after every reload or reconnect.
   - **Server fix:** `sk BETWEEN <mark>+"\0" AND "thread#"` counts top-level messages only, like history's range.
   - **Client fix:** the read marks already sent are forgotten when the socket reconnects, and the open channel's mark is sent again; a mark sent on a silently dead socket used to stay unsent forever.
   - **Thread replies** no longer raise the channel's badge (like Slack, and like the server's count).
2. **Voice note speed:** a button beside the player cycles 1× → 1.5× → 2× (`playbackRate`). The speed is remembered on the device (`slack.audio.playbackRate`), shared live by every player, and kept through a refreshed link (`defaultPlaybackRate`).
3. **Channel calls (mesh, up to 6):** a "room" per channel in the new `call-rooms` table (`channelId` key, TTL `expiresAt`), kept by the `call` Lambda. There is no new WebSocket route: the `call` action gains `join`, `leave` and `rooms`.
   - **Join:** `joinRoom` starts the room or takes a seat with a conditional write: `size(participants) < 6`, counting the seats it frees in the same write for connections no longer live. The seat records the joining connection and is noted on the connection row (`callRoom`) so `$disconnect` frees it. Everyone in the channel gets `call.room` (`started`/`joined`/`left`/`ended`); a seventh person gets `CALL_FULL`. Guests can't join (their routes are blocked).
   - **Signals:** offer, answer, ICE and `renegotiate` with `channelId` = the channel and `callId` = the room. They're accepted only between two people seated in the room, from the sender's seat connection, and delivered only to the receiver's seat connection (not their other tabs). Nothing rings.
   - **Mesh:** the newcomer offers a connection to everyone already in the room; the others only answer, so joins never cross. Each pair is a `PeerLink` with the DM calls' three transceivers, data channel and f34 reconnect logic (the smaller user id drives restarts, the other is polite). From 4 people, each video sender is held to 500 kbps.
   - **Client:** `GroupCallManager` (`lib/groupCall.ts`); DM calls stay on `CallManager`, untouched except that one call at a time is enforced both ways.
     - **Header:** Start a voice/video call, or, while one goes on, avatars and "Join · n".
     - **Call panel:** above the messages, a grid of everyone with mute and reconnecting state, or a shared screen on stage with tiles beside it.
     - **Elsewhere in the app:** a floating window; audio keeps playing.
     - **Notice:** a "X started a call in #proj · Join" notice for the channel's online people (and a bell entry, without sound).
     - **Leaving:** the last one out posts "📞 Call ended • mm:ss" in the channel.
     - **Socket reconnect:** the seat is kept by joining again with the room's id; pairs restart ICE as needed.
   - **Not yet:** AI notes and the pop-out window are for DM calls only.
4. **Meetings in channels:** the calendar form has "Post to a channel", and the composer's Schedule meeting works in channels too (invitees preselected to a private channel's members).
   - The card goes in the channel, written in the same transaction as the event; its Join opens the channel's call.
   - Invitees get no DM cards: the channel's card is kept through edits (who's invited doesn't matter for it) and is marked cancelled when the meeting is deleted.
   - DMs keep their rules (two people, timed).
5. **Infra:** the `call-rooms` table; the `call` Lambda may read/write it and scan it, read channel rows and update connection rows; `$disconnect` may update/delete room rows and read channel rows.

**Phase 36 acceptance criteria:**
- Reading a channel that has threads and reloading leaves no badge on it.
- A voice note plays at 2× after picking it once, also after a reload.
- In a project channel, three people start and join a call from the header (or the notice), see and hear each other, and the last to leave posts the call's length; a seventh person can't join.
- A meeting posted to a channel shows its card there, and Join on it opens the channel's call.

### Phase 35b — AI News app view (stateless TechCrunch proxy)

**Branch:** `feature/f35b-daily-ai-news`

1. **Backend:** `GET /news` on the HTTP API (JWT; guests get 403), served by its own `news` Lambda.
   - **Source:** the TechCrunch AI feed (`https://techcrunch.com/category/artificial-intelligence/feed/`), read with a 5 s timeout and a 3 MB cap. Anything that isn't an RSS feed is refused.
   - **Parsing:** done with `fast-xml-parser`. Each article is `{ title, link, snippet, pubDate, imageUrl }`, newest first, at most 15.
     - Titles and snippets are plain text with entities decoded.
     - Snippets are cut at a word near 220 characters, without WordPress's "The post … appeared first on" footer.
     - Links and images must be https.
   - **Image cascade:** the first source that has one wins.
     1. `media:content` that is an image (the widest);
     2. `media:thumbnail`;
     3. an image `enclosure`;
     4. the first `<img>` in `content:encoded`, then in `description`;
     5. otherwise `null`, and the card shows a placeholder.
   - **Caching:** HTTP APIs have no response cache of their own, so there are two layers:
     - **Lambda:** the parsed list stays in the warm container for 30 minutes.
     - **Browser:** the response carries `Cache-Control: public, max-age=<what's left of those 30 min>, stale-while-revalidate=600`.
     - **Feed down:** the last good list is served marked `stale` and retried after a minute. With no list yet, the response is 502.
   - **Stateless:** the Lambda has **no** DynamoDB, S3 or SSM permissions and no table env vars, only basic execution (logs). An infra test asserts this.
2. **Web:** "📰 AI News" under Apps in the sidebar (and in the mobile _More_ sheet), at `/app/news`.
   - **Data:** `GET /news` goes through the existing `request()` helper and a small zustand store, reused for 30 minutes without refetching.
   - **Layout:** the newest story is featured (image beside the text on wide screens), with the rest in a 1/2/3-column grid of cards (image, title, snippet, relative date with the full date on hover).
   - **States:** skeletons while loading, an error card with Try again, and a banner when the list is stale.
   - **Links:** every card is an `<a target="_blank" rel="noopener noreferrer">`. The desktop app opens it in the system browser.
3. **Infra:** the `NewsFn` Lambda and the `GET /news` route; nothing else changes.

**Phase 35b acceptance criteria:**
- `GET /news` answers 200 with 10–15 articles, most with an image, and a `cache-control` header; a second call within 30 minutes is served from the container (`fromCache` in the logs).
- The News Lambda's role has no data permissions, and no DynamoDB item is written.
- AI News in the sidebar shows the grid; clicking a card opens the article in a new tab.

### Phase 37 — Phone UI after Slack's mobile app (dark, purple)

**Branch:** `feature/f37-mobile-ui-revamp`. Phones only (below 768 px); the desktop layout and theme are untouched.

1. **Phone scope:** `lib/theme.ts` puts `phone` and `dark` on `<html>` on phones, whatever the theme preference; `index.html` does it before first paint.
   - **Width changes:** it follows them live (a rotation or a resized window).
   - **Exception:** the desktop app's `/call/pip` window isn't a phone.
   - **Settings:** the theme picker says phones are always dark.
2. **Tokens (`.phone` in `styles.css`):** `#1A1D21` background, `#222529` raised surfaces, `#F8F8F8` / `#ABABAD` text, `#2BAC76` green.
   - **Purple in two roles:** `primary` is split because no single purple works as both a fill under white text and readable text on `#1A1D21`.
     - **Fills:** `bg-primary` is `#611F69`, with white text through the new `on-primary`.
     - **Foreground:** `text-` / `border-` / `ring-` / `decoration-primary` use `--c-primary-fg`, lilac `#E3B0F0`. These are per-utility colours in `tailwind.config.js`.
   - **Desktop:** both values equal the teal there, so nothing changes.
3. **Shell (`ChatLayout` mobile branch, `MobileScreens.tsx`):**
   - **Tab bar:** Home, DMs, Activity and More in a floating rounded bar, Search in its own circle. The active tab is lilac on a pill.
   - **Keyboard:** the bar shows in conversations too, and folds away (height and opacity) while the keyboard is up. `useSoftKeyboard` counts the keyboard as up when a text field has focus on a touch screen, or when the visual viewport shrinks by more than 150 px.
   - **FAB:** the purple **+** on the Home, DMs and Activity tabs opens a sheet with New message, New channel and New task (pick a board, then the usual task form).
   - **Home header:** the workspace (opens More), recent conversations, and you with a status badge.
   - **Recent conversations:** `lib/recents.ts`, the last 15 channels and DMs opened, per account, on this device only. They are forgotten on sign-out.
   - **Shortcut cards:** Huddles (live channel calls, with a sheet to join), Activity (new alerts), Tasks and Calendar.
4. **Lists (`Sidebar` with `phone`):** Channels, Direct Messages and Apps as accordion sections. Folded state is remembered (`slack.phone.collapsed`).
   - **Section titles:** Channels › opens Search, Direct Messages › opens the DMs tab.
   - **Rows:** large rows; channels with `#` or 🔒; DMs with avatar and `StatusBadge` (green dot online, gray "z" away); apps with square tiles and an APP chip.
   - **Add rows:** faded "+ Add channel" and "+ Start a new message".
   - **Row options:** a long press (or right click) opens them as a sheet, instead of a ⋯ on every row. Keyboard users get a ⋯ when it has focus.
5. **Conversation (`PhoneChannel.tsx`):**
   - **Header:** a round back button, and a pill with the name and "N members • board • N in call" that opens the options sheet (details, add people, board, video call).
   - **🎧 button:** starts or joins the channel's mesh call (audio), shows the live count, and in DMs places a voice call.
   - **Intro:** "This is the very beginning of #channel" with _Add description_ (creator or admin) and _Add people_ (private channels, creator) pills.
   - **Composer:** a rounded pill. **+** opens a sheet with photo or file, emoji, schedule a meeting and secret. On the right, 🎙 until there's text, then a purple send button.

**Phase 37 acceptance criteria:**
- On a phone, the app is dark (`#1A1D21`) with purple accents even with the Light theme picked; on a computer, nothing changed.
- Home shows the workspace header, the shortcut cards and the three folding sections; a folded section stays folded after a reload.
- **+** opens New message / New channel / New task, and each one works.
- In a channel, the tab bar hides while typing and comes back after; 🎧 starts or joins the call; the history button lists the channels just opened.

### Phase 37b — One dark theme and glass (web, phones, desktop app)

**Branch:** `feature/f37b-desktop-glass`

1. **One theme:** Phase 37's phone palette is now the only one, on `:root`.
   - **Colours:** `#1A1D21` / `#222529` surfaces, `#F8F8F8` / `#ABABAD` text, purple `#611F69` fills with white `on-primary` text, lilac `#E3B0F0` foreground (`--c-primary-fg`), and sky blue kept for others' avatars and unread counts.
   - **Removed:** the light theme, the teal, the Light/Dark/System setting (Settings, guest header), and `slack.theme`, which is cleared on load.
   - **Static `dark`:** `<html class="dark">` is set in `index.html`, with theme-color and the manifest at `#1A1D21`.
2. **Glass (`styles.css`):** CSS `backdrop-filter` only blurs what's inside the page.
   - **`.glass`:** sidebar, channel/News/AI Notes headers, phone tab bar. It is `rgb(26 29 33 / .6)` with `blur(20px) saturate(140%)`, a `white/10` edge and a 1 px inner highlight.
   - **`.glass-strong`:** modals and sheets, the quick switcher, menus, the emoji picker, notifications, toasts and call cards. It is `/.78` with `blur(24px)` and a soft drop shadow.
   - **Fallbacks:** without `backdrop-filter`, or with `prefers-reduced-transparency: reduce`, both are solid and the ambient layer is off.
   - **Ambient background (web):** a fixed `body::before` with four very soft radial gradients (purple top-left, Slack blue bottom-right, plum top-right, faint cyan bottom-left). There is no blur filter and no `background-attachment: fixed`.
   - **Layout:** the app shell is transparent; the content pane (`main`) stays solid, like macOS apps.
   - **Scroll under:** the desktop channel header floats (`absolute`) over the conversation, which gets a `--list-inset` top padding and scrolls beneath it.
     - When there's an archived note or an ongoing call, a `peer pt-14 empty:pt-0` stack holds them under the header instead.
     - The thread and board panes start under the header too.
     - News and AI Notes do the same on desktop.
3. **Desktop app (Tauri, 0.2.0):** CSS can't blur the desktop, so real glass comes from the OS.
   - **macOS:** vibrancy (`UnderWindowBackground`).
   - **Windows 11 (build ≥ 22000):** `MicaDark`.
   - **Windows 10 and Linux:** none, because Acrylic lags on drag/resize and Linux has no blur. They keep an opaque window with a `#1A1D21` background (no white flash).
   - **Window:** the main window has a dark theme and is transparent only with glass.
   - **Config:** `tauri.conf.json` has `transparent: true`, `theme: Dark` and `macOSPrivateApi: true`; Cargo has the `macos-private-api` feature (fine outside the Mac App Store) and `windows-version` for the Windows 11 check.
   - **Telling the site:** an initialization script sets `window.__MINDFULTECH_GLASS__` (`"vibrancy"`, `"mica"` or `null`) before the site runs. Only then does the site add `html.native-glass`, which makes `html`/`body` transparent and drops the ambient layer.
     - **Safe in any order:** browsers, older desktop apps, Windows 10 and Linux never get a see-through page, so the web can ship first.
     - **Call window:** the PiP window has no script and stays opaque.

**Phase 37b acceptance criteria:**
- The web app is dark with purple accents on every device; Settings has no theme choice.
- On a computer, the sidebar and the channel header are translucent; messages scrolling under the header are blurred; dialogs and menus are glass.
- "Reduce transparency" in the OS makes them solid.
- The 0.2.0 desktop app on macOS and Windows 11 shows the blurred desktop through the sidebar; on Windows 10 it looks like the web app (solid).

### Phase 38 — Pinned conversations, pinned messages, Files & Links

**Branch:** `feature/f38-pins-and-media`

1. **Pinned conversations:** the per-person `pinned` list on the `users` row (the existing `user` → `pin` action, synced as `user.prefs`), now for channels too, up to `MAX_PINNED_CHATS` = 30.
   - **Pinned section:** at the top of the desktop sidebar and of phone Home, in pin order. Pinned conversations leave their usual section; the phone DMs tab still lists every DM.
   - **Pin/Unpin:** in the row menu (desktop right-click opens it), the header's ⋯ menu, and the phone options sheet.
   - **Over the limit:** the client says so instead of letting the server drop the oldest pin.
2. **Index table `channel-media`** (`channelId` + `sk`):
   - **Rows:**
     - `file#<createdAt>#<messageId>#<n>`: the attachment, stored without URLs.
     - `link#<createdAt>#<messageId>#<n>`: the URL, its domain and a snippet.
     - `pin#<pinnedAt>#<messageId>`: a pointer.
     - Every row also carries `messageSk`, `parentSk` for replies, `userId` and `createdAt`.
   - **Keys** are rebuilt from the message itself, by `@mindfultech/shared` `media.ts`, which the backend and the backfill share.
   - **Link detection:** `extractLinks` uses the web's own pattern (`URL_PATTERN`, now in shared), ignores code, dedupes, and keeps at most 10 per message.
   - **Writes:**
     - **Send:** a message with files or links is stored in one transaction with its rows (replies too).
     - **Edit:** rewrites its link rows (`ALL_OLD` gives the old text).
     - **Delete:** deletion and tombstones remove its rows and its pin, lower `pinCount` and announce the unpin.
     - **Deleting a conversation** removes its rows.
     - **Never indexed:** secrets, cards, deleted messages.
3. **Pinned messages:** `pinnedAt`/`pinnedBy` on the message and `pinCount` on the channel.
   - **WebSocket action `pin`** (own Lambda): any member can pin, never secrets or deleted messages, never in archived channels, up to `MAX_PINS_PER_CHANNEL` = 100.
     - **One transaction:** the message fields, the pin row, and `pinCount` (with the limit as a condition).
     - **Broadcast:** `message.pinned` (with the new count) goes to the channel's audience. There is no post in the channel.
   - **Web:**
     - **Pin to channel / Unpin** in the hover toolbar and the context menu.
     - **"Pinned by X"** label on the message.
     - **Header 📌 with the count** (desktop), or **Pinned messages** in the phone sheet, opens the panel.
     - **Jump to message:** the list loads older pages until the message is there (up to `MAX_JUMP_MESSAGES` = 2,000), scrolls to it and highlights it. A reply jumps to its parent and opens the thread.
4. **Files & Links:** `GET /channels/{id}/files|links?cursor=` returns 30 rows per page, newest first, with an opaque cursor that only works for that conversation and kind. Images come back signed like history. `GET /channels/{id}/pins` reads the pinned messages as they are now (BatchGetItem). All three are on the messages Lambda: members only, never guests.
   - **Details tabs:** About · Members · Files & Links, for channels and DMs (DMs have no About).
   - **Members:** a private channel's or DM's members, or everyone for a public one; click someone to message them.
   - **Files:** images open in the Lightbox, PDFs in the viewer, anything else in a tab.
   - **Links:** open in a new tab (`noopener noreferrer`), or the system browser in the desktop app.
5. **Backfill:** `pnpm --filter infra backfill-media <stage> [--apply]`. One scan of `messages`, filtered to files, "http" or pins; writes the very same rows; idempotent. Run once per stage after deploying.

**Phase 38 acceptance criteria:**
- Pinning a channel and a DM puts them in Pinned at the top (desktop and phone), out of their sections, on every device.
- Pinning a message shows "Pinned by …" and the 📌 count to everyone at once.
- The Pinned panel lists it; **Jump to message** on an old pin scrolls back to it and highlights it.
- A conversation's Files & Links lists its files and links newest first, pages with **Show more**, opens images, PDFs and links, and jumps to the message.
- After the backfill, files and links from before the deploy are there too.

### Phase 39 — Optimistic outbox: send without waiting

**Branch:** `feature/f39-optimistic-queue`. Web only: the `message` action already had `clientId`, which the server stores, dedupes on and echoes in `message.new`.

1. **Non-blocking composer:** files start uploading when attached (`startUpload` → `UploadTask`); **Send** never waits for them. It clears the text and the chips at once and hands the message to the outbox. Voice notes go the same way (no more "sending" state on the recording bar).
2. **Outbox (`lib/outbox.ts`):** the pending message shows at once (`status: "pending"`, `opacity-70`, "Sending…") with its files from local `URL.createObjectURL` copies and a progress bar. One lane per conversation (a thread's replies are their own lane). Uploads run in parallel, but a lane sends **strictly in order**: a message goes out only once its files are up **and** the previous message of the lane is confirmed (`message.new`) or has failed. Waiting for the confirmation, not just the frame, keeps the server's order, since two frames on one socket can reach two Lambdas at once.
3. **Failure:** an upload error, or no confirmation within 15 s, turns it `failed`: "Failed to send · Click to retry", and the lane goes on. Retry keeps the `clientId` (the server ignores one it already stored), re-uploads only the files that failed and queues it at the end of its lane.
4. **Reconciliation without flicker:** `message.new` replaces the pending copy as before (`mergeMessages` by `clientId`). The confirmed image starts from the local copy, registered under its S3 key (and thumbnail's). It swaps to the signed URL only once that image has loaded, then frees the local copy (60 kept at most).
5. **Edge cases:** leaving the page with something on its way asks first (`beforeunload`, not in the desktop app, whose close only hides the window). Sign-out drops the outbox and frees every local copy. Pending copies are never saved to the offline cache.

**Phase 39 acceptance criteria:**
- Sending two images and a text back to back takes no waiting: the composer is empty and usable at once, and three faded "Sending…" messages show in order with the images visible.
- On a slow connection nothing goes out before the first image is up; the server stores them in the order sent.
- A confirmed image doesn't blink.
- A failed upload shows "Failed to send · Click to retry" while the next message still goes out; Retry sends it.

### Phase 40 — "Wispr Flow" call notes: recording, polished minutes, private Q&A

**Branch:** `feature/f39-wispr-flow` (named before the phase number was settled). Call notes only (1:1 calls); cards from before Phase 40 are left as they are. No external speech-to-text: the browser's `SpeechRecognition` plus `MediaRecorder`.

1. **Capture (web):**
   - Speech recognition is always `es-EC` (`SPEECH_LANG`): with an English browser's `en-US`, Spanish speech and background noise came out as random English words.
   - The caller (who submits the notes) records both voices while notes are on (`lib/callRecorder.ts`): the mic and the remote audio mixed with Web Audio into `MediaRecorder`, Opus at 32 kbps (`audio/mp4` on Safari). It pauses while notes are off, follows a new microphone, and the notice tells both people the call is recorded.
   - On hang-up the transcript goes out at once (`POST /calls/summary`, as before). The recording uploads in the background (presign + PUT, the attachment pipeline, under `attachments/<dm>/`), then `PUT /calls/{callId}/audio` attaches it to the card (`message.updated`). No card, no recording.
2. **Storage:** a call's full notes can't ride on the card (cards travel in history pages over the WebSocket, 128 KB a frame), so `note-details` (`callId` + `sk`) holds:
   - `raw`: the `[mm:ss] Name: text` transcript, the card's place and the participants (who may read any of it), written in the same transaction as the card, never overwritten (`attribute_not_exists(callId)`, 409);
   - `polished`: the minutes;
   - `qa#<userId>#<askedAt>`: one question and its answer, only ever read back for that user.
   The card keeps the summary and gains `details: true` and `audio: {key, contentType, size, durationMs}`. Deleting the card deletes the rows and the recording.
3. **Editor (worker):** Claude Haiku 5.5 as an "intelligent dictation editor". One streamed request (`max_tokens` 64,000, effort `low`, worker 15 min) returns `<polished>` (the whole conversation as clean minutes: recognition errors fixed, fillers gone, 100% of the substance kept, `[inaudible]` rather than guesses) and `<summary>` (the Phase 28 instruction verbatim, so Send to Board still finds the action items). The worker reads the transcript from `raw` (the async job stays small) and settles the card field by field, so a recording attached meanwhile stays.
4. **Questions:** `POST /notes/{callId}/ask {question}` (≤ 1,000 characters, 30 per person per note). Haiku 5.5 answers from the minutes only: they sit in a `<context>` block of the system prompt (cached), the asker's last 10 questions are the conversation so far, effort `low`, 2,048 tokens, one try within API Gateway's 30 s. `GET /notes/{callId}` returns the transcript, the minutes and only the caller's own questions.
5. **Card:** the summary (and Send to Board) as before, with the recording's player (speed control as voice messages). **Open full notes** loads the minutes as the main content, **View original transcript**, and "Ask a question about this note…" with your own thread ("Only you see these").

**Phase 40 acceptance criteria:**
- With an English browser, a Spanish call is transcribed in Spanish.
- After a call with notes, the card gets a recording that plays both voices, only for the time notes were on.
- **Open full notes** shows polished minutes with every fact of the call, and the raw transcript one click away.
- A question is answered from the minutes; "something not in the call" gets "the notes don't say". The other person never sees your questions.
- Deleting the card removes its transcript, minutes, questions and recording.

### Urgent — Secrets: 24-hour TTL, credential auto-detection, per-part copy

**Branch:** `feature/urgent-secret-autodetect`.

1. **TTL:** `SECRET_TTL_MS` is 24 hours. `secretExpiresAt()` caps every secret at `createdAt + 24h`, so secrets stored with the old week-long `expiresAt` are hidden at 24 hours by `isExpired` (history's server-side filter and the list's). `pnpm --filter infra shorten-secret-ttl <stage> [--apply]` brings their stored TTL down too (conditional on the TTL read), so DynamoDB deletes them on the new schedule.
2. **Auto-detection (`apps/web/src/lib/credentials.ts`):** `detectCredentials(text)` is true for:
   - an email, then whitespace or a line break, then a password-looking value;
   - a common username (`admin`, `root`, `user`, `usuario`, `postgres`…), then a password-looking value;
   - a keyword (`contraseña`, `password`, `pwd`, `clave`, `pass`, `token`, `api key`…) followed by a password-looking value, or by `:`/`=` and a value that ends its line;
   - a message that is one high-entropy string (8+ characters, lowercase plus two of uppercase/digits/symbols and ≥ 2.5 bits per character, or 20+ characters of two kinds with ≥ 3.5 bits: API keys);
   - a URL with a login (`scheme://user:pass@host`).
   URLs, emails, mentions, hashtags, file names, versions, issue keys, identifiers and numbers never count. Ordinary sentences with a keyword ("the password is wrong") don't either: a false positive would hide someone's message and delete it a day later. In the composer a match shows "Looks like a password: it will be sent as a secret", with **Send as normal text**; on send the message goes out with `isSecret` and a toast says so. Not for files, thread replies (secrets can't be either) or slash commands.
3. **Per-part copy:** `secretParts(text)` splits a revealed secret into lines, "Label: value" lines by label, and 2–3-token lines with an email, username or password per token (labelled Email / User / Password). Each part has its own Copy button (✓ for a moment); Copy all stays. A single value shows as before.

### Phase 41 — AI News dashboard: four sources, structured insights

**Branch:** `feature/ui-ux-polish`

1. **Sources:** `NEWS_FEEDS` lists the sources: TechCrunch (AI), VentureBeat (AI feed, then
   FeedBurner), The Verge (Atom; only its AI stories) and InfoQ (AI/ML). They're read at once with
   4 s each. The parser reads RSS 2.0, RSS 1.0 and Atom, skips a malformed item, and keeps the
   complete stories of a feed that was cut off. The merge is newest first, by link or title once,
   at most 8 per source and 24 in all, each story carrying its `sourceName`. A source that's down
   is logged and left out, and a list missing one is kept 5 minutes instead of 30.
2. **Insights as JSON:** the worker asks Haiku 5.5 for `{stories, trends, takeaways}` with
   `output_config.format` (a JSON schema). Stories are picked by their number in the list, then
   joined to the feed's link, thumbnail, source and date. The result is checked with zod: picks out
   of range or repeated are dropped and over-long text is cut. The row keeps `storyCount`, `stories`
   (headline, summary, `thumbnailUrl`, `sourceName`…), `trends` (`topic`, `text` with `**marks**`)
   and `takeaways` (`lead`, `body`). A row from before this phase is answered as none.
3. **Dashboard:** `NewsDashboard` (presentational, from the design's `AI News Dashboard.dc.html`)
   is fed by `NewsView`. Its sections are the header (Spanish date, story count, Refresh news), Lo
   esencial (2×2 glass cards), Tendencias, the Qué significa para MindfulTech callout (glow) and
   Más historias. Without an analysis it shows the newest four stories, and the callout says when
   the analysis comes. "Refresh news" (`POST /news/refresh`) reads the feeds and starts a new
   analysis at once: a conditional write on a lock row (`feed = "news-refresh"`) lets members
   start one every 5 minutes, admins any time. The morning run is at 06:00 (11:00 UTC).

### Phase 42 — Omni-search and scroll anchoring

**Branch:** `feature/omni-search-and-scroll`

1. **Scroll anchoring:** the virtualizer compensated size changes above the viewport only when
   scrolling down, so reading history (scrolling up) jumped 72 px a page. There were two causes:
   the loading line inside row 0, and row 0's date line vanishing once older same-day messages
   arrived. Now `shouldAdjustScrollPositionOnItemSizeChange` compensates every row that starts
   above the viewport, in both directions. The library defers the write during iOS momentum
   scrolling. "Loading earlier messages…" is an overlay pill.
2. **Index:** `messages` has a stream (`NEW_AND_OLD_IMAGES`). `search-indexer` diffs each change's
   terms (`messageSearchTerms`: text, file names, a meeting's title, an AI notes summary; accent-
   and case-folded, words of 2+ letters minus EN/ES stop words; never secrets or deleted
   messages) and writes or deletes rows in `message-search` (`channelId`, `sk` =
   `<term>#<message sk>`). This covers every writer (send, edit, cards, delete, tombstone).
   `backfill-search` indexes the history.
3. **Search:** `GET /search?q=&channelId?` (guests refused) scans the channels (< 50) for the ones
   the caller sees. It then runs one `begins_with(sk, <longest term>)` query per conversation
   (newest first, 200 rows) and reads the newest 100 candidates in one BatchGet. It keeps those
   whose words start with every term and returns 30, each with a snippet and highlight ranges.
4. **UI:** `OmniSearch` replaces the quick switcher on Ctrl/Cmd+K and the sidebar's Search…
   button. It shows conversations first (instant), then messages (`createMessageSearch`: 300 ms
   debounce, stale answers dropped, recent queries cached). Arrow keys and Enter work, and a
   message opens through `chat.jumpTo`, which loads older pages, highlights it, and opens the
   thread for a reply. The phones' Search tab shows the same message results.

### Phase 56 — AI Tech Radar

**Branch:** `feature/ai-tech-radar`

A ThoughtWorks-style radar for the AI and software engineering stack, under APPS as **AI Radar** (lucide `Radar` icon).

1. **Data model:** one DynamoDB table `slack-<stage>-tech-radar` (`pk` + `id`) holds two entities: blips (`pk` "BLIP": `id` = the name's key, `name`, `quadrant` Models/Frameworks/Infrastructure/DevTools, `ring` Adopt/Trial/Assess/Hold, `description` = our stance, `previousRing` + `movedAt` for movement, `link`, `meta` free key→values, `createdAt`/`updatedAt`/`updatedBy`) and the scanner's proposals (`pk` "PROPOSAL": add/move, rationale, source story, status pending/applied/dismissed). `meta.modelId` on Models blips is the hook Phase 2's LLM-Stats dashboard will key live figures off; the panel already shows the placeholder.
2. **Endpoints** (`backend/src/handlers/radar.ts`, JWT, team only — guests see nothing): `GET /radar` (blips, pending proposals, last scan); admins: `POST /radar/blips`, `PUT /radar/blips/{id}` (a new ring records the move), `DELETE /radar/blips/{id}`, `POST /radar/proposals/{id}/apply|dismiss`, `POST /radar/scan`.
3. **Daily scan** (`radar-scan-worker`, EventBridge 06:30 Ecuador, after AI Insights; also an admin's "Scan now"): the day's AI news (`readAllSources`) and the radar go to Claude Haiku 5.5 on Bedrock with a JSON schema; **new technologies are added to Assess at once** (owned by `ai`, with the rationale kept as an applied proposal), **moves become proposals** a person applies or dismisses (only the team knows what it shipped; the model may never propose Adopt). Duplicates by name key, no-op moves and already-pending proposals are dropped; at most 4 adds and 6 moves per run; resolved proposals are pruned after 30 days.
4. **UI** (`RadarView`, dark glassmorphism): an SVG radar with the four quadrant wedges and four rings (pure geometry in `lib/radar.ts`: blips placed inside their sector from a hash of their id, overlaps resolved on a golden-angle spiral; unit-tested), numbered blips, **triangles for recent moves** (tip toward the centre = inward), hover tooltip, click → side panel (stance, ring meaning, move history, link, meta, LLM-Stats hook; admins: Move-to buttons, Edit, Remove). Admins **drag a blip onto another ring** to move it (the ring lights up; optimistic, reverted if refused). A **List view** toggle (quadrant → ring → numbered rows, with a ring select for admins) for accessibility. A **Proposals** panel with Apply/Dismiss; "Add" opens the blip modal (name, quadrant, ring, stance, link, Model ID on Models).

**Phase 56 acceptance criteria:** AI Radar appears under APPS; the radar shows the four quadrants and rings with numbered blips and movement triangles; hovering/clicking a blip shows the stance; an admin can drag a blip to another ring and the change persists; the list view mirrors the chart; a scan adds new technologies to Assess and files moves under Proposals.

### Phase 61 — Image gallery (sparse index + MediaViewer)

**Branch:** `feature/image-lightbox-gallery`

1. **Sparse GSI** `byImage` on `slack-<stage>-messages`: partition `channelId`, sort `imageAt` = `<epochMs, 13 digits>#<messageId>` (`imageAtOf` in @mindfultech/shared `gallery.ts`). Only messages with an image attachment carry `imageAt` (never secrets, cards or deleted messages), so text messages are never in the index. Projection INCLUDE `messageId, userId, createdAt, attachments`. The table's own `sk` can't order the gallery (replies are `thread#…` and sort after every top-level message); `imageAt` orders them by time.
2. **Writes:** `storedMessage()` adds `imageAt` to every new message with an image (top-level and replies, in the same Put/transaction); `toWireMessage` strips it; a tombstone `REMOVE`s it; a hard delete drops the row (and its index entry) with it.
3. **Backfill:** `pnpm --filter infra backfill-images <stage> [--apply]` gives `imageAt` to older image messages (scan filtered to attachments without `imageAt`; conditional UpdateItem that skips rows deleted since). Idempotent.
4. **Endpoint** `GET /channels/{channelId}/media?around=<imageAt>&key=<attachment key>` (messages Lambda, JWT, `readableChannel` access rules): two Queries of the index only, `imageAt < around` (newest first, Limit 15) and `imageAt >= around` (Limit 16), flattened to images and trimmed to 15 before + the image + 15 after, with `hasOlder`/`hasNewer`; at most 31 index items read. URLs signed on the way out.
5. **Viewer** (`MediaViewer.tsx` on the existing zoomable `Lightbox`): the clicked image renders at once, the window arrives in the background, glass `ChevronLeft`/`ChevronRight` arrows, `X` close and an `n / total` counter; `ArrowLeft`/`ArrowRight`/`Escape` on `window` (capture), removed on unmount; a tap beside the picture closes. Reaching an end while the server says there are more fetches the next window past it.

**Phase 61 acceptance criteria:** clicking an image opens it immediately; the arrows and keys step through up to 15 images on each side; the endpoint queries only the `byImage` index; text messages never enter it; a deleted placeholder leaves it.

---

### Phase 60 — Radar Discovery Engine

**Branch:** `feature/radar-discovery-engine`

New, trending technologies for the radar's **Proposals** panel, waiting for an admin.

1. **Lambda** `radar-discovery-engine` (`backend/src/handlers/radar-discovery-engine.ts`, 3 min), run by the EventBridge rule `slack-<stage>-radar-discovery` daily at **06:00 UTC** (one retry), and on demand: an admin's "Scan now" (`POST /radar/scan` starts both scanners) or `aws lambda invoke`.
2. **Sensors** (`backend/src/lib/radarDiscovery.ts`): the AI news stored in the last 24 hours (the `news-insights` rows whose `generatedAt` is within the window: every article title, with the analysis' summary where it picked the story out) and Hacker News' top 30 stories (the public Firebase API: `topstories.json`, then each `item/{id}.json` in parallel, 5 s each; jobs, dead stories and failed items are skipped; non-https links fall back to the HN thread). One source failing is logged and the run goes on with the other; none at all throws.
3. **Haiku** (Claude Haiku 5.5 on Bedrock, structured outputs): the strict system prompt ("Analyze this daily tech data. Extract only NEW or trending AI models, software frameworks, developer tools, or infrastructure. Ignore corporate news or gossip…"), `{ technologies: [{ name, quadrant, description, signal }] }`, the numbered headlines in `<signals>` and the names the radar knows in `<known>` (both data, never instructions).
4. **Sync:** each technology is checked against the blips and the add proposals that weren't accepted (pending, or rejected in the last 30 days) with `similarTechNames` (shared: same name key, same name without versions/packaging — "Claude Opus 5.5" ≈ "Claude Opus", "Next.js" ≈ "NextJS" — or one typo apart), and must be valid as a blip. New ones become **pending add proposals for Assess** (`origin` "discovery", the headline as the source), at most 8 per run, with the id `discovery-<day>-<name key>` written conditionally so a retry duplicates nothing. The run is recorded in `SCAN/discovery` (`lastDiscoveryAt` in `GET /radar`).
5. **News scan:** its new technologies are now pending proposals too (`origin` "news-scan", `meta.modelId` kept for Accept), not added on their own; its add dedupe uses the same similar-name check.
6. **UI:** the Proposals panel shows the description, where it came from (Discovery / News scan) and the reason; admins **Accept** (adds it to Assess, or makes the move) or **Reject** (it leaves the panel; the row is kept 30 days so it isn't proposed again).
7. **IAM:** the engine may `Query`/`PutItem` the tech-radar table, `Query` news-insights and invoke Haiku; it never writes a blip. The radar endpoint may invoke it.

**Phase 60 acceptance criteria:** the daily rule invokes the engine; with mocked Hacker News and news rows it files only technologies the radar doesn't know (by a similar name) as pending proposals; Accept puts one in Assess and Reject removes it from the panel; a retried run writes no duplicates.

---

### Phase 44 — AI Skills marketplace

**Branch:** `feature/ai-skills-marketplace`

1. **Contract (`shared/skills.ts`):** the types and limits (Claude Code's 64-character name and
   1,024-character description), the request schemas, a `SKILL.md` frontmatter reader and writer,
   slugs, GitHub URL parsing, and `installCommand` (bash/PowerShell, project/global; GitHub
   skills are cloned; team skills are written file by file: heredocs in bash, here-strings with
   BOM-less `WriteAllText` in PowerShell).
2. **Storage:** the `skills` table holds, per skill, `meta` (everything but the companion files,
   `SKILL.md` included; what `GET /skills` scans) and one `file#<path>` item per file, so a large
   skill (Cloudflare's is 326 KB) stays far from the 400 KB item limit. Files are written first and
   `meta` last. `_catalog`/`seed#<id>` marks the built-in skill as added once.
3. **Endpoints (`skills` Lambda, 30 s):**
   - `GET /skills` (adds the seed on first read), `GET /skills/{id}`.
   - `POST /skills`: a team skill. The frontmatter wins, and its `name` is normalized to a slug.
     Edits are for the author or an admin, and the slug must be unique.
   - `DELETE /skills/{id}`: the author or an admin; only an admin for the seed.
   - `POST /skills/import-github`: two API calls (the commit SHA and the recursive tree), then raw
     files; the skill is the named folder, else the root, else the only `SKILL.md`. Binary,
     oversized and hidden files are skipped, and the root licence goes along. The id is a hash of
     the repository folder, so a re-import syncs. `preview` doesn't save.
   - `POST /skills/generate`: Haiku 5.5 at low effort (4,000 tokens, `<skill_md>`), with the
     frontmatter checked and normalized. Nothing is saved.
   - `GET /skills/{id}/download`: a zip with `<slug>/…` from a dependency-free writer (deflate,
     CRC-32), base64 through API Gateway.

   GitHub token: `GITHUB_TOKEN` or the optional SecureString `/slack/<stage>/github-token`.
4. **Web:** `SkillsView` (the header, search, pills and glass cards), `SkillDetail` (a drawer with
   Vista previa, Archivos and Inicializar), `ImportSkillModal` and `CreateSkillModal`
   (Generar con IA, upload, companion files). The sidebar, phone tiles and More sheet use the
   Lucide `puzzle` icon through the shared `Icon`.
5. **Desktop (0.3.0):** `install_skill(slug, files)` validates the slug and every path, writes
   into a staging folder and swaps it in at `~/.claude/skills/<slug>/`. It's declared in the app
   manifest and granted by `allow-install-skill`.

### Phase 43 — OpenAI Whisper and private audio

**Branch:** `feature/openai-whisper-integration`

1. **Clips:** while notes are on, the caller's app records each voice on its own (`VoiceClipRecorder`:
   its microphone, not while muted; the remote audio track). Each clip is a fresh MediaRecorder file
   (Opus, 32 kbps) of `NOTES_CLIP_MS` (4 min, about 1 MB, under Lambda's 6 MB request limit and
   Whisper's 25 MB). An AnalyserNode drops clips with under 0.8 s of speech. Clips go one after
   another to `POST /calls/{callId}/clips?channelId&speaker&startedAt&durationMs` as the raw body,
   with two retries. Leaving the page while one is pending asks first.
2. **Whisper:** `call-transcribe` (its own Lambda, the only one with the key: `OPENAI_API_KEY`, else
   the SecureString `/slack/<stage>/openai-api-key`) checks the DM, the speaker, the size and type,
   and that the notes weren't requested yet. It counts the clip (`clips` row, at most
   `MAX_NOTES_CLIPS`, bound to the conversation) and sends it from memory to
   `audio.transcriptions.create` (`whisper-1`, `es`, `WHISPER_PROMPT`, `verbose_json`). It drops
   silent segments (`no_speech_prob` > 0.6 with `avg_logprob` < -1), repetition loops
   (`compression_ratio` > 2.4), subtitle credits ("Amara.org", "Gracias por ver el video"), the
   prompt read back and repeats. It stores `clip#<startedAt>#<speaker>` with timed lines (TTL a
   week). Nothing is written to S3 or `/tmp`.
3. **Summary:** `POST /calls/summary` with `source: "whisper"` builds the transcript from the call's
   clip rows (this DM, its people, time order, first 120,000 characters) into the `raw` row, with
   `keepAudio`. The worker is unchanged (Haiku 5.5). Its system prompt now says the transcript is
   Whisper's and that English technical terms stay in English. `segments` is still accepted from
   older apps.
4. **Consent:** `{type:"backup", keep, at}` on the data channel syncs **Guardar audio original
   como respaldo** (default off; the newer choice wins). Only while it's on does the caller record
   the mixed call (Phase 40's `CallRecorder`), uploaded and attached after the notes. Turning it
   off drops what was recorded, and `PUT /calls/{callId}/audio` refuses audio for Whisper notes
   unless `keepAudio`. `AiNotesCard` shows the player only when `aiNotes.audio` exists. The Web
   Speech `Transcriber` is gone, and older apps' `transcript` messages are ignored.

### Phase 35 (planned) — Customer channels (guest access to shared channels)

Deferred from Phase 34: it moves the guest security boundary, so it gets its own phase and tests. Today guests are boards-only. They're blocked from every WebSocket action but `ping`, `presign` and `user` (`GUEST_ROUTES`), receive only `board.*` events (`guestMayReceive`), and see only board co-members. Needed:
1. **Data:** a "shared with customers" flag on channels, guest membership rows, and an invite flow from channel settings.
2. **Fix first:** `isChannelMember` treats public channels as open to anyone, which must exclude guests.
3. **Server:** the channel actions guests may use (send, edit, delete, react, typing, history, threads), each checked against membership. Event delivery, uploads (`presign`), search, notifications and pushes scoped to the guest's channels.
4. **UI:** a guest view with only their shared channels and boards, and an "External" badge on guests' messages.

---

### PHASE 7 (optional) — Desktop app with Tauri

**Branch:** `feature/f7-tauri` (starts from `main` after v0.2.0).

**Instructions for Opus:**

1. `apps/desktop` with Tauri 2: a single window that loads `https://slack.mindfultech.ec` (config `app.windows[0].url`), size 1200×800, title "MindfulTech Slack". **No** second frontend.
2. Plugins: `tauri-plugin-notification` (native notification when `message.new` arrives and the window is not focused — the web frontend detects `window.__TAURI__` and uses it; if it does not exist, it uses the browser Notification API), `tauri-plugin-autostart`. System tray with "Open" and "Quit"; closing the window hides it instead of quitting.
3. `.github/workflows/desktop.yml`: on tag `v*`, `macos-latest` + `windows-latest` matrix, `tauri-apps/tauri-action` publishes the `.dmg` and `.msi` as release assets. No code signing for now (document the Gatekeeper/SmartScreen warning in the README).
4. Dock/taskbar badge and Cmd/Ctrl+F are left for v0.2.

**F7 acceptance criterion:** the release's `.dmg` and `.msi` open the app, show the login and receive a native notification with the window in the background.

---

## 5. Tomorrow's wrap-up checklist

- [ ] `main` = `v0.1.0`, protected, CI and deploy green
- [ ] A single `SlackProd` stack; `SlackDev` destroyed
- [ ] Two users created in Cognito, both have signed in from their own computer
- [ ] 30-min manual test done, issues opened with the `v0.2` label
- [ ] README verified by the person who did **not** write the code
- [ ] Carlos checks Cost Explorer filtered by `project=slack` (should show cents)


---

## 6. WhatsApp integration (Integración WhatsApp)

> **Status: approved by René on 2026-12-11 (decisions in 6.1). RC-0 and RC-1 done, RC-2, RC-3 and RC-4 built.**
> Branch: `feature/whatsapp-integration`.

**WhatsApp as a remote control for this app.** Carlos and René look at WhatsApp more than at the app. So what they would get as a push notification also arrives in their WhatsApp, in one chat with the company's number, and what they answer there is posted in the right channel or DM, under their own name.

Not in this section: WhatsApp as an inbox for customers. That exists (6.0) and its next steps are parked (6.9).

### 6.0 Where we start (Phase 83, already on `main` and in production)

Phase 83 (PR #103) built a customer inbox: someone who writes to our number becomes a private channel, and the team answers from the app. The remote control reuses its plumbing and leaves its behaviour as it is.

| Piece | Exists | Reused for the remote control |
|---|---|---|
| Route `ANY /webhooks/whatsapp` on the HTTP API, public, output `WhatsAppWebhookUrl` | Yes | As is |
| `whatsapp-webhook`: `GET` verify token, `POST` `X-Hub-Signature-256` over the raw body (401 if invalid), answers 200 at once and starts the worker asynchronously | Yes | As is; secrets move to SSM (D5) |
| `whatsapp-worker`: parses `messages[]` and `statuses[]`, posts each message once | Yes | Gains the remote flow and the notification sender |
| Deduplication by `wamid` (`msg#<wamid>`, conditional put, TTL 7 days) | Yes | As is |
| `out#<wamid>` rows: which of our messages a sent `wamid` is | Yes | Reused as the routing table for replies |
| Graph API client (`backend/src/lib/meta.ts`): token in the header, cut out of error text, 10 s timeout | Yes | As is; `v23.0` → `v25.0` |
| Number, on/off switch and members as SSM parameters, cached 5 min outside the handler | Yes | As is, plus one parameter |
| Secrets in Secrets Manager | Yes | WhatsApp's three move to SSM SecureString (D5); Instagram's token stays for now |

### 6.1 Decisions (approved 2026-12-11)

**D1. Scope.** Remote control now. The customer inbox stays exactly as it runs today for any number that isn't Carlos's or René's, with no new work on it.

**D2. What reaches WhatsApp.** The same rule as push notifications (`pushRecipients`), and only while the person isn't in front of the app: every message of a DM, every message of a private channel they belong to, and in public channels only the ones that `@mention` them. **Grouped:** notifications for one person that arrive within about 60 seconds go out as one WhatsApp message (6.2).

**D3. A WhatsApp message that doesn't quote anything** must start with `#channel` or `@person`; otherwise nothing is posted and the bot answers with the format.

**D4. How a phone is linked to a user.** One SSM parameter, `/mindfultech/meta/linked-phones` (String), set by hand: `email=number` pairs, the number in E.164 without the `+`.

**D5. Secrets to SSM SecureString, and the new Meta app.** WhatsApp runs on the app "MindfulTech Core" (`1527352403794829`), WABA `1999405527699760`, number id `1510038015524325` (+1 440-691-1446, Cloud API, with a payment method). Its token, app secret and verify token are `/mindfultech/meta/system-user-token`, `/mindfultech/meta/app-secret` and `/mindfultech/meta/verify-token`. The switch is all or nothing: the webhook is registered in the new app at the moment the deploy changes the app secret, or every delivery fails its signature (6.11).

`news-social-worker` (Instagram in AI News) **keeps its own token** in Secrets Manager (`mindfultech/whatsapp/token`). It publishes nothing: its only call is Business Discovery, a read, so it needs neither `instagram_content_publish` nor `pages_manage_posts`. But Business Discovery asks for `instagram_manage_insights` besides `instagram_basic` and `pages_read_engagement`, and the new token doesn't have it; it also needs access to our Instagram account (`META_IG_USER_ID`). It moves when a token with that permission exists and one read-only call has passed.

**D6. Branch from `main`.** `origin/develop` stopped at Phase 2 and section 3 removed it.

**D7. Privacy, accepted.** The text of internal conversations passes through Meta and stays in WhatsApp on personal phones and their backups. Secret messages and Vault cards are never sent with their content: only "Tienes un mensaje protegido en #canal".

### 6.2 Flows

```
OUT: the app → your WhatsApp
Someone writes in a channel or DM
   │ WebSocket action "message"
   ▼
Lambda message  (unchanged: store, broadcast, web push)
   │ recipients = pushRecipients(channel, message) who aren't active in the app
   │ any of them linked to a phone?  → Invoke whatsapp-worker (async) { kind: "notify", channelId, sk, userIds }
   ▼                                   (never waits for Meta: sending in the app is not slowed)
Lambda whatsapp-worker, per recipient
   linked? paused? → skip
   window closed (no message from them in 24 h) → count it in remote#<userId>.missed, skip
   add the notification to batch#<userId>
   first one of the batch → Invoke whatsapp-worker itself (async) { kind: "flush", userId, at: now + 60 s }

Lambda whatsapp-worker, the flush run: waits until `at` (never more than 60 s), then
   take batch#<userId> (conditional delete: a second flush finds nothing)
   POST graph.facebook.com/v25.0/<phone-number-id>/messages   (Bearer token from SSM), ONE message:
        *#proyecto-x* · Carlos
        ¿Revisaste el PR?
        ¿Y el deploy?

        *Ana* (DM)
        Te llamo en 5
   put out#<wamid> → { to: userId, items: [{ channelId, sk, threadSk? }, …] }   (TTL 30 days)

IN: your WhatsApp → the app
You answer in WhatsApp (swipe on a notification, or "#general hola")
   ▼
Meta ── POST /webhooks/whatsapp ──► whatsapp-webhook: signature ok? else 401 ── 200 at once
                                          │ async
                                          ▼
Lambda whatsapp-worker
   claim msg#<wamid>  → taken? skip (Meta's retry)
   sender's number linked to a user?
   ├─ no  → customer inbox, as today (Phase 83)
   └─ yes → remote flow:
        remote#<userId>.lastInboundAt = now          (reopens the 24-hour window)
        missed > 0 → answer how many notifications they missed (per conversation: RC-4)
        command (pausa, reanudar, ayuda)             → do it, answer
        quotes a message (context.id)                → out#<that wamid> → channel (and thread)
                                                       grouped message with several conversations → ask which
        starts with #channel or @person              → that channel or DM
        neither                                      → answer how to address it, post nothing
        user can't see that channel any more         → answer so, post nothing
        post as that user: store, broadcast message.new, push + WhatsApp to the others
        mark the WhatsApp message as read            (blue ticks = it was posted)
```

The 60 seconds are counted from the first notification of a batch, so nothing waits longer than that. The wait is the flush run itself: the worker starts another run of itself without waiting for it, and that run waits its minute before it sends. Nothing is always on, and a minute of an idle 256 MB Lambda is about USD 0.0002, inside the free tier at this volume. (An EventBridge Scheduler schedule was the first choice: its SDK client pulled newer versions of the packages every other AWS client shares, which broke the backend's type check, and it added an IAM role to a stack that counts its resources. The run that waits needs neither.)

### 6.3 What the user sees

- **A notification:** first line in bold says where and who: `*#proyecto-x* · Carlos`, `*Carlos* (DM)`, `*#proyecto-x* · Carlos (thread)`. Then the text (WhatsApp's 4,096 characters; longer is cut with "continues in the app"). Files are listed by name (`📎 contrato.pdf`), a voice message as `🎤 Voice message`. A secret or a Vault card never shows its content: `Tienes un mensaje protegido en #canal`.
- **Grouping:** what arrives within about 60 seconds comes as one message, one block per conversation.
- **Answering:** swipe on the notification and write. It is posted in that channel (in that thread, if the notification was a thread reply), as you, with a small "via WhatsApp" mark in the app. If the message you swiped groups several conversations, the bot asks which one (`#channel` or `@person`).
- **Starting something:** `#general ya subí el build` or `@carlos te llamo en 5`.
- **Commands:** `pausa` (stop notifications), `reanudar`, `ayuda`.
- **The 24-hour rule:** Meta lets the number write to you freely only for 24 hours after your last message to it. Any answer or command reopens it. When under three hours are left, notifications end with "Reply anything to keep receiving". After it closes, nothing is sent; the next time you write you get a summary of what you missed. A Utility template that nudges you once when it closes is optional (RC-4).

### 6.4 DynamoDB

No new table, no index.

**`slack-<stage>-whatsapp`** (exists; key `id`, TTL on `expiresAt`):

| `id` | Purpose | TTL |
|---|---|---|
| `msg#<wamid>` | **Deduplication** (exists). Written with `attribute_not_exists(id)` before anything is posted; a second delivery of the same `wamid` fails the condition and is skipped. Deleted if posting fails, so the retry can take it. | 7 days |
| `out#<wamid>` | **Routing of replies.** For each WhatsApp message sent: `{ to, items: [{ channelId, sk, threadSk? }] }`. A reply that quotes that `wamid` goes to its conversation when all items share one; otherwise the bot asks. `to` must be the user who is answering. (Exists for the inbox with `{ channelId, sk }`.) | 30 days |
| `batch#<userId>` | **New.** Notifications waiting for the 60-second flush: `{ openedAt, items: [...] }`. Created by the first one (which also starts the flush run), appended by the rest, deleted by the flush. | 1 hour |
| `remote#<userId>` | **New.** One per linked person: `{ lastInboundAt, paused, missed, missedIn, nudgedAt }`. `lastInboundAt` is the 24-hour window; `missed` counts what wasn't sent while it was closed and `missedIn` is the set of places it was (`#proyecto-x`, `Carlos`); `nudgedAt` says the template of this closed window was sent. The phone itself is only in the parameter. | None |

**`slack-<stage>-messages`**: a message posted from WhatsApp is an ordinary message of that user plus `via: "whatsapp"` and `clientId: "wa:<wamid>"`. The `clientId` gives a second guard against posting twice (`findSentMessage`, the same check a retried send from the app uses).

**`slack-<stage>-channels`**, **`users`**: read only. No channel is created by the remote control.

A quoted notification older than 30 days has no `out#` row: the bot answers that it can't tell where it goes and asks for `#channel`.

### 6.5 Routes and Lambdas

No new route, no new Lambda (the stack is near CloudFormation's resource limit, see `docs/meta.md`).

| Piece | Change |
|---|---|
| `backend/src/lib/postMessage.ts` (new) | What follows validating a message (store, thread counters, touch the channel, broadcast, notify) moved out of the `message` handler, so the handler and the worker post through the same code. Validation stays with each caller: the worker only ever posts plain text |
| `message` (WebSocket) | Uses `postMessage`; after computing who to push, starts the worker for the linked ones |
| `whatsapp-worker` | New event kind `notify` (send notifications). In a delivery: linked sender → remote flow; anyone else → inbox as today |
| `backend/src/lib/whatsappRemote.ts` (new) | Links (parameter → users), the window, formatting a notification, parsing `#channel` / `@person` / commands, resolving a quoted `wamid` |
| `parseWebhook` | Also reads `messages[].context.id` |
| `packages/shared` | `via?: "whatsapp"` on `Message` |
| Web | "via WhatsApp" mark on those messages. Nothing else |
| `whatsapp-webhook` | Secrets from SSM (D5) |
| `META_GRAPH_VERSION` | `v23.0` → `v25.0` (shared with Instagram; re-checked on dev) |

`whatsapp-worker`'s function name is fixed (`slack-<stage>-whatsapp-worker`), so `message` gets it as a plain string: no dependency cycle between the two API constructs.

### 6.6 Parameters and IAM

Region `us-east-1`, same CDK app. The stack never creates or overwrites a parameter. Everything is cached five minutes per container, outside the handler.

| Parameter | Type | Read by | Status |
|---|---|---|---|
| `/mindfultech/meta/system-user-token` | SecureString | `message` (inbox replies) from RC-1; `whatsapp-worker` from RC-2 | Exists |
| `/mindfultech/meta/app-secret` | SecureString | `whatsapp-webhook` | Exists |
| `/mindfultech/meta/verify-token` | SecureString | `whatsapp-webhook` | Exists |
| `/slack/<stage>/whatsapp-phone-number-id` | String | `whatsapp-worker`, `message` | Exists; new value `1510038015524325` |
| `/slack/<stage>/whatsapp-waba-id` | String | same | Exists; new value `1999405527699760` |
| `/slack/<stage>/whatsapp-enabled` | String | same | Exists |
| `/slack/<stage>/whatsapp-members` | String | `whatsapp-worker` | Exists (inbox) |
| `/mindfultech/meta/linked-phones` | String | `whatsapp-worker`, `message` | **New (RC-2), set by hand.** `email=593991234567, email=593987654321` (E.164 without `+`); `none` turns the remote control off |
| `/mindfultech/meta/nudge-template` | String | `whatsapp-worker` | **New (RC-4), optional, set by hand** once the template is approved: `slack_mensajes_nuevos` (or `name:language`); missing or `none`: no nudge |
| Secrets Manager `mindfultech/whatsapp/token` | secret | `news-social-worker` only | Stays until Instagram has a token with `instagram_manage_insights` (D5) |

Minimum IAM (changes only):

| Function | Added | Removed |
|---|---|---|
| `whatsapp-webhook` | `ssm:GetParameter` on `/mindfultech/meta/app-secret` and `/verify-token` | The two Secrets Manager secrets and their reference parameters |
| `message` | `ssm:GetParameter` on the token (RC-1) and on `linked-phones` (RC-2); `lambda:InvokeFunction` on `whatsapp-worker` (RC-2) | The old token secret (RC-1) |
| `whatsapp-worker` | From RC-2: `ssm:GetParameter` on the token and on `linked-phones`; `lambda:InvokeFunction` on itself (the flush run); timeout 30 s → 90 s. `whatsapp` table: `GetItem`, `UpdateItem` (it has `PutItem`, `DeleteItem`). `messages`: `GetItem`, `Query`, `UpdateItem`, and the thread transaction (it has `PutItem`). `users`: `GetItem` (it has `Scan`). Push to the others: `Query` and `DeleteItem` on push subscriptions and the VAPID parameter | Nothing |

No `kms:Decrypt` statement: the three SecureStrings use the default `aws/ssm` key (checked 2026-12-11), which the account's principals may use through SSM.

### 6.7 Error cases

| Case | What happens |
|---|---|
| `GET` with a wrong verify token | 403 |
| `POST` with a missing or invalid signature | 401; only the byte count is logged |
| A secret can't be read | 503; Meta retries, nothing is lost |
| Same `wamid` delivered again | Skipped (`msg#` claim, then `clientId`) |
| Worker fails after claiming | Claim released; Lambda's async retry or Meta's next delivery handles it |
| Sender not linked | Customer inbox, as today |
| No quote and no `#` / `@` | Nothing posted; the bot explains |
| `#channel` or `@person` not found, or several match | Nothing posted; the bot lists the person's channels, or the names that match. A unique beginning of a name is enough |
| `@person` with whom there is no DM yet | Nothing posted, nothing created; the bot says to open it once in the app |
| The same word as a command, written as an answer to a notification (swipe + `pausa`) | It is an answer: posted, not carried out |
| Quoted notification unknown (older than 30 days) or sent to someone else | Nothing posted; the bot asks for `#channel` |
| User no longer in that channel, channel archived or deleted | Nothing posted; the bot says so |
| Target is a customer's WhatsApp conversation | Refused for now (it would have to go on to the customer: parked, 6.9) |
| A photo, voice note, video or document | Posted as an attachment of the message (its caption is the text, and may carry the `#channel`). Downloaded only once it has a destination; over 25 MB, or not downloadable: nothing posted, the bot says so |
| Anything else (location, contact, reaction) | Nothing posted; the bot says what it can post |
| A notification Meta later reports as failed (`statuses`) | Counted as missed for its person; 131047 also closes the window |
| Window closed and a nudge template is configured | One template per closed window; none while paused; none without `/mindfultech/meta/nudge-template` |
| Posted, but the confirmation (read mark) fails | Ignored: the message is in the app |
| Notification: window closed | Not sent; counted in `missed` |
| Notification: Meta says the window closed (131047) though ours said open | Window marked closed; counted in `missed` |
| Notification: token invalid, number not registered, rate limit, timeout | Logged with Meta's code; that notification is lost (the web push still went out) |
| Notification for a secret or a Vault card | Sent without its content |
| The flush runs twice, or can't be started | Twice: the second finds no batch. Not started: the batch is sent at once, ungrouped |
| Reply quotes a grouped message with several conversations | Nothing posted; the bot asks for `#channel` or `@person` |
| A linked person writes `pausa` | No notifications until `reanudar`; answers still work |

Logs carry ids and codes only: never the token, the app secret, a message's text, a phone number in full or a whole body.

### 6.8 Cost

No always-on resource. Each notification is one asynchronous Lambda run and one or two DynamoDB writes: at this team's volume, inside the free tier or cents. Free-form messages inside the 24-hour window are what we send; grouping (D2) keeps their number down whatever Meta's price list says at the time (to re-read on Meta's pricing page before RC-2 goes to production). Net change against today: about minus USD 0.80 a month once the two WhatsApp-only Secrets Manager secrets are deleted (app secret, verify token), USD 1.20 when Instagram's token moves too. The optional nudge template (RC-4) is a Utility template, billed by Meta per message when sent outside the window: at most one per person per closed window.

### 6.9 Implementation phases

Each is one PR to `main`, tried on `SlackDev` first.

- **RC-0. Checks, no code. Done.** The real number sends and receives (tried: the customer writes first and is answered with free text inside the 24 hours). There is no test number and no allowed-recipients list any more. The three parameters use the `aws/ssm` key. Left for the day RC-2 is switched on: Carlos and René each write to the number first, which opens their 24-hour window.
- **RC-1. New app and SSM.** WhatsApp's token, app secret and verify token from `/mindfultech/meta/*`, IAM as in 6.6, `v25.0`, `docs/meta.md`. Instagram's worker keeps its token (D5). The two leftover files of the first attempt deleted (`infra/lib/whatsapp.ts`, `backend/scripts/whatsapp-test.ts`, both untracked). Cut-over: deploy, set the two number parameters, register the webhook in the new app (6.11).
- **RC-2. Notifications out.** `linked-phones`, `remote#` rows, the window, `notify` and `flush` in the worker (60-second grouping), `out#` routing rows, `pausa` / `reanudar` / `ayuda`. An answer that isn't a command gets "answers arrive in the next version".
- **RC-3. Answers in.** `postMessage` extracted (the `message` handler's tests must pass unchanged), quote routing, `#channel` / `@person`, the read mark, `via: "whatsapp"` and its mark in the app.
- **RC-4. Polish.** The missed summary, the "reply to keep receiving" line, statuses of failed notifications, voice notes and photos from WhatsApp posted as attachments (download through `/{media-id}` into S3). The optional nudge: a Utility template in Spanish, sent once when a person's window has closed and something arrives. Proposed text: "Tienes mensajes nuevos en el Slack de MindfulTech. Responde a este mensaje para verlos." (name `slack_mensajes_nuevos`, language `es`, no variables, no buttons). René creates and approves it in WhatsApp Manager once the text is final.

**Parked (customer inbox):** templates to customers outside the window, delivery ticks from `statuses`, customers' media, a "WhatsApp" section in the sidebar, answering a customer from the remote control.

### 6.10 Tests

Existing and kept green: `backend/test/whatsapp.test.ts` (signature valid, tampered, missing; `GET` challenge; parser with Meta's sample payloads; claims; inbox), `infra/test/whatsapp.test.ts` (public route, exact IAM, stack size).

New: parser with Meta's sample of a reply (`context.id`); routing (quote, quote of someone else's notification, expired quote, `#channel`, `@person`, ambiguous, none); access lost; duplicate delivery posts once; commands; window open, closed, reopened, 131047; notification text for DM, channel, thread, files, secret, long text; who gets one (the push rule, active in the app, paused, unlinked); grouping (one message for several notifications, flush twice, flush not started, reply to a grouped message); `postMessage` through both callers; IAM assertions for 6.6.

### 6.11 Meta setup (short guide, completed in RC-1)

1. Deploy, then read the callback URL: stack output `WhatsAppWebhookUrl` (`<TasksApiUrl>/webhooks/whatsapp`).
2. Meta for Developers → app **MindfulTech Core** → WhatsApp → Configuration → Webhook → Edit. **Callback URL:** that address. **Verify token:** the value of `/mindfultech/meta/verify-token`. Verify and save (Meta calls our `GET`, which must answer 200 with the challenge).
3. Same screen → Webhook fields → subscribe **`messages`**.
4. Check the app is subscribed to the WABA: `GET /1999405527699760/subscribed_apps`; if it isn't listed, `POST` to the same path with the system user's token.
5. Set `/slack/prod/whatsapp-phone-number-id` to `1510038015524325` and `/slack/prod/whatsapp-waba-id` to `1999405527699760` (`--overwrite`).
6. From RC-2: put both phones in `/mindfultech/meta/linked-phones`, then each writes `ayuda` to +1 440-691-1446 from their phone: that opens their 24-hour window and the bot answers.

An app has one callback URL, so it points at production; `SlackDev` is tested with signed sample deliveries.
