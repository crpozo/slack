//! The open session: the state, the connection and what ties them to the
//! window. Views listen to [`ChatEvent`] and draw only what each one names.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::channel::mpsc::{self, UnboundedReceiver};
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Subscription, Task};
use serde_json::Value;
use slack_core::Background;
use slack_core::api::{
    Api, ApiError, Invited, LinkPreview, Page, SearchResponse, SharedFile, SharedLink,
};
use slack_core::apps::notes;
use slack_core::apps::tasks::Board;
use slack_core::files::{self, Meta, Source};
use slack_core::model::{
    Attachment, ChannelChange, ClientAction, GENERAL_CHANNEL_ID, ListOp, Message, ProjectBoard,
    ServerEvent,
};
use slack_core::net::{Connection, Status, Update};
use slack_core::notify::{Alert, alert_for, alert_for_app};
use slack_core::presign::Presigner;
use slack_core::session::{TokenSource, cache};
use slack_core::store::{Changed, Draft, Store};
use slack_core::writing::VaultDraft;

use crate::platform::audio::{AudioEvent, Player};
use crate::ui::attachments::AudioState;

/// How long a message may wait for the server before it shows as failed.
const SEND_TIMEOUT: Duration = Duration::from_secs(15);
/// Changes are written together: at most this long after the first one.
const SAVE_DELAY: Duration = Duration::from_secs(30);
const TYPING_EVERY: Duration = Duration::from_secs(3);
/// How far back a search result is looked for: 40 pages are 2,000 messages.
const JUMP_PAGES: u32 = 40;
const RATES: [f64; 3] = [1., 1.5, 2.];
/// Of link previews: only their texts are kept here.
const MAX_PREVIEWS: usize = 300;

#[derive(Clone, Debug)]
pub enum ChatEvent {
    Sidebar,
    Conversation,
    Thread,
    Typing,
    /// Another conversation is open.
    Opened,
    /// A thread was opened or closed.
    ThreadOpened,
    /// Scroll to this message, by its sort key.
    Jump(String),
    Status,
    Unread(u32),
    /// Something happened where the person isn't looking.
    Alert(Alert),
    /// What the bell keeps changed.
    Bell,
    /// A conversation was asked for, even the one that was already open.
    Chosen,
    /// An event of the apps: its type, and all of it.
    App(String, Rc<Value>),
    /// The connection is open again.
    Back,
    /// The conversation of this alert is being read.
    Seen(String),
    Toast(String),
    /// A file is in Downloads.
    Saved(PathBuf),
    /// The voice message playing: its position or state.
    Audio,
    /// A link's page is known now, or a voice message's words.
    Extras,
    /// The channel this app asked for exists, or why it doesn't.
    ChannelMade(Result<String, String>),
    /// What the server says of calls, as it came.
    Call(String),
    /// Everything else, as it came, while there is a call window.
    Frame(String),
    SessionExpired,
    SignOut,
}

// --- Files on their way up ---------------------------------------------------------------

pub enum UploadState {
    Going(f32),
    Done(Attachment),
    Failed(String),
}

/// One file going up, from the moment it is attached.
pub struct Upload {
    pub meta: Meta,
    pub state: UploadState,
    channel_id: String,
    source: Source,
    /// A voice note's length, which the file alone doesn't say.
    duration_ms: Option<u64>,
    background: Background,
    presigner: Presigner,
    _task: Task<()>,
}

impl Upload {
    fn run(&mut self, cx: &mut Context<Self>) {
        self.state = UploadState::Going(0.);
        let (tx, mut progress) = mpsc::unbounded();
        let (presigner, channel_id) = (self.presigner.clone(), self.channel_id.clone());
        let source = self.source.clone();
        let result = self.background.run(async move {
            files::upload(&presigner, &channel_id, source, move |done| {
                let _ = tx.unbounded_send(done);
            })
            .await
        });
        self._task = cx.spawn(async move |this, cx| {
            while let Some(done) = progress.next().await {
                let _ = this.update(cx, |this, cx| {
                    this.state = UploadState::Going(done);
                    cx.notify();
                });
            }
            let result = result.await;
            let _ = this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(Ok(mut file)) => {
                        file.duration_ms = this.duration_ms;
                        UploadState::Done(file)
                    }
                    Ok(Err(err)) => UploadState::Failed(err),
                    Err(_) => UploadState::Failed("Upload failed.".into()),
                };
                cx.notify();
            });
        });
        cx.notify();
    }

    pub fn failed(&self) -> bool {
        matches!(self.state, UploadState::Failed(_))
    }
}

/// What the composer hands over.
pub struct Outgoing {
    pub text: String,
    pub uploads: Vec<Entity<Upload>>,
    pub secret: bool,
    pub reply_to: Option<String>,
    pub in_thread: bool,
}

/// A message waiting for its files, or for the one before it: each conversation (and each
/// thread) sends in the order it was written.
struct Waiting {
    client_id: String,
    uploads: Vec<Entity<Upload>>,
    _progress: Vec<Subscription>,
}

struct Playing {
    key: String,
    player: Player,
    playing: bool,
    _events: Task<()>,
    /// Alive only while it sounds.
    _ticks: Option<Task<()>>,
}

