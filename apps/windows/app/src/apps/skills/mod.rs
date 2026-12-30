//! AI Skills (`/app/skills`): the team's catalog of Claude Code skills. A card for each, with
//! what is done with it; its drawer, to read it and install it; the ones worth bringing from
//! GitHub; and the pop-ups to import one and to write one. The web's `SkillsView.tsx`.

mod detail;
mod form;
mod import;
mod parts;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, AnyView, AppContext as _, Context, Div, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{InputEvent, InputState};
use slack_core::api::ApiError;
use slack_core::apps::skills::{
    self as rules, Catalog, Category, Filter, Recommended, Skill, Summary, find, missing,
};

use super::{AppEvent, Host, Page};
use crate::assets::{Icon, icon};
use crate::chat::ChatEvent;
use crate::theme::{self, color, tint};
use crate::ui::kit;
use detail::{Drawer, Tab};
use form::SkillForm;
use import::ImportSkill;

/// How wide the catalog gets, at most.
const WIDTH: f32 = 1120.;

/// What a pop-up of the catalog did.
pub enum SheetEvent {
    Close,
    Toast(String),
    /// The skill as the server left it, and what to say of it.
    Saved(Box<Skill>, String),
}

/// Which of the recommended ones is on its way.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Importing {
    One(&'static str),
    /// All of them, one after another: this one, of how many.
    All(usize, usize),
}

pub struct Skills {
    host: Host,
    catalog: Catalog,
    /// The list has come.
    loaded: bool,
    error: Option<String>,
    query: Entity<InputState>,
    filter: Filter,
    importing: Option<Importing>,
    /// The ones whose .zip is being saved, and the ones being installed.
    saving: HashSet<String>,
    installing: HashSet<String>,
    drawer: Option<Drawer>,
    sheet: Option<(AnyView, Subscription)>,
    scroll: ScrollHandle,
    _typing: Subscription,
}

impl EventEmitter<AppEvent> for Skills {}

impl Page for Skills {
    fn reconnected(&mut self, cx: &mut Context<Self>) {
        if self.error.is_some() {
            self.load(cx);
        }
    }

    fn dismiss(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let closed = self.sheet.take().is_some() || self.drawer.take().is_some();
        if closed {
            cx.notify();
        }
        closed
    }
}

/// To choose one from.
fn categories() -> Vec<(String, SharedString)> {
    let all = Category::ALL.into_iter();
    all.map(|category| (category.id().to_owned(), category.label().into()))
        .collect()
}

