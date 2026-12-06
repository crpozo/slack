import { usePlatformInsights } from "../store/platformInsights";
import {
  CHANNEL_PRIORITIES,
  channelPriorityLabel,
  GENERAL_CHANNEL_ID,
  canArchiveChannel,
  canDeleteChannel,
  canEditChannel,
  canSetProjectStatus,
  canSetUpProject,
  dmChannelId,
  MAX_UNREAD_COUNT,
  PROJECT_STATUSES,
  projectStatusOf,
  type Channel,
  type ProjectStatus,
} from "@mindfultech/shared";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ChartNoAxesCombined as ChartIcon,
  Compass as CompassIcon,
  ExternalLink as ExternalLinkIcon,
  Music as MusicIcon,
  Megaphone as MarketingIcon,
  Wrench as ToolsIcon,
  TrendingUp as SalesIcon,
} from "lucide-react";
import { useNavigate } from "react-router-dom";
import { ThemeToggle } from "./ThemeToggle";
import { useShallow } from "zustand/react/shallow";
import { chat } from "../lib/chat";
import { DISCOVERY_URL } from "../lib/config";
import { tasksApiConfigured } from "../lib/tasksApi";
import { LONG_PRESS_MS, SLOP_PX, swallowNextClick } from "../lib/gestures";
import {
  dmEntries,
  hasExternals,
  isInformational,
  moveTo,
  orderByPreference,
  orderChannels,
  standbyLast,
  orderDms,
  type DmEntry,
} from "../lib/channels";
import {
  loadPhoneSections,
  savePhoneSections,
  type PhoneSection,
  type PhoneSections,
} from "../lib/sidebar";
import type { WsStatus } from "../lib/ws";
import { selectUnread, useChat, useNameOf } from "../store";
import { useNewsInsights } from "../store/newsInsights";
import { Avatar, PresenceDot, StatusBadge } from "./Avatar";
import { ChannelIcon } from "./ChannelIcon";
import { PROJECT_STATUS_LABELS, ProjectStatusDot, STANDBY_FADE } from "./ProjectStatusDot";
import { ArchiveChannelModal, DeleteChannelModal, EditChannelModal } from "./ChannelModals";
import { Modal } from "./Modal";
import { NotificationBell } from "./NotificationBell";
import { Popover } from "./Popover";
import {
  AppsIcon,
  ArchiveIcon,
  CalendarIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  ChevronUpIcon,
  DmsIcon,
  ExternalIcon,
  HashIcon,
  KanbanIcon,
  LockIcon,
  LogOutIcon,
  MoreHorizontalIcon,
  NewspaperIcon,
  PuzzleIcon,
  PanelLeftCloseIcon,
  PanelLeftOpenIcon,
  PencilIcon,
  PinIcon,
  PinOffIcon,
  PlusIcon,
  SearchIcon,
  SettingsIcon,
  SparklesIcon,
  TrashIcon,
  RefreshIcon,
} from "./icons";
import { Logo } from "./LoginPage";

/** The search palette's shortcut as this keyboard writes it. */
export const SEARCH_SHORTCUT = /Mac|iPhone|iPad/.test(navigator.userAgent) ? "⌘ K" : "Ctrl K";
const SHORTCUT = SEARCH_SHORTCUT;

const STATUS: Record<WsStatus, { dot: string; label: string }> = {
  idle: { dot: "bg-warning", label: "Connecting…" },
  connecting: { dot: "bg-warning", label: "Connecting…" },
  open: { dot: "bg-success", label: "Connected" },
  reconnecting: { dot: "bg-warning", label: "Reconnecting…" },
  closed: { dot: "bg-error", label: "Disconnected" },
};

/** Unread messages as a number: red for DMs and @mentions, the brand color for channels. */
function UnreadBadge({
  count,
  compact,
  urgent,
}: Readonly<{ count: number; compact: boolean; urgent: boolean }>) {
  if (count === 0) return null;
  const color = urgent ? "bg-error" : "bg-sky";
  const text = count > MAX_UNREAD_COUNT ? `${MAX_UNREAD_COUNT}+` : String(count);
  const label = `${text} unread${urgent ? " (for you)" : ""}`;
  if (compact) {
    return (
      <span
        className={`absolute -right-0.5 -top-0.5 min-w-[1.125rem] rounded-full border-2 border-surface-sidebar px-1 text-center text-[10px] font-bold leading-[0.875rem] text-on-accent ${color}`}
        aria-label={label}
      >
        {text}
      </span>
    );
  }
  return (
    <span
      className={`ml-auto min-w-[1.5rem] rounded-full px-1.5 py-0.5 text-center text-xs font-semibold tabular-nums text-on-accent ${color}`}
      aria-label={label}
    >
      {text}
    </span>
  );
}

interface NavItemProps {
  active: boolean;
  unread: number;
  /** The unread badge is red (a DM, or a channel where you were @mentioned). */
  urgent?: boolean;
  compact: boolean;
  /** Visible text, and the tooltip in compact mode. */
  label: string;
  icon: ReactNode;
  disabled?: boolean;
  title?: string;
  onClick: () => void;
  /** Items of the row's ⋯ menu (not shown in the icon-only rail). */
  menu?: RowMenuItem[];
  /** Pinned to the top of its list (a pin next to the name). */
  pinned?: boolean;
  /** A channel's project status: standby fades the row, completed adds a green dot. */
  status?: ProjectStatus;
  /** A channel's project priority (1 first, 2 second, 3 third): a coloured bubble. */
  priority?: number;
  /** Drag to reorder (Phase 53, channels on desktop); `over`: a row is being dropped here. */
  drag?: {
    onDragStart: () => void;
    onDragEnter: () => boolean;
    onDrop: () => void;
    onDragEnd: () => void;
    over: boolean;
  };
}

interface RowMenuItem {
  label: string;
  icon: ReactNode;
  danger?: boolean;
  onSelect: () => void;
  /**
   * Phase 85: several choices of one thing on a single row (its order, its
   * priority, its status, its section), instead of a row each. `label` names
   * the row; `icon` and `onSelect` are unused.
   */
  group?: RowMenuChoice[];
}
interface RowMenuChoice {
  /** What it does, as a screen reader and the tooltip say it ("Priority: First"). */
  label: string;
  node: ReactNode;
  /** The one in effect now: shown lit, not a button. */
  current?: boolean;
  /** A word next to the icon ("Standby"): the row then stacks under its name. */
  text?: string;
  onSelect: () => void;
}

/**
 * One row of a menu with a few choices side by side: the row's name, then its
 * buttons. Choices that carry a word are laid out under the name, sharing the
 * width, so what each one is can be read without hovering.
 */
function MenuGroupRow({
  item,
  roomy = false,
  onDone,
}: Readonly<{ item: RowMenuItem; roomy?: boolean; onDone: () => void }>) {
  const choices = item.group ?? [];
  const worded = choices.some((c) => c.text);
  const size = worded
    ? `min-w-0 flex-1 gap-1 px-1.5 ${roomy ? "h-11 text-sm" : "h-7 text-xs"}`
    : roomy
      ? "h-11 min-w-11 px-2 text-base"
      : "h-7 min-w-7 px-1.5 text-sm";
  return (
    <div
      role="group"
      aria-label={item.label}
      className={`flex gap-2 ${worded ? "flex-col" : "items-center justify-between"} ${
        roomy ? "px-4 py-2" : "px-3 py-1"
      }`}
      data-menu-group={item.label}
    >
      <span className={`text-ink-secondary ${roomy ? "text-base font-semibold" : "text-xs"}`}>
        {item.label}
      </span>
      <span className={`flex items-center gap-1 ${worded ? "w-full" : ""}`}>
        {choices.map((choice) =>
          choice.current ? (
            <span
              key={choice.label}
              aria-current="true"
              title={`${choice.text ?? choice.label}: on now`}
              className={`flex items-center justify-center rounded-md bg-primary/15 font-semibold text-ink ring-1 ring-inset ring-primary/50 ${size}`}
            >
              {choice.node}
              {choice.text}
            </span>
          ) : (
            <button
              key={choice.label}
              type="button"
              role="menuitem"
              aria-label={choice.label}
              title={choice.label}
              onClick={() => {
                onDone();
                choice.onSelect();
              }}
              className={`flex items-center justify-center rounded-md text-ink-secondary hover:bg-surface-hover hover:text-ink active:bg-surface-hover ${
                worded ? "ring-1 ring-inset ring-white/10" : ""
              } ${size}`}
            >
              {choice.node}
              {choice.text}
            </button>
          ),
        )}
      </span>
    </div>
  );
}

