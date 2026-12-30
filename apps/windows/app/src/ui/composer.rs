//! Where messages are written: text, files, voice, replies and edits. The same one under a
//! conversation and under a thread.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AppContext as _, ClipboardEntry, Context, Entity, EventEmitter, ExternalPaths,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, deferred, div, px,
};
use gpui_base::input::{
    Enter, Escape, IndentInline, InputEvent, MoveDown, MoveUp, Paste, Textarea, TextareaState,
};
use slack_core::credentials::is_credential;
use slack_core::files::Source;
use slack_core::links;
use slack_core::mentions;
use slack_core::model::{Channel, Role, UserProfile, dm_members, text_too_long};
use slack_core::paste::{is_formatted, to_markdown};
use slack_core::writing::{
    Command, SecretCommand, command_of, commands_for, looks_like_markdown, sales_path,
    secret_command, vault_draft,
};

use super::conversation::Side;
use super::emoji::{EmojiEvent, EmojiPicker};
use super::message::{markdown, size};
use super::modal::muted;
use super::{Cover, icon_button, tip};
use crate::assets::{Icon, icon};
use crate::chat::{Chat, ChatEvent, Outgoing, Upload, UploadState};
use crate::platform::audio::Recorder;
use crate::platform::clipboard;
use crate::settings::Settings;
use crate::theme::{self, color, tint};

/// Half an address isn't asked for: only once the writing stops for this long.
const LINK_PAUSE: Duration = Duration::from_millis(500);
const MAX_FILES: usize = 10;
/// A voice message sends itself at this length.
const MAX_VOICE: Duration = Duration::from_secs(5 * 60);

pub enum ComposerEvent {
    /// Something was sent: the end of the conversation should be on screen.
    Sent,
    /// To put a meeting in the calendar of whoever is here.
    Schedule,
    /// To share a password of the Vault here.
    Vault,
    /// To an app, by the web's address.
    Go(String),
}

struct Attached {
    upload: Entity<Upload>,
    _progress: Subscription,
}

/// The people suggested for the `@` being written.
struct Mentioning {
    /// Where the `@` is, in bytes.
    start: usize,
    people: Vec<UserProfile>,
    selected: usize,
}

struct Recording {
    recorder: Recorder,
    since: Instant,
    _ticks: Task<()>,
}

