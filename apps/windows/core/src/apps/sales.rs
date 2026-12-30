//! Sales (packages/shared/src/sales.ts): the companies the team sells to with their contacts,
//! opportunities and meetings, and what the assistant writes about them. What each person sees
//! is decided by the server. Money, the forecast, the priorities and the return of a project
//! are worked out here, never by the model.
//!
//! What only the server uses (exact quotes, the figures of the coaching, the hours of a
//! project) stays there.

pub mod book;
pub mod forecast;
pub mod form;
pub mod place;
pub mod pptx;
pub mod roi;
pub mod text;

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::api::{Api, ApiError};
use crate::apps::insights::plain;
use crate::model::{Role, readable};
use roi::Inputs;

/// What the guided demo goes through. The rest of its rows start the same way.
pub const DEMO_ACCOUNT: &str = "demo_acct_andina";
pub const DEMO_OPPORTUNITY: &str = "demo_opp_andina";
pub const DEMO_MEETING: &str = "demo_meet_andina_next";
pub const DEMO_PAST_MEETING: &str = "demo_meet_andina_past";

/// Sales is for the team: never for someone from outside.
pub fn can_use(role: Role) -> bool {
    role != Role::Guest
}

/// The leadership panel, and giving a record to someone else.
pub fn leads(role: Role) -> bool {
    role == Role::Admin
}

// --- What is chosen from a list ----------------------------------------------------------

/// Each as the server writes it and as a person reads it. After the name, the one there is
/// when nobody has chosen.
macro_rules! choice {
    ($(#[$about:meta])* $name:ident: $first:ident { $($it:ident = $id:literal, $label:literal;)* }) => {
        $(#[$about])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            $(#[serde(rename = $id)] $it),*
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$it),*];

            pub fn id(self) -> &'static str {
                match self { $(Self::$it => $id),* }
            }

            pub fn label(self) -> &'static str {
                match self { $(Self::$it => $label),* }
            }

            pub fn of(id: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|it| it.id() == id)
            }

            /// To choose one.
            pub fn options() -> Vec<(&'static str, &'static str)> {
                Self::ALL.iter().map(|it| (it.id(), it.label())).collect()
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::$first
            }
        }
    };
}

choice! {
    Kind: Account {
        Account = "account", "cliente";
        Contact = "contact", "contacto";
        Opportunity = "opportunity", "oportunidad";
        Meeting = "meeting", "reunión";
        Call = "call", "llamada";
        Doc = "doc", "documento";
        Competitor = "competitor", "competidor";
    }
}

choice! {
    Stage: Prospecting {
        Prospecting = "prospeccion", "Prospección";
        Discovery = "descubrimiento", "Descubrimiento";
        Proposal = "propuesta", "Propuesta";
        Negotiation = "negociacion", "Negociación";
        Won = "cerrada_ganada", "Cerrada ganada";
        Lost = "cerrada_perdida", "Cerrada perdida";
    }
}

impl Stage {
    pub fn is_open(self) -> bool {
        !matches!(self, Self::Won | Self::Lost)
    }
}

choice! {
    /// How sure an opportunity is, as whoever sells it says.
    Category: Pipeline {
        Commit = "commit", "Comprometido";
        BestCase = "best_case", "Adicional (mejor caso)";
        Pipeline = "pipeline", "Pipeline";
        Omitted = "omitted", "Fuera del pronóstico";
    }
}

choice! {
    Status: Prospect {
        Prospect = "prospecto", "Prospecto";
        Client = "cliente", "Cliente";
        AtRisk = "en_riesgo", "En riesgo";
        Inactive = "inactivo", "Inactivo";
    }
}

choice! {
    /// What a contact has to do with the decision.
    Part: Unknown {
        Unknown = "", "Sin definir";
        Decides = "decisor", "Decisor";
        Champion = "campeon", "Campeón";
        Influences = "influenciador", "Influenciador";
        Uses = "usuario", "Usuario";
        Buys = "compras", "Compras";
        Blocks = "bloqueador", "Bloqueador";
    }
}

