// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { chat } from "../lib/chat";
import { useNotifications } from "../store/notifications";
import { ActivityScreen } from "./MobileScreens";
import { NotificationBell } from "./NotificationBell";

const alert = (title: string) =>
  ({ kind: "task", title, body: "moved to Done", url: "/app/tasks/b_1" }) as const;
const unread = () => useNotifications.getState().alerts.filter((a) => !a.read).length;

/** What this device tells the server: `chat` with a socket that only records. */
let sent: Array<[string, unknown]>;

beforeEach(() => {
  // jsdom has none; the popover watches its own size with one.
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  sent = [];
  (chat as unknown as { client: unknown }).client = {
    send: (action: string, payload: unknown) => sent.push([action, payload]),
  };
  useNotifications.getState().load(null);
  useNotifications.getState().add(alert("Website"));
  useNotifications.getState().add(alert("Launch"));
});
afterEach(() => {
  cleanup();
  (chat as unknown as { client: unknown }).client = null;
  vi.unstubAllGlobals();
});

describe("the bell", () => {
  const renderBell = () =>
    render(
      <MemoryRouter>
        <NotificationBell className="" />
      </MemoryRouter>,
    );

  it("loses its badge the moment it is opened, not when it is closed", () => {
    renderBell();
    const bell = screen.getByRole("button", { name: "Notifications, 2 unread" });
    expect(bell.textContent).toBe("2");

    fireEvent.click(bell);
    // Still open: the count is gone already, and the list shows which were new.
    expect(screen.getByRole("dialog", { name: "Notifications" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Notifications" }).textContent).toBe("");
    expect(unread()).toBe(0);
    expect(screen.getAllByLabelText("New")).toHaveLength(2);
  });

  it("tells the person's other devices, once", () => {
    renderBell();
    fireEvent.click(screen.getByRole("button", { name: /^Notifications/ }));
    fireEvent.click(screen.getByRole("button", { name: "Notifications" })); // close
    expect(sent).toEqual([["user", { op: "alerts_read" }]]);
  });

  it("reads what arrives while it is open", () => {
    renderBell();
    fireEvent.click(screen.getByRole("button", { name: /^Notifications/ }));
    act(() => useNotifications.getState().add(alert("Billing")));
    expect(unread()).toBe(0);
    expect(screen.getAllByLabelText("New")).toHaveLength(3);
  });

  it("leaves an alert unread while it is closed", () => {
    renderBell();
    act(() => useNotifications.getState().add(alert("Billing")));
    expect(screen.getByRole("button", { name: "Notifications, 3 unread" })).toBeTruthy();
    expect(sent).toEqual([]);
  });

  it("with nothing unread, opening it sends nothing", () => {
    useNotifications.getState().markAllRead();
    renderBell();
    fireEvent.click(screen.getByRole("button", { name: "Notifications" }));
    expect(sent).toEqual([]);
  });
});

describe("the phone's Activity screen", () => {
  it("reads everything by being opened, without a tap on a row", () => {
    render(
      <MemoryRouter>
        <ActivityScreen />
      </MemoryRouter>,
    );
    expect(unread()).toBe(0);
    expect(screen.getAllByLabelText("New")).toHaveLength(2);
    expect(sent).toEqual([["user", { op: "alerts_read" }]]);
  });
});
