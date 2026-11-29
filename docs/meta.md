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

| Secret (Secrets Manager, us-east-1) | Used by               | Since |
| ----------------------------------- | --------------------- | ----- |
| `mindfultech/whatsapp/token`        | `news-social-worker`  | PR 1  |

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
