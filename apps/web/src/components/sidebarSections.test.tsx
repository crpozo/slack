// @vitest-environment jsdom
import type { Channel } from "@mindfultech/shared";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { chat } from "../lib/chat";
import { useChat } from "../store";
import { Sidebar } from "./Sidebar";

const ME = { userId: "u-ana", email: "ana@example.com", role: "admin" as const };
const channel = (channelId: string, name: string, extra: Partial<Channel> = {}): Channel => ({
  channelId,
  name,
  type: "private",
  createdBy: ME.userId,
  createdAt: 1,
  archived: false,
  members: [ME.userId],
  ...extra,
});

beforeEach(() => {
  // jsdom has no ResizeObserver (the ⋯ menu's popover places itself with one).
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) {
    this.open = true;
  };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) {
    this.open = false;
  };
  useChat.setState({
    me: ME,
    pinned: [],
    channelsLoaded: true,
    channels: [
      channel("ch_general", "general", { type: "public" }),
      channel("ch_news", "News/Tools"),
      channel("ch_web", "Paymerch Website", { isProject: true }),
      channel("ch_clinic", "ClinicAI"),
    ],
  });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function renderSidebar() {
  render(
    <MemoryRouter>
      <Sidebar
        activeChannelId=""
        collapsed={false}
        onOpenSwitcher={() => {}}
        onCreateChannel={() => {}}
        onNewDm={() => {}}
        onOpenSettings={() => {}}
        onSignOut={() => {}}
      />
    </MemoryRouter>,
  );
}
const names = (list: HTMLElement) =>
  within(list)
    .getAllByRole("listitem")
    .map((li) => li.textContent?.trim());

describe("a channel's project status in the sidebar (Phase 81)", () => {
  const withStatus = (id: string, projectStatus: Channel["projectStatus"]) =>
    useChat.setState((s) => ({
      channels: s.channels.map((c) => (c.channelId === id ? { ...c, projectStatus } : c)),
    }));
  const row = (name: string) =>
    screen.getByRole("button", { name: `More options for ${name}` }).closest("li")!;
  const dot = (name: string) => row(name).getAttribute("data-project-status") ?? undefined;
  const link = (name: string) => within(row(name)).getAllByRole("button")[0]!;

  it("fades standby channels (no dot), gives completed ones a green dot, leaves active ones alone", () => {
    withStatus("ch_clinic", "standby");
    withStatus("ch_web", "completed");
    renderSidebar();
    expect(dot("ClinicAI")).toBe("standby");
    expect(link("ClinicAI").className).toContain("opacity-60");
    expect(within(row("ClinicAI")).queryByRole("img")).toBeNull();
    expect(link("ClinicAI").textContent).toContain("(standby)");
    // Phase 86: and says so next to its name, so the change can be seen.
    expect(row("ClinicAI").closest("li")!.querySelector("[data-standby-chip]")!.textContent).toBe(
      "Standby",
    );
    expect(document.querySelectorAll("[data-standby-chip]")).toHaveLength(1);
    expect(dot("Paymerch Website")).toBe("completed");
    expect(
      within(row("Paymerch Website")).getByRole("img", { name: "Project status: Completed" }),
    ).toBeTruthy();
    expect(link("Paymerch Website").className).not.toContain("opacity-60");
    expect(dot("general")).toBeUndefined();
    expect(link("general").className).not.toContain("opacity-60");
    // Still under Channels: no section of its own.
    const channels = screen.getByRole("heading", { name: "Channels" }).closest("section")!;
    expect(within(channels).getByText("ClinicAI")).toBeTruthy();
    expect(screen.queryByRole("heading", { name: /standby|completed/i })).toBeNull();
  });

  it("changes from the channel's menu, and the dot follows at once", () => {
    const send = vi.spyOn(chat, "updateChannel").mockImplementation(() => {});
    renderSidebar();
    fireEvent.click(screen.getByRole("button", { name: "More options for ClinicAI" }));
    expect(screen.queryByRole("menuitem", { name: /Mark as Active/ })).toBeNull();
    fireEvent.click(screen.getByRole("menuitem", { name: /Mark as Standby/ }));
    expect(send).toHaveBeenCalledWith("ch_clinic", { projectStatus: "standby" });
    expect(dot("ClinicAI")).toBe("standby");
    fireEvent.click(screen.getByRole("button", { name: "More options for ClinicAI" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /Mark as Active/ }));
    expect(send).toHaveBeenLastCalledWith("ch_clinic", { projectStatus: "active" });
    expect(dot("ClinicAI")).toBeUndefined();
  });

  it("is offered to every member of the channel, not only whoever may edit it", () => {
    const send = vi.spyOn(chat, "updateChannel").mockImplementation(() => {});
    useChat.setState((s) => ({
      me: { ...ME, role: "member" as const },
      channels: s.channels.map((c) => ({ ...c, createdBy: "u-other" })),
    }));
    renderSidebar();
    fireEvent.click(screen.getByRole("button", { name: "More options for ClinicAI" }));
    expect(screen.queryByRole("menuitem", { name: /Edit channel/ })).toBeNull();
    fireEvent.click(screen.getByRole("menuitem", { name: /Mark as Completed/ }));
    expect(send).toHaveBeenCalledWith("ch_clinic", { projectStatus: "completed" });
    expect(dot("ClinicAI")).toBe("completed");
  });
});

