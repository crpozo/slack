# Meta integrations

How the platform talks to Meta's Graph API, what it needs in AWS, and how to deploy and check it.
Nothing here is a secret: tokens live only in Parameter Store (SecureString) and, for Instagram's,
in AWS Secrets Manager.

## Configuration

| What                      | Where                                          | Value                                |
| ------------------------- | ---------------------------------------------- | ------------------------------------ |
| Graph API version         | `infra/lib/stage.ts` (`META_GRAPH_VERSION`)    | `v25.0`                              |
| Our Instagram user id     | `infra/lib/stage.ts` (`META_IG_USER_ID`)       | `17841460003423969` (@mindfultech.ec) |
| Token's secret (by name)  | `infra/lib/stage.ts` (`META_TOKEN_SECRET_NAME`) | `mindfultech/whatsapp/token`         |

The stack passes these to the Lambdas as environment variables; changing one is a deploy.

## Secrets

WhatsApp runs on the Meta app **MindfulTech Core** (`1527352403794829`). Its three secrets are
SecureString parameters (Parameter Store, us-east-1, default `aws/ssm` key), one set for both
stages, created by hand:

| Parameter                             | Used by            | Names in `infra/lib/stage.ts`      |
| ------------------------------------- | ------------------ | ---------------------------------- |
| `/mindfultech/meta/system-user-token` | `message`          | `META_SYSTEM_USER_TOKEN_PARAMETER` |
| `/mindfultech/meta/app-secret`        | `whatsapp-webhook` | `META_APP_SECRET_PARAMETER`        |
| `/mindfultech/meta/verify-token`      | `whatsapp-webhook` | `META_VERIFY_TOKEN_PARAMETER`      |

Each is read at run time by name and cached five minutes per Lambda container, outside the handler
(`backend/src/lib/secret.ts`, `optionalSecret`). A function's role gets one statement per
parameter (`infra/lib/vapid.ts`, `grantReadParameter`): `ssm:GetParameter` on
`arn:aws:ssm:us-east-1:<account>:parameter<name>`. The default key needs no `kms:Decrypt`
statement; a customer-managed key would, and the stack doesn't grant it.

Instagram (AI News) still reads its own token from Secrets Manager:

| Secret (Secrets Manager, us-east-1) | Used by              |
| ----------------------------------- | -------------------- |
| `mindfultech/whatsapp/token`        | `news-social-worker` |

A plain string, read through Parameter Store's reference to Secrets Manager
(`/aws/reference/secretsmanager/<name>`; `secretsManagerSecret`, `grantReadSecret`):
`secretsmanager:GetSecretValue` on the secret and `ssm:GetParameter` on that reference. Business
Discovery needs `instagram_basic`, `instagram_manage_insights` and `pages_read_engagement`; the
system user's token above has no `instagram_manage_insights`, so this worker moves to Parameter
Store when a token with it exists.

The secrets `mindfultech/meta/app-secret` and `mindfultech/meta/webhook-verify-token` belong to
the previous Meta app and are no longer read: delete them once the webhook is registered in the
new app (below).

No token, app secret or whole delivery body is ever logged.
The token is sent to Meta in the `Authorization` header, never in an address, and is cut out of
any error text before it is logged or stored.

## Instagram in AI News (`news-social`)

- Table `slack-<stage>-news-social`:
  - `pk = "SOURCE"`, `sk = "instagram#<username>"`: an account to follow
    (`type`, `username`, `displayName`, `active`), plus how its last reads went
    (`lastOkAt`, `lastError`, `failures`, `retryAfter`).
  - `pk = "POST#instagram#<username>"`, `sk = "<publishedAt>#<id>"`: one post. Posts expire two
    months after they were last seen.
- `news-social-worker` runs every 20 minutes (EventBridge rule `slack-<stage>-news-social`). It
  writes `@evolving.ai` as the first source when the table has none, reads each active source
  through Business Discovery and upserts its posts. A first read follows up to four pages (100
  posts); later ones are a single call unless a whole page is new.
- On Meta's rate-limit errors (codes 4, 17, 32, 613, or HTTP 429) or usage at 90% or more, the
  source waits: 30 minutes, doubling with each failure in a row up to 6 hours, or as long as Meta
  says. Any other error is recorded on the source's row and tried again on the next run.
- `GET /news/social` (signed-in team, not guests) reads only the table.

### Adding another account

Put a row in `slack-<stage>-news-social` (no deploy needed):

```json
{ "pk": "SOURCE", "sk": "instagram#openai", "type": "instagram", "username": "openai", "displayName": "OpenAI", "active": true }
```

