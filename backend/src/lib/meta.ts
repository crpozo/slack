import { secretsManagerSecret } from "./secret";

// ---------------------------------------------------------------------------
// Meta's Graph API (Phase 82): one place for its address, its version, the
// token and what its errors mean. The token goes in the Authorization header,
// never in a URL, so no address we log or throw can carry it; error messages
// are Meta's own text, with the token cut out should it ever be echoed.
// ---------------------------------------------------------------------------

/** The Graph API version every call uses (`META_GRAPH_VERSION`, set by the stack). */
export const DEFAULT_GRAPH_VERSION = "v25.0";
export const graphVersion = () => process.env.META_GRAPH_VERSION?.trim() || DEFAULT_GRAPH_VERSION;
export const graphUrl = (path: string) =>
  `https://graph.facebook.com/${graphVersion()}/${path.replace(/^\/+/, "")}`;

/**
 * The token Instagram is read with (AI News, Business Discovery): the Secrets
 * Manager secret named by `META_TOKEN_SECRET_NAME` (or `META_ACCESS_TOKEN` for
 * local runs), cached a few minutes per container. WhatsApp has its own, in
 * Parameter Store (`whatsappToken`, lib/whatsapp.ts).
 */
export const metaToken = secretsManagerSecret("META_ACCESS_TOKEN", "META_TOKEN_SECRET_NAME");

/** Error codes that mean "too many calls": application, user, page and custom rate limits. */
const RATE_LIMIT_CODES = new Set([4, 17, 32, 613]);
/** How long one call to the Graph API may take. */
export const GRAPH_TIMEOUT_MS = 10_000;
/** Usage (percent of the hour's allowance) from which we stop calling for a while. */
export const USAGE_BACKOFF_PERCENT = 90;

/** What `x-business-use-case-usage` and `x-app-usage` say about how close the limit is. */
export interface GraphUsage {
  /** The highest of the percentages reported (0–100+). */
  percent: number;
  /** Minutes until calls are allowed again, when Meta says so. */
  regainMinutes?: number;
}

export class MetaError extends Error {
  constructor(
    message: string,
    /** Meta's error code (0 when the answer had none: a network failure, bad JSON). */
    readonly code: number,
    readonly status: number,
    readonly rateLimited: boolean,
    readonly usage?: GraphUsage,
  ) {
    super(message);
    this.name = "MetaError";
  }
}

const num = (value: unknown) => (typeof value === "number" && Number.isFinite(value) ? value : 0);

/** The usage headers of an answer, or `undefined` when it carries none. */
export function usageOf(headers: Headers): GraphUsage | undefined {
  let percent = 0;
  let regain = 0;
  let seen = false;
  const read = (entry: unknown) => {
    if (!entry || typeof entry !== "object") return;
    const e = entry as Record<string, unknown>;
    seen = true;
    percent = Math.max(percent, num(e.call_count), num(e.total_cputime), num(e.total_time));
    regain = Math.max(regain, num(e.estimated_time_to_regain_access));
  };
  for (const name of ["x-business-use-case-usage", "x-app-usage"]) {
    const raw = headers.get(name);
    if (!raw) continue;
    try {
      const parsed: unknown = JSON.parse(raw);
      if (name === "x-app-usage") read(parsed);
      else if (parsed && typeof parsed === "object") {
        // { "<business id>": [{ call_count, total_cputime, total_time, … }] }
        for (const list of Object.values(parsed)) {
          if (Array.isArray(list)) list.forEach(read);
        }
      }
    } catch {
      // A header we can't read tells us nothing.
    }
  }
  return seen ? { percent, ...(regain > 0 && { regainMinutes: regain }) } : undefined;
}

export interface GraphResult<T> {
  data: T;
  usage?: GraphUsage;
}

/** One call to the Graph API; `MetaError` for anything but a 2xx with JSON and no `error`. */
async function graphCall<T>(
  url: string,
  init: RequestInit,
  token: string,
  fetchImpl: typeof fetch,
): Promise<GraphResult<T>> {
  const clean = (text: string) => text.split(token).join("[token]").slice(0, 300);
  let response: Response;
  try {
    response = await fetchImpl(url, {
      ...init,
      headers: {
        ...(init.headers as Record<string, string> | undefined),
        authorization: `Bearer ${token}`,
        accept: "application/json",
      },
      signal: AbortSignal.timeout(GRAPH_TIMEOUT_MS),
    });
  } catch (err) {
    throw new MetaError(
      clean(err instanceof Error ? `${err.name}: ${err.message}` : "request failed"),
      0,
      0,
      false,
    );
  }
  const usage = usageOf(response.headers);
  let body: unknown;
  try {
    body = await response.json();
  } catch {
    throw new MetaError(`unreadable answer (HTTP ${response.status})`, 0, response.status, false);
  }
  const error = (body as { error?: Record<string, unknown> } | null)?.error;
  if (!response.ok || error) {
    const code = num(error?.code);
    throw new MetaError(
      clean(typeof error?.message === "string" ? error.message : `HTTP ${response.status}`),
      code,
      response.status,
      RATE_LIMIT_CODES.has(code) || response.status === 429,
      usage,
    );
  }
  return { data: body as T, usage };
}

/**
 * `GET` on the Graph API. Throws `MetaError` for anything but a 2xx with
 * JSON: Meta's own error (its code says whether it's a rate limit), a timeout
 * or an unreadable answer.
 */
export function graphGet<T>(
  path: string,
  params: Record<string, string>,
  token: string,
  fetchImpl: typeof fetch = fetch,
): Promise<GraphResult<T>> {
  return graphCall<T>(
    `${graphUrl(path)}?${new URLSearchParams(params).toString()}`,
    {},
    token,
    fetchImpl,
  );
}

/** `POST` of a JSON body on the Graph API; errors as `graphGet`'s. */
export function graphPost<T>(
  path: string,
  body: unknown,
  token: string,
  fetchImpl: typeof fetch = fetch,
): Promise<GraphResult<T>> {
  return graphCall<T>(
    graphUrl(path),
    { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) },
    token,
    fetchImpl,
  );
}
