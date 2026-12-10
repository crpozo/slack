import type { MusicUpdatedEvent } from "@mindfultech/shared";
import {
  describeEventWhen,
  describeTaskActivity,
  describeTasksFromNotes,
  isDirectVacation,
  vacationOwner,
  type BoardEvent,
  type CalendarPushEvent,
} from "@mindfultech/shared";
import { selectName, useChat } from "../store";
import { useNotifications, type AppAlert } from "../store/notifications";
import { useTasks } from "../store/tasks";
import { isAppActive } from "./activity";
import { notifyDesktop } from "./desktop";
import { playMessageSound } from "./sounds";

/** Phase 81: a new music room, or a room's new DJ (said by the server, to everyone on the team). */
export function musicActivity(event: MusicUpdatedEvent, myUserId: string): AlertInput | null {
  const room = event.room;
  if (!room || !event.news || room.djId === myUserId) return null;
  return event.news === "created"
    ? {
        kind: "music",
        title: `🎵 ${room.djName} abrió una sala de música`,
        body: `«${room.name}»: únete para escuchar lo mismo.`,
        url: "/app/music",
      }
    : {
        kind: "music",
        title: `🎧 ${room.djName} es el nuevo DJ`,
        body: `Ahora controla la música de «${room.name}».`,
        url: "/app/music",
      };
}

export type AlertInput = Omit<AppAlert, "id" | "at" | "read">;

const currentPath = () => (typeof location === "undefined" ? "" : location.pathname);

/**
 * Something happened that the person should hear about (a DM, an @mention,
 * board activity). It always lands in the bell; unless they're looking
 * at that very screen, it also plays the message sound (`sound: false` when
 * the caller already played it) and, when the app isn't in front (the desktop
 * app in the background, or Chrome behind another app), shows a system
 * notification.
 */
export function raiseAlert(alert: AlertInput, { sound = true }: { sound?: boolean } = {}): void {
  const active = isAppActive();
  const onScreen = active && currentPath() === alert.url;
  useNotifications.getState().add(alert, onScreen);
  if (onScreen) return;
  if (sound) playMessageSound();
  if (!active) {
    // The desktop app shows its own; a browser in the background shows one from
    // the service worker (Phase 69), since the server may still count this tab as
    // "in front" for a few minutes and send no push.
    void notifyDesktop(alert.title, alert.body).then((shown) => {
      if (!shown) void notifyBrowser(alert);
    });
  }
}

/**
 * A system notification from the open tab, when the person is in another app
 * or tab: the same look as a push, with the conversation as its tag, so the
 * push that may follow for the same chat replaces it instead of doubling it.
 * Only with notifications allowed; never throws.
 */
export async function notifyBrowser(alert: AlertInput): Promise<boolean> {
  try {
    if (typeof Notification === "undefined" || Notification.permission !== "granted") return false;
    const registration = await navigator.serviceWorker?.getRegistration();
    if (!registration) return false;
    await registration.showNotification(alert.title, {
      body: alert.body,
      tag: alert.channelId ?? alert.url,
      renotify: true,
      icon: "/icons/icon-192.png?v=b0ae91fbc6",
      badge: "/icons/badge-96.png?v=b0ae91fbc6",
      data: { url: alert.url, ...(alert.channelId && { channelId: alert.channelId }) },
    } as NotificationOptions);
    return true;
  } catch {
    return false;
  }
}

/**
 * The bell entry for a board event: a task someone else created. Moving a
 * task to another column, like every other board change, only refreshes the
 * board (Phase 81: moves filled the bell and hid the messages).
 */
export function boardActivity(event: BoardEvent, myUserId: string): AlertInput | null {
  if (event.type !== "board.task_created") return null;
  if (!event.by || event.by === myUserId) return null;
  const s = useChat.getState();
  const boardName =
    event.boardName ??
    useTasks.getState().boards.find((b) => b.boardId === event.boardId)?.name ??
    "Board";
  const url = `/app/tasks/${encodeURIComponent(event.boardId)}`;
  // Tasks added together from AI call notes: one entry for the batch, on its first task.
  const batch = event.type === "board.task_created" ? event.batch : undefined;
  if (batch) {
    if (batch.index !== 0) return null;
    const summary = describeTasksFromNotes({
      actorName: selectName(s, event.by),
      boardName,
      count: batch.size,
    });
    return { kind: "task", ...summary, url };
  }
  const { title, body } = describeTaskActivity({
    actorName: selectName(s, event.by),
    boardName,
    task: event.task,
    previousStatus: undefined,
  });
  return { kind: "task", title, body, url };
}

/**
 * The bell entry for a calendar push: someone invited you to a meeting, or
 * an admin decided your vacation request, or (admins) someone registered
 * vacation days directly, with no request to review. Other changes only
 * refresh the view.
 */
export function calendarActivity(
  push: CalendarPushEvent,
  myUserId: string,
  myRole?: string,
): AlertInput | null {
  if (push.type === "calendar.event_deleted" || push.by === myUserId) return null;
  const { event } = push;
  const url = "/app/calendar";
  if (push.type === "calendar.event_created" && event.type === "meeting") {
    if (!event.participants.includes(myUserId)) return null;
    const organizer = selectName(useChat.getState(), push.by);
    return {
      kind: "calendar",
      title: `${organizer} invited you to “${event.title}”`,
      body: describeEventWhen(event),
      url,
    };
  }
  if (
    push.type === "calendar.event_created" &&
    event.type === "vacation" &&
    isDirectVacation(event) &&
    myRole === "admin"
  ) {
    const who = selectName(useChat.getState(), vacationOwner(event));
    return {
      kind: "calendar",
      title: `${who} registered vacation`,
      body: `${describeEventWhen(event)} · ${event.days} ${event.days === 1 ? "day" : "days"}, no approval`,
      url,
    };
  }
  if (push.type === "calendar.event_updated" && push.decision && event.type === "vacation") {
    if (vacationOwner(event) !== myUserId) return null;
    const note = event.decisionNote ? ` · ${event.decisionNote}` : "";
    return {
      kind: "calendar",
      title: `Vacation ${push.decision}`,
      body: `${describeEventWhen(event)}${note}`,
      url,
    };
  }
  return null;
}
