//! The team, for its admins (Settings → Team, the web's `AdminPanel.tsx`): inviting someone by
//! email as Staff or Admin, everyone's role and state, and taking someone out. Guests come from
//! a channel's invitations, not from here.

use std::collections::HashMap;

use gpui::{
    AppContext as _, Context, Div, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::apps::team::{
    AccountStatus, MAX_DISPLAY_NAME, Member, ROLES, looks_like_email, role_id, role_label,
};
use slack_core::model::Role;

use super::{AppEvent, Host};
use crate::assets::Icon;
use crate::theme::{self, color};
use crate::ui::avatar;
use crate::ui::kit::{self, Picked, Select};

pub struct Team {
    host: Host,
    /// `None`: on their way.
    members: Option<Vec<Member>>,
    unreachable: Option<String>,
    email: Entity<InputState>,
    name: Entity<InputState>,
    /// Of whoever is being invited.
    role: Entity<Select>,
    inviting: bool,
    error: Option<String>,
    /// The role of each one that can be changed.
    roles: HashMap<String, (Entity<Select>, Subscription)>,
    /// The one being changed, or taken out.
    changing: Option<String>,
    /// About to be taken out: a second click does it.
    removing: Option<String>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<AppEvent> for Team {}

impl crate::apps::Sheet for Team {}

fn role_options() -> Vec<(String, SharedString)> {
    ROLES
        .map(|role| (role_id(role).to_owned(), role_label(role).into()))
        .to_vec()
}

fn role_of(id: &str) -> Role {
    ROLES
        .into_iter()
        .find(|role| role_id(*role) == id)
        .unwrap_or_default()
}

impl Team {
    pub fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let email = kit::input("name@company.com", "", window, cx);
        let name = kit::input("Name (optional)", "", window, cx);
        name.update(cx, |name, cx| {
            let fits = |text: &str, _: &mut gpui::App| text.chars().count() <= MAX_DISPLAY_NAME;
            name.set_validator(fits, cx);
        });
        let role = cx.new(|_| Select::new(role_options(), role_id(Role::Member)));
        let _subscriptions = [&email, &name].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.invite(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            })
        });
        email.update(cx, |email, cx| email.focus(window, cx));
        let mut this = Self {
            host,
            members: None,
            unreachable: None,
            email,
            name,
            role,
            inviting: false,
            error: None,
            roles: HashMap::new(),
            changing: None,
            removing: None,
            scroll: ScrollHandle::new(),
            _subscriptions,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.unreachable = None;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.team().await };
        self.host.ask(work, cx, |this, answer, cx| {
            match answer {
                Ok(members) => {
                    for member in &members {
                        this.offer_roles(member, cx);
                    }
                    this.members = Some(members);
                }
                Err(err) => this.unreachable = Some(err.message),
            }
            cx.notify();
        });
    }

    /// Not of a guest's, nor of one's own: the team can't be left without its last admin.
    fn offer_roles(&mut self, member: &Member, cx: &mut Context<Self>) {
        if member.role == Role::Guest || member.user_id == self.host.me(cx) {
            self.roles.remove(&member.user_id);
            return;
        }
        if let Some((select, _)) = self.roles.get(&member.user_id) {
            return select.update(cx, |select, cx| select.set(role_id(member.role), cx));
        }
        let select = cx.new(|_| Select::new(role_options(), role_id(member.role)));
        let id = member.user_id.clone();
        let picked = cx.subscribe(&select, move |this, _, Picked(role), cx| {
            this.change_role(&id, role_of(role), cx)
        });
        self.roles.insert(member.user_id.clone(), (select, picked));
    }

    /// The directory of the chat, where people are found, changed too.
    fn refresh_people(&self, cx: &Context<Self>) {
        let list = r#"{"action":"user","op":"list"}"#;
        self.host.chat.read(cx).send_raw(list.into());
    }

    fn may_invite(&self, cx: &Context<Self>) -> bool {
        !self.inviting && looks_like_email(self.email.read(cx).value().trim())
    }

    fn invite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.may_invite(cx) {
            return;
        }
        self.inviting = true;
        self.error = None;
        cx.notify();
        let email = self.email.read(cx).value().to_string();
        let name = self.name.read(cx).value().to_string();
        let role = role_of(self.role.read(cx).value());
        let api = self.host.api.clone();
        let work = async move { api.invite_to_team(&email, &name, role).await };
        self.host
            .ask_in(work, window, cx, |this, answer, window, cx| {
                this.inviting = false;
                match answer {
                    Ok(member) => this.invited(member, window, cx),
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
    }

    fn invited(&mut self, member: Member, window: &mut Window, cx: &mut Context<Self>) {
        for input in [&self.email, &self.name] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.role
            .update(cx, |role, cx| role.set(role_id(Role::Member), cx));
        cx.emit(AppEvent::Toast(format!(
            "Invitation sent to {}.",
            member.email
        )));
        self.offer_roles(&member, cx);
        let members = self.members.get_or_insert_default();
        members.retain(|it| it.user_id != member.user_id);
        members.insert(0, member);
        self.refresh_people(cx);
    }

    fn change_role(&mut self, user_id: &str, role: Role, cx: &mut Context<Self>) {
        let mut members = self.members.iter().flatten();
        let Some(member) = members.find(|it| it.user_id == user_id) else {
            return;
        };
        let before = member.clone();
        if before.role == role {
            return;
        }
        // One at a time: the choice goes back to what it is.
        if self.changing.is_some() {
            return self.offer_roles(&before, cx);
        }
        self.changing = Some(user_id.to_owned());
        cx.notify();
        let (api, id) = (self.host.api.clone(), user_id.to_owned());
        let work = async move { api.set_team_role(&id, role).await };
        self.host.ask(work, cx, move |this, answer, cx| {
            this.changing = None;
            match answer {
                Ok(member) => {
                    let label = role_label(role);
                    let says = format!("{} is now {label}.", member.display_name);
                    cx.emit(AppEvent::Toast(says));
                    this.offer_roles(&member, cx);
                    let mut members = this.members.iter_mut().flatten();
                    if let Some(old) = members.find(|it| it.user_id == member.user_id) {
                        *old = member;
                    }
                    this.refresh_people(cx);
                }
                Err(err) => {
                    this.offer_roles(&before, cx);
                    cx.emit(AppEvent::Toast(err.message));
                }
            }
            cx.notify();
        });
    }

    fn remove(&mut self, member: &Member, cx: &mut Context<Self>) {
        if self.changing.is_some() {
            return;
        }
        self.changing = Some(member.user_id.clone());
        cx.notify();
        let (api, id) = (self.host.api.clone(), member.user_id.clone());
        let work = async move { api.remove_from_team(&id).await };
        let (id, name) = (member.user_id.clone(), member.display_name.clone());
        self.host.ask(work, cx, move |this, answer, cx| {
            this.changing = None;
            this.removing = None;
            match answer {
                Ok(()) => {
                    this.roles.remove(&id);
                    if let Some(members) = &mut this.members {
                        members.retain(|it| it.user_id != id);
                    }
                    let says = format!("{name} was removed from the platform.");
                    cx.emit(AppEvent::Toast(says));
                    this.refresh_people(cx);
                }
                Err(err) => cx.emit(AppEvent::Toast(err.message)),
            }
            cx.notify();
        });
    }

    // --- Drawing -------------------------------------------------------------------------

    fn invitation(&self, cx: &Context<Self>) -> Div {
        let yes = match self.inviting {
            true => "Sending…",
            false => "Send invitation",
        };
        let field =
            |input: &Entity<InputState>| kit::boxed().flex_1().min_w_0().child(Input::new(input));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(kit::strong("Invite someone"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(field(&self.email))
                    .child(field(&self.name))
                    .child(div().flex_none().w(px(110.)).child(self.role.clone())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        kit::off_if(!self.may_invite(cx), kit::primary("invite", yes))
                            .on_click(cx.listener(|this, _, window, cx| this.invite(window, cx))),
                    )
                    .child(div().flex_1().min_w_0().child(kit::small(
                        "They get an email with a temporary password and set their own on first \
                         sign-in.",
                    ))),
            )
            .children(self.error.clone().map(|error| kit::told(error, false)))
    }

    fn everyone(&self, cx: &Context<Self>) -> Div {
        let title = match &self.members {
            Some(members) => format!("Everyone ({})", members.len()),
            None => "Everyone".to_owned(),
        };
        let unreachable = self.unreachable.clone().map(|error| {
            div()
                .flex()
                .gap_2()
                .text_color(color(theme::DANGER))
                .child(error)
                .child(
                    kit::link("team-again", "Try again")
                        .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                )
        });
        let waits = self.members.is_none() && self.unreachable.is_none();
        let members = self.members.iter().flatten().enumerate();
        let rows: Vec<Div> = members
            .map(|(ix, member)| self.member(ix, member, cx))
            .collect();
        let list = (!rows.is_empty()).then(|| {
            div()
                .rounded_lg()
                .border_1()
                .border_color(color(theme::BORDER))
                .children(rows)
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(kit::strong(title))
            .children(unreachable)
            .children(waits.then(|| kit::muted("Loading…")))
            .children(list)
            .child(kit::small(
                "A new role applies when that person next signs in, or within the hour. Removing \
                 someone deletes their account: they can't sign in again, and what they wrote \
                 stays.",
            ))
    }

    fn member(&self, ix: usize, member: &Member, cx: &Context<Self>) -> Div {
        let me = member.user_id == self.host.me(cx);
        let changing = self.changing.as_ref() == Some(&member.user_id);
        let shown = match member.display_name.is_empty() {
            true => &member.email,
            false => &member.display_name,
        };
        let (state, tone) = match member.status {
            AccountStatus::Invited => ("Invited", theme::WARNING),
            AccountStatus::Active => ("Active", theme::ONLINE),
            AccountStatus::Disabled => ("Disabled", theme::MUTED),
        };
        let name = match me {
            true => format!("{} (you)", member.display_name),
            false => member.display_name.clone(),
        };
        let role = div().flex_none().w(px(104.));
        let role = match self.roles.get(&member.user_id) {
            Some((select, _)) => kit::off_if(changing, role.child(select.clone())),
            None => role.child(kit::small(role_label(member.role)).text_right()),
        };
        let row = div()
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .gap_3()
            .child(avatar(shown, me, 28.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(kit::strong(name).truncate())
                    .child(kit::small(member.email.clone()).truncate()),
            )
            .child(kit::chip(state, tone))
            .child(role);
        // The first has the edge of the list above it.
        let row = match ix {
            0 => row,
            _ => row.border_t_1().border_color(color(theme::BORDER)),
        };
        if me {
            // Under the others' button.
            return row.child(div().flex_none().size(px(30.)));
        }
        let picked = member.clone();
        if self.removing.as_ref() != Some(&member.user_id) {
            let says = "Remove from the platform";
            return row.child(
                kit::tool(("remove", ix), Icon::Trash, says).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.removing = Some(picked.user_id.clone());
                        cx.notify();
                    },
                )),
            );
        }
        let yes = if changing { "Removing…" } else { "Remove" };
        row.child(
            kit::off_if(changing, kit::danger(("remove-yes", ix), yes))
                .on_click(cx.listener(move |this, _, _, cx| this.remove(&picked, cx))),
        )
        .child(
            kit::quiet(("remove-no", ix), "Cancel").on_click(cx.listener(|this, _, _, cx| {
                this.removing = None;
                cx.notify();
            })),
        )
    }
}

impl Render for Team {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.invitation(cx))
            .child(self.everyone(cx));
        let buttons = vec![
            kit::quiet("team-close", "Close")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(AppEvent::Close)))
                .into_any_element(),
        ];
        let view = cx.weak_entity();
        kit::dialog("Team", 720., &self.scroll, body, buttons, move |_, cx| {
            let _ = view.update(cx, |_, cx| cx.emit(AppEvent::Close));
        })
    }
}