/**
 * ⋯ button of a sidebar row: shown on hover/focus with a mouse, always on
 * touch screens (no hover there). Destructive actions live here, not in the
 * conversation header, so they can't be hit by accident.
 */
function RowMenu({ label, items }: Readonly<{ label: string; items: RowMenuItem[] }>) {
  const [anchor, setAnchor] = useState<HTMLButtonElement | null>(null);
  return (
    <>
      <button
        type="button"
        aria-label={`More options for ${label}`}
        title="More options"
        aria-haspopup="menu"
        data-row-menu
        aria-expanded={!!anchor}
        onClick={(e) => setAnchor(anchor ? null : e.currentTarget)}
        className={`touch-target absolute right-1 top-1/2 inline-flex -translate-y-1/2 items-center justify-center rounded-md p-1 text-ink-secondary hover:bg-surface-hover hover:text-ink focus-visible:opacity-100 group-hover:opacity-100 [@media(hover:none)]:opacity-100 ${
          anchor ? "opacity-100" : "opacity-0"
        }`}
      >
        <MoreHorizontalIcon />
      </button>
      {anchor && (
        <Popover anchor={anchor} onClose={() => setAnchor(null)}>
          <div
            role="menu"
            aria-label={`Options for ${label}`}
            className="glass-strong w-80 max-w-[calc(100vw-1rem)] rounded-xl border border-white/10 p-1"
          >
            {items.map((item) =>
              item.group ? (
                <MenuGroupRow key={item.label} item={item} onDone={() => setAnchor(null)} />
              ) : (
                <button
                  key={item.label}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setAnchor(null);
                    item.onSelect();
                  }}
                  className={`flex w-full items-center gap-2 rounded-lg px-3 py-2 text-left text-sm ${
                    item.danger ? "text-error hover:bg-error/10" : "text-ink hover:bg-surface-hover"
                  }`}
                >
                  {item.icon}
                  {item.label}
                </button>
              ),
            )}
          </div>
        </Popover>
      )}
    </>
  );
}

function dmTitle(dm: DmEntry, compact: boolean): string {
  if (!dm.userId) return "This person hasn't signed in yet";
  return compact ? dm.name : dm.email;
}

function NavItem({
  active,
  unread,
  urgent = false,
  compact,
  label,
  icon,
  disabled,
  title,
  onClick,
  menu,
  pinned = false,
  status,
  priority,
  drag,
}: Readonly<NavItemProps>) {
  let tone = "text-ink-secondary hover:bg-surface-hover hover:text-ink";
  if (active) tone = "bg-primary/20 font-semibold text-ink";
  else if (unread > 0) tone = "font-semibold text-ink hover:bg-surface-hover";
  // A standby channel steps back: icon and name faded. Not the one you're in,
  // nor one with something unread (its badge has to read clearly).
  const standby = status === "standby";
  const faded = standby && !active && unread === 0;
  return (
    <li
      data-project-status={status && status !== "active" ? status : undefined}
      className={`group relative rounded-md ${drag?.over ? "ring-2 ring-primary/70" : ""}`}
      draggable={!!drag && !compact}
      onDragStart={
        drag &&
        ((e) => {
          e.dataTransfer.effectAllowed = "move";
          e.dataTransfer.setData("text/plain", label); // Firefox starts a drag only with data
          drag.onDragStart();
        })
      }
      onDragOver={
        drag &&
        ((e) => {
          if (!drag.onDragEnter()) return;
          e.preventDefault();
          e.dataTransfer.dropEffect = "move";
        })
      }
      onDrop={
        drag &&
        ((e) => {
          e.preventDefault();
          drag.onDrop();
        })
      }
      onDragEnd={drag?.onDragEnd}
      // Right-click opens the row's ⋯ menu (Phase 38), like a native sidebar.
      onContextMenu={(e) => {
        const trigger = e.currentTarget.querySelector<HTMLButtonElement>("[data-row-menu]");
        if (compact || !trigger) return;
        e.preventDefault();
        trigger.click();
      }}
    >
      <button
        type="button"
        onClick={onClick}
        disabled={disabled}
        title={title ?? (compact ? label : undefined)}
        aria-label={compact ? label : undefined}
        aria-current={active ? "page" : undefined}
        className={`touch-target relative flex w-full items-center gap-2 rounded-md text-left text-sm transition-colors disabled:cursor-not-allowed disabled:opacity-50 ${
          compact ? "h-10 justify-center px-0" : "px-2 py-1.5"
        } ${menu?.length && !compact ? "pr-8 [@media(pointer:coarse)]:pr-12" : ""} ${tone} ${faded ? STANDBY_FADE : ""}`}
      >
        <span className="flex shrink-0 items-center justify-center">{icon}</span>
        {!compact && <span className="truncate">{label}</span>}
        {standby && <span className="sr-only">(standby)</span>}
        {standby && <StandbyChip />}
        {!compact && <PriorityBubble priority={priority} />}
        {status && !compact && <ProjectStatusDot status={status} />}
        {pinned && !compact && (
          <PinIcon className="shrink-0 text-xs text-ink-secondary" aria-label="Pinned" />
        )}
        <UnreadBadge count={unread} compact={compact} urgent={urgent} />
      </button>
      {!compact && menu && menu.length > 0 && <RowMenu label={label} items={menu} />}
    </li>
  );
}

/**
 * A row that leaves this app (Phase 68: Discovery): a link, opened in a new
 * tab, styled as the other rows.
 */
function ExternalNavItem({
  compact,
  label,
  href,
  icon,
}: Readonly<{ compact: boolean; label: string; href: string; icon: ReactNode }>) {
  return (
    <li className="rounded-md">
      <a
        href={href}
        target="_blank"
        rel="noopener noreferrer"
        title={compact ? label : `${label} (opens in a new tab)`}
        aria-label={compact ? label : undefined}
        className={`touch-target flex w-full items-center gap-2 rounded-md text-left text-sm text-ink-secondary transition-colors hover:bg-surface-hover hover:text-ink ${
          compact ? "h-10 justify-center px-0" : "px-2 py-1.5"
        }`}
      >
        <span className="flex shrink-0 items-center justify-center">{icon}</span>
        {!compact && (
          <>
            <span className="truncate">{label}</span>
            <ExternalLinkIcon
              size={12}
              className="ml-auto shrink-0 opacity-60"
              aria-hidden="true"
            />
          </>
        )}
      </a>
    </li>
  );
}

/**
 * A sidebar section. With `toggle`, the whole title row is the button that
 * folds it (title, chevron and the space between: a click anywhere on the
 * row counts), as in an accordion; `action` is then only used on the
 * collapsed rail.
 */
/** Phase 84: red for what comes first, amber for second, blue for third. */
const PRIORITY_TONE: Record<number, string> = {
  1: "bg-error/20 text-error ring-error/40",
  2: "bg-warning/20 text-warning ring-warning/40",
  3: "bg-sky/20 text-sky ring-sky/40",
};

/** Phase 86: a standby channel says so next to its name (the fade alone read as "nothing happened"). */
function StandbyChip() {
  return (
    <span
      aria-hidden="true"
      title="Project status: Standby"
      data-standby-chip
      className="shrink-0 rounded-full px-1.5 py-px text-[10px] font-bold uppercase leading-4 tracking-wide text-ink-secondary ring-1 ring-inset ring-ink-secondary/50"
    >
      Standby
    </span>
  );
}

/** A channel's priority as a small coloured bubble ("First"); nothing without one. */
function PriorityBubble({
  priority,
  short = false,
}: Readonly<{ priority: number | undefined; short?: boolean }>) {
  const label = channelPriorityLabel(priority);
  if (!label || !priority) return null;
  return (
    <span
      className={`shrink-0 rounded-full px-1.5 py-px text-[10px] font-bold uppercase leading-4 tracking-wide ring-1 ring-inset ${PRIORITY_TONE[priority]}`}
      title={`Priority: ${label}`}
      data-priority={priority}
    >
      {short ? priority : label}
    </span>
  );
}

