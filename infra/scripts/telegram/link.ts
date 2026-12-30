/** The Bot API calls the linking script makes (`infra/scripts/telegram.ts`). */

/** What `/slack/<stage>/telegram` holds; `backend/src/lib/telegram.ts` reads it. */
export interface TelegramConfig {
  botToken: string;
  appUrl: string;
  /** User id → their private chat with the bot. */
  chats: Record<string, number>;
}

export type BotCall = <T>(method: string, body?: Record<string, unknown>) => Promise<T>;

/** Calls the Bot API as the bot. Errors carry Telegram's own reason, never the token. */
export function botApi(token: string, fetchImpl: typeof fetch = fetch): BotCall {
  return async <T>(method: string, body: Record<string, unknown> = {}): Promise<T> => {
    let answer: { ok?: boolean; result?: T; description?: string };
    try {
      const response = await fetchImpl(`https://api.telegram.org/bot${token}/${method}`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(body),
      });
      answer = (await response.json()) as typeof answer;
    } catch (err) {
      const reason = err instanceof Error ? err.message : "request failed";
      throw new Error(`Telegram ${method}: ${reason.replaceAll(token, "[token]")}`);
    }
    if (!answer.ok) throw new Error(`Telegram ${method}: ${answer.description ?? "refused"}`);
    return answer.result as T;
  };
}

interface Update {
  update_id: number;
  message?: { text?: string; chat: { id: number; type: string } };
}

/** How long one `getUpdates` waits for something to arrive. */
const POLL_SECONDS = 25;

/**
 * Waits for someone to open the bot through the link that carries `code`
 * (Telegram sends it as `/start <code>`), so whoever else writes to the bot is
 * never linked by mistake. `null` when nobody did before `deadline`.
 */
export async function waitForStart(
  call: BotCall,
  code: string,
  deadline: number,
  now: () => number = Date.now,
): Promise<number | null> {
  let offset = 0;
  while (now() < deadline) {
    const updates = await call<Update[]>("getUpdates", {
      offset,
      timeout: POLL_SECONDS,
      allowed_updates: ["message"],
    });
    for (const { update_id, message } of updates) {
      offset = update_id + 1;
      if (message?.chat.type === "private" && message.text === `/start ${code}`) {
        return message.chat.id;
      }
    }
  }
  return null;
}
