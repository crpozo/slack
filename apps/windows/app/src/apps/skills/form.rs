//! A skill of the team's, new or changed: its `SKILL.md` written here, taken from a file or by
//! Claude from an idea, and the files that go with it. The web's `CreateSkillModal`.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use slack_core::apps::skills::{
    Category, Draft, File, MAX_DESCRIPTION, MIN_IDEA, Named, Skill, read_files, read_skill_md,
};

use super::parts::{self, MONO};
use super::{SheetEvent, categories};
use crate::apps::Host;
use crate::assets::Icon;
use crate::theme::{self, color};
use crate::ui::kit::{self, Select};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Doing {
    Generating,
    Saving,
}

pub struct SkillForm {
    host: Host,
    /// Absent for a new one.
    editing: Option<Arc<Skill>>,
    idea: Entity<TextareaState>,
    skill_md: Entity<TextareaState>,
    /// Whether there is something in it, and what it says of itself.
    written: bool,
    named: Named,
    /// Asked for when it doesn't.
    name: Entity<InputState>,
    description: Entity<InputState>,
    category: Entity<Select>,
    files: Vec<File>,
    doing: Option<Doing>,
    error: Option<String>,
    scroll: ScrollHandle,
    _typing: Vec<Subscription>,
}

impl EventEmitter<SheetEvent> for SkillForm {}

