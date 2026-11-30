import {
  canArchiveChannel,
  canEditChannel,
  canRenameChannel,
  canSetProjectStatus,
  canSetUpProject,
  ChannelNameSchema,
  ChannelUpdateActionSchema,
  MAX_CHANNEL_DESCRIPTION_LENGTH,
  MAX_CHANNEL_NAME_LENGTH,
  MAX_CHANNEL_TOPIC_LENGTH,
  PLAUSIBLE_EMAIL,
  PROJECT_STATUSES,
  projectStatusOf,
  slugifyChannelName,
  type ChannelVisibility,
  type Channel,
  type ProjectStatus,
} from "@mindfultech/shared";
import { useEffect, useState, type FormEvent } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { useShallow } from "zustand/react/shallow";
import { fallbackChannelId, showsChannel } from "../lib/channels";
import { chat, type ChannelEdit } from "../lib/chat";
import { forgetRecent } from "../lib/recents";
import {
  projectBoardOf,
  projectChoiceOf,
  projectChoiceValid,
  projectEdit,
  type ProjectChoice,
} from "../lib/projects";
import { channelsApi, tasksApiConfigured } from "../lib/tasksApi";
import { useChat } from "../store";
import { useTasks } from "../store/tasks";
import { ArchiveIcon, GlobeIcon, ExternalIcon, KanbanIcon, LockIcon } from "./icons";
import { Modal, SecondaryButton } from "./Modal";
import { PROJECT_STATUS_LABELS, ProjectStatusDot } from "./ProjectStatusDot";
import { UserPicker } from "./UserPicker";

/** Everyone in the directory except me and guests (who can't chat), sorted by display name. */
function useOtherUsers() {
  const myUserId = useChat((s) => s.me?.userId);
  const users = useChat(useShallow((s) => Object.values(s.users)));
  return users
    .filter((u) => u.userId !== myUserId && u.role !== "guest")
    .sort((a, b) => a.displayName.localeCompare(b.displayName));
}

const VISIBILITY: Array<{
  value: ChannelVisibility;
  label: string;
  hint: string;
  Icon: typeof LockIcon;
}> = [
  { value: "private", label: "Private", hint: "Only people you invite", Icon: LockIcon },
  { value: "public", label: "Public", hint: "Visible to the whole team", Icon: GlobeIcon },
];

/**
 * "Mark this channel as a Project": link one of your boards, or have a new one
 * created with the channel's name (in the same transaction as the channel).
 * Hidden on deployments without the Task Manager.
 */
