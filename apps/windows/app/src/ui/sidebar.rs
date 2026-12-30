//! The conversations, as the web app lists them (`apps/web/src/components/Sidebar.tsx`).

use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels,
    Point, Render, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, anchored, deferred, div, img, point, px,
};
use gpui_base::Scrollbar;
use slack_core::model::{ChannelChange, ProjectStatus, Role};
use slack_core::net::Status;
use slack_core::notify::{Alert, AlertKind};
use slack_core::store::{ConversationRow, Glyph, Mark, RowOptions, Section, SidebarRow, Target};

use super::channel_form::Form;
use super::{Cover, avatar, icon_button, open_link, tip, when};
use crate::assets::{Icon, LOGO, icon};
use crate::chat::{Chat, ChatEvent};
use crate::settings::Settings;
use crate::theme::{self, Token, color, tint};

/// How wide it can be made, and as a rail of icons.
pub const LEAST: f32 = 200.;
pub const MOST: f32 = 400.;
pub const RAIL: f32 = 64.;
const DISCOVERY: &str = "https://discovery.mindfultech.ec";

pub enum SidebarEvent {
    /// To look for a conversation, a person or a message.
    Search,
    /// It is a rail now, or no longer.
    Resized,
    /// One of the web's apps, by its path.
    /// An app, by the web's address.
    App(String),
    Form(Form),
    Preferences,
}

/// A channel on its way to another place of its section.
struct Dragged {
    channel_id: String,
    section: Section,
    label: SharedString,
}

/// What follows the pointer.
struct Carried(SharedString);

impl Render for Carried {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(color(theme::ACCENT))
            .bg(color(theme::RAISED))
            .shadow_lg()
            .font_family(super::FONT)
            .text_size(px(14.))
            .text_color(color(theme::TEXT))
            .child(self.0.clone())
    }
}

/// What is open over the list.
#[derive(Clone, Debug, PartialEq)]
enum Panel {
    Row {
        channel_id: String,
        at: Point<Pixels>,
    },
    Bell(Point<Pixels>),
    /// Before signing out.
    Leave(Point<Pixels>),
}

pub struct SidebarView {
    chat: Entity<Chat>,
    rows: Vec<SidebarRow>,
    name: String,
    panel: Option<Panel>,
    /// The panel a click outside has just closed: if it was on its button, it stays closed.
    closed: Option<(Panel, Instant)>,
    /// When what was new in the bell as it opened came: opening it reads it all.
    fresh: Vec<i64>,
    /// The app that is open instead of a conversation.
    desk: Option<String>,
    /// They are one of the few who may see the platform's insights.
    insights: bool,
    /// The AI reads the news.
    analyzing: bool,
    scroll: ScrollHandle,
    _events: Subscription,
}

impl EventEmitter<SidebarEvent> for SidebarView {}

fn glyph(glyph: Glyph) -> Icon {
    match glyph {
        Glyph::Public => Icon::Hash,
        Glyph::News => Icon::Newspaper,
        Glyph::Website => Icon::Browser,
        Glyph::App => Icon::Smartphone,
        Glyph::Platform => Icon::Layers,
        Glyph::Design => Icon::PenTool,
        Glyph::Code => Icon::Code,
        Glyph::Money => Icon::Coins,
        Glyph::Support => Icon::LifeBuoy,
        Glyph::Data => Icon::Database,
        Glyph::Marketing => Icon::Megaphone,
        Glyph::Project => Icon::Kanban,
        Glyph::People => Icon::Users,
        Glyph::External => Icon::External,
        Glyph::WhatsApp => Icon::Whatsapp,
        Glyph::Archived => Icon::Archive,
    }
}

/// A channel's icon, for whoever names a channel.
pub fn channel_icon(kind: Glyph, side: f32) -> gpui::Svg {
    icon(glyph(kind), side)
}

fn title_of(section: Section) -> &'static str {
    match section {
        Section::Pinned => "PINNED",
        Section::Knowledge => "KNOWLEDGE",
        Section::Marketing => "MARKETING",
        Section::Channels => "CHANNELS",
        Section::Externals => "EXTERNALS",
        Section::Archived => "ARCHIVED",
        Section::DirectMessages => "DIRECT MESSAGES",
    }
}

const PRIORITIES: [(u8, &str, Token); 3] = [
    (1, "FIRST", theme::DANGER),
    (2, "SECOND", theme::WARNING),
    (3, "THIRD", theme::SKY),
];

/// A small label with a coloured edge.
fn chip(text: &'static str, tone: Token, fill: f32, edge: f32) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .rounded_full()
        .border_1()
        .border_color(tint(tone, edge))
        .bg(tint(tone, fill))
        .text_size(px(10.))
        .line_height(px(16.))
        .font_weight(FontWeight::BOLD)
        .text_color(color(tone))
        .child(text)
}

