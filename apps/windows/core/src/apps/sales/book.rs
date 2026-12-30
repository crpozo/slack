//! What the server lets this person see, as the sections show it: with the demo's invented
//! rows or without them, and with what each opportunity lacks already worked out.

use std::collections::HashMap;

use super::forecast::{Gap, Priority, gaps, priorities};
use super::{
    About, Account, Artifact, Change, Competitor, Contact, Doc, Flow, Meeting, Opportunity, Person,
    Project, Record, State,
};
use crate::api::normalize_for_search;

pub struct Book {
    state: State,
    with_demo: bool,
    /// By opportunity; of the open ones.
    gaps: HashMap<String, Vec<Gap>>,
}

/// The records of one kind.
macro_rules! of_kind {
    ($($name:ident: $kind:ident;)*) => {
        $(pub fn $name(&self) -> impl Iterator<Item = &$kind> {
            self.records().filter_map(|record| match record {
                Record::$kind(it) => Some(it),
                _ => None,
            })
        })*
    };
}

impl Book {
    pub fn new(state: State, with_demo: bool, now: i64) -> Self {
        let mut book = Self {
            state,
            with_demo,
            gaps: HashMap::new(),
        };
        book.work_out(now);
        book
    }

    fn work_out(&mut self, now: i64) {
        let found = {
            let records: Vec<&Record> = self.records().collect();
            let open = self.opportunities().filter(|it| it.stage.is_open());
            let found = open.map(|it| (it.own.id.clone(), gaps(it, &records, now)));
            found.collect()
        };
        self.gaps = found;
    }

    /// Without them they are still here: the server is asked nothing.
    pub fn show_demo(&mut self, on: bool, now: i64) {
        self.with_demo = on;
        self.work_out(now);
    }

    /// Whether the server has the demo at all.
    pub fn has_demo(&self) -> bool {
        self.state.records.iter().any(|it| it.own().demo)
    }

    pub fn records(&self) -> impl Iterator<Item = &Record> {
        let records = self.state.records.iter();
        records.filter(move |it| self.with_demo || !it.own().demo)
    }

    of_kind! {
        accounts: Account;
        contacts: Contact;
        opportunities: Opportunity;
        meetings: Meeting;
        docs: Doc;
        competitors: Competitor;
    }

    pub fn record(&self, id: &str) -> Option<&Record> {
        self.records().find(|it| it.own().id == id)
    }

    pub fn account(&self, id: &str) -> Option<&Account> {
        self.accounts().find(|it| it.own.id == id)
    }

    pub fn opportunity(&self, id: &str) -> Option<&Opportunity> {
        self.opportunities().find(|it| it.own.id == id)
    }

    /// The last ones first.
    pub fn changes(&self) -> impl Iterator<Item = &Change> {
        let changes = self.state.changes.iter();
        changes.filter(move |it| self.with_demo || !it.demo)
    }

    pub fn artifacts(&self) -> impl Iterator<Item = &Artifact> {
        let artifacts = self.state.artifacts.iter();
        artifacts.filter(move |it| self.with_demo || !it.demo)
    }

    pub fn artifact(&self, id: &str) -> Option<&Artifact> {
        self.artifacts().find(|it| it.id == id)
    }

    /// The last thing written by a flow about these records.
    pub fn latest(&self, flow: Flow, about: &About) -> Option<&Artifact> {
        let is = |wanted: &str, id: &str| wanted.is_empty() || wanted == id;
        let same = self.artifacts().filter(|it| {
            it.flow == flow
                && is(&about.account_id, &it.account_id)
                && is(&about.opportunity_id, &it.opportunity_id)
                && is(&about.meeting_id, &it.meeting_id)
        });
        same.max_by_key(|it| it.updated_at)
    }

    /// The last thing written by a flow for this person.
    pub fn latest_of(&self, flow: Flow, user_id: &str) -> Option<&Artifact> {
        let theirs = self.artifacts();
        let theirs = theirs.filter(|it| it.flow == flow && it.owner_id == user_id);
        theirs.max_by_key(|it| it.updated_at)
    }

    /// In the place of the one of before.
    pub fn put(&mut self, artifact: Artifact) {
        self.state.artifacts.retain(|it| it.id != artifact.id);
        self.state.artifacts.insert(0, artifact);
    }

    pub fn people(&self) -> &[Person] {
        &self.state.people
    }

    pub fn projects(&self) -> &[Project] {
        &self.state.projects
    }

    pub fn project(&self, channel_id: &str) -> Option<&Project> {
        let named = (!channel_id.is_empty()).then_some(channel_id)?;
        self.projects().iter().find(|it| it.channel_id == named)
    }

    /// The projects that aren't any account's.
    pub fn loose_projects(&self) -> Vec<&Project> {
        let taken = |id: &str| self.accounts().any(|it| it.channel_id == id);
        let projects = self.projects().iter();
        projects.filter(|it| !taken(&it.channel_id)).collect()
    }