impl Skills {
    /// `path`: only `["skills"]`, as in the web.
    pub fn new(host: Host, _path: &[String], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let looks_for = "Buscar por nombre, comando o descripción…";
        let query = kit::input(looks_for, "", window, cx);
        let _typing = cx.subscribe(&query, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let mut this = Self {
            host,
            catalog: Catalog::default(),
            loaded: false,
            error: None,
            query,
            filter: Filter::All,
            importing: None,
            saving: HashSet::new(),
            installing: HashSet::new(),
            drawer: None,
            sheet: None,
            scroll: ScrollHandle::new(),
            _typing,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.skills().await };
        self.host.ask(work, cx, |this, answer, cx| {
            match answer {
                Ok(skills) => {
                    this.catalog.skills = skills;
                    this.loaded = true;
                }
                Err(err) => this.error = Some(err.message),
            }
            cx.notify();
        });
    }

    // --- With one ------------------------------------------------------------------------

    /// Puts it where Claude Code finds it. If it can't, its drawer has the other ways.
    fn install(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.installing.insert(id.to_owned()) {
            return;
        }
        cx.notify();
        let (api, id) = (self.host.api.clone(), id.to_owned());
        let (opened, asked) = (self.catalog.opened(&id).cloned(), id.clone());
        let work = async move {
            let skill = match opened {
                Some(skill) => skill,
                None => Arc::new(api.skill(&asked).await?),
            };
            rules::install(skill.clone()).await?;
            Ok(skill)
        };
        self.host
            .ask_in(work, window, cx, move |this, answer, window, cx| {
                this.installing.remove(&id);
                match answer {
                    Ok(skill) => {
                        let slug = &skill.about.slug;
                        let says = format!("Instalada en ~/.claude/skills/{slug}");
                        cx.emit(AppEvent::Toast(says));
                        // Synced meanwhile, the one here is newer.
                        if this.catalog.opened(&id).is_none() {
                            this.catalog.keep(skill);
                        }
                    }
                    Err(err) => {
                        let why = err.message.trim_end_matches('.');
                        let says =
                            format!("No se pudo instalar: {why}. Usa el comando o la descarga.");
                        cx.emit(AppEvent::Toast(says));
                        if this.drawer.is_none() && this.sheet.is_none() {
                            this.show(&id, Tab::Install, window, cx);
                        }
                    }
                }
                cx.notify();
            });
    }

    fn save_zip(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(about) = self.catalog.about(id) else {
            return;
        };
        let slug = about.slug.clone();
        if !self.saving.insert(id.to_owned()) {
            return;
        }
        cx.notify();
        let (api, id) = (self.host.api.clone(), id.to_owned());
        let asked = id.clone();
        let work = async move { api.download_skill(&asked, &slug).await };
        self.host.ask(work, cx, move |this, answer, cx| {
            this.saving.remove(&id);
            this.saved(answer, cx);
            cx.notify();
        });
    }

    /// Says it as the chat does of its files: with the way to the folder.
    fn saved(&self, answer: Result<PathBuf, ApiError>, cx: &mut Context<Self>) {
        match answer {
            Ok(path) => self
                .host
                .chat
                .update(cx, |_, cx| cx.emit(ChatEvent::Saved(path))),
            Err(err) => cx.emit(AppEvent::Toast(format!("No se pudo descargar: {err}"))),
        }
    }

    // --- The recommended -----------------------------------------------------------------

    fn import_one(&mut self, one: &'static Recommended, cx: &mut Context<Self>) {
        if self.importing.is_some() {
            return;
        }
        self.importing = Some(Importing::One(one.slug));
        cx.notify();
        let api = self.host.api.clone();
        let work = async move {
            let category = Some(one.category);
            api.import_skill(&one.address(), category, false).await
        };
        self.host.ask(work, cx, move |this, answer, cx| {
            this.importing = None;
            let says = match answer {
                Ok(import) => {
                    let says = format!("{} importada de GitHub", import.skill.about.name);
                    this.catalog.put(import.skill);
                    says
                }
                Err(err) => format!("No se pudo importar {}: {err}", one.slug),
            };
            cx.emit(AppEvent::Toast(says));
            cx.notify();
        });
    }

    fn import_all(&mut self, cx: &mut Context<Self>) {
        if self.importing.is_none() {
            self.import_from(missing(&self.catalog.skills), cx);
        }
    }

    /// One after another, as GitHub only takes so many requests; it stops at the first that
    /// fails. It goes on if the page is left, and says how it went wherever one is.
    fn import_from(&mut self, list: Vec<&'static Recommended>, cx: &mut Context<Self>) {
        let all = list.len();
        self.importing = Some(Importing::All(1, all));
        cx.notify();
        let host = self.host.clone();
        cx.spawn(async move |this, cx| {
            let mut failed = None;
            let mut done = 0;
            for next in list {
                let _ = this.update(cx, |this, cx| {
                    this.importing = Some(Importing::All(done + 1, all));
                    cx.notify();
                });
                let api = host.api.clone();
                let work = async move {
                    let category = Some(next.category);
                    api.import_skill(&next.address(), category, false).await
                };
                match host.background.run(work).await {
                    Ok(Ok(import)) => {
                        done += 1;
                        let _ = this.update(cx, |this, _| this.catalog.put(import.skill));
                    }
                    Ok(Err(err)) => {
                        failed = Some(err);
                        break;
                    }
                    // The app is closing.
                    Err(_) => return,
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.importing = None;
                cx.notify();
            });
            let says = match failed {
                None => format!("{done} skills importadas"),
                Some(err) => format!("Se importaron {done} de {all}: {err}"),
            };
            host.chat
                .update(cx, |_, cx| cx.emit(ChatEvent::Toast(says)));
        })
        .detach();
    }

    // --- The pop-ups ---------------------------------------------------------------------

    fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.clone();
        let view = cx.new(|cx| ImportSkill::new(host, window, cx));
        self.show_sheet(view, window, cx);
    }