pub struct Chat {
    pub store: Store,
    background: Background,
    presigner: Presigner,
    api: Option<Api>,
    connection: Option<Connection>,
    status: Status,
    /// The window is in front of the person.
    active: bool,
    /// The app that covers the conversation.
    desk: Option<String>,
    /// The end of the open conversation is on screen.
    at_end: bool,
    lanes: HashMap<String, VecDeque<Waiting>>,
    /// The files of messages that failed, by client id, to send them again.
    unsent: HashMap<String, Vec<Entity<Upload>>>,
    sending: HashMap<String, Task<()>>,
    saving: Option<Task<()>>,
    unread: u32,
    typed_at: Option<Instant>,
    jump: Option<(String, bool, u32)>,
    opening_dm: Option<String>,
    /// The channel being made: the request, and who to put in it.
    creating: Option<(String, Vec<String>)>,
    /// By link. `None`: asked, and nothing to show so far.
    previews: HashMap<String, Option<LinkPreview>>,
    /// The voice messages whose words were asked for.
    transcribing: HashSet<String>,
    audio: Option<Playing>,
    rate: f64,
    _updates: Task<()>,
    _presigns: Task<()>,
}

impl EventEmitter<ChatEvent> for Chat {}

pub use slack_core::dates::now_ms;

impl Chat {
    pub fn new(
        store: Store,
        background: Background,
        api: Option<(String, Arc<dyn TokenSource>)>,
        connection: Option<(Connection, UnboundedReceiver<Update>)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (connection, updates) = connection.unzip();
        let _updates = cx.spawn(async move |this, cx| {
            let Some(mut updates) = updates else { return };
            // Asleep until the server says something.
            while let Some(update) = updates.next().await {
                if this
                    .update(cx, |this, cx| this.on_update(update, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        // Signed addresses are asked for from any thread, and go out through here.
        let (asks, mut asked) = mpsc::unbounded();
        let presigner = Presigner::new(move |action| {
            let _ = asks.unbounded_send(action);
        });
        let _presigns = cx.spawn(async move |this, cx| {
            while let Some(action) = asked.next().await {
                if this.update(cx, |this, _| this.send(action)).is_err() {
                    break;
                }
            }
        });
        let status = match connection {
            Some(_) => Status::Connecting,
            None => Status::Open,
        };
        Self {
            store,
            background,
            presigner,
            api: api.map(|(url, tokens)| Api::new(url, tokens)),
            connection,
            status,
            active: false,
            desk: None,
            at_end: true,
            lanes: HashMap::new(),
            unsent: HashMap::new(),
            sending: HashMap::new(),
            saving: None,
            unread: 0,
            typed_at: None,
            jump: None,
            opening_dm: None,
            creating: None,
            previews: HashMap::new(),
            transcribing: HashSet::new(),
            audio: None,
            rate: 1.,
            _updates,
            _presigns,
        }
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn presigner(&self) -> &Presigner {
        &self.presigner
    }

    // --- Going around --------------------------------------------------------------------

    pub fn open(&mut self, channel_id: &str, cx: &mut Context<Self>) {
        cx.emit(ChatEvent::Chosen);
        if self.store.active() == Some(channel_id) {
            return;
        }
        self.store.close_thread();
        self.store.open(channel_id);
        self.at_end = true;
        self.jump = None;
        self.stop_audio(cx);
        self.load_newest();
        cx.emit(ChatEvent::ThreadOpened);
        cx.emit(ChatEvent::Opened);
        cx.emit(ChatEvent::Sidebar);
        self.viewed(cx);
    }

    /// The conversation to start with: the first of the list, #general.
    pub fn open_first(&mut self, cx: &mut Context<Self>) {
        if self.store.active().is_none() && self.store.channel(GENERAL_CHANNEL_ID).is_some() {
            self.open(GENERAL_CHANNEL_ID, cx);
        }
    }

    /// The direct message with someone, made first if there was none.
    pub fn open_person(&mut self, user_id: &str, cx: &mut Context<Self>) {
        match self.store.dm_with(user_id) {
            Ok(channel_id) => self.open(&channel_id, cx),
            Err(action) => {
                if let ClientAction::OpenDm { request_id, .. } = &action {
                    self.opening_dm = Some(request_id.clone());
                }
                self.send(action);
            }
        }
    }

    pub fn open_thread(&mut self, parent_sk: &str, cx: &mut Context<Self>) {
        self.store.open_thread(parent_sk);
        if let Some(action) = self.store.load_thread() {
            self.send(action);
        }
        cx.emit(ChatEvent::ThreadOpened);
    }

    pub fn close_thread(&mut self, cx: &mut Context<Self>) {
        self.store.close_thread();
        cx.emit(ChatEvent::ThreadOpened);
    }

    pub fn load_older(&mut self) {
        if let Some(action) = self.store.load_older() {
            self.send(action);
        }
    }

    pub fn load_replies(&mut self) {
        if let Some(action) = self.store.load_thread() {
            self.send(action);
        }
    }

    /// Goes to a message, loading older pages until it's there. A reply opens its thread.
    pub fn jump_to(
        &mut self,
        channel_id: &str,
        sk: &str,
        parent_sk: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.open(channel_id, cx);
        let target = parent_sk.unwrap_or(sk).to_owned();
        self.jump = Some((target, parent_sk.is_some(), JUMP_PAGES));
        self.look_further(cx);
    }

    fn look_further(&mut self, cx: &mut Context<Self>) {
        let Some((sk, thread, pages)) = self.jump.take() else {
            return;
        };
        if self.store.message(&sk).is_some() {
            cx.emit(ChatEvent::Jump(sk.clone()));
            if thread {
                self.open_thread(&sk, cx);
            }
        } else if self.store.is_loading() {
            self.jump = Some((sk, thread, pages));
        } else if let (1.., Some(action)) = (pages, self.store.load_older()) {
            self.jump = Some((sk, thread, pages - 1));
            self.send(action);
        } else {
            cx.emit(ChatEvent::Toast("Couldn't find that message.".into()));
        }
    }

    pub fn search(
        &self,
        query: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<SearchResponse, String>> {
        let Some(api) = self.api.clone() else {
            return Task::ready(Err("Search isn't available here.".into()));
        };
        let answer = self
            .background
            .run(async move { api.search(&query).await.map_err(|err| err.message) });
        cx.background_spawn(async move {
            answer
                .await
                .unwrap_or_else(|_| Err("The search failed.".into()))
        })
    }

    // --- What the server knows of a conversation --------------------------------------------

    /// Keeps a password in the Vault for whoever is in the open conversation. `card`: it is
    /// shared here with a card (`/secret`); otherwise it was also sent as a secret message.
    pub fn share_secret(&mut self, draft: VaultDraft, card: bool, cx: &mut Context<Self>) {
        let Some(channel_id) = self.store.active().map(str::to_owned) else {
            return;
        };
        if card && !self.store.has_vault(&channel_id) {
            let text = "The Vault is for the MindfulTech team";
            return cx.emit(ChatEvent::Toast(text.into()));
        }
        let kept = self.ask(
            move |api| async move { api.keep_secret(&channel_id, draft, card).await },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let text = match (kept.await, card) {
                (Ok((name, true)), true) => format!("🔒 {name} saved to the Vault and shared here"),
                (Ok((name, false)), true) => {
                    format!("{name} saved to the Vault; the card couldn't be posted")
                }
                (Err(err), true) => format!("Couldn't save the secret: {err}"),
                (Ok((name, _)), false) => format!(
                    "🔒 Sent as a secret and saved to the Vault as \"{name}\" for you and who \
                     received it"
                ),
                (Err(_), false) => "Sent as a secret (deleted in 24 hours); it couldn't be saved \
                                    to the Vault"
                    .into(),
            };
            let _ = this.update(cx, |_, cx| cx.emit(ChatEvent::Toast(text)));
        })
        .detach();
    }

    /// Asks the HTTP API for something. The error is for the person.
    fn ask<T, F>(
        &self,
        request: impl FnOnce(Api) -> F + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<T, String>>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, ApiError>> + Send + 'static,
    {
        let Some(api) = self.api.clone() else {
            return Task::ready(Err("This isn't available here.".into()));
        };
        let answer = self
            .background
            .run(async move { request(api).await.map_err(|err| err.message) });
        cx.background_spawn(async move {
            answer
                .await
                .unwrap_or_else(|_| Err("The request failed.".into()))
        })
    }

    pub fn pins(
        &self,
        channel_id: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<Message>, String>> {
        self.ask(async move |api| api.pins(&channel_id).await, cx)
    }

    pub fn files(
        &self,
        channel_id: String,
        cursor: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Page<SharedFile>, String>> {
        self.ask(
            async move |api| api.files(&channel_id, cursor.as_deref()).await,
            cx,
        )
    }

    pub fn links(
        &self,
        channel_id: String,
        cursor: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Page<SharedLink>, String>> {
        self.ask(
            async move |api| api.links(&channel_id, cursor.as_deref()).await,
            cx,
        )
    }

    /// The page of a link, once it is known. Each one is asked for once.
    pub fn preview(&self, link: &str) -> Option<&LinkPreview> {
        self.previews.get(link)?.as_ref()
    }

    pub fn load_preview(&mut self, link: String, cx: &mut Context<Self>) {
        if self.previews.contains_key(&link) || self.api.is_none() {
            return;
        }
        if self.previews.len() >= MAX_PREVIEWS {
            self.previews.clear();
        }
        self.previews.insert(link.clone(), None);
        let asked = link.clone();
        let answer = self.ask(async move |api| api.link_preview(&asked).await, cx);
        cx.spawn(async move |this, cx| {
            if let Ok(Some(preview)) = answer.await {
                let _ = this.update(cx, |this, cx| {
                    this.previews.insert(link, Some(preview));
                    cx.emit(ChatEvent::Extras);
                });
            }
        })
        .detach();
    }

    pub fn is_transcribing(&self, sk: &str) -> bool {
        self.transcribing.contains(sk)
    }

    /// Asks what a voice message says. The server writes it once, for everyone.
    pub fn transcribe(&mut self, sk: &str, cx: &mut Context<Self>) {
        let Some(channel_id) = self.store.message(sk).map(|m| m.channel_id.clone()) else {
            return;
        };
        if !self.transcribing.insert(sk.to_owned()) {
            return;
        }
        cx.emit(ChatEvent::Extras);
        let sk = sk.to_owned();
        let (channel, message) = (channel_id.clone(), sk.clone());
        let answer = self.ask(
            async move |api| api.transcribe(&channel, &message).await,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.transcribing.remove(&sk);
                match answer {
                    Ok(text) => {
                        let changed = this.store.set_transcript(&channel_id, &sk, text);
                        this.tell(changed, cx);
                    }
                    Err(err) => cx.emit(ChatEvent::Toast(err)),
                }
                cx.emit(ChatEvent::Extras);
            });
        })
        .detach();
    }

    /// The name the others see. It changes here when the server says so.
    pub fn rename_me(&mut self, display_name: String) {
        self.send(ClientAction::RenameMe { display_name });
    }

    // --- Channels --------------------------------------------------------------------------

    /// Answered with [`ChatEvent::ChannelMade`], once the people are in it too.
    pub fn create_channel(
        &mut self,
        name: String,
        private: bool,
        project: Option<ProjectBoard>,
        people: Vec<String>,
    ) {
        let request_id = format!("ch-{}", now_ms());
        self.creating = Some((request_id.clone(), people));
        self.send(ClientAction::CreateChannel {
            name,
            private,
            project,
            request_id,
        });
    }

    pub fn invite(&mut self, channel_id: &str, user_ids: Vec<String>) {
        if !user_ids.is_empty() {
            self.send(ClientAction::Invite {
                channel_id: channel_id.to_owned(),
                user_ids,
            });
        }
    }

    /// The boards this person sees, to link one to a channel.
    pub fn boards(&self, cx: &mut Context<Self>) -> Task<Result<Vec<Board>, String>> {
        self.ask(async move |api| api.boards().await, cx)
    }

    pub fn invite_by_email(
        &self,
        channel_id: String,
        email: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<Invited, String>> {
        self.ask(
            async move |api| api.invite_by_email(&channel_id, &email).await,
            cx,
        )
    }

    /// Who there is, again: someone has just been given an account.
    pub fn refresh_people(&mut self) {
        self.send(ClientAction::User { op: ListOp::List });
    }

    pub fn remove_member(&mut self, channel_id: &str, user_id: &str) {
        self.send(ClientAction::RemoveMember {
            channel_id: channel_id.to_owned(),
            user_id: user_id.to_owned(),
        });
    }

    /// It goes from the list when the server says so.
    pub fn delete_channel(&mut self, channel_id: &str) {
        self.send(ClientAction::DeleteChannel {
            channel_id: channel_id.to_owned(),
        });
    }

    // --- Writing -------------------------------------------------------------------------

    /// Starts uploading a file for a message not sent yet.
    pub fn upload(
        &self,
        source: Source,
        duration_ms: Option<u64>,
        cx: &mut App,
    ) -> Result<Entity<Upload>, String> {
        let meta = files::check(&source)?;
        let channel_id = self
            .store
            .active()
            .ok_or("Choose a conversation first.")?
            .to_owned();
        let (background, presigner) = (self.background.clone(), self.presigner.clone());
        Ok(cx.new(|cx| {
            let mut upload = Upload {
                meta,
                state: UploadState::Going(0.),
                channel_id,
                source,
                duration_ms,
                background,
                presigner,
                _task: Task::ready(()),
            };
            upload.run(cx);
            upload
        }))
    }

    /// Shows the message at once and sends it as soon as its turn comes. `false`: there is
    /// nothing to send, or it's too long.
    pub fn submit(&mut self, message: Outgoing, cx: &mut Context<Self>) -> bool {
        let shown = message.uploads.iter().map(|upload| {
            let meta = &upload.read(cx).meta;
            Attachment {
                key: String::new(),
                name: meta.name.clone(),
                size: meta.size,
                content_type: meta.content_type.clone(),
                duration_ms: upload.read(cx).duration_ms,
                thumb_key: None,
                width: None,
                height: None,
                url: None,
                thumb_url: None,
            }
        });
        let draft = Draft {
            text: message.text,
            attachments: shown.collect(),
            secret: message.secret,
            reply_to: message.reply_to,
            in_thread: message.in_thread,
        };
        let Some(client_id) = self.store.compose(draft, now_ms()) else {
            return false;
        };
        self.queue(client_id, message.uploads, message.in_thread, cx);
        cx.emit(ChatEvent::Conversation);
        cx.emit(ChatEvent::Thread);
        true
    }

    fn queue(
        &mut self,
        client_id: String,
        uploads: Vec<Entity<Upload>>,
        in_thread: bool,
        cx: &mut Context<Self>,
    ) {
        let thread = self.store.thread().map(|t| t.parent.sk.clone());
        let lane = thread
            .filter(|_| in_thread)
            .or_else(|| self.store.active().map(str::to_owned))
            .unwrap_or_default();
        let _progress = uploads
            .iter()
            .map(|upload| {
                let lane = lane.clone();
                cx.observe(upload, move |this, _, cx| this.pump(&lane, cx))
            })
            .collect();
        self.lanes
            .entry(lane.clone())
            .or_default()
            .push_back(Waiting {
                client_id,
                uploads,
                _progress,
            });
        self.pump(&lane, cx);
    }

    /// Sends what is ready in a lane, stopping at the first message still uploading.
    fn pump(&mut self, lane: &str, cx: &mut Context<Self>) {
        while let Some(first) = self.lanes.get(lane).and_then(VecDeque::front) {
            let states = || first.uploads.iter().map(|upload| &upload.read(cx).state);
            let failed = states().any(|s| matches!(s, UploadState::Failed(_)));
            if !failed && states().any(|s| matches!(s, UploadState::Going(_))) {
                return;
            }
            let files: Vec<Attachment> = states()
                .filter_map(|state| match state {
                    UploadState::Done(file) => Some(file.clone()),
                    _ => None,
                })
                .collect();
            let Some(first) = self.lanes.get_mut(lane).and_then(VecDeque::pop_front) else {
                break;
            };
            if failed {
                self.store.fail(&first.client_id);
                self.unsent.insert(first.client_id, first.uploads);
                cx.emit(ChatEvent::Conversation);
                cx.emit(ChatEvent::Thread);
                continue;
            }
            if !files.is_empty() {
                self.store.attach(&first.client_id, files);
            }
            self.transmit(&first.client_id, cx);
        }
        self.lanes.remove(lane);
    }

    pub fn retry(&mut self, client_id: &str, in_thread: bool, cx: &mut Context<Self>) {
        if !self.store.retry(client_id) {
            return;
        }
        match self.unsent.remove(client_id) {
            Some(uploads) => {
                for upload in &uploads {
                    upload.update(cx, |upload, cx| {
                        if upload.failed() {
                            upload.run(cx);
                        }
                    });
                }
                self.queue(client_id.to_owned(), uploads, in_thread, cx);
            }
            None => self.transmit(client_id, cx),
        }
        cx.emit(ChatEvent::Conversation);
        cx.emit(ChatEvent::Thread);
    }

    pub fn discard(&mut self, client_id: &str, cx: &mut Context<Self>) {
        self.unsent.remove(client_id);
        self.store.discard(client_id);
        cx.emit(ChatEvent::Conversation);
        cx.emit(ChatEvent::Thread);
    }

    fn transmit(&mut self, client_id: &str, cx: &mut Context<Self>) {
        let Some(action) = self.store.outgoing(client_id) else {
            return;
        };
        let id = client_id.to_owned();
        let timeout = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEND_TIMEOUT).await;
            let _ = this.update(cx, |this, cx| {
                this.sending.remove(&id);
                if this.store.fail(&id) {
                    cx.emit(ChatEvent::Conversation);
                    cx.emit(ChatEvent::Thread);
                }
            });
        });
        self.sending.insert(client_id.to_owned(), timeout);
        self.send(action);
    }

    pub fn typed(&mut self) {
        let (Some(channel_id), Status::Open) = (self.store.active(), self.status) else {
            return;
        };
        if self.typed_at.is_some_and(|at| at.elapsed() < TYPING_EVERY) {
            return;
        }
        let channel_id = channel_id.to_owned();
        self.typed_at = Some(Instant::now());
        self.send(ClientAction::Typing { channel_id });
    }

    pub fn react(&mut self, sk: &str, emoji: &str, cx: &mut Context<Self>) {
        let action = self.store.toggle_reaction(sk, emoji);
        self.act(action, cx);
    }

    pub fn edit(&mut self, sk: &str, text: &str, cx: &mut Context<Self>) {
        let action = self.store.edit(sk, text);
        self.act(action, cx);
    }

    pub fn pin(&mut self, sk: &str, pinned: bool, cx: &mut Context<Self>) {
        let action = self.store.set_pinned(sk, pinned);
        self.act(action, cx);
    }

    // --- The list's own menu -------------------------------------------------------------

    pub fn pin_chat(&mut self, channel_id: &str, pinned: bool, cx: &mut Context<Self>) {
        match self.store.pin_chat(channel_id, pinned) {
            Ok(action) => {
                self.send(action);
                cx.emit(ChatEvent::Sidebar);
            }
            Err(why) => cx.emit(ChatEvent::Toast(why)),
        }
    }

    pub fn move_channel(&mut self, channel_id: &str, target: &str, cx: &mut Context<Self>) {
        if let Some(action) = self.store.move_channel(channel_id, target) {
            self.send(action);
            cx.emit(ChatEvent::Sidebar);
        }
    }

    pub fn change_channel(
        &mut self,
        channel_id: &str,
        change: ChannelChange,
        cx: &mut Context<Self>,
    ) {
        if let Some(action) = self.store.change_channel(channel_id, change) {
            self.send(action);
            cx.emit(ChatEvent::Sidebar);
        }
    }

    fn act(&mut self, action: Option<ClientAction>, cx: &mut Context<Self>) {
        if let Some(action) = action {
            self.send(action);
            cx.emit(ChatEvent::Conversation);
            cx.emit(ChatEvent::Thread);
        }
    }

    /// The server tells everyone, this app included: that's when it goes from the list.
    pub fn delete(&mut self, sk: &str, cx: &mut Context<Self>) {
        let (Some(api), Some(message)) = (self.api.clone(), self.store.message(sk)) else {
            return;
        };
        let (channel_id, sk) = (message.channel_id.clone(), message.sk.clone());
        let answer = self
            .background
            .run(async move { api.delete_message(&channel_id, &sk).await });
        cx.spawn(async move |this, cx| {
            let text = match answer.await {
                // Already gone counts as done.
                Ok(Ok(())) => return,
                Ok(Err(err)) if err.status == 404 => return,
                Ok(Err(err)) => err.message,
                Err(_) => "Couldn't delete the message. Try again.".into(),
            };
            let _ = this.update(cx, |_, cx| cx.emit(ChatEvent::Toast(text)));
        })
        .detach();
    }

    fn send(&self, action: ClientAction) {
        if let Some(connection) = &self.connection {
            connection.send(action);
        }
    }

    pub fn send_raw(&self, frame: String) {
        if let Some(connection) = &self.connection {
            connection.send_raw(frame);
        }
    }

    pub fn mirror(&self, on: bool) {
        if let Some(connection) = &self.connection {
            connection.mirror(on);
        }
    }

    // --- Files ---------------------------------------------------------------------------

    /// Shows a file in the browser, which knows how to open PDFs and videos.
    pub fn open_file(&self, file: &Attachment, cx: &mut Context<Self>) {
        let url = self.address(file, None);
        cx.spawn(async move |this, cx| {
            let url = url.await;
            let _ = this.update(cx, |_, cx| match url {
                Ok(url) => crate::ui::open_link(&url, cx),
                Err(err) => cx.emit(ChatEvent::Toast(err)),
            });
        })
        .detach();
    }

    pub fn save_file(&self, file: &Attachment, cx: &mut Context<Self>) {
        let url = self.address(file, Some(file.name.clone()));
        let (name, background) = (file.name.clone(), self.background.clone());
        cx.emit(ChatEvent::Toast(format!("Saving {name}…")));
        cx.spawn(async move |this, cx| {
            let saved = match url.await {
                Ok(url) => background
                    .run(async move { files::save(&url, &name).await })
                    .await
                    .unwrap_or_else(|_| Err("Couldn't save the file.".into())),
                Err(err) => Err(err),
            };
            let _ = this.update(cx, |_, cx| {
                cx.emit(match saved {
                    Ok(path) => ChatEvent::Saved(path),
                    Err(err) => ChatEvent::Toast(err),
                });
            });
        })
        .detach();
    }

    pub fn address(
        &self,
        file: &Attachment,
        download: Option<String>,
    ) -> impl Future<Output = Result<String, String>> + 'static {
        let (presigner, key) = (self.presigner.clone(), file.key.clone());
        let url = self
            .background
            .run(async move { presigner.get(&key, download.as_deref()).await });
        async move {
            url.await
                .unwrap_or_else(|_| Err("Couldn't open the file.".into()))
        }
    }

    // --- Voice messages ------------------------------------------------------------------

    pub fn audio(&self) -> Option<AudioState> {
        let audio = self.audio.as_ref()?;
        Some(AudioState {
            key: audio.key.clone(),
            playing: audio.playing,
            position_ms: audio.player.position_ms(),
            duration_ms: audio.player.duration_ms(),
            rate: self.rate,
        })
    }

    pub fn toggle_audio(&mut self, file: &Attachment, cx: &mut Context<Self>) {
        if let Some(audio) = self.audio.as_mut().filter(|a| a.key == file.key) {
            match audio.playing {
                true => audio.player.pause(),
                false => audio.player.resume(),
            }
            return;
        }
        self.stop_audio(cx);
        let (key, url) = (file.key.clone(), self.address(file, None));
        let background = self.background.clone();
        cx.spawn(async move |this, cx| {
            let (events, mut heard) = mpsc::unbounded();
            // Not on the window's thread: Windows attends messages meanwhile, and the window
            // can't be drawn in the middle of something else.
            let player = match url.await {
                Ok(url) => {
                    let opened = background.run(async move { Player::play(&url, events) });
                    let opened = opened.await.ok().and_then(Result::ok);
                    opened.ok_or_else(|| "Couldn't play it.".to_owned())
                }
                Err(err) => Err(err),
            };
            let _ = this.update(cx, |this, cx| match player {
                Ok(player) => {
                    player.set_rate(this.rate);
                    let _events = cx.spawn(async move |this, cx| {
                        while let Some(event) = heard.next().await {
                            let _ = this.update(cx, |this, cx| this.on_audio(event, cx));
                        }
                    });
                    this.audio = Some(Playing {
                        key,
                        player,
                        playing: false,
                        _events,
                        _ticks: None,
                    });
                    cx.emit(ChatEvent::Audio);
                }
                Err(err) => cx.emit(ChatEvent::Toast(err)),
            });
        })
        .detach();
    }

    fn on_audio(&mut self, event: AudioEvent, cx: &mut Context<Self>) {
        let Some(audio) = &mut self.audio else { return };
        audio.playing = matches!(event, AudioEvent::Playing);
        // The bar moves only while it sounds.
        audio._ticks = audio.playing.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    if this.update(cx, |_, cx| cx.emit(ChatEvent::Audio)).is_err() {
                        break;
                    }
                }
            })
        });
        match event {
            AudioEvent::Ended => self.audio = None,
            AudioEvent::Failed => {
                self.audio = None;
                cx.emit(ChatEvent::Toast("Couldn't play it.".into()));
            }
            _ => {}
        }
        cx.emit(ChatEvent::Audio);
    }

    pub fn seek_audio(&mut self, file: &Attachment, to: f32, cx: &mut Context<Self>) {
        if let Some(audio) = self.audio.as_ref().filter(|a| a.key == file.key) {
            // Unknown for some recordings made in a browser: the message says it.
            let length = match audio.player.duration_ms() {
                0 => file.duration_ms.unwrap_or(0),
                known => known,
            };
            let at = length as f64 * f64::from(to.clamp(0., 1.));
            audio.player.seek(at as u64);
            cx.emit(ChatEvent::Audio);
        }
    }

    pub fn cycle_rate(&mut self, cx: &mut Context<Self>) {
        let at = RATES.iter().position(|r| *r == self.rate).unwrap_or(0);
        self.rate = RATES[(at + 1) % RATES.len()];
        if let Some(audio) = &self.audio {
            audio.player.set_rate(self.rate);
        }
        cx.emit(ChatEvent::Audio);
    }

    fn stop_audio(&mut self, cx: &mut Context<Self>) {
        if self.audio.take().is_some() {
            cx.emit(ChatEvent::Audio);
        }
    }

    // --- Looking -------------------------------------------------------------------------

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        if let Some(connection) = &self.connection {
            connection.set_active(active);
        }
        if active {
            self.viewed(cx);
        } else if self.saving.take().is_some() {
            self.save();
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn set_at_end(&mut self, at_end: bool, cx: &mut Context<Self>) {
        if self.at_end != at_end {
            self.at_end = at_end;
            self.viewed(cx);
        }
    }

    fn viewing(&self) -> bool {
        self.active && self.at_end && self.desk.is_none()
    }

    fn viewed(&mut self, cx: &mut Context<Self>) {
        if !self.viewing() {
            return;
        }
        let (changed, action) = self.store.viewed();
        if let Some(action) = action {
            self.send(action);
        }
        if let Some(channel_id) = self.store.active().map(str::to_owned) {
            if self.store.bell.read_channel(&channel_id) {
                self.bell_changed(cx);
            }
            cx.emit(ChatEvent::Seen(channel_id));
        }
        self.tell(changed, cx);
    }

    fn load_newest(&mut self) {
        if self.status == Status::Open
            && let Some(action) = self.store.load_newest()
        {
            self.send(action);
        }
    }

    // --- What arrives --------------------------------------------------------------------

    fn on_update(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::Status(status) => {
                if self.status != status {
                    self.status = status;
                    cx.emit(ChatEvent::Status);
                }
            }
            Update::Opened { reconnected } => {
                self.status = Status::Open;
                if reconnected {
                    cx.emit(ChatEvent::Back);
                }
                self.store.reconnected();
                self.send(ClientAction::Channel { op: ListOp::List });
                self.send(ClientAction::User { op: ListOp::List });
                self.load_newest();
                self.load_replies();
                // The channels' calls going on.
                self.send_raw(r#"{"action":"call","signal":"rooms"}"#.into());
                cx.emit(ChatEvent::Status);
            }
            Update::Event(event) => self.on_event(*event, cx),
            Update::App { kind, text } => self.on_app(kind, &text, cx),
            Update::Call(frame) => cx.emit(ChatEvent::Call(frame)),
            Update::Frame(frame) => cx.emit(ChatEvent::Frame(frame)),
            Update::SessionExpired => cx.emit(ChatEvent::SessionExpired),
        }
    }

    fn on_event(&mut self, event: ServerEvent, cx: &mut Context<Self>) {
        if self.presigner.on_event(&event) {
            return;
        }
        let mut page = false;
        let mut created = None;
        match &event {
            ServerEvent::MessageNew { client_id, message } => {
                if let Some(id) = client_id.as_ref().or(message.client_id.as_ref()) {
                    self.sending.remove(id);
                }
                self.alert(message, cx);
            }
            ServerEvent::HistoryPage { .. } => page = true,
            ServerEvent::ChannelChanged {
                channel,
                request_id: Some(request_id),
            } => {
                let made = self.creating.take_if(|(asked, _)| asked == request_id);
                if let Some((_, people)) = made {
                    let channel_id = channel.channel_id.clone();
                    self.invite(&channel_id, people);
                    created = Some(channel_id);
                }
            }
            ServerEvent::DmOpened {
                channel_id,
                request_id,
            } if *request_id == self.opening_dm && request_id.is_some() => {
                self.opening_dm = None;
                let channel_id = channel_id.clone();
                self.open(&channel_id, cx);
            }
            ServerEvent::Error {
                message,
                request_id,
                ..
            } => {
                let sent = request_id
                    .as_ref()
                    .is_some_and(|id| self.store.is_pending(id));
                let refused = self
                    .creating
                    .take_if(|(asked, _)| Some(&*asked) == request_id.as_ref());
                if refused.is_some() {
                    let text = message.clone();
                    cx.emit(ChatEvent::ChannelMade(Err(
                        text.unwrap_or_else(|| "Couldn't create the channel.".into())
                    )));
                } else if let (false, Some(text)) = (sent, message) {
                    cx.emit(ChatEvent::Toast(text.clone()));
                }
            }
            _ => {}
        }
        let notes = notes::heard_in(&event);
        let changed = self.store.apply(event, self.viewing());
        if let Some((kind, event)) = notes {
            cx.emit(ChatEvent::App(kind.into(), Rc::new(event)));
        }
        if changed.unknown_channel {
            self.send(ClientAction::Channel { op: ListOp::List });
        }
        self.open_first(cx);
        self.tell(changed, cx);
        if let Some(channel_id) = created {
            self.open(&channel_id, cx);
            cx.emit(ChatEvent::ChannelMade(Ok(channel_id)));
        }
        if changed.conversation {
            self.viewed(cx);
        }
        if page {
            self.look_further(cx);
        }
        if changed.sidebar || changed.conversation {
            self.save_soon(cx);
        }
    }

    /// What isn't the chat's: for the app that is open, and maybe something to tell.
    fn on_app(&mut self, kind: String, text: &str, cx: &mut Context<Self>) {
        // The bell was opened on another device.
        if kind == "notifications.read" {
            if self.store.bell.read_all() {
                self.bell_changed(cx);
            }
            return;
        }
        let Ok(event) = serde_json::from_str::<Value>(text) else {
            return log::warn!("skipped a malformed `{kind}`");
        };
        if let Some(alert) = alert_for_app(&self.store, &kind, &event) {
            let desk = self.desk.as_deref();
            let here = self.active && desk.is_some_and(|desk| desk.starts_with(&alert.path));
            self.ring(alert, here, cx);
        }
        cx.emit(ChatEvent::App(kind, Rc::new(event)));
    }

    /// To the bell, and out loud unless it is on screen.
    fn ring(&mut self, alert: Alert, here: bool, cx: &mut Context<Self>) {
        self.store.bell.add(alert.clone(), now_ms(), here);
        self.bell_changed(cx);
        if !here {
            cx.emit(ChatEvent::Alert(alert));
        }
    }

    fn bell_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(ChatEvent::Bell);
        self.save_soon(cx);
    }

    /// The person opened the bell.
    pub fn read_bell(&mut self, cx: &mut Context<Self>) {
        if self.store.bell.read_all() {
            self.send(ClientAction::AlertsRead {});
            self.bell_changed(cx);
        }
    }

    /// Only here: the other devices keep theirs.
    pub fn clear_bell(&mut self, cx: &mut Context<Self>) {
        self.store.bell.clear();
        self.bell_changed(cx);
    }

    /// The app that covers the conversation, by its address; `None`: the conversation shows.
    pub fn set_desk(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        self.desk = path;
        cx.emit(ChatEvent::Sidebar);
        self.viewed(cx);
    }

    pub fn desk(&self) -> Option<&str> {
        self.desk.as_deref()
    }

    pub fn background(&self) -> &Background {
        &self.background
    }

    pub fn api(&self) -> Option<Api> {
        self.api.clone()
    }

    fn alert(&mut self, message: &slack_core::model::Message, cx: &mut Context<Self>) {
        let thread = self.store.thread().map(|t| t.parent.sk.as_str());
        let here = self.store.active() == Some(&message.channel_id)
            && message
                .parent_sk
                .as_deref()
                .is_none_or(|parent| thread == Some(parent));
        if let Some(alert) = alert_for(&self.store, message) {
            self.ring(alert, here && self.viewing(), cx);
        }
    }

    fn tell(&mut self, changed: Changed, cx: &mut Context<Self>) {
        if changed.sidebar {
            cx.emit(ChatEvent::Sidebar);
            let unread = self.store.unread_total();
            if unread != self.unread {
                self.unread = unread;
                cx.emit(ChatEvent::Unread(unread));
            }
        }
        if changed.conversation {
            cx.emit(ChatEvent::Conversation);
        }
        if changed.thread {
            cx.emit(ChatEvent::Thread);
        }
        if changed.typing {
            cx.emit(ChatEvent::Typing);
        }
    }

    // --- The copy on the device ----------------------------------------------------------

    pub fn set_draft(&mut self, channel_id: &str, text: String, cx: &mut Context<Self>) {
        self.store.set_draft(channel_id, text);
        self.save_soon(cx);
    }

    fn save_soon(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() || self.connection.is_none() {
            return;
        }
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = this.update(cx, |this, _| {
                this.saving = None;
                this.save();
            });
        }));
    }

    fn save(&self) {
        let user_id = self.store.me().user_id.clone();
        let snapshot = self.store.snapshot();
        drop(self.background.run(async move {
            if let Err(err) = cache::save(&user_id, &snapshot) {
                log::warn!("couldn't keep the local copy: {}", err.kind());
            }
        }));
    }

    /// Signing out: nothing of this person is written from now on.
    pub fn close(&mut self) {
        self.saving = None;
        self.connection = None;
        self.audio = None;
    }

    /// The app is closing: nothing runs after this.
    pub fn save_now(&mut self) {
        if self.saving.take().is_some() {
            let _ = cache::save(&self.store.me().user_id, &self.store.snapshot());
        }
    }
}
