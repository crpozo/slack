import type { BoardEvent, CalendarPushEvent, Task, VacationEvent } from "@mindfultech/shared";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const task: Task = {
  taskId: "t_1",
  boardId: "b_1",
  title: "Fix login",
  description: "",
  status: "DONE",
  assigneeId: null,
  project: "",
  notes: "",
  attachments: [],
  createdBy: "u_ana",
  createdAt: 1,
  updatedAt: 2,
  doneAt: 2,
  isArchived: false,
};

const sounds = { playMessageSound: vi.fn() };
const desktop = { notifyDesktop: vi.fn().mockResolvedValue(true) };
let active = false;

vi.mock("./sounds", () => sounds);
vi.mock("./desktop", () => desktop);
vi.mock("./activity", () => ({ isAppActive: () => active }));

beforeEach(() => {
  active = false;
  vi.stubGlobal("location", { pathname: "/app/ch_general" });
  vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => {} });
});
afterEach(() => {
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

describe("boardActivity", async () => {
  const { boardActivity } = await import("./alerts");
  const { useChat } = await import("../store");
  useChat.setState({
    users: { u_ana: { userId: "u_ana", email: "ana@x.ec", displayName: "Ana", updatedAt: 0 } },
  });

  it("announces a task someone else created; a move to another column isn't a notification", () => {
    const created: BoardEvent = {
      type: "board.task_created",
      boardId: "b_1",
      task: { ...task, status: "TODO" },
      by: "u_ana",
      boardName: "Website",
    };
    expect(boardActivity(created, "u_me")).toEqual({
      kind: "task",
      title: "Website",
      body: "Ana added “Fix login” to To Do",
      url: "/app/tasks/b_1",
    });
    const moved: BoardEvent = {
      type: "board.task_updated",
      boardId: "b_1",
      task,
      by: "u_ana",
      boardName: "Website",
      previousStatus: "IN_PROGRESS",
    };
    expect(boardActivity(moved, "u_me")).toBeNull();
  });

  it("tasks added together from AI notes raise one alert for the batch", () => {
    const batch = (index: number): BoardEvent => ({
      type: "board.task_created",
      boardId: "b_1",
      task: { ...task, status: "TODO" },
      by: "u_ana",
      boardName: "Website",
      batch: { index, size: 3 },
    });
    expect(boardActivity(batch(0), "u_me")).toEqual({
      kind: "task",
      title: "Website",
      body: "Ana added 3 tasks from ✨ AI call notes to To Do",
      url: "/app/tasks/b_1",
    });
    expect(boardActivity(batch(1), "u_me")).toBeNull();
    expect(boardActivity(batch(2), "u_me")).toBeNull();
  });

  it("stays quiet for your own changes, plain edits, deletions and old servers", () => {
    const mine: BoardEvent = { type: "board.task_created", boardId: "b_1", task, by: "u_me" };
    expect(boardActivity(mine, "u_me")).toBeNull();
    const edit: BoardEvent = { type: "board.task_updated", boardId: "b_1", task, by: "u_ana" };
    expect(boardActivity(edit, "u_me")).toBeNull();
    expect(
      boardActivity({ type: "board.task_deleted", boardId: "b_1", taskId: "t_1" }, "u_me"),
    ).toBeNull();
    expect(boardActivity({ type: "board.task_created", boardId: "b_1", task }, "u_me")).toBeNull();
  });
});

describe("raiseAlert", async () => {
  const { raiseAlert } = await import("./alerts");
  const { useNotifications } = await import("../store/notifications");
  const alert = { kind: "task", title: "Website", body: "…", url: "/app/tasks/b_1" } as const;
  beforeEach(() => useNotifications.getState().load("u_me"));

  it("in the background: bell, sound and a desktop notification", () => {
    raiseAlert(alert);
    expect(useNotifications.getState().alerts[0]).toMatchObject({ title: "Website", read: false });
    expect(sounds.playMessageSound).toHaveBeenCalledTimes(1);
    expect(desktop.notifyDesktop).toHaveBeenCalledWith("Website", "…");
  });

  it("in front of another screen: bell and sound, no desktop notification", () => {
    active = true;
    raiseAlert(alert, { sound: false });
    expect(sounds.playMessageSound).not.toHaveBeenCalled();
    expect(desktop.notifyDesktop).not.toHaveBeenCalled();
    expect(useNotifications.getState().alerts[0]?.read).toBe(false);
  });

  it("on that very screen: only a read entry in the bell", () => {
    active = true;
    vi.stubGlobal("location", { pathname: "/app/tasks/b_1" });
    raiseAlert(alert);
    expect(useNotifications.getState().alerts[0]?.read).toBe(true);
    expect(sounds.playMessageSound).not.toHaveBeenCalled();
  });
});

describe("musicActivity (Phase 81)", async () => {
  const { musicActivity } = await import("./alerts");
  const room = {
    roomId: "mr_1",
    name: "Monday House",
    djId: "u_ana",
    djName: "Ana",
    createdAt: 1,
    queue: [],
    trackId: null,
    playing: false,
    positionMs: 0,
    at: 1,
    listeners: [],
  };
  const event = (news?: "created" | "dj") =>
    ({ type: "music.updated", room, serverNow: 1, ...(news && { news }) }) as const;

  it("tells the team about a new room and a new DJ, never the person who did it", () => {
    expect(musicActivity(event("created"), "u_me")).toEqual({
      kind: "music",
      title: "🎵 Ana abrió una sala de música",
      body: "«Monday House»: únete para escuchar lo mismo.",
      url: "/app/music",
    });
    expect(musicActivity(event("dj"), "u_me")).toMatchObject({
      title: "🎧 Ana es el nuevo DJ",
      url: "/app/music",
    });
    expect(musicActivity(event("created"), "u_ana")).toBeNull();
  });

  it("says nothing for the room's everyday changes (a song, someone joining, a reaction)", () => {
    expect(musicActivity(event(), "u_me")).toBeNull();
    expect(
      musicActivity({ type: "music.updated", removed: "mr_1", serverNow: 1 }, "u_me"),
    ).toBeNull();
  });
});

describe("calendarActivity", async () => {
  const { calendarActivity } = await import("./alerts");
  const { useChat } = await import("../store");
  const vacation: VacationEvent = {
    eventId: "ev_v",
    type: "vacation",
    title: "Vacation",
    description: "",
    allDay: true,
    startAt: 1,
    endAt: 2,
    startDate: "2026-11-05",
    endDate: "2026-11-06",
    participants: ["u_ana"],
    status: "approved",
    origin: "direct",
    days: 2,
    note: "",
    createdBy: "u_ana",
    createdAt: 1,
    updatedAt: 1,
  };
  const created = (event: VacationEvent): CalendarPushEvent => ({
    type: "calendar.event_created",
    event,
    by: "u_ana",
  });

  it("tells admins about vacation registered directly, nobody else", () => {
    useChat.setState({
      users: { u_ana: { userId: "u_ana", email: "ana@x.ec", displayName: "Ana", updatedAt: 0 } },
    });
    expect(calendarActivity(created(vacation), "u_boss", "admin")).toEqual({
      kind: "calendar",
      title: "Ana registered vacation",
      body: "2026-11-05 → 2026-11-06 · 2 days, no approval",
      url: "/app/calendar",
    });
    expect(calendarActivity(created(vacation), "u_me")).toBeNull();
    // Their own, and plain requests (those wait in the admins' queue).
    expect(calendarActivity(created(vacation), "u_ana", "admin")).toBeNull();
    const request: VacationEvent = { ...vacation, status: "pending", origin: undefined };
    expect(calendarActivity(created(request), "u_boss", "admin")).toBeNull();
  });
});
