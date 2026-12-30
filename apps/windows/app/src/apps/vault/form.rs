//! Saving a secret and changing one, and the admins' reset of someone's PIN: the web's
//! `VaultModals.tsx`.

use gpui::{
    AppContext as _, Context, Div, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::api::normalize_for_search;
use slack_core::apps::vault::{
    Draft, MAX_NAME, MAX_PASSWORD, MAX_USERNAME, MAX_WEBSITE, Refused, Secret, generate_password,
    normalize_website,
};
use slack_core::model::{ChannelType, Role};
use slack_core::store::{SidebarRow, Target};
use zeroize::Zeroizing;

use super::lock::Lock;
use super::{ask, ask_in, label_of};
use crate::apps::Host;
use crate::assets::{Icon, icon};
use crate::theme::{self, color};
use crate::ui::kit::{self, PeopleChanged, PeoplePicker, Picked, Select};

pub enum FormEvent {
    Close,
    /// The secret, as it is now, and what to say of it.
    Saved(Secret, String),
    Toast(String),
}

pub struct SecretForm {
    host: Host,
    lock: Entity<Lock>,
    /// Absent for a new one.
    editing: Option<Secret>,
    name: Entity<InputState>,
    website: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    /// There is a password in its field.
    typed: bool,
    visible: bool,
    channel: Entity<Select>,
    /// Who else may see it.
    people: Entity<PeoplePicker>,
    _chosen: Subscription,
    card: bool,
    busy: bool,
    error: Option<String>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FormEvent> for SecretForm {}

/// The conversations a secret can be filed under, as the sidebar calls them.
fn places(host: &Host, cx: &gpui::App) -> Vec<(String, SharedString)> {
    let store = &host.chat.read(cx).store;
    let me = &store.me().user_id;
    let mine = |id: &String| {
        store.channel(id).is_some_and(|channel| {
            channel.kind != ChannelType::Private || channel.members.contains(me)
        })
    };
    let rows = store.sidebar(false).into_iter();
    let ids = rows.filter_map(|row| match row {
        SidebarRow::Conversation(row) => match row.target {
            Target::Channel(id) => Some(id),
            Target::Person(_) => None,
        },
        SidebarRow::Section(_) => None,
    });
    let mut places: Vec<(String, String)> = ids
        .filter(mine)
        .map(|id| {
            let label = label_of(host, &id, cx);
            (id, label)
        })
        .collect();
    // The channels (#) before the people (@).
    places.sort_by_cached_key(|(_, label)| normalize_for_search(label));
    places
        .into_iter()
        .map(|(id, label)| (id, label.into()))
        .collect()
}

impl SecretForm {
    pub fn new(
        host: Host,
        lock: Entity<Lock>,
        editing: Option<Secret>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let was = |of: fn(&Secret) -> Option<String>| {
            let value = editing.as_ref().and_then(of);
            value.unwrap_or_default()
        };
        let name = was(|it| Some(it.name.clone()));
        let website = was(|it| it.website.clone());
        let username = was(|it| it.username.clone());
        let mut field = |placeholder, value: &str, max: usize| {
            let input = kit::input(placeholder, value, window, cx);
            input.update(cx, |input, cx| {
                input.set_validator(move |text, _| text.chars().count() <= max, cx);
            });
            input
        };
        let name = field("AWS console (prod)", &name, MAX_NAME);
        let website = field("https://console.aws.amazon.com", &website, MAX_WEBSITE);
        let username = field("admin@mindfultech.ec", &username, MAX_USERNAME);
        let password = match editing {
            Some(_) => field("Leave empty to keep the current one", "", MAX_PASSWORD),
            None => field("", "", MAX_PASSWORD),
        };
        password.update(cx, |input, cx| input.set_masked(true, window, cx));
        name.update(cx, |input, cx| input.focus(window, cx));

        let mut places = places(&host, cx);
        let here = match &editing {
            Some(secret) => {
                // An admin who isn't in it can leave it where it is.
                if !places.iter().any(|(id, _)| *id == secret.channel_id) {
                    let current = "(its current channel)".into();
                    places.insert(0, (secret.channel_id.clone(), current));
                }
                secret.channel_id.clone()
            }
            None => places.first().map(|(id, _)| id.clone()).unwrap_or_default(),
        };
        let channel = cx.new(|_| Select::new(places, here));
        let allowed = editing.as_ref().map(|it| it.allowed_user_ids.clone());
        let owner = Self::owner(&host, editing.as_ref(), cx);
        let (people, _chosen) = Self::picker(&host, owner, allowed.unwrap_or_default(), window, cx);

        let mut _subscriptions = vec![
            cx.subscribe(&channel, |_, _, _: &Picked, cx| cx.notify()),
            cx.subscribe(&password, |this, input, event, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = Zeroizing::new(input.read(cx).value().to_string());
                    this.typed = !text.trim().is_empty();
                }
            }),
        ];
        for input in [&name, &website, &username, &password] {
            _subscriptions.push(
                cx.subscribe_in(input, window, |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }),
            );
        }
        Self {
            host,
            lock,
            editing,
            name,
            website,
            username,
            password,
            typed: false,
            visible: false,
            channel,
            people,
            _chosen,
            card: false,
            busy: false,
            error: None,
            scroll: ScrollHandle::new(),
            _subscriptions,
        }
    }

    /// Whoever saved it, or saves it now: they always see it.
    fn owner(host: &Host, editing: Option<&Secret>, cx: &Context<Self>) -> String {
        match editing {
            Some(secret) => secret.created_by.clone(),
            None => host.me(cx).to_owned(),
        }
    }

    fn picker(
        host: &Host,
        owner: String,
        chosen: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<PeoplePicker>, Subscription) {
        let chat = host.chat.clone();
        let people = cx.new(|cx| PeoplePicker::new(chat, chosen, vec![owner], false, window, cx));
        let events = cx.subscribe(&people, |_, _, _: &PeopleChanged, cx| cx.notify());
        (people, events)
    }

    /// The people of the chosen channel who can be given it.
    fn channel_people(&self, cx: &Context<Self>) -> Vec<String> {
        let owner = Self::owner(&self.host, self.editing.as_ref(), cx);
        let members = self
            .host
            .chat
            .read(cx)
            .store
            .members(self.channel.read(cx).value());
        let team = members.into_iter().filter(|user| user.role != Role::Guest);
        team.map(|user| user.user_id)
            .filter(|id| *id != owner)
            .collect()
    }

    fn add_channel_people(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut chosen = self.people.read(cx).chosen().to_vec();
        for id in self.channel_people(cx) {
            if !chosen.contains(&id) {
                chosen.push(id);
            }
        }
        let owner = Self::owner(&self.host, self.editing.as_ref(), cx);
        (self.people, self._chosen) = Self::picker(&self.host, owner, chosen, window, cx);
        cx.notify();
    }

    fn show(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.visible = visible;
        self.password
            .update(cx, |input, cx| input.set_masked(!visible, window, cx));
        cx.notify();
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let password = generate_password();
        self.password.update(cx, |input, cx| {
            input.set_value(password.to_string(), window, cx)
        });
        self.typed = true;
        self.show(true, window, cx);
    }

    fn website_is_wrong(&self, cx: &Context<Self>) -> bool {
        let website = self.website.read(cx).value();
        !website.trim().is_empty() && normalize_website(&website).is_none()
    }

    fn can_save(&self, cx: &Context<Self>) -> bool {
        !self.busy
            && !self.name.read(cx).value().trim().is_empty()
            && (self.editing.is_some() || self.typed)
            && !self.channel.read(cx).value().is_empty()
            && !self.website_is_wrong(cx)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_save(cx) {
            return;
        }
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let draft = Draft {
            channel_id: self.channel.read(cx).value().to_owned(),
            name: text(&self.name),
            username: text(&self.username),
            website: text(&self.website),
            password: Zeroizing::new(text(&self.password)),
            allowed: self.people.read(cx).chosen().to_vec(),
            card: self.card && self.editing.is_none(),
        };
        let id = self.editing.as_ref().map(|it| it.secret_id.clone());
        let open = self.lock.update(cx, |lock, cx| lock.unlocked(cx));
        self.busy = true;
        self.error = None;
        cx.notify();
        let (api, card) = (self.host.api.clone(), draft.card);
        let work = async move {
            match (id, open) {
                (Some(id), Some(open)) => {
                    let secret = api.vault_change(&id, &draft, &open).await?;
                    let says = format!("{} updated", secret.name);
                    Ok((secret, says))
                }
                // It closed meanwhile, and this form goes with it.
                (Some(_), None) => Err(Refused::new("The Vault is locked: enter your PIN")),
                (None, _) => {
                    let saved = api.vault_create(&draft).await?;
                    let name = &saved.secret.name;
                    let says = match card && !saved.shared {
                        true => format!("{name} saved, but the chat card couldn't be posted"),
                        false => format!("{name} saved to the Vault"),
                    };
                    Ok((saved.secret, says))
                }
            }
        };
        ask_in(&self.host, work, window, cx, |this, answer, window, cx| {
            this.busy = false;
            match answer {
                Ok((secret, says)) => {
                    this.password
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    cx.emit(FormEvent::Saved(secret, says));
                }
                Err(no) => this.error = Some(no.message),
            }
            cx.notify();
        });
    }

    // --- Drawing -------------------------------------------------------------------------

    fn password(&self, cx: &Context<Self>) -> Div {
        let label = match self.editing {
            Some(_) => "New password",
            None => "Password",
        };
        let generate = kit::link("generate", "Generate strong password")
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(12.))
            .on_click(cx.listener(|this, _, window, cx| this.generate(window, cx)));
        let (eye, says) = match self.visible {
            true => (Icon::EyeOff, "Hide password"),
            false => (Icon::Eye, "Show password"),
        };
        let visible = self.visible;
        let row =
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    kit::boxed()
                        .flex_1()
                        .min_w_0()
                        .font_family(crate::ui::MONO)
                        .child(Input::new(&self.password)),
                )
                .child(kit::tool("eye", eye, says).on_click(
                    cx.listener(move |this, _, window, cx| this.show(!visible, window, cx)),
                ));
        labelled(label, Some(generate), row)
    }

    fn access(&self, cx: &Context<Self>) -> Div {
        let everyone = (!self.channel_people(cx).is_empty()).then(|| {
            kit::link("everyone", "+ Everyone in this channel")
                .text_size(px(12.))
                .on_click(cx.listener(|this, _, window, cx| this.add_channel_people(window, cx)))
        });
        let owner = Self::owner(&self.host, self.editing.as_ref(), cx);
        let who = match owner == self.host.me(cx) {
            true => "You".to_owned(),
            false => self.host.name_of(&owner, cx),
        };
        let about = format!(
            "{who} and admins always can. Pick the teammates who may reveal and copy it ({} \
             selected).",
            self.people.read(cx).chosen().len()
        );
        let picker = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(kit::small(about))
            .child(self.people.clone());
        labelled("Who can see it", everyone, picker)
    }
}