function ProjectSection({
  value,
  onChange,
  channelName,
  disabled = false,
}: Readonly<{
  value: ProjectChoice;
  onChange: (next: ProjectChoice) => void;
  channelName: string;
  disabled?: boolean;
}>) {
  const me = useChat((s) => s.me);
  const { boards, boardsLoaded, loadBoards } = useTasks(
    useShallow((s) => ({
      boards: s.boards,
      boardsLoaded: s.boardsLoaded,
      loadBoards: s.loadBoards,
    })),
  );
  const configured = tasksApiConfigured();
  useEffect(() => {
    if (configured && value.isProject && !boardsLoaded) void loadBoards();
  }, [configured, value.isProject, boardsLoaded, loadBoards]);
  if (!configured) return null;
  const canCreateBoard = me?.role !== "guest";
  const set = (patch: Partial<ProjectChoice>) => onChange({ ...value, ...patch });
  const radio = (mode: ProjectChoice["mode"]) =>
    `flex cursor-pointer items-start gap-2 rounded-lg border p-3 text-sm ${
      value.mode === mode ? "border-primary bg-primary/10" : "border-line hover:bg-surface-hover"
    }`;

  return (
    <fieldset className="space-y-2" aria-label="Project">
      {/* Text sits directly under the label (a grid lays it out), so it names the switch. */}
      <label className="grid cursor-pointer grid-cols-[1fr_auto] items-center gap-x-3 rounded-lg border border-line px-3 py-2.5">
        <span className="flex items-center gap-1.5 text-sm font-medium text-ink">
          <KanbanIcon className="text-ink-secondary" /> Mark this channel as a Project
        </span>
        <span className="col-start-1 block text-xs text-ink-secondary">
          Adds a 📊 Board shortcut to the channel header.
        </span>
        <input
          type="checkbox"
          role="switch"
          aria-checked={value.isProject}
          checked={value.isProject}
          disabled={disabled}
          onChange={(e) => set({ isProject: e.target.checked })}
          className="peer sr-only"
        />
        <span
          aria-hidden="true"
          className="relative col-start-2 row-span-2 row-start-1 h-6 w-11 shrink-0 rounded-full bg-line transition-colors peer-checked:bg-primary peer-disabled:opacity-50 peer-focus-visible:ring-2 peer-focus-visible:ring-primary/40 after:absolute after:left-0.5 after:top-0.5 after:h-5 after:w-5 after:rounded-full after:bg-surface after:shadow after:transition-transform peer-checked:after:translate-x-5"
        />
      </label>
      {value.isProject && (
        <div className="space-y-2" role="radiogroup" aria-label="Board">
          <label className={radio("link")}>
            <input
              type="radio"
              name="project-board"
              className="mt-0.5"
              checked={value.mode === "link"}
              disabled={disabled}
              onChange={() => set({ mode: "link" })}
            />
            <span className="min-w-0 flex-1">
              <span className="block font-medium text-ink">Link an existing board</span>
              <select
                aria-label="Board to link"
                className="input mt-1.5"
                value={value.boardId}
                disabled={disabled || value.mode !== "link"}
                onChange={(e) => set({ boardId: e.target.value })}
              >
                <option value="">{boardsLoaded ? "Choose a board…" : "Loading boards…"}</option>
                {value.boardId && !boards.some((b) => b.boardId === value.boardId) && (
                  // Linked before the list loaded, or a board you can no longer see.
                  <option value={value.boardId}>
                    {boardsLoaded ? "Current board (not in your list)" : "Current board"}
                  </option>
                )}
                {boards.map((b) => (
                  <option key={b.boardId} value={b.boardId}>
                    {b.name}
                  </option>
                ))}
              </select>
            </span>
          </label>
          {canCreateBoard && (
            <label
              className={radio("create").replace("flex items-start", "grid grid-cols-[auto_1fr]")}
            >
              <input
                type="radio"
                name="project-board"
                className="row-span-2 mt-0.5"
                checked={value.mode === "create"}
                disabled={disabled}
                onChange={() => set({ mode: "create" })}
              />
              <span className="block font-medium text-ink">Create a new board automatically</span>
              <span className="col-start-2 block text-xs text-ink-secondary">
                Named {channelName.trim() ? `“${channelName.trim()}”` : "after the channel"}; the
                channel's members join it.
              </span>
            </label>
          )}
        </div>
      )}
    </fieldset>
  );
}