It must be a Business or Creator account without an age restriction. Set `active` to `false` to
hide one. The next run of the worker picks it up.

### Deploying and checking (dev first)

```bash
pnpm deploy:dev
```

Then, without waiting for the schedule, run the worker once and look at what it did:

```bash
aws lambda invoke --function-name slack-dev-news-social-worker --region us-east-1 /dev/stdout
```

The answer lists the sources read, skipped and failed, and how many posts were written. If
`failed` isn't empty, the reason is on the source's row (`lastError`) and in the function's log
group `/aws/lambda/slack-dev-news-social-worker` (line "social source failed"). An empty answer
with the log line "social news not configured" means the token couldn't be read: check the two
permissions above.

In the app: AI News, tab **Evolving AI**.

## WhatsApp bridge

A person who writes to our WhatsApp number becomes a private channel, marked as WhatsApp; what
the team answers there goes back to their WhatsApp.

- **Inbound:** Meta calls `GET`/`POST /webhooks/whatsapp` (the API's only route without sign-in).
  `whatsapp-webhook` checks the verify token (`GET`) or the `X-Hub-Signature-256` signature
  (`POST`), answers at once and starts `whatsapp-worker`, which posts each message once (by
  WhatsApp's message id) into the contact's channel.
- **One channel per pair of numbers:** its id is `wa_<our phone_number_id>_<their number>`, and
  every message keeps the `phone_number_id` it arrived on or was sent from. Changing our number
  starts new conversations; the earlier ones stay readable and can no longer be answered.
- **A delivery for another `phone_number_id`** than the configured one is logged
  ("whatsapp message discarded", reason "another number") and dropped.
- **Outbound:** a message written in the channel is sent with `POST /<phone_number_id>/messages`
  from the number configured now, and stored only if WhatsApp took it. Plain text only.
- **24 hours:** free text is refused, by the server and in the app, once 24 hours have passed
  since their last message. Templates come in the next phase.
- **Meta's test number** only delivers to its verified recipients: error 131030 is shown in the
  app as "this number isn't on the test number's list of allowed recipients".
- Delivery reports (`statuses`) are received and, for now, only logged when they fail.

### WhatsApp as a remote control (BLUEPRINT section 6)

What a linked person would get as a push notification also reaches their own WhatsApp, from our
number: every message of a DM, every message of a private channel they are in, and the public
ones that mention them, only while they aren't in front of the app. Notifications for one person
wait up to a minute and go out as one message. A secret or a Vault card is announced without its
content. Customers' conversations are not announced.

Who is linked is one parameter for both stages, set by hand (`email=number`, E.164 without `+`,
separated by commas; `none` or no parameter turns it off; read again within five minutes):

```bash
aws ssm put-parameter --region us-east-1 --type String --overwrite --name /mindfultech/meta/linked-phones --value "ana@mindfultech.ec=593991234567,carlos@mindfultech.ec=593987654321"
```

WhatsApp lets our number write freely only for 24 hours after the person last wrote to it. So
each linked person writes `ayuda` to the number once to start, and anything they write later
reopens the 24 hours. While they are closed nothing is sent; the next time they write, the answer
says how many notifications they missed. Commands: `pausa`, `reanudar`, `ayuda`.

Answering: a swipe on a notification and a text posts it in that conversation (in that thread,
if the notification was a thread's), as an ordinary message of that person marked "via
WhatsApp". `#channel text` or `@person text` starts one (a unique beginning of the name is
enough; a DM must already exist). Without a swipe or a prefix nothing is posted and the bot says
how. What was posted gets WhatsApp's blue ticks instead of an answer. A photo, voice note, video
or document is posted as an attachment (up to 25 MB); what is written under it is the text, and
may start with the `#channel`.

A linked number is the remote control, never a customer: it gets no conversation of its own,
and it can't answer a customer's conversation from WhatsApp. Rows in `slack-<stage>-whatsapp`: `remote#<userId>` (the window, paused, missed),
`batch#<userId>` (what waits for its minute) and `out#<wamid>` (what each WhatsApp message we
sent was about, a month).

**The nudge (optional).** Outside the 24 hours WhatsApp only lets us send an approved template.
Create a Utility template in WhatsApp Manager, Spanish (`es`), no variables, no buttons, named
`slack_mensajes_nuevos`: "Tienes mensajes nuevos en el Slack de MindfulTech. Responde a este
mensaje para verlos." Once Meta approves it:

```bash
aws ssm put-parameter --region us-east-1 --type String --overwrite --name /mindfultech/meta/nudge-template --value slack_mensajes_nuevos
```

From then on, a linked person whose 24 hours are over gets that template once when something
arrives (not again until they write and the window closes again; never while paused). It is the
only message here Meta charges for. `--value none` turns it off. A template in another language
is `name:language` (`slack_mensajes_nuevos:es_EC`).

To check on `SlackDev` without Meta, start the worker by hand with a notification
(`{"kind":"notify","userIds":["<userId>"],"notice":{"channelId":"c","sk":"s","head":"*#test* · Ana","body":"Hola"}}`)
and read its log: ids and counts only, never a text, a number or the token.

### Parameters (Parameter Store, per stage)

Read at run time and cached five minutes: a change takes effect within five minutes, with no
deploy. The stack never creates or overwrites them.

| Parameter                                | Value                                                    |
| ---------------------------------------- | -------------------------------------------------------- |
| `/slack/<stage>/whatsapp-enabled`         | `true` turns the bridge on; anything else is off         |
| `/slack/<stage>/whatsapp-phone-number-id` | Our number's id on Meta                                  |
| `/slack/<stage>/whatsapp-waba-id`         | The WhatsApp Business Account id (templates, next phase) |
| `/slack/<stage>/whatsapp-members`         | Emails or user ids, comma-separated; `none` for nobody   |

Parameter Store can't hold an empty value, so "no members" is the word `none`. With `none` (or
people who don't have an account), the admins see the conversations. The list is applied to a
conversation each time its contact writes, replacing who was in it.

Create them (dev shown; repeat with `prod`):

```bash
aws ssm put-parameter --region us-east-1 --type String --name /slack/dev/whatsapp-phone-number-id --value 1510038015524325
```

```bash
aws ssm put-parameter --region us-east-1 --type String --name /slack/dev/whatsapp-waba-id --value 1999405527699760
```

```bash
aws ssm put-parameter --region us-east-1 --type String --name /slack/dev/whatsapp-members --value none
```

```bash
aws ssm put-parameter --region us-east-1 --type String --name /slack/dev/whatsapp-enabled --value true
```

To change one later, add `--overwrite`. To turn the bridge off: `--value false --overwrite` on
`whatsapp-enabled`.

### The webhook's address

`<TasksApiUrl>/webhooks/whatsapp`, printed by the deploy as the stack output `WhatsAppWebhookUrl`:

```bash
aws cloudformation describe-stacks --region us-east-1 --stack-name SlackDev --query "Stacks[0].Outputs[?OutputKey=='WhatsAppWebhookUrl'].OutputValue" --output text
```

In Meta: App, WhatsApp, Configuration. Callback URL: that address. Verify token: the value of the
parameter `/mindfultech/meta/verify-token`. Then subscribe the field `messages`.

A quick check that the route is up (it must answer 403, not 404):

```bash
curl -i "$(aws cloudformation describe-stacks --region us-east-1 --stack-name SlackDev --query "Stacks[0].Outputs[?OutputKey=='WhatsAppWebhookUrl'].OutputValue" --output text)?hub.mode=subscribe&hub.verify_token=wrong&hub.challenge=1"
```

### Cut-over to the app MindfulTech Core and the real number

The number is +1 440-691-1446 (`phone_number_id` `1510038015524325`, WABA `1999405527699760`,
Cloud API). The deploy that reads the secrets from Parameter Store changes the app secret the
webhook checks signatures with, so the old app's deliveries are refused (401) from that moment:
do the steps right after the deploy to production.

1. Read the callback URL (stack `SlackProd`, output `WhatsAppWebhookUrl`).
2. Meta for Developers, app **MindfulTech Core**, WhatsApp, Configuration, Webhook, Edit.
   Callback URL: that address. Verify token: the value of `/mindfultech/meta/verify-token`.
   Verify and save: Meta calls our `GET`, which answers 200 with the challenge as plain text.
3. Same screen, Webhook fields: subscribe **`messages`**.
4. Check the app is subscribed to the account: `GET /1999405527699760/subscribed_apps` with the
   system user's token; if it isn't listed, `POST` to the same path.
5. Point the bridge at the number:

```bash
aws ssm put-parameter --region us-east-1 --type String --overwrite --name /slack/prod/whatsapp-phone-number-id --value 1510038015524325
```

```bash
aws ssm put-parameter --region us-east-1 --type String --overwrite --name /slack/prod/whatsapp-waba-id --value 1999405527699760
```

6. Wait five minutes, write to the number from a phone and check that the conversation appears
   and that a reply arrives.
7. In the previous Meta app, remove the webhook. Delete the two Secrets Manager secrets that are
   no longer read (see Secrets).

An app has one callback URL, so it points at production; `SlackDev` is tried with signed sample
deliveries. Conversations of the previous number stay in the app, read-only.
