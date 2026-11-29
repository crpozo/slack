import { InvokeCommand, LambdaClient } from "@aws-sdk/client-lambda";
import type { APIGatewayProxyEventV2, APIGatewayProxyResultV2 } from "aws-lambda";
import { requireEnv } from "../lib/env";
import { errorFields, log } from "../lib/logger";
import {
  metaAppSecret,
  validSignature,
  verifyChallenge,
  webhookVerifyToken,
} from "../lib/whatsapp";

let lambda: LambdaClient | undefined;
const text = (statusCode: number, body: string): APIGatewayProxyResultV2 => ({
  statusCode,
  headers: { "content-type": "text/plain" },
  body,
});

/**
 * `GET` and `POST /webhooks/whatsapp` (Phase 83): the one public route of the
 * API, called by Meta, with no sign-in.
 *
 * `GET` is Meta registering the webhook: the challenge is echoed only when
 * the verify token matches ours. `POST` is a delivery: its signature
 * (`X-Hub-Signature-256`, an HMAC of the raw bytes under our app secret) is
 * checked before anything is read; a valid one is handed to the worker
 * without waiting, and Meta gets its 200 at once (it retries what isn't
 * acknowledged within seconds). Nothing of a delivery is logged here.
 */
export const handler = async (event: APIGatewayProxyEventV2): Promise<APIGatewayProxyResultV2> => {
  const method = event.requestContext.http.method;
  try {
    if (method === "GET") {
      const token = await webhookVerifyToken.get();
      if (!token) {
        log.error("whatsapp webhook: no verify token");
        return text(503, "Not configured");
      }
      const challenge = verifyChallenge(event.queryStringParameters ?? {}, token);
      if (challenge === null) {
        log.warn("whatsapp webhook verification refused");
        return text(403, "Forbidden");
      }
      log.info("whatsapp webhook verified");
      return text(200, challenge);
    }
    if (method !== "POST") return text(405, "Method not allowed");

    const secret = await metaAppSecret.get();
    if (!secret) {
      // Not acknowledged: Meta delivers it again once the secret is readable.
      log.error("whatsapp webhook: no app secret");
      return text(503, "Not configured");
    }
    const raw = Buffer.from(event.body ?? "", event.isBase64Encoded ? "base64" : "utf8");
    if (!validSignature(raw, event.headers["x-hub-signature-256"], secret)) {
      log.warn("whatsapp webhook signature refused", { bytes: raw.length });
      return text(401, "Invalid signature");
    }
    lambda ??= new LambdaClient({});
    await lambda.send(
      new InvokeCommand({
        FunctionName: requireEnv("WHATSAPP_WORKER_FUNCTION"),
        InvocationType: "Event",
        Payload: new TextEncoder().encode(JSON.stringify({ body: raw.toString("utf8") })),
      }),
    );
    return text(200, "OK");
  } catch (err) {
    // A 500 makes Meta deliver it again; the worker's idempotency makes that safe.
    log.error("whatsapp webhook failed", { method, ...errorFields(err) });
    return text(500, "Error");
  }
};