function Section({
  title,
  action,
  toggle,
  compact,
  children,
}: Readonly<{
  title: string;
  action?: ReactNode;
  toggle?: { open: boolean; onToggle: () => void; label: string };
  compact: boolean;
  children: ReactNode;
}>) {
  return (
    <section className={compact ? "mt-3 border-t border-white/10 pt-3 first:border-0" : "mt-4"}>
      {compact ? (
        action && <div className="mb-1 flex justify-center">{action}</div>
      ) : toggle ? (
        <h2 className="pb-1">
          <button
            type="button"
            onClick={toggle.onToggle}
            aria-expanded={toggle.open}
            title={toggle.label}
            className="touch-target flex w-full items-center justify-between rounded-md px-4 py-1 text-left text-xs font-semibold uppercase tracking-wide text-ink-secondary hover:bg-surface-hover hover:text-ink focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
          >
            <span>{title}</span>
            <ChevronDownIcon
              className={`transition-transform ${toggle.open ? "rotate-180" : ""}`}
              aria-hidden="true"
            />
          </button>
        </h2>
      ) : (
        <div className="flex items-center justify-between px-4 pb-1">
          <h2 className="text-xs font-semibold uppercase tracking-wide text-ink-secondary">
            {title}
          </h2>
          {action}
        </div>
      )}
      {children}
    </section>
  );
}

// --- Phones (Phase 37) -------------------------------------------------------------

/**
 * A row's options on phones: a long press (or a right click) opens them as a
 * sheet, like Slack's, instead of a ⋯ on every row. Keyboard users still get
 * a ⋯ button, shown when it has focus.
 */
/**
 * A row's hold before its options open (Phase 52): longer than a message's,
 * like iOS's own, so resting a finger on a channel before swiping the list
 * scrolls it instead of opening the sheet (which froze the list).
 */
const ROW_LONG_PRESS_MS = LONG_PRESS_MS + 200;

function useLongPress(enabled: boolean, onLongPress: () => void) {
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const start = useRef<{ x: number; y: number } | null>(null);
  /** It fired: the lift that follows must not click, nor reach the sheet's backdrop. */
  const fired = useRef(false);
  const stopWatching = useRef<(() => void) | null>(null);
  const cancel = () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    start.current = null;
    stopWatching.current?.();
    stopWatching.current = null;
  };
  useEffect(() => cancel, []);
  if (!enabled) return {};
  const moved = (x: number, y: number) => {
    const from = start.current;
    if (from && Math.hypot(x - from.x, y - from.y) > SLOP_PX) cancel();
  };
  return {
    onPointerDown: (e: React.PointerEvent) => {
      if (e.pointerType !== "touch") return;
      cancel();
      start.current = { x: e.clientX, y: e.clientY };
      fired.current = false;
      // Any scrolling (the list, the page) means a swipe, never a long press:
      // some browsers stop sending pointer moves once they start scrolling.
      const onScroll = () => cancel();
      const onTouchMove = (t: TouchEvent) => {
        const touch = t.touches[0];
        if (touch) moved(touch.clientX, touch.clientY);
      };
      window.addEventListener("scroll", onScroll, { capture: true, passive: true });
      window.addEventListener("touchmove", onTouchMove, { capture: true, passive: true });
      stopWatching.current = () => {
        window.removeEventListener("scroll", onScroll, { capture: true });
        window.removeEventListener("touchmove", onTouchMove, { capture: true });
      };
      timer.current = setTimeout(() => {
        cancel();
        fired.current = true;
        swallowNextClick(); // the lift mustn't also open the conversation
        navigator.vibrate?.(10);
        onLongPress();
      }, ROW_LONG_PRESS_MS);
    },
    onPointerMove: (e: React.PointerEvent) => moved(e.clientX, e.clientY),
    onPointerUp: cancel,
    onPointerCancel: cancel,
    // Not passive in React: cancelling it stops the mouse events a lift makes.
    onTouchEnd: (e: React.TouchEvent) => {
      if (!fired.current) return;
      fired.current = false;
      if (e.cancelable) e.preventDefault();
    },
    onContextMenu: (e: React.MouseEvent) => {
      e.preventDefault();
      cancel();
      onLongPress();
    },
  };
}

/** A large Slack-style row: icon, name (bold when unread), badge; options on a long press. */
function PhoneRow({
  label,
  icon,
  unread,
  urgent = false,
  title,
  disabled,
  faded = false,
  chip,
  pinned = false,
  status,
  priority,
  onClick,
  menu,
}: Readonly<{
  priority?: number;
  label: string;
  icon: ReactNode;
  unread: number;
  urgent?: boolean;
  title?: string;
  disabled?: boolean;
  faded?: boolean;
  /** A small label after the name (Apps: "APP"). */
  chip?: string;
  pinned?: boolean;
  /** A channel's project status: standby fades the row, completed adds a green dot. */
  status?: ProjectStatus;
  onClick: () => void;
  menu?: RowMenuItem[];
}>) {
  const tone = unread > 0 ? "font-bold text-ink" : faded ? "text-ink-secondary" : "text-ink/85";
  const standby = status === "standby";
  const [options, setOptions] = useState(false);
  const hasMenu = !!menu && menu.length > 0;
  const press = useLongPress(hasMenu, () => setOptions(true));
  return (
    <li
      className="group relative"
      data-project-status={status && status !== "active" ? status : undefined}
    >
      <button
        type="button"
        onClick={onClick}
        disabled={disabled}
        title={title}
        {...press}
        className={`flex w-full touch-manipulation select-none items-center gap-4 px-4 py-2 text-left text-[17px] [-webkit-touch-callout:none] active:bg-surface-hover disabled:opacity-50 ${tone} ${
          standby && unread === 0 ? "opacity-60" : ""
        }`}
      >
        <span className="flex h-9 w-9 shrink-0 items-center justify-center">{icon}</span>
        <span className="truncate">{label}</span>
        {standby && <span className="sr-only">(standby)</span>}
        {standby && <StandbyChip />}
        <PriorityBubble priority={priority} />
        {status && <ProjectStatusDot status={status} className="h-2.5 w-2.5" />}
        {chip && (
          <span className="shrink-0 rounded-md bg-surface-hover px-1.5 py-0.5 text-xs font-semibold tracking-wide text-ink-secondary">
            {chip}
          </span>
        )}
        {pinned && <PinIcon className="shrink-0 text-sm text-ink-secondary" aria-label="Pinned" />}
        <UnreadBadge count={unread} compact={false} urgent={urgent} />
      </button>
      {hasMenu && (
        <button
          type="button"
          onClick={() => setOptions(true)}
          aria-label={`More options for ${label}`}
          aria-haspopup="dialog"
          className="sr-only rounded-md p-1 text-ink-secondary focus:not-sr-only focus:absolute focus:right-3 focus:top-1/2 focus:-translate-y-1/2"
        >
          <MoreHorizontalIcon />
        </button>
      )}
      {options && menu && (
        <Modal title={label} width="sm" onClose={() => setOptions(false)}>
          <div
            role="menu"
            aria-label={`Options for ${label}`}
            className="-mx-5 -my-4 py-2 pb-[max(0.5rem,env(safe-area-inset-bottom))]"
          >
            {menu.map((item) =>
              item.group ? (
                <MenuGroupRow key={item.label} item={item} roomy onDone={() => setOptions(false)} />
              ) : (
                <button
                  key={item.label}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setOptions(false);
                    item.onSelect();
                  }}
                  className={`flex w-full items-center gap-3 px-4 py-3 text-left text-base font-semibold active:bg-surface-hover ${
                    item.danger ? "text-error" : "text-ink"
                  }`}
                >
                  <span className="flex h-10 w-10 items-center justify-center rounded-xl bg-surface-hover text-xl">
                    {item.icon}
                  </span>
                  {item.label}
                </button>
              ),
            )}
          </div>
        </Modal>
      )}
    </li>
  );
}

