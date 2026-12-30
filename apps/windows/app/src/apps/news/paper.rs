//! The parts of the paper: "Lo esencial", what it means for the company, the trends, the story of
//! the day, what to watch, everything else and where it comes from. The web's
//! `NewsDashboard.tsx`; its breakpoints are of the room there is, not of the window.

use std::ops::Range;

use gpui::{
    App, ClickEvent, Div, ElementId, Entity, FontStyle, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_base::SelectableText;
use slack_core::apps::news::{
    ClaudeAlert, DeepDive, Evidence, ModelStatus, Source, Story, Takeaway, Trend, Watched,
    full_date, highlight, time_ago,
};

use super::picture::cover;
use crate::assets::{Icon, icon};
use crate::theme::{self, Token, color, tint};
use crate::ui::images::Images;
use crate::ui::message::copyable;
use crate::ui::{kit, open_link, tip};

/// The headlines' letter. The web's comes from the internet; this one is Windows'.
const SERIF: &str = "Georgia";

// --- What they are made of ---------------------------------------------------------------

pub fn opens(link: &str) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
    let link = link.to_owned();
    move |_, _, cx| open_link(&link, cx)
}

pub fn serif(text: impl Into<SharedString>, side: f32) -> Div {
    in_serif(text.into(), side)
}

fn in_serif(content: impl IntoElement, side: f32) -> Div {
    div()
        .font_family(SERIF)
        .text_size(px(side))
        .line_height(px((side * 1.22).round()))
        .child(content)
}

/// Small capitals, as a typewriter's: where something comes from, and when.
pub fn meta(text: &str) -> Div {
    div()
        .font_family("Consolas")
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(color(theme::MUTED))
        .child(text.to_uppercase())
}

pub fn kicker(text: &str) -> Div {
    meta(text).text_color(color(theme::ACCENT))
}

pub fn card() -> Div {
    div()
        .p(px(20.))
        .rounded(px(16.))
        .bg(tint(theme::TEXT, 0.04))
}

/// Side by side, `columns` in each row.
pub fn grid(columns: u16, gap: f32) -> Div {
    div().w_full().grid().grid_cols(columns).gap(px(gap))
}

pub fn title(name: impl Into<SharedString>, about: &str) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_end()
        .justify_between()
        .gap_x(px(24.))
        .gap_y_1()
        .child(serif(name, 32.))
        .child(kicker(about))
}

fn part() -> Div {
    div().w_full().flex().flex_col().gap(px(28.))
}

fn two(number: usize) -> String {
    format!("{number:02}")
}

/// A text some of which stands out.
fn marked(
    id: impl Into<ElementId>,
    text: String,
    marks: Vec<Range<usize>>,
    tone: Token,
    italic: bool,
) -> SelectableText {
    let style = HighlightStyle {
        color: Some(color(tone).into()),
        font_weight: Some(FontWeight::SEMIBOLD),
        font_style: italic.then_some(FontStyle::Italic),
        ..HighlightStyle::default()
    };
    copyable(id, text).highlights(marks.into_iter().map(|mark| (mark, style)))
}

/// A text that begins with what it is about, in green.
fn begins(id: impl Into<ElementId>, start: &str, rest: &str, italic: bool) -> SelectableText {
    let whole = format!("{start}{rest}");
    marked(id, whole, vec![0..start.len()], theme::ACCENT, italic)
}

/// "TECHCRUNCH · HACE 3 H", and the whole date for whoever rests the pointer on it.
fn origin(story: &Story, now: i64) -> Stateful<Div> {
    let ago = time_ago(story.pub_date.as_deref(), now);
    let text = match &ago {
        Some(ago) => format!("{} · {ago}", story.source_name),
        None => story.source_name.clone(),
    };
    let line = meta(&text).id("origin");
    match story.pub_date.as_deref().and_then(full_date) {
        Some(date) => line.tooltip(tip(date.into())),
        None => line,
    }
}

/// Its picture or, without one, the name of who published it.
fn picture(images: &Entity<Images>, story: &Story, named: bool, cx: &App) -> Div {
    let name = named.then(|| {
        serif(story.source_name.clone(), 26.)
            .px_4()
            .text_center()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(tint(theme::TEXT, 0.25))
    });
    let name = name.map(gpui::IntoElement::into_any_element);
    cover(images, story.thumbnail_url.as_deref(), name, 6., cx)
}