fn priority(level: u8) -> Option<Div> {
    let (_, text, tone) = PRIORITIES.iter().find(|(l, ..)| *l == level)?;
    Some(chip(text, *tone, 0.2, 0.4))
}

fn count(unread: u32) -> String {
    match unread {
        100.. => "99+".to_owned(),
        n => n.to_string(),
    }
}

fn dot(online: bool, side: f32) -> Div {
    let dot = div().flex_none().size(px(side)).rounded_full();
    match online {
        true => dot.bg(color(theme::ONLINE)),
        false => dot
            .bg(color(theme::SIDEBAR))
            .border_2()
            .border_color(color(theme::MUTED)),
    }
}

impl SidebarView {
    pub fn new(chat: Entity<Chat>, cx: &mut Context<Self>) -> Self {
        let _events = cx.subscribe(&chat, |this, _, event, cx| match event {
            ChatEvent::Sidebar => this.sync(cx),
            ChatEvent::Status => cx.notify(),
            ChatEvent::Bell => {
                // In front of the person while its panel is open.
                if matches!(this.panel, Some(Panel::Bell(_))) {
                    this.read_bell(cx);
                }
                cx.notify();
            }
            _ => {}
        });
        let mut this = Self {
            chat,
            rows: Vec::new(),
            name: String::new(),
            panel: None,
            closed: None,
            fresh: Vec::new(),
            desk: None,
            insights: false,
            analyzing: false,
            scroll: ScrollHandle::new(),
            _events,
        };
        this.sync(cx);
        this.ask_for_insights(cx);
        this
    }

    pub fn set_analyzing(&mut self, on: bool, cx: &mut Context<Self>) {
        self.analyzing = on;
        cx.notify();
    }

    /// Once per session, as the web does.
    fn ask_for_insights(&mut self, cx: &mut Context<Self>) {
        let chat = self.chat.read(cx);
        let Some(api) = chat.api().filter(|_| chat.store.me().role != Role::Guest) else {
            return;
        };
        let asked = chat
            .background()
            .run(async move { api.insights_access().await });
        cx.spawn(async move |this, cx| {
            let may = asked.await.ok().and_then(Result::ok).unwrap_or(false);
            let _ = this.update(cx, |this, cx| {
                this.insights = may;
                cx.notify();
            });
        })
        .detach();
    }