export function CreateChannelModal({
  onClose,
  onCreated,
}: Readonly<{
  onClose: () => void;
  onCreated: (channelId: string) => void;
}>) {
  const others = useOtherUsers();
  const [value, setValue] = useState("");
  const [visibility, setVisibility] = useState<ChannelVisibility>("private");
  const [invitees, setInvitees] = useState<string[]>([]);
  const [project, setProject] = useState<ProjectChoice>(projectChoiceOf());
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // The name is saved as typed ("Web Design"); the slug only guards uniqueness.
  const name = value.trim();
  const slug = slugifyChannelName(value);
  const projectOk = projectChoiceValid(project);

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    if (!ChannelNameSchema.safeParse(name).success) {
      setError(`Use up to ${MAX_CHANNEL_NAME_LENGTH} characters, including a letter or number.`);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      onCreated(
        await chat.createChannel(
          name,
          visibility,
          visibility === "private" ? invitees : [],
          projectBoardOf(project) ?? undefined,
        ),
      );
    } catch (err) {
      setError(err instanceof Error ? err.message : "Couldn't create the channel.");
      setBusy(false);
    }
  }

  return (
    <Modal
      title="Create channel"
      onClose={onClose}
      footer={
        <>
          <SecondaryButton onClick={onClose}>Cancel</SecondaryButton>
          <button
            type="submit"
            form="create-channel"
            className="btn-primary"
            disabled={busy || !name || !projectOk}
          >
            {busy ? "Creating…" : "Create"}
          </button>
        </>
      }
    >
      <form id="create-channel" onSubmit={handleSubmit} className="space-y-5">
        <div className="space-y-1.5">
          <label htmlFor="channel-name" className="text-sm font-medium text-ink">
            Name
          </label>
          <input
            id="channel-name"
            className="input"
            placeholder="e.g. Web Design"
            value={value}
            maxLength={MAX_CHANNEL_NAME_LENGTH}
            onChange={(e) => setValue(e.target.value)}
            disabled={busy}
          />
          {name && !slug && (
            <p className="text-xs text-ink-secondary">Include at least one letter or number.</p>
          )}
        </div>

        <fieldset className="space-y-1.5">
          <legend className="mb-1.5 text-sm font-medium text-ink">Visibility</legend>
          <div className="grid grid-cols-2 gap-2" role="radiogroup" aria-label="Visibility">
            {VISIBILITY.map(({ value: v, label, hint, Icon }) => (
              <button
                key={v}
                type="button"
                role="radio"
                aria-checked={visibility === v}
                onClick={() => setVisibility(v)}
                className={`rounded-lg border p-3 text-left transition-colors ${
                  visibility === v
                    ? "border-primary bg-primary/15"
                    : "border-line hover:bg-surface-hover"
                }`}
              >
                <span className="flex items-center gap-1.5 text-sm font-semibold text-ink">
                  <Icon /> {label}
                </span>
                <span className="mt-0.5 block text-xs text-ink-secondary">{hint}</span>
              </button>
            ))}
          </div>
        </fieldset>

        {visibility === "private" && (
          <div className="space-y-1.5">
            <p className="text-sm font-medium text-ink">
              Invite people{" "}
              <span className="font-normal text-ink-secondary">({invitees.length} selected)</span>
            </p>
            <UserPicker users={others} selected={invitees} onChange={setInvitees} />
          </div>
        )}

        <ProjectSection value={project} onChange={setProject} channelName={name} disabled={busy} />

        {error && (
          <p
            role="alert"
            className="rounded-lg border border-error/40 bg-error/10 px-3 py-2 text-sm text-ink"
          >
            {error}
          </p>
        )}
      </form>
    </Modal>
  );
}

/** Invite more people to a private channel (only its creator sees this). */
/** A plausible email address (the server checks it properly). */
const EMAIL = PLAUSIBLE_EMAIL;

/**
 * Invites people to a private channel: teammates (and externals already in
 * the directory) from the list, or (Phase 55) anyone by email. An address
 * outside MindfulTech becomes an external: they see this channel and nothing
 * else of the team's, and the channel moves to Externals for everyone.
 */
