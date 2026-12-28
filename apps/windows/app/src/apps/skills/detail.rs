//! A skill in its drawer: its `SKILL.md` as it reads, every file of it, and how to put it in
//! Claude Code. Whoever added it, and the admins, change it and remove it from here; one of
//! GitHub's is brought up to date with its repository. The web's `SkillDetail.tsx`.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, ClickEvent, ClipboardItem, Context, Div, Entity,
    InteractiveElement as _, MouseButton, MouseDownEvent, ParentElement as _, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, px, rgba,
};
use gpui_base::input::{Textarea, TextareaState};
use slack_core::apps::skills::{
    About, SKILL_MD, Scope, Shell, Skill, download_skill_md, install_command, parse_frontmatter,
    skill_dir,
};

use super::parts::{self, MONO};
use super::{AppEvent, Skills};
use crate::assets::{Icon, icon};
use crate::theme::{self, color, tint};
use crate::ui::message::markdown;
use crate::ui::{kit, tip};

const WIDTH: f32 = 768.;
/// How long it says that something was copied.
const COPIED: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Preview,
    Files,
    Install,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Preview, Self::Files, Self::Install];

    fn name(self) -> &'static str {
        match self {
            Self::Preview => "Vista previa",
            Self::Files => "Archivos",
            Self::Install => "Inicializar",
        }
    }
}

const SCOPES: [(Scope, &str); 2] = [(Scope::Project, "Proyecto"), (Scope::Global, "Global")];
const SHELLS: [(Shell, &str); 2] = [
    (Shell::Bash, "bash / zsh"),
    (Shell::PowerShell, "PowerShell"),
];

/// Changing what the catalog has.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Doing {
    Syncing,
    Deleting,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Copied {
    File,
    Command,
}

pub struct Drawer {
    id: String,
    tab: Tab,
    /// Its contents couldn't be brought.
    error: Option<String>,
    doing: Option<Doing>,
    /// Asked to delete it: once more, to be sure.
    deleting: bool,
    /// What its `SKILL.md` says of itself, and the Markdown under that.
    front: Vec<(String, String)>,
    body: String,
    /// The file being read, by its path, and its text: to select it, not to change it.
    path: String,
    file: Entity<TextareaState>,
    scope: Scope,
    shell: Shell,
    command: Entity<TextareaState>,
    /// The skill can be written as a command for that terminal.
    has_command: bool,
    copied: Option<(Copied, Task<()>)>,
    scroll: ScrollHandle,
    files_scroll: ScrollHandle,
}

impl Skills {
    pub(super) fn show(&mut self, id: &str, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        // It fills its place, as tall as that is.
        let file = cx.new(|cx| TextareaState::new(window, cx));
        let command = kit::area("", "", (2, 14), window, cx);
        for text in [&file, &command] {
            text.update(cx, |text, cx| text.set_readonly(true, cx));
        }
        self.drawer = Some(Drawer {
            id: id.to_owned(),
            tab,
            error: None,
            doing: None,
            deleting: false,
            front: Vec::new(),
            body: String::new(),
            path: SKILL_MD.to_owned(),
            file,
            scope: Scope::default(),
            shell: Shell::default(),
            command,
            has_command: false,
            copied: None,
            scroll: ScrollHandle::new(),
            files_scroll: ScrollHandle::new(),
        });
        cx.notify();
        if self.catalog.opened(id).is_some() {
            return self.fill(window, cx);
        }
        let (api, id) = (self.host.api.clone(), id.to_owned());
        let asked = id.clone();
        let work = async move { api.skill(&asked).await };
        self.host
            .ask_in(work, window, cx, move |this, answer, window, cx| {
                match answer {
                    Ok(skill) => {
                        this.catalog.keep(Arc::new(skill));
                        this.fill_if(&id, window, cx);
                    }
                    Err(err) => {
                        if let Some(drawer) = this.drawer_of(&id) {
                            drawer.error = Some(err.message);
                        }
                    }
                }
                cx.notify();
            });
    }

    fn close_drawer(&mut self, cx: &mut Context<Self>) {
        self.drawer = None;
        cx.notify();
    }

    /// The drawer of this one: by the time of an answer, another one may be open.
    fn drawer_of(&mut self, id: &str) -> Option<&mut Drawer> {
        self.drawer.as_mut().filter(|drawer| drawer.id == id)
    }

    fn fill_if(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.drawer_of(id).is_some() {
            self.fill(window, cx);
        }
    }