impl SkillForm {
    pub fn new(
        host: Host,
        editing: Option<Arc<Skill>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let idea = kit::area(
            "Crea un skill para auditar los permisos IAM de AWS CDK",
            "",
            (2, 6),
            window,
            cx,
        );
        let skill_md = kit::area(
            "---\nname: mi-skill\ndescription: Qué hace y cuándo usarlo.\n---\n\n\
             # Instrucciones para Claude Code\n",
            editing.as_ref().map_or("", |skill| skill.skill_md.as_str()),
            (12, 18),
            window,
            cx,
        );
        let name = kit::input("cdk-iam-audit", "", window, cx);
        let description = kit::input("", "", window, cx);
        description.update(cx, |input, cx| {
            let fits = |text: &str, _: &mut App| text.encode_utf16().count() <= MAX_DESCRIPTION;
            input.set_validator(fits, cx);
        });
        let first = if editing.is_some() { &skill_md } else { &idea };
        first.update(cx, |input, cx| input.focus(window, cx));

        let mut _typing = vec![
            cx.subscribe(&idea, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&skill_md, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.read_name(cx);
                }
            }),
        ];
        for input in [&name, &description] {
            _typing.push(cx.subscribe(input, |this, _, event, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.save(cx),
                _ => {}
            }));
        }
        let category = editing
            .as_ref()
            .map_or(Category::Workflow, |skill| skill.about.category);
        let files = editing.as_ref().map(|skill| skill.files.clone());
        let mut this = Self {
            host,
            editing,
            idea,
            skill_md,
            written: false,
            named: Named::default(),
            name,
            description,
            category: cx.new(|_| Select::new(categories(), category.id())),
            files: files.unwrap_or_default(),
            doing: None,
            error: None,
            scroll: ScrollHandle::new(),
            _typing,
        };
        this.read_name(cx);
        this
    }

    /// Each time the `SKILL.md` changes.
    fn read_name(&mut self, cx: &mut Context<Self>) {
        let text = self.skill_md.read(cx).value();
        self.written = !text.trim().is_empty();
        self.named = Named::of(&text);
        cx.notify();
    }

    fn write(&mut self, skill_md: String, window: &mut Window, cx: &mut Context<Self>) {
        self.skill_md
            .update(cx, |input, cx| input.set_value(skill_md, window, cx));
        self.read_name(cx);
    }

    // --- With Claude ---------------------------------------------------------------------

    fn idea(&self, cx: &Context<Self>) -> Option<String> {
        let idea = self.idea.read(cx).value().trim().to_owned();
        (self.doing.is_none() && idea.chars().count() >= MIN_IDEA).then_some(idea)
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(idea) = self.idea(cx) else { return };
        self.doing = Some(Doing::Generating);
        self.error = None;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.generate_skill(&idea).await };
        self.host
            .ask_in(work, window, cx, |this, answer, window, cx| {
                this.doing = None;
                match answer {
                    Ok(skill_md) => this.write(skill_md, window, cx),
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
    }

    // --- From files ----------------------------------------------------------------------

    /// Asks for files, and goes on with the ones chosen.
    fn choose(
        &self,
        several: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<PathBuf>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: several,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                let _ = this.update_in(cx, |this, window, cx| then(this, paths, window, cx));
            }
        })
        .detach();
    }

    fn choose_skill_md(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose(false, window, cx, |this, paths, window, cx| {
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.host.ask_in(
                read_skill_md(path),
                window,
                cx,
                |this, read, window, cx| match read {
                    Ok(skill_md) => this.write(skill_md, window, cx),
                    Err(err) => cx.emit(SheetEvent::Toast(err.message)),
                },
            );
        });
    }

    fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose(true, window, cx, |this, paths, _, cx| {
            this.host
                .ask(read_files(paths), cx, |this, read, cx| match read {
                    Ok((files, refused)) => {
                        // One of the same name takes the place of the one there was.
                        this.files
                            .retain(|old| !files.iter().any(|new| new.path == old.path));
                        this.files.extend(files);
                        if let Some(refused) = refused {
                            cx.emit(SheetEvent::Toast(refused));
                        }
                        cx.notify();
                    }
                    Err(err) => cx.emit(SheetEvent::Toast(err.message)),
                });
        });
    }

    // --- Saving --------------------------------------------------------------------------

    fn can_save(&self, cx: &Context<Self>) -> bool {
        let (name, description) = (self.name.read(cx), self.description.read(cx));
        self.doing.is_none()
            && self
                .named
                .is_enough_with(&name.value(), &description.value())
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.can_save(cx) {
            return;
        }
        self.doing = Some(Doing::Saving);
        self.error = None;
        cx.notify();
        let draft = Draft {
            id: self.editing.as_ref().map(|skill| skill.about.id.clone()),
            category: Category::of(self.category.read(cx).value()).unwrap_or_default(),
            skill_md: self.skill_md.read(cx).value().to_string(),
            name: self.name.read(cx).value().to_string(),
            description: self.description.read(cx).value().to_string(),
            files: self.files.clone(),
        };
        let did = match self.editing {
            Some(_) => "actualizada",
            None => "creada",
        };
        let api = self.host.api.clone();
        let work = async move { api.save_skill(&draft).await };
        self.host.ask(work, cx, move |this, answer, cx| {
            this.doing = None;
            match answer {
                Ok(skill) => {
                    let says = format!("{} {did}", skill.about.name);
                    cx.emit(SheetEvent::Saved(Box::new(skill), says));
                }
                Err(err) => this.error = Some(err.message),
            }
            cx.notify();
        });
    }

    // --- Drawing -------------------------------------------------------------------------

    fn with_claude(&self, cx: &Context<Self>) -> Div {
        let says = match self.doing {
            Some(Doing::Generating) => "Generando con Claude Haiku…",
            _ => "Generar con IA (Haiku)",
        };
        let generate = parts::action("generate", Icon::Wand, says, true)
            .on_click(cx.listener(|this, _, window, cx| this.generate(window, cx)));
        parts::highlighted()
            .child(kit::field(
                "Describe la idea",
                kit::boxed().child(Textarea::new(&self.idea)),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(kit::off_if(self.idea(cx).is_none(), generate))
                    .child(div().flex_1().min_w_0().child(kit::small(
                        "Rellena el SKILL.md de abajo; revísalo antes de guardar.",
                    ))),
            )
    }

    fn skill_md(&self, cx: &Context<Self>) -> Div {
        let upload = kit::link("upload-md", "Subir SKILL.md")
            .on_click(cx.listener(|this, _, window, cx| this.choose_skill_md(window, cx)));
        let about = match &self.named.slug {
            Some(slug) => Some(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(kit::small("Se llamará"))
                    .child(parts::invocation(slug))
                    .children((!self.named.described).then(|| {
                        kit::small("falta la descripción en el frontmatter.")
                            .text_color(color(theme::WARNING))
                    })),
            ),
            None => self.written.then(|| {
                kit::small("Sin frontmatter: completa el nombre y la descripción.")
                    .text_color(color(theme::WARNING))
            }),
        };
        let text = kit::boxed()
            .font_family(MONO)
            .text_size(px(12.))
            .line_height(px(18.))
            .child(Textarea::new(&self.skill_md));
        labelled("SKILL.md", upload, text).children(about)
    }

    fn beside(&self) -> Option<Div> {
        let line = |input: &Entity<InputState>| kit::boxed().child(Input::new(input));
        let name = self
            .named
            .slug
            .is_none()
            .then(|| kit::field("Nombre", line(&self.name)));
        let description = (!self.named.described).then(|| {
            kit::field(
                "Descripción (qué hace y cuándo usarlo)",
                line(&self.description),
            )
        });
        let any = name.is_some() || description.is_some();
        any.then(|| {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .children(name)
                .children(description)
        })
    }

    fn more_files(&self, cx: &Context<Self>) -> Div {
        let add = kit::link("upload-files", "Añadir archivos")
            .on_click(cx.listener(|this, _, window, cx| this.choose_files(window, cx)));
        let content: AnyElement = if self.files.is_empty() {
            kit::small("Scripts o referencias que el SKILL.md menciona (opcional).")
                .into_any_element()
        } else {
            let files = self.files.iter().enumerate().map(|(ix, file)| {
                let path = file.path.clone();
                div()
                    .id(("file", ix))
                    .max_w_full()
                    .pl_2()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .bg(color(theme::HOVER))
                    .font_family(MONO)
                    .text_size(px(12.))
                    .child(div().min_w_0().truncate().child(file.path.clone()))
                    .child(
                        kit::tool("remove", Icon::Close, format!("Quitar {}", file.path))
                            .size(px(24.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.files.retain(|file| file.path != path);
                                cx.notify();
                            })),
                    )
            });
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .children(files)
                .into_any_element()
        };
        labelled("Archivos adicionales", add, content)
    }
}

/// A field with its name above and, at its right, what fills it.
fn labelled(name: &'static str, fills: impl IntoElement, content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .flex()
                .justify_between()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(theme::MUTED))
                .child(name)
                .child(fills),
        )
        .child(content)
}

impl Render for SkillForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match &self.editing {
            Some(skill) => format!("Editar {}", skill.about.name),
            None => "Crear Skill".to_owned(),
        };
        let save = match (self.doing, &self.editing) {
            (Some(Doing::Saving), _) => "Guardando…",
            (_, Some(_)) => "Guardar cambios",
            _ => "Crear skill",
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .children(self.editing.is_none().then(|| self.with_claude(cx)))
            .child(self.skill_md(cx))
            .children(self.beside())
            .child(kit::field("Categoría", self.category.clone()))
            .child(self.more_files(cx))
            .children(self.error.clone().map(|error| kit::told(error, false)));
        let buttons = vec![
            parts::cancel(cx),
            kit::off_if(!self.can_save(cx), kit::primary("save", save))
                .on_click(cx.listener(|this, _, _, cx| this.save(cx)))
                .into_any_element(),
        ];
        kit::dialog(title, 672., &self.scroll, body, buttons, parts::closes(cx))
    }
}