pub struct ComposerView {
    chat: Entity<Chat>,
    side: Side,
    input: Entity<TextareaState>,
    /// Whose draft it holds.
    channel_id: Option<String>,
    files: Vec<Attached>,
    reply_to: Option<String>,
    /// The message being changed, by its sort key.
    editing: Option<String>,
    /// Chosen by hand.
    secret: bool,
    /// It looks like a password, and it isn't.
    as_text: bool,
    looks_secret: bool,
    too_long: bool,
    recording: Option<Recording>,
    picker: Option<(Entity<EmojiPicker>, Subscription)>,
    mentioning: Option<Mentioning>,
    /// The `/commands` that fit what is written, and the one chosen.
    commands: Vec<Command>,
    command: usize,
    /// It is Markdown: how it will look can be seen before.
    formatted: bool,
    previewing: bool,
    /// The `@` whose suggestions were closed with Esc.
    unwanted: Option<usize>,
    /// The link being written, and whether the writing has paused: only then its page is asked
    /// for, and shown.
    link: Option<(String, bool)>,
    /// The one whose page was closed.
    unwanted_link: Option<String>,
    _pause: Task<()>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<ComposerEvent> for ComposerView {}

/// Puts a text to go on writing it: the cursor at its end, and not at its beginning.
fn put(
    input: &mut TextareaState,
    text: String,
    window: &mut Window,
    cx: &mut Context<TextareaState>,
) {
    let end = text.len();
    input.set_value(text, window, cx);
    input.set_selected_range(end..end, cx);
}

impl ComposerView {
    pub fn new(
        chat: Entity<Chat>,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .submit_on_enter(true)
        });
        let _subscriptions = [
            cx.subscribe_in(&chat, window, move |this, _, event, window, cx| {
                match (event, side) {
                    (ChatEvent::Opened, Side::Channel)
                    | (ChatEvent::ThreadOpened, Side::Thread) => this.opened(window, cx),
                    // The page of a link arrived.
                    (ChatEvent::Extras, _) if this.link.is_some() => cx.notify(),
                    _ => {}
                }
            }),
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                InputEvent::Change => this.changed(cx),
                _ => {}
            }),
        ];
        let mut this = Self {
            chat,
            side,
            input,
            channel_id: None,
            files: Vec::new(),
            reply_to: None,
            editing: None,
            secret: false,
            as_text: false,
            looks_secret: false,
            too_long: false,
            recording: None,
            picker: None,
            mentioning: None,
            commands: Vec::new(),
            command: 0,
            formatted: false,
            previewing: false,
            unwanted: None,
            link: None,
            unwanted_link: None,
            _pause: Task::ready(()),
            _subscriptions,
        };
        this.opened(window, cx);
        this
    }

    fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (channel_id, draft, placeholder) = {
            let store = &self.chat.read(cx).store;
            let channel_id = store.active().map(str::to_owned);
            let draft = channel_id.as_deref().and_then(|id| store.draft(id));
            let label = channel_id.as_deref().map(|id| match store.is_dm(id) {
                true => store.label_of(id),
                false => format!("#{}", store.label_of(id)),
            });
            match self.side {
                Side::Channel => (
                    channel_id.clone(),
                    draft.unwrap_or_default().to_owned(),
                    match channel_id.as_deref().and_then(|id| store.channel(id)) {
                        Some(Channel {
                            whatsapp: Some(them),
                            ..
                        }) => format!("Reply on WhatsApp to {}", them.called()),
                        _ => format!("Message {}", label.unwrap_or_default()),
                    },
                ),
                Side::Thread => (channel_id.clone(), String::new(), "Reply…".to_owned()),
            }
        };
        self.reset();
        self.files.clear();
        self.recording = None;
        self.channel_id = channel_id;
        self.input.update(cx, |input, cx| {
            put(input, draft, window, cx);
            input.set_placeholder(placeholder, window, cx);
        });
        self.changed(cx);
        // Not from an app that covers the conversation, nor for a thread that closes.
        let chat = self.chat.read(cx);
        let seen = match self.side {
            Side::Channel => true,
            Side::Thread => chat.store.thread().is_some(),
        };
        if seen && chat.desk().is_none() {
            self.focus(window, cx);
        }
    }

    fn reset(&mut self) {
        self.reply_to = None;
        self.editing = None;
        self.secret = false;
        self.as_text = false;
        self.picker = None;
        self.mentioning = None;
        self.unwanted = None;
    }

    // --- @someone --------------------------------------------------------------------------

    fn look_for_mention(&mut self, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let (text, caret) = (input.value(), input.cursor());
        let found = mentions::query_at(&text, caret).map(|(start, query)| {
            let chat = self.chat.read(cx);
            let me = &chat.store.me().user_id;
            let members = self.channel_id.as_deref().map(|id| chat.store.members(id));
            let mut people = members.unwrap_or_default();
            people.retain(|person| person.user_id != *me);
            (start, mentions::candidates(people, query))
        });
        if found.as_ref().map(|(start, _)| *start) != self.unwanted {
            self.unwanted = None;
        }
        let had = self.mentioning.is_some();
        self.mentioning = found
            .filter(|(start, people)| !people.is_empty() && self.unwanted != Some(*start))
            .map(|(start, people)| Mentioning {
                start,
                people,
                selected: 0,
            });
        if had || self.mentioning.is_some() {
            cx.notify();
        }
    }

    fn step(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (count, selected) = match &mut self.mentioning {
            Some(mentioning) => (mentioning.people.len(), &mut mentioning.selected),
            None => (self.commands.len(), &mut self.command),
        };
        if count == 0 {
            return !down && self.edit_last(window, cx);
        }
        let by = if down { 1 } else { count - 1 };
        *selected = (*selected + by) % count;
        cx.notify();
        true
    }

    /// ↑ with nothing written: the last thing one said, to change it.
    fn edit_last(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let empty = self.input.read(cx).value().is_empty() && self.editing.is_none();
        let store = &self.chat.read(cx).store;
        let last = store
            .my_last()
            .filter(|_| empty && self.side == Side::Channel);
        let Some(sk) = last.map(|message| message.sk.clone()) else {
            return false;
        };
        self.edit(sk, window, cx);
        true
    }

    /// Enter or Tab with a list open.
    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.mention(None, window, cx) || self.complete(self.command, window, cx)
    }

    /// Writes the command, for what goes after it.
    fn complete(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(command) = self.commands.get(ix).copied() else {
            return false;
        };
        let text = match command {
            Command::Clear => String::new(),
            command => format!("/{} ", command.name()),
        };
        self.write(text, window, cx);
        self.focus(window, cx);
        true
    }

    fn write(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| put(input, text, window, cx));
        self.changed(cx);
        cx.notify();
    }

    fn mention(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(mentioning) = self.mentioning.take() else {
            return false;
        };
        let ix = ix.unwrap_or(mentioning.selected);
        if let Some(person) = mentioning.people.get(ix) {
            let name = person.display_name.clone();
            self.input.update(cx, |input, cx| {
                let (text, caret) = (input.value().to_string(), input.cursor());
                let (text, caret) = mentions::insert(&text, mentioning.start, caret, &name);
                input.set_value(text, window, cx);
                input.set_selected_range(caret..caret, cx);
            });
            self.changed(cx);
        }
        self.focus(window, cx);
        cx.notify();
        true
    }

    /// What opens over the box: people, or commands.
    fn suggestions(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let Some(mentioning) = self.mentioning.as_ref() else {
            return self.offered(cx);
        };
        let rows = mentioning.people.iter().enumerate().map(|(ix, person)| {
            let row = div()
                .id(("mention", ix))
                .h(px(36.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .child(super::avatar(&person.display_name, false, 24.))
                .child(
                    div()
                        .flex_none()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(person.display_name.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(color(theme::MUTED))
                        .child(person.email.clone()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.mention(Some(ix), window, cx);
                }));
            match ix == mentioning.selected {
                true => row.bg(color(theme::HOVER)),
                false => row.hover(|s| s.bg(color(theme::HOVER))),
            }
        });
        Some(above(380.).children(rows).into_any_element())
            .map(|list| deferred(list).with_priority(1).into_any_element())
    }

    fn offered(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let rows = self.commands.iter().enumerate().map(|(ix, command)| {
            let row = div()
                .id(("command", ix))
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(format!("/{}", command.name())),
                        )
                        .child(muted(command.usage())),
                )
                .child(muted(command.about()).truncate().text_size(px(12.)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.complete(ix, window, cx);
                }));
            match ix == self.command {
                true => row.bg(color(theme::HOVER)),
                false => row.hover(|s| s.bg(color(theme::HOVER))),
            }
        });
        let list = above(440.).children(rows);
        (!self.commands.is_empty()).then(|| deferred(list).with_priority(1).into_any_element())
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn reply(&mut self, sk: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.reply_to = Some(sk);
        self.focus(window, cx);
        cx.notify();
    }

    pub fn edit(&mut self, sk: String, window: &mut Window, cx: &mut Context<Self>) {
        let store = &self.chat.read(cx).store;
        let Some(text) = store.message(&sk).map(|m| m.text.clone()) else {
            return;
        };
        self.reset();
        self.editing = Some(sk);
        self.input
            .update(cx, |input, cx| put(input, text, window, cx));
        self.focus(window, cx);
        cx.notify();
    }

    /// Esc: leaves the edit or the reply first, then the emoji.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(mentioning) = self.mentioning.take() {
            self.unwanted = Some(mentioning.start);
        } else if !self.commands.is_empty() {
            self.write(String::new(), window, cx);
        } else if self.picker.take().is_some() {
        } else if self.editing.take().is_some() {
            // Back to what was being written before.
            let store = &self.chat.read(cx).store;
            let draft = self.channel_id.as_deref().and_then(|id| store.draft(id));
            let draft = draft.filter(|_| self.side == Side::Channel);
            self.write(draft.unwrap_or_default().to_owned(), window, cx);
        } else if self.reply_to.take().is_some() {
        } else if self.secret {
            self.secret = false;
        } else {
            return false;
        }
        self.focus(window, cx);
        cx.notify();
        true
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.look_for_mention(cx);
        let text = self.input.read(cx).value();
        let too_long = text_too_long(&text);
        let new = self.editing.is_none();
        let looks_secret = new && !text.starts_with('/') && is_credential(&text);
        let commands = match new && !self.secret {
            true => commands_for(&text),
            false => Vec::new(),
        };
        // A password being given to the Vault is not for the preview either.
        let given = matches!(command_of(&text), Some((Command::Secret, _)));
        let formatted = !given && !looks_secret && !self.secret && looks_like_markdown(&text);
        let plain = !given && !looks_secret && !self.secret;
        self.look_for_link(plain.then(|| links::first_link(&text)).flatten(), cx);
        if commands != self.commands {
            self.commands = commands;
            self.command = 0;
            cx.notify();
        }
        if (too_long, looks_secret, formatted) != (self.too_long, self.looks_secret, self.formatted)
            || (given || self.previewing)
        {
            self.too_long = too_long;
            self.looks_secret = looks_secret;
            self.as_text &= looks_secret;
            self.formatted = formatted;
            self.previewing &= formatted;
            cx.notify();
        }
        if self.editing.is_some() {
            return;
        }
        let (side, channel_id) = (self.side, self.channel_id.clone());
        self.chat.update(cx, |chat, cx| {
            if side == Side::Channel
                && let Some(channel_id) = &channel_id
                && chat.store.draft(channel_id).unwrap_or_default() != text.as_ref()
            {
                // A password half written has no business on the disk.
                let kept = match looks_secret || given {
                    true => String::new(),
                    false => text.to_string(),
                };
                chat.set_draft(channel_id, kept, cx);
                if !text.is_empty() {
                    chat.typed();
                }
            }
        });
    }

    fn look_for_link(&mut self, link: Option<String>, cx: &mut Context<Self>) {
        let link = link.filter(|link| link.starts_with("https://"));
        if link.as_ref() == self.link.as_ref().map(|(link, _)| link) {
            return;
        }
        if self.link.as_ref().is_some_and(|(_, shown)| *shown) {
            cx.notify();
        }
        self.link = link.map(|link| (link, false));
        self._pause = match self.link {
            None => Task::ready(()),
            Some(_) => cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LINK_PAUSE).await;
                let _ = this.update(cx, |this, cx| {
                    let Some((link, settled)) = &mut this.link else {
                        return;
                    };
                    *settled = true;
                    let link = link.clone();
                    this.chat.update(cx, |chat, cx| chat.load_preview(link, cx));
                    cx.notify();
                });
            }),
        };
    }

    /// What the link being written will show once it is sent.
    fn link_note(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (link, settled) = self.link.as_ref()?;
        if !settled || self.secret || self.unwanted_link.as_ref() == Some(link) {
            return None;
        }
        let page = self.chat.read(cx).preview(link);
        let video = links::video_of(link).is_some();
        let title = page.map(|page| page.title.clone());
        let about = page.and_then(|page| page.description.clone());
        let (title, about, site) = match (video, page) {
            (true, _) => (
                title.unwrap_or_else(|| "YouTube video".into()),
                Some(about.unwrap_or_else(|| "Plays right here once it's sent".into())),
                "YouTube".to_owned(),
            ),
            (false, Some(page)) => (page.title.clone(), about, page.site.clone()),
            (false, None) => return None,
        };
        let closed = link.clone();
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(color(theme::BORDER))
                .child(icon(if video { Icon::Play } else { Icon::Link }, 15.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .children(about.map(|text| muted(text).text_size(px(12.)).truncate()))
                        .child(muted(site).text_size(px(12.)).truncate()),
                )
                .child(
                    icon_button("hide-link", Icon::Close, 15.)
                        .tooltip(tip("Hide the preview".into()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.unwanted_link = Some(closed.clone());
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        if let Some(sk) = self.editing.clone() {
            if !text.trim().is_empty() && !self.too_long {
                self.chat.update(cx, |chat, cx| chat.edit(&sk, &text, cx));
                self.cancel(window, cx);
            }
            return;
        }
        let command = command_of(&text).filter(|_| !self.secret);
        if let Some((command, rest)) = command {
            return self.obey(command, rest, window, cx);
        }
        if self.takes_secrets() && self.guards(cx).is_some() {
            return self.send(text, true, window, cx);
        }
        if !self.takes_secrets() && self.looks_secret && !self.as_text {
            // The server keeps no secrets in threads or next to files: ask, don't send it bare.
            return cx.notify();
        }
        self.send(text, false, window, cx);
    }

    fn obey(&mut self, command: Command, rest: &str, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::Clear => self.write(String::new(), window, cx),
            Command::Shrug => {
                let text = format!("{} ¯\\_(ツ)_/¯", rest.trim());
                self.send(text.trim().to_owned(), false, window, cx);
            }
            Command::Ventas => {
                let path = sales_path(rest);
                self.write(String::new(), window, cx);
                cx.emit(ComposerEvent::Go(path));
            }
            Command::Secret => match secret_command(rest) {
                SecretCommand::Mode => {
                    self.secret = self.side == Side::Channel;
                    self.write(String::new(), window, cx);
                }
                SecretCommand::Incomplete => self.say(
                    "Type /secret, a title, then the password: /secret AWS-prod p4ssw0rd",
                    cx,
                ),
                SecretCommand::Vault(_) if self.side == Side::Thread => {
                    self.say("Share secrets in the channel, not in a thread", cx)
                }
                SecretCommand::Vault(draft) => {
                    self.write(String::new(), window, cx);
                    self.chat
                        .update(cx, |chat, cx| chat.share_secret(draft, true, cx));
                }
            },
        }
    }

    fn say(&self, text: &str, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.chat
            .update(cx, |_, cx| cx.emit(ChatEvent::Toast(text)));
    }

    /// The team's: people from outside have neither the calendar nor the Vault.
    fn for_the_team(&self, cx: &Context<Self>) -> bool {
        let guest = self.chat.read(cx).store.me().role == Role::Guest;
        self.side == Side::Channel && !guest
    }

    fn send(&mut self, text: String, secret: bool, window: &mut Window, cx: &mut Context<Self>) {
        // A secret is gone in 24 hours: its password is kept in the Vault of who is here.
        let kept = secret.then(|| {
            let store = &self.chat.read(cx).store;
            let id = self.channel_id.clone().filter(|id| store.has_vault(id))?;
            let place = match dm_members(&id) {
                Some(_) => "Shared in a direct message".to_owned(),
                None => format!("Shared in #{}", store.label_of(&id)),
            };
            vault_draft(&text, &place)
        });
        let message = Outgoing {
            text,
            uploads: self.files.iter().map(|f| f.upload.clone()).collect(),
            secret,
            reply_to: self.reply_to.clone(),
            in_thread: self.side == Side::Thread,
        };
        if !self.chat.update(cx, |chat, cx| chat.submit(message, cx)) {
            return;
        }
        if let Some(draft) = kept.flatten() {
            self.chat
                .update(cx, |chat, cx| chat.share_secret(draft, false, cx));
        }
        self.files.clear();
        self.reset();
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.changed(cx);
        cx.emit(ComposerEvent::Sent);
        cx.notify();
    }

    // --- Files ---------------------------------------------------------------------------

    pub fn attach(&mut self, sources: Vec<Source>, cx: &mut Context<Self>) {
        for source in sources {
            if self.files.len() >= MAX_FILES {
                let text = format!("Up to {MAX_FILES} files per message.");
                self.chat
                    .update(cx, |_, cx| cx.emit(ChatEvent::Toast(text)));
                break;
            }
            let upload = self
                .chat
                .update(cx, |chat, cx| chat.upload(source, None, cx));
            match upload {
                Ok(upload) => {
                    let _progress = cx.observe(&upload, |_, _, cx| cx.notify());
                    self.files.push(Attached { upload, _progress });
                }
                Err(err) => self.chat.update(cx, |_, cx| cx.emit(ChatEvent::Toast(err))),
            }
        }
        cx.notify();
    }

    fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                let _ = this.update(cx, |this, cx| {
                    this.attach(paths.into_iter().map(Source::Path).collect(), cx)
                });
            }
        })
        .detach();
    }

    #[cfg(windows)]
    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let formatted = (!self.secret).then(clipboard::html).flatten();
        self.paste_formatted(formatted, window, cx) || self.paste_files(cx)
    }

    /// What was copied is read apart: the window doesn't wait for it.
    #[cfg(target_os = "linux")]
    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.secret {
            return self.paste_files(cx);
        }
        let copied = cx
            .background_executor()
            .spawn(async { clipboard::copied() });
        cx.spawn_in(window, async move |this, cx| {
            let copied = copied.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !copied.files.is_empty() {
                    let files = copied.files.into_iter().map(Source::Path);
                    return this.attach(files.collect(), cx);
                }
                if this.paste_formatted(copied.html, window, cx) || this.paste_files(cx) {
                    return;
                }
                let text = cx.read_from_clipboard().and_then(|item| item.text());
                if let Some(text) = text.filter(|text| !text.is_empty()) {
                    this.input
                        .update(cx, |input, cx| input.insert(text, window, cx));
                    this.changed(cx);
                }
            });
        })
        .detach();
        true
    }

    /// Formatted text keeps its bold and its lists, as the Markdown a message shows.
    fn paste_formatted(
        &mut self,
        html: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let html = html.filter(|html| is_formatted(html));
        let text = html.map_or_else(String::new, |html| to_markdown(&html));
        if text.is_empty() {
            return false;
        }
        self.input
            .update(cx, |input, cx| input.insert(text, window, cx));
        self.changed(cx);
        true
    }

    /// A picture or files on the clipboard are attached; text is the box's own business.
    fn paste_files(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        let has_text = item
            .entries()
            .iter()
            .any(|entry| matches!(entry, ClipboardEntry::String(_)));
        let mut sources = Vec::new();
        for entry in item.entries() {
            match entry {
                ClipboardEntry::ExternalPaths(paths) => {
                    sources.extend(paths.paths().iter().cloned().map(Source::Path));
                }
                // Text copied from Office brings a picture of itself: the text is meant.
                ClipboardEntry::Image(image) if !has_text => {
                    let content_type = image.format().mime_type().to_owned();
                    let kind = content_type.rsplit('/').next().unwrap_or("png").to_owned();
                    sources.push(Source::Bytes {
                        name: format!("image.{kind}"),
                        content_type,
                        bytes: image.bytes().to_vec(),
                    });
                }
                _ => {}
            }
        }
        let any = !sources.is_empty();
        if any {
            self.attach(sources, cx);
        }
        any
    }

    // --- Voice ---------------------------------------------------------------------------

    fn record(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match Recorder::start() {
            Ok(recorder) => {
                // Once a second, and only while recording.
                let _ticks = cx.spawn_in(window, async move |this, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        let more = this.update_in(cx, |this, window, cx| {
                            let long = this
                                .recording
                                .as_ref()
                                .is_some_and(|r| r.since.elapsed() >= MAX_VOICE);
                            if long {
                                this.finish_recording(true, window, cx);
                            }
                            cx.notify();
                            this.recording.is_some()
                        });
                        if !matches!(more, Ok(true)) {
                            break;
                        }
                    }
                });
                self.recording = Some(Recording {
                    recorder,
                    since: Instant::now(),
                    _ticks,
                });
                cx.notify();
            }
            Err(err) => {
                log::warn!("couldn't record: {err:#}");
                let text = if cfg!(windows) {
                    "Couldn't use the microphone. Check it in Windows' privacy settings."
                } else {
                    "Couldn't use the microphone. Check it in Settings > Sound."
                };
                self.chat
                    .update(cx, |_, cx| cx.emit(ChatEvent::Toast(text.into())));
            }
        }
    }

    fn finish_recording(&mut self, send: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(recording) = self.recording.take() else {
            return;
        };
        cx.notify();
        if !send {
            recording.recorder.cancel();
            return;
        }
        let clip = recording.recorder.stop().and_then(|(path, length)| {
            let bytes = std::fs::read(&path);
            let _ = std::fs::remove_file(&path);
            Ok((bytes?, length))
        });
        let sent = clip
            .map_err(|err| format!("{err:#}"))
            .and_then(|(bytes, length)| {
                let source = Source::Bytes {
                    name: super::when::voice_name(),
                    content_type: "audio/mp4".into(),
                    bytes,
                };
                self.chat
                    .update(cx, |chat, cx| chat.upload(source, Some(length), cx))
            });
        match sent {
            Ok(upload) => {
                let _progress = cx.observe(&upload, |_, _, cx| cx.notify());
                self.files.push(Attached { upload, _progress });
                let text = self.input.read(cx).value().to_string();
                self.send(text, false, window, cx);
            }
            Err(err) => {
                log::warn!("the recording was lost: {err}");
                self.chat.update(cx, |_, cx| {
                    cx.emit(ChatEvent::Toast("The recording couldn't be sent.".into()))
                });
            }
        }
    }

    // --- Emoji ---------------------------------------------------------------------------

    fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.take().is_some() {
            return cx.notify();
        }
        let recent = cx.global::<Settings>().recent_emoji.clone();
        let picker = cx.new(|cx| EmojiPicker::new(recent, window, cx));
        let events = cx.subscribe_in(&picker, window, |this, _, event, window, cx| {
            if let EmojiEvent::Pick(emoji) = event {
                Settings::used_emoji(cx, emoji);
                let emoji = emoji.clone();
                this.input
                    .update(cx, |input, cx| input.insert(emoji, window, cx));
            }
            this.picker = None;
            this.focus(window, cx);
            cx.notify();
        });
        self.picker = Some((picker, events));
        cx.notify();
    }

    // --- Drawing -------------------------------------------------------------------------

    fn banner(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let store = &self.chat.read(cx).store;
        let glyph = match self.editing {
            Some(_) => Icon::Pencil,
            None => Icon::Reply,
        };
        let text = if self.editing.is_some() {
            "Editing. Enter saves, Esc cancels.".to_owned()
        } else {
            let message = store.message(self.reply_to.as_deref()?)?;
            let preview: String = message.text.chars().take(80).collect();
            format!(
                "Replying to {}: {}",
                store.author_of(message),
                if message.is_secret {
                    "🔒 Secret"
                } else {
                    &preview
                }
            )
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(color(theme::BORDER))
                .text_color(color(theme::MUTED))
                .child(icon(glyph, 15.).text_color(color(theme::ACCENT)))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(
                    icon_button("cancel", Icon::Close, 15.)
                        .tooltip(tip("Cancel (Esc)".into()))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.cancel(window, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    /// Secrets are text of a conversation: not in a thread, and with no files.
    fn takes_secrets(&self) -> bool {
        self.side == Side::Channel && self.files.is_empty()
    }

    fn guards(&self, _: &Context<Self>) -> Option<&'static str> {
        if self.editing.is_some() {
            return None;
        }
        let looks = self.looks_secret && !self.as_text;
        match (self.takes_secrets(), self.secret, looks) {
            (true, true, _) => Some("Secret: hidden until revealed, and deleted in 24 hours."),
            (true, _, true) => Some("Looks like a password: it will be sent as a secret."),
            (false, _, true) => Some("Looks like a password. It can't be hidden here."),
            _ => None,
        }
    }

    fn secret_note(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (text, action) = (self.guards(cx)?, "Send as text");
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(color(theme::BORDER))
                .bg(tint(theme::WARNING, 0.1))
                .text_color(color(theme::MUTED))
                .child(icon(Icon::Lock, 15.).text_color(color(theme::WARNING)))
                .child(div().flex_1().min_w_0().child(text))
                .child(
                    link("as-text", action).on_click(cx.listener(|this, _, _, cx| {
                        this.secret = false;
                        this.as_text = true;
                        cx.notify();
                    })),
                )
                .into_any_element(),
        )
    }

    /// A README, a list or an AI's answer: it will look formatted, and how.
    fn format_note(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.formatted {
            return None;
        }
        let shown = self.previewing.then(|| {
            div()
                .id("preview")
                .max_h(px(260.))
                .overflow_y_scroll()
                .px_4()
                .py_2()
                .border_t_1()
                .border_color(color(theme::BORDER))
                .child(markdown("composer-preview", &self.input.read(cx).value()))
        });
        let label = match self.previewing {
            true => "Hide preview",
            false => "Preview",
        };
        Some(
            div()
                .border_b_1()
                .border_color(color(theme::BORDER))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .text_size(px(12.))
                        .text_color(color(theme::MUTED))
                        .child(icon(Icon::Markdown, 14.))
                        .child(div().flex_1().min_w_0().truncate().child(
                            "Markdown detected: it will be sent formatted (headings, lists, \
                                 tables…).",
                        ))
                        .child(
                            link("see-it", label).on_click(cx.listener(|this, _, _, cx| {
                                this.previewing = !this.previewing;
                                cx.notify();
                            })),
                        ),
                )
                .children(shown)
                .into_any_element(),
        )
    }

    fn chips(&self, cx: &Context<Self>) -> Option<AnyElement> {
        (!self.files.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .p_2()
                .border_b_1()
                .border_color(color(theme::BORDER))
                .children(self.files.iter().enumerate().map(|(ix, file)| {
                    let upload = file.upload.read(cx);
                    let state = match &upload.state {
                        UploadState::Going(done) => format!("{:.0} %", done * 100.),
                        UploadState::Done(_) => size(upload.meta.size),
                        UploadState::Failed(err) => err.clone(),
                    };
                    let failed = upload.failed();
                    div()
                        .flex()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .max_w(px(320.))
                        .rounded_md()
                        .border_1()
                        .border_color(color(theme::BORDER))
                        .text_sm()
                        .child(div().min_w_0().truncate().child(upload.meta.name.clone()))
                        .child(
                            div()
                                .flex_none()
                                .text_color(color(if failed {
                                    theme::DANGER
                                } else {
                                    theme::MUTED
                                }))
                                .child(state),
                        )
                        .child(
                            div()
                                .id(("remove", ix))
                                .flex_none()
                                .cursor_pointer()
                                .text_color(color(theme::MUTED))
                                .child("✕")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if ix < this.files.len() {
                                        this.files.remove(ix);
                                    }
                                    cx.notify();
                                })),
                        )
                }))
                .into_any_element()
        })
    }

    /// What goes after the text, or the recording under way.
    fn ending(&self, cx: &Context<Self>) -> AnyElement {
        if let Some(recording) = &self.recording {
            let seconds = recording.since.elapsed().as_secs();
            return div()
                .h(px(36.))
                .pr_2()
                .flex()
                .items_center()
                .gap_3()
                .text_sm()
                .child(div().size(px(8.)).rounded_full().bg(color(theme::DANGER)))
                .child(format!("{}:{:02}", seconds / 60, seconds % 60))
                .child(link("discard", "Cancel").on_click(
                    cx.listener(|this, _, window, cx| this.finish_recording(false, window, cx)),
                ))
                .child(link("send-voice", "Send").on_click(
                    cx.listener(|this, _, window, cx| this.finish_recording(true, window, cx)),
                ))
                .into_any_element();
        }
        let ready = !self.input.read(cx).value().trim().is_empty() || !self.files.is_empty();
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                icon_button("voice", Icon::Mic, 17.)
                    .size(px(36.))
                    .tooltip(tip("Voice message".into()))
                    .on_click(cx.listener(|this, _, window, cx| this.record(window, cx))),
            )
            .child(
                div()
                    .id("send")
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(color(theme::PRIMARY))
                    .opacity(if ready { 1. } else { 0.5 })
                    .tooltip(tip("Send (Enter)".into()))
                    .child(icon(Icon::Send, 16.).text_color(color(theme::ON_ACCENT)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let text = this.input.read(cx).value().to_string();
                        this.send(text, false, window, cx);
                        this.focus(window, cx);
                    })),
            )
            .into_any_element()
    }

    /// What goes before the text.
    fn beginning(&self, cx: &Context<Self>) -> AnyElement {
        let button = |id: &'static str, glyph: Icon, says: &'static str| {
            icon_button(id, glyph, 17.)
                .size(px(36.))
                .tooltip(tip(says.into()))
        };
        let secret = button("secret", Icon::Lock, "Send as a secret");
        // A thread has no secrets.
        let secret = (self.side == Side::Channel).then(|| {
            match self.secret {
                true => secret.bg(tint(theme::WARNING, 0.2)),
                false => secret,
            }
            .on_click(cx.listener(|this, _, window, cx| {
                this.secret = !this.secret;
                this.focus(window, cx);
                cx.notify();
            }))
        });
        let team = self.for_the_team(cx).then(|| {
            [
                button(
                    "vault",
                    Icon::Key,
                    "Compartir una credencial del Vault aquí",
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::Vault))),
                button("schedule", Icon::Calendar, "Schedule a meeting")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::Schedule))),
            ]
        });
        div()
            .flex()
            .items_center()
            .children(secret)
            .children(team.into_iter().flatten())
            .child(
                button("attach", Icon::Paperclip, "Attach files")
                    .on_click(cx.listener(|this, _, window, cx| this.choose_files(window, cx))),
            )
            .child(
                button("emoji", Icon::Smile, "Emoji")
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_picker(window, cx))),
            )
            .into_any_element()
    }
}