describe("a standby channel drops below the rest (Phase 87)", () => {
  it("goes to the bottom of its section by itself, and back to its place when active again", () => {
    const channelsList = () =>
      within(screen.getByRole("heading", { name: "Channels" }).closest("section")!)
        .getAllByRole("listitem")
        .map((li) => li.textContent ?? "");
    const setStatus = (projectStatus: "standby" | "active") => {
      cleanup();
      useChat.setState((s) => ({
        channels: s.channels.map((c) =>
          c.channelId === "ch_general" ? { ...c, projectStatus } : c,
        ),
      }));
      renderSidebar();
    };
    renderSidebar();
    const before = channelsList();
    // #general is on top of the list.
    expect(before[0]).toContain("general");
    setStatus("standby");
    const after = channelsList();
    expect(after.at(-1)).toContain("general");
    // The others keep their order among themselves.
    expect(after.slice(0, -1).map((t) => t.replace(/\s+/g, ""))).toEqual(
      before.slice(1).map((t) => t.replace(/\s+/g, "")),
    );
    setStatus("active");
    expect(channelsList()).toEqual(before);
  });
});

describe("a standby channel that needs you isn't faded", () => {
  it("keeps full strength with unread messages", () => {
    useChat.setState((s) => ({
      unread: { ch_clinic: 2 },
      channels: s.channels.map((c) =>
        c.channelId === "ch_clinic" ? { ...c, projectStatus: "standby" as const } : c,
      ),
    }));
    renderSidebar();
    const row = screen.getByRole("button", { name: "More options for ClinicAI" }).closest("li")!;
    expect(within(row).getAllByRole("button")[0]!.className).not.toContain("opacity-60");
    useChat.setState({ unread: {} });
  });
});

