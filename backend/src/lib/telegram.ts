import { errorFields, log } from "./logger";
import { optionalSecret } from "./secret";

// ---------------------------------------------------------------------------
// Notifications on Telegram: whoever linked their chat with our bot gets there
// what they get as a push. One way only: the bot reads nothing, so there is no
// webhook. Nothing in this file logs a message's text, a chat id or the token.
// ---------------------------------------------------------------------------

/**
 * The SecureString `/slack/<stage>/telegram`, written by
 * `pnpm --filter infra telegram <stage>`. Missing: Telegram is off.
 */
interface TelegramConfig {
  botToken: string;
  /** Where the app lives (`https://…`, no final slash): the button opens a conversation there. */
  appUrl: string;
  /** User id → their private chat with the bot. */
  chats: Record<string, number>;
}

const telegramParameter = optionalSecret("TELEGRAM_CONFIG", "TELEGRAM_PARAMETER");

/** Tests only. */
export const resetTelegram = () => telegramParameter.reset();

export interface TelegramNotice {
  title: string;
  body: string;
  /** App path the button opens, e.g. `/app/ch_general`. */
  path: string;
}

/** Telegram's limit is 4,096 characters; a notification needs far fewer. */
const MAX_TITLE_LENGTH = 200;
const MAX_BODY_LENGTH = 3000;
/** As long as a browser's push service gets (`sendPush` waits for both at once). */
const TIMEOUT_MS = 5000;

function isTelegramConfig(value: unknown): value is TelegramConfig {
  const v = value as Partial<TelegramConfig> | null;
  return (
    typeof v?.botToken === "string" &&
    /^\d+:[\w-]+$/.test(v.botToken) &&
    typeof v.appUrl === "string" &&
    v.appUrl.startsWith("https://") &&
    typeof v.chats === "object" &&
    v.chats !== null
  );
}

async function telegramConfig(): Promise<TelegramConfig | null> {
  const raw = await telegramParameter.get();
  if (!raw) return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (isTelegramConfig(parsed)) return parsed;
  } catch {
    // Reported below, without the value: it holds the token.
  }
  log.error("telegram parameter is malformed");
  return null;
}

const cut = (text: string, length: number) =>
  text.length > length ? `${text.slice(0, length - 1).trimEnd()}…` : text;

/** One message to one chat. Throws with Telegram's own reason, never with the token. */
async function sendMessage(
  { botToken, appUrl }: TelegramConfig,
  chatId: number,
  notice: TelegramNotice,
): Promise<void> {
  const title = cut(notice.title, MAX_TITLE_LENGTH);
  let response: Response;
  try {
    response = await fetch(`https://api.telegram.org/bot${botToken}/sendMessage`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        chat_id: chatId,
        text: `${title}\n${cut(notice.body, MAX_BODY_LENGTH)}`,
        // Bold by position, not by markup: people's text needs no escaping.
        entities: [{ type: "bold", offset: 0, length: title.length }],
        // Telegram would open the links of a private message to preview them.
        link_preview_options: { is_disabled: true },
        reply_markup: { inline_keyboard: [[{ text: "Abrir", url: `${appUrl}${notice.path}` }]] },
      }),
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
  } catch (err) {
    // The token is part of the address, which a network error may quote.
    const reason = err instanceof Error ? `${err.name}: ${err.message}` : "request failed";
    throw new Error(reason.replaceAll(botToken, "[token]"));
  }
  if (response.ok) return;
  const answer = (await response.json().catch(() => null)) as { description?: unknown } | null;
  throw new Error(`HTTP ${response.status}: ${String(answer?.description ?? "no description")}`);
}

/**
 * Sends `notice` to the Telegram of those of `userIds` who linked one. Best
 * effort, like the push it goes with: a failure (Telegram down, the bot
 * blocked) is logged and not retried. Never throws.
 */
export async function sendTelegram(userIds: string[], notice: TelegramNotice): Promise<void> {
  try {
    const config = await telegramConfig();
    if (!config) return;
    await Promise.all(
      userIds.map(async (userId) => {
        const chatId = config.chats[userId];
        if (!chatId) return;
        try {
          await sendMessage(config, chatId, notice);
          log.info("telegram notification sent", { userId });
        } catch (err) {
          log.warn("telegram notification not sent", { userId, ...errorFields(err) });
        }
      }),
    );
  } catch (err) {
    log.error("telegram failed", errorFields(err));
  }
}