choice! {
    /// What the company sells.
    Service: Unknown {
        Unknown = "", "Sin definir";
        Development = "desarrollo", "Desarrollo a medida";
        Ai = "ia", "IA y automatización";
        Discovery = "discovery", "Discovery y consultoría";
        Support = "soporte", "Mantenimiento y soporte";
        Team = "equipo", "Equipo dedicado (horas)";
    }
}

choice! {
    /// What an opportunity is with this client.
    Deal: New {
        New = "nueva", "Proyecto nuevo";
        Renewal = "renovacion", "Renovación";
        Expansion = "expansion", "Ampliación";
    }
}

choice! {
    /// What the assistant can be asked to write.
    Flow: Discovery {
        Discovery = "discovery", "Descubrimiento y enriquecimiento";
        Outreach = "outreach", "Investigación y primer contacto";
        Competitive = "competitive", "Inteligencia competitiva";
        Answer = "answer", "Respuesta interna";
        Prep = "prep", "Preparación de la reunión";
        Agenda = "agenda", "Agenda de reuniones";
        FollowUp = "followup", "Seguimiento de la reunión";
        Quotes = "quotes", "Citas textuales";
        Coaching = "coaching", "Coaching individual";
        Trends = "trends", "Tendencias de coaching";
        Signals = "signals", "Señales de la cuenta";
        Strategy = "strategy", "Estrategia de la oportunidad";
        Deck = "deck", "Presentación comercial";
    }
}

choice! {
    /// What a point of the assistant's is worth.
    Worth: Hypothesis {
        Fact = "hecho", "Hecho documentado";
        Hypothesis = "hipotesis", "Hipótesis por validar";
        Missing = "pendiente", "Pendiente: faltan datos";
        Action = "accion", "Acción";
        Quote = "cita", "Cita textual";
        Paraphrase = "parafrasis", "Paráfrasis";
    }
}

/// A field as a person calls it.
pub fn field_label(field: &str) -> &str {
    match field {
        "stage" => "Etapa",
        "forecastCategory" => "Categoría de pronóstico",
        "amount" => "Monto",
        "closeDate" => "Fecha de cierre",
        "nextStep" => "Próximo paso",
        "nextStepDate" => "Fecha del próximo paso",
        "risks" => "Riesgos",
        "criteria" => "Criterios de decisión",
        "process" => "Proceso de decisión",
        "status" => "Estado",
        "notes" => "Notas",
        "name" => "Nombre",
        "title" => "Título",
        "date" => "Fecha",
        "role" => "Rol",
        "ownerName" => "Responsable",
        "strategic" => "Estratégica",
        "email" => "Correo",
        "goal" => "Objetivo",
        other => other,
    }
}

/// The value of a field as a person reads it.
pub fn value_label(field: &str, value: &str) -> String {
    let named = match field {
        "stage" => Stage::of(value).map(Stage::label),
        "forecastCategory" => Category::of(value).map(Category::label),
        _ => None,
    };
    match (named, value) {
        (Some(label), _) => label.to_owned(),
        (None, "") => "(vacío)".to_owned(),
        (None, value) => value.to_owned(),
    }
}

// --- Records -----------------------------------------------------------------------------

/// What every record has.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Own {
    pub id: String,
    pub owner_id: String,
    pub owner_name: String,
    /// Where it was found, and when.
    pub source: String,
    pub source_date: String,
    /// Invented, for the guided demo.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub demo: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Account {
    #[serde(flatten)]
    pub own: Own,
    pub name: String,
    pub domain: String,
    pub industry: String,
    pub size: String,
    pub country: String,
    pub segment: String,
    pub status: Status,
    pub strategic: bool,
    pub watchers: Vec<String>,
    pub notes: String,
    /// The channel where the work for this client is done.
    pub channel_id: String,
    /// What isn't used here, for the record to go back whole.
    #[serde(flatten)]
    rest: Map<String, Value>,
}