/// A list over the box.
fn above(width: f32) -> gpui::Div {
    div()
        .absolute()
        .bottom_full()
        .left(px(16.))
        .w(px(width))
        .p_1()
        .occlude()
        .rounded_lg()
        .border_1()
        .border_color(color(theme::BORDER))
        .bg(color(theme::RAISED))
        .shadow_lg()
}

fn link(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .text_color(color(theme::ACCENT))
        .child(label)
}

impl Render for ComposerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input = self.input.clone();
        let edge = if self.too_long {
            theme::DANGER
        } else {
            theme::BORDER
        };
        div()
            .relative()
            .flex_none()
            .px_4()
            .pb_2()
            .pt_2()
            .border_t_1()
            .border_color(color(theme::BORDER))
            .flex()
            .flex_col()
            .gap_1()
            .capture_action(cx.listener(|this, _: &Paste, window, cx| {
                if this.paste(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.cancel(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if this.step(false, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if this.step(true, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                if this.choose(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                if this.choose(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .children(self.suggestions(cx))
            .child(Cover::while_drawn(
                match self.side {
                    Side::Channel => "composer",
                    Side::Thread => "thread-composer",
                },
                self.picker.is_some() || self.mentioning.is_some() || !self.commands.is_empty(),
            ))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.attach(
                    paths.paths().iter().cloned().map(Source::Path).collect(),
                    cx,
                );
            }))
            .children(self.picker.as_ref().map(|(picker, _)| {
                deferred(
                    div()
                        .absolute()
                        .bottom_full()
                        .left(px(16.))
                        .child(picker.clone()),
                )
                .with_priority(1)
            }))
            .child(
                div()
                    .rounded(px(12.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(color(edge))
                    .bg(tint(theme::RAISED, 0.6))
                    .children(self.banner(cx))
                    .children(self.secret_note(cx))
                    .children(self.format_note(cx))
                    .children(self.link_note(cx))
                    .children(self.chips(cx))
                    .child(
                        div()
                            .id("composer")
                            .flex()
                            .items_end()
                            .gap_1()
                            .p(px(6.))
                            .on_click(move |_, window, cx| {
                                input.update(cx, |state, cx| state.focus(window, cx));
                            })
                            .child(self.beginning(cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .py(px(7.))
                                    .child(Textarea::new(&self.input)),
                            )
                            .child(self.ending(cx)),
                    ),
            )
            .children((self.side == Side::Channel && !self.too_long).then(|| {
                let key =
                    |text: &'static str| div().font_weight(gpui::FontWeight::BOLD).child(text);
                div()
                    .px_1()
                    .flex()
                    .gap_1()
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .text_color(color(theme::MUTED))
                    .child(key("Enter"))
                    .child("to send ·")
                    .child(key("Shift + Enter"))
                    .child("for a new line · **bold** _italic_ `code`")
            }))
            .children(self.too_long.then(|| {
                div()
                    .text_sm()
                    .text_color(color(theme::DANGER))
                    .child("This message is too long to send.")
            }))
    }
}
