//! AI News (`/app/news`): the stories of the day and the morning's analysis of them, as a
//! newspaper, with its audio, the posts of the accounts it follows and a chat about all of it.
//! The web's `NewsView.tsx`.

mod audio;
mod chat;
mod paper;
mod picture;
mod posts;
mod today;

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels,
    Render, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, canvas, container_query, div, point, px, rgba,
};
use slack_core::apps::news::{
    self, Account, ClaudeAlert, LOCAL_TIME, Post, Story, date_label, progress, step,
};
use slack_core::dates::now_ms;

pub use audio::{NewsAudio, NewsEvent};

use super::{AppEvent, Host, Page};
use crate::assets::{Icon, icon};
use crate::settings::Settings;
use crate::theme::{self, color, tint};
use crate::ui::{kit, tip, when};
use chat::NewsChat;
use today::Today;

/// From this width of the window the chat has a place beside the news; before, it opens over
/// them.
const WIDE: f32 = 1280.;
const CHAT: f32 = 400.;
/// The paper isn't wider than this, however large the window.
const PAPER: f32 = 1680.;
/// How tall the tabs are.
const TABS: f32 = 44.;

/// A page of the paper.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Top,
    Impact,
    Trends,
    Deep,
    Watch,
    More,
    /// Of an account, by its key.
    Account(String),
    Sources,
}

pub struct News {
    host: Host,
    audio: Entity<NewsAudio>,
    today: Entity<Today>,
    /// What is made of the stories, each time they change.
    top: Vec<Story>,
    more: Vec<Story>,
    alert: Option<ClaudeAlert>,
    /// The part that was chosen. The first one until then, or if it is no longer there.
    part: Option<Part>,
    /// The posts whose text is shown whole.
    unfolded: HashSet<String>,
    chat: Option<(Entity<NewsChat>, Subscription)>,
    /// The chat is over the page.
    sheet: bool,
    scroll: ScrollHandle,
    /// How tall is what goes above the tabs.
    above: Rc<Cell<Pixels>>,
    /// The seconds of an analysis being written.
    _clock: Option<Task<()>>,
    _events: [Subscription; 3],
}

impl EventEmitter<AppEvent> for News {}

impl Page for News {
    fn reconnected(&mut self, cx: &mut Context<Self>) {
        self.today.update(cx, |today, cx| today.load(cx));
    }

    fn dismiss(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = std::mem::take(&mut self.sheet);
        if open {
            cx.notify();
        }
        open
    }
}