/// A field with its name above, and at its right something that fills it.
fn labelled(label: &'static str, does: Option<impl IntoElement>, content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    kit::strong(label)
                        .text_size(px(12.))
                        .text_color(color(theme::MUTED)),
                )
                .children(does),
        )
        .child(content)
}

impl Render for SecretForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, yes) = match self.editing {
            Some(_) => ("Edit Secret", "Save changes"),
            None => ("Create Secret", "Save secret"),
        };
        let yes = if self.busy { "Encrypting…" } else { yes };
        let line = |input: &Entity<InputState>| kit::boxed().child(Input::new(input));
        let wrong = self.website_is_wrong(cx).then(|| {
            kit::small("Use a web address like https://example.com")
                .text_color(color(theme::DANGER))
        });
        let card = self.editing.is_none().then(|| {
            kit::check("card", self.card, "Also post a 🔒 card in the channel").on_click(
                cx.listener(|this, _, _, cx| {
                    this.card = !this.card;
                    cx.notify();
                }),
            )
        });
        let note = div()
            .px_3()
            .py_2()
            .flex()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .child(icon(Icon::Lock, 14.).text_color(color(theme::ACCENT)))
            .child(div().flex_1().min_w_0().child(kit::small(
                "Encrypted with AWS KMS before it's stored. Revealing it asks for the Vault PIN, \
                 and every reveal is logged.",
            )));
        let website = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(line(&self.website))
            .children(wrong);
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(kit::field("Title", line(&self.name)))
            .child(kit::field("URL", website))
            .child(kit::field("Username", line(&self.username)))
            .child(self.password(cx))
            .child(kit::field("Project / channel", self.channel.clone()))
            .child(self.access(cx))
            .children(card)
            .children(self.error.clone().map(|error| kit::told(error, false)))
            .child(note);
        let buttons = vec![
            kit::quiet("form-no", "Cancel")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Close)))
                .into_any_element(),
            kit::off_if(!self.can_save(cx), kit::primary("form-yes", yes))
                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
                .into_any_element(),
        ];
        let view = cx.weak_entity();
        kit::dialog(title, 540., &self.scroll, body, buttons, move |_, cx| {
            let _ = view.update(cx, |_, cx| cx.emit(FormEvent::Close));
        })
    }
}

