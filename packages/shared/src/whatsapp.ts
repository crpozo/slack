// ---------------------------------------------------------------------------
// WhatsApp bridge (Phase 83): a person who writes to our WhatsApp number is a
// private channel here, marked `whatsapp`; what the team answers in it goes
// back to their WhatsApp. One channel per (our number, their number), so
// changing our number later starts new conversations and leaves the old ones
// as they were, never mixed.
// ---------------------------------------------------------------------------

/** WhatsApp lets a business write freely only this long after the person's last message. */
export const WHATSAPP_WINDOW_MS = 24 * 60 * 60 * 1000;
/** A text message's limit on WhatsApp. */
export const WHATSAPP_MAX_TEXT = 4096;

/** What marks a channel as a WhatsApp conversation. */
export interface WhatsAppContact {
  /** Their number as WhatsApp gives it: digits, country code first, no "+". */
  waId: string;
  /** OUR number's id on Meta (`phone_number_id`) this conversation runs on. */
  phoneNumberId: string;
  /** Their WhatsApp profile name, when they have one. */
  name?: string;
  /** Epoch ms of their newest message: free text is allowed for 24 hours after it. */
  lastInboundAt?: number;
}

/** What a message that came from, or went to, WhatsApp carries. */
export interface WhatsAppMessageInfo {
  direction: "in" | "out";
  /** WhatsApp's id of the message (`wamid…`). */
  wamid: string;
  /** Our number's id it arrived on, or was sent from. */
  phoneNumberId: string;
  /** Their number. */
  waId: string;
  /** Their profile name (inbound). */
  name?: string;
  /** WhatsApp's type when it isn't text ("image", "audio", "document"…): not shown yet. */
  type?: string;
}

const CHANNEL_PREFIX = "wa_";
/** The conversation's channel id: the same for the same two numbers, always. */
export const whatsappChannelId = (phoneNumberId: string, waId: string) =>
  `${CHANNEL_PREFIX}${phoneNumberId}_${waId}`;

/** The author id of a message written by the person on WhatsApp (never a team member's). */
export const whatsappAuthorId = (waId: string) => `whatsapp:${waId}`;
export const isWhatsAppAuthor = (userId: string) => userId.startsWith("whatsapp:");

/** "+593991234567" */
export const formatWaNumber = (waId: string) => `+${waId.replace(/\D/g, "")}`;

/** How the person is called: their profile name, else their number. */
export const whatsappContactName = (contact: Pick<WhatsAppContact, "waId" | "name">) =>
  contact.name?.trim() || formatWaNumber(contact.waId);

/** When free text stops being allowed (epoch ms), or `null` if they never wrote. */
export function whatsappWindowEndsAt(
  contact: Pick<WhatsAppContact, "lastInboundAt"> | undefined,
): number | null {
  return contact?.lastInboundAt ? contact.lastInboundAt + WHATSAPP_WINDOW_MS : null;
}

/** Whether a free-text answer may be sent now. */
export function whatsappWindowOpen(
  contact: Pick<WhatsAppContact, "lastInboundAt"> | undefined,
  now: number,
): boolean {
  const endsAt = whatsappWindowEndsAt(contact);
  return endsAt !== null && now < endsAt;
}