    fn open_form(
        &mut self,
        editing: Option<Arc<Skill>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = self.host.clone();
        let view = cx.new(|cx| SkillForm::new(host, editing, window, cx));
        self.drawer = None;
        self.show_sheet(view, window, cx);
    }

    fn show_sheet<V: Render + EventEmitter<SheetEvent>>(
        &mut self,
        view: Entity<V>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let events = cx.subscribe_in(
            &view,
            window,
            |this: &mut Self, _, event: &SheetEvent, window, cx| match event {
                SheetEvent::Close => {
                    this.sheet = None;
                    cx.notify();
                }
                SheetEvent::Toast(text) => cx.emit(AppEvent::Toast(text.clone())),
                SheetEvent::Saved(skill, says) => {
                    this.sheet = None;
                    cx.emit(AppEvent::Toast(says.clone()));
                    this.catalog.put(Skill::clone(skill));
                    this.show(&skill.about.id, Tab::Preview, window, cx);
                }
            },
        );
        self.sheet = Some((view.into(), events));
        cx.notify();
    }

    // --- Drawing -------------------------------------------------------------------------

    fn header(&self, cx: &Context<Self>) -> Div {
        kit::header(Icon::Puzzle, "AI Skills")
            .child(
                parts::action("import", Icon::Github, "Importar de GitHub", true)
                    .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx))),
            )
            .child(
                kit::primary("create", "Crear Skill")
                    .on_click(cx.listener(|this, _, window, cx| this.open_form(None, window, cx))),
            )
    }

    fn looking(&self, cx: &Context<Self>) -> Div {
        let names = Filter::ALL.map(|filter| SharedString::from(filter.label()));
        let current = Filter::ALL.iter().position(|it| *it == self.filter);
        let view = cx.weak_entity();
        let filters = kit::tabs("filter", &names, current.unwrap_or(0), move |ix, _, cx| {
            let _ = view.update(cx, |this, cx| {
                this.filter = Filter::ALL[ix];
                cx.notify();
            });
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(kit::search(&self.query).flex_1().min_w(px(240.)))
            .child(filters)
    }

    fn contents(&self, window: &Window, cx: &Context<Self>) -> Div {
        let columns = match f32::from(window.viewport_size().width) {
            width if width < 860. => 1,
            width if width < 1280. => 2,
            _ => 3,
        };
        let catalog = match (self.loaded, &self.error) {
            (true, _) => self.cards(columns, cx),
            (false, Some(error)) => kit::empty(Icon::Alert, error.clone(), "")
                .child(
                    kit::quiet("retry", "Reintentar")
                        .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                )
                .h(px(260.)),
            (false, None) => kit::empty(Icon::Puzzle, "Cargando skills…", "").h(px(260.)),
        };
        // Until the list is here, nobody knows which ones are missing.
        let more = self.loaded.then(|| missing(&self.catalog.skills));
        let more = more.filter(|more| !more.is_empty());
        let content = div()
            .w_full()
            .max_w(px(WIDTH))
            .flex()
            .flex_col()
            .gap_5()
            .child(kit::muted(
                "Catálogo de skills de Claude Code del equipo y la comunidad",
            ))
            .child(self.looking(cx))
            .child(catalog)
            .children(more.map(|more| self.recommended(&more, columns, cx)));
        div().p_5().flex().justify_center().child(content)
    }

    fn cards(&self, columns: u16, cx: &Context<Self>) -> Div {
        let query = self.query.read(cx).value();
        let found = find(&self.catalog.skills, &query, self.filter);
        if found.is_empty() {
            let says = match self.catalog.skills.is_empty() {
                true => "Aún no hay skills. Importa uno de GitHub o crea el primero.",
                false => "Ningún skill coincide con la búsqueda.",
            };
            return kit::empty(Icon::Puzzle, says, "").h(px(220.));
        }
        let cards = found.into_iter().enumerate();
        let cards = cards.map(|(ix, skill)| self.card(ix, skill, cx));
        div().grid().grid_cols(columns).gap_4().children(cards)
    }

    fn card(&self, ix: usize, skill: &Summary, cx: &Context<Self>) -> AnyElement {
        let about = &skill.about;
        let glyph = match about.repo() {
            Some(_) => Icon::Github,
            None => Icon::Puzzle,
        };
        let emblem = div()
            .flex_none()
            .size(px(38.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .border_1()
            .border_color(tint(theme::PRIMARY, 0.4))
            .bg(tint(theme::PRIMARY, 0.15))
            .child(icon(glyph, 17.).text_color(color(theme::ACCENT)));
        let opens = || {
            let id = about.id.clone();
            cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                this.show(&id, Tab::Preview, window, cx);
            })
        };
        let name = kit::strong(about.name.clone())
            .id("name")
            .truncate()
            .text_size(px(15.))
            .cursor_pointer()
            .hover(|s| s.text_color(color(theme::ACCENT)))
            .on_click(opens());
        let files = match skill.files.len() {
            0 => "SKILL.md".to_owned(),
            1 => "SKILL.md + 1 archivo".to_owned(),
            files => format!("SKILL.md + {files} archivos"),
        };
        kit::card()
            .id(("skill", ix))
            .min_w_0()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div().flex().gap_3().child(emblem).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(name)
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_1()
                                .child(parts::invocation(&about.slug))
                                .child(parts::category(about)),
                        ),
                ),
            )
            .child(div().flex().child(parts::source(about)))
            .child(
                div()
                    .flex_1()
                    .child(div().line_clamp(3).child(about.description.clone())),
            )
            .child(kit::small(files))
            .child(
                self.quick_actions(about, cx).child(
                    kit::quiet("open", "Ver detalle")
                        .text_size(px(13.))
                        .on_click(opens()),
                ),
            )
            .into_any_element()
    }

    /// Installing it and saving it, on its card.
    fn quick_actions(&self, about: &rules::About, cx: &Context<Self>) -> Div {
        let installing = self.installing.contains(&about.id);
        let says = match installing {
            true => "Instalando…",
            false => "Inicializar / Instalar",
        };
        let (installed, saved) = (about.id.clone(), about.id.clone());
        let install = parts::action("install", Icon::Terminal, says, true)
            .on_click(cx.listener(move |this, _, window, cx| this.install(&installed, window, cx)));
        let zip = parts::action("zip", Icon::Download, "Descargar .zip", false)
            .on_click(cx.listener(move |this, _, _, cx| this.save_zip(&saved, cx)));
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(kit::off_if(installing, install))
            .child(kit::off_if(self.saving.contains(&about.id), zip))
    }

    fn recommended(&self, list: &[&'static Recommended], columns: u16, cx: &Context<Self>) -> Div {
        let all = match self.importing {
            Some(Importing::All(at, of)) => format!("Importando {at}/{of}…"),
            _ => format!("Importar las {}", list.len()),
        };
        let busy = self.importing.is_some();
        let all = parts::action("import-all", Icon::Github, all, true)
            .on_click(cx.listener(|this, _, _, cx| this.import_all(cx)));
        let cards = list.iter().copied().enumerate().map(|(ix, one)| {
            let says = match self.importing == Some(Importing::One(one.slug)) {
                true => "Importando…",
                false => "Importar",
            };
            let import = kit::primary(("import", ix), says)
                .text_size(px(13.))
                .on_click(cx.listener(move |this, _, _, cx| this.import_one(one, cx)));
            kit::card()
                .min_w_0()
                .p_4()
                .flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(kit::strong(one.slug).truncate())
                        .child(kit::small(one.by()))
                        .child(div().mt_1().text_size(px(13.)).child(one.about)),
                )
                .child(kit::off_if(busy, import))
        });
        let cards: Vec<Div> = cards.collect();
        div()
            .pt_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(kit::title("Recomendadas"))
                            .child(kit::muted(
                                "Skills oficiales de Anthropic y las más usadas de la comunidad. \
                                 Se importa la versión más reciente de GitHub.",
                            )),
                    )
                    .child(kit::off_if(busy, all)),
            )
            .child(div().grid().grid_cols(columns).gap_3().children(cards))
    }
}

impl Render for Skills {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = kit::scrolls("skills", &self.scroll, self.contents(window, cx));
        let drawer = self.drawer.as_ref();
        let drawer = drawer.map(|drawer| self.draw_drawer(drawer, window, cx));
        let sheet = self.sheet.as_ref();
        let sheet = sheet.map(|(view, _)| kit::over(view.clone(), window));
        kit::page(self.header(cx), body)
            .children(drawer)
            .children(sheet)
    }
}