impl Account {
    /// What it is grouped by.
    pub fn segment(&self) -> &str {
        match self.segment.as_str() {
            "" => &self.industry,
            segment => segment,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Contact {
    #[serde(flatten)]
    pub own: Own,
    pub account_id: String,
    /// Empty: only the position is known.
    pub name: String,
    pub title: String,
    pub email: String,
    pub role: Part,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Opportunity {
    #[serde(flatten)]
    pub own: Own,
    pub account_id: String,
    pub name: String,
    pub service: Service,
    pub amount: f64,
    pub currency: String,
    pub stage: Stage,
    pub forecast_category: Category,
    pub close_date: String,
    pub next_step: String,
    pub next_step_date: String,
    pub criteria: String,
    pub process: String,
    pub risks: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roi: Option<Inputs>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Meeting {
    #[serde(flatten)]
    pub own: Own,
    pub account_id: String,
    pub opportunity_id: String,
    pub title: String,
    /// A moment, in ISO.
    pub date: String,
    pub attendees: String,
    pub notes: String,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

impl Meeting {
    pub fn at(&self) -> Option<i64> {
        text::moment(&self.date)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Call {
    #[serde(flatten)]
    pub own: Own,
    pub account_id: String,
    pub title: String,
    pub date: String,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Doc {
    #[serde(flatten)]
    pub own: Own,
    pub title: String,
    pub expert_name: String,
    pub tags: String,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Competitor {
    #[serde(flatten)]
    pub own: Own,
    pub name: String,
    pub strengths: String,
    pub pricing: String,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Record {
    Account(Account),
    Contact(Contact),
    Opportunity(Opportunity),
    Meeting(Meeting),
    Call(Call),
    Doc(Doc),
    Competitor(Competitor),
}

impl Record {
    pub fn own(&self) -> &Own {
        match self {
            Self::Account(it) => &it.own,
            Self::Contact(it) => &it.own,
            Self::Opportunity(it) => &it.own,
            Self::Meeting(it) => &it.own,
            Self::Call(it) => &it.own,
            Self::Doc(it) => &it.own,
            Self::Competitor(it) => &it.own,
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Self::Account(_) => Kind::Account,
            Self::Contact(_) => Kind::Contact,
            Self::Opportunity(_) => Kind::Opportunity,
            Self::Meeting(_) => Kind::Meeting,
            Self::Call(_) => Kind::Call,
            Self::Doc(_) => Kind::Doc,
            Self::Competitor(_) => Kind::Competitor,
        }
    }

    /// The account it hangs from, if it hangs from one.
    pub fn account_id(&self) -> Option<&str> {
        let id = match self {
            Self::Contact(it) => &it.account_id,
            Self::Opportunity(it) => &it.account_id,
            Self::Meeting(it) => &it.account_id,
            Self::Call(it) => &it.account_id,
            Self::Account(_) | Self::Doc(_) | Self::Competitor(_) => return None,
        };
        (!id.is_empty()).then_some(id)
    }

    /// What it is called.
    pub fn label(&self) -> String {
        match self {
            Self::Account(it) => it.name.clone(),
            Self::Opportunity(it) => it.name.clone(),
            Self::Competitor(it) => it.name.clone(),
            Self::Contact(it) if it.name.is_empty() => format!("{} (por identificar)", it.title),
            Self::Contact(it) => it.name.clone(),
            Self::Meeting(it) => it.title.clone(),
            Self::Call(it) => it.title.clone(),
            Self::Doc(it) => it.title.clone(),
        }
    }

    /// The day of what is told in it.
    pub fn date(&self) -> &str {
        let date = match self {
            Self::Meeting(it) => &it.date,
            Self::Call(it) => &it.date,
            other => &other.own().source_date,
        };
        date.get(..10).unwrap_or(date)
    }

    /// What a field the assistant may propose to change says now.
    pub fn current(&self, field: &str) -> String {
        match (self, field) {
            (Self::Opportunity(it), "stage") => it.stage.id().into(),
            (Self::Opportunity(it), "forecastCategory") => it.forecast_category.id().into(),
            (Self::Opportunity(it), "amount") => plain(it.amount),
            (Self::Opportunity(it), "closeDate") => it.close_date.clone(),
            (Self::Opportunity(it), "nextStep") => it.next_step.clone(),
            (Self::Opportunity(it), "nextStepDate") => it.next_step_date.clone(),
            (Self::Opportunity(it), "risks") => it.risks.clone(),
            (Self::Opportunity(it), "criteria") => it.criteria.clone(),
            (Self::Opportunity(it), "process") => it.process.clone(),
            (Self::Account(it), "status") => it.status.id().into(),
            (Self::Account(it), "notes") => it.notes.clone(),
            _ => String::new(),
        }
    }

    /// All of it, as the server takes it, to change something.
    pub fn values(&self) -> Map<String, Value> {
        match serde_json::to_value(self) {
            Ok(Value::Object(values)) => values,
            _ => Map::new(),
        }
    }
}

/// A field of a record that changed.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Change {
    pub record_id: String,
    pub account_id: String,
    pub label: String,
    /// `creado`: the record is new.
    pub field: String,
    pub from: String,
    pub to: String,
    pub by_name: String,
    pub at: i64,
    pub demo: bool,
}

// --- The projects of the app -------------------------------------------------------------

/// A client's channel with the hours written down in it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Project {
    pub channel_id: String,
    pub name: String,
    pub client_names: Vec<String>,
    pub people: i64,
    pub hours30: f64,
    /// The thirty days before those.
    pub hours_prev30: f64,
    pub hours_total: f64,
    pub last_entry: String,
    /// In dollars, and only for the admins.
    pub billed30: Option<f64>,
    pub billed_total: Option<f64>,
    /// With nobody's rate.
    pub unpriced_hours30: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Warn,
    Bad,
}

impl Project {
    /// What its hours say to whoever sells to that client.
    pub fn signals(&self) -> Vec<(String, Tone)> {
        if self.hours_total == 0. {
            return vec![("Sin horas registradas todavía".into(), Tone::Warn)];
        }
        let (before, now) = (self.hours_prev30, self.hours30);
        let (was, is) = (plain(before), plain(now));
        let mut signals = Vec::new();
        if now == 0. {
            let says = "Sin horas en los últimos 30 días: el proyecto está en pausa o terminó; \
                        buen momento para proponer la siguiente fase o un plan de soporte";
            signals.push((says.into(), Tone::Bad));
        } else if before > 0. && now >= before * 1.3 {
            let says = format!(
                "Las horas subieron de {was} a {is} en 30 días: señal para proponer un equipo \
                 dedicado o ampliar el alcance"
            );
            signals.push((says, Tone::Good));
        } else if before > 0. && now <= before * 0.6 {
            let says = format!(
                "Las horas bajaron de {was} a {is} en 30 días: confirma con el cliente qué sigue \
                 antes de que el proyecto se enfríe"
            );
            signals.push((says, Tone::Warn));
        }
        if let Some(hours) = self.unpriced_hours30.filter(|hours| *hours > 0.) {
            let says = format!(
                "{} h de los últimos 30 días sin tarifa de cobro: defínela en Horas → Cliente",
                plain(hours)
            );
            signals.push((says, Tone::Warn));
        }
        signals
    }
}

// --- What the assistant writes -----------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Item {
    pub text: String,
    pub kind: Worth,
    /// The records behind it.
    pub sources: Vec<String>,
    /// Of a quote: its exact words, which the server has checked.
    pub quote: String,
    pub owner: String,
    pub due: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Section {
    pub heading: String,
    #[serde(deserialize_with = "readable")]
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Draft {
    pub subject: String,
    pub body: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Slide {
    pub title: String,
    pub bullets: Vec<String>,
    pub notes: String,
    /// The first row is its header. Empty: it has none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub table: Vec<Vec<String>>,
}

/// A change to a record that is proposed: nothing is written until a person says so.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Proposal {
    pub record_id: String,
    pub field: String,
    pub value: String,
    pub reason: String,
    pub sources: Vec<String>,
}

/// A company, or someone of it, found in what was pasted.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Lead {
    pub company: String,
    pub domain: String,
    pub industry: String,
    pub country: String,
    pub size: String,
    pub contact_name: String,
    pub contact_title: String,
    pub email: String,
    /// Why it fits. The server doesn't keep it.
    #[serde(skip_serializing)]
    pub fit: String,
    pub source: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Outcome {
    pub title: String,
    pub summary: String,
    #[serde(deserialize_with = "readable")]
    pub sections: Vec<Section>,
    pub draft: Draft,
    #[serde(deserialize_with = "readable")]
    pub crm_updates: Vec<Proposal>,
    #[serde(deserialize_with = "readable")]
    pub slides: Vec<Slide>,
    #[serde(deserialize_with = "readable")]
    pub leads: Vec<Lead>,
}

impl Outcome {
    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
            && self.draft.body.is_empty()
            && self.slides.is_empty()
            && self.summary.is_empty()
    }
}

/// What the assistant wrote, kept for the next one who looks.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub id: String,
    pub flow: Flow,
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub opportunity_id: String,
    #[serde(default)]
    pub meeting_id: String,
    #[serde(default)]
    pub owner_id: String,
    #[serde(default)]
    pub owner_name: String,
    #[serde(default)]
    pub result: Outcome,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub demo: bool,
}

impl Artifact {
    pub fn title(&self) -> &str {
        match self.result.title.as_str() {
            "" => self.flow.label(),
            title => title,
        }
    }
}

/// The records something is about. Empty: not about one.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct About {
    pub account_id: String,
    pub opportunity_id: String,
    pub meeting_id: String,
}

/// What is asked of the assistant.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Ask {
    pub flow: Flow,
    #[serde(flatten)]
    pub about: About,
    /// Of the signals: what changed from this day on.
    pub since: String,
    /// What the person writes or pastes.
    pub input: String,
}

impl Ask {
    /// The same for the same flow about the same records: only one is written at a time.
    pub fn key(&self) -> String {
        let About {
            account_id,
            opportunity_id,
            meeting_id,
        } = &self.about;
        format!(
            "{}:{account_id}:{opportunity_id}:{meeting_id}",
            self.flow.id()
        )
    }
}

// --- Requests ----------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Person {
    pub user_id: String,
    pub name: String,
}

/// All that this person sees.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct State {
    #[serde(deserialize_with = "readable")]
    pub records: Vec<Record>,
    #[serde(deserialize_with = "readable")]
    pub artifacts: Vec<Artifact>,
    /// The last ones first.
    #[serde(deserialize_with = "readable")]
    pub changes: Vec<Change>,
    /// The team, to give them a record.
    #[serde(deserialize_with = "readable")]
    pub people: Vec<Person>,
    #[serde(deserialize_with = "readable")]
    pub projects: Vec<Project>,
}

/// A change to the CRM that was confirmed.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    pub record_id: String,
    pub field: String,
    pub value: String,
}

/// How many changes were made; `repeated`: they had been already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Applied {
    pub count: usize,
    pub repeated: bool,
}

/// How many records were made, and how many companies were already there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Imported {
    pub added: usize,
    pub skipped: usize,
}

impl Api {
    pub async fn sales(&self) -> Result<State, ApiError> {
        self.call(Method::GET, &["sales"], &[], None).await
    }