impl News {
    pub fn new(audio: Entity<NewsAudio>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let (host, today) = {
            let audio = audio.read(cx);
            (audio.host.clone(), audio.today.clone())
        };
        let _events = [
            cx.observe(&today, |this, _, cx| this.changed(cx)),
            cx.observe(&audio, |_, _, cx| cx.notify()),
            cx.observe(&host.images, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            host,
            audio,
            today,
            top: Vec::new(),
            more: Vec::new(),
            alert: None,
            part: None,
            unfolded: HashSet::new(),
            chat: None,
            sheet: false,
            scroll: ScrollHandle::new(),
            above: Rc::default(),
            _clock: None,
            _events,
        };
        this.today.update(cx, |today, cx| today.load(cx));
        this.changed(cx);
        this
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        let today = self.today.read(cx);
        let insights = today.insights.as_ref();
        let articles = today.news.as_ref().map(|it| it.articles.as_slice());
        let articles = articles.unwrap_or_default();
        let (top, more) = news::dashboard(insights, articles);
        let told = insights.and_then(|it| it.claude_alert.clone());
        let alert = news::pick_alert(told, news::alert_of(articles));
        let writing = today.writing.is_some();
        (self.top, self.more, self.alert) = (top, more, alert);
        if writing != self._clock.is_some() {
            self._clock = writing.then(|| Self::count(cx));
        }
        cx.notify();
    }

    /// Draws the page every second, for whoever is looking.
    fn count(cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let drawn = this.update(cx, |this, cx| {
                    if this.host.chat.read(cx).is_active() {
                        cx.notify();
                    }
                });
                if drawn.is_err() {
                    break;
                }
            }
        })
    }

    fn pick(&mut self, part: Part, cx: &mut Context<Self>) {
        self.part = Some(part);
        // From far down another one, this one starts at its top, just under the tabs.
        let top = -self.above.get();
        if self.scroll.offset().y < top {
            self.scroll.set_offset(point(px(0.), top));
        }
        cx.notify();
    }

    fn unfold(&mut self, post_id: &str, cx: &mut Context<Self>) {
        if !self.unfolded.remove(post_id) {
            self.unfolded.insert(post_id.to_owned());
        }
        cx.notify();
    }

    /// Beside the news it stays open the next time; over them, it doesn't.
    fn show_chat(&mut self, on: bool, wide: bool, cx: &mut Context<Self>) {
        match wide {
            true => Settings::change(cx, |s| s.news_chat = on),
            false => self.sheet = on,
        }
        cx.notify();
    }

    /// `None`: there is none on screen, and it is freed.
    fn chat(
        &mut self,
        on: bool,
        wide: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<NewsChat>> {
        if !on {
            self.chat = None;
            return None;
        }
        if self.chat.is_none() {
            let today = self.today.clone();
            let chat = cx.new(|cx| NewsChat::new(today, window, cx));
            if !wide {
                chat.update(cx, |chat, cx| chat.focus(window, cx));
            }
            let events = cx.subscribe_in(&chat, window, |this, _, event, window, cx| {
                if matches!(event, AppEvent::Close) {
                    let wide = window.viewport_size().width >= px(WIDE);
                    this.show_chat(false, wide, cx);
                }
            });
            self.chat = Some((chat, events));
        }
        self.chat.as_ref().map(|(chat, _)| chat.clone())
    }

    // --- The parts -----------------------------------------------------------------------

    fn parts(&self, accounts: &[Account], cx: &Context<Self>) -> Vec<(Part, SharedString)> {
        let today = self.today.read(cx);
        let insights = today.insights.as_ref();
        let has = |what: fn(&news::Insights) -> bool| insights.is_some_and(what);
        let sources = today.news.as_ref().is_some_and(|it| !it.sources.is_empty());
        let mut parts = vec![
            (!self.top.is_empty(), Part::Top, "Lo esencial"),
            (true, Part::Impact, "Para MindfulTech"),
            (has(|it| !it.trends.is_empty()), Part::Trends, "Tendencias"),
            (has(|it| it.deep_dive.is_some()), Part::Deep, "A fondo"),
            (
                has(|it| !it.watchlist.is_empty()),
                Part::Watch,
                "Seguir de cerca",
            ),
            (!self.more.is_empty(), Part::More, "Más historias"),
        ]
        .into_iter()
        .filter(|(there, ..)| *there)
        .map(|(_, part, name)| (part, SharedString::new_static(name)))
        .collect::<Vec<_>>();
        parts.extend(accounts.iter().map(|it| {
            let name: SharedString = it.display_name.clone().into();
            (Part::Account(it.key.clone()), name)
        }));
        if sources {
            parts.push((Part::Sources, "Fuentes".into()));
        }
        parts
    }

    fn tabs(
        &self,
        id: &'static str,
        parts: &[(Part, SharedString)],
        current: &Part,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let tabs = parts.iter().enumerate().map(|(ix, (part, name))| {
            let picked = part.clone();
            let tab = div()
                .id(("part", ix))
                .flex_none()
                .h_full()
                .flex()
                .items_center()
                .border_b_2()
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .child(name.clone())
                .on_click(cx.listener(move |this, _, _, cx| this.pick(picked.clone(), cx)));
            match part == current {
                true => tab.border_color(color(theme::PRIMARY)),
                false => tab
                    .border_color(tint(theme::PRIMARY, 0.))
                    .text_color(color(theme::MUTED))
                    .hover(|s| s.text_color(color(theme::TEXT))),
            }
        });
        div()
            .id(id)
            .w_full()
            .h(px(TABS))
            .flex()
            .gap(px(24.))
            .overflow_x_scroll()
            .border_b_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::BACKGROUND))
            .children(tabs)
    }

    fn content(
        &self,
        part: &Part,
        accounts: &[Account],
        failed: bool,
        width: f32,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let today = self.today.read(cx);
        let insights = today.insights.as_ref();
        let (now, images) = (now_ms(), &self.host.images);
        match part {
            Part::Top => paper::top(&self.top, now, width, images, cx),
            Part::Impact => {
                let takeaways = insights.map(|it| it.takeaways.as_slice());
                let takeaways = takeaways.unwrap_or_default();
                Some(paper::impact(takeaways, self.no_analysis(cx), width))
            }
            Part::Trends => insights.map(|it| paper::trends(&it.trends, width)),
            Part::Deep => insights
                .and_then(|it| it.deep_dive.as_ref())
                .map(|it| paper::deep(it, width)),
            Part::Watch => insights.map(|it| paper::watch(&it.watchlist, width)),
            Part::More => Some(paper::more(&self.more, now, width, images, cx)),
            Part::Account(key) => {
                let account = accounts.iter().find(|it| it.key == *key)?;
                let posts = today.social.iter().flat_map(|it| &it.posts);
                let posts: Vec<&Post> = posts.filter(|it| it.source_key == *key).collect();
                let open = &self.unfolded;
                Some(posts::page(
                    account, &posts, failed, open, width, images, cx,
                ))
            }
            Part::Sources => today
                .news
                .as_ref()
                .map(|it| paper::sources(&it.sources, width)),
        }
    }

    /// Before the first analysis, while one is being written, or when it didn't come.
    fn no_analysis(&self, cx: &Context<Self>) -> Div {
        let today = self.today.read(cx);
        let error = today.insights_error.as_ref();
        let error = error.filter(|_| today.insights.is_none() && !today.insights_loading);
        let text: String = match error {
            _ if today.writing.is_some() => {
                "Leyendo las historias de hoy y escribiendo el análisis: cerca de medio minuto."
                    .into()
            }
            Some(error) => format!("No se pudo cargar el análisis: {error}"),
            None if today.insights_loading => "Cargando el análisis…".into(),
            None => format!(
                "Aún no hay análisis. Llega cada mañana a las {LOCAL_TIME}, o pulsa Refresh news \
                 para pedirlo ahora."
            ),
        };
        let again = error.map(|_| {
            kit::link("retry-analysis", "Reintentar")
                .underline()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.today
                        .update(cx, |today, cx| today.load_insights(true, cx))
                }))
        });
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(kit::muted(text))
            .children(again)
    }

    // --- Above the parts -------------------------------------------------------------------

    fn masthead(&self, wide: bool, cx: &Context<Self>) -> Div {
        let today = self.today.read(cx);
        let insights = today.insights.as_ref();
        let count = today.story_count();
        let unit = if count == 1 { "historia" } else { "historias" };
        let mut line = date_label(insights.map(|it| it.day.as_str()), now_ms());
        if let Some(insights) = insights {
            let time = when::time_of(insights.generated_at);
            // "6:02"
            let time = time.strip_prefix('0').unwrap_or(&time);
            line = format!("{line}  ·  Actualizado {time}");
        }
        let about = div()
            .flex()
            .flex_wrap()
            .gap_x(px(7.))
            .child(paper::meta(&format!(
                "{line}  ·  Resumido por IA a partir de"
            )))
            .child(paper::meta(&format!("{count} {unit}")).text_color(color(theme::TEXT)));
        let audio = match insights.and_then(|it| it.audio.as_ref()) {
            Some(audio) => Some(audio::bar(&self.audio, audio, cx)),
            None if today.audio_pending => Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(Icon::Headphones, 14.).text_color(color(theme::ACCENT)))
                    .child(paper::meta("Preparando el resumen en audio…")),
            ),
            None => None,
        };
        let open = cx.global::<Settings>().news_chat;
        let chat = wide.then(|| {
            let says = match open {
                true => "Cerrar el chat",
                false => "Abrir el chat con la IA",
            };
            let button = pill("news-chat", Icon::Sparkles, "Pregunta a la IA", theme::TEXT)
                .border_1()
                .hover(|s| s.bg(tint(theme::TEXT, 0.06)))
                .tooltip(tip(says.into()))
                .on_click(cx.listener(move |this, _, _, cx| this.show_chat(!open, true, cx)));
            match open {
                true => button
                    .border_color(color(theme::PRIMARY))
                    .bg(tint(theme::PRIMARY, 0.15)),
                false => button.border_color(tint(theme::TEXT, 0.7)),
            }
        });
        let busy = today.news_loading || today.writing.is_some();
        let label = if busy { "Actualizando…" } else { "Refresh" };
        let refresh = pill("refresh-news", Icon::Refresh, label, theme::BACKGROUND)
            .bg(color(theme::TEXT))
            .tooltip(tip("Read the latest stories from every source now".into()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !busy {
                    this.today.update(cx, |today, cx| today.refresh(cx));
                }
            }));
        let above = self.above.clone();
        div()
            .relative()
            .w_full()
            .pt(px(32.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(22.))
            .child(
                canvas(
                    move |bounds, _, _| above.set(bounds.size.height),
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .justify_between()
                    .gap_x(px(24.))
                    .gap_y(px(16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(320.))
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(paper::serif("AI News", 52.).font_weight(FontWeight::SEMIBOLD))
                            .child(about)
                            .children(audio),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_2()
                            .children(chat)
                            .child(kit::off_if(busy, refresh)),
                    ),
            )
            .children(self.new_claude(cx))
    }

    fn new_claude(&self, cx: &Context<Self>) -> Option<Div> {
        let alert = self.alert.as_ref()?;
        let key = alert.key();
        if cx.global::<Settings>().news_alert.as_ref() == Some(&key) {
            return None;
        }
        let close = cx.listener(move |_, _: &gpui::ClickEvent, _, cx| {
            Settings::change(cx, |s| s.news_alert = Some(key.clone()));
            cx.notify();
        });
        Some(paper::alert(alert, close))
    }

    /// Under the tabs: that the stories aren't the newest, and what became of the analysis that
    /// was asked for.
    fn banner(&self, cx: &Context<Self>) -> Option<Div> {
        let today = self.today.read(cx);
        let stale = today.news.as_ref().is_some_and(|it| it.stale);
        let old = match (&today.news_error, stale) {
            (_, true) => Some(
                "The news sources couldn't be reached just now: these are the latest stories we \
                 had."
                    .to_owned(),
            ),
            (Some(error), false) => Some(format!("Couldn't refresh: {error}")),
            (None, false) => None,
        };
        let failed = today.write_error.clone();
        let writing = today.writing.map(being_written);
        if old.is_none() && failed.is_none() && writing.is_none() {
            return None;
        }
        let notice = |text: String| posts::notice().child(text);
        Some(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_3()
                .children(old.map(notice))
                .children(failed.filter(|_| writing.is_none()).map(notice))
                .children(writing),
        )
    }

    // --- The whole ---------------------------------------------------------------------------

    /// All of it but the chat, with `width` for it.
    fn paper(&self, width: f32, wide: bool, cx: &Context<Self>) -> AnyElement {
        let side = if width >= 640. { 32. } else { 16. };
        let inner = width.min(PAPER) - 2. * side;
        let framed = || {
            div()
                .w_full()
                .max_w(px(PAPER))
                .mx_auto()
                .px(px(side))
                .flex()
                .flex_col()
        };
        let today = self.today.read(cx);
        let nothing = match (&today.news, &today.news_error) {
            (None, Some(error)) if !today.news_loading => Some(self.no_news(error.clone(), cx)),
            (None, _) => Some(skeletons()),
            // Rather than the stories as they came, to change them a moment later.
            _ if today.insights.is_none() && today.insights_loading => Some(skeletons()),
            _ if !today.has_any() => Some(
                kit::muted("No stories right now. Check back in a little while.")
                    .pt(px(48.))
                    .text_center(),
            ),
            _ => None,
        };
        if let Some(nothing) = nothing {
            let content = framed().py(px(40.)).child(nothing);
            return kit::scrolls("news", &self.scroll, content).into_any_element();
        }

        let (accounts, failed) = today.accounts();
        let parts = self.parts(&accounts, cx);
        let chosen = self.part.as_ref();
        let chosen = chosen.filter(|it| parts.iter().any(|(part, _)| part == *it));
        let first = parts.first().map(|(part, _)| part);
        let current = chosen.or(first).cloned().unwrap_or(Part::Impact);
        let foot = kit::muted(
            "Los titulares y resúmenes de “Lo esencial” los escribe la IA: confirma los datos en \
             cada artículo. Historias e imágenes de sus medios; cada una abre en su sitio.",
        )
        .w_full()
        .mt(px(20.))
        .pt(px(20.))
        .border_t_1()
        .border_color(color(theme::BORDER))
        .text_center()
        .font_family(crate::ui::MONO)
        .text_size(px(11.))
        .line_height(px(18.));
        let content = framed()
            .pb(px(72.))
            .child(self.masthead(wide, cx))
            .child(self.tabs("parts", &parts, &current, cx))
            .child(
                div()
                    .w_full()
                    .pt(px(28.))
                    .flex()
                    .flex_col()
                    .gap(px(28.))
                    .children(self.banner(cx))
                    .children(self.content(&current, &accounts, failed, inner, cx))
                    .child(foot),
            );
        // The same tabs, held at the top while theirs are out of sight. It is known once the
        // page has its place: a shorter one may have moved.
        let held = framed().child(self.tabs("held-parts", &parts, &current, cx));
        let held = div()
            // Without covering the scrollbar.
            .w(px(width - 16.))
            .overflow_hidden()
            .occlude()
            .bg(color(theme::BACKGROUND))
            .child(div().w(px(width)).child(held));
        let (scroll, above) = (self.scroll.clone(), self.above.clone());
        let held = container_query(move |_, _, _| match scroll.offset().y < -above.get() {
            true => held,
            false => div(),
        });
        kit::scrolls("news", &self.scroll, content)
            .child(held.absolute().top_0().left_0().h(px(TABS)))
            .into_any_element()
    }

    fn no_news(&self, error: String, cx: &Context<Self>) -> Div {
        div()
            .w_full()
            .pt(px(24.))
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .text_center()
            .child(div().text_size(px(30.)).line_height(px(38.)).child("📡"))
            .child(kit::title("Couldn't load the news"))
            .child(kit::muted(error))
            .child(
                kit::primary("retry-news", "Try again")
                    .mt_2()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.today.update(cx, |today, cx| today.load_news(true, cx))
                    })),
            )
    }

    /// Where the chat has no place beside the news.
    fn launcher(&self, cx: &Context<Self>) -> Stateful<Div> {
        let said = self.today.read(cx).said.len();
        let count = (said > 0).then(|| {
            div()
                .px(px(6.))
                .rounded_full()
                .bg(rgba(0x00000033))
                .text_size(px(12.))
                .child(said.to_string())
        });
        pill(
            "open-news-chat",
            Icon::Sparkles,
            "Pregunta a la IA",
            theme::ON_ACCENT,
        )
        .absolute()
        .right(px(20.))
        .bottom(px(20.))
        .occlude()
        .bg(color(theme::PRIMARY))
        .shadow_lg()
        .children(count)
        .on_click(cx.listener(|this, _, _, cx| this.show_chat(true, false, cx)))
    }
}

