//! Where one is in sales: its sections, and what an address of the web's asks for
//! (`tab=cuentas&q=Farmacias+Andina&do=preparar`).

use reqwest::Url;

use super::book::Book;
use super::text::fold;
use super::{About, Ask, Flow, Record};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Panel,
    Accounts,
    Forecast,
    Leadership,
    Prospecting,
    Knowledge,
    Demo,
}

impl Tab {
    pub const ALL: [Self; 7] = [
        Self::Panel,
        Self::Accounts,
        Self::Forecast,
        Self::Leadership,
        Self::Prospecting,
        Self::Knowledge,
        Self::Demo,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::Accounts => "cuentas",
            Self::Forecast => "pronostico",
            Self::Leadership => "liderazgo",
            Self::Prospecting => "prospeccion",
            Self::Knowledge => "conocimiento",
            Self::Demo => "demo",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Panel => "Mi panel",
            Self::Accounts => "Clientes",
            Self::Forecast => "Pronóstico",
            Self::Leadership => "Liderazgo",
            Self::Prospecting => "Prospección",
            Self::Knowledge => "Respuestas a clientes",
            Self::Demo => "Demo guiada",
        }
    }
}

/// Empty: none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub tab: Tab,
    /// The account that is open.
    pub account: String,
    /// The record to bring into view.
    pub focus: String,
}

impl Place {
    pub fn tab(tab: Tab) -> Self {
        Self {
            tab,
            ..Self::default()
        }
    }

    pub fn account(id: &str) -> Self {
        Self::focus(id, "")
    }

    pub fn focus(account: &str, focus: &str) -> Self {
        Self {
            tab: Tab::Accounts,
            account: account.to_owned(),
            focus: focus.to_owned(),
        }
    }

    /// Where a record is seen.
    pub fn of(record: &Record) -> Self {
        let id = record.own().id.as_str();
        match record {
            Record::Account(_) => Self::account(id),
            Record::Doc(_) | Record::Competitor(_) => Self {
                focus: id.to_owned(),
                ..Self::tab(Tab::Knowledge)
            },
            _ => Self::focus(record.account_id().unwrap_or_default(), id),
        }
    }
}

/// Of an address, besides the place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Address {
    pub place: Place,
    /// Something the assistant wrote, to open it.
    pub result: String,
    /// The name of an account to look for, and what to do with it.
    pub order: Option<(String, String)>,
}

impl Address {
    /// `query`: what follows the `?`.
    pub fn read(query: &str) -> Self {
        let mut read = Self::default();
        let Ok(url) = Url::parse(&format!("x:/?{query}")) else {
            return read;
        };
        let (mut name, mut does) = (String::new(), String::new());
        for (key, value) in url.query_pairs() {
            let value = value.into_owned();
            match key.as_ref() {
                "tab" => {
                    let tab = Tab::ALL.into_iter().find(|tab| tab.id() == value);
                    read.place.tab = tab.unwrap_or_default();
                }
                "account" => read.place.account = value,
                "focus" => read.place.focus = value,
                "result" => read.result = value,
                "q" => name = value,
                "do" => does = value,
                _ => {}
            }
        }
        read.order = (!name.trim().is_empty()).then_some((name, does));
        read
    }
}

/// What to do about an order of the chat's (`/ventas preparar Andina`).
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// No account is called like that.
    Unknown(String),
    /// Opens it, and maybe the assistant writes something, or can't and why.
    Open(String, Option<Result<Ask, &'static str>>),
}