// --- A forgotten PIN ---------------------------------------------------------------------

/// Of the admins: that person chooses another one the next time they open the Vault.
pub struct ResetPin {
    host: Host,
    people: Entity<PeoplePicker>,
    busy: bool,
    scroll: ScrollHandle,
    _chosen: Subscription,
}

impl EventEmitter<FormEvent> for ResetPin {}

impl ResetPin {
    pub fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let chat = host.chat.clone();
        let people = cx.new(|cx| PeoplePicker::new(chat, Vec::new(), Vec::new(), true, window, cx));
        let _chosen = cx.subscribe(&people, |_, _, _: &PeopleChanged, cx| cx.notify());
        Self {
            host,
            people,
            busy: false,
            scroll: ScrollHandle::new(),
            _chosen,
        }
    }

    fn chosen(&self, cx: &Context<Self>) -> Option<(String, String)> {
        let id = self.people.read(cx).chosen().first()?.clone();
        let name = self.host.name_of(&id, cx);
        Some((id, name))
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        let (false, Some((id, name))) = (self.busy, self.chosen(cx)) else {
            return;
        };
        self.busy = true;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.vault_reset_pin(&id).await };
        ask(&self.host, work, cx, move |this, answer, cx| {
            this.busy = false;
            match answer {
                Ok(()) => {
                    cx.emit(FormEvent::Toast(format!("{name}'s Vault PIN was reset")));
                    cx.emit(FormEvent::Close);
                }
                Err(no) => cx.emit(FormEvent::Toast(no.message)),
            }
            cx.notify();
        });
    }
}

impl Render for ResetPin {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.chosen(cx);
        let yes = match (&chosen, self.busy) {
            (_, true) => "Resetting…".to_owned(),
            (Some((_, name)), _) => format!("Reset {name}'s PIN"),
            (None, _) => "Reset PIN".to_owned(),
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(kit::muted(
                "For someone who forgot theirs: they'll choose a new PIN the next time they open \
                 the Vault. Their secrets stay as they are.",
            ))
            .child(self.people.clone());
        let buttons = vec![
            kit::quiet("reset-no", "Cancel")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Close)))
                .into_any_element(),
            kit::off_if(
                chosen.is_none() || self.busy,
                kit::primary("reset-yes", yes),
            )
            .on_click(cx.listener(|this, _, _, cx| this.reset(cx)))
            .into_any_element(),
        ];
        let view = cx.weak_entity();
        kit::dialog(
            "Reset a Vault PIN",
            440.,
            &self.scroll,
            body,
            buttons,
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(FormEvent::Close));
            },
        )
    }
}
