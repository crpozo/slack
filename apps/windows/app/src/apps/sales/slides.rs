//! A presentation, changed here and saved as a PowerPoint file.

use gpui::{
    App, Context, Div, Entity, FontWeight, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_base::input::{Input, InputState, Textarea, TextareaState};
use slack_core::apps::sales::{Slide, pptx};

use super::parts;
use super::work::save_file;
use crate::apps::Host;
use crate::theme::{self, color};
use crate::ui::kit;

struct Editable {
    /// As it came: its notes and its table aren't changed here.
    slide: Slide,
    title: Entity<InputState>,
    /// One in each line. Not of a slide that is only a table.
    bullets: Option<Entity<TextareaState>>,
}

pub struct SlidesEditor {
    host: Host,
    /// What the file is called after.
    name: String,
    slides: Vec<Editable>,
}

impl SlidesEditor {
    pub fn new(
        host: Host,
        name: String,
        slides: Vec<Slide>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let slides = slides.into_iter().map(|slide| {
            let title = kit::input("", &slide.title, window, cx);
            let written = !slide.bullets.is_empty() || slide.table.is_empty();
            let bullets = written.then(|| {
                let least = slide.bullets.len().max(2);
                let text = slide.bullets.join("\n");
                kit::area("", &text, (least, least + 8), window, cx)
            });
            Editable {
                slide,
                title,
                bullets,
            }
        });
        Self {
            host,
            name,
            slides: slides.collect(),
        }
    }

    fn written(&self, cx: &App) -> Vec<Slide> {
        let slides = self.slides.iter().map(|it| {
            let bullets = it.bullets.as_ref().map(|input| {
                let text = input.read(cx).value();
                match text.is_empty() {
                    true => Vec::new(),
                    false => text.split('\n').map(str::to_owned).collect(),
                }
            });
            Slide {
                title: it.title.read(cx).value().to_string(),
                bullets: bullets.unwrap_or_default(),
                ..it.slide.clone()
            }
        });
        slides.collect()
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let slides = self.written(cx);
        let name = pptx::file_name(&self.name);
        save_file(&self.host, name, move || pptx::write(&slides), cx);
    }

    fn slide(ix: usize, it: &Editable) -> Div {
        let title = div()
            .flex()
            .items_center()
            .gap_2()
            .child(kit::small((ix + 1).to_string()).flex_none().w(px(20.)))
            .child(
                kit::boxed()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(Input::new(&it.title)),
            );
        let bullets = it.bullets.as_ref();
        let bullets = bullets.map(|input| kit::boxed().child(Textarea::new(input)));
        let notes = &it.slide.notes;
        let notes = (!notes.is_empty()).then(|| kit::small(format!("Notas: {notes}")));
        div()
            .p(px(10.))
            .flex()
            .flex_col()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .child(title)
            .children(bullets)
            .children((!it.slide.table.is_empty()).then(|| table(&it.slide.table)))
            .children(notes)
    }
}

/// As it goes in the slide.
fn table(rows: &[Vec<String>]) -> Div {
    let rows = rows.iter().enumerate().map(|(ix, row)| {
        let cells = row.iter().map(|cell| {
            let cell = kit::small(cell.clone())
                .flex_1()
                .min_w_0()
                .px(px(6.))
                .py_1()
                .border_1()
                .border_color(color(theme::BORDER));
            match ix {
                0 => cell
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(theme::TEXT)),
                _ => cell,
            }
        });
        div().flex().children(cells)
    });
    div().flex().flex_col().children(rows)
}

impl Render for SlidesEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.slides.len();
        let save = parts::button("save-deck", "Exportar a PowerPoint", true)
            .on_click(cx.listener(|this, _, _, cx| this.save(cx)));
        let slides = self.slides.iter().enumerate();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(kit::strong(format!(
                        "Presentación · {count} diapositivas (editable)"
                    )))
                    .child(save),
            )
            .children(slides.map(|(ix, it)| Self::slide(ix, it)))
            .child(kit::small(
                "El archivo .pptx se abre en PowerPoint y Keynote, y se importa en Google Slides \
                 (Archivo → Importar diapositivas).",
            ))
    }
}