/// A round button of the page. The caller gives it its ground.
fn pill(id: &'static str, glyph: Icon, label: &'static str, ink: theme::Token) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(40.))
        .px(px(20.))
        .flex()
        .items_center()
        .gap_2()
        .rounded_full()
        .cursor_pointer()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(ink))
        .child(icon(glyph, 15.).text_color(color(ink)))
        .child(label)
}

/// An analysis on its way: how far along it looks, what it is probably doing and since when.
fn being_written(since: i64) -> Div {
    let elapsed = (now_ms() - since).max(0);
    let part = progress(elapsed);
    div()
        .w_full()
        .px_4()
        .py_3()
        .flex()
        .flex_col()
        .gap(px(10.))
        .border_l_2()
        .border_color(color(theme::PRIMARY))
        .bg(tint(theme::PRIMARY, 0.1))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(icon(Icon::Refresh, 15.).text_color(color(theme::ACCENT)))
                .child(div().flex_1().min_w_0().child(step(part)))
                .child(
                    kit::small(format!("{} s", elapsed / 1000))
                        .flex_none()
                        .font_family(crate::ui::MONO),
                ),
        )
        .child(kit::progress((part / 100.) as f32, theme::PRIMARY).h(px(4.)))
        .child(kit::small(
            "Sigue analizando aunque cambies de página: el análisis aparece aquí al terminar.",
        ))
}

