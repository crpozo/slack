import { RemovalPolicy } from "aws-cdk-lib";

export type Stage = "dev" | "prod";

/** Dev resources are disposable; prod resources survive a stack deletion. */
export function removalPolicyFor(stage: Stage): RemovalPolicy {
  return stage === "prod" ? RemovalPolicy.RETAIN : RemovalPolicy.DESTROY;
}

/**
 * SecureString with this stage's Web Push VAPID keys, created by
 * `pnpm --filter infra vapid <stage>` (CloudFormation can't create SecureStrings,
 * and keeping it out of the stack keeps the keys out of every template).
 */
export const vapidParameterName = (stage: Stage) => `/slack/${stage}/vapid`;

/**
 * SecureString with this stage's Telegram bot token and who linked their chat,
 * written by `pnpm --filter infra telegram <stage>`. Missing: no notifications
 * on Telegram.
 */
export const telegramParameterName = (stage: Stage) => `/slack/${stage}/telegram`;

/**
 * Phase 43: SecureString with this stage's OpenAI API key (Whisper), put there
 * by hand once (see the README); only the `call-transcribe` Lambda reads it.
 */
export const openaiKeyParameterName = (stage: Stage) => `/slack/${stage}/openai-api-key`;

/**
 * Phase 44, optional: a GitHub token (any fine-grained token with no extra
 * permissions) that lifts the AI Skills importer's API limit from 60 to 5,000
 * requests an hour. Only the `skills` Lambda reads it.
 */
/**
 * Phase 61, optional: an ElevenLabs API key (SecureString) for the AI News
 * audio, and the id of the voice to use (a plain String; a stock voice when
 * absent). Without the key the summary is read by Amazon Polly, as before.
 * Only the news worker reads them.
 */
export const elevenLabsKeyParameterName = (stage: Stage) => `/slack/${stage}/elevenlabs-api-key`;
export const elevenLabsVoiceParameterName = (stage: Stage) => `/slack/${stage}/elevenlabs-voice-id`;

export const githubTokenParameterName = (stage: Stage) => `/slack/${stage}/github-token`;

/**
 * Phase 65: a GitHub token that may start workflows (fine-grained, this
 * repository only, Actions: read and write). The tasks Lambda uses it to start
 * the `ai-task` workflow when an admin hands a task to the AI. Until it
 * exists, "Hacer con IA" says it isn't set up.
 */
export const githubActionsTokenParameterName = (stage: Stage) =>
  `/slack/${stage}/github-actions-token`;

/**
 * Phase 64: who sees Platform Insights. A plain String with e-mail addresses
 * separated by commas, set by hand (`aws ssm put-parameter`), so no address
 * lives in the code. Nobody sees the section until it exists.
 */
export const insightsOwnersParameterName = (stage: Stage) => `/slack/${stage}/insights-owners`;

/**
 * Phase 82: Meta. The Graph API version every call uses, our own Instagram
 * account (Business Discovery is asked through it) and the name of the
 * Secrets Manager secret with the token Instagram is read with (a plain
 * string; WhatsApp has its own, below). The token is shared by both stages;
 * its value is never in a template.
 */
export const META_GRAPH_VERSION = "v25.0";
export const META_IG_USER_ID = "17841460003423969";
export const META_TOKEN_SECRET_NAME = "mindfultech/whatsapp/token";

/**
 * Phase 83: the WhatsApp bridge. Which number we are, who sees the
 * conversations and whether the bridge is on are parameters, read at run
 * time (cached five minutes): changing the number is changing them, with no
 * deploy. Created by hand (see docs/meta.md), never by the stack, so a
 * deploy can't put an old value back.
 */
export const whatsappPhoneNumberIdParameterName = (stage: Stage) =>
  `/slack/${stage}/whatsapp-phone-number-id`;
export const whatsappWabaIdParameterName = (stage: Stage) => `/slack/${stage}/whatsapp-waba-id`;
export const whatsappMembersParameterName = (stage: Stage) => `/slack/${stage}/whatsapp-members`;
export const whatsappEnabledParameterName = (stage: Stage) => `/slack/${stage}/whatsapp-enabled`;
/**
 * The Meta app WhatsApp runs on ("MindfulTech Core"): its system user's token,
 * its app secret (signs webhook deliveries) and the webhook's verify token.
 * SecureString parameters under the default `aws/ssm` key, created by hand
 * and shared by both stages; their values are never in a template.
 */
export const META_SYSTEM_USER_TOKEN_PARAMETER = "/mindfultech/meta/system-user-token";
export const META_APP_SECRET_PARAMETER = "/mindfultech/meta/app-secret";
export const META_VERIFY_TOKEN_PARAMETER = "/mindfultech/meta/verify-token";
/**
 * WhatsApp as a remote control (BLUEPRINT 6): whose phone is whose, as
 * `email=number` pairs set by hand. Missing or `none`: nobody is notified.
 */
export const WHATSAPP_LINKED_PHONES_PARAMETER = "/mindfultech/meta/linked-phones";
/**
 * The approved Utility template sent once to a linked person whose 24 hours
 * are over (`name` or `name:language`). Missing or `none`: nothing is sent.
 */
export const WHATSAPP_NUDGE_TEMPLATE_PARAMETER = "/mindfultech/meta/nudge-template";
/** The worker's name, for the functions that start it without depending on its construct. */
export const whatsappWorkerFunctionName = (stage: Stage) => `slack-${stage}-whatsapp-worker`;
/** The public route Meta calls. */
export const WHATSAPP_WEBHOOK_PATH = "/webhooks/whatsapp";