export function InviteModal({
  channel,
  onClose,
}: Readonly<{ channel: Channel; onClose: () => void }>) {
  const myUserId = useChat((s) => s.me?.userId);
  const users = useChat(useShallow((s) => Object.values(s.users)));
  const showToast = useChat((s) => s.showToast);
  // Teammates and externals already known (from a board or another channel).
  const people = users
    .filter((u) => u.userId !== myUserId)
    .sort((a, b) => a.displayName.localeCompare(b.displayName));
  const [selected, setSelected] = useState<string[]>([]);
  const [email, setEmail] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const emailValid = EMAIL.test(email.trim());
  const byEmail = tasksApiConfigured();
  const picksExternal = selected.some((id) => users.find((u) => u.userId === id)?.role === "guest");

  async function sendInvite(e: FormEvent) {
    e.preventDefault();
    if (!emailValid || busy) return;
    const address = email.trim();
    setBusy(true);
    setError(null);
    try {
      const { invited } = await channelsApi.inviteByEmail(channel.channelId, address);
      chat.refreshUsers(); // their name (and the External badge) right away
      showToast(
        invited.role === "guest"
          ? invited.created
            ? `Invitation sent to ${address}. They'll get an email with a temporary password and will only see #${channel.name}.`
            : `${address} (external) now has access to #${channel.name}.`
          : `${address} joined #${channel.name}.`,
        "success",
      );
      setEmail("");
    } catch (err) {
      setError(err instanceof Error ? err.message : "Couldn't send the invitation.");
    }
    setBusy(false);
  }

  return (
    <Modal
      title={`Invite to #${channel.name}`}
      onClose={onClose}
      footer={
        <>
          <SecondaryButton onClick={onClose}>Close</SecondaryButton>
          <button
            type="button"
            className="btn-primary"
            disabled={selected.length === 0}
            onClick={() => {
              chat.invite(channel.channelId, selected);
              onClose();
            }}
          >
            Invite{selected.length > 0 ? ` (${selected.length})` : ""}
          </button>
        </>
      }
    >
      <div className="space-y-4">
        {byEmail && (
          <form onSubmit={(e) => void sendInvite(e)} className="space-y-1.5" data-invite-email>
            <label htmlFor="channel-invite-email" className="text-sm font-medium text-ink">
              Invite someone outside MindfulTech
            </label>
            <div className="flex gap-2">
              <input
                id="channel-invite-email"
                type="email"
                inputMode="email"
                autoComplete="off"
                placeholder="client@company.com"
                className="input min-w-0 flex-1"
                value={email}
                onChange={(e) => setEmail(e.target.value)}
              />
              <button type="submit" className="btn-primary" disabled={busy || !emailValid}>
                {busy ? "Inviting…" : "Send invite"}
              </button>
            </div>
            <p className="flex items-start gap-1.5 text-xs text-ink-secondary">
              <ExternalIcon className="mt-px shrink-0 text-warning" aria-hidden="true" />
              <span>
                They join as an <strong className="text-warning">external</strong>: they see only
                this channel, never your other channels, DMs or files. The channel moves to{" "}
                <strong>Externals</strong> and is marked for everyone.
              </span>
            </p>
          </form>
        )}
        <div className="space-y-1.5">
          {byEmail && <p className="text-sm font-medium text-ink">Or add people you know</p>}
          <UserPicker
            users={people}
            selected={selected}
            onChange={setSelected}
            locked={channel.members ?? []}
          />
          {picksExternal && (
            <p className="text-xs text-warning" role="note">
              You're adding someone from outside MindfulTech: they'll see everything in #
              {channel.name}.
            </p>
          )}
        </div>
        {error && (
          <p
            role="alert"
            className="rounded-lg border border-error/40 bg-error/10 px-3 py-2 text-sm text-ink"
          >
            {error}
          </p>
        )}
      </div>
    </Modal>
  );
}

/** Start a direct message with anyone in the directory (the "+" next to Direct messages). */
export function NewDmModal({
  onClose,
  onOpened,
}: Readonly<{ onClose: () => void; onOpened: (channelId: string) => void }>) {
  const others = useOtherUsers();
  return (
    <Modal
      title="New direct message"
      onClose={onClose}
      footer={<SecondaryButton onClick={onClose}>Cancel</SecondaryButton>}
    >
      <UserPicker
        users={others}
        selected={[]}
        mode="single"
        onChange={([userId]) => {
          const channelId = userId && chat.openDm(userId);
          if (channelId) onOpened(channelId);
        }}
      />
    </Modal>
  );
}

/**
 * Confirms deleting a channel or DM. The server pushes `channel.deleted` to
 * everyone who could see it; ChatLayout then moves whoever is viewing it away.
 */
