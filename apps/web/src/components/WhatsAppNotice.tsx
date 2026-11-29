import {
  formatWaNumber,
  whatsappContactName,
  whatsappWindowEndsAt,
  type Channel,
} from "@mindfultech/shared";

/**
 * Phase 83: above the composer of a WhatsApp conversation. What's written
 * here goes to the person's WhatsApp, as plain text, for 24 hours after their
 * last message; after that WhatsApp only takes approved templates, so the
 * composer is closed and this says why.
 */
export function WhatsAppNotice({ channel, open }: Readonly<{ channel: Channel; open: boolean }>) {
  const contact = channel.whatsapp!;
  const endsAt = whatsappWindowEndsAt(contact);
  return (
    <p
      className={`mx-3 mb-1 flex items-center gap-1.5 rounded-md px-2.5 py-1 text-xs text-ink-secondary sm:mx-4 ${
        open ? "bg-success/10" : "bg-warning/10"
      }`}
      role="note"
      data-whatsapp-notice={open ? "open" : "closed"}
    >
      <span className={`shrink-0 font-semibold ${open ? "text-success" : "text-warning"}`}>
        WhatsApp
      </span>
      <span className="min-w-0">
        {open ? (
          <>
            Your reply is sent to {whatsappContactName(contact)} ({formatWaNumber(contact.waId)}) on
            WhatsApp, as plain text
            {endsAt ? `, until ${windowFmt.format(endsAt)}` : ""}.
          </>
        ) : (
          <>
            {contact.lastInboundAt
              ? "More than 24 hours since their last message"
              : "They haven't written yet"}
            : WhatsApp only allows an approved template now. Templates are coming next; until then
            you can reply once they write again.
          </>
        )}
      </span>
    </p>
  );
}

const windowFmt = new Intl.DateTimeFormat(undefined, {
  weekday: "short",
  hour: "numeric",
  minute: "2-digit",
});
