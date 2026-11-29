import { GetParameterCommand, ParameterNotFound, SSMClient } from "@aws-sdk/client-ssm";
import { errorFields, log } from "./logger";

let ssm: SSMClient | undefined;

/**
 * An optional secret: the environment variable `envName` when set (local
 * runs, tests), else the SecureString parameter named by `parameterEnv`
 * (deployed Lambdas; the value never sits in a template or the function's
 * configuration). `null` while neither is set. Cached per container for a few minutes
 * (`SECRET_TTL_MS`), so a parameter stored or replaced later is picked up
 * without a redeploy.
 */
const SECRET_TTL_MS = 5 * 60_000;

/** A secret read at most every `SECRET_TTL_MS`; `null` while it isn't set anywhere. */
export interface CachedSecret {
  get(): Promise<string | null>;
  /** Tests only. */
  reset(): void;
}

/** The cache both stores share: one read per container every few minutes, failures retried. */
function cachedSecret(envName: string, load: () => Promise<string | null>): CachedSecret {
  let cached: Promise<string | null> | undefined;
  let loadedAt = 0;
  return {
    get(): Promise<string | null> {
      if (cached && Date.now() - loadedAt > SECRET_TTL_MS) cached = undefined;
      if (!cached) loadedAt = Date.now();
      cached ??= load().catch((err: unknown) => {
        cached = undefined; // retry on the next call
        log.warn(`couldn't load ${envName}`, errorFields(err));
        return null;
      });
      return cached;
    },
    reset(): void {
      cached = undefined;
      ssm = undefined;
    },
  };
}

export function optionalSecret(envName: string, parameterEnv: string): CachedSecret {
  return cachedSecret(envName, async () => {
    const fromEnv = process.env[envName]?.trim();
    if (fromEnv) return fromEnv;
    const name = process.env[parameterEnv];
    if (!name) return null;
    ssm ??= new SSMClient({});
    try {
      const { Parameter } = await ssm.send(
        new GetParameterCommand({ Name: name, WithDecryption: true }),
      );
      return Parameter?.Value?.trim() || null;
    } catch (err) {
      if (err instanceof ParameterNotFound) return null;
      throw err;
    }
  });
}

/** Parameter Store's own door to Secrets Manager: `GetParameter` on this name reads the secret. */
export const SECRETS_MANAGER_REFERENCE = "/aws/reference/secretsmanager/";

/**
 * The same, for a secret kept in AWS Secrets Manager (Phase 82: Meta's token
 * and app secret live there, as plain strings). Read by name: the name of the
 * secret is in the variable `secretNameEnv`, its value never in the function's
 * configuration, a log line or an error message. `null` while the secret
 * doesn't exist or has no string value.
 *
 * It is read through Parameter Store's reference to Secrets Manager
 * (`/aws/reference/secretsmanager/<name>`), which returns the secret's string
 * as it is: the same `GetSecretValue` under this function's own role, with the
 * client every Lambda already bundles instead of a second SDK package. The
 * role needs `secretsmanager:GetSecretValue` on the secret and
 * `ssm:GetParameter` on that reference (see infra's `grantReadSecret`).
 */
export function secretsManagerSecret(envName: string, secretNameEnv: string): CachedSecret {
  return cachedSecret(envName, async () => {
    const fromEnv = process.env[envName]?.trim();
    if (fromEnv) return fromEnv;
    const name = process.env[secretNameEnv];
    if (!name) return null;
    ssm ??= new SSMClient({});
    try {
      const { Parameter } = await ssm.send(
        new GetParameterCommand({
          Name: `${SECRETS_MANAGER_REFERENCE}${name}`,
          WithDecryption: true,
        }),
      );
      return Parameter?.Value?.trim() || null;
    } catch (err) {
      if (err instanceof ParameterNotFound) return null;
      throw err;
    }
  });
}
