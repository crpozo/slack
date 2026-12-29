//! What is expected to be sold, what an opportunity lacks to be believed, and who to look
//! after first: rules over the records, each telling which ones it comes from.

use std::collections::{HashMap, HashSet};

use time::Date;

use super::text::{DAY_MS, cents, money, utc_day};
use super::{Account, Category, Change, Meeting, Opportunity, Part, Record, Stage, Status};
use crate::dates;

// --- When, and whose ---------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Period {
    /// What should have closed already this month too.
    #[default]
    Next30Days,
    ThisMonth,
    NextMonth,
    ThisQuarter,
    All,
}

/// The first day of a month, counted from January of the year 0.
fn first_of(month: i32) -> Option<Date> {
    let name = u8::try_from(month.rem_euclid(12) + 1).ok()?;
    let name = time::Month::try_from(name).ok()?;
    Date::from_calendar_date(month.div_euclid(12), name, 1).ok()
}

impl Period {
    pub const ALL: [Self; 5] = [
        Self::Next30Days,
        Self::ThisMonth,
        Self::NextMonth,
        Self::ThisQuarter,
        Self::All,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Next30Days => "Próximos 30 días",
            Self::ThisMonth => "Este mes",
            Self::NextMonth => "Próximo mes",
            Self::ThisQuarter => "Este trimestre",
            Self::All => "Todo",
        }
    }

    /// Its first and last days. Empty: it has none.
    pub fn range(self, now: i64) -> (String, String) {
        let today = utc_day(now);
        let day = dates::parse(&today);
        let month = day.map_or(0, |it| it.year() * 12 + i32::from(u8::from(it.month())) - 1);
        let first = |month| first_of(month).map(dates::iso).unwrap_or_default();
        let last = |month: i32| {
            let after = first_of(month + 1);
            let last = after.map(|it| dates::add_days(it, -1));
            last.map(dates::iso).unwrap_or_default()
        };
        let quarter = month - month.rem_euclid(3);
        match self {
            Self::Next30Days => (first(month), utc_day(now + 30 * DAY_MS)),
            Self::ThisMonth => (first(month), last(month)),
            Self::NextMonth => (first(month + 1), last(month + 1)),
            Self::ThisQuarter => (first(quarter), last(quarter + 2)),
            Self::All => (String::new(), String::new()),
        }
    }
}

/// Empty: any.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    /// The first and the last day it may close on.
    pub from: String,
    pub to: String,
    pub owner_id: String,
}

impl Filter {
    pub fn new(period: Period, owner_id: &str, now: i64) -> Self {
        let (from, to) = period.range(now);
        Self {
            from,
            to,
            owner_id: owner_id.to_owned(),
        }
    }

    pub fn has(&self, it: &Opportunity) -> bool {
        let owned = self.owner_id.is_empty() || it.own.owner_id == self.owner_id;
        let day = it.close_date.as_str();
        let after = self.from.is_empty() || (!day.is_empty() && day >= self.from.as_str());
        let before = self.to.is_empty() || (!day.is_empty() && day <= self.to.as_str());
        owned && after && before
    }
}

// --- The forecast ------------------------------------------------------------------------

/// Where an opportunity counts: in one, or in none if it was lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bucket {
    Won,
    In(Category),
}

impl Bucket {
    /// The ones that are shown.
    pub const SHOWN: [Self; 4] = [
        Self::Won,
        Self::In(Category::Commit),
        Self::In(Category::BestCase),
        Self::In(Category::Pipeline),
    ];