    /// `values`: the whole record, new or changed, with its `id` and its `kind`.
    pub async fn save_sales_record(&self, values: Map<String, Value>) -> Result<Record, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            record: Record,
        }
        let id = values.get("id").and_then(Value::as_str);
        let id = id.unwrap_or_default().to_owned();
        let path = ["sales", "records", id.as_str()];
        let answer: Answer = self
            .call(Method::PUT, &path, &[], Some(Value::Object(values)))
            .await?;
        Ok(answer.record)
    }

    /// An account takes with it all that hangs from it.
    pub async fn delete_sales_record(&self, id: &str) -> Result<(), ApiError> {
        self.tell(Method::DELETE, &["sales", "records", id], None)
            .await
    }

    /// It takes some seconds; the server itself gives up after 26.
    pub async fn ask_sales(&self, ask: &Ask) -> Result<Artifact, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            artifact: Artifact,
        }
        let body = Some(json!(ask));
        let answer: Answer = self.call(Method::POST, &["sales", "ai"], &[], body).await?;
        Ok(answer.artifact)
    }

    /// The same `key` again changes nothing twice.
    pub async fn apply_to_crm(&self, key: &str, updates: &[Update]) -> Result<Applied, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(default)]
            applied: Vec<Value>,
            #[serde(default)]
            repeated: bool,
        }
        let body = Some(json!({ "key": key, "updates": updates }));
        let answer: Answer = self
            .call(Method::POST, &["sales", "crm", "apply"], &[], body)
            .await?;
        Ok(Applied {
            count: answer.applied.len(),
            repeated: answer.repeated,
        })
    }

    pub async fn import_leads(&self, leads: &[Lead]) -> Result<Imported, ApiError> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Answer {
            added: Vec<Value>,
            skipped: Vec<Value>,
        }
        let body = Some(json!({ "leads": leads }));
        let answer: Answer = self
            .call(Method::POST, &["sales", "import"], &[], body)
            .await?;
        Ok(Imported {
            added: answer.added.len(),
            skipped: answer.skipped.len(),
        })
    }

    /// The demo as it starts or, with `clear`, without it. Real records are never touched.
    pub async fn reset_sales_demo(&self, clear: bool) -> Result<State, ApiError> {
        let body = clear.then(|| json!({ "clear": true }));
        self.call(Method::POST, &["sales", "demo", "reset"], &[], body)
            .await
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The moment the invented records are of: 2026-11-20 15:00 UTC.
    pub const NOW: i64 = 1_795_186_800_000;
    const DAY: i64 = 86_400_000;

    fn day(after: i64) -> String {
        text::utc_day(NOW + after * DAY)
    }

    fn moment(after: i64) -> String {
        text::iso_moment(NOW + after * DAY)
    }

    /// The demo's three accounts, with what the rules look at.
    pub fn seed() -> State {
        let records = json!([
            { "kind": "account", "id": DEMO_ACCOUNT, "ownerId": "rep", "ownerName": "Lucía Vera",
              "name": "Farmacias Andina", "industry": "Farmacéutica", "strategic": true,
              "status": "prospecto", "demo": true, "createdAt": 5 },
            { "kind": "account", "id": "a_litoral", "ownerId": "rep", "ownerName": "Lucía Vera",
              "name": "Distribuidora Litoral", "status": "cliente", "demo": true },
            { "kind": "account", "id": "a_ferretera", "ownerId": "u1", "ownerName": "Ana",
              "name": "Ferretera Central" },
            { "kind": "contact", "id": "c_marta", "accountId": DEMO_ACCOUNT, "demo": true,
              "name": "Marta Salazar", "role": "campeon" },
            { "kind": "contact", "id": "c_cfo", "accountId": DEMO_ACCOUNT, "demo": true,
              "name": "", "title": "Gerente Financiero", "role": "decisor" },
            { "kind": "contact", "id": "c_paola", "accountId": "a_litoral", "demo": true,
              "name": "Paola Mora", "role": "decisor" },
            { "kind": "opportunity", "id": DEMO_OPPORTUNITY, "accountId": DEMO_ACCOUNT,
              "ownerId": "rep", "ownerName": "Lucía Vera", "name": "Plataforma B2B",
              "amount": 84000, "currency": "USD", "stage": "propuesta",
              "forecastCategory": "commit", "closeDate": day(9), "demo": true,
              "criteria": "Integrarse sin atrasos.", "risks": "Competidor.\nPresupuesto." },
            { "kind": "opportunity", "id": "o_litoral", "accountId": "a_litoral",
              "ownerId": "rep", "ownerName": "Lucía Vera", "name": "Renovación anual",
              "amount": 36000, "currency": "USD", "stage": "negociacion",
              "forecastCategory": "commit", "closeDate": day(15), "demo": true,
              "nextStep": "Enviar contrato", "nextStepDate": day(3), "criteria": "Soporte.",
              "process": "Aprueba el gerente." },
            { "kind": "opportunity", "id": "o_ferretera", "accountId": "a_ferretera",
              "ownerId": "u1", "ownerName": "Ana", "name": "Mostrador", "amount": 52000,
              "currency": "USD", "stage": "descubrimiento", "forecastCategory": "best_case",
              "closeDate": day(25), "nextStep": "Demo", "nextStepDate": day(5) },
            { "kind": "meeting", "id": DEMO_PAST_MEETING, "accountId": DEMO_ACCOUNT,
              "opportunityId": DEMO_OPPORTUNITY, "title": "Descubrimiento", "date": moment(-26),
              "notes": "Marta: hola", "demo": true },
            { "kind": "meeting", "id": DEMO_MEETING, "accountId": DEMO_ACCOUNT,
              "opportunityId": DEMO_OPPORTUNITY, "title": "Caso de negocio", "date": moment(2),
              "demo": true },
        ]);
        let changes = json!([{ "recordId": DEMO_OPPORTUNITY, "accountId": DEMO_ACCOUNT,
            "label": "Plataforma B2B", "field": "amount", "from": "72000", "to": "84000",
            "byName": "Lucía Vera", "at": NOW - 5 * DAY, "demo": true }]);
        let people = json!([{ "userId": "u1", "name": "Ana Vela" }]);
        let state = json!({ "records": records, "changes": changes, "people": people });
        serde_json::from_value(state).unwrap()
    }

    #[test]
    fn a_record_goes_back_whole() {
        let sent = json!({ "kind": "contact", "id": "c_1", "accountId": "a_1", "name": "Ana",
            "role": "", "phone": "099", "createdAt": 7, "algo": { "nuevo": [1] } });
        let record: Record = serde_json::from_value(sent).unwrap();
        let values = record.values();
        assert_eq!(values["kind"], "contact");
        assert_eq!(values["phone"], "099");
        assert_eq!(values["algo"], json!({ "nuevo": [1] }));
        assert_eq!(values["role"], "");
        assert!(!values.contains_key("demo"));
        assert_eq!(record.account_id(), Some("a_1"));
    }

    #[test]
    fn one_odd_record_doesnt_lose_the_rest() {
        let state = json!({ "records": [
            { "kind": "cohete", "id": "x" },
            { "kind": "doc", "id": "d", "title": "Tarifas" },
            { "kind": "opportunity", "id": "o", "stage": "otra" },
        ], "artifacts": [{ "id": "a", "flow": "prep", "result": { "sections": [
            { "heading": "Uno", "items": [{ "text": "x", "kind": "hecho" }, { "kind": 5 }] },
        ] } }] });
        let state: State = serde_json::from_value(state).unwrap();
        assert_eq!(state.records.len(), 1);
        assert_eq!(state.records[0].label(), "Tarifas");
        assert_eq!(state.artifacts[0].result.sections[0].items.len(), 1);
        assert_eq!(state.artifacts[0].title(), "Preparación de la reunión");
    }

    #[test]
    fn what_is_asked_is_what_the_server_takes() {
        let ask = Ask {
            flow: Flow::Prep,
            about: About {
                account_id: "a".into(),
                meeting_id: "m".into(),
                ..About::default()
            },
            ..Ask::default()
        };
        let sent = json!({ "flow": "prep", "accountId": "a", "opportunityId": "",
            "meetingId": "m", "since": "", "input": "" });
        assert_eq!(json!(ask), sent);
        assert_eq!(ask.key(), "prep:a::m");
        let lead = Lead {
            company: "Andina".into(),
            fit: "Encaja".into(),
            ..Lead::default()
        };
        assert!(json!(lead).get("fit").is_none());
        assert_eq!(json!(lead)["contactName"], "");
    }

    #[test]
    fn the_hours_of_a_project_say_something() {
        let project = |hours30, hours_prev30, unpriced: Option<f64>| Project {
            hours30,
            hours_prev30,
            hours_total: 119.,
            unpriced_hours30: unpriced,
            ..Project::default()
        };
        let tones = |project: Project| {
            let signals = project.signals().into_iter();
            signals.map(|(_, tone)| tone).collect::<Vec<_>>()
        };
        let grew = project(15., 4., Some(5.));
        assert!(grew.signals()[0].0.contains("subieron de 4 a 15"));
        assert_eq!(tones(grew), [Tone::Good, Tone::Warn]);
        assert_eq!(tones(project(0., 4., None)), [Tone::Bad]);
        assert_eq!(tones(project(2., 4., Some(0.))), [Tone::Warn]);
        assert!(tones(project(4., 4., None)).is_empty());
        assert_eq!(tones(Project::default()), [Tone::Warn]);
    }

    #[test]
    fn a_value_as_it_is_read() {
        assert_eq!(value_label("stage", "propuesta"), "Propuesta");
        assert_eq!(value_label("forecastCategory", "otra"), "otra");
        assert_eq!(value_label("nextStep", ""), "(vacío)");
        let state = seed();
        let opportunity = &state.records[6];
        assert_eq!(opportunity.current("amount"), "84000");
        assert_eq!(opportunity.current("forecastCategory"), "commit");
    }
}