export function DeleteChannelModal({
  channel,
  label,
  onClose,
}: Readonly<{ channel: Channel; label: string; onClose: () => void }>) {
  const dm = channel.type === "dm";
  return (
    <Modal
      title={dm ? "Delete conversation" : "Delete channel"}
      width="sm"
      onClose={onClose}
      footer={
        <>
          <SecondaryButton onClick={onClose}>Cancel</SecondaryButton>
          <button
            type="button"
            className="inline-flex items-center gap-2 rounded-lg bg-error px-4 py-2 text-sm font-semibold text-on-accent hover:opacity-90"
            onClick={() => {
              chat.deleteChannel(channel.channelId);
              onClose();
            }}
          >
            Delete
          </button>
        </>
      }
    >
      <p className="text-sm text-ink">
        {dm ? (
          <>
            Delete your conversation with <strong>{label}</strong>? All of its messages will be
            removed for both of you.
          </>
        ) : (
          <>
            Delete <strong>{label}</strong>? All of its messages will be removed and it will
            disappear for every member.
          </>
        )}
      </p>
      <p className="mt-2 text-xs text-ink-secondary">This can't be undone.</p>
    </Modal>
  );
}

/**
 * Archives a channel (Phase 32: its creator or an admin): read-only, listed
 * under Archived. Archived from inside it (or one of its threads), the app
 * moves on to #general (or the first channel still active) instead of staying
 * on a channel that just went read-only, and it's no longer a recent place to
 * go back to. Shared by the sidebar's menu and Edit channel.
 */
export function useArchiveChannel(): (channel: Channel) => void {
  const me = useChat((s) => s.me);
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const showToast = useChat((s) => s.showToast);
  return (channel) => {
    chat.updateChannel(channel.channelId, { archived: true });
    if (me) forgetRecent(me.userId, channel.channelId);
    if (showsChannel(pathname, channel.channelId)) {
      const next = fallbackChannelId(useChat.getState().channels, channel.channelId);
      void navigate(`/app/${encodeURIComponent(next)}`, { replace: true });
    }
    showToast(`#${channel.name} archived. It's under Archived in the sidebar.`, "success");
  };
}

/** Confirms archiving a channel from the sidebar's ⋯ menu. */
export function ArchiveChannelModal({
  channel,
  onClose,
}: Readonly<{ channel: Channel; onClose: () => void }>) {
  const archive = useArchiveChannel();
  return (
    <Modal
      title="Archive channel"
      width="sm"
      onClose={onClose}
      footer={
        <>
          <SecondaryButton onClick={onClose}>Cancel</SecondaryButton>
          <button
            type="button"
            className="inline-flex items-center gap-2 rounded-lg bg-warning px-4 py-2 text-sm font-semibold text-on-accent hover:opacity-90"
            onClick={() => {
              onClose();
              archive(channel);
            }}
          >
            <ArchiveIcon aria-hidden="true" /> Archive
          </button>
        </>
      }
    >
      <p className="text-sm text-ink">
        Archive <strong>#{channel.name}</strong>? It becomes read-only for everyone and moves under
        Archived in the sidebar.
      </p>
      <p className="mt-2 text-xs text-ink-secondary">
        Nothing is deleted: its creator or an admin can restore it later.
      </p>
    </Modal>
  );
}

/**
 * A channel's name, topic and description. Its creator or an admin edits them
 * (`#general`'s name is fixed); everyone else sees them read-only.
 */