fn evidence(ix: usize, it: &Evidence) -> Stateful<Div> {
    let name = SharedString::from(format!("evidence-{ix}"));
    div()
        .id(name.clone())
        .group(name.clone())
        .w_full()
        .flex()
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(color(theme::MUTED))
        .tooltip(tip(it.title.clone().into()))
        .child(kicker(&it.source_name).flex_none().text_size(px(10.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .group_hover(name, |s| s.text_color(color(theme::TEXT)).underline())
                .child(it.title.clone()),
        )
        .on_click(opens(&it.link))
}

// --- A new Claude ------------------------------------------------------------------------

/// Above everything else. `close`: hides it until there is another one.
pub fn alert(
    alert: &ClaudeAlert,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let (tone, says) = match alert.status {
        ModelStatus::Launched => (theme::ACCENT, "Claude · nuevo modelo disponible"),
        ModelStatus::Upcoming => (theme::WARNING, "Claude · nuevo modelo en camino"),
    };
    let model = (!alert.model.is_empty())
        .then(|| meta(&format!("· {}", alert.model)).text_color(color(theme::TEXT)));
    let stories = alert.evidence.iter().enumerate().map(|(ix, it)| {
        div()
            .id(("alert-story", ix))
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color(tone))
            .hover(|s| s.underline())
            .tooltip(tip(it.title.clone().into()))
            .child(format!("Leer en {}", it.source_name))
            .child(icon(Icon::Link, 12.).text_color(color(tone)))
            .on_click(opens(&it.link))
    });
    let summary = (!alert.summary.is_empty()).then(|| {
        div()
            .text_color(tint(theme::TEXT, 0.75))
            .line_height(px(22.))
            .child(copyable("alert-summary", alert.summary.clone()))
    });
    div()
        .w_full()
        .px(px(20.))
        .py_4()
        .flex()
        .items_start()
        .gap_4()
        .rounded(px(16.))
        .border_1()
        .border_color(tint(tone, 0.4))
        .bg(tint(tone, 0.1))
        .child(icon(Icon::Sparkles, 20.).text_color(color(tone)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(meta(says).text_color(color(tone)))
                        .children(model),
                )
                .child(serif(alert.headline.clone(), 21.))
                .children(summary)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x_4()
                        .gap_y_1()
                        .children(stories),
                ),
        )
        .child(
            kit::tool(
                "hide-alert",
                Icon::Close,
                "Ocultar (vuelve con el próximo aviso)",
            )
            .on_click(close),
        )
}

// --- Lo esencial -------------------------------------------------------------------------

/// The first one large and the others beside it, or under it without room.
pub fn top(
    stories: &[Story],
    now: i64,
    width: f32,
    images: &Entity<Images>,
    cx: &App,
) -> Option<Div> {
    let (first, rest) = stories.split_first()?;
    let beside = width >= 900.;
    // What is left for the second column: its picture shrinks and goes before the text does.
    let room = match beside {
        true => (width - 48.) / 2.45 - 40.,
        false => width,
    };
    let small = match room {
        ..320. => None,
        ..440. => Some(88.),
        _ => Some(128.),
    };
    let listed = rest
        .iter()
        .enumerate()
        .map(|(ix, story)| listed(ix, story, now, small, images, cx));
    let listed = (!rest.is_empty()).then(|| div().flex().flex_col().children(listed));
    let lead = lead(first, now, images, cx);
    Some(match beside {
        true => div()
            .w_full()
            .flex()
            .items_start()
            .gap(px(48.))
            .child(lead.flex_basis(px(0.)).flex_grow(1.45).min_w_0())
            .children(listed.map(|it| {
                it.flex_basis(px(0.))
                    .flex_grow(1.)
                    .min_w_0()
                    .pl(px(40.))
                    .border_l_1()
                    .border_color(color(theme::BORDER))
            })),
        false => part().child(lead).children(listed),
    })
}