    /// Puts in the drawer what its skill says, once it is here or when it changes.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drawer) = &mut self.drawer else {
            return;
        };
        let Some(skill) = self.catalog.opened(&drawer.id) else {
            return;
        };
        (drawer.front, drawer.body) = match parse_frontmatter(&skill.skill_md) {
            Some(front) => (front.data, front.body),
            None => (Vec::new(), skill.skill_md.clone()),
        };
        self.read_file(window, cx);
        self.write_command(window, cx);
    }

    fn read_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drawer) = &mut self.drawer else {
            return;
        };
        let Some(skill) = self.catalog.opened(&drawer.id) else {
            return;
        };
        let files = skill.bundle();
        let found = files.iter().find(|(path, _)| *path == drawer.path);
        let text = match found {
            Some((_, text)) => (*text).to_owned(),
            // A synced one may not have it any more.
            None => {
                drawer.path = SKILL_MD.to_owned();
                skill.skill_md.clone()
            }
        };
        drawer
            .file
            .update(cx, |file, cx| file.set_value(text, window, cx));
        drawer.copied = None;
        cx.notify();
    }

    fn write_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drawer) = &mut self.drawer else {
            return;
        };
        let Some(skill) = self.catalog.opened(&drawer.id) else {
            return;
        };
        let command = install_command(skill, drawer.scope, drawer.shell);
        drawer.has_command = command.is_some();
        drawer.command.update(cx, |text, cx| {
            text.set_value(command.unwrap_or_default(), window, cx)
        });
        drawer.copied = None;
        cx.notify();
    }

    fn copy(&mut self, what: Copied, cx: &mut Context<Self>) {
        let Some(drawer) = &mut self.drawer else {
            return;
        };
        let text = match what {
            Copied::File => drawer.file.read(cx).value(),
            Copied::Command => drawer.command.read(cx).value(),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        let ends = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(drawer) = &mut this.drawer {
                    drawer.copied = None;
                    cx.notify();
                }
            });
        });
        drawer.copied = Some((what, ends));
        if what == Copied::Command {
            cx.emit(AppEvent::Toast("Comando copiado".into()));
        }
        cx.notify();
    }

    // --- Changing it ---------------------------------------------------------------------

    /// Says what the drawer is doing, unless it is at something already.
    fn begin(&mut self, doing: Doing, cx: &mut Context<Self>) -> Option<String> {
        let drawer = self.drawer.as_mut()?;
        if drawer.doing.is_some() {
            return None;
        }
        drawer.doing = Some(doing);
        cx.notify();
        Some(drawer.id.clone())
    }

    fn sync(&mut self, address: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.begin(Doing::Syncing, cx) else {
            return;
        };
        let api = self.host.api.clone();
        let work = async move { api.import_skill(&address, None, false).await };
        self.host
            .ask_in(work, window, cx, move |this, answer, window, cx| {
                if let Some(drawer) = this.drawer_of(&id) {
                    drawer.doing = None;
                }
                let says = match answer {
                    Ok(import) => {
                        let commit = import.skill.about.commit();
                        this.catalog.put(import.skill);
                        this.fill_if(&id, window, cx);
                        format!("Sincronizada con GitHub ({commit})")
                    }
                    Err(err) => format!("No se pudo sincronizar: {err}"),
                };
                cx.emit(AppEvent::Toast(says));
                cx.notify();
            });
    }

    fn delete(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(id) = self.begin(Doing::Deleting, cx) else {
            return;
        };
        let (api, asked) = (self.host.api.clone(), id.clone());
        let work = async move { api.delete_skill(&asked).await };
        self.host.ask(work, cx, move |this, answer, cx| {
            let says = match answer {
                Ok(()) => {
                    this.catalog.remove(&id);
                    if this.drawer_of(&id).is_some() {
                        this.drawer = None;
                    }
                    format!("{name} eliminada del catálogo")
                }
                Err(err) => {
                    if let Some(drawer) = this.drawer_of(&id) {
                        drawer.doing = None;
                    }
                    format!("No se pudo eliminar: {err}")
                }
            };
            cx.emit(AppEvent::Toast(says));
            cx.notify();
        });
    }

    fn ask_to_delete(&mut self, asks: bool, cx: &mut Context<Self>) {
        if let Some(drawer) = &mut self.drawer {
            drawer.deleting = asks;
            cx.notify();
        }
    }

    // --- Drawing -------------------------------------------------------------------------

    /// At the right of the window, over the rest.
    pub(super) fn draw_drawer(
        &self,
        drawer: &Drawer,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let skill = self.catalog.opened(&drawer.id);
        let body = match (skill, &drawer.error) {
            (Some(skill), _) => match drawer.tab {
                Tab::Preview => {
                    let content = div().p_5().child(preview(drawer));
                    kit::scrolls("preview", &drawer.scroll, content)
                }
                Tab::Files => files(drawer, skill, cx),
                Tab::Install => {
                    let content = div().p_5().child(self.ways_to_install(drawer, skill, cx));
                    kit::scrolls("ways", &drawer.scroll, content)
                }
            },
            (None, Some(error)) => div().p_5().child(
                div()
                    .text_color(color(theme::WARNING))
                    .child(format!("No se pudo abrir: {error}")),
            ),
            (None, None) => div().p_5().child(kit::muted("Cargando…")),
        };
        let panel = div()
            .occlude()
            .h_full()
            .w(px(WIDTH))
            .max_w_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::RAISED))
            .shadow_lg()
            .child(self.heading(drawer, skill, cx))
            .child(div().flex_1().min_h_0().child(body));
        // Only what is outside of the panel, as in the pop-ups.
        let outside = cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_drawer(cx));
        let behind = div()
            .id("behind-the-drawer")
            .size_full()
            .flex()
            .justify_end()
            .bg(rgba(0x00000080))
            .on_mouse_down(MouseButton::Left, outside)
            .child(panel);
        kit::over(behind, window)
    }

    fn heading(&self, drawer: &Drawer, skill: Option<&Arc<Skill>>, cx: &Context<Self>) -> Div {
        let about = skill.map(|skill| &skill.about);
        let about = about.or_else(|| self.catalog.about(&drawer.id));
        let name = about.map_or("…", |about| about.name.as_str()).to_owned();
        let badges = about.map(|about| {
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(parts::invocation(&about.slug))
                .child(parts::category(about))
                .child(parts::source(about))
        });
        let description = about.map(|about| {
            div()
                .id("description")
                // The longest is over a thousand letters: the files keep most of the drawer.
                .max_h(px(110.))
                .overflow_y_scroll()
                .child(about.description.clone())
        });
        let tabs = {
            let names = Tab::ALL.map(|tab| SharedString::from(tab.name()));
            let current = Tab::ALL.iter().position(|tab| *tab == drawer.tab);
            let view = cx.weak_entity();
            kit::tabs("tab", &names, current.unwrap_or(0), move |ix, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(drawer) = &mut this.drawer {
                        drawer.tab = Tab::ALL[ix];
                        // Each begins at its top.
                        drawer.scroll = ScrollHandle::new();
                        cx.notify();
                    }
                });
            })
        };
        div()
            .flex_none()
            .p_5()
            .pb_3()
            .flex()
            .flex_col()
            .gap_3()
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(kit::strong(name).text_size(px(20.)).truncate())
                            .children(badges),
                    )
                    .child(
                        kit::tool("close-drawer", Icon::Close, "Cerrar")
                            .on_click(cx.listener(|this, _, _, cx| this.close_drawer(cx))),
                    ),
            )
            .children(description)
            .children(skill.and_then(|skill| self.changes(drawer, skill, cx)))
            .child(tabs)
    }

    /// What this person may do to it.
    fn changes(&self, drawer: &Drawer, skill: &Arc<Skill>, cx: &Context<Self>) -> Option<Div> {
        let about = &skill.about;
        let busy = drawer.doing.is_some();
        let mine = about.can_change(self.host.me(cx), self.host.is_admin(cx));
        let sync = about.sync_address().map(|address| {
            let says = match drawer.doing {
                Some(Doing::Syncing) => "Sincronizando…",
                _ => "Sync from GitHub",
            };
            let sync = parts::action("sync", Icon::Refresh, says, true).on_click(
                cx.listener(move |this, _, window, cx| this.sync(address.clone(), window, cx)),
            );
            kit::off_if(busy, sync)
        });
        let edit = (mine && about.repo().is_none()).then(|| {
            let skill = skill.clone();
            parts::action("edit", Icon::Pencil, "Editar", true).on_click(cx.listener(
                move |this, _, window, cx| this.open_form(Some(skill.clone()), window, cx),
            ))
        });
        let delete = mine.then(|| self.deletion(drawer, about, cx));
        if sync.is_none() && !mine {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .children(sync)
                .children(edit)
                .children(delete),
        )
    }

    fn deletion(&self, drawer: &Drawer, about: &About, cx: &Context<Self>) -> Div {
        if !drawer.deleting {
            let ask = parts::action("delete", Icon::Trash, "Eliminar", false)
                .on_click(cx.listener(|this, _, _, cx| this.ask_to_delete(true, cx)));
            return div().child(ask);
        }
        let name = about.name.clone();
        let yes = kit::danger("delete-yes", "Sí, eliminar")
            .on_click(cx.listener(move |this, _, _, cx| this.delete(name.clone(), cx)));
        div()
            .flex()
            .items_center()
            .gap_2()
            .child("¿Eliminar del catálogo?")
            .child(kit::off_if(drawer.doing.is_some(), yes))
            .child(
                kit::quiet("delete-no", "No")
                    .on_click(cx.listener(|this, _, _, cx| this.ask_to_delete(false, cx))),
            )
    }

    fn ways_to_install(&self, drawer: &Drawer, skill: &Arc<Skill>, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.with_a_click(&skill.about, cx))
            .child(self.in_a_terminal(drawer, &skill.about, cx))
            .child(self.by_hand(skill, cx))
    }

    fn with_a_click(&self, about: &About, cx: &Context<Self>) -> Div {
        let installing = self.installing.contains(&about.id);
        let says = match installing {
            true => "Instalando…",
            false => "Instalar en este equipo",
        };
        let id = about.id.clone();
        let install = kit::primary("install-here", says)
            .on_click(cx.listener(move |this, _, window, cx| this.install(&id, window, cx)));
        parts::highlighted()
            .child(kit::strong("Instalar con un clic"))
            .child(kit::small(format!(
                "La app de escritorio escribe el skill en ~/.claude/skills/{}/: Claude Code lo usa \
                 en todos tus proyectos.",
                about.slug
            )))
            .child(div().flex().child(kit::off_if(installing, install)))
    }

    fn in_a_terminal(&self, drawer: &Drawer, about: &About, cx: &Context<Self>) -> Div {
        let view = cx.weak_entity();
        let at = SCOPES.iter().position(|(it, _)| *it == drawer.scope);
        let names = SCOPES.map(|(_, name)| SharedString::from(name));
        let scopes = kit::tabs("scope", &names, at.unwrap_or(0), move |ix, window, cx| {
            let _ = view.update(cx, |this, cx| {
                if let Some(drawer) = &mut this.drawer {
                    drawer.scope = SCOPES[ix].0;
                }
                this.write_command(window, cx);
            });
        });
        let view = cx.weak_entity();
        let at = SHELLS.iter().position(|(it, _)| *it == drawer.shell);
        let names = SHELLS.map(|(_, name)| SharedString::from(name));
        let shells = kit::tabs("shell", &names, at.unwrap_or(0), move |ix, window, cx| {
            let _ = view.update(cx, |this, cx| {
                if let Some(drawer) = &mut this.drawer {
                    drawer.shell = SHELLS[ix].0;
                }
                this.write_command(window, cx);
            });
        });
        let group = || {
            div()
                .p_1()
                .rounded_lg()
                .border_1()
                .border_color(color(theme::BORDER))
        };
        let copied = matches!(drawer.copied, Some((Copied::Command, _)));
        let (glyph, says) = match copied {
            true => (Icon::Check, "Copiado"),
            false => (Icon::Copy, "Copiar"),
        };
        let copy = drawer.has_command.then(|| {
            parts::action("copy-command", glyph, says, true)
                .on_click(cx.listener(|this, _, _, cx| this.copy(Copied::Command, cx)))
        });

        let folder = skill_dir(&about.slug, drawer.scope);
        let whose = match drawer.scope {
            Scope::Project => "(ejecútalo en la raíz del proyecto).",
            Scope::Global => "(para todos tus proyectos).",
        };
        let git = match about.repo() {
            Some(_) => " Necesita git.",
            None => "",
        };
        let command = match drawer.has_command {
            true => kit::boxed()
                .font_family(MONO)
                .text_size(px(12.))
                .line_height(px(18.))
                .child(Textarea::new(&drawer.command)),
            false => div()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(tint(theme::WARNING, 0.4))
                .bg(tint(theme::WARNING, 0.1))
                .text_size(px(12.))
                .child(format!(
                    "Este skill no se puede escribir en línea con PowerShell. Descárgalo y \
                     descomprímelo en {folder}."
                )),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(Icon::Terminal, 15.))
                    .child(kit::strong("Inicializar en Terminal")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(group().child(scopes))
                    .child(group().child(shells))
                    .child(div().flex_1())
                    .children(copy),
            )
            .child(kit::small(format!("Lo deja en {folder}/ {whose}{git}")))
            .child(command)
    }

    fn by_hand(&self, skill: &Arc<Skill>, cx: &Context<Self>) -> Div {
        let about = &skill.about;
        let id = about.id.clone();
        let zip = parts::action("zip", Icon::Download, "Descargar .zip", true)
            .on_click(cx.listener(move |this, _, _, cx| this.save_zip(&id, cx)));
        let written = skill.clone();
        let only_md = parts::action("skill-md", Icon::File, SKILL_MD, true).on_click(cx.listener(
            move |this, _: &ClickEvent, _, cx| {
                let work = download_skill_md(written.clone());
                this.host
                    .ask(work, cx, |this, answer, cx| this.saved(answer, cx));
            },
        ));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(kit::strong("Descargar"))
            .child(kit::small(format!(
                "El .zip trae la carpeta {}/: descomprímela en .claude/skills/.",
                about.slug
            )))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(kit::off_if(self.saving.contains(&about.id), zip))
                    .child(only_md),
            )
    }
}