describe("the sidebar's Marketing section and the Tools group (Phase 80)", () => {
  it("has a Marketing section to move channels into, and lists the ones marked", () => {
    const update = vi.spyOn(chat, "updateChannel").mockImplementation(() => {});
    renderSidebar();
    const marketing = screen.getByRole("list", { name: "Marketing" });
    expect(marketing.textContent).toContain("Move to Marketing");
    fireEvent.click(screen.getByRole("button", { name: "More options for ClinicAI" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /Move to Marketing/ }));
    expect(update).toHaveBeenCalledWith("ch_clinic", { marketing: true });
    cleanup();
    useChat.setState((s) => ({
      channels: s.channels.map((c) =>
        c.channelId === "ch_clinic" ? { ...c, marketing: true } : c,
      ),
    }));
    renderSidebar();
    expect(names(screen.getByRole("list", { name: "Marketing" }))).toEqual([
      expect.stringContaining("ClinicAI"),
    ]);
    const channels = screen.getByRole("heading", { name: "Channels" }).closest("section")!;
    expect(within(channels).queryByText("ClinicAI")).toBeNull();
    // And back out.
    fireEvent.click(screen.getByRole("button", { name: "More options for ClinicAI" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /Move to Channels/ }));
    expect(update).toHaveBeenCalledWith("ch_clinic", { marketing: false });
  });

  it("shows a project's priority as a coloured bubble, set from the channel's menu (Phase 84)", () => {
    const update = vi.spyOn(chat, "updateChannel").mockImplementation(() => {});
    useChat.setState((s) => ({
      channels: s.channels.map((c) =>
        c.channelId === "ch_web"
          ? { ...c, priority: 1 }
          : c.channelId === "ch_clinic"
            ? { ...c, priority: 2 }
            : c,
      ),
    }));
    renderSidebar();
    const bubbles = [...document.querySelectorAll("[data-priority]")].map((b) => [
      b.getAttribute("data-priority"),
      b.textContent,
    ]);
    expect(bubbles).toEqual(
      expect.arrayContaining([
        ["1", "First"],
        ["2", "Second"],
      ]),
    );
    // A channel without one has no bubble.
    expect(screen.getByText("general").closest("li")!.querySelector("[data-priority]")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "More options for ClinicAI" }));
    // Its own level isn't offered again; the others and "No priority" are.
    expect(screen.queryByRole("menuitem", { name: /Priority: Second/ })).toBeNull();
    fireEvent.click(screen.getByRole("menuitem", { name: /Priority: Third/ }));
    expect(update).toHaveBeenCalledWith("ch_clinic", { priority: 3 });
    fireEvent.click(screen.getByRole("button", { name: "More options for ClinicAI" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /No priority/ }));
    expect(update).toHaveBeenCalledWith("ch_clinic", { priority: 0 });
  });

  it("folds the everyday tools into a Tools group inside Apps, remembered", () => {
    localStorage.removeItem("slack.sidebar.tools");
    renderSidebar();
    const group = screen.getByRole("button", { name: "Tools" });
    expect(group.getAttribute("aria-expanded")).toBe("true");
    const tools = group.closest("li")!;
    for (const label of ["Task Manager", "Calendar", "AI Notes", "AI Skills"]) {
      expect(within(tools).getByText(label)).toBeTruthy();
    }
    // The rest of the apps stay outside the group.
    expect(within(tools).queryByText("Vault")).toBeNull();
    expect(screen.getByText("Vault")).toBeTruthy();
    fireEvent.click(group);
    expect(within(tools).queryByText("Calendar")).toBeNull();
    expect(localStorage.getItem("slack.sidebar.tools")).toBe("folded");
  });
});

describe("the sidebar's Knowledge section (Phase 53)", () => {
  it("lists News/Tools apart from the project channels", () => {
    renderSidebar();
    const info = screen.getByRole("list", { name: "Knowledge" });
    expect(names(info)).toEqual([expect.stringContaining("News/Tools")]);
    expect(screen.getByRole("heading", { name: "Channels" })).toBeTruthy();
    expect(within(info).queryByText("ClinicAI")).toBeNull();
  });

  it("moves a channel in or out from its ⋯ menu", () => {
    const update = vi.spyOn(chat, "updateChannel").mockImplementation(() => {});
    renderSidebar();
    fireEvent.click(screen.getByRole("button", { name: "More options for News/Tools" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /Move to Channels/ }));
    expect(update).toHaveBeenCalledWith("ch_news", { informational: false });

    fireEvent.click(screen.getByRole("button", { name: "More options for ClinicAI" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /Move to Knowledge/ }));
    expect(update).toHaveBeenCalledWith("ch_clinic", { informational: true });
  });

  it("follows the stored choice", () => {
    useChat.setState((s) => ({
      channels: s.channels.map((c) =>
        c.channelId === "ch_news" ? { ...c, informational: false } : c,
      ),
    }));
    renderSidebar();
    expect(screen.queryByRole("list", { name: "Knowledge" })).toBeNull();
  });
});