/** The faded "+ Add channel" / "+ Start a new message" at the end of a list. */
function AddRow({ label, onClick }: Readonly<{ label: string; onClick: () => void }>) {
  return (
    <li>
      <button
        type="button"
        onClick={onClick}
        className="flex w-full items-center gap-4 px-4 py-2.5 text-left text-[17px] text-ink-secondary active:bg-surface-hover"
      >
        <span className="flex w-9 shrink-0 justify-center text-[24px]">
          <PlusIcon />
        </span>
        {label}
      </button>
    </li>
  );
}

/**
 * A folding section: its icon and bold title (with a › to the full list when
 * there is one) and a caret that folds it away, remembered on the device.
 */
function PhoneSectionBlock({
  title,
  icon,
  folded,
  onToggle,
  onOpen,
  openLabel,
  children,
}: Readonly<{
  title: string;
  icon: ReactNode;
  folded: boolean;
  onToggle: () => void;
  onOpen?: () => void;
  openLabel?: string;
  children: ReactNode;
}>) {
  const id = `phone-section-${title.toLowerCase().replace(/\s+/g, "-")}`;
  const heading = (
    <>
      <span className="flex w-9 shrink-0 justify-center text-[24px] text-ink">{icon}</span>
      <span className="text-[17px] font-bold text-ink">{title}</span>
    </>
  );
  return (
    <section className="border-b border-line py-2 last:border-0" aria-labelledby={`${id}-title`}>
      <div className="flex items-center pr-2">
        <h2 id={`${id}-title`} className="min-w-0 flex-1">
          {onOpen ? (
            <button
              type="button"
              onClick={onOpen}
              aria-label={openLabel}
              className="flex items-center gap-4 py-2.5 pl-4 pr-2 text-left"
            >
              {heading}
              <ChevronRightIcon className="text-lg text-ink" aria-hidden="true" />
            </button>
          ) : (
            <span className="flex items-center gap-4 py-2.5 pl-4">{heading}</span>
          )}
        </h2>
        <button
          type="button"
          onClick={onToggle}
          aria-expanded={!folded}
          aria-controls={id}
          aria-label={folded ? `Show ${title}` : `Hide ${title}`}
          className="rounded-full p-2.5 text-[22px] text-ink-secondary active:bg-surface-hover"
        >
          <ChevronUpIcon
            className={`transition-transform duration-200 ${folded ? "rotate-180" : ""}`}
          />
        </button>
      </div>
      {!folded && (
        <ul id={id} className="pb-1">
          {children}
        </ul>
      )}
    </section>
  );
}

interface PhoneApp {
  path: string;
  label: string;
  tile: string;
  icon: ReactNode;
}

/** Apps on phones, each with its square tile. */
const PHONE_APPS: PhoneApp[] = [
  {
    path: "/app/tasks",
    label: "Task Manager",
    tile: "bg-gradient-to-br from-[#7C3AED] to-[#4A154B] text-white",
    icon: <KanbanIcon />,
  },
  {
    path: "/app/calendar",
    label: "Calendar",
    tile: "bg-gradient-to-br from-[#36C5F0] to-[#1264A3] text-white",
    icon: <CalendarIcon />,
  },
  {
    path: "/app/notes",
    label: "AI Notes",
    tile: "bg-gradient-to-br from-[#ECB22E] to-[#E01E5A] text-white",
    icon: <SparklesIcon />,
  },
  {
    path: "/app/news",
    label: "AI News",
    tile: "bg-gradient-to-br from-[#81C5B9] to-[#2E7468] text-white",
    icon: <NewspaperIcon />,
  },
  {
    path: "/app/skills",
    label: "AI Skills",
    tile: "bg-gradient-to-br from-[#81C5B9] to-[#1F5C52] text-white",
    icon: <PuzzleIcon />,
  },
  {
    path: "/app/vault",
    label: "Vault",
    tile: "bg-gradient-to-br from-[#F4C95C] to-[#8A5A12] text-white",
    icon: <LockIcon />,
  },
];

/** Phase 78: the listening rooms, for the team. */
const MUSIC_APP: PhoneApp = {
  path: "/app/music",
  label: "Música",
  tile: "bg-gradient-to-br from-[#E01E5A] to-[#4A154B] text-white",
  icon: <MusicIcon size={20} />,
};

/** Phase 73: Ventas, for the team (never externals). */
const SALES_APP: PhoneApp = {
  path: "/app/sales",
  label: "Sales",
  tile: "bg-gradient-to-br from-[#36C5F0] to-[#2E7468] text-white",
  icon: <SalesIcon size={20} />,
};

/** Phase 64: only for the owners of Platform Insights. */
const INSIGHTS_APP: PhoneApp = {
  path: "/app/insights",
  label: "Insights",
  tile: "bg-gradient-to-br from-[#6366F1] to-[#0F172A] text-white",
  icon: <ChartIcon size={20} />,
};

function AppTile({ app }: Readonly<{ app: PhoneApp }>) {
  return (
    <span
      className={`flex h-9 w-9 items-center justify-center rounded-lg text-xl shadow-sm ${app.tile}`}
      aria-hidden="true"
    >
      {app.icon}
    </span>
  );
}

/**
 * Phase 55: the icon of a channel with externals (people outside MindfulTech),
 * in the warning color, so it reads as "careful what you share" at a glance.
 */
export function ExternalGlyph({ className = "" }: Readonly<{ className?: string }>) {
  return (
    <ExternalIcon
      className={`text-warning ${className}`}
      aria-label="Channel with people outside MindfulTech"
      aria-hidden={false}
      role="img"
    />
  );
}

interface SidebarProps {
  activeChannelId: string;
  /** Phones' tab screens: one section, full width, no header or footer. */
  only?: "channels" | "dms";
  /**
   * Phones (Phase 37): Slack's mobile lists. Channels, Direct Messages and Apps
   * as folding sections with large rows (or only the DM rows, with `only`).
   */
  phone?: boolean;
  /** Icon-only rail (desktop). */
  collapsed: boolean;
  onToggleCollapsed?: () => void;
  onOpenSwitcher: () => void;
  onCreateChannel: () => void;
  onNewDm: () => void;
  onOpenSettings: () => void;
  onSignOut: () => void;
}

