import { PutCommand } from "@aws-sdk/lib-dynamodb";
import {
  newMessageSk,
  whatsappAuthorId,
  type Message,
  type ServerEvent,
} from "@mindfultech/shared";
import { ulid } from "ulid";
import { deliver, listConnections } from "../lib/broadcast";
import { channelAudience, touchChannel } from "../lib/channels";
import { ddb, tables } from "../lib/ddb";
import { errorFields, log } from "../lib/logger";
import { storedMessage } from "../lib/messages";
import {
  claimMessage,
  ensureContactChannel,
  parseWebhook,
  releaseMessage,
  resolveMembers,
  whatsappConfig,
  type InboundMessage,
} from "../lib/whatsapp";

/** What one delivery did, for the logs and the tests. */
export interface WebhookRun {
  posted: number;
  /** Delivered before (Meta's retry): not posted again. */
  duplicates: number;
  /** For a number that isn't the configured one, or while the bridge is off. */
  discarded: number;
}

/** What a message that isn't text reads as, until its content is shown (the next phase). */
const placeholder = (type: string) =>
  `[${type}] This kind of WhatsApp message can't be shown here yet.`;

async function post(inbound: InboundMessage, memberIds: string[], now: number): Promise<void> {
  const { channel, created } = await ensureContactChannel(inbound, memberIds);
  const message: Message = {
    messageId: ulid(now),
    channelId: channel.channelId,
    sk: newMessageSk(now),
    userId: whatsappAuthorId(inbound.waId),
    userEmail: "",
    text: inbound.text ?? placeholder(inbound.type),
    attachments: [],
    createdAt: now,
    reactions: {},
    whatsapp: {
      direction: "in",
      wamid: inbound.wamid,
      phoneNumberId: inbound.phoneNumberId,
      waId: inbound.waId,
      ...(inbound.name && { name: inbound.name }),
      ...(inbound.text === undefined && { type: inbound.type }),
    },
  };
  await ddb.send(
    new PutCommand({
      TableName: tables.messages,
      Item: storedMessage(message),
      ConditionExpression: "attribute_not_exists(sk)",
    }),
  );
  await touchChannel(channel.channelId, now);
  // Stored: from here on a failure must not make the retry post it again.
  try {
    const shown = { ...channel, lastMessageAt: Math.max(now, channel.lastMessageAt ?? 0) };
    const inAudience = channelAudience(channel);
    const connections = (await listConnections()).filter(inAudience);
    const channelEvent: ServerEvent = created
      ? { type: "channel.created", channel: shown }
      : { type: "channel.updated", channel: shown };
    await deliver(connections, () => channelEvent);
    await deliver(connections, () => ({ type: "message.new", message, clientId: "" }));
  } catch (err) {
    log.error("whatsapp message not announced", {
      channelId: channel.channelId,
      ...errorFields(err),
    });
  }
  log.info("whatsapp message posted", {
    channelId: channel.channelId,
    messageId: message.messageId,
    type: inbound.type,
    newChannel: created,
  });
}

/**
 * Posts a verified webhook delivery (Phase 83), started by `whatsapp-webhook`
 * without waiting. Each message is posted once, whatever Meta retries: its
 * WhatsApp id is claimed first, and a claim that fails to post is released
 * so the retry takes it. A message for a number that isn't the configured
 * one is logged and dropped, as is everything while the bridge is off.
 */
export const handler = async (event: { body?: string }): Promise<WebhookRun> => {
  const run: WebhookRun = { posted: 0, duplicates: 0, discarded: 0 };
  let payload: unknown;
  try {
    payload = JSON.parse(event.body ?? "");
  } catch {
    log.warn("whatsapp delivery isn't JSON");
    return run;
  }
  const { messages, statuses } = parseWebhook(payload);
  for (const status of statuses) {
    if (status.status === "failed") {
      log.warn("whatsapp message not delivered", {
        wamid: status.wamid,
        errorCode: status.errorCode,
      });
    }
  }
  if (messages.length === 0) return run;

  const config = await whatsappConfig();
  const mine = messages.filter((message) => {
    if (config.enabled && message.phoneNumberId === config.phoneNumberId) return true;
    run.discarded += 1;
    log.warn("whatsapp message discarded", {
      reason: config.enabled ? "another number" : "bridge off",
      phoneNumberId: message.phoneNumberId,
      wamid: message.wamid,
    });
    return false;
  });
  if (mine.length === 0) return run;

  const memberIds = await resolveMembers(config.members);
  let failure: unknown;
  for (const message of mine) {
    const now = Date.now();
    if (!(await claimMessage(message.wamid, now))) {
      run.duplicates += 1;
      log.info("whatsapp message already posted", { wamid: message.wamid });
      continue;
    }
    try {
      await post(message, memberIds, now);
      run.posted += 1;
    } catch (err) {
      failure = err;
      log.error("whatsapp message not posted", { wamid: message.wamid, ...errorFields(err) });
      await releaseMessage(message.wamid).catch((e: unknown) =>
        log.error("whatsapp claim not released", { wamid: message.wamid, ...errorFields(e) }),
      );
    }
  }
  // Thrown after the rest were handled: Lambda runs the delivery again for what failed.
  if (failure) throw failure instanceof Error ? failure : new Error("whatsapp delivery failed");
  return run;
};