    /// What an open opportunity lacks.
    pub fn gaps(&self, id: &str) -> &[Gap] {
        self.gaps.get(id).map(Vec::as_slice).unwrap_or_default()
    }

    pub fn is_at_risk(&self, id: &str) -> bool {
        self.gaps(id).iter().any(|gap| gap.risk)
    }

    /// This person's, and the demo's, which is nobody's.
    pub fn mine<'a>(&'a self, user_id: &'a str) -> impl Iterator<Item = &'a Record> {
        let is_mine = move |it: &&Record| it.own().owner_id == user_id || it.own().demo;
        self.records().filter(is_mine)
    }

    /// Who to look after first this week.
    pub fn priorities(&self, user_id: &str, now: i64) -> Vec<Priority> {
        let mine: Vec<&Record> = self.mine(user_id).collect();
        priorities(&mine, self.changes(), &self.gaps, now)
    }

    /// Whose the accounts and the opportunities are, by name.
    pub fn owners(&self) -> Vec<Person> {
        let mut owners: Vec<Person> = Vec::new();
        for record in self.records() {
            let sells = matches!(record, Record::Account(_) | Record::Opportunity(_));
            let own = record.own();
            if !sells || owners.iter().any(|it| it.user_id == own.owner_id) {
                continue;
            }
            // As they are called now, if they are still in the team.
            let known = self.people().iter().find(|it| it.user_id == own.owner_id);
            owners.push(Person {
                user_id: own.owner_id.clone(),
                name: known.map_or(&own.owner_name, |it| &it.name).clone(),
            });
        }
        owners.sort_by_cached_key(|it| normalize_for_search(&it.name));
        owners
    }

    /// What groups the accounts, by name.
    pub fn segments(&self) -> Vec<String> {
        in_order(self.accounts().map(Account::segment))
    }
}

/// Each once, by name, and without the empty one.
pub fn in_order<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut all: Vec<String> = names
        .filter(|it| !it.is_empty())
        .map(str::to_owned)
        .collect();
    all.sort_by_cached_key(|it| (normalize_for_search(it), it.clone()));
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use super::super::tests::{NOW, seed};
    use super::super::{DEMO_ACCOUNT, DEMO_OPPORTUNITY};
    use super::*;
    use serde_json::json;

    #[test]
    fn without_the_demo_only_the_real_ones_are_left() {
        let mut book = Book::new(seed(), true, NOW);
        assert_eq!(book.accounts().count(), 3);
        assert!(book.is_at_risk(DEMO_OPPORTUNITY));
        assert_eq!(book.changes().count(), 1);
        book.show_demo(false, NOW);
        let left: Vec<&str> = book.accounts().map(|it| it.name.as_str()).collect();
        assert_eq!(left, ["Ferretera Central"]);
        assert!(book.gaps(DEMO_OPPORTUNITY).is_empty());
        assert_eq!(book.changes().count(), 0);
        // They are only hidden.
        assert!(book.has_demo());
        book.show_demo(true, NOW);
        assert!(book.account(DEMO_ACCOUNT).is_some());
    }

    #[test]
    fn whose_they_are_and_what_groups_them() {
        let book = Book::new(seed(), true, NOW);
        let owners = book.owners();
        let names: Vec<&str> = owners.iter().map(|it| it.name.as_str()).collect();
        assert_eq!(names, ["Ana Vela", "Lucía Vera"]);
        assert_eq!(book.segments(), ["Farmacéutica"]);
        assert_eq!(book.mine("u1").count(), 11);
        assert_eq!(book.priorities("u1", NOW)[0].account_id, DEMO_ACCOUNT);
    }

    #[test]
    fn the_last_one_written_is_the_one_that_opens() {
        let artifact = |id: &str, account: &str, at: i64| -> Artifact {
            serde_json::from_value(json!({ "id": id, "flow": "signals", "ownerId": "u1",
                "accountId": account, "updatedAt": at }))
            .unwrap()
        };
        let mut book = Book::new(seed(), true, NOW);
        for (id, account, at) in [("a", "x", 5), ("b", "x", 9), ("c", "y", 20)] {
            book.put(artifact(id, account, at));
        }
        book.put(artifact("a", "x", 7));
        assert_eq!(book.artifacts().count(), 3);
        let about = |account: &str| About {
            account_id: account.into(),
            ..About::default()
        };
        let latest = |account| book.latest(Flow::Signals, &about(account)).map(|it| &it.id);
        assert_eq!(latest("x").unwrap(), "b");
        assert_eq!(latest("").unwrap(), "c");
        assert!(latest("z").is_none());
        assert!(book.latest_of(Flow::Signals, "u2").is_none());
    }
}