    pub fn of(it: &Opportunity) -> Option<Self> {
        match it.stage {
            Stage::Won => Some(Self::Won),
            Stage::Lost => None,
            _ => Some(Self::In(it.forecast_category)),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Won => "Cerrado ganado",
            Self::In(category) => category.label(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sum {
    pub amount: f64,
    /// The opportunities that add up to it, each once.
    pub ids: Vec<String>,
}

/// The forecast in one currency: they are never added to each other.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub currency: String,
    won: Sum,
    commit: Sum,
    best_case: Sum,
    pipeline: Sum,
    omitted: Sum,
}

impl Totals {
    pub fn of(&self, bucket: Bucket) -> &Sum {
        match bucket {
            Bucket::Won => &self.won,
            Bucket::In(Category::Commit) => &self.commit,
            Bucket::In(Category::BestCase) => &self.best_case,
            Bucket::In(Category::Pipeline) => &self.pipeline,
            Bucket::In(Category::Omitted) => &self.omitted,
        }
    }

    fn of_mut(&mut self, bucket: Bucket) -> &mut Sum {
        match bucket {
            Bucket::Won => &mut self.won,
            Bucket::In(Category::Commit) => &mut self.commit,
            Bucket::In(Category::BestCase) => &mut self.best_case,
            Bucket::In(Category::Pipeline) => &mut self.pipeline,
            Bucket::In(Category::Omitted) => &mut self.omitted,
        }
    }
}

/// By currency. An opportunity that comes twice counts once.
pub fn forecast<'a>(
    opportunities: impl IntoIterator<Item = &'a Opportunity>,
    filter: &Filter,
) -> Vec<Totals> {
    let mut all: Vec<Totals> = Vec::new();
    let mut seen = HashSet::new();
    for it in opportunities {
        if !filter.has(it) || !seen.insert(it.own.id.as_str()) {
            continue;
        }
        let Some(bucket) = Bucket::of(it) else {
            continue;
        };
        let at = all.iter().position(|total| total.currency == it.currency);
        let at = at.unwrap_or_else(|| {
            all.push(Totals {
                currency: it.currency.clone(),
                ..Totals::default()
            });
            all.len() - 1
        });
        let sum = all[at].of_mut(bucket);
        sum.amount = cents(sum.amount + it.amount);
        sum.ids.push(it.own.id.clone());
    }
    all.sort_by(|a, b| a.currency.cmp(&b.currency));
    all
}

/// The amounts of these, each currency on its own: `$84.000 + EUR 10`.
pub fn total<'a>(opportunities: impl IntoIterator<Item = &'a Opportunity>) -> String {
    let mut sums: Vec<(&str, f64)> = Vec::new();
    for it in opportunities {
        match sums
            .iter_mut()
            .find(|(currency, _)| *currency == it.currency)
        {
            Some((_, sum)) => *sum += it.amount,
            None => sums.push((it.currency.as_str(), it.amount)),
        }
    }
    let written = sums.iter().map(|(currency, sum)| money(*sum, currency));
    written.collect::<Vec<_>>().join(" + ")
}

// --- What it lacks -----------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    pub text: String,
    /// What shows it: the opportunity, or a meeting.
    pub record_id: String,
    /// A risk; if not, only something nobody has written down.
    pub risk: bool,
}

/// What an open opportunity lacks to be believed, out of the records alone.
pub fn gaps(it: &Opportunity, records: &[&Record], now: i64) -> Vec<Gap> {
    if !it.stage.is_open() {
        return Vec::new();
    }
    let today = utc_day(now);
    let mut gaps = Vec::new();
    let mut add = |text: String, risk: bool, record_id: &str| {
        gaps.push(Gap {
            text,
            risk,
            record_id: record_id.to_owned(),
        });
    };
    let id = it.own.id.as_str();
    if it.close_date.is_empty() {
        add("Sin fecha de cierre".into(), false, id);
    } else if it.close_date < today {
        let says = format!("La fecha de cierre ({}) ya pasó", it.close_date);
        add(says, true, id);
    }
    if it.next_step.is_empty() {
        add("Sin próximo paso acordado".into(), true, id);
    } else if !it.next_step_date.is_empty() && it.next_step_date < today {
        let says = format!("El próximo paso venció el {}", it.next_step_date);
        add(says, true, id);
    }
    if it.amount <= 0. {
        add("Sin monto".into(), false, id);
    }
    let decides = records.iter().any(|record| match record {
        Record::Contact(who) => {
            who.account_id == it.account_id && who.role == Part::Decides && !who.name.is_empty()
        }
        _ => false,
    });
    if !decides {
        let says = "No hay un decisor identificado en la cuenta";
        add(says.into(), false, id);
    }
    let meetings = records.iter().filter_map(|record| match record {
        Record::Meeting(meeting) if meeting.account_id == it.account_id => {
            Some((meeting.at()?, meeting))
        }
        _ => None,
    });
    let last = meetings
        .filter(|(at, _)| *at <= now)
        .max_by_key(|(at, _)| *at);
    match last {
        None => {
            let says = "Ninguna reunión registrada con la cuenta";
            add(says.into(), false, id);
        }
        Some((at, meeting)) => {
            let days = (now - at) / DAY_MS;
            if days > 21 {
                let says = format!("Sin reuniones desde hace {days} días");
                add(says, true, &meeting.own.id);
            }
        }
    }
    if it.forecast_category == Category::Commit {
        if it.criteria.is_empty() {
            let says = "Comprometida sin criterios de decisión documentados";
            add(says.into(), false, id);
        }
        if it.process.is_empty() {
            let says = "Comprometida sin proceso de decisión documentado";
            add(says.into(), false, id);
        }
    }
    if let Some(first) = it.risks.lines().next() {
        add(format!("Riesgo anotado: {first}"), true, id);
    }
    gaps
}