/// The account whose name has `name`, with what `does` asks for: about its nearest meeting, or
/// about its open opportunity.
pub fn obey(book: &Book, name: &str, does: &str, now: i64) -> Answer {
    let wanted = fold(name);
    let mut accounts = book.accounts();
    let Some(account) = accounts.find(|it| fold(&it.name).contains(&wanted)) else {
        let says = format!("No encontré un cliente llamado «{name}» entre las que ves.");
        return Answer::Unknown(says);
    };
    let id = account.own.id.as_str();
    let flow = match does {
        "preparar" => Flow::Prep,
        "seguimiento" => Flow::FollowUp,
        "estrategia" => Flow::Strategy,
        "senales" => Flow::Signals,
        _ => return Answer::Open(id.to_owned(), None),
    };
    let mut about = About {
        account_id: id.to_owned(),
        ..About::default()
    };
    let meetings = book.meetings().filter(|it| it.account_id == id);
    let lacks = match flow {
        Flow::Prep | Flow::FollowUp => {
            let timed = meetings.filter_map(|it| Some((it.at()?, it)));
            let meeting = match flow {
                Flow::Prep => timed.filter(|(at, _)| *at >= now).min_by_key(|(at, _)| *at),
                _ => timed
                    .filter(|(at, it)| *at < now && !it.notes.is_empty())
                    .max_by_key(|(at, _)| *at),
            };
            match meeting {
                Some((_, meeting)) => {
                    about.meeting_id = meeting.own.id.clone();
                    about.opportunity_id = meeting.opportunity_id.clone();
                    None
                }
                None if flow == Flow::Prep => Some("Ese cliente no tiene una reunión próxima."),
                None => Some("Ese cliente no tiene una reunión con notas."),
            }
        }
        Flow::Strategy => {
            let mut open = book.opportunities();
            match open.find(|it| it.account_id == id && it.stage.is_open()) {
                Some(open) => {
                    about.opportunity_id = open.own.id.clone();
                    None
                }
                None => Some("Ese cliente no tiene una oportunidad abierta."),
            }
        }
        _ => None,
    };
    let then = match lacks {
        Some(why) => Err(why),
        None => Ok(Ask {
            flow,
            about,
            ..Ask::default()
        }),
    };
    Answer::Open(id.to_owned(), Some(then))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{NOW, seed};
    use super::super::{DEMO_ACCOUNT, DEMO_MEETING, DEMO_OPPORTUNITY, DEMO_PAST_MEETING};
    use super::*;

    #[test]
    fn an_address_says_where_to_go() {
        let read = Address::read("tab=cuentas&account=a_1&focus=o%5F2&result=art_1");
        assert_eq!(read.place, Place::focus("a_1", "o_2"));
        assert_eq!(read.result, "art_1");
        assert_eq!(read.order, None);
        let read = Address::read("tab=cuentas&q=Farmacias+Andina+%C3%91&do=preparar");
        let order = ("Farmacias Andina Ñ".to_owned(), "preparar".to_owned());
        assert_eq!(read.order, Some(order));
        assert_eq!(Address::read(""), Address::default());
        assert_eq!(Address::read("tab=nada").place.tab, Tab::Panel);
        let state = seed();
        assert_eq!(Place::of(&state.records[0]), Place::account(DEMO_ACCOUNT));
        let opportunity = Place::focus(DEMO_ACCOUNT, DEMO_OPPORTUNITY);
        assert_eq!(Place::of(&state.records[6]), opportunity);
    }

    #[test]
    fn an_order_is_about_the_meeting_or_the_opportunity_it_needs() {
        let book = Book::new(seed(), true, NOW);
        let ask = |name: &str, does: &str| match obey(&book, name, does, NOW) {
            Answer::Open(id, then) => (id, then),
            Answer::Unknown(says) => panic!("{says}"),
        };
        let (id, then) = ask("farmacias ANDINA", "preparar");
        assert_eq!(id, DEMO_ACCOUNT);
        let prep = then.unwrap().unwrap();
        assert_eq!(prep.flow, Flow::Prep);
        assert_eq!(prep.about.meeting_id, DEMO_MEETING);
        assert_eq!(prep.about.opportunity_id, DEMO_OPPORTUNITY);
        let (_, then) = ask("Andina", "seguimiento");
        let follow = then.unwrap().unwrap();
        assert_eq!(follow.about.meeting_id, DEMO_PAST_MEETING);
        let (_, then) = ask("litoral", "estrategia");
        assert_eq!(then.unwrap().unwrap().about.opportunity_id, "o_litoral");
        let (_, then) = ask("litoral", "preparar");
        let why = then.unwrap().unwrap_err();
        assert_eq!(why, "Ese cliente no tiene una reunión próxima.");
        assert_eq!(ask("Andina", "").1, None);
        assert!(matches!(obey(&book, "Acme", "", NOW), Answer::Unknown(_)));
    }
}
