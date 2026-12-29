import { createHash } from "node:crypto";
import { DeleteCommand, PutCommand, QueryCommand } from "@aws-sdk/lib-dynamodb";
import {
  isAllowedPushEndpoint,
  type PushPayload,
  type PushSubscriptionJSON,
} from "@mindfultech/shared";
import webpush, { WebPushError } from "web-push";
import { ddb, tables } from "./ddb";
import { errorFields, log } from "./logger";
import { sendTelegram } from "./telegram";
import { vapidConfig } from "./vapid";

/**
 * Rows of `push-subscriptions`: one per browser/device a user enabled push on.
 *   `{ userId, sk: sha256(endpoint), subscription, userAgent, createdAt }`
 */
export interface PushSubscriptionItem {
  userId: string;
  sk: string;
  subscription: PushSubscriptionJSON;
  userAgent?: string;
  createdAt: number;
}

/** Messages older than this aren't worth a notification. */
const PUSH_TTL_SECONDS = 60 * 60;

const sha256 = (text: string) => createHash("sha256").update(text).digest("base64url");

export const endpointKey = (endpoint: string) => sha256(endpoint);

/**
 * The push's `Topic` (RFC 8030: up to 32 base64url characters): while a device is
 * offline, a newer push replaces the waiting one with the same topic. A hash and not
 * the tag itself: Apple decodes it, and answers `BadWebPushTopic` to a length base64
 * can't have, like the 29 characters of a channel's id.
 */
const pushTopic = (tag: string) => sha256(tag).slice(0, 32);

export async function saveSubscription(
  userId: string,
  subscription: PushSubscriptionJSON,
  userAgent: string | undefined,
): Promise<void> {
  const item: PushSubscriptionItem = {
    userId,
    sk: endpointKey(subscription.endpoint),
    subscription,
    ...(userAgent && { userAgent: userAgent.slice(0, 256) }),
    createdAt: Date.now(),
  };
  await ddb.send(new PutCommand({ TableName: tables.pushSubscriptions, Item: item }));
}

export async function deleteSubscription(userId: string, endpoint: string): Promise<void> {
  await ddb.send(
    new DeleteCommand({
      TableName: tables.pushSubscriptions,
      Key: { userId, sk: endpointKey(endpoint) },
    }),
  );
}

async function subscriptionsOf(userId: string): Promise<PushSubscriptionItem[]> {
  const { Items } = await ddb.send(
    new QueryCommand({
      TableName: tables.pushSubscriptions,
      KeyConditionExpression: "userId = :u",
      ExpressionAttributeValues: { ":u": userId },
    }),
  );
  return (Items ?? []) as PushSubscriptionItem[];
}

/**
 * Notifies `userIds`: `payload` to every device of theirs, and the same to
 * their Telegram if they linked it. Never throws: the message was already
 * delivered over WebSocket, a notification is a bonus.
 * @param fullText what Telegram shows instead of `payload.body`, a push's short preview.
 * @returns how many notifications the push services accepted (Telegram's aren't counted).
 */
export async function sendPush(
  userIds: string[],
  payload: PushPayload,
  fullText = payload.body,
): Promise<number> {
  if (userIds.length === 0) return 0;
  const [sent] = await Promise.all([
    sendWebPush(userIds, payload),
    sendTelegram(userIds, { title: payload.title, body: fullText, path: payload.url }),
  ]);
  return sent;
}

/** To every device; subscriptions the push service reports gone (404/410) are deleted. */
async function sendWebPush(userIds: string[], payload: PushPayload): Promise<number> {
  try {
    const vapid = await vapidConfig();
    if (!vapid) return 0;
    const rows = (await Promise.all(userIds.map(subscriptionsOf))).flat();
    if (rows.length === 0) {
      // Nobody asked has push turned on (on any device): nothing to send.
      log.info("push skipped: no subscribed devices", { users: userIds.length });
      return 0;
    }
    const body = JSON.stringify(payload);
    const results = await Promise.allSettled(
      rows.map(async (row) => {
        // Re-checked on send too: rows written before validation existed, or by hand.
        if (!isAllowedPushEndpoint(row.subscription.endpoint)) {
          throw new Error("disallowed push endpoint");
        }
        try {
          await webpush.sendNotification(row.subscription, body, {
            vapidDetails: vapid,
            TTL: PUSH_TTL_SECONDS,
            urgency: "high",
            topic: pushTopic(payload.tag),
            timeout: 5000,
          });
        } catch (err) {
          // Which device and what the push service answered: a 403 from Apple is a
          // VAPID mismatch, a 410 an uninstalled app, a 413/400 a payload problem.
          log.warn("push rejected", {
            userId: row.userId,
            host: new URL(row.subscription.endpoint).host,
            userAgent: row.userAgent,
            ...(err instanceof WebPushError
              ? { statusCode: err.statusCode, response: err.body?.slice(0, 200) }
              : errorFields(err)),
          });
          if (err instanceof WebPushError && (err.statusCode === 404 || err.statusCode === 410)) {
            await deleteSubscription(row.userId, row.subscription.endpoint);
            log.info("removed expired push subscription", { userId: row.userId });
          }
          throw err;
        }
      }),
    );
    const sent = results.filter((r) => r.status === "fulfilled").length;
    if (sent < rows.length) {
      log.warn("some pushes failed", { attempted: rows.length, sent });
    }
    return sent;
  } catch (err) {
    log.error("push failed", errorFields(err));
    return 0;
  }
}
