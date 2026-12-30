//! Bringing a skill from GitHub: the address of a repository, or of a skill's folder in it,
//! read before it is saved. The web's `ImportSkillModal`.

use gpui::{
    AppContext as _, Context, Div, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::apps::skills::{Category, Import};

use super::parts::{self, MONO};
use super::{SheetEvent, categories};
use crate::apps::Host;
use crate::assets::Icon;
use crate::theme::{self, color};
use crate::ui::kit::{self, Select};

const EXAMPLE: &str = "https://github.com/cloudflare/security-audit-skill";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Doing {
    Reading,
    Importing,
}

pub struct ImportSkill {
    host: Host,
    address: Entity<InputState>,
    /// Nothing: the server chooses it, by what the skill says.
    category: Entity<Select>,
    /// What there is at that address.
    found: Option<Import>,
    doing: Option<Doing>,
    error: Option<String>,
    scroll: ScrollHandle,
    _typing: Subscription,
}

impl EventEmitter<SheetEvent> for ImportSkill {}

impl ImportSkill {
    pub fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = kit::input(EXAMPLE, "", window, cx);
        address.update(cx, |input, cx| input.focus(window, cx));
        let _typing = cx.subscribe(&address, |this, _, event, cx| match event {
            InputEvent::Change => {
                this.found = None;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.bring(Doing::Reading, cx),
            _ => {}
        });
        let mut options = vec![(
            String::new(),
            SharedString::from("Automática (según el skill)"),
        )];
        options.extend(categories());
        Self {
            host,
            address,
            category: cx.new(|_| Select::new(options, "")),
            found: None,
            doing: None,
            error: None,
            scroll: ScrollHandle::new(),
            _typing,
        }
    }

    fn is_ready(&self, cx: &Context<Self>) -> bool {
        self.doing.is_none() && !self.address.read(cx).value().trim().is_empty()
    }

    fn bring(&mut self, doing: Doing, cx: &mut Context<Self>) {
        if !self.is_ready(cx) {
            return;
        }
        self.doing = Some(doing);
        self.error = None;
        cx.notify();
        let address = self.address.read(cx).value().trim().to_owned();
        let category = Category::of(self.category.read(cx).value());
        let (api, preview) = (self.host.api.clone(), doing == Doing::Reading);
        let asked = address.clone();
        let work = async move { api.import_skill(&address, category, preview).await };
        self.host.ask(work, cx, move |this, answer, cx| {
            this.doing = None;
            match answer {
                Ok(import) if preview => {
                    // Not of an address that has changed meanwhile.
                    if this.address.read(cx).value().trim() == asked {
                        this.found = Some(import);
                    }
                }
                Ok(import) => {
                    let says = format!("{} importada de GitHub", import.skill.about.name);
                    cx.emit(SheetEvent::Saved(Box::new(import.skill), says));
                }
                Err(err) => this.error = Some(err.message),
            }
            cx.notify();
        });
    }

    fn preview(import: &Import) -> Div {
        let (skill, about) = (&import.skill, &import.skill.about);
        let folder = about.repo_path.as_deref().filter(|path| !path.is_empty());
        let read = format!(
            "{} · {} · SKILL.md + {} archivos",
            folder.unwrap_or("/"),
            about.commit(),
            skill.files.len()
        );
        let here = import
            .exists
            .then(|| kit::small("Ya está en el catálogo: se actualizará"));
        let skipped = (!import.skipped.is_empty()).then(|| {
            kit::small(format!(
                "No se incluyen (binarios o demasiado grandes): {}",
                import.skipped.join(", ")
            ))
            .text_color(color(theme::WARNING))
        });
        parts::highlighted()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(kit::title(about.name.clone()))
                    .child(parts::invocation(&about.slug))
                    .children(here),
            )
            .child(about.description.clone())
            .child(kit::small(read).font_family(MONO))
            .children(skipped)
    }
}

impl Render for ImportSkill {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let off = !self.is_ready(cx);
        let read = match self.doing {
            Some(Doing::Reading) => "Leyendo…",
            _ => "Previsualizar",
        };
        let exists = self.found.as_ref().is_some_and(|found| found.exists);
        let bring = match self.doing {
            Some(Doing::Importing) => "Importando…",
            _ if exists => "Actualizar",
            _ => "Importar",
        };
        let address = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(kit::boxed().child(Input::new(&self.address)))
            .child(kit::small(
                "Un repositorio con un SKILL.md, o la carpeta de uno \
                 (…/tree/main/skills/mi-skill).",
            ));
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(kit::field(
                "URL del repositorio o de la carpeta del skill",
                address,
            ))
            .child(kit::field("Categoría", self.category.clone()))
            .children(self.error.clone().map(|error| kit::told(error, false)))
            .children(self.found.as_ref().map(Self::preview));
        let buttons = vec![
            parts::cancel(cx),
            kit::off_if(off, parts::action("read", Icon::Eye, read, true))
                .on_click(cx.listener(|this, _, _, cx| this.bring(Doing::Reading, cx)))
                .into_any_element(),
            kit::off_if(off, kit::primary("bring", bring).min_w(px(96.)))
                .on_click(cx.listener(|this, _, _, cx| this.bring(Doing::Importing, cx)))
                .into_any_element(),
        ];
        kit::dialog(
            "Importar de GitHub",
            672.,
            &self.scroll,
            body,
            buttons,
            parts::closes(cx),
        )
    }
}