fn preview(drawer: &Drawer) -> Div {
    let front = drawer.front.iter().map(|(key, value)| {
        div()
            .flex()
            .gap_4()
            .child(kit::muted(key.clone()).flex_none().w(px(110.)).truncate())
            .child(div().flex_1().min_w_0().child(value.clone()))
    });
    let front = (!drawer.front.is_empty()).then(|| {
        div()
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::BACKGROUND))
            .font_family(MONO)
            .text_size(px(12.))
            .line_height(px(18.))
            .children(front)
    });
    div()
        .flex()
        .flex_col()
        .gap_4()
        .children(front)
        .child(markdown(&format!("skill-{}", drawer.id), &drawer.body))
}

/// Its files at the left, and what the chosen one says. Each side scrolls by itself: some
/// skills have a hundred.
fn files(drawer: &Drawer, skill: &Skill, cx: &Context<Skills>) -> Div {
    let paths = skill.bundle().into_iter().enumerate();
    let rows = paths.map(|(ix, (path, _))| {
        let current = path == drawer.path;
        let chosen = path.to_owned();
        let row = div()
            .id(("file", ix))
            .flex_none()
            .h(px(28.))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .cursor_pointer()
            .font_family(MONO)
            .text_size(px(12.))
            .tooltip(tip(chosen.clone().into()))
            .child(icon(Icon::File, 13.))
            .child(div().min_w_0().truncate().child(chosen.clone()))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(drawer) = &mut this.drawer {
                    drawer.path = chosen.clone();
                }
                this.read_file(window, cx);
            }));
        match current {
            true => row.bg(tint(theme::PRIMARY, 0.15)),
            false => row
                .text_color(color(theme::MUTED))
                .hover(|s| s.bg(color(theme::HOVER))),
        }
    });
    let rows: Vec<_> = rows.collect();
    let list = div().p_3().flex().flex_col().children(rows);
    let copied = matches!(drawer.copied, Some((Copied::File, _)));
    let (glyph, says) = match copied {
        true => (Icon::Check, "Copiado".to_owned()),
        false => (Icon::Copy, format!("Copiar {}", drawer.path)),
    };
    let copy = kit::tool("copy-file", glyph, says)
        .on_click(cx.listener(|this, _, _, cx| this.copy(Copied::File, cx)));
    let reader = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .p_3()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    kit::small(drawer.path.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(MONO),
                )
                .child(copy),
        )
        .child(
            kit::boxed()
                .flex_1()
                .min_h_0()
                .font_family(MONO)
                .text_size(px(12.))
                .line_height(px(18.))
                .child(Textarea::new(&drawer.file)),
        );
    div()
        .size_full()
        .flex()
        .child(
            div()
                .flex_none()
                .w(px(230.))
                .h_full()
                .border_r_1()
                .border_color(color(theme::BORDER))
                .child(kit::scrolls("files", &drawer.files_scroll, list)),
        )
        .child(reader)
}
