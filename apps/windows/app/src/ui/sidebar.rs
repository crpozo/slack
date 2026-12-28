use std::ops::Range;

use gpui::{
    Context, Entity, EventEmitter, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, px, uniform_list,
};
use slack_core::store::SidebarRow;

use crate::chat::{Chat, ChatEvent};
use crate::settings::Settings;
use crate::theme::{self, color};

pub enum SidebarEvent {
    /// To look for a conversation, a person or a message.
    Search,
}

pub struct SidebarView {
    chat: Entity<Chat>,
    rows: Vec<SidebarRow>,
    settings: bool,
    _events: Subscription,
}

impl EventEmitter<SidebarEvent> for SidebarView {}

impl SidebarView {
    pub fn new(chat: Entity<Chat>, cx: &mut Context<Self>) -> Self {
        let _events = cx.subscribe(&chat, |this, chat, event, cx| {
            if !matches!(event, ChatEvent::Sidebar) {
                return;
            }
            // Much of what happens (someone else's reactions, their presence) leaves the
            // list as it was: then there is nothing to draw.
            let rows = chat.read(cx).store.sidebar();
            if rows != this.rows {
                this.rows = rows;
                cx.notify();
            }
        });
        let rows = chat.read(cx).store.sidebar();
        Self {
            chat,
            rows,
            settings: false,
            _events,
        }
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        range
            .filter_map(|ix| Some((ix, self.rows.get(ix)?)))
            .map(|(ix, row)| match row {
                SidebarRow::Section(title) => div()
                    .h(px(30.))
                    .px_4()
                    .flex()
                    .items_end()
                    .pb_1()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(theme::MUTED))
                    .child(*title)
                    .into_any_element(),
                SidebarRow::Conversation {
                    channel_id,
                    label,
                    dm,
                    private,
                    online,
                    unread,
                    active,
                } => {
                    let bright = *active || *unread > 0;
                    let id = channel_id.clone();
                    let mark = match (dm, private) {
                        (true, _) => {
                            let dot = div().size(px(8.)).rounded_full().border_1();
                            match online {
                                true => dot
                                    .bg(color(theme::ONLINE))
                                    .border_color(color(theme::ONLINE)),
                                false => dot.border_color(color(theme::MUTED)),
                            }
                        }
                        (_, true) => div().text_size(px(11.)).child("🔒"),
                        _ => div().child("#"),
                    };
                    let row = div()
                        .id(ix)
                        .h(px(30.))
                        .w_full()
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_md()
                        .cursor_pointer()
                        .text_color(color(if bright { theme::STRONG } else { theme::MUTED }))
                        .hover(|s| s.bg(color(theme::HOVER)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.chat.update(cx, |chat, cx| chat.open(&id, cx));
                        }))
                        .child(
                            div()
                                .w(px(16.))
                                .flex_none()
                                .flex()
                                .justify_center()
                                .child(mark),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()));
                    let row = match active {
                        true => row.bg(color(theme::RAISED)),
                        false => row,
                    };
                    let row = row.children((*unread > 0).then(|| {
                        let count = match unread {
                            100.. => "99+".to_owned(),
                            n => n.to_string(),
                        };
                        div()
                            .flex_none()
                            .px(px(6.))
                            .rounded_full()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .bg(color(if *dm { theme::DANGER } else { theme::ACCENT }))
                            .text_color(color(theme::ON_ACCENT))
                            .child(count)
                    }));
                    div().w_full().px_2().child(row).into_any_element()
                }
            })
            .collect()
    }
}

impl SidebarView {
    fn settings(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let settings = cx.global::<Settings>();
        let row = |id: &'static str, label: String| {
            div()
                .id(id)
                .px_4()
                .py_1()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(label)
        };
        let check = |on: bool| if on { "☑" } else { "☐" };
        div()
            .flex_none()
            .py_2()
            .border_t_1()
            .border_color(color(theme::BORDER))
            .text_sm()
            .child(
                row("sounds", format!("{} Sounds", check(settings.sounds))).on_click(cx.listener(
                    |_, _, _, cx| {
                        Settings::change(cx, |s| s.sounds = !s.sounds);
                        cx.notify();
                    },
                )),
            )
            .child(
                row(
                    "notifications",
                    format!("{} Notifications", check(settings.notifications)),
                )
                .on_click(cx.listener(|_, _, _, cx| {
                    Settings::change(cx, |s| s.notifications = !s.notifications);
                    cx.notify();
                })),
            )
            .child(
                row("sign-out", "Sign out".into()).on_click(cx.listener(|this, _, _, cx| {
                    this.settings = false;
                    this.chat.update(cx, |_, cx| cx.emit(ChatEvent::SignOut));
                })),
            )
            .child(
                div()
                    .px_4()
                    .pt_1()
                    .text_size(px(12.))
                    .text_color(color(theme::MUTED))
                    .child(concat!("Version ", env!("CARGO_PKG_VERSION"))),
            )
    }
}

impl Render for SidebarView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = &self.chat.read(cx).store;
        let me = store.name_of(&store.me().user_id);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(color(theme::SIDEBAR))
            .border_r_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .h(px(52.))
                    .flex_none()
                    .px_4()
                    .flex()
                    .items_center()
                    .font_weight(FontWeight::BOLD)
                    .text_color(color(theme::STRONG))
                    .child(div().flex_1().child("MindfulTech"))
                    .child(
                        div()
                            .id("search")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .text_sm()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(color(theme::MUTED))
                            .hover(|s| s.bg(color(theme::HOVER)))
                            .child("Search  Ctrl K")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Search))),
                    ),
            )
            .child(
                uniform_list("conversations", self.rows.len(), cx.processor(Self::rows))
                    .flex_1()
                    .min_h_0()
                    .pb_2(),
            )
            .children(self.settings.then(|| self.settings(cx)))
            .child(
                div()
                    .h(px(44.))
                    .flex_none()
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_t_1()
                    .border_color(color(theme::BORDER))
                    .text_sm()
                    .child(div().flex_1().min_w_0().truncate().child(me))
                    .child(
                        div()
                            .id("settings")
                            .flex_none()
                            .cursor_pointer()
                            .text_color(color(theme::MUTED))
                            .hover(|s| s.text_color(color(theme::STRONG)))
                            .child("Settings")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings = !this.settings;
                                cx.notify();
                            })),
                    ),
            )
    }
}
