# slack

MindfulTech's internal Slack: real-time channels, DMs and attachments on AWS serverless
(Cognito + API Gateway WebSocket + Lambda + DynamoDB + S3 + CloudFront).

The full plan, the architecture and the MVP scope are in [BLUEPRINT.md](./BLUEPRINT.md).

> **Version 0.1.0 (MVP).** Changes in [CHANGELOG.md](./CHANGELOG.md).

## Structure

```
apps/web          React + Vite + Tailwind SPA (MindfulTech design system)
apps/desktop      Tauri 2 desktop app (Windows, macOS) that loads the production site
apps/windows      Native desktop app in Rust (Windows, Ubuntu), with no browser inside
packages/shared   WebSocket protocol contract (zod) + id helpers
backend           Lambda handlers (Node 22) + Vitest tests
infra             AWS CDK v2: SlackDev and SlackProd stacks
```

## Prerequisites

- Node 22 (`nvm use` reads `.nvmrc`)
- pnpm 10 (`corepack enable`)
- AWS CLI v2 with a profile configured for the target account, region `us-east-1`
  (`export AWS_PROFILE=<profile>`)

## Getting started

```bash
pnpm install
pnpm lint      # ESLint + typecheck + Prettier
pnpm test      # Vitest (shared + backend)
```

### First deploy to dev

```bash
pnpm bootstrap     # only the first time per account/region (cdk bootstrap)
pnpm deploy:dev    # build web → cdk deploy SlackDev → seed #general
```

`cdk deploy` builds `apps/web` (Vite) during synth, uploads `dist/` to the private bucket and
serves it through CloudFront (HTTPS, OAC, security headers, SPA routes). Hashed assets are
cached for 1 year; `index.html` and `config.json` never are, and every deploy invalidates
CloudFront.

The web app has no URLs or Cognito ids compiled in: CDK writes `/config.json` with the
`WebSocketUrl`, `UserPoolId` and `UserPoolClientId` of **that** stack, and the SPA reads it on
startup (under `pnpm dev` it doesn't exist and the `VITE_*` values from `apps/web/.env` are used
instead). The list of people for DMs comes from `VITE_USERS` in your local `.env`, or from the
`WEB_USERS` variable when deploying (`WEB_USERS="a@x.ec=sub,b@x.ec=sub" pnpm deploy:dev`).

When it finishes, CDK prints the outputs: `UserPoolId`, `UserPoolClientId`, `WebSocketUrl`,
`TasksApiUrl` (the Task Manager HTTP API), `CloudFrontUrl` (the published app) and
`AttachmentsBucket`. To see them again:

```bash
aws cloudformation describe-stacks --stack-name SlackDev \
  --query "Stacks[0].Outputs[].[OutputKey,OutputValue]" --output table
```

### Create the Cognito users

Public sign-up is disabled: users are created by hand. Repeat for each person (password of at
least 8 characters):

```bash
POOL_ID=<UserPoolId>
EMAIL=<email>

aws cognito-idp admin-create-user \
  --user-pool-id "$POOL_ID" \
  --username "$EMAIL" \
  --user-attributes Name=email,Value="$EMAIL" Name=email_verified,Value=true \
  --message-action SUPPRESS

aws cognito-idp admin-set-user-password \
  --user-pool-id "$POOL_ID" \
  --username "$EMAIL" \
  --password '<password>' \
  --permanent
```

### Configure and run the web app

```bash
cp apps/web/.env.example apps/web/.env
```

| Variable                    | Value                               |
| --------------------------- | ----------------------------------- |
| `VITE_WS_URL`               | `WebSocketUrl` output               |
| `VITE_COGNITO_USER_POOL_ID` | `UserPoolId` output                 |
| `VITE_COGNITO_CLIENT_ID`    | `UserPoolClientId` output           |
| `VITE_TASKS_URL`            | `TasksApiUrl` output                |
| `VITE_USERS`                | optional: `email=sub,…` (see below) |

Since Phase 5.1 the people directory comes from the backend (everyone who has signed in at
least once), so `VITE_USERS` is no longer needed. It only serves to list someone in the DMs who
has never signed in yet.

```bash
pnpm dev     # http://localhost:5173
```

The UI:

- **Session:** login with email and password; the session persists across reloads.
- **Sidebar:** channels (🔒 for private ones) and DMs with the number of unread messages (red for
  DMs and `@mentions`), counted from your read mark on the server so every device agrees. Widen it by dragging
  its edge and collapse it to icons only with the header button or `Ctrl/⌘ + B`; both are
  remembered. On mobile it is a slide-out menu.
- **Direct messages:** the `+` next to "Direct messages" opens a people picker; choosing someone
  opens the DM right away.
- **Channels:** `+` opens "Create channel", with Public/Private (private by default) and
  invitations from the directory. Whoever creates a private channel sees "Invite" in its header.
- **Messages:** Enter sends and Shift + Enter adds a new line. Files up to 500 MB can be
  attached, pasted or dropped, and emoji inserted with the composer's 🙂 button. Images open in
  a full-screen viewer (wheel / pinch / double-tap to zoom, drag to pan, Esc to close).
- **Secrets:** the 🔒 button next to the paperclip (or `/secret ` typed first) sends a password
  or API key masked; the reader's eye button reveals it. A message that looks like a credential
  (an email or common username followed by a password, "contraseña: …", "password: …", or a
  single random-looking string) is sent as a secret on its own: a banner says so before you
  send, with **Send as normal text** to override. Secrets expire 24 hours after they're sent:
  hidden at once, then deleted by DynamoDB's TTL. Revealed, an email and a password (or each
  line) get their own Copy button. Secrets are text only, can't be edited, and never appear in
  notifications or quotes. They are not encrypted: anyone in the conversation can reveal them,
  so send them in a DM.
- **PDFs** open in an in-app viewer (click the card); other files download.
- **Channel details:** the header shows the channel's topic under its name; click it for the
  description. The creator or an admin edits name, topic and description from _Edit channel_.
- **Reactions:** hovering over a message shows quick reactions and the full picker (with
  search). The chips under the message show the count; a click adds or removes yours.
- **Settings** (click your name, bottom left): display name, which everyone else sees live,
  notifications, and call devices.