export function Sidebar({
  activeChannelId,
  only,
  phone = false,
  collapsed,
  onToggleCollapsed,
  onOpenSwitcher,
  onCreateChannel,
  onNewDm,
  onOpenSettings,
  onSignOut,
}: Readonly<SidebarProps>) {
  // Phase 64: Platform Insights is listed only for its owners (asked once per session).
  const insightsAllowed = usePlatformInsights((st) => st.allowed === true);
  const checkInsightsAccess = usePlatformInsights((st) => st.checkAccess);
  useEffect(() => {
    void checkInsightsAccess();
  }, [checkInsightsAccess]);
  const navigate = useNavigate();
  // Phase 80: the Tools group of Apps: open or folded, remembered; always open
  // while one of its tools is on screen.
  const [toolsFolded, setToolsFolded] = useState(() => {
    try {
      return localStorage.getItem("slack.sidebar.tools") === "folded";
    } catch {
      return false;
    }
  });
  const toolActive = ["tasks", "calendar", "notes", "skills", "insights"].includes(
    activeChannelId ?? "",
  );
  const toolsOpen = !toolsFolded || toolActive;
  const toggleTools = () => {
    const next = toolsOpen;
    setToolsFolded(next);
    try {
      localStorage.setItem("slack.sidebar.tools", next ? "folded" : "open");
    } catch {
      // A nicety.
    }
  };
  const nameOf = useNameOf();
  // Phase 49: AI News spins while an analysis is being written, wherever you are.
  const analyzingNews = useNewsInsights((s) => s.generating);
  useEffect(() => {
    void useNewsInsights.getState().resume();
  }, []);
  const [deleting, setDeleting] = useState<{ channel: Channel; label: string } | null>(null);
  const [editing, setEditing] = useState<Channel | null>(null);
  const [archiving, setArchiving] = useState<Channel | null>(null);
  const {
    me,
    status,
    channels,
    pinned,
    channelOrder,
    team,
    directory,
    users,
    online,
    usersLoaded,
  } = useChat(
    useShallow((s) => ({
      me: s.me,
      status: s.status,
      channels: s.channels,
      pinned: s.pinned,
      channelOrder: s.channelOrder,
      team: s.team,
      directory: s.directory,
      users: s.users,
      online: s.online,
      usersLoaded: s.usersLoaded,
    })),
  );
  const unread = useChat(
    useShallow((s) =>
      Object.fromEntries(s.channels.map((c) => [c.channelId, selectUnread(s, c.channelId)])),
    ),
  );
  const mentioned = useChat((s) => s.mentioned);

  // `#general` on top, then whoever wrote last: a new message moves its
  // conversation up at once (the store bumps `lastMessageAt` on `message.new`).
  // Phase 53: in your own order once you've placed some (drag, or Move up/down).
  const namedChannels = useMemo(
    () =>
      // Phase 87: whatever the order, a channel on standby goes below the rest.
      standbyLast(
        orderByPreference(
          channels.filter((c) => c.type !== "dm" && !c.archived),
          channelOrder,
        ),
      ),
    [channels, channelOrder],
  );
  const [dragging, setDragging] = useState<string | null>(null);
  const [dropTarget, setDropTarget] = useState<string | null>(null);
  const archivedChannels = useMemo(
    () => orderChannels(channels.filter((c) => c.type !== "dm" && c.archived)),
    [channels],
  );
  const [showArchived, setShowArchived] = useState(false);
  const [folded, setFolded] = useState<PhoneSections>(loadPhoneSections);
  const [marketingFolded, setMarketingFolded] = useState(false);
  const toggleSection = useCallback((section: PhoneSection) => {
    setFolded((prev) => {
      const next = { ...prev, [section]: !prev[section] };
      savePhoneSections(next);
      return next;
    });
  }, []);
  const dms = useMemo(
    () =>
      me
        ? orderDms(
            dmEntries(
              team,
              channels,
              me,
              directory,
              (id) => dmChannelId(me.userId, id),
              users,
              usersLoaded,
            ),
            channels,
            pinned,
          )
        : [],
    [team, channels, me, directory, users, usersLoaded, pinned],
  );

  if (!me) return null;
  const statusInfo = STATUS[status];
  // Phase 38: the Pinned section, channels and DMs in pin order; they leave
  // their usual sections (no duplicates). Archived channels never show there.
  const pinnedSet = new Set(pinned);
  const pinnedItems = pinned.flatMap(
    (id): Array<{ kind: "channel"; channel: Channel } | { kind: "dm"; dm: DmEntry }> => {
      const channel = namedChannels.find((c) => c.channelId === id);
      if (channel) return [{ kind: "channel", channel }];
      const dm = dms.find((d) => d.channelId === id);
      return dm ? [{ kind: "dm", dm }] : [];
    },
  );
  // Phase 53: informational channels (news, tools) get their own section,
  // away from the project channels. Phase 55: so do channels with people from
  // outside MindfulTech (Externals), whatever else they are: you always know.
  // Phase 80: marketing channels (campaigns, content, leads) too, when marked.
  const sectionOf = (c: Channel): "externals" | "marketing" | "info" | "channels" =>
    hasExternals(c, users)
      ? "externals"
      : c.marketing
        ? "marketing"
        : isInformational(c)
          ? "info"
          : "channels";
  const unpinned = namedChannels.filter((c) => !pinnedSet.has(c.channelId));
  const shownExternals = unpinned.filter((c) => sectionOf(c) === "externals");
  const shownInfo = unpinned.filter((c) => sectionOf(c) === "info");
  const shownMarketing = unpinned.filter((c) => sectionOf(c) === "marketing");
  const shownChannels = unpinned.filter((c) => sectionOf(c) === "channels");
  const shownDms = dms.filter((d) => !d.channelId || !pinnedSet.has(d.channelId));
  const myName = nameOf(me.userId, me.email);
  const compact = collapsed;

  function openDm(userId: string) {
    const id = chat.openDm(userId);
    if (id) navigate(`/app/${id}`);
  }

  function dmMenu(dm: (typeof dms)[number]): RowMenuItem[] {
    const items: RowMenuItem[] = [];
    const channel = dm.channelId && channels.find((c) => c.channelId === dm.channelId);
    if (channel) {
      const isPinned = pinned.includes(channel.channelId);
      items.push({
        label: isPinned ? "Unpin" : "Pin to the top",
        icon: isPinned ? <PinOffIcon /> : <PinIcon />,
        onSelect: () => chat.setPinned(channel.channelId, !isPinned),
      });
      items.push({
        label: "Delete conversation",
        icon: <TrashIcon />,
        danger: true,
        onSelect: () => setDeleting({ channel, label: dm.name }),
      });
    }
    return items;
  }

  /** Saves your order with `id` moved to `target`'s place (both in the same section). */
  function reorder(id: string, target: string) {
    const ids = namedChannels.map((c) => c.channelId);
    const next = moveTo(ids, id, target);
    if (next !== ids) chat.setChannelOrder(next);
  }
  /** The section list a channel is ordered in (pinned ones keep their pin order). */
  const orderedList = (c: Channel) =>
    pinnedSet.has(c.channelId)
      ? []
      : {
          externals: shownExternals,
          marketing: shownMarketing,
          info: shownInfo,
          channels: shownChannels,
        }[sectionOf(c)];

  function channelMenu(c: Channel): RowMenuItem[] {
    const items: RowMenuItem[] = [];
    const none = { icon: null, onSelect: () => {} };
    const isPinned = pinned.includes(c.channelId);
    items.push({
      label: isPinned ? "Unpin" : "Pin to the top",
      icon: isPinned ? <PinOffIcon /> : <PinIcon />,
      onSelect: () => chat.setPinned(c.channelId, !isPinned),
    });
    const canEdit = !!me && canEditChannel(c, me.userId, me.role);
    if (canEdit) {
      items.push({ label: "Edit channel", icon: <PencilIcon />, onSelect: () => setEditing(c) });
    } else if (
      me &&
      !c.archived &&
      tasksApiConfigured() &&
      canSetUpProject(c, me.userId, me.role)
    ) {
      // Members who didn't create it can still turn its Task Manager on.
      items.push({
        label: "Turn on Task Manager",
        icon: <KanbanIcon />,
        onSelect: () => setEditing(c),
      });
    }
    // Phase 85: the rest are choices of one thing each, a row apiece.
    // Phase 53: your own order, a step at a time (phones have no drag).
    const list = c.archived ? [] : orderedList(c);
    const at = list.findIndex((x) => x.channelId === c.channelId);
    const order: RowMenuChoice[] = [];
    if (at > 0) {
      order.push({
        label: "Move up",
        node: <ChevronUpIcon />,
        onSelect: () => reorder(c.channelId, list[at - 1]!.channelId),
      });
    }
    if (at >= 0 && at < list.length - 1) {
      order.push({
        label: "Move down",
        node: <ChevronDownIcon />,
        onSelect: () => reorder(c.channelId, list[at + 1]!.channelId),
      });
    }
    if (order.length) items.push({ ...none, label: "Order", group: order });
    const sectioned =
      canEdit && !c.archived && c.channelId !== GENERAL_CHANNEL_ID && sectionOf(c) !== "externals";
    if (sectioned) {
      // Phase 84: its project's priority, a bubble everyone sees.
      items.push({
        ...none,
        label: "Priority",
        group: [
          ...CHANNEL_PRIORITIES.map((p) => ({
            label: `Priority: ${p.label}`,
            node: <PriorityBubble priority={p.level} short />,
            current: c.priority === p.level,
            onSelect: () => chat.updateChannel(c.channelId, { priority: p.level }),
          })),
          ...(c.priority
            ? [
                {
                  label: "No priority",
                  node: <span aria-hidden="true">✕</span>,
                  onSelect: () => chat.updateChannel(c.channelId, { priority: 0 }),
                },
              ]
            : []),
        ],
      });
    }
    // Phase 81: where its project stands (the dot after its name), for every
    // member of the channel, without leaving the list.
    if (me && !c.archived && canSetProjectStatus(c, me.userId, me.role)) {
      const current = projectStatusOf(c);
      items.push({
        ...none,
        label: "Status",
        group: PROJECT_STATUSES.map((status) => ({
          label: `Mark as ${PROJECT_STATUS_LABELS[status]}`,
          node: <ProjectStatusDot status={status} always />,
          text: PROJECT_STATUS_LABELS[status],
          current: status === current,
          onSelect: () => chat.setProjectStatus(c.channelId, status),
        })),
      });
    }
    if (sectioned) {
      // Phase 53 and 80: which section of the sidebar lists it (stored, so it
      // sticks). A channel with externals stays under Externals whatever it's marked.
      const info = isInformational(c);
      const marketing = !!c.marketing;
      items.push({
        ...none,
        label: "Section",
        group: [
          {
            label: "Move to Channels",
            node: <HashIcon />,
            text: "Channels",
            current: !info && !marketing,
            onSelect: () =>
              chat.updateChannel(
                c.channelId,
                marketing ? { marketing: false } : { informational: false },
              ),
          },
          {
            label: "Move to Knowledge",
            node: <NewspaperIcon />,
            text: "Knowledge",
            current: info && !marketing,
            onSelect: () =>
              chat.updateChannel(
                c.channelId,
                marketing ? { marketing: false, informational: true } : { informational: true },
              ),
          },
          {
            label: "Move to Marketing",
            node: <MarketingIcon size={16} aria-hidden="true" />,
            text: "Marketing",
            current: marketing,
            onSelect: () => chat.updateChannel(c.channelId, { marketing: true }),
          },
        ],
      });
    }
    // Its creator or an admin; archived channels live under Archived already.
    if (me && !c.archived && canArchiveChannel(c, me.userId, me.role)) {
      items.push({
        label: "Archive channel",
        icon: <ArchiveIcon />,
        onSelect: () => setArchiving(c),
      });
    }
    // Until the directory arrives, assume the creator exists (never offer it wrongly).
    const creatorKnown = Object.keys(users).length === 0 || !!users[c.createdBy];
    if (me && canDeleteChannel(c, me.userId, creatorKnown, me.role)) {
      items.push({
        label: "Delete channel",
        icon: <TrashIcon />,
        danger: true,
        onSelect: () => setDeleting({ channel: c, label: `#${c.name}` }),
      });
    }
    return items;
  }

  const iconButton =
    "touch-target inline-flex items-center justify-center rounded-md p-1.5 text-ink-secondary hover:bg-surface-hover hover:text-ink";
  /** Hover text: private, or (Phase 55) shared with people outside MindfulTech. */
  const channelTitle = (c: Channel) =>
    hasExternals(c, users)
      ? `#${c.name} · includes people outside MindfulTech`
      : c.type === "private"
        ? `#${c.name} (private)`
        : undefined;

  const modals = (
    <>
      {editing && <EditChannelModal channel={editing} onClose={() => setEditing(null)} />}
      {archiving && <ArchiveChannelModal channel={archiving} onClose={() => setArchiving(null)} />}
      {deleting && (
        <DeleteChannelModal
          channel={deleting.channel}
          label={deleting.label}
          onClose={() => setDeleting(null)}
        />
      )}
    </>
  );

  if (phone) {
    const phoneDmRow = (dm: DmEntry) => {
      const id = dm.userId ? dmChannelId(me.userId, dm.userId) : undefined;
      const isOnline = !!dm.userId && !!online[dm.userId];
      return (
        <PhoneRow
          key={dm.userId ?? dm.email}
          label={dm.name}
          icon={
            <span className="relative inline-flex">
              <Avatar name={dm.name} size="md" />
              <StatusBadge online={isOnline} />
            </span>
          }
          title={dm.userId ? undefined : dmTitle(dm, false)}
          unread={dm.channelId && id !== activeChannelId ? (unread[dm.channelId] ?? 0) : 0}
          urgent
          disabled={!dm.userId}
          onClick={() => dm.userId && openDm(dm.userId)}
          menu={dmMenu(dm)}
          pinned={only === "dms" && !!dm.channelId && pinnedSet.has(dm.channelId)}
        />
      );
    };
    const phoneChannelRow = (c: Channel) => (
      <PhoneRow
        key={c.channelId}
        label={c.name}
        icon={
          hasExternals(c, users) ? (
            <ExternalGlyph className="text-[22px]" />
          ) : (
            <ChannelIcon channel={c} className="text-[22px] text-ink-secondary" />
          )
        }
        title={channelTitle(c)}
        unread={unread[c.channelId] ?? 0}
        urgent={!!mentioned[c.channelId]}
        status={projectStatusOf(c)}
        priority={c.priority}
        onClick={() => navigate(`/app/${c.channelId}`)}
        menu={channelMenu(c)}
      />
    );
    const dmRows = (
      <>
        {/* The DMs tab lists every DM (pinned first); Home leaves pinned ones to Pinned. */}
        {(only === "dms" ? dms : shownDms).map(phoneDmRow)}
        {dms.length === 0 && (
          <li className="px-4 py-2 text-sm text-ink-secondary">
            Your team appears here once they sign in.
          </li>
        )}
        <AddRow label="Start a new message" onClick={onNewDm} />
      </>
    );
    if (only === "dms") {
      return (
        <>
          {modals}
          <ul className="py-2" aria-label="Direct messages">
            {dmRows}
          </ul>
        </>
      );
    }
    return (
      <>
        {modals}
        <nav aria-label="Channels, direct messages and apps" data-phone-lists>
          {pinnedItems.length > 0 && (
            <PhoneSectionBlock
              title="Pinned"
              icon={<PinIcon />}
              folded={folded.pinned}
              onToggle={() => toggleSection("pinned")}
            >
              {pinnedItems.map((item) =>
                item.kind === "channel" ? phoneChannelRow(item.channel) : phoneDmRow(item.dm),
              )}
            </PhoneSectionBlock>
          )}
          {shownInfo.length > 0 && (
            <PhoneSectionBlock
              title="Knowledge"
              icon={<NewspaperIcon />}
              folded={folded.info}
              onToggle={() => toggleSection("info")}
            >
              {shownInfo.map(phoneChannelRow)}
            </PhoneSectionBlock>
          )}
          {shownMarketing.length > 0 && (
            <PhoneSectionBlock
              title="Marketing"
              icon={<MarketingIcon size={18} aria-hidden="true" />}
              folded={marketingFolded}
              onToggle={() => setMarketingFolded((f) => !f)}
            >
              {shownMarketing.map(phoneChannelRow)}
            </PhoneSectionBlock>
          )}
          {shownExternals.length > 0 && (
            <PhoneSectionBlock
              title="Externals"
              icon={<ExternalIcon />}
              folded={folded.externals}
              onToggle={() => toggleSection("externals")}
            >
              {shownExternals.map(phoneChannelRow)}
            </PhoneSectionBlock>
          )}
          <PhoneSectionBlock
            title="Channels"
            icon={<HashIcon />}
            folded={folded.channels}
            onToggle={() => toggleSection("channels")}
            onOpen={onOpenSwitcher}
            openLabel="Browse channels"
          >
            {shownChannels.map(phoneChannelRow)}
            {archivedChannels.length > 0 && (
              <li>
                <button
                  type="button"
                  onClick={() => setShowArchived((v) => !v)}
                  aria-expanded={showArchived}
                  className="flex w-full items-center gap-4 px-4 py-2.5 text-left text-[17px] text-ink-secondary active:bg-surface-hover"
                >
                  <span className="flex w-9 shrink-0 justify-center text-[22px]">
                    <ArchiveIcon />
                  </span>
                  <span className="flex-1">Archived ({archivedChannels.length})</span>
                  <ChevronDownIcon className={showArchived ? "rotate-180" : ""} />
                </button>
              </li>
            )}
            {showArchived &&
              archivedChannels.map((c) => (
                <PhoneRow
                  key={c.channelId}
                  label={c.name}
                  icon={<ArchiveIcon className="text-[20px] text-ink-secondary" />}
                  title={`#${c.name} (archived)`}
                  unread={0}
                  faded
                  onClick={() => navigate(`/app/${c.channelId}`)}
                />
              ))}
            <AddRow label="Add channel" onClick={onCreateChannel} />
          </PhoneSectionBlock>
          <PhoneSectionBlock
            title="Direct Messages"
            icon={<DmsIcon />}
            folded={folded.dms}
            onToggle={() => toggleSection("dms")}
            onOpen={() => navigate("/app/dms")}
            openLabel="All direct messages"
          >
            {dmRows}
          </PhoneSectionBlock>
          <PhoneSectionBlock
            title="Apps"
            icon={<AppsIcon />}
            folded={folded.apps}
            onToggle={() => toggleSection("apps")}
          >
            {[
              ...PHONE_APPS,
              ...(me && me.role !== "guest" ? [SALES_APP, MUSIC_APP] : []),
              ...(insightsAllowed ? [INSIGHTS_APP] : []),
            ].map((app) => (
              <PhoneRow
                key={app.path}
                label={app.label}
                icon={<AppTile app={app} />}
                chip="APP"
                unread={0}
                onClick={() => navigate(app.path)}
              />
            ))}
          </PhoneSectionBlock>
        </nav>
      </>
    );
  }

  /** Drag to reorder within its section (desktop); none in Pinned or the icon rail. */
  const dragFor = (c: Channel): NavItemProps["drag"] => {
    if (compact || pinnedSet.has(c.channelId)) return undefined;
    const sameSection = (id: string | null) => {
      const from = id && namedChannels.find((x) => x.channelId === id);
      return !!from && !pinnedSet.has(from.channelId) && sectionOf(from) === sectionOf(c);
    };
    return {
      over: dropTarget === c.channelId && dragging !== c.channelId,
      onDragStart: () => setDragging(c.channelId),
      onDragEnter: () => {
        if (!sameSection(dragging)) return false;
        if (dropTarget !== c.channelId) setDropTarget(c.channelId);
        return true;
      },
      onDrop: () => {
        if (dragging && sameSection(dragging)) reorder(dragging, c.channelId);
        setDragging(null);
        setDropTarget(null);
      },
      onDragEnd: () => {
        setDragging(null);
        setDropTarget(null);
      },
    };
  };

  const channelNavItem = (c: Channel) => (
    <NavItem
      key={c.channelId}
      drag={dragFor(c)}
      compact={compact}
      label={c.name}
      icon={hasExternals(c, users) ? <ExternalGlyph /> : <ChannelIcon channel={c} />}
      title={channelTitle(c)}
      active={c.channelId === activeChannelId}
      unread={c.channelId === activeChannelId ? 0 : (unread[c.channelId] ?? 0)}
      urgent={!!mentioned[c.channelId]}
      status={projectStatusOf(c)}
      priority={c.priority}
      onClick={() => navigate(`/app/${c.channelId}`)}
      menu={channelMenu(c)}
    />
  );
  const dmNavItem = (dm: DmEntry) => {
    const id = dm.userId ? dmChannelId(me.userId, dm.userId) : undefined;
    const isOnline = !!dm.userId && !!online[dm.userId];
    return (
      <NavItem
        key={dm.userId ?? dm.email}
        compact={compact}
        label={dm.name}
        icon={
          <span className="relative inline-flex">
            <Avatar name={dm.name} size={compact ? "md" : "sm"} />
            <PresenceDot online={isOnline} overlay />
          </span>
        }
        title={`${dmTitle(dm, compact)} · ${isOnline ? "Online" : "Offline"}`}
        active={id === activeChannelId}
        unread={dm.channelId && id !== activeChannelId ? (unread[dm.channelId] ?? 0) : 0}
        urgent
        disabled={!dm.userId}
        onClick={() => dm.userId && openDm(dm.userId)}
        menu={dmMenu(dm)}
      />
    );
  };

  return (
    // On the glass of the app's <aside> (Phase 37b): no background of its own.
    <div className="flex h-full flex-col">
      {modals}
      {!only && (
        <header
          className={`flex items-center border-b border-white/10 py-3 ${
            compact ? "flex-col gap-2 px-2" : "gap-3 px-4"
          }`}
        >
          <span
            className="relative"
            title={compact ? `MindfulTech · ${statusInfo.label}` : undefined}
          >
            <Logo />
            {compact && (
              <span
                className={`absolute -bottom-0.5 -right-0.5 h-3 w-3 rounded-full border-2 border-surface-sidebar ${statusInfo.dot}`}
              />
            )}
          </span>
          {!compact && (
            <div className="min-w-0 flex-1">
              <p className="truncate font-semibold text-ink">MindfulTech</p>
              <p
                className="flex items-center gap-1.5 text-xs text-ink-secondary"
                aria-live="polite"
              >
                <span className={`h-2 w-2 rounded-full ${statusInfo.dot}`} />
                {statusInfo.label}
              </p>
            </div>
          )}
          <NotificationBell className={iconButton} />
          {onToggleCollapsed && (
            <button
              type="button"
              onClick={onToggleCollapsed}
              className={iconButton}
              aria-label={compact ? "Expand sidebar" : "Collapse sidebar"}
              title={`${compact ? "Expand" : "Collapse"} (Ctrl B)`}
            >
              {compact ? <PanelLeftOpenIcon /> : <PanelLeftCloseIcon />}
            </button>
          )}
        </header>
      )}

      {!only && (
        <div className={compact ? "flex justify-center px-2 pt-3" : "px-3 pt-3"}>
          <button
            type="button"
            onClick={onOpenSwitcher}
            title={compact ? `Search… (${SHORTCUT})` : undefined}
            aria-label="Search messages, channels and people"
            className={
              compact
                ? iconButton
                : "touch-target flex w-full items-center gap-2 rounded-md border border-white/10 bg-white/5 px-2.5 py-1.5 text-sm text-ink-secondary hover:border-primary"
            }
          >
            <SearchIcon />
            {!compact && (
              <>
                <span className="flex-1 text-left">Search…</span>
                <kbd className="rounded border border-line px-1 text-[10px]">{SHORTCUT}</kbd>
              </>
            )}
          </button>
        </div>
      )}
      <nav
        className="flex-1 overflow-y-auto overflow-x-hidden pb-4"
        aria-label="Channels and direct messages"
      >
        {only !== "dms" && pinnedItems.length > 0 && (
          <Section title="Pinned" compact={compact}>
            <ul className="space-y-0.5 px-2" aria-label="Pinned conversations">
              {pinnedItems.map((item) =>
                item.kind === "channel" ? channelNavItem(item.channel) : dmNavItem(item.dm),
              )}
            </ul>
          </Section>
        )}

        {only !== "dms" && shownInfo.length > 0 && (
          <Section title="Knowledge" compact={compact}>
            <ul className="space-y-0.5 px-2" aria-label="Knowledge">
              {shownInfo.map(channelNavItem)}
            </ul>
          </Section>
        )}

        {/* Phase 80: Marketing is always there on the desktop, so there's a place to move channels to. */}
        {only !== "dms" && (
          <Section title="Marketing" compact={compact}>
            <ul className="space-y-0.5 px-2" aria-label="Marketing">
              {shownMarketing.map(channelNavItem)}
              {shownMarketing.length === 0 && !compact && (
                <li className="px-2 py-1 text-xs text-ink-secondary">
                  No channels yet. Open a channel&apos;s menu (⋯) and choose “Move to Marketing”.
                </li>
              )}
            </ul>
          </Section>
        )}

        {only !== "dms" && (
          <Section
            title="Channels"
            compact={compact}
            action={
              <button
                type="button"
                onClick={onCreateChannel}
                className={iconButton}
                aria-label="Create channel"
                title="Create channel"
              >
                <PlusIcon />
              </button>
            }
          >
            <ul className="space-y-0.5 px-2">{shownChannels.map(channelNavItem)}</ul>
          </Section>
        )}

        {only !== "dms" && shownExternals.length > 0 && (
          <Section title="Externals" compact={compact}>
            <ul className="space-y-0.5 px-2" aria-label="Externals">
              {shownExternals.map(channelNavItem)}
            </ul>
          </Section>
        )}

        {archivedChannels.length > 0 && only !== "dms" && (
          <Section
            title="Archived"
            compact={compact}
            // The whole row folds the section, not only the chevron.
            toggle={{
              open: showArchived,
              onToggle: () => setShowArchived((v) => !v),
              label: showArchived
                ? "Hide archived channels"
                : `Show archived channels (${archivedChannels.length})`,
            }}
            action={
              <button
                type="button"
                onClick={() => setShowArchived((v) => !v)}
                className={iconButton}
                aria-expanded={showArchived}
                aria-label={showArchived ? "Hide archived channels" : "Show archived channels"}
                title={showArchived ? "Hide" : `Show (${archivedChannels.length})`}
              >
                <ChevronDownIcon className={showArchived ? "rotate-180" : ""} />
              </button>
            }
          >
            {showArchived && (
              <ul className="space-y-0.5 px-2">
                {archivedChannels.map((c) => (
                  <NavItem
                    key={c.channelId}
                    compact={compact}
                    label={c.name}
                    icon={<ArchiveIcon className="text-ink-secondary" />}
                    title={`#${c.name} (archived)`}
                    active={c.channelId === activeChannelId}
                    unread={0}
                    onClick={() => navigate(`/app/${c.channelId}`)}
                  />
                ))}
              </ul>
            )}
          </Section>
        )}

        {only !== "channels" && (
          <Section
            title="Direct messages"
            compact={compact}
            action={
              <button
                type="button"
                onClick={onNewDm}
                className={iconButton}
                aria-label="New direct message"
                title="New direct message"
              >
                <PlusIcon />
              </button>
            }
          >
            <ul className="space-y-0.5 px-2">
              {shownDms.map(dmNavItem)}
              {dms.length === 0 && !compact && (
                <li className="px-2 py-1 text-xs text-ink-secondary">
                  Your team appears here once they sign in.
                </li>
              )}
            </ul>
          </Section>
        )}

        {only !== "dms" && (
          <Section title="Apps" compact={compact}>
            <ul className="space-y-0.5 px-2">
              <NavItem
                compact={compact}
                label="AI News"
                icon={
                  analyzingNews ? (
                    <RefreshIcon className="animate-spin text-primary" aria-hidden="true" />
                  ) : (
                    <NewspaperIcon className="text-ink-secondary" />
                  )
                }
                title={analyzingNews ? "AI News: analizando las noticias…" : undefined}
                active={activeChannelId === "news"}
                unread={0}
                onClick={() => navigate("/app/news")}
              />
              <NavItem
                compact={compact}
                label="Vault"
                icon={<LockIcon className="text-ink-secondary" />}
                active={activeChannelId === "vault"}
                unread={0}
                onClick={() => navigate("/app/vault")}
              />
              {me && me.role !== "guest" && (
                <NavItem
                  compact={compact}
                  label="Música"
                  icon={<MusicIcon size={16} className="text-ink-secondary" aria-hidden="true" />}
                  active={activeChannelId === "music"}
                  unread={0}
                  onClick={() => navigate("/app/music")}
                />
              )}
              {me && me.role !== "guest" && (
                <NavItem
                  compact={compact}
                  label="Sales"
                  icon={<SalesIcon size={16} className="text-ink-secondary" aria-hidden="true" />}
                  active={activeChannelId === "sales"}
                  unread={0}
                  onClick={() => navigate("/app/sales")}
                />
              )}
              {/* Phase 68: Discovery, for the team only (members and admins, never guests). */}
              {me && me.role !== "guest" && (
                <ExternalNavItem
                  compact={compact}
                  label="Discovery"
                  href={DISCOVERY_URL}
                  icon={<CompassIcon size={16} className="text-ink-secondary" aria-hidden="true" />}
                />
              )}
              {/* Phase 80: the everyday tools, folded into one group (flat in the icon rail). */}
              {compact ? (
                <>
                  <NavItem
                    compact={compact}
                    label="Task Manager"
                    icon={<KanbanIcon className="text-ink-secondary" />}
                    active={activeChannelId === "tasks"}
                    unread={0}
                    onClick={() => navigate("/app/tasks")}
                  />
                  <NavItem
                    compact={compact}
                    label="Calendar"
                    icon={<CalendarIcon className="text-ink-secondary" />}
                    active={activeChannelId === "calendar"}
                    unread={0}
                    onClick={() => navigate("/app/calendar")}
                  />
                  <NavItem
                    compact={compact}
                    label="AI Notes"
                    icon={<SparklesIcon className="text-ink-secondary" />}
                    active={activeChannelId === "notes"}
                    unread={0}
                    onClick={() => navigate("/app/notes")}
                  />
                  <NavItem
                    compact={compact}
                    label="AI Skills"
                    icon={<PuzzleIcon className="text-ink-secondary" />}
                    active={activeChannelId === "skills"}
                    unread={0}
                    onClick={() => navigate("/app/skills")}
                  />
                  {insightsAllowed && (
                    <NavItem
                      compact={compact}
                      label="Insights"
                      icon={
                        <ChartIcon size={16} className="text-ink-secondary" aria-hidden="true" />
                      }
                      active={activeChannelId === "insights"}
                      unread={0}
                      onClick={() => navigate("/app/insights")}
                    />
                  )}
                </>
              ) : (
                <li>
                  <button
                    type="button"
                    onClick={toggleTools}
                    aria-expanded={toolsOpen}
                    className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm text-ink-secondary hover:bg-surface-hover hover:text-ink focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                    data-tools-group
                  >
                    <ToolsIcon size={16} className="shrink-0" aria-hidden="true" />
                    <span className="min-w-0 flex-1 truncate">Tools</span>
                    <ChevronDownIcon
                      className={`transition-transform ${toolsOpen ? "rotate-180" : ""}`}
                      aria-hidden="true"
                    />
                  </button>
                  {toolsOpen && (
                    <ul className="ml-3 mt-0.5 space-y-0.5 border-l border-white/10 pl-1">
                      <NavItem
                        compact={compact}
                        label="Task Manager"
                        icon={<KanbanIcon className="text-ink-secondary" />}
                        active={activeChannelId === "tasks"}
                        unread={0}
                        onClick={() => navigate("/app/tasks")}
                      />
                      <NavItem
                        compact={compact}
                        label="Calendar"
                        icon={<CalendarIcon className="text-ink-secondary" />}
                        active={activeChannelId === "calendar"}
                        unread={0}
                        onClick={() => navigate("/app/calendar")}
                      />
                      <NavItem
                        compact={compact}
                        label="AI Notes"
                        icon={<SparklesIcon className="text-ink-secondary" />}
                        active={activeChannelId === "notes"}
                        unread={0}
                        onClick={() => navigate("/app/notes")}
                      />
                      <NavItem
                        compact={compact}
                        label="AI Skills"
                        icon={<PuzzleIcon className="text-ink-secondary" />}
                        active={activeChannelId === "skills"}
                        unread={0}
                        onClick={() => navigate("/app/skills")}
                      />
                      {insightsAllowed && (
                        <NavItem
                          compact={compact}
                          label="Insights"
                          icon={
                            <ChartIcon
                              size={16}
                              className="text-ink-secondary"
                              aria-hidden="true"
                            />
                          }
                          active={activeChannelId === "insights"}
                          unread={0}
                          onClick={() => navigate("/app/insights")}
                        />
                      )}
                    </ul>
                  )}
                </li>
              )}
            </ul>
          </Section>
        )}
      </nav>

      {!only && (
        <footer
          className={`flex items-center gap-2 border-t border-white/10 py-3 ${
            compact ? "flex-col px-2" : "px-3"
          }`}
        >
          <button
            type="button"
            onClick={onOpenSettings}
            className={`flex min-w-0 items-center gap-2 rounded-md text-left hover:bg-surface-hover ${
              compact ? "p-1" : "flex-1 p-1"
            }`}
            title={`${myName} · Settings`}
            aria-label="Profile and settings"
          >
            <Avatar name={myName} mine size="sm" />
            {!compact && (
              <span className="min-w-0 flex-1">
                <span className="block truncate text-sm font-medium text-ink">{myName}</span>
                <span className="block truncate text-xs text-ink-secondary">{me.email}</span>
              </span>
            )}
          </button>
          {!compact && <ThemeToggle className={iconButton} />}
          {!compact && (
            <button
              type="button"
              onClick={onOpenSettings}
              className={iconButton}
              aria-label="Settings"
              title="Settings"
            >
              <SettingsIcon />
            </button>
          )}
          <button
            type="button"
            onClick={onSignOut}
            className={iconButton}
            aria-label="Sign out"
            title="Sign out"
          >
            <LogOutIcon />
          </button>
        </footer>
      )}
    </div>
  );
}