/// Where everything will be.
fn skeletons() -> Div {
    let block = |wide: f32, tall: f32| {
        div()
            .w(px(wide))
            .max_w_full()
            .h(px(tall))
            .bg(tint(theme::TEXT, 0.07))
    };
    let rows = (0..4).map(|_| {
        div()
            .pt_4()
            .flex()
            .gap_4()
            .border_t_1()
            .border_color(color(theme::BORDER))
            .child(block(84., 84.).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(block(360., 16.))
                    .child(block(300., 14.))
                    .child(block(96., 14.)),
            )
    });
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(28.))
        .child(block(190., 40.))
        .child(block(290., 16.))
        .child(paper::grid(2, 16.).children(rows))
        .child(block(PAPER, 150.))
}

impl Render for News {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wide = window.viewport_size().width >= px(WIDE);
        // The window grew: it goes to its place beside the news.
        self.sheet &= !wide;
        let any = self.today.read(cx).has_any();
        let on = any
            && match wide {
                true => cx.global::<Settings>().news_chat,
                false => self.sheet,
            };
        let chat = self.chat(on, wide, window, cx);
        let view = cx.weak_entity();
        let paper = container_query(move |room, _, cx| {
            let drawn = view.update(cx, |this, cx| this.paper(f32::from(room.width), wide, cx));
            drawn.unwrap_or_else(|_| div().into_any_element())
        });
        let launcher = (any && !wide && !self.sheet).then(|| self.launcher(cx));
        let chat = chat.map(|chat| match wide {
            true => div()
                .flex_none()
                .w(px(CHAT + 24.))
                .h_full()
                .py(px(24.))
                .pr(px(24.))
                .child(chat)
                .into_any_element(),
            false => {
                let out = cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.show_chat(false, false, cx);
                });
                let tall = window.viewport_size().height * 0.8;
                let sheet = div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba(0x00000080))
                    .on_mouse_down(MouseButton::Left, out)
                    .child(div().occlude().w(px(512.)).h(tall).child(chat));
                kit::over(sheet, window)
            }
        });
        div()
            .relative()
            .size_full()
            .flex()
            .bg(color(theme::BACKGROUND))
            .child(div().flex_1().min_w_0().h_full().child(paper))
            .children(chat)
            .children(launcher)
    }
}