    /// Much of what happens (someone else's reactions, their reading) leaves the list as it
    /// was: then there is nothing to draw.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let store = &self.chat.read(cx).store;
        let rows = store.sidebar(cx.global::<Settings>().archived_open);
        let name = store.name_of(&store.me().user_id);
        let desk = self.chat.read(cx).desk().map(str::to_owned);
        if rows != self.rows || name != self.name || desk != self.desk {
            self.desk = desk;
            self.rows = rows;
            self.name = name;
            cx.notify();
        }
    }

    pub fn toggle_rail(&mut self, cx: &mut Context<Self>) {
        Settings::change(cx, |s| s.rail = !s.rail);
        self.panel = None;
        cx.emit(SidebarEvent::Resized);
        cx.notify();
    }

    fn open_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        let same = |other: &Panel| std::mem::discriminant(other) == std::mem::discriminant(&panel);
        let again = self.closed.take().is_some_and(|(other, at)| {
            // The menu of another row is another menu.
            same(&other)
                && !matches!(panel, Panel::Row { .. })
                && at.elapsed() < Duration::from_millis(400)
        });
        if !again {
            if matches!(panel, Panel::Bell(_)) {
                self.fresh.clear();
                self.read_bell(cx);
            }
            self.panel = Some(panel);
        }
        cx.notify();
    }

    fn read_bell(&mut self, cx: &mut Context<Self>) {
        let bell = &self.chat.read(cx).store.bell;
        let new = bell.all().iter().filter(|it| !it.read).map(|it| it.at);
        self.fresh.extend(new);
        self.chat.update(cx, |chat, cx| chat.read_bell(cx));
    }

    /// Closes the panel. False: there was none.
    pub(super) fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.panel.is_some();
        if open {
            self.close_panel(cx);
        }
        open
    }

    fn close_panel(&mut self, cx: &mut Context<Self>) {
        self.panel = None;
        cx.notify();
    }

    /// To what a notification is about.
    fn follow(&mut self, alert: &Alert, cx: &mut Context<Self>) {
        match alert.path.is_empty() {
            true => self.open(&Target::Channel(alert.channel_id.clone()), cx),
            false => cx.emit(SidebarEvent::App(alert.path.clone())),
        }
    }

    fn open(&mut self, target: &Target, cx: &mut Context<Self>) {
        self.chat.update(cx, |chat, cx| match target {
            Target::Channel(id) => chat.open(id, cx),
            Target::Person(id) => chat.open_person(id, cx),
        });
    }

    // --- The list --------------------------------------------------------------------------

    /// `section`: where it is.
    fn row(
        &self,
        ix: usize,
        row: &ConversationRow,
        section: Option<Section>,
        rail: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        // With an app open, no conversation is.
        let active = row.active && self.desk.is_none();
        let bright = active || row.unread > 0;
        let standby = row.status == ProjectStatus::Standby;
        let faded = standby && !bright;
        let mark = match row.mark {
            Mark::Channel(kind) => {
                icon(glyph(kind), if rail { 18. } else { 15. }).into_any_element()
            }
            Mark::Person { online } => div()
                .relative()
                .flex_none()
                .child(avatar(&row.label, false, if rail { 32. } else { 24. }))
                .child(
                    div()
                        .absolute()
                        .bottom(px(-4.))
                        .right(px(-4.))
                        .p(px(2.))
                        .rounded_full()
                        .bg(color(theme::SIDEBAR))
                        .child(dot(online, 9.)),
                )
                .into_any_element(),
        };
        let target = row.target.clone();
        let button = div()
            .id(("row", ix))
            .relative()
            .w_full()
            .h(px(if rail { 40. } else { 32. }))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .cursor_pointer()
            .text_color(color(if bright { theme::TEXT } else { theme::MUTED }))
            .opacity(if faded { 0.6 } else { 1. })
            .on_click(cx.listener(move |this, _, _, cx| this.open(&target, cx)))
            .child(mark);
        let button = match (active, bright) {
            (true, _) => button.bg(tint(theme::PRIMARY, 0.2)),
            _ => button.hover(|s| {
                s.opacity(1.)
                    .bg(color(theme::HOVER))
                    .text_color(color(theme::TEXT))
            }),
        };
        let button = match bright {
            true => button.font_weight(FontWeight::SEMIBOLD),
            false => button,
        };
        let badge = (row.unread > 0).then(|| {
            let tone = if row.urgent {
                theme::DANGER
            } else {
                theme::SKY
            };
            div()
                .flex_none()
                .rounded_full()
                .flex()
                .justify_center()
                .font_weight(FontWeight::SEMIBOLD)
                .bg(color(tone))
                .text_color(color(theme::ON_COLOR))
                .child(count(row.unread))
        });
        if rail {
            let label: SharedString = row.label.clone().into();
            return button
                .justify_center()
                .tooltip(tip(label))
                .children(badge.map(|badge| {
                    badge
                        .absolute()
                        .top(px(0.))
                        .right(px(0.))
                        .min_w(px(16.))
                        .px(px(4.))
                        .text_size(px(10.))
                        .line_height(px(15.))
                }))
                .into_any_element();
        }
        let button = button
            .pr(px(30.))
            .child(div().min_w_0().truncate().child(row.label.clone()))
            .children(standby.then(|| chip("STANDBY", theme::MUTED, 0., 0.5)))
            .children(priority(row.priority))
            .children((row.status == ProjectStatus::Completed).then(|| {
                div()
                    .flex_none()
                    .size_2()
                    .rounded_full()
                    .bg(color(theme::ONLINE))
            }))
            .children(badge.map(|badge| {
                badge
                    .ml_auto()
                    .min_w(px(24.))
                    .px(px(6.))
                    .py(px(2.))
                    .text_size(px(12.))
                    .line_height(px(16.))
            }));
        let item = div().group("row").relative().w_full().child(button);
        let Target::Channel(channel_id) = &row.target else {
            return item.into_any_element();
        };
        let (pressed, clicked) = (channel_id.clone(), channel_id.clone());
        let item = item.id(("item", ix));
        // The order is each section's; the pinned ones keep that of their pins.
        let placed = section.filter(|section| {
            use Section::{Channels, Externals, Knowledge, Marketing};
            matches!(section, Channels | Externals | Knowledge | Marketing)
        });
        let item = match placed {
            None => item,
            Some(section) => {
                let target = channel_id.clone();
                let dragged = Dragged {
                    channel_id: channel_id.clone(),
                    section,
                    label: row.label.clone().into(),
                };
                item.on_drag(dragged, |dragged, _, _, cx| {
                    let label = dragged.label.clone();
                    cx.new(|_| Carried(label))
                })
                .can_drop(move |what, _, _| {
                    what.downcast_ref::<Dragged>()
                        .is_some_and(|it| it.section == section)
                })
                .drag_over::<Dragged>(|s, _, _, _| s.rounded_md().bg(tint(theme::PRIMARY, 0.25)))
                .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                    if dragged.channel_id != target {
                        let (from, to) = (dragged.channel_id.clone(), target.clone());
                        this.chat
                            .update(cx, |chat, cx| chat.move_channel(&from, &to, cx));
                    }
                }))
            }
        };
        item.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                let (channel_id, at) = (pressed.clone(), event.position);
                this.open_panel(Panel::Row { channel_id, at }, cx)
            }),
        )
        .child(
            div()
                .absolute()
                .top(px(4.))
                .right(px(4.))
                .invisible()
                .group_hover("row", |s| s.visible())
                .child(
                    icon_button(("options", ix), Icon::More, 15.)
                        .size(px(24.))
                        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                            let (channel_id, at) = (clicked.clone(), event.position());
                            this.open_panel(Panel::Row { channel_id, at }, cx)
                        })),
                ),
        )
        .into_any_element()
    }

    fn section(&self, section: Section, rail: bool, cx: &Context<Self>) -> AnyElement {
        let archived = cx.global::<Settings>().archived_open;
        let fold = cx.listener(|this, _, _, cx| {
            Settings::change(cx, |s| s.archived_open = !s.archived_open);
            this.sync(cx);
            cx.notify();
        });
        let chevron = match archived {
            true => Icon::ChevronUp,
            false => Icon::ChevronDown,
        };
        let plus = |id: &'static str, says: &'static str| {
            icon_button(id, Icon::Plus, 16.).tooltip(tip(says.into()))
        };
        let new_dm = cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Search));
        let action = match section {
            Section::Channels => Some(
                plus("new-channel", "Create channel")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Form(Form::Create)))),
            ),
            Section::DirectMessages => Some(plus("new-dm", "New direct message").on_click(new_dm)),
            Section::Archived if rail => {
                return div()
                    .pt_3()
                    .flex()
                    .justify_center()
                    .child(
                        icon_button("archived", chevron, 16.)
                            .tooltip(tip("Archived".into()))
                            .on_click(fold),
                    )
                    .into_any_element();
            }
            _ => None,
        };
        if rail {
            return div()
                .mx_2()
                .mt_3()
                .mb_1()
                .pt_2()
                .border_t_1()
                .border_color(color(theme::BORDER))
                .flex()
                .justify_center()
                .children(action)
                .into_any_element();
        }
        let heading = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(28.))
            .px_2()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color(theme::MUTED))
            .child(title_of(section));
        let heading = match section {
            Section::Archived => heading
                .id("archived")
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)).text_color(color(theme::TEXT)))
                .child(icon(chevron, 14.))
                .on_click(fold)
                .into_any_element(),
            _ => heading.children(action).into_any_element(),
        };
        div().pt_3().child(heading).into_any_element()
    }

    /// The rest of the web app, which opens in a window of its own.
    fn apps(&self, rail: bool, cx: &Context<Self>) -> Vec<AnyElement> {
        let team = self.chat.read(cx).store.me().role != Role::Guest;
        let tools_open = cx.global::<Settings>().tools_open;
        let insights = self.insights;
        let app = |label: &'static str, glyph: Icon, path: &'static str| {
            let here = self.desk.as_deref().is_some_and(|at| at.starts_with(path));
            let busy = self.analyzing && path == "/app/news";
            let side = if rail { 18. } else { 15. };
            let says = match busy {
                true => "AI News: analizando las noticias…",
                false => label,
            };
            let row = div()
                .id(label)
                .w_full()
                .h(px(if rail { 40. } else { 32. }))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .child(match busy {
                    true => icon(Icon::Refresh, side).text_color(color(theme::ACCENT)),
                    false => icon(glyph, side),
                })
                .on_click(cx.listener(move |_, _, _, cx| match path.starts_with('/') {
                    true => cx.emit(SidebarEvent::App(path.to_owned())),
                    // Another site.
                    false => open_link(path, cx),
                }));
            let row = match here {
                true => row
                    .bg(tint(theme::PRIMARY, 0.25))
                    .text_color(color(theme::TEXT)),
                false => row
                    .text_color(color(theme::MUTED))
                    .hover(|s| s.bg(color(theme::HOVER)).text_color(color(theme::TEXT))),
            };
            match rail {
                true => row.justify_center().tooltip(tip(says.into())),
                false => match busy {
                    true => row.tooltip(tip(says.into())),
                    false => row,
                }
                .child(div().flex_1().min_w_0().truncate().child(label))
                .children((!path.starts_with('/')).then(|| icon(Icon::Link, 12.).opacity(0.6))),
            }
            .into_any_element()
        };
        let mut rows = vec![
            match rail {
                true => div()
                    .mx_2()
                    .my_3()
                    .border_t_1()
                    .border_color(color(theme::BORDER)),
                false => div().pt_3().child(
                    div()
                        .h(px(28.))
                        .px_2()
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(theme::MUTED))
                        .child("APPS"),
                ),
            }
            .into_any_element(),
            app("AI News", Icon::Newspaper, "/app/news"),
            app("Vault", Icon::Lock, "/app/vault"),
        ];
        if team {
            rows.push(app("Música", Icon::Music, "/app/music"));
            rows.push(app("Sales", Icon::Sales, "/app/sales"));
            rows.push(app("Discovery", Icon::Compass, DISCOVERY));
        }
        let tools = || {
            [
                app("Task Manager", Icon::Kanban, "/app/tasks"),
                app("Calendar", Icon::Calendar, "/app/calendar"),
                app("AI Notes", Icon::Sparkles, "/app/notes"),
                app("AI Skills", Icon::Puzzle, "/app/skills"),
            ]
            .into_iter()
            .chain(insights.then(|| app("Insights", Icon::Chart, "/app/insights")))
        };
        if rail {
            rows.extend(tools());
            return rows;
        }
        let chevron = match tools_open {
            true => Icon::ChevronUp,
            false => Icon::ChevronDown,
        };
        rows.push(
            div()
                .id("tools")
                .h(px(32.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .text_color(color(theme::MUTED))
                .hover(|s| s.bg(color(theme::HOVER)).text_color(color(theme::TEXT)))
                .child(icon(Icon::Tools, 15.))
                .child(div().flex_1().child("Tools"))
                .child(icon(chevron, 14.))
                .on_click(cx.listener(|_, _, _, cx| {
                    Settings::change(cx, |s| s.tools_open = !s.tools_open);
                    cx.notify();
                }))
                .into_any_element(),
        );
        if tools_open {
            rows.push(
                div()
                    .ml_3()
                    .pl_1()
                    .border_l_1()
                    .border_color(color(theme::BORDER))
                    .children(tools())
                    .into_any_element(),
            );
        }
        rows
    }

    fn list(&self, rail: bool, cx: &Context<Self>) -> AnyElement {
        let mut rows = Vec::with_capacity(self.rows.len() + 8);
        let mut within = None;
        for (ix, row) in self.rows.iter().enumerate() {
            match row {
                SidebarRow::Section(section) => {
                    within = Some(*section);
                    let empty = !matches!(self.rows.get(ix + 1), Some(SidebarRow::Conversation(_)));
                    if rail && empty && *section == Section::Marketing {
                        continue;
                    }
                    rows.push(self.section(*section, rail, cx));
                    let note = match section {
                        Section::Marketing => {
                            "No channels yet. Open a channel's menu (⋯) and choose “Marketing”."
                        }
                        Section::DirectMessages => "Your team appears here once they sign in.",
                        _ => continue,
                    };
                    if empty && !rail {
                        rows.push(
                            div()
                                .px_2()
                                .py_1()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(color(theme::MUTED))
                                .child(note)
                                .into_any_element(),
                        );
                    }
                }
                SidebarRow::Conversation(row) => rows.push(self.row(ix, row, within, rail, cx)),
            }
        }
        rows.extend(self.apps(rail, cx));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("conversations")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .px_2()
                            .pb_4()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(rows),
                    ),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .into_any_element()
    }

    // --- Around it ---------------------------------------------------------------------------

    fn header(&self, rail: bool, cx: &Context<Self>) -> AnyElement {
        let (tone, says) = match self.chat.read(cx).status() {
            Status::Open => (theme::ONLINE, "Connected"),
            Status::Connecting => (theme::WARNING, "Connecting…"),
            Status::Reconnecting => (theme::WARNING, "Reconnecting…"),
        };
        let logo = img(LOGO).size(px(40.)).flex_none();
        let unseen = self.chat.read(cx).store.bell.unread();
        let bell = icon_button("bell", Icon::Bell, 17.)
            .relative()
            .tooltip(tip("Notifications".into()))
            .children((unseen > 0).then(|| {
                div()
                    .absolute()
                    .top(px(0.))
                    .right(px(0.))
                    .min_w(px(15.))
                    .px(px(3.))
                    .flex()
                    .justify_center()
                    .rounded_full()
                    .bg(color(theme::DANGER))
                    .text_size(px(10.))
                    .line_height(px(15.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color(theme::ON_COLOR))
                    .child(count(unseen as u32))
            }))
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                this.open_panel(Panel::Bell(event.position()), cx)
            }));
        let (fold, fold_says) = match rail {
            true => (Icon::PanelOpen, "Expand (Ctrl B)"),
            false => (Icon::PanelClose, "Collapse (Ctrl B)"),
        };
        let fold = icon_button("fold", fold, 17.)
            .tooltip(tip(fold_says.into()))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_rail(cx)));
        let bar = div()
            .flex_none()
            .py_3()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(color(theme::BORDER));
        if rail {
            let logo = div()
                .id("logo")
                .relative()
                .tooltip(tip(format!("MindfulTech · {says}").into()))
                .child(logo)
                .child(
                    div()
                        .absolute()
                        .bottom(px(-2.))
                        .right(px(-2.))
                        .size(px(12.))
                        .rounded_full()
                        .border_2()
                        .border_color(color(theme::SIDEBAR))
                        .bg(color(tone)),
                );
            return bar
                .flex_col()
                .gap_2()
                .child(logo)
                .child(bell)
                .child(fold)
                .into_any_element();
        }
        bar.px_4()
            .gap_3()
            .child(logo)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(16.))
                            .line_height(px(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(theme::TEXT))
                            .child("MindfulTech"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(color(theme::MUTED))
                            .child(div().size_2().rounded_full().bg(color(tone)))
                            .child(says),
                    ),
            )
            .child(div().flex().gap_2().child(bell).child(fold))
            .into_any_element()
    }

    fn search(&self, rail: bool, cx: &Context<Self>) -> AnyElement {
        let search = cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Search));
        if rail {
            return div()
                .flex_none()
                .pt_3()
                .flex()
                .justify_center()
                .child(
                    icon_button("search", Icon::Search, 17.)
                        .tooltip(tip("Search… (Ctrl K)".into()))
                        .on_click(search),
                )
                .into_any_element();
        }
        div()
            .flex_none()
            .px_3()
            .pt_3()
            .child(
                div()
                    .id("search")
                    .h(px(34.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .bg(tint(theme::TEXT, 0.05))
                    .cursor_pointer()
                    .text_color(color(theme::MUTED))
                    .hover(|s| s.border_color(color(theme::ACCENT)))
                    .child(icon(Icon::Search, 15.))
                    .child(div().flex_1().child("Search…"))
                    .child(
                        div()
                            .px_1()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(color(theme::BORDER))
                            .font_family(super::MONO)
                            .text_size(px(10.))
                            .line_height(px(16.))
                            .child("Ctrl K"),
                    )
                    .on_click(search),
            )
            .into_any_element()
    }

    fn footer(&self, rail: bool, cx: &Context<Self>) -> AnyElement {
        let email = self.chat.read(cx).store.me().email.clone();
        let light = theme::is_light();
        type OnClick =
            fn(&mut SidebarView, &gpui::ClickEvent, &mut Window, &mut Context<SidebarView>);
        let settings: OnClick = |_, _, _, cx| cx.emit(SidebarEvent::Preferences);
        let leave: OnClick =
            |this, event, _, cx| this.open_panel(Panel::Leave(event.position()), cx);
        let theme_button = icon_button("theme", if light { Icon::Moon } else { Icon::Sun }, 17.)
            .tooltip(tip(if light { "Dark theme" } else { "Light theme" }.into()))
            .on_click(cx.listener(|_, _, _, cx| {
                Settings::change(cx, |s| s.light = !s.light);
                theme::install(cx.global::<Settings>().light, cx);
                cx.refresh_windows();
            }));
        let gear = icon_button("settings", Icon::Settings, 17.)
            .tooltip(tip("Settings".into()))
            .on_click(cx.listener(settings));
        let bar = div()
            .flex_none()
            .py_3()
            .flex()
            .items_center()
            .gap_2()
            .border_t_1()
            .border_color(color(theme::BORDER));
        if rail {
            return bar
                .flex_col()
                .child(avatar(&self.name, true, 28.))
                .child(gear)
                .into_any_element();
        }
        bar.px_3()
            .child(
                div()
                    .id("profile")
                    .flex_1()
                    .min_w_0()
                    .p_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(color(theme::HOVER)))
                    .on_click(cx.listener(settings))
                    .child(avatar(&self.name, true, 24.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .line_height(px(18.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(color(theme::TEXT))
                                    .child(self.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(color(theme::MUTED))
                                    .child(email),
                            ),
                    ),
            )
            .child(theme_button)
            .child(gear)
            .child(
                icon_button("sign-out", Icon::LogOut, 17.)
                    .tooltip(tip("Sign out".into()))
                    .on_click(cx.listener(leave)),
            )
            .into_any_element()
    }

    // --- What opens over it --------------------------------------------------------------------

    fn panel(&self, cx: &Context<Self>) -> Option<AnyElement> {
        // Beside what opened it, and not over it.
        let (at, corner, away, content) = match self.panel.as_ref()? {
            Panel::Row { channel_id, at } => {
                (*at, Anchor::TopLeft, 0., self.options(channel_id, cx)?)
            }
            Panel::Bell(at) => (*at, Anchor::TopLeft, 20., self.bell(cx)),
            Panel::Leave(at) => (*at, Anchor::BottomLeft, -24., self.leave(cx)),
        };
        let close = cx.listener(|this, _, _, cx| {
            this.closed = this.panel.take().map(|panel| (panel, Instant::now()));
            cx.notify();
        });
        Some(
            deferred(
                anchored()
                    .position(at + point(px(0.), px(away)))
                    .anchor(corner)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .occlude()
                            .on_mouse_down_out(close)
                            .rounded_lg()
                            .border_1()
                            .border_color(color(theme::BORDER))
                            .bg(color(theme::RAISED))
                            .shadow_lg()
                            .child(content),
                    ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn bell(&self, cx: &Context<Self>) -> AnyElement {
        let bell = &self.chat.read(cx).store.bell;
        let list = bell.all().iter().enumerate().map(|(ix, kept)| {
            let alert = kept.alert.clone();
            let new = self.fresh.contains(&kept.at);
            let glyph = match alert.kind {
                AlertKind::Message => Icon::Message,
                AlertKind::Task => Icon::Kanban,
                AlertKind::Calendar => Icon::Calendar,
                AlertKind::Music => Icon::Music,
            };
            div()
                .id(("alert", ix))
                .px_3()
                .py_2()
                .flex()
                .gap_2()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(icon(glyph, 15.).mt(px(3.)).text_color(color(theme::ACCENT)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(alert.title.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(color(theme::MUTED))
                                .child(alert.body.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(color(theme::MUTED))
                        .child(when::short(kept.at)),
                )
                .children(new.then(|| {
                    div()
                        .flex_none()
                        .mt(px(6.))
                        .size_2()
                        .rounded_full()
                        .bg(color(theme::DANGER))
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_panel(cx);
                    this.follow(&alert, cx);
                }))
        });
        div()
            .w(px(320.))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(color(theme::BORDER))
                    .flex()
                    .items_center()
                    .justify_between()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Notifications")
                    .children((!bell.all().is_empty()).then(|| {
                        div()
                            .id("clear-bell")
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(color(theme::ACCENT))
                            .hover(|s| s.text_color(color(theme::STRONG)))
                            .child("Clear all")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.chat.update(cx, |chat, cx| chat.clear_bell(cx));
                            }))
                    })),
            )
            .child(match bell.all().is_empty() {
                true => div()
                    .px_3()
                    .py_4()
                    .text_color(color(theme::MUTED))
                    .child("Nothing new. DMs, @mentions and board activity show up here.")
                    .into_any_element(),
                false => div()
                    .id("alerts")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .children(list)
                    .into_any_element(),
            })
            .into_any_element()
    }

    fn leave(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .w(px(200.))
            .p_1()
            .child(
                entry("sign-out-yes", Icon::LogOut, "Sign out")
                    .text_color(color(theme::DANGER))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_panel(cx);
                        this.chat.update(cx, |_, cx| cx.emit(ChatEvent::SignOut));
                    })),
            )
            .into_any_element()
    }

    /// What can be done with a conversation.
    fn options(&self, channel_id: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let RowOptions {
            pinned,
            up,
            down,
            status,
            priority: level,
            section,
            edits,
            sets_up,
            archives,
            deletes,
            invites,
        } = self.chat.read(cx).store.row_options(channel_id)?;
        let store = &self.chat.read(cx).store;
        let archived = store.channel(channel_id).is_some_and(|c| c.archived);
        let dm = store.is_dm(channel_id);
        let form = |id: &'static str, glyph: Icon, label: &'static str, form: Form| {
            entry(id, glyph, label).on_click(cx.listener(move |this, _, _, cx| {
                this.close_panel(cx);
                cx.emit(SidebarEvent::Form(form.clone()));
            }))
        };
        let of = |make: fn(String) -> Form| make(channel_id.to_owned());
        let id = channel_id.to_owned();
        let pin = entry(
            "pin",
            if pinned { Icon::PinOff } else { Icon::Pin },
            if pinned { "Unpin" } else { "Pin to the top" },
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.close_panel(cx);
            this.chat
                .update(cx, |chat, cx| chat.pin_chat(&id, !pinned, cx));
        }));
        let to = |id: &'static str, glyph: Icon, target: String| {
            let from = channel_id.to_owned();
            choice(id, false)
                .child(icon(glyph, 14.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_panel(cx);
                    this.chat
                        .update(cx, |chat, cx| chat.move_channel(&from, &target, cx));
                }))
        };
        let set = |button: Stateful<Div>, change: ChannelChange| {
            let id = channel_id.to_owned();
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.close_panel(cx);
                let change = change.clone();
                this.chat
                    .update(cx, |chat, cx| chat.change_channel(&id, change, cx));
            }))
        };
        let order = (up.is_some() || down.is_some()).then(|| {
            group("Order")
                .children(up.map(|target| to("up", Icon::ChevronUp, target)))
                .children(down.map(|target| to("down", Icon::ChevronDown, target)))
        });
        let priorities = level.map(|now| {
            let change = |level| ChannelChange {
                priority: Some(level),
                ..Default::default()
            };
            group("Priority")
                .children(PRIORITIES.map(|(level, text, tone)| {
                    let button = choice(text, now == level)
                        .text_color(color(tone))
                        .child(text);
                    set(button, change(level))
                }))
                .children((now > 0).then(|| {
                    let button = choice("no-priority", false).child(icon(Icon::Close, 13.));
                    set(button, change(0))
                }))
        });
        let statuses = status.map(|now| {
            let all = [
                (ProjectStatus::Active, "Active"),
                (ProjectStatus::Standby, "Standby"),
                (ProjectStatus::Completed, "Completed"),
            ];
            group("Status").children(all.map(|(status, text)| {
                let change = ChannelChange {
                    project_status: Some(status),
                    ..Default::default()
                };
                set(choice(text, now == status).child(text), change)
            }))
        });
        let sections = section.map(|now| {
            let from_marketing = now == Section::Marketing;
            let all = [
                (Section::Channels, "Channels"),
                (Section::Knowledge, "Knowledge"),
                (Section::Marketing, "Marketing"),
            ];
            group("Section").children(all.map(|(section, text)| {
                let change = match section {
                    Section::Marketing => ChannelChange {
                        marketing: Some(true),
                        ..Default::default()
                    },
                    _ => ChannelChange {
                        marketing: from_marketing.then_some(false),
                        informational: Some(section == Section::Knowledge),
                        ..Default::default()
                    },
                };
                set(choice(text, now == section).child(text), change)
            }))
        });
        let url = format!("{}/app/{channel_id}", super::SITE);
        Some(
            div()
                .w(px(270.))
                .p_1()
                .child(pin)
                .children(order)
                .children(priorities)
                .children(statuses)
                .children(sections)
                .children(edits.then(|| form("edit", Icon::Pencil, "Edit channel", of(Form::Edit))))
                .children((sets_up && !edits).then(|| {
                    form(
                        "set-up",
                        Icon::Kanban,
                        "Turn on Task Manager",
                        of(Form::SetUp),
                    )
                }))
                .children(
                    invites
                        .then(|| form("invite", Icon::UserPlus, "Invite people", of(Form::Invite))),
                )
                .children(archives.then(|| {
                    let label = match archived {
                        true => "Restore channel",
                        false => "Archive channel",
                    };
                    form("archive", Icon::Archive, label, of(Form::Archive))
                }))
                .children(deletes.then(|| {
                    let label = match dm {
                        true => "Delete conversation",
                        false => "Delete channel",
                    };
                    form("delete", Icon::Trash, label, of(Form::Delete))
                        .text_color(color(theme::DANGER))
                }))
                .child(
                    entry("in-browser", Icon::Link, "Open in browser").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.close_panel(cx);
                            open_link(&url, cx);
                        },
                    )),
                )
                .into_any_element(),
        )
    }
}