- **Look:** one dark theme everywhere (Slack's palette, purple accents), with "glass": the sidebar,
  headers and pop-ups are translucent and blurred over a soft ambient background, and the
  conversation scrolls under its header. In the desktop app on macOS and Windows 11, the window
  itself is translucent: the OS blurs the desktop behind the sidebar. "Reduce transparency" in the
  OS settings turns the glass solid.
- **Priority chats:** channels and DMs are ordered by their latest message (`#general` stays on
  top; pinned DMs stay first), and a new message moves its conversation up at once.
- **Board beside the chat:** in a project channel, the **📊 Board** pill opens the channel's
  Kanban board in a pane next to the conversation (the same live board as the Task Manager:
  columns, drag and drop, task details, sharing), so you can read and write while moving tasks.
  An open thread takes the pane until it closes; _Open full view_ goes to the Task Manager. On
  phones the pill opens the Task Manager full screen.
- **Resizable side pane:** drag the divider between the conversation and the thread or board
  (30% to 70% of the width; arrow keys, Home/End and PageUp/PageDown work when it's focused,
  double-click resets). Each kind of pane remembers its width on the device; phones keep the
  full-screen views.
- **Calls (DMs only):** the 📞 and 🎥 buttons in a DM's header start a voice or video call.
  The other person gets a ringing card (Accept / Decline). The call shows as a panel above the
  messages of that DM, Discord-style, so the sidebar and the composer stay usable; in other
  channels a slim "In a call with…" bar keeps the audio going and takes you back. Controls:
  mic, camera, screen share and hang up. Screen sharing sends the screen as a second video
  track, so both people's cameras stay visible in a strip next to the shared screen. Calls are peer-to-peer WebRTC: the WebSocket only
  relays the signaling (`call` route), audio and video never go through AWS. There is a public
  STUN server but no TURN relay, so a call may fail to connect behind strict corporate or
  symmetric NATs. The chevrons next to the mic and camera buttons switch devices mid-call
  without dropping it. When a connected call ends, the caller's app posts one message to the DM,
  e.g. `📹 Video call ended • 12:45`. _Pop out_ keeps the call visible over other apps and
  windows: the desktop app opens a small always-on-top window by itself whenever you switch away
  (and closes it when you're back), Chrome and Edge use Document Picture-in-Picture with the full
  controls, Safari the video's picture-in-picture, and elsewhere the in-app floating card remains.
- **Guests and call links (Phase 59):** a guest (a client's account) joins the calls of the
  private channels they're in like anyone else (never DM calls). Someone from the team in a
  channel call can **Copy call link** (the 🔗 button, in the call panel and the floating window):
  whoever opens it gives a name and waits in a lobby until someone in the call clicks **Let
  in** (or **Deny**). They see the call's video and screen share and nothing else: the page
  never starts the chat, and the server ties their socket to that one call (no messages,
  channels, names or presence). The link works only while that call goes on; when the team
  leaves, the call ends for them too. Tiles show a **Guest** or **External** badge.
- **Sounds:** a soft ring while you call someone, a chime while a call comes in, and a short
  pop for a new message in a conversation you aren't looking at (never for your own messages).
  They are synthesized in the browser with Web Audio, so there is nothing to download. Browsers
  block audio until you have clicked or typed on the page once; until then the visual
  notifications still show. **Settings → Notifications** turns the sounds off.
- **Settings → Audio & Video:** pick the microphone and camera calls use (saved per browser),
  with a live, mirrored preview of the camera. The camera only runs while the preview is on
  screen: it is released as soon as the modal closes, the section scrolls away or the tab is
  hidden, and it never starts on its own unless camera access was already granted.
- `Ctrl/⌘ + K` opens the switcher to jump to a channel or person.
- **Apps → Task Manager:** Kanban boards (To Do / In Progress / Done) that replace the chat
  column. Create boards, drag cards between columns (or use each card's "Move to…" menu), add and
  delete tasks; every change shows at once and is rolled back with a message if the server
  refuses it. A board is private to its owner until they **Share board** with people from the
  directory; members see it under "Shared with me" and can edit its tasks. The owner can click the
  board's name to rename it. Click a card for its
  details: title, project tag, assignee (a board member), notes and attachments, each saved as
  you go. Attachments upload straight to S3 through the same presigned URLs as chat files, keyed
  under the board so only its members can download them. Every change is pushed to the other
  members over the chat WebSocket, so open boards update without a reload. The data lives in
  two DynamoDB tables behind an HTTP API (API Gateway v2) that validates the Cognito id token
  itself; the Lambda only serves boards whose owner or member list includes the caller.
  Tasks done for over a week are archived by a daily job (EventBridge → `archive-tasks` Lambda,
  which can only scan and flag tasks) and hidden from the board; _Show archived (N)_ in the Done
  column lists them, and moving one out of Done unarchives it.
- **Attachments and performance:** image and audio attachments arrive with signed download URLs
  attached to the message itself (no per-image request), signed per 2-hour window and valid for
  3 hours so the browser cache keeps hitting; objects are stored immutable
  (`Cache-Control: private, max-age=31536000, immutable`). Images are uploaded with a ≤ 1280 px
  thumbnail made in the browser (`lib/thumbnail.ts`), shown at its known size so nothing shifts;
  the viewer and Download use the original. The message list is virtualized
  (`@tanstack/react-virtual`), so a long session keeps a few dozen rows in the DOM.
- **Threads:** _Reply in thread_ on a message opens its thread (a side panel on desktop, a
  screen on phones) with its own composer; the parent shows "N replies". Replies are stored in
  the channel's partition under `thread#<parentSk>#<epochMs>#<ulid>`, so the main history
  (`sk < "thread#"`) never includes them and a thread is one `begins_with` query; the parent's
  `replyCount`, `lastReplyAt` and `replyUserIds` are written in the same transaction as the reply.
- **Phones:** a bottom tab bar (Home, DMs, Activity, Search, More) replaces the drawer; More holds
  your profile and settings. A conversation opens on top with a back arrow.
- **Slash commands:** `/` at the start of a message opens the command list (`/secret`, `/shrug`,
  `/clear`), filtered as you type. Add one in `apps/web/src/lib/commands.ts`.
- **Archived channels:** an admin archives a channel from its details; it becomes read-only (a
  banner replaces the composer), moves to the sidebar's _Archived_ section, stays searchable and
  can be restored. The server still lists archived channels and serves their history, and refuses
  new messages in them.
- **Offline-first start:** the last signed-in session paints the shell at once while Amplify
  verifies it, and `IndexedDB` (via `idb-keyval`) keeps the channel list, directory and the newest
  50 messages per channel per user, so switching to a conversation you've opened before shows it
  instantly while the fresh page loads. Cached channels are marked stale (and refreshed on open)
  rather than wiped on reconnect.
- **Phones:** the calendar is a continuous list of days (iOS style) under 768 px, with today in
  a red circle, colored event pills, the month in the header and a floating _Today_ pill; the
  desktop grid is untouched. Meeting cards show _Join call_ from five minutes before the start
  until the end, which opens the video call with the other person.
- **Meetings from a DM:** the calendar button in a direct message's composer schedules a meeting
  with the other person (participants come from the conversation, never from the form) and posts
  a card in the chat with _View in Calendar_. The `calendar` Lambda writes the event and the card
  in one `TransactWriteItems`; the `message` WebSocket action never accepts a card, so one can't
  be forged. A retried request (same `clientId`) returns the pair already created. The card is
  alive: editing the meeting in the calendar rewrites it in the same transaction and pushes
  `message.updated` to the conversation, so both people see the new time at once.
- **Apps → Calendar:** the shared company calendar (month, week and day views, FullCalendar).
  Click a day or drag a time range to create a **meeting** and invite people from the directory;
  only its participants see it, and invitees get a bell/push notification. **Vacations:** every
  member has a yearly allowance (15 statutory days, admins can adjust it per person) tracked in
  working days, Monday–Friday excluding national holidays; _Request vacation_ reserves the days
  at once, an admin **approves or rejects** it from the pending queue in the side panel (or the
  request's details), and approved vacations show on everyone's calendar as all-day bars.
  Rejecting or cancelling gives the days back. **National holidays** are added by admins and
  tint the day on everyone's calendar. All-day dates are kept as `YYYY-MM-DD` in the company
  timezone (America/Guayaquil), so a holiday never shifts with the browser's timezone; meetings
  are instants shown in local time. The data lives in two DynamoDB tables (`events`, indexed by
  year, and the `vacation-balances` ledger) behind the same HTTP API as the Task Manager; the
  ledger is updated in the same `TransactWriteItems` as the request under the condition
  `used + pending + days <= allowance`, so two requests can't both squeeze in. Changes are
  pushed to open calendars over the chat WebSocket.

### Test the WebSocket with `wscat`

Without a valid token the connection is rejected:

```bash
npx wscat -c "<WebSocketUrl>?token=garbage"  # → 403 (Deny)
npx wscat -c "<WebSocketUrl>"                # → 401 (no token)
```

With a real id token (the dev client accepts `USER_PASSWORD_AUTH` only for this):

```bash
TOKEN=$(aws cognito-idp initiate-auth \
  --auth-flow USER_PASSWORD_AUTH \
  --client-id <UserPoolClientId> \
  --auth-parameters USERNAME=<email>,PASSWORD='<password>' \
  --query AuthenticationResult.IdToken --output text)

npx wscat -c "<WebSocketUrl>?token=$TOKEN"
```

Test messages (open two terminals to see the broadcast):

```json
{"action":"channel","op":"list"}
{"action":"message","channelId":"ch_general","text":"hello","clientId":"x"}
{"action":"history","channelId":"ch_general"}
{"action":"presign","op":"put","requestId":"r1","channelId":"ch_general","name":"photo.png","contentType":"image/png","size":12345}
{"action":"channel","op":"create","name":"Web Design","visibility":"public"}
{"action":"channel","op":"delete","channelId":"<channelId>"}
{"action":"user","op":"list"}
```

Push subscriptions use the HTTP API (`TasksApiUrl`) with the id token as a bearer:
`GET /push/key`, `POST /push/subscribe {"subscription": …}`, `DELETE /push/subscribe {"endpoint": …}`.

Connecting or closing the last connection of a user pushes `user.connected` /
`user.disconnected` to everyone else; `user.list` includes an `online` snapshot.

To upload with the presigned URL, `Content-Type` and the size must match what was requested:
`curl -X PUT -H "Content-Type: image/png" --upload-file photo.png "<url>"`. An unknown `action`
responds with `{"type":"error","code":"BAD_REQUEST"}` (`$default` route).

### Destroy dev

Every work session ends with:

```bash
pnpm destroy:dev
```

In dev, tables, the user pool, buckets (with `autoDeleteObjects`) and log groups are deleted with
the stack (`destroy:dev` doesn't build the web app: it passes `-c skipWebBuild=true`). In prod
(`SlackProd`) everything is kept (`RETAIN`) and the stack has termination protection.

## Production

### 1. Certificate and DNS (by hand, once)

1. In **ACM `us-east-1`**, request a public certificate for `slack.mindfultech.ec` and
   `ws.mindfultech.ec` (one certificate, two names) with DNS validation.
2. In Namecheap, create the validation CNAMEs that ACM shows and wait for the _Issued_ status.

### 2. First deploy

The prod certificate is committed in `infra/cdk.json` (`"prod": { "certificateArn": "…" }`; an
ARN is not a secret). Every `SlackProd` deploy — from any laptop or from CI — therefore keeps
CloudFront on `slack.mindfultech.ec` and the WebSocket on `wss://ws.mindfultech.ec`, with no
environment variable to forget. (A deploy without it falls back to the `*.cloudfront.net` and
execute-api hostnames, and the custom domain then answers with CloudFront's 403 page.)

```bash
export WEB_USERS="person1@mindfultech.ec=<sub>,person2@mindfultech.ec=<sub>"
pnpm deploy:prod
```

To use another certificate, change `infra/cdk.json`; `-c certificateArn=…` or `CERT_ARN` override
it for a single deploy. Dev never picks up prod's certificate.

| Context (`-c`)          | Environment variable       | Purpose                                        |
| ----------------------- | -------------------------- | ---------------------------------------------- |
| `certificateArn`        | `CERT_ARN`                 | Overrides `prod.certificateArn` in cdk.json    |
| `appDomain`             | `SLACK_APP_DOMAIN`         | Defaults to `slack.mindfultech.ec` in prod     |
| `wsDomain`              | `SLACK_WS_DOMAIN`          | Defaults to `ws.mindfultech.ec` in prod        |
| `hostedZoneId`          | `HOSTED_ZONE_ID`           | Creates Route 53 aliases (if the DNS is there) |
| `hostedZoneName`        | `HOSTED_ZONE_NAME`         | Defaults to the parent domain                  |
| `webUsers`              | `WEB_USERS`                | DM directory in `config.json`                  |
| `githubOidcProviderArn` | `GITHUB_OIDC_PROVIDER_ARN` | Reuse an existing GitHub OIDC provider         |

### 3. App DNS

With the DNS on Namecheap, create two CNAMEs with the deploy outputs:

- `slack` → `AppDnsTarget` (`<id>.cloudfront.net`)
- `ws` → `WsDnsTarget` (`d-<id>.execute-api.us-east-1.amazonaws.com`)

If the domain were on Route 53, pass `HOSTED_ZONE_ID` and CDK creates the records.

### 4. Users

Create the two accounts with the commands in [Create the Cognito users](#create-the-cognito-users)
using the `UserPoolId` of `SlackProd`.

#### Roles: members, admins and guests

Roles come from Cognito groups in the id token (`cognito:groups`), so the server can trust them:

| Role   | Group    | Can                                                                          |
| ------ | -------- | ---------------------------------------------------------------------------- |
| member | _(none)_ | everything: channels, DMs, calls, boards                                     |
| admin  | `admins` | like a member, and rename any channel they're in                             |
| guest  | `guests` | only the Task Manager boards they're invited to — no chat, calls or settings |

**Guests** are external clients. A board owner invites them from the board's _Share_ dialog
(_Invite by email_): a new address becomes a guest account and Cognito emails a temporary
password (its built-in sender allows about 50 emails a day). On first sign-in they choose their
own password and land on their boards. Inviting an address that already has an account just adds
that person to the board.

The server enforces it, not just the UI: every chat WebSocket route answers `FORBIDDEN` to a
guest, and the single delivery function (`deliver` in `backend/src/lib/broadcast.ts`) never
sends a guest's connection anything but `board.*` events. Guests see only their boards' members
in the directory, can't be DMed or invited to channels, and never get chat pushes.

Make someone an admin (takes effect at their next sign-in):

```bash
aws cognito-idp admin-add-user-to-group --user-pool-id "$POOL_ID" --username "$EMAIL" --group-name admins
```

### Moving data from dev to prod

If the team started out on `SlackDev`, `pnpm --filter infra migrate-dev-to-prod` copies accounts,
channels, DMs, messages, reactions, boards, tasks and attachments to `SlackProd`. Prod's user pool
gives everyone a new user id, so every id in the data (DM ids, members, reactions, board owners,
attachment paths of DMs…) is rewritten; Cognito can't export passwords, so the script asks for a
new one per person (it can be the same as before).

```bash
pnpm --filter infra migrate-dev-to-prod           # dry run: reads, reports, writes nothing
pnpm --filter infra migrate-dev-to-prod --apply   # migrate
```

To leave test accounts behind, delete them from the `SlackDev` user pool before running it:
anyone without an account there is left out together with their DMs (call summaries included),
messages, files, boards and tasks, and removed from member lists, reactions and assignments. The
dry run lists who is left out.

`SlackDev` is only read, never modified. Running it again later only brings over what changed
(accounts are reused, rows overwritten with the same content, copied files skipped). Keep
`SlackDev` until you have checked prod; don't run `pnpm destroy:dev` before.

### 5. Push notifications (VAPID keys, once per stage)

Web Push needs a VAPID key pair. It is stored encrypted in Parameter Store (free tier) and never
in CloudFormation, git or CI:

```bash
pnpm --filter infra vapid prod --subject mailto:ops@mindfultech.ec   # and/or: vapid dev
```

The Lambdas read `/slack/<stage>/vapid` at runtime, so this can run before or after a deploy;
until it exists, push is simply off. `--rotate` replaces the keys (browsers re-subscribe on their
next visit). On iPhone/iPad, push works only after _Share → Add to Home Screen_ (iOS 16.4+).

Who gets a push: the people a DM, a private-channel message (all its members), an `@mention`
or a board change (new task, task moved to
another column) is for, unless they are in front of the app on some device right now. Clients
report that with every heartbeat (`ping` with `active`, stored as `activeAt` on the connection)
and as soon as focus changes; "in front" means active within the last 4 minutes. An app that is
merely open in the background (the desktop app, a sleeping iPhone) still gets the push.

#### On Telegram too

Whoever links their Telegram also gets those notifications there, from a private bot, under the
same rule (not while they are in front of the app). Each says who and where, carries the message's
text and has a button that opens the conversation; a secret or a Vault card is announced without
its content. The bot only writes: what you answer it is read by nobody.

1. In Telegram, talk to [@BotFather](https://t.me/BotFather), send `/newbot` and copy the token.
2. Link your chat. The first time it asks for the token (typed there, not shown), then it prints a
   link: open it and press _Start_.

```bash
pnpm --filter infra telegram prod --email you@example.com            # link
pnpm --filter infra telegram prod --email you@example.com --remove   # unlink
```

The token and the links are one encrypted parameter, `/slack/<stage>/telegram`, read at runtime
(cached for five minutes): this can run before or after a deploy, and without it Telegram is
simply off. `--token` asks for the token again, after changing it in @BotFather. Messages pass
through Telegram's servers, and chats with bots are not end-to-end encrypted.

To change the notification sound, replace `apps/web/src/assets/sounds/notify.wav` (keep the
name). It's bundled by Vite with a content hash in its URL, so every browser and the desktop app
pick up the new file on the next deploy. Phones play their own alert tone for pushes, not this
file.

### 6. Continuous deployment (GitHub Actions)

`.github/workflows/deploy.yml` deploys `SlackProd` on every push to `main` (lint + tests →
`pnpm deploy:prod`). It authenticates via **OIDC** with the `slack-github-deploy` role that the
stack itself creates, with no access keys in GitHub; the role can only assume the CDK bootstrap
roles and seed `#general`, and only from `main` of `crpozo/slack`.

After the first manual deploy, in _Settings → Secrets and variables → Actions → Variables_:

- `AWS_DEPLOY_ROLE_ARN` = `GitHubDeployRoleArn` output (without this variable the workflow
  doesn't run)
- `WEB_USERS` and, if applicable, `HOSTED_ZONE_ID` and `GITHUB_OIDC_PROVIDER_ARN` (`CERT_ARN` is
  no longer needed: the certificate comes from `infra/cdk.json`)

If the account already had a GitHub OIDC provider, the first `deploy:prod` fails to create it:
retry with `GITHUB_OIDC_PROVIDER_ARN=arn:aws:iam::<account>:oidc-provider/token.actions.githubusercontent.com`.

Since every merge to `main` reaches production, test each change on `SlackDev` before approving
the PR.

The web app sends a `ping` frame every 3 minutes while connected, because API Gateway closes
WebSockets that stay idle for 10 minutes; the `ping` Lambda records whether the app is in front
of you (`active`), which decides pushes, and answers `pong` (the ping carries `probe: true`). If
nothing at all comes back within 10 seconds the socket is considered dead (it can stay "open"
after the laptop sleeps or the network changes while nothing reaches it) and the app reconnects
and reloads the open conversation. The same probe runs when the app comes back to the front and
when the browser goes back online.

### 7. AI call notes (Amazon Bedrock, once per account)

The ✨ notes of DM calls are written by **Claude Haiku 5.5** on Amazon Bedrock, through the
standard runtime (`InvokeModel`) and the US cross-region inference profile
`us.anthropic.claude-haiku-5-5`. The stack only grants the worker Lambda `bedrock:InvokeModel`
on that profile and its foundation model (`notesModelResources` in `infra/lib/tasks-api.ts`); it
provisions nothing. Before the first use, in the account and region of the stack:

1. _Bedrock console → Model catalog_: request access to **Claude Haiku 5.5** (Anthropic's
   use-case form, once per account; the Marketplace agreement takes up to a day to settle).
2. Deploy as usual. The `call-notes-worker` Lambda calls `bedrock-runtime.<region>.amazonaws.com`,
   signed with its role.

Not the Mantle endpoint (`bedrock-mantle`, `AnthropicBedrockMantle`): Mantle has its own
per-account model lineup and doesn't serve Haiku 5.5 for this account (every request returned
`404 not_found_error`). If access isn't enabled, cards end with "Something went wrong writing the
notes" and the worker's CloudWatch log shows the Bedrock error.

**Transcription with OpenAI Whisper (Phase 43), once per stage:** the speech itself is
transcribed by OpenAI's `whisper-1`, in Spanish, with a prompt that names the team's English
technical terms (backend, deploy, endpoints…) so the Spanglish comes out right. Only the
`call-transcribe` Lambda can read the API key. It lives encrypted in Parameter Store, never in a
template or the function's configuration. Put your key there yourself, once per stage (paste it
into your own terminal, nowhere else):

```bash
aws ssm put-parameter --name /slack/prod/openai-api-key --type SecureString --value "sk-..."
# rotating it later: add --overwrite (the Lambda picks the new key up within minutes)
```

The Lambda reads `OPENAI_API_KEY` from its environment first, which is how it runs locally, and
otherwise reads that parameter (`OPENAI_API_KEY_PARAMETER`). Until the key exists, turning on
notes still works, but every clip answers "Transcription isn't set up yet" and no notes come out.
The Lambdas run outside any VPC, so they reach `api.openai.com` with no network setup.

**ElevenLabs (optional, AI News audio).** The morning summary is read aloud by Amazon Polly
unless an ElevenLabs key exists:

```sh
aws ssm put-parameter --name /slack/prod/elevenlabs-api-key --type SecureString --value "…"
# optional: a voice from your ElevenLabs library (its id)
aws ssm put-parameter --name /slack/prod/elevenlabs-voice-id --type String --value "…"
```

The news worker picks them up on its next run (no deploy needed); if ElevenLabs fails, Polly
reads that day's summary.

What leaves the browser: while notes are on, the caller's app records each voice on its own (its
microphone, the other side's audio) in clips of up to 4 minutes. It sends each clip with speech in
it to `POST /calls/{callId}/clips`, which hands it from memory to Whisper and keeps only the text
(one row per clip in `slack-<stage>-note-details`, deleted after a week). The audio itself is
never stored, in S3 or anywhere else. Silent clips never leave the browser.

What is kept: the transcript, the polished minutes Claude writes from it, and each person's own
questions about them are kept in `slack-<stage>-note-details`. Only the two people in the call can
read them, and each question only whoever asked it. The original audio is kept only if someone in
the call turns on **Guardar audio original como respaldo** (off by default). The caller's app then
also records the mixed call and uploads it to the attachments bucket under the DM's folder, and
the ✨ card shows a player for it. Without it the card has no player. Deleting the ✨ card deletes
all of it, recording included. Each call is one streamed request to Haiku of about twice the transcript's length, and
each question one short request; at this team's volume that is still cents a month. No manual
step: the table, routes and grants come with the deploy (the worker also needs
`bedrock:InvokeModelWithResponseStream`, granted on the same profile).

**Secrets expire after 24 hours, once per stage after deploying the change:** secrets sent
while the TTL was a week are hidden at 24 hours anyway; to have DynamoDB delete their rows on
the new schedule too, shorten their stored TTL:

```bash
pnpm --filter infra shorten-secret-ttl prod            # dry run: counts, writes nothing
pnpm --filter infra shorten-secret-ttl prod --apply    # shortens the TTLs (safe to repeat)
```

**AI Notes hub (Phase 29), once per stage after deploying it:** the hub (`/app/notes`) lists
notes through a per-person index table (`slack-<stage>-meeting-notes`) that new cards fill as
they are posted. Cards posted before the deploy need their entries written once:

```bash
pnpm --filter infra backfill-notes prod            # dry run: counts the cards, writes nothing
pnpm --filter infra backfill-notes prod --apply    # writes the hub's entries (safe to repeat)
```

It scans the messages table once (only notes cards come back) with your AWS credentials, which
need `dynamodb:Scan` on the messages table and `dynamodb:BatchWriteItem` on the new one.

**Meeting topics (Phase 50): nothing to run.** Anyone in a call can file its notes under a topic
("Daily Sync", "Client Call", "Planning" or their own) from the note's panel. One transaction
writes the card (`aiNotes.topic`), the call's `note-details` row (`sk: "topic"`, with who set it)
and each participant's pointer in `meeting-notes`, which also gets `topicKey`
(`<userId>#<folded topic>`). The table's `byTopic` index (`topicKey` + `sk`) answers "my notes
in Planning, newest first" in one query (`GET /notes?topic=`); `GET /notes/topics` counts yours.
The index is created by the deploy; notes filed before it have no topic yet.

**Files & Links (Phase 38), once per stage after deploying it:** a conversation's Files & Links
tab reads a per-conversation index table (`slack-<stage>-channel-media`) that new messages fill as
they're sent, edited and deleted. Messages from before the deploy need their rows written once:

```bash
pnpm --filter infra backfill-media prod            # dry run: counts files and links, writes nothing
pnpm --filter infra backfill-media prod --apply    # writes the rows (safe to repeat)
```

It scans the messages table once (only messages with files, `http` in their text, or a pin come
back) and writes exactly the rows the app would. Secrets, meeting and notes cards, and deleted
messages are skipped. Your AWS credentials need `dynamodb:Scan` on the messages table and
`dynamodb:BatchWriteItem` on the new one. Re-running rewrites identical rows. Until it has run,
the tab only shows what was shared after the deploy.

The header's **Refresh news** button reads the feeds again right away, past the 30-minute cache
(at most once a minute per server container).

**Message search (Phase 42), once per stage after deploying it:** **Ctrl K** (**⌘ K** on a Mac),
the sidebar's **Search…** button and the phones' Search tab search every message you can see.
Search reads an index table (`slack-<stage>-message-search`, one small row per word of each
message) that a stream processor (`search-indexer`) keeps current as messages are sent, edited and
deleted. Messages from before the deploy need indexing once:

```bash
pnpm --filter infra backfill-search prod            # dry run: counts messages and rows, writes nothing
pnpm --filter infra backfill-search prod --apply    # writes the rows (safe to repeat)
```

It scans the messages table once and writes exactly the rows the stream processor would. Secrets
and deleted messages are never indexed. Your AWS credentials need `dynamodb:Scan` on the messages
table and `dynamodb:BatchWriteItem` on the new one. Until it has run, search only finds messages
sent after the deploy.

### 8. AI Insights (the morning analysis of the AI news)

The AI News view (`/app/news`) is a dashboard over the AI stories of **TechCrunch, VentureBeat,
The Verge and InfoQ** (read at once and merged; a source that's down is left out). Only news: as
each feed is read, a story published more than 48 hours ago (`NEWS_MAX_AGE_HOURS`), or whose
date can't be read, is dropped before any limit, so neither the list nor the analysis ever sees
it. How many each source lost is logged as `old news discarded`. **Claude Haiku
5.5** on Amazon Bedrock writes its analysis, in Spanish, as JSON held to a schema (structured
outputs): **Lo esencial** (the day's four top stories, with a headline and summary of its own;
link, thumbnail, source and date always come from the feed), **Tendencias** (three trends, key
phrases highlighted) and **Qué significa para MindfulTech** (takeaways for the team). Every other
story is listed below. A scheduled worker (`news-insights-worker`, EventBridge, every day at 06:00
in Ecuador) reads the feeds, asks the model and keeps the dashboard as that day's row in
`slack-<stage>-news-insights`; the view reads the newest one through `GET /news/insights`. It
needs the same Bedrock model access as the call notes (step 7) and nothing else to set up.

**Refresh news** reads the feeds again and starts a new analysis right away, whatever the time
(`POST /news/refresh`); the dashboard shows it when it's written, about half a minute later. A
member can start one every 5 minutes (a click sooner says when the next may be asked for, and a
burst of clicks starts a single run); an admin, any time. Until the first analysis after the deploy
that brought the dashboard (an older row is a Markdown page the dashboard can't show), "Lo
esencial" shows the newest stories as they are. Each analysis is one request of a
few thousand tokens: cents a month. A failed run (the feed down, the model busy) is retried twice
by the schedule and writes nothing, so the view keeps showing the previous day's analysis.

### 9. AI Skills (the team's Claude Code skills)

**AI Skills** (`/app/skills`, under APPS) is the team's catalog of
[Claude Code skills](https://docs.claude.com/en/docs/claude-code/skills): a folder with a
`SKILL.md` (YAML frontmatter `name` and `description`, then instructions) and any companion files,
that Claude Code loads from `.claude/skills/<name>/` (one project) or `~/.claude/skills/<name>/`
(every project). Browse and search it, open a skill (rendered `SKILL.md`, every file), and put it
in Claude Code with a copied command (bash/zsh or PowerShell, project or global), a `.zip`
(`<name>/SKILL.md` and its files), or, in the desktop app 0.3.0 and later, **one click**
(it writes `~/.claude/skills/<name>/` itself).

- **Importar de GitHub:** a public repository, or a skill's folder in one
  (`…/tree/<branch>/<path>`); the skill's files and the repository's licence are read through
  GitHub's API and raw files. **Sync from GitHub** reads it again.
- **Crear Skill:** write or upload a `SKILL.md`, or describe an idea and **Generar con IA**:
  Claude Haiku 5.5 on Bedrock writes it (the same model access as step 7, nothing else).
- The catalog starts with Cloudflare's
  [security-audit](https://github.com/cloudflare/security-audit-skill) skill (MIT), from a
  snapshot built into the backend (`backend/src/lib/skillSeeds/`, refreshed with
  `backend/scripts/snapshot-github-skill.mjs`), so it's there even before GitHub is reachable;
  **Sync from GitHub** brings it up to date. An admin can remove it, and it isn't added back.

Everything comes with the deploy (the `slack-<stage>-skills` table, the `skills` Lambda and its
routes). **Optional, once per stage:** GitHub allows 60 unauthenticated API requests an hour per
IP, shared with everything else on Lambda's IPs, and an import uses two. A token lifts that to
5,000. Create a fine-grained token with no permissions (public repositories only), and store it
yourself:

```bash
aws ssm put-parameter --name /slack/prod/github-token --type SecureString --value "github_pat_..."
```

### 10. Vault (the team's passwords and API keys)

**Vault** (`/app/vault`, under APPS) keeps the team's credentials: a title, a website (a
**Launch** button opens it in a new tab, or in the desktop app in your default browser), a
username and the password or key, each filed under a channel (its project). Add one with
**Create Secret** (with **Generate strong password**), or type `/secret <title> <password>` in a
channel: it's shared with that channel's members and a 🔒 card is posted there (`/secret` alone
still turns on the composer's 24-hour secret mode).

Who sees what (Phase 46):

- **Admins** (the Cognito `admins` group) see every secret. **Everyone else** sees only the ones
  they saved and the ones shared with them (`allowedUserIds`, picked in **Create/Edit Secret**;
  "+ Everyone in this channel" fills it in). Guests never reach the Vault. A secret that isn't
  yours to see is "not found", in lists, reveals and edits alike.
- Whoever saved a secret, or an admin, can edit it (details, password, channel, who sees it) or
  delete it. Secrets saved before Phase 46 are shared with nobody yet: their saver and admins
  see them, and can share them from **Edit**.

The **Vault PIN**: everyone chooses 4 digits on their first visit (not 1234, 0000 and the like).
The Vault opens on a lock screen every time; the PIN unlocks it for 15 minutes (leaving the view
or **Lock** locks it again), and every Reveal or Copy asks for it again.

- Stored on the person's `users` row as a bcrypt hash (cost 12), itself encrypted with the Vault's
  KMS key, so a copy of the table alone isn't enough to try the 10,000 PINs offline.
- **5 wrong PINs in a row lock it** for 15 minutes, then 30, 60… up to a day; a right PIN resets
  the count. Each attempt is counted _before_ the PIN is compared, so guesses sent all at once get
  no more than 5 tries.
- Forgot it? An admin uses **Reset a PIN** in the Vault; the person chooses a new one next visit.
- The unlocked Vault is a random session token (sent as `x-vault-session`; only its SHA-256 is
  stored, with its expiry). Lists, edits and deletes need it; reveals need the PIN itself.

How it's kept:

- The `vault` Lambda encrypts each password with **AWS KMS** before it's written: the
  `slack-<stage>-vault` table holds only the ciphertext (`encryptedPassword`). The key
  (`alias/slack-<stage>-vault`) is a customer-managed key with yearly rotation; prod keeps it if
  the stack is ever deleted (without it, the passwords can't be read).
- Every ciphertext is bound to its row and channel by the KMS encryption context, so a copied or
  re-filed ciphertext doesn't decrypt. Only the `vault` Lambda may use the key, only to Encrypt and
  Decrypt, and only with the Vault's contexts (passwords, PIN hashes).
- Least privilege, enforced by IAM: the Lambda's Scans of the Vault may only ask for the metadata
  (`VAULT_METADATA_ATTRIBUTES`: never the ciphertext); on `users` it may only write the PIN's own
  attributes and Scan ids and roles. A reveal checks access first, then the PIN, answers
  `no-store`, and is logged (who, which secret, never the value); KMS logs each decrypt in
  CloudTrail.
- In the browser a revealed password hides itself after 30 seconds. In the desktop app 0.4.0+,
  **Copy** goes through Tauri's clipboard and wipes the password 30 seconds later if it's still
  there.

Everything comes with the deploy (the key, the table, the Lambda and its routes): nothing to set
up by hand. Admins are the members of the user pool's `admins` group.

### Deploys and open tabs

Every deploy uploads a new `index.html` naming a new, hashed app bundle. A tab opened before the
deploy keeps running the old bundle, so the app checks for a newer one when the tab comes to the
front, when the browser comes back online and every 15 minutes while visible (it downloads
`index.html` again, uncached, and compares the bundle it names with its own). When one is up, a
banner at the top offers **Reload**; **Later** hides it for that tab.

The app opens from a copy saved on the device: the service worker (`apps/web/public/sw.js`) keeps
`index.html`, `config.json` and the `/assets/*` files in Cache Storage, answers with them at once
(also offline) and checks for newer ones behind it. So the first launch after a deploy still runs
the previous version for a moment: once the new one is saved, the same banner shows, and Reload or
the next launch opens it. Good to know:

- Every launch checks the saved page and settings; after a week without a check, the launch waits
  up to 4 seconds for it, so nobody opens a very old version. Files under `/assets/`
  never change (their name carries a hash); those of older versions are deleted, except the
  version just replaced. All of it is public and the same for everyone: no API answers, messages
  or attachments are saved.
- A new version replaces the saved one only when every file its `index.html` names is saved. A
  deploy that lacks a file leaves people on the previous version.
- Call links (`/call/*`) and everything else go to the network, as always.
- **To switch it off:** set `SAVE_APP = false` in `sw.js` and deploy. Each device deletes its
  copy the next time it opens the app and goes back to loading from the network.

## App logo and icons

The official logo lives at `apps/web/public/logo.webp` (square, ideally 1024×1024). Every icon
is generated from it with one command (Node only, no Rust needed):

```bash
pnpm --filter web icons                        # opaque icons on white
pnpm --filter web icons --background "#0E0D12" # or another fill behind them
```

It writes the PWA icons (`manifest.webmanifest`), the Android maskable icon, the Apple touch icon,
the favicons, the in-app logo (`src/assets/brand/logo.png`), the Android notification badge (only
from a logo with transparency) and the desktop app icons (`apps/desktop/src-tauri/icons`, via
`tauri icon`). Icons are cached for a year, so it also stamps `?v=<hash of the logo>` on every
reference (`index.html`, the manifest, the service worker). Commit the result; the desktop app
shows the new icon from its next installer build.

## Desktop app

`apps/desktop` is a Tauri 2 window around `https://slack.mindfultech.ec` (1280×800): there is no
second frontend, so every web deploy updates the desktop app too. It adds native notifications
for DMs, private channels and `@mentions` while the window is in the background, camera and microphone for calls
and voice messages, opens outside links (downloads, URLs in messages, the viewers) in your default
browser (the web app calls the opener plugin, `plugin:opener|open_url`, allowed by `opener:default`
in the capability file), and keeps a
call visible in a small always-on-top window (`/call/pip`, fed by the main window over a local
loopback WebRTC connection) whenever its window loses focus. That window needs the permissions in
`src-tauri/capabilities/default.json` (added in this version), so builds before it fall back to
the browser's picture-in-picture inside the webview.

**Nothing to install locally.** GitHub Actions builds it (`.github/workflows/tauri-build.yml`):

- _Actions → Desktop → Run workflow_ publishes release `desktop-v<version>` (the version in
  `apps/desktop/package.json`; bump it for a new release, or the run replaces that release's
  files), or
- pushing a `v*` tag attaches the installers to that tag's release.

Download from the release (or the run's _Artifacts_):

| OS      | File                                                                  |
| ------- | --------------------------------------------------------------------- |
| Windows | `MindfulTech.Slack_<version>_x64_en-US.msi` (or `-setup.exe`)         |
| macOS   | `MindfulTech.Slack_<version>_universal.dmg` (Apple Silicon and Intel) |

The builds aren't code-signed yet:

- **Windows:** SmartScreen says "Windows protected your PC" → _More info → Run anyway_.
- **macOS:** drag the app to Applications, then run once
  `xattr -cr "/Applications/MindfulTech Slack.app"` (otherwise macOS reports it as "damaged").
  The first call or voice message asks for microphone/camera access, the first DM for
  notifications.

Rust is only needed to build it yourself: `pnpm --filter desktop tauri dev`.

### Desktop app: release after Phase 45 (0.4.0)

The Vault's **Copy** calls the desktop app's `copy_secret` command (Tauri's clipboard plugin, used
from Rust only; the site is allowed that command, `allow-copy-secret`, and no clipboard read). It
wipes the copied password after 30 seconds unless something else was copied since. Older desktop
apps copy with the web clipboard instead, which isn't wiped. Release 0.4.0 (_Actions → Desktop →
Run workflow_) after deploying Phase 45.

### Desktop app: release after Phase 44 (0.3.0)

The AI Skills view's one-click install calls the desktop app's `install_skill` command
(`apps/desktop/src-tauri/src/lib.rs`, allowed by `allow-install-skill` in the capability file).
Desktop apps before 0.3.0 don't have it: the view offers the copied command and the download
instead. Release 0.3.0 (_Actions → Desktop → Run workflow_) after deploying Phase 44.

### Desktop app: release after Phase 33

YouTube players in messages need the desktop app's navigation handler to let their frame
through (`is_inline_player` in `apps/desktop/src-tauri/src/lib.rs`); macOS and Linux builds
before it open the video in the browser instead of playing it in place. Tag a new desktop
release (`v*`) after deploying Phase 33. Everything else in it is web code: restarting the app
picks it up.

## Scripts

| Script             | What it does                                           |
| ------------------ | ------------------------------------------------------ |
| `pnpm dev`         | Vite dev server for the web app                        |
| `pnpm build`       | Builds all packages                                    |
| `pnpm lint`        | ESLint + `tsc --noEmit` + Prettier across the monorepo |
| `pnpm test`        | Unit tests                                             |
| `pnpm deploy:dev`  | Web build + deploy `SlackDev` + seed `#general`        |
| `pnpm deploy:prod` | Web build + deploy `SlackProd` + seed `#general`       |
| `pnpm destroy:dev` | Destroys `SlackDev`                                    |

## Branching

`feature/*` (or `fix/*`) branches off `main` and returns to `main` through a PR with squash
merge; there is no `develop`. Conventional commits (`feat:`, `fix:`, `chore:`, `test:`, `docs:`,
`infra:`). CI (`pnpm lint` + `pnpm test`) runs on every PR to `main`. Details in section 3 of
[BLUEPRINT.md](./BLUEPRINT.md).

Versions are annotated tags on `main` with their entry in `CHANGELOG.md`:

```bash
git checkout main && git pull
git tag -a v0.1.0 -m "v0.1.0 — MVP"
git push origin v0.1.0
```

## Costs and alerts

All resources carry the `project=slack` tag. `SlackProd` creates:

- an **AWS Budget** of USD 5/month with email alerts at 80% and 100%;
- **Cost Anomaly Detection**: a monitor on the `project=slack` tag and a daily email summary
  when an anomaly totals ≥ USD 1.

Both notify the email in the `budgetEmail` context key (in `infra/cdk.json` or with
`-c budgetEmail=…`). It is required: without it `SlackProd` doesn't synthesize.
For the monitor to see the spend, activate the tag once in _Billing → Cost allocation tags_
(`project`); AWS takes up to 24 h to apply it.

### Where the money goes, and what keeps it low

Everything is serverless and billed per use, so an idle stack costs nearly nothing; what's left
is mostly fixed (the Route 53 hosted zone, if any, is USD 0.50/month) and storage:

- **Lambda** (`infra/lib/lambda.ts`): arm64 (20 % cheaper per ms than x86), Node 22, 512 MB,
  one minified ES-module bundle per handler with the AWS SDK inside. Memory is the performance
  knob: CPU scales with it, so 512 MB halves cold starts and short invocations compared to
  256 MB for a per-invocation cost that is within rounding (a 100 ms call is USD 0.0000008
  either way, and the free tier covers 400,000 GB-seconds a month). Logs are kept one week.
- **DynamoDB**: every table is on-demand (`PAY_PER_REQUEST`): no provisioned capacity to pay for
  while nobody is online, and the tables are small. Expiring rows (connections, secrets, call
  rooms) leave through TTL, which is free. Message search keeps an inverted index instead of
  paying for a search cluster: about one small write per new word of each message (common words
  like "the" or "de" are skipped), read by `begins_with` queries per conversation, so a search
  costs a few cents per thousand and nothing runs between them. The messages table's stream
  that feeds it is free to read for the Lambda that processes it.
- **S3**: attachments larger than 128 KB move to Glacier Instant Retrieval after 90 days (a sixth
  of the Standard price, same instant download); smaller ones stay in Standard, where they are
  cheaper than Glacier IR's 128 KB minimum billable size. Abandoned multipart uploads are removed
  after 7 days.
- **CloudFront**: price class 100 (North America and Europe edges), compression and HTTP/3 on,
  hashed assets cached for a year. The free tier covers 1 TB a month.
- **API Gateway**: the HTTP API verifies Cognito tokens itself (no authorizer Lambda per
  request); the WebSocket API bills per message and per connection-minute, both in fractions of a
  cent per million.
- **Bedrock**: AI notes are one short Claude Haiku 5.5 request per call at low effort: cents a
  month.
- **OpenAI Whisper**: $0.006 per minute of each voice's speech (silent clips aren't sent), so a
  one-hour call with notes costs at most about $0.72.

Nothing here is provisioned, reserved or running continuously: there are no NAT gateways, VPCs,
load balancers, provisioned concurrency or always-on instances to pay for.

## Roadmap

Threads · rename and archive channels · edit and delete messages ·
"typing…" · system notifications and `@` mentions · TURN relay for calls · code-signed desktop builds ·
integration and E2E tests · AI agent with Bedrock (AI call notes shipped in Phase 28).