export function EditChannelModal({
  channel,
  onClose,
}: Readonly<{ channel: Channel; onClose: () => void }>) {
  const me = useChat((s) => s.me);
  const canEdit = !!me && canEditChannel(channel, me.userId, me.role);
  const canRename = !!me && canRenameChannel(channel, me.userId, me.role);
  const canSetStatus =
    !!me && !channel.archived && canSetProjectStatus(channel, me.userId, me.role);
  // Members who aren't its creator can still turn its Task Manager on.
  const canSetUp =
    !!me &&
    !channel.archived &&
    tasksApiConfigured() &&
    canSetUpProject(channel, me.userId, me.role);
  const [name, setName] = useState(channel.name);
  const [topic, setTopic] = useState(channel.topic ?? "");
  const [description, setDescription] = useState(channel.description ?? "");
  const [project, setProject] = useState<ProjectChoice>(() => projectChoiceOf(channel));
  const [status, setStatus] = useState<ProjectStatus>(() => projectStatusOf(channel));

  const fields: ChannelEdit = {};
  if (canRename && name.trim() !== channel.name) fields.name = name;
  if (topic.trim() !== (channel.topic ?? "")) fields.topic = topic;
  if (description.trim() !== (channel.description ?? "")) fields.description = description;
  Object.assign(fields, projectEdit(channel, project));
  if (status !== projectStatusOf(channel)) fields.projectStatus = status;
  const projectOk = projectChoiceValid(project);
  const parsed = ChannelUpdateActionSchema.safeParse({
    action: "channel",
    op: "update",
    channelId: channel.channelId,
    ...fields,
  });
  const changed = Object.keys(fields).length > 0;
  const nameError = canRename && !ChannelNameSchema.safeParse(name).success;

  function submit(e: FormEvent) {
    e.preventDefault();
    if (!parsed.success || !changed) return;
    // The status alone changes at once (the sidebar's dot); the rest waits for the server.
    const { projectStatus, ...rest } = fields;
    if (projectStatus) chat.setProjectStatus(channel.channelId, projectStatus);
    if (Object.keys(rest).length > 0) chat.updateChannel(channel.channelId, rest);
    onClose();
  }

  // Phase 32: the channel's creator too, not only admins.
  const canArchive = !!me && canArchiveChannel(channel, me.userId, me.role);
  const [confirmArchive, setConfirmArchive] = useState(false);
  const archive = useArchiveChannel();
  function toggleArchive() {
    onClose();
    if (channel.archived) chat.updateChannel(channel.channelId, { archived: false });
    else archive(channel);
  }

  if (!canEdit) {
    const setupEdit = canSetUp ? projectEdit(channel, project) : {};
    const canSaveSetup = !!setupEdit.board && projectOk;
    return (
      <Modal
        title={`#${channel.name}`}
        width={canSetUp ? "md" : "sm"}
        onClose={onClose}
        footer={
          canSetUp ? (
            <>
              <SecondaryButton onClick={onClose}>Close</SecondaryButton>
              <button
                type="button"
                className="btn-primary"
                disabled={!canSaveSetup}
                onClick={() => {
                  chat.updateChannel(channel.channelId, setupEdit);
                  onClose();
                }}
              >
                Turn on Task Manager
              </button>
            </>
          ) : undefined
        }
      >
        <dl className="space-y-3 text-sm">
          <div>
            <dt className="font-medium text-ink">Topic</dt>
            <dd className="text-ink-secondary">{channel.topic || "No topic yet."}</dd>
          </div>
          <div>
            <dt className="font-medium text-ink">Description</dt>
            <dd className="whitespace-pre-wrap break-words text-ink-secondary">
              {channel.description || "No description yet."}
            </dd>
          </div>
        </dl>
        <p className="mt-4 text-xs text-ink-secondary">
          Only the channel's creator or an admin can edit these.
        </p>
        {canSetStatus && (
          <div className="mt-4 space-y-1.5 border-t border-line pt-4">
            <label htmlFor="channel-project-status" className="text-sm font-medium text-ink">
              Project status
            </label>
            <div className="flex items-center gap-2">
              <ProjectStatusDot status={status} always />
              <select
                id="channel-project-status"
                className="input"
                value={status}
                onChange={(e) => {
                  const next = e.target.value as ProjectStatus;
                  setStatus(next);
                  chat.setProjectStatus(channel.channelId, next);
                }}
              >
                {PROJECT_STATUSES.map((s) => (
                  <option key={s} value={s}>
                    {PROJECT_STATUS_LABELS[s]}
                  </option>
                ))}
              </select>
            </div>
            <p className="text-xs text-ink-secondary">
              Any member of the channel can change it; everyone sees it at once.
            </p>
          </div>
        )}
        {canSetUp && (
          <div className="mt-4 border-t border-line pt-4">
            <ProjectSection value={project} onChange={setProject} channelName={channel.name} />
            <p className="mt-2 text-xs text-ink-secondary">
              Any member can turn on the channel's Task Manager; changing or removing its board
              stays with its creator or an admin.
            </p>
          </div>
        )}
      </Modal>
    );
  }

  return (
    <Modal
      title="Edit channel"
      width="md"
      onClose={onClose}
      footer={
        <>
          <SecondaryButton onClick={onClose}>Cancel</SecondaryButton>
          <button
            type="submit"
            form="edit-channel"
            className="btn-primary"
            disabled={!parsed.success || !changed || !projectOk}
          >
            Save
          </button>
        </>
      }
    >
      <form id="edit-channel" onSubmit={submit} className="space-y-4">
        {canArchive && (
          <div className="flex flex-wrap items-center gap-2 rounded-lg border border-line bg-surface-sidebar px-3 py-2 text-sm">
            <span className="min-w-0 flex-1 text-ink-secondary">
              {channel.archived
                ? "Archived: read-only, listed under Archived."
                : "Archiving makes it read-only and moves it out of the sidebar."}
            </span>
            {confirmArchive ? (
              <>
                <button
                  type="button"
                  onClick={toggleArchive}
                  className="rounded-lg bg-warning px-3 py-1.5 text-xs font-semibold text-on-accent"
                >
                  Yes, archive
                </button>
                <SecondaryButton onClick={() => setConfirmArchive(false)}>No</SecondaryButton>
              </>
            ) : (
              <button
                type="button"
                onClick={() => (channel.archived ? toggleArchive() : setConfirmArchive(true))}
                className="rounded-lg border border-line px-3 py-1.5 text-xs font-semibold text-ink hover:bg-surface-hover"
              >
                {channel.archived ? "Restore channel" : "Archive channel"}
              </button>
            )}
          </div>
        )}
        <div className="space-y-1.5">
          <label htmlFor="channel-name" className="text-sm font-medium text-ink">
            Name
          </label>
          <input
            id="channel-name"
            className="input"
            value={name}
            maxLength={MAX_CHANNEL_NAME_LENGTH}
            disabled={!canRename}
            aria-invalid={nameError}
            onChange={(e) => setName(e.target.value)}
          />
          <p className="text-xs text-ink-secondary">
            {canRename
              ? "Links and messages stay as they are when you rename it."
              : "#general keeps its name."}
          </p>
        </div>
        <div className="space-y-1.5">
          <label htmlFor="channel-topic" className="text-sm font-medium text-ink">
            Topic
          </label>
          <input
            id="channel-topic"
            className="input"
            value={topic}
            maxLength={MAX_CHANNEL_TOPIC_LENGTH}
            placeholder="What's happening here right now"
            onChange={(e) => setTopic(e.target.value)}
          />
          <p className="text-xs text-ink-secondary">Shown next to the name in the header.</p>
        </div>
        <div className="space-y-1.5">
          <label htmlFor="channel-description" className="text-sm font-medium text-ink">
            Description
          </label>
          <textarea
            id="channel-description"
            className="input min-h-[6rem] resize-y"
            value={description}
            maxLength={MAX_CHANNEL_DESCRIPTION_LENGTH}
            placeholder="What this channel is for"
            onChange={(e) => setDescription(e.target.value)}
          />
          <p className="text-right text-xs tabular-nums text-ink-secondary">
            {description.length}/{MAX_CHANNEL_DESCRIPTION_LENGTH}
          </p>
        </div>
        <div className="space-y-1.5">
          <label htmlFor="channel-project-status" className="text-sm font-medium text-ink">
            Project status
          </label>
          <div className="flex items-center gap-2">
            <ProjectStatusDot status={status} always />
            <select
              id="channel-project-status"
              className="input"
              value={status}
              onChange={(e) => setStatus(e.target.value as ProjectStatus)}
            >
              {PROJECT_STATUSES.map((s) => (
                <option key={s} value={s}>
                  {PROJECT_STATUS_LABELS[s]}
                </option>
              ))}
            </select>
          </div>
          <p className="text-xs text-ink-secondary">
            In the sidebar, Standby fades the channel and Completed adds a green dot.
          </p>
        </div>
        <ProjectSection value={project} onChange={setProject} channelName={name} />
        {channel.isProject && channel.linkedBoardId && !project.isProject && (
          <p className="text-xs text-ink-secondary">
            Turning the project off only removes the shortcut; the board and its tasks stay.
          </p>
        )}
      </form>
    </Modal>
  );
}