fn entry(id: &'static str, glyph: Icon, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .px_2()
        .flex()
        .items_center()
        .gap_2()
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(color(theme::HOVER)))
        .child(icon(glyph, 15.))
        .child(label)
}

/// A row of choices of one thing.
fn group(title: &'static str) -> Div {
    div()
        .px_2()
        .py(px(5.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(
            div()
                .w_full()
                .text_size(px(11.))
                .text_color(color(theme::MUTED))
                .child(title),
        )
}

fn choice(id: &'static str, current: bool) -> Stateful<Div> {
    let button = div()
        .id(id)
        .px_2()
        .h(px(24.))
        .flex()
        .items_center()
        .rounded_md()
        .border_1()
        .border_color(color(if current {
            theme::ACCENT
        } else {
            theme::BORDER
        }))
        .cursor_pointer()
        .text_size(px(12.));
    match current {
        true => button.bg(tint(theme::PRIMARY, 0.2)),
        false => button.hover(|s| s.bg(color(theme::HOVER))),
    }
}

impl Render for SidebarView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rail = cx.global::<Settings>().rail;
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(color(theme::SIDEBAR))
            .border_r_1()
            .border_color(color(theme::BORDER))
            .child(self.header(rail, cx))
            .child(self.search(rail, cx))
            .child(self.list(rail, cx))
            .child(self.footer(rail, cx))
            .children(self.panel(cx))
            .child(Cover::while_drawn("sidebar", self.panel.is_some()))
    }
}