// --- Who first ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Reason {
    pub text: String,
    pub record_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Priority {
    pub account_id: String,
    pub score: i64,
    pub reasons: Vec<Reason>,
}

/// The accounts of `records` that need something this week, the first ones first. `gaps`: what
/// each opportunity lacks.
pub fn priorities<'a>(
    records: &[&Record],
    changes: impl Iterator<Item = &'a Change>,
    gaps: &HashMap<String, Vec<Gap>>,
    now: i64,
) -> Vec<Priority> {
    let (today, week, month) = (
        utc_day(now),
        utc_day(now + 7 * DAY_MS),
        utc_day(now + 30 * DAY_MS),
    );
    let accounts: Vec<&Account> = records
        .iter()
        .filter_map(|record| match record {
            Record::Account(it) => Some(it),
            _ => None,
        })
        .collect();
    let mut all: Vec<Priority> = Vec::new();
    let mut add = |account_id: &str, score: i64, text: String, record_id: &str| {
        let at = all.iter().position(|it| it.account_id == account_id);
        let at = at.unwrap_or_else(|| {
            all.push(Priority {
                account_id: account_id.to_owned(),
                score: 0,
                reasons: Vec::new(),
            });
            all.len() - 1
        });
        all[at].score += score;
        all[at].reasons.push(Reason {
            text,
            record_id: record_id.to_owned(),
        });
    };
    let here = |id: &str| accounts.iter().any(|it| it.own.id == id);
    for record in records {
        match record {
            Record::Opportunity(it) if it.stage.is_open() && here(&it.account_id) => {
                let weight = match it.forecast_category {
                    Category::Commit => 3,
                    Category::BestCase => 2,
                    _ => 1,
                };
                if !it.close_date.is_empty() && it.close_date <= month {
                    let says = format!(
                        "{} ({}, {}) cierra el {}",
                        it.name,
                        money(it.amount, &it.currency),
                        it.forecast_category.label(),
                        it.close_date
                    );
                    add(&it.account_id, 2 * weight, says, &it.own.id);
                }
                let gaps = gaps.get(&it.own.id).into_iter().flatten();
                for gap in gaps.filter(|gap| gap.risk) {
                    let says = format!("{}: {}", it.name, gap.text);
                    add(&it.account_id, 2 * weight, says, &gap.record_id);
                }
            }
            Record::Meeting(it) if here(&it.account_id) => {
                let day = it.date.get(..10).unwrap_or_default();
                if day >= today.as_str() && day <= week.as_str() {
                    let says = format!("Reunión el {day}: {}", it.title);
                    add(&it.account_id, 3, says, &it.own.id);
                }
            }
            _ => {}
        }
    }
    let changes: Vec<&Change> = changes
        .filter(|change| change.at >= now - 7 * DAY_MS)
        .collect();
    for account in &accounts {
        let id = account.own.id.as_str();
        if account.status == Status::AtRisk {
            add(id, 3, "Cuenta marcada en riesgo".into(), id);
        }
        let mut recent = changes.iter().filter(|change| change.account_id == id);
        if let Some(last) = recent.next() {
            let count = 1 + recent.count();
            let unit = if count == 1 { "cambio" } else { "cambios" };
            let says = format!("{count} {unit} en los últimos 7 días");
            add(id, 1, says, &last.record_id);
        }
    }
    all.sort_by_key(|it| std::cmp::Reverse(it.score));
    all
}

/// The next ones, the first ones first.
pub fn upcoming<'a>(meetings: impl IntoIterator<Item = &'a Meeting>, now: i64) -> Vec<&'a Meeting> {
    let next = meetings.into_iter();
    let mut next: Vec<_> = next
        .filter(|it| it.at().is_some_and(|at| at >= now))
        .collect();
    next.sort_by(|a, b| a.date.cmp(&b.date));
    next
}

#[cfg(test)]
mod tests {
    use super::super::tests::{NOW, seed};
    use super::super::{DEMO_ACCOUNT, DEMO_OPPORTUNITY, DEMO_PAST_MEETING};
    use super::*;

