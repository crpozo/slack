//! The list of conversations, by the web app's rules (`apps/web/src/lib/channels.ts` and
//! `Sidebar.tsx`): its sections, the order inside them, and what each row says.

use super::*;

const MAX_PINNED_CHATS: usize = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Pinned,
    /// Channels that inform rather than run a project.
    Knowledge,
    /// Always there, so there is a place to move channels to.
    Marketing,
    Channels,
    /// With people from outside.
    Externals,
    Archived,
    DirectMessages,
}

/// What a channel's name says it is about, or what it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Public,
    News,
    Website,
    App,
    Platform,
    Design,
    Code,
    Money,
    Support,
    Data,
    Marketing,
    Project,
    People,
    External,
    WhatsApp,
    Archived,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Channel(Glyph),
    Person { online: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationRow {
    pub target: Target,
    pub label: String,
    pub mark: Mark,
    pub unread: u32,
    /// For this person: a direct message or a mention.
    pub urgent: bool,
    pub active: bool,
    /// 1 to 3; 0 has none.
    pub priority: u8,
    pub status: ProjectStatus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarRow {
    Section(Section),
    Conversation(ConversationRow),
}

/// What this person can do with a conversation from the list, and how it is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowOptions {
    pub pinned: bool,
    /// The channels it would change places with.
    pub up: Option<String>,
    pub down: Option<String>,
    /// `None`: not theirs to change.
    pub status: Option<ProjectStatus>,
    pub priority: Option<u8>,
    pub section: Option<Section>,
    /// Its name, topic and description.
    pub edits: bool,
    /// It has no board yet: anyone of the team who is in it can give it one.
    pub sets_up: bool,
    pub archives: bool,
    pub deletes: bool,
    pub invites: bool,
}

fn words(name: &str) -> Vec<String> {
    let parts = name.split(|c: char| !c.is_alphanumeric());
    parts
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn is_informational(channel: &Channel) -> bool {
    const NAMES: &str = " news noticias newsletter tools herramientas resources recursos \
        announcement announcements anuncios avisos info links enlaces ";
    if channel.kind == ChannelType::Dm || channel.channel_id == GENERAL_CHANNEL_ID {
        return false;
    }
    channel.informational.unwrap_or_else(|| {
        let says = |word: &String| NAMES.contains(&format!(" {word} "));
        !channel.is_project && words(&channel.name).iter().any(says)
    })
}

/// Its icon: by its name, first match wins; else a board for a project, else people.
fn glyph_of(channel: &Channel) -> Glyph {
    const GLYPHS: [(&str, Glyph); 10] = [
        (" news noticias newsletter press prensa ", Glyph::News),
        (" web website site sitio landing www ", Glyph::Website),
        (" app mobile móvil movil ios android ", Glyph::App),
        (" platform plataforma portal saas suite ", Glyph::Platform),
        (" design diseño draw ux ui brand figma ", Glyph::Design),
        (" api dev code backend frontend infra devops ", Glyph::Code),
        (
            " pay payment payments pago pagos billing finance finanzas invoice factura ",
            Glyph::Money,
        ),
        (" support soporte help ayuda helpdesk ", Glyph::Support),
        (
            " data datos analytics db database report reports ",
            Glyph::Data,
        ),
        (
            " marketing launch lanzamiento announcement announcements anuncio anuncios social ",
            Glyph::Marketing,
        ),
    ];
    if channel.whatsapp.is_some() {
        return Glyph::WhatsApp;
    }
    if channel.kind != ChannelType::Private {
        return Glyph::Public;
    }
    let words = words(&channel.name);
    let says = |names: &str| words.iter().any(|w| names.contains(&format!(" {w} ")));
    let by_name = GLYPHS.iter().find(|(names, _)| says(names));
    by_name.map_or(
        match channel.is_project {
            true => Glyph::Project,
            false => Glyph::People,
        },
        |(_, glyph)| *glyph,
    )
}

impl Store {
    pub fn sidebar(&self, archived_open: bool) -> Vec<SidebarRow> {
        let channels = self.ordered_channels();
        let mut rows = Vec::with_capacity(self.channels.len() + self.users.len() + 6);
        let mut section = |section: Section, always: bool, list: Vec<ConversationRow>| {
            if always || !list.is_empty() {
                rows.push(SidebarRow::Section(section));
                rows.extend(list.into_iter().map(SidebarRow::Conversation));
            }
        };
        let pinned = self.pinned.iter().filter_map(|id| self.channels.get(id));
        section(
            Section::Pinned,
            false,
            pinned
                .filter(|c| !c.archived)
                .map(|c| self.row(c))
                .collect(),
        );
        let of = |wanted: Section| -> Vec<ConversationRow> {
            channels
                .iter()
                .filter(|c| !self.pinned.contains(&c.channel_id) && self.section_of(c) == wanted)
                .map(|c| self.row(c))
                .collect()
        };
        section(Section::Knowledge, false, of(Section::Knowledge));
        section(Section::Marketing, true, of(Section::Marketing));
        section(Section::Channels, true, of(Section::Channels));
        section(Section::Externals, false, of(Section::Externals));

        let mut archived: Vec<&Channel> = self
            .channels
            .values()
            .filter(|c| c.archived && c.kind != ChannelType::Dm)
            .collect();
        archived.sort_by_cached_key(|c| latest_first(c));
        let shown = archived.iter().filter(|_| archived_open);
        section(
            Section::Archived,
            !archived.is_empty(),
            shown.map(|c| self.row(c)).collect(),
        );
        section(Section::DirectMessages, true, self.direct_messages());
        rows
    }

    /// Every channel that isn't archived: the ones they placed, in their order; then
    /// #general and the latest to move. The ones on standby, after the rest.
    fn ordered_channels(&self) -> Vec<&Channel> {
        let mut channels: Vec<&Channel> = self
            .channels
            .values()
            .filter(|c| !c.archived && c.kind != ChannelType::Dm)
            .collect();
        let place = |c: &Channel| {
            let mut order = self.channel_order.iter();
            order
                .position(|id| *id == c.channel_id)
                .unwrap_or(usize::MAX)
        };
        channels.sort_by_cached_key(|c| {
            (
                c.project_status == ProjectStatus::Standby,
                place(c),
                c.channel_id != GENERAL_CHANNEL_ID,
                latest_first(c),
            )
        });
        channels
    }

    fn section_of(&self, channel: &Channel) -> Section {
        let guest = |id: &String| self.users.get(id).is_some_and(|u| u.role == Role::Guest);
        if channel.kind == ChannelType::Private && channel.members.iter().any(guest) {
            Section::Externals
        } else if channel.marketing {
            Section::Marketing
        } else if is_informational(channel) {
            Section::Knowledge
        } else {
            Section::Channels
        }
    }

    /// The conversations, the latest first, and then everyone there is none with yet.
    fn direct_messages(&self) -> Vec<ConversationRow> {
        let peer = |c: &Channel| dm_peer(&c.channel_id, &self.me.user_id).map(str::to_owned);
        let mut dms: Vec<&Channel> = self
            .channels
            .values()
            .filter(|c| c.kind == ChannelType::Dm && !c.archived)
            .filter(|c| !self.pinned.contains(&c.channel_id))
            // Until the directory arrives, everyone. Guests can't have direct messages.
            .filter(|c| {
                let user = peer(c).and_then(|id| self.users.get(&id));
                self.users.is_empty() || user.is_some_and(|u| u.role != Role::Guest)
            })
            .collect();
        dms.sort_by_cached_key(|c| latest_first(c));
        let new = self.people().into_iter().filter(|p| {
            let channel_id = dm_id(&self.me.user_id, &p.user_id);
            !self.channels.contains_key(&channel_id)
        });
        let new = new.map(|p| ConversationRow {
            target: Target::Person(p.user_id),
            label: p.name,
            mark: Mark::Person { online: p.online },
            unread: 0,
            urgent: false,
            active: false,
            priority: 0,
            status: ProjectStatus::Active,
        });
        dms.into_iter().map(|c| self.row(c)).chain(new).collect()
    }

    pub(super) fn mark_of(&self, channel: &Channel) -> Mark {
        match channel.kind {
            ChannelType::Dm => Mark::Person {
                online: self.is_online(&channel.channel_id),
            },
            _ if channel.archived => Mark::Channel(Glyph::Archived),
            _ if self.section_of(channel) == Section::Externals => Mark::Channel(Glyph::External),
            _ => Mark::Channel(glyph_of(channel)),
        }
    }

    fn row(&self, channel: &Channel) -> ConversationRow {
        let id = &channel.channel_id;
        let active = self.active.as_ref() == Some(id);
        ConversationRow {
            target: Target::Channel(id.clone()),
            label: self.label_of(id),
            mark: self.mark_of(channel),
            // What is open is being read.
            unread: match active {
                true => 0,
                false => self.unread.get(id).copied().unwrap_or(0),
            },
            urgent: channel.kind == ChannelType::Dm
                || self.mentions.get(id).is_some_and(|count| *count > 0),
            active,
            priority: channel.priority.min(3),
            status: channel.project_status,
        }
    }

    /// Who is in a conversation; in a public channel, the whole team.
    pub fn members(&self, channel_id: &str) -> Vec<UserProfile> {
        let Some(channel) = self.channels.get(channel_id) else {
            return Vec::new();
        };
        let inside = |user: &&UserProfile| match channel.kind {
            ChannelType::Public => user.role != Role::Guest,
            ChannelType::Private => channel.members.contains(&user.user_id),
            ChannelType::Dm => {
                user.user_id == self.me.user_id
                    || dm_peer(channel_id, &self.me.user_id) == Some(&user.user_id)
            }
        };
        let mut members: Vec<UserProfile> = self.users.values().filter(inside).cloned().collect();
        members.sort_by_cached_key(|user| {
            let name = normalize_for_search(&user.display_name);
            (user.user_id != self.me.user_id, name)
        });
        members
    }

    pub fn is_person_online(&self, user_id: &str) -> bool {
        user_id == self.me.user_id || self.online.contains(user_id)
    }

    /// What a voice message says, for everyone who draws it.
    pub fn set_transcript(&mut self, channel_id: &str, sk: &str, text: String) -> Changed {
        self.change(channel_id, sk, |m| m.transcript = Some(text))
    }

    pub fn glyph(&self, channel_id: &str) -> Option<Mark> {
        Some(self.mark_of(self.channels.get(channel_id)?))
    }

    pub fn is_dm(&self, channel_id: &str) -> bool {
        let channel = self.channels.get(channel_id);
        channel.is_some_and(|c| c.kind == ChannelType::Dm)
    }

    pub fn is_online(&self, channel_id: &str) -> bool {
        dm_peer(channel_id, &self.me.user_id).is_some_and(|peer| self.online.contains(peer))
    }

    // --- What a row's menu does ---------------------------------------------------------

    pub fn row_options(&self, channel_id: &str) -> Option<RowOptions> {
        let channel = self.channels.get(channel_id)?;
        let pinned = self.pinned.contains(&channel.channel_id);
        let mut options = RowOptions {
            pinned,
            up: None,
            down: None,
            status: None,
            priority: None,
            section: None,
            edits: false,
            sets_up: false,
            archives: false,
            deletes: false,
            invites: false,
        };
        let me = &self.me.user_id;
        if channel.kind == ChannelType::Dm {
            options.deletes = true;
            return Some(options);
        }
        let member = channel.kind == ChannelType::Public || channel.members.contains(me);
        let theirs = channel.created_by == *me;
        let admin = self.me.role == Role::Admin;
        let general = channel_id == GENERAL_CHANNEL_ID;
        options.edits = member && (theirs || admin);
        options.archives = options.edits && !general;
        // Someone else's can go too if nobody is left to do it.
        let orphan = channel.slug.is_none()
            || (!self.users.is_empty() && !self.users.contains_key(&channel.created_by));
        options.deletes = match general {
            true => admin,
            false => member && (theirs || orphan),
        };
        options.invites = options.edits
            && channel.kind == ChannelType::Private
            && self.me.role != Role::Guest
            && !channel.archived;
        if channel.archived {
            return Some(options);
        }
        let section = self.section_of(channel);
        if !pinned {
            let list: Vec<&Channel> = self
                .ordered_channels()
                .into_iter()
                .filter(|c| !self.pinned.contains(&c.channel_id) && self.section_of(c) == section)
                .collect();
            let at = list.iter().position(|c| c.channel_id == channel_id)?;
            let id = |c: &&Channel| c.channel_id.clone();
            options.up = at.checked_sub(1).and_then(|at| list.get(at)).map(id);
            options.down = list.get(at + 1).map(id);
        }
        if member && self.me.role != Role::Guest {
            options.status = Some(channel.project_status);
            options.sets_up = !channel.is_project || channel.linked_board_id.is_none();
        }
        if options.edits && !general && section != Section::Externals {
            options.priority = Some(channel.priority);
            options.section = Some(section);
        }
        Some(options)
    }

    /// Here at once; the server's `user.prefs` confirms it. The error is for the person.
    pub fn pin_chat(&mut self, channel_id: &str, pinned: bool) -> Result<ClientAction, String> {
        let others = self.pinned.iter().filter(|id| *id != channel_id).count();
        if pinned && others >= MAX_PINNED_CHATS {
            return Err(format!(
                "You can pin up to {MAX_PINNED_CHATS} conversations. Unpin one first."
            ));
        }
        self.pinned.retain(|id| id != channel_id);
        if pinned {
            self.pinned.insert(0, channel_id.to_owned());
        }
        Ok(ClientAction::PinChat {
            channel_id: channel_id.to_owned(),
            pinned,
        })
    }

    /// Puts a channel in another's place, and the other one next to it.
    pub fn move_channel(&mut self, channel_id: &str, target: &str) -> Option<ClientAction> {
        let ordered = self.ordered_channels();
        let mut ids: Vec<String> = ordered.iter().map(|c| c.channel_id.clone()).collect();
        let from = ids.iter().position(|id| id == channel_id)?;
        let to = ids.iter().position(|id| id == target)?;
        let moved = ids.remove(from);
        ids.insert(to, moved);
        self.channel_order.clone_from(&ids);
        Some(ClientAction::OrderChannels { channel_order: ids })
    }

    /// A status shows at once. The rest waits for the server, which may say no.
    pub fn change_channel(
        &mut self,
        channel_id: &str,
        change: ChannelChange,
    ) -> Option<ClientAction> {
        let channel = self.channels.get_mut(channel_id)?;
        if let Some(status) = change.project_status {
            channel.project_status = status;
        }
        Some(ClientAction::ChangeChannel {
            channel_id: channel_id.to_owned(),
            change,
        })
    }
}

fn latest_first(channel: &Channel) -> (Reverse<i64>, String) {
    let at = channel.last_message_at.unwrap_or(channel.created_at);
    (Reverse(at), normalize_for_search(&channel.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store(channels: serde_json::Value) -> Store {
        let mut store = Store::new(SessionUser {
            user_id: "me".into(),
            email: "yo@example.test".into(),
            role: Role::Member,
        });
        for event in [
            json!({ "type": "user.list", "online": ["ana"], "users": [
                { "userId": "me", "email": "yo@example.test", "displayName": "Yo" },
                { "userId": "ana", "email": "ana@example.test", "displayName": "Ana" },
                { "userId": "eva", "email": "eva@example.test", "displayName": "Eva" },
                { "userId": "out", "email": "x@fuera.test", "displayName": "X", "role": "guest" }] }),
            json!({ "type": "channel.list", "channels": channels, "unread": { "ch_web": 2 } }),
        ] {
            store.apply(serde_json::from_value(event).unwrap(), false);
        }
        store
    }

    fn drawn(store: &Store, archived_open: bool) -> Vec<String> {
        let rows = store.sidebar(archived_open).into_iter();
        rows.map(|row| match row {
            SidebarRow::Section(section) => format!("{section:?}"),
            SidebarRow::Conversation(row) => format!("  {}", row.label),
        })
        .collect()
    }

    fn channels() -> serde_json::Value {
        let all = ["me", "ana"];
        json!([
            { "channelId": "ch_general", "name": "general", "type": "public", "createdAt": 1 },
            { "channelId": "ch_web", "name": "Tienda Website", "type": "private", "members": all,
              "createdBy": "me", "createdAt": 2, "projectStatus": "standby", "lastMessageAt": 99 },
            { "channelId": "ch_bot", "name": "Robot", "type": "private", "members": all,
              "createdBy": "ana", "createdAt": 3, "priority": 1, "isProject": true },
            { "channelId": "ch_news", "name": "Links/Tools", "type": "public", "createdAt": 4 },
            { "channelId": "ch_out", "name": "Cliente", "type": "private", "createdAt": 5,
              "members": ["me", "out"] },
            { "channelId": "ch_old", "name": "Viejo", "type": "public", "archived": true,
              "createdAt": 6, "projectStatus": "something new" },
            { "channelId": "dm_ana_me", "name": "dm_ana_me", "type": "dm", "createdAt": 7,
              "whatsapp": null }
        ])
    }

    #[test]
    fn sections_and_order_are_the_webs() {
        let mut store = store(channels());
        let expected = [
            "Knowledge",
            "  Links/Tools",
            "Marketing",
            "Channels",
            "  general",
            "  Robot",
            "  Tienda Website",
            "Externals",
            "  Cliente",
            "Archived",
            "DirectMessages",
            "  Ana",
            "  Eva",
        ];
        assert_eq!(drawn(&store, false), expected);
        assert!(drawn(&store, true).contains(&"  Viejo".to_owned()));

        store.pin_chat("ch_bot", true).unwrap();
        assert_eq!(drawn(&store, false)[..2], ["Pinned", "  Robot"]);
    }

    #[test]
    fn a_row_says_what_it_is() {
        let store = store(channels());
        let mark = |id: &str| store.glyph(id).unwrap();
        assert_eq!(mark("ch_general"), Mark::Channel(Glyph::Public));
        assert_eq!(mark("ch_web"), Mark::Channel(Glyph::Website));
        assert_eq!(mark("ch_bot"), Mark::Channel(Glyph::Project));
        assert_eq!(mark("ch_out"), Mark::Channel(Glyph::External));
        assert_eq!(mark("dm_ana_me"), Mark::Person { online: true });
    }

    #[test]
    fn the_menu_offers_only_what_the_server_allows() {
        let mut store = store(channels());
        let mine = store.row_options("ch_web").unwrap();
        assert_eq!(mine.priority, Some(0));
        assert_eq!(mine.section, Some(Section::Channels));
        assert_eq!((mine.up.as_deref(), mine.down), (Some("ch_bot"), None));
        let others = store.row_options("ch_bot").unwrap();
        assert_eq!((others.priority, others.section), (None, None));
        assert_eq!(others.status, Some(ProjectStatus::Active));
        assert_eq!(store.row_options("dm_ana_me").unwrap().status, None);
        // Someone else's, and a project without its board: anyone in it can give it one.
        assert!(others.sets_up && !others.edits);
        assert!(!store.row_options("ch_old").unwrap().sets_up);

        // Who reads a channel from outside, for the team to know.
        assert_eq!(store.outsiders_in("ch_out"), ["X"]);
        assert!(store.outsiders_in("ch_web").is_empty());
        assert_eq!(store.outsiders().len(), 1);

        store.move_channel("ch_bot", "ch_general").unwrap();
        assert_eq!(drawn(&store, false)[4..6], ["  Robot", "  general"]);
    }
}
