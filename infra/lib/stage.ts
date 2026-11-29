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
 * Secrets Manager secret with the system user's token (a plain string). The
 * token is shared by both stages; its value is never in a template.
 */
export const META_GRAPH_VERSION = "v23.0";
export const META_IG_USER_ID = "17841460003423969";
export const META_TOKEN_SECRET_NAME = "mindfultech/whatsapp/token";