    fn opportunities(records: &[Record]) -> Vec<&Opportunity> {
        let all = records.iter().filter_map(|record| match record {
            Record::Opportunity(it) => Some(it),
            _ => None,
        });
        all.collect()
    }

    #[test]
    fn a_period_has_its_days() {
        let range = |period: Period| {
            let (from, to) = period.range(NOW);
            format!("{from}/{to}")
        };
        assert_eq!(range(Period::Next30Days), "2026-11-01/2026-12-20");
        assert_eq!(range(Period::ThisMonth), "2026-11-01/2026-11-30");
        assert_eq!(range(Period::NextMonth), "2026-12-01/2026-12-31");
        assert_eq!(range(Period::ThisQuarter), "2026-10-01/2026-12-31");
        assert_eq!(range(Period::All), "/");
        // 2026-12-28: the month after is of another year.
        let (from, to) = Period::NextMonth.range(1_798_426_800_000);
        assert_eq!((from.as_str(), to.as_str()), ("2027-01-01", "2027-01-31"));
    }

    #[test]
    fn each_opportunity_counts_once_in_its_currency() {
        let seed = seed();
        let first = opportunities(&seed.records)[0].clone();
        let like = |id: &str, currency: &str, amount: f64, stage: Stage| {
            let mut it = first.clone();
            it.own.id = id.into();
            it.currency = currency.into();
            (it.amount, it.stage) = (amount, stage);
            it
        };
        let more = [
            like("x_eur", "EUR", 10., Stage::Proposal),
            like("x_won", "USD", 5., Stage::Won),
            like("x_lost", "USD", 999., Stage::Lost),
        ];
        let mut all = opportunities(&seed.records);
        all.extend(opportunities(&seed.records));
        all.extend(&more);
        let totals = forecast(all.iter().copied(), &Filter::default());
        let [eur, usd] = totals.as_slice() else {
            panic!("two currencies");
        };
        let commit = usd.of(Bucket::In(Category::Commit));
        assert_eq!(commit.amount, 120_000.);
        assert_eq!(commit.ids, [DEMO_OPPORTUNITY, "o_litoral"]);
        assert_eq!(usd.of(Bucket::In(Category::BestCase)).amount, 52_000.);
        assert_eq!(usd.of(Bucket::Won).ids, ["x_won"]);
        assert_eq!(eur.of(Bucket::In(Category::Commit)).amount, 10.);
        assert_eq!(total(&more[..2]), "EUR\u{a0}10 + $5");
    }

    #[test]
    fn a_filter_is_of_days_and_of_people() {
        let seed = seed();
        let all = opportunities(&seed.records);
        let filter = Filter {
            to: all[0].close_date.clone(),
            ..Filter::default()
        };
        let soon = forecast(all.iter().copied(), &filter);
        let commit = soon[0].of(Bucket::In(Category::Commit));
        assert_eq!(commit.ids, [DEMO_OPPORTUNITY]);
        let nobody = Filter::new(Period::All, "nadie", NOW);
        assert!(forecast(all.iter().copied(), &nobody).is_empty());
        let mut undated = all[0].clone();
        undated.close_date.clear();
        assert!(!filter.has(&undated));
        assert!(Filter::new(Period::All, "rep", NOW).has(&undated));
    }

    #[test]
    fn what_the_demos_opportunity_lacks() {
        let seed = seed();
        let records: Vec<&Record> = seed.records.iter().collect();
        let all = opportunities(&seed.records);
        let found = gaps(all[0], &records, NOW);
        let texts: Vec<&str> = found.iter().map(|gap| gap.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Sin próximo paso acordado",
                "No hay un decisor identificado en la cuenta",
                "Sin reuniones desde hace 26 días",
                "Comprometida sin proceso de decisión documentado",
                "Riesgo anotado: Competidor.",
            ]
        );
        assert_eq!(found[2].record_id, DEMO_PAST_MEETING);
        let mut won = all[0].clone();
        won.stage = Stage::Won;
        assert!(gaps(&won, &records, NOW).is_empty());

        let each = all.iter();
        let lacks = each.map(|it| (it.own.id.clone(), gaps(it, &records, NOW)));
        let first = priorities(&records, seed.changes.iter(), &lacks.collect(), NOW);
        assert_eq!(first[0].account_id, DEMO_ACCOUNT);
        // It closes soon, three risks, a meeting this week and a change.
        assert_eq!(first[0].score, 6 + 3 * 6 + 3 + 1);
        assert_eq!(first[0].reasons.len(), 6);
    }
}