fn lead(story: &Story, now: i64, images: &Entity<Images>, cx: &App) -> Stateful<Div> {
    let why = story.why_it_matters.as_ref().map(|why| {
        div()
            .max_w(px(640.))
            .pl_4()
            .border_l_2()
            .border_color(color(theme::PRIMARY))
            .text_size(px(15.))
            .line_height(px(24.))
            .child(begins("lead-why", "Por qué importa — ", why, true))
    });
    let summary = (!story.summary.is_empty()).then(|| {
        div()
            .max_w(px(640.))
            .text_size(px(16.))
            .line_height(px(26.))
            .text_color(tint(theme::TEXT, 0.8))
            .child(story.summary.clone())
    });
    div()
        .id("lead")
        .group("lead")
        .flex()
        .flex_col()
        .gap(px(20.))
        .cursor_pointer()
        .child(picture(images, story, true, cx).aspect_ratio(16. / 9.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_4()
                .child(kicker("Lo esencial · 01"))
                .child(serif(story.headline.clone(), 36.).group_hover("lead", |s| s.underline()))
                .children(summary)
                .children(why)
                .child(origin(story, now)),
        )
        .on_click(opens(&story.link))
}

/// One of 02 to 06. `small`: how wide its picture is.
fn listed(
    ix: usize,
    story: &Story,
    now: i64,
    small: Option<f32>,
    images: &Entity<Images>,
    cx: &App,
) -> Stateful<Div> {
    let name = SharedString::from(format!("listed-{ix}"));
    let about = story.why_it_matters.as_ref().unwrap_or(&story.summary);
    let about = (!about.is_empty()).then(|| {
        kit::muted(about.clone())
            .text_size(px(13.))
            .line_height(px(19.))
            .line_clamp(2)
    });
    let row = div()
        .id(name.clone())
        .group(name.clone())
        .w_full()
        .py(px(20.))
        .flex()
        .items_start()
        .gap_4()
        .cursor_pointer()
        .child(
            serif(two(ix + 2), 28.)
                .flex_none()
                .w(px(40.))
                .text_color(tint(theme::TEXT, 0.3)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .child(serif(story.headline.clone(), 19.).group_hover(name, |s| s.underline()))
                .children(about)
                .child(origin(story, now)),
        )
        .children(small.map(|wide| {
            picture(images, story, false, cx)
                .w(px(wide))
                .h(px(wide * 0.75))
        }))
        .on_click(opens(&story.link));
    match ix {
        0 => row.pt_0(),
        _ => row.border_t_1().border_color(color(theme::BORDER)),
    }
}

// --- What it means -----------------------------------------------------------------------

/// "Para MindfulTech". `none`: what is said while there is no analysis.
pub fn impact(takeaways: &[Takeaway], none: Div, width: f32) -> Div {
    let band = div()
        .w_full()
        .p(px(if width >= 560. { 36. } else { 20. }))
        .rounded(px(24.))
        .bg(color(theme::RAISED));
    if takeaways.is_empty() {
        return band.flex().justify_center().child(none);
    }
    let columns = match width - 72. {
        ..560. => 1,
        ..900. => 2,
        _ => 3,
    };
    let items = takeaways.iter().enumerate().map(|(ix, it)| {
        let when = match it.when() {
            Some(when) => when.to_owned(),
            None => format!("Acción {}", two(ix + 1)),
        };
        let example = it.example.as_ref().map(|example| {
            div()
                .mt_1()
                .pl_3()
                .border_l_2()
                .border_color(color(theme::PRIMARY))
                .text_size(px(13.))
                .line_height(px(21.))
                .child(begins(
                    ("example", ix),
                    "Cómo hacerlo en MindfulTech: ",
                    example,
                    false,
                ))
        });
        card()
            .flex()
            .flex_col()
            .gap_2()
            .child(kicker(&when))
            .child(
                kit::strong(it.lead.clone())
                    .text_size(px(15.))
                    .line_height(px(21.)),
            )
            .child(
                div()
                    .line_height(px(22.))
                    .text_color(tint(theme::TEXT, 0.7))
                    .child(copyable(("action", ix), it.body.clone())),
            )
            .children(example)
    });
    band.child(grid(columns, 16.).children(items))
}

pub fn trends(trends: &[Trend], width: f32) -> Div {
    let columns = match width {
        ..560. => 1,
        ..1100. => 2,
        _ => 4,
    };
    let items = trends.iter().enumerate().map(|(ix, trend)| {
        let (text, marks) = highlight(&trend.text);
        let stories = trend.evidence.iter().enumerate();
        // A card for each trend: the same number in another one is another id.
        let stories = stories.map(|(at, it)| evidence(ix * 100 + at, it));
        card()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(meta(&format!("Tendencia {}", two(ix + 1))))
            .child(serif(trend.topic.clone(), 22.))
            .child(
                div()
                    .line_height(px(23.))
                    .text_color(tint(theme::TEXT, 0.75))
                    .child(marked(("trend", ix), text, marks, theme::TEXT, false)),
            )
            .child(div().pt_1().flex().flex_col().gap(px(6.)).children(stories))
    });
    part()
        .child(title("Tendencias", "Lo que se repite"))
        .child(grid(columns, 16.).children(items))
}

/// "A fondo": the story of the day, and what it changes.
pub fn deep(deep: &DeepDive, width: f32) -> Div {
    let story = div()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            serif(deep.headline.clone(), 30.)
                .id("deep")
                .cursor_pointer()
                .hover(|s| s.underline())
                .on_click(opens(&deep.link)),
        )
        .child(meta(&deep.source_name))
        .child(
            in_serif(copyable("deep-context", deep.context.clone()), 18.)
                .max_w(px(680.))
                .line_height(px(30.))
                .text_color(tint(theme::TEXT, 0.85)),
        );
    let changes = deep.implications.iter().enumerate().map(|(ix, text)| {
        let row = div()
            .py_3()
            .flex()
            .gap_3()
            .line_height(px(22.))
            .child(kicker(&two(ix + 1)).flex_none().line_height(px(22.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(copyable(("change", ix), text.clone())),
            );
        match ix {
            0 => row.pt_0(),
            _ => row.border_t_1().border_color(color(theme::BORDER)),
        }
    });
    let changes = (!deep.implications.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(kicker("Qué cambia para nosotros"))
            .child(div().flex().flex_col().children(changes))
    });
    let questions = deep.questions.iter().enumerate().map(|(ix, text)| {
        in_serif(copyable(("question", ix), text.clone()), 17.)
            .italic()
            .line_height(px(25.))
            .text_color(tint(theme::TEXT, 0.8))
    });
    let questions = (!deep.questions.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(kicker("Preguntas abiertas"))
            .children(questions)
    });
    let more = div()
        .flex()
        .flex_col()
        .gap(px(32.))
        .children(changes)
        .children(questions);
    let both = match width >= 900. {
        true => div()
            .w_full()
            .flex()
            .items_start()
            .gap(px(48.))
            .child(story.flex_basis(px(0.)).flex_grow(1.45).min_w_0())
            .child(
                more.flex_basis(px(0.))
                    .flex_grow(1.)
                    .min_w_0()
                    .pl(px(40.))
                    .border_l_1()
                    .border_color(color(theme::BORDER)),
            ),
        false => part().gap(px(40.)).child(story).child(more),
    };
    part()
        .child(title("La historia del día, explicada", "A fondo"))
        .child(both)
}

pub fn watch(items: &[Watched], width: f32) -> Div {
    let items = items.iter().enumerate().map(|(ix, it)| {
        card()
            .flex()
            .flex_col()
            .gap_2()
            .child(kicker(&two(ix + 1)))
            .child(serif(it.topic.clone(), 19.))
            .child(
                div()
                    .text_color(color(theme::MUTED))
                    .line_height(px(22.))
                    .child(copyable(("watch", ix), it.text.clone())),
            )
    });
    part()
        .child(title("Para seguir de cerca", "Los próximos días"))
        .child(grid(three(width), 16.).children(items))
}

/// How many cards fit side by side.
pub fn three(width: f32) -> u16 {
    match width {
        ..560. => 1,
        ..900. => 2,
        _ => 3,
    }
}

// --- The rest ----------------------------------------------------------------------------

pub fn more(stories: &[Story], now: i64, width: f32, images: &Entity<Images>, cx: &App) -> Div {
    let columns = match width {
        ..560. => 1,
        ..720. => 2,
        ..1100. => 3,
        _ => 4,
    };
    let items = stories.iter().enumerate().map(|(ix, story)| {
        let name = SharedString::from(format!("more-{ix}"));
        let summary = (!story.summary.is_empty()).then(|| {
            kit::muted(story.summary.clone())
                .text_size(px(13.))
                .line_height(px(19.))
                .line_clamp(2)
        });
        div()
            .id(name.clone())
            .group(name.clone())
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .cursor_pointer()
            .child(picture(images, story, true, cx).aspect_ratio(1.5))
            .child(origin(story, now))
            .child(serif(story.headline.clone(), 18.).group_hover(name, |s| s.underline()))
            .children(summary)
            .on_click(opens(&story.link))
    });
    part()
        .child(title("Más historias", &format!("{} más", stories.len())))
        .child(grid(columns, 32.).children(items))
}

/// Who is read, whether they answered, and how many of their stories are here.
pub fn sources(sources: &[Source], width: f32) -> Div {
    let connected = sources.iter().filter(|it| it.connected).count();
    let mut sorted: Vec<&Source> = sources.iter().collect();
    sorted.sort_by_key(|it| std::cmp::Reverse((it.connected, it.stories)));
    let items = sorted.into_iter().map(|it| {
        let tone = if it.connected {
            theme::ONLINE
        } else {
            theme::DANGER
        };
        card()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_none()
                    .size(px(10.))
                    .rounded_full()
                    .bg(color(tone)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(kit::strong(it.name.clone()).truncate().text_size(px(15.)))
                    .child(kit::small(state_of(it))),
            )
    });
    part()
        .child(title(
            "Fuentes",
            &format!("{connected} de {} conectadas", sources.len()),
        ))
        .child(grid(three(width), 12.).children(items))
        .child(kit::small(
            "Se leen todas cada 30 minutos. De los medios generales solo entran sus historias de \
             IA, y cada fuente aporta como máximo 8 de las 40 del día.",
        ))
}

fn state_of(source: &Source) -> String {
    if !source.connected {
        return "Sin conexión: su feed no respondió".into();
    }
    if source.stories == 0 {
        return "Conectada · sin historias de IA en las últimas 48 h".into();
    }
    let unit = if source.stories == 1 {
        "historia"
    } else {
        "historias"
    };
    let with = source.with_image.map(|n| format!(" · {n} con imagen"));
    format!(
        "Conectada · {} {unit}{}",
        source.stories,
        with.unwrap_or_default()
    )
}
