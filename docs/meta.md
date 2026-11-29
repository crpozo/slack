# Meta integrations

How the platform talks to Meta's Graph API, what it needs in AWS, and how to deploy and check it.
Nothing here is a secret: tokens live only in AWS Secrets Manager.

## Configuration

| What                      | Where                                          | Value                                |
| ------------------------- | ---------------------------------------------- | ------------------------------------ |
| Graph API version         | `infra/lib/stage.ts` (`META_GRAPH_VERSION`)    | `v23.0`                              |
| Our Instagram user id     | `infra/lib/stage.ts` (`META_IG_USER_ID`)       | `17841460003423969` (@mindfultech.ec) |
| Token's secret (by name)  | `infra/lib/stage.ts` (`META_TOKEN_SECRET_NAME`) | `mindfultech/whatsapp/token`         |

The stack passes these to the Lambdas as environment variables; changing one is a deploy.

## Secrets

| Secret (Secrets Manager, us-east-1)     | Used by                         | Since |
| --------------------------------------- | ------------------------------- | ----- |
| `mindfultech/whatsapp/token`            | `news-social-worker`, `message` | PR 1  |
| `mindfultech/meta/app-secret`           | `whatsapp-webhook`              | PR 2  |
| `mindfultech/meta/webhook-verify-token` | `whatsapp-webhook`              | PR 2  |

Each is a plain string, read at run time by name and cached five minutes per Lambda container
(`backend/src/lib/secret.ts`, `secretsManagerSecret`). The read goes through Parameter Store's
reference to Secrets Manager (`/aws/reference/secretsmanager/<name>`), so a function's role gets
exactly two statements per secret (`infra/lib/vapid.ts`, `grantReadSecret`):

- `secretsmanager:GetSecretValue` on `arn:aws:secretsmanager:us-east-1:<account>:secret:<name>-*`
- `ssm:GetParameter` on `arn:aws:ssm:us-east-1:<account>:parameter/aws/reference/secretsmanager/<name>`

If a secret is encrypted with a customer-managed KMS key (not the default `aws/secretsmanager`),
the role also needs `kms:Decrypt` on that key; the stack doesn't grant it.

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
aws ssm put-parameter --region us-east-1 --type String --name /slack/dev/whatsapp-phone-number-id --value 1426359027232021
```

```bash
aws ssm put-parameter --region us-east-1 --type String --name /slack/dev/whatsapp-waba-id --value 998887046627903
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
secret `mindfultech/meta/webhook-verify-token`. Then subscribe the field `messages`.

A quick check that the route is up (it must answer 403, not 404):

```bash
curl -i "$(aws cloudformation describe-stacks --region us-east-1 --stack-name SlackDev --query "Stacks[0].Outputs[?OutputKey=='WhatsAppWebhookUrl'].OutputValue" --output text)?hub.mode=subscribe&hub.verify_token=wrong&hub.challenge=1"
```

### Switching to the real number (configuration only)

No code and no deploy. In this order:

1. In Meta, add and verify the real number in the WhatsApp Business Account, and note its
   `phone_number_id` and the account's id (WABA).
2. Make sure the system user behind `mindfultech/whatsapp/token` has access to that account
   (`whatsapp_business_messaging`, `whatsapp_business_management`). If a new token is issued,
   put it in the same secret; it is picked up within five minutes.
3. Subscribe the app to that account's webhooks (`POST /<WABA_ID>/subscribed_apps` with the
   token, or from the app's WhatsApp configuration), field `messages`. The callback URL and
   verify token stay the same.
4. Update the parameters with `--overwrite`: `whatsapp-phone-number-id`, then `whatsapp-waba-id`.
5. Put the people who answer in `whatsapp-members`.
6. Wait five minutes, write to the real number from a phone and check that the conversation
   appears and that a reply arrives.

From then on, deliveries for the test number are discarded, and the test number's
conversations stay in the app, read-only.

### Stack size

CloudFormation allows 500 resources per stack. The production stack has 379, and
`infra/test/whatsapp.test.ts` fails above 400, so there is warning long before a deploy fails.
Two things keep it there (`infra/test/stack-size.test.ts`):

- **One `AWS::Lambda::Permission` per function for the whole HTTP API**, not one per route
  (`integrate` in `infra/lib/tasks-api.ts`). A new route costs one resource.
- **A function's IAM permissions are part of its role** (`Policies` of the `AWS::IAM::Role`),
  not an `AWS::IAM::Policy` next to it (`infra/lib/inline-policies.ts`). Grants are written as
  before; a new function costs its role, log group and, on the HTTP API, an integration and a
  permission.

If it grows towards the bound again, what is left to take, in order of care needed:

1. Fewer routes: `GET`/`POST`/`PUT`/`DELETE /prefix/{proxy+}` for a Lambda that owns a whole
   prefix (about 25 resources). The handlers dispatch on API Gateway's `routeKey`, so they
   would need to match the path themselves. Not `ANY`: with the JWT authorizer an `ANY` route
   also takes the browsers' CORS preflight (`OPTIONS`), which carries no token.
2. A nested stack, for new resources only. Moving existing ones changes their logical ids,
   which CloudFormation treats as delete and create: the tables (fixed names, kept on delete),
   functions and log groups (fixed names) would fail with "already exists".