describe("your own channel order (Phase 53)", () => {
  const channelRows = () =>
    within(screen.getByRole("heading", { name: "Channels" }).closest("section")!)
      .getAllByRole("listitem")
      .map((li) => li.textContent?.trim());

  it("lists the channels in your order", () => {
    useChat.setState({ channelOrder: ["ch_clinic", "ch_web", "ch_general"] });
    renderSidebar();
    expect(channelRows()).toEqual([
      expect.stringContaining("ClinicAI"),
      expect.stringContaining("Paymerch Website"),
      expect.stringContaining("general"),
    ]);
  });

  it("moves a channel up or down from its ⋯ menu (phones too), within its section", () => {
    useChat.setState({ channelOrder: ["ch_general", "ch_web", "ch_clinic"] });
    const save = vi.spyOn(chat, "setChannelOrder").mockImplementation(() => {});
    renderSidebar();
    // ClinicAI is last in Channels (News/Tools is in Knowledge): only Move up.
    fireEvent.click(screen.getByRole("button", { name: "More options for ClinicAI" }));
    expect(screen.queryByRole("menuitem", { name: /Move down/ })).toBeNull();
    fireEvent.click(screen.getByRole("menuitem", { name: /Move up/ }));
    expect(save).toHaveBeenLastCalledWith(["ch_general", "ch_clinic", "ch_web", "ch_news"]);
  });

  it("drags a channel onto another to take its place", () => {
    useChat.setState({ channelOrder: ["ch_general", "ch_web", "ch_clinic"] });
    const save = vi.spyOn(chat, "setChannelOrder").mockImplementation(() => {});
    renderSidebar();
    const row = (name: string) => screen.getByRole("button", { name }).closest("li")!;
    const dataTransfer = { setData: () => {}, effectAllowed: "", dropEffect: "" };
    fireEvent.dragStart(row("ClinicAI"), { dataTransfer });
    fireEvent.dragOver(row("general"), { dataTransfer });
    fireEvent.drop(row("general"), { dataTransfer });
    expect(save).toHaveBeenLastCalledWith(["ch_clinic", "ch_general", "ch_web", "ch_news"]);
    // Not across sections: Knowledge and Channels keep their own lists.
    save.mockClear();
    fireEvent.dragStart(row("News/Tools"), { dataTransfer });
    fireEvent.dragOver(row("general"), { dataTransfer });
    fireEvent.drop(row("general"), { dataTransfer });
    expect(save).not.toHaveBeenCalled();
  });
});

describe("the sidebar's Externals section (Phase 55)", () => {
  beforeEach(() => {
    useChat.setState((s) => ({
      users: {
        [ME.userId]: { userId: ME.userId, email: ME.email, displayName: "ana", updatedAt: 1 },
        "u-client": {
          userId: "u-client",
          email: "client@acme.com",
          displayName: "client",
          updatedAt: 1,
          role: "guest" as const,
        },
      },
      channels: [
        ...s.channels,
        channel("ch_cambridge", "Cambridge", { members: [ME.userId, "u-client"] }),
      ],
    }));
  });

  it("lists channels with people from outside MindfulTech on their own, with their icon", () => {
    renderSidebar();
    const externals = screen.getByRole("list", { name: "Externals" });
    expect(names(externals)).toEqual([expect.stringContaining("Cambridge")]);
    expect(within(externals).getByRole("img", { name: /outside MindfulTech/ })).toBeTruthy();
    // Not under Channels any more.
    const channelsSection = screen.getByRole("heading", { name: "Channels" }).closest("section")!;
    expect(within(channelsSection).queryByText("Cambridge")).toBeNull();
  });

  it("isn't there when no channel has externals, and Knowledge can't take one", () => {
    vi.spyOn(chat, "updateChannel").mockImplementation(() => {});
    renderSidebar();
    fireEvent.click(screen.getByRole("button", { name: "More options for Cambridge" }));
    expect(screen.queryByRole("menuitem", { name: /Move to Knowledge/ })).toBeNull();
    cleanup();
    useChat.setState((s) => ({
      channels: s.channels.filter((c) => c.channelId !== "ch_cambridge"),
    }));
    renderSidebar();
    expect(screen.queryByRole("list", { name: "Externals" })).toBeNull();
  });
});
