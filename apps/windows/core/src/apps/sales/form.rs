//! What is written of each kind of record: its fields, and what the server would refuse.

use serde_json::{Map, Value};

use super::{Category, Deal, Kind, Part, Service, Stage, Status};

/// The options of a list: what each is worth and what is read.
type Options = Vec<(&'static str, &'static str)>;

#[derive(Clone, Copy, Debug)]
pub enum Input {
    Line,
    /// Several lines; `true`: many, a transcript.
    Area(bool),
    Number,
    Day,
    Moment,
    Check,
    Choice(fn() -> Options),
}

#[derive(Clone, Copy, Debug)]
pub struct Field {
    /// As the server calls it.
    pub name: &'static str,
    pub label: &'static str,
    pub input: Input,
    /// Under it, how to fill it in.
    pub hint: &'static str,
    /// How long its text may be.
    least: usize,
    most: usize,
}

impl Field {
    const fn new(name: &'static str, label: &'static str, input: Input, most: usize) -> Self {
        Self {
            name,
            label,
            input,
            hint: "",
            least: 0,
            most,
        }
    }

    const fn line(name: &'static str, label: &'static str, most: usize) -> Self {
        Self::new(name, label, Input::Line, most)
    }

    const fn area(name: &'static str, label: &'static str, most: usize) -> Self {
        Self::new(name, label, Input::Area(false), most)
    }

    const fn long(name: &'static str, label: &'static str) -> Self {
        Self::new(name, label, Input::Area(true), 60_000)
    }

    const fn day(name: &'static str, label: &'static str) -> Self {
        Self::new(name, label, Input::Day, 10)
    }

    const fn choice(name: &'static str, label: &'static str, options: fn() -> Options) -> Self {
        Self::new(name, label, Input::Choice(options), 64)
    }

    const fn check(name: &'static str, label: &'static str) -> Self {
        Self::new(name, label, Input::Check, 0)
    }

    const fn hint(self, hint: &'static str) -> Self {
        Self { hint, ..self }
    }

    /// It can't be left out.
    const fn needed(self) -> Self {
        Self { least: 1, ..self }
    }

    /// It takes the whole width of the form.
    pub fn is_wide(&self) -> bool {
        matches!(self.input, Input::Area(_) | Input::Check)
    }

    fn is_right(&self, value: Option<&Value>) -> bool {
        match self.input {
            Input::Check | Input::Choice(_) | Input::Day | Input::Moment => true,
            Input::Number => {
                let amount = value.and_then(Value::as_f64).unwrap_or(0.);
                (0. ..=1e12).contains(&amount)
            }
            Input::Line | Input::Area(_) => {
                let text = value.and_then(Value::as_str).unwrap_or_default();
                let units = text.trim().encode_utf16().count();
                (self.least..=self.most).contains(&units)
            }
        }
    }
}

const SOURCE: Field = Field::line("source", "Fuente del dato", 500)
    .hint("De dónde salió (un enlace, un directorio, una llamada)");
const SOURCE_DATE: Field = Field::day("sourceDate", "Fecha de la fuente");

const ACCOUNT: &[Field] = &[
    Field::line("name", "Empresa", 160).needed(),
    Field::line("domain", "Sitio web", 200),
    Field::line("industry", "Industria", 120),
    Field::line("size", "Tamaño", 60),
    Field::line("country", "País", 80),
    Field::line("segment", "Segmento", 80),
    Field::choice("status", "Estado", Status::options),
    Field::check("strategic", "Cliente estratégico"),
    Field::area("notes", "Notas", 6000),
    SOURCE,
    SOURCE_DATE,
];

const CONTACT: &[Field] = &[
    Field::line("name", "Nombre", 160).hint("Déjalo vacío si aún no se identifica a la persona"),
    Field::line("title", "Cargo", 160),
    Field::choice("role", "Rol en la decisión", Part::options),
    Field::line("email", "Correo", 200),
    Field::line("phone", "Teléfono", 60),
    Field::area("notes", "Notas", 2000),
    SOURCE,
    SOURCE_DATE,
];

const OPPORTUNITY: &[Field] = &[
    Field::line("name", "Oportunidad", 160).needed(),
    Field::choice("type", "Tipo", Deal::options),
    Field::choice("service", "Servicio", Service::options),
    Field::new("amount", "Monto", Input::Number, 0),
    Field {
        least: 3,
        ..Field::line("currency", "Moneda (USD, EUR…)", 3)
    },
    Field::choice("stage", "Etapa", Stage::options),
    Field::choice(
        "forecastCategory",
        "Categoría de pronóstico",
        Category::options,
    ),
    Field::day("closeDate", "Fecha de cierre"),
    Field::line("nextStep", "Próximo paso", 400),
    Field::day("nextStepDate", "Fecha del próximo paso"),
    Field::area("criteria", "Criterios de decisión", 3000),
    Field::area("process", "Proceso de decisión", 3000),
    Field::area("risks", "Riesgos", 3000),
];

const MEETING: &[Field] = &[
    Field::line("title", "Reunión", 200).needed(),
    Field::new("date", "Fecha y hora", Input::Moment, 40),
    Field::line("attendees", "Asistentes", 1000),
    Field::area("goal", "Objetivo", 1000),
    Field::long("notes", "Notas o transcripción").hint(
        "Pega las notas o la transcripción. Con «[00:12:30] Nombre: texto» las citas llevan \
         hablante y minuto.",
    ),
];

const CALL: &[Field] = &[
    Field::line("title", "Llamada", 200).needed(),
    Field::new("date", "Fecha y hora", Input::Moment, 40),
    Field::line("repName", "Nombre del vendedor en la transcripción", 120)
        .hint("Como aparece antes de los dos puntos: «Lucía»"),
    Field::long("transcript", "Transcripción")
        .hint("Una línea por intervención: «[00:01:10] Lucía: texto»"),
    Field::check("shareable", "Mis colegas pueden ver esta llamada"),
];

const DOC: &[Field] = &[
    Field::line("title", "Documento", 200).needed(),
    Field::long("body", "Contenido"),
    Field::line("expertName", "Experto o responsable del tema", 120),
    Field::line("tags", "Etiquetas", 300),
    Field::line("url", "Enlace", 500),
    Field::day("sourceDate", "Fecha del documento"),
];

const COMPETITOR: &[Field] = &[
    Field::line("name", "Proveedor", 160).needed(),
    Field::area("strengths", "Fortalezas", 4000),
    Field::area("weaknesses", "Debilidades", 4000),
    Field::area("pricing", "Precios", 2000),
    Field::area("notes", "Notas", 6000),
    Field::line("url", "Enlace de la fuente", 500),
    SOURCE_DATE,
];

pub fn fields(kind: Kind) -> &'static [Field] {
    match kind {
        Kind::Account => ACCOUNT,
        Kind::Contact => CONTACT,
        Kind::Opportunity => OPPORTUNITY,
        Kind::Meeting => MEETING,
        Kind::Call => CALL,
        Kind::Doc => DOC,
        Kind::Competitor => COMPETITOR,
    }
}

/// `Nuevo cliente`, `Editar oportunidad`.
pub fn title(kind: Kind, new: bool) -> String {
    let does = match kind {
        _ if !new => "Editar",
        Kind::Opportunity | Kind::Meeting | Kind::Call => "Nueva",
        _ => "Nuevo",
    };
    format!("{does} {}", kind.label())
}

/// What there is in a choice nobody has made, which is what the server puts then.
pub fn first_choice(field: &str) -> &'static str {
    match field {
        "status" => Status::default().id(),
        "type" => Deal::default().id(),
        "stage" => Stage::default().id(),
        "forecastCategory" => Category::default().id(),
        _ => "",
    }
}

/// The names of the fields the server would refuse as they are.
pub fn wrong(kind: Kind, values: &Map<String, Value>) -> Vec<&'static str> {
    let fields = fields(kind).iter();
    let wrong = fields.filter(|field| !field.is_right(values.get(field.name)));
    wrong.map(|field| field.label).collect()
}

/// The digits of a number in base 36, as JavaScript writes them.
fn base36(mut number: u64) -> String {
    let mut digits = Vec::new();
    loop {
        let digit = char::from_digit((number % 36) as u32, 36);
        digits.extend(digit);
        number /= 36;
        if number == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

/// For a new record: `opp_mhx3k2l9ab12cd`, in order of when they were made.
pub fn new_id(kind: Kind, now: i64) -> String {
    let kind = match kind {
        Kind::Account => "acct",
        Kind::Contact => "ct",
        Kind::Opportunity => "opp",
        Kind::Meeting => "meet",
        Kind::Call => "call",
        Kind::Doc => "doc",
        Kind::Competitor => "comp",
    };
    // Six digits: 36⁶.
    let chance = rand::random_range(0..2_176_782_336_u64);
    let (when, chance) = (base36(now.unsigned_abs()), base36(chance));
    format!("{kind}_{when}{chance:0>6}")
}

/// What makes the changes of a proposal be made only once, however many times they are sent.
/// The web's has no trace of which changes they are, and so after some of them the others
/// weren't made.
pub fn apply_key(artifact_id: &str, updated_at: i64, updates: &[super::Update]) -> String {
    let safe = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    let id: Vec<char> = artifact_id.chars().filter(safe).collect();
    let id: String = id[id.len().saturating_sub(12)..].iter().collect();
    // FNV-1a: only to tell some changes from others.
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for update in updates {
        for text in [&update.record_id, &update.field, &update.value] {
            for byte in text.bytes().chain([0]) {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
    let when = base36(updated_at.unsigned_abs());
    format!("crm-{id}-{when}-{}", base36(hash))
}

#[cfg(test)]
mod tests {
    use super::super::Update;
    use super::*;
    use serde_json::json;

    fn values(value: Value) -> Map<String, Value> {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn what_is_missing_is_said_by_its_name() {
        let wrong = |kind, value| wrong(kind, &values(value));
        assert_eq!(wrong(Kind::Account, json!({})), ["Empresa"]);
        assert_eq!(wrong(Kind::Account, json!({ "name": " " })), ["Empresa"]);
        assert!(wrong(Kind::Contact, json!({})).is_empty());
        let one = json!({ "name": "Fase 1", "currency": "USD", "amount": 5.5 });
        assert!(wrong(Kind::Opportunity, one).is_empty());
        let one = json!({ "name": "Fase 1", "currency": "US", "amount": -1 });
        let bad = wrong(Kind::Opportunity, one);
        assert_eq!(bad, ["Monto", "Moneda (USD, EUR…)"]);
        let long = json!({ "title": "x", "notes": "x".repeat(60_001) });
        assert_eq!(wrong(Kind::Meeting, long), ["Notas o transcripción"]);
    }

    #[test]
    fn a_form_is_called_by_what_it_writes() {
        assert_eq!(title(Kind::Account, true), "Nuevo cliente");
        assert_eq!(title(Kind::Meeting, true), "Nueva reunión");
        assert_eq!(title(Kind::Doc, false), "Editar documento");
        for kind in Kind::ALL {
            for field in fields(*kind) {
                if let Input::Choice(options) = field.input {
                    let first = first_choice(field.name);
                    assert!(options().iter().any(|(id, _)| *id == first), "{first}");
                }
            }
        }
    }

    #[test]
    fn ids_and_keys_are_the_ones_the_server_takes() {
        assert_eq!(base36(0), "0");
        assert_eq!(base36(35 * 36 + 10), "za");
        let id = new_id(Kind::Opportunity, 1_795_186_800_000);
        assert_eq!(id.len(), "opp_".len() + 8 + 6);
        assert!(id.starts_with("opp_"));
        let update = |value: &str| Update {
            record_id: "o_1".into(),
            field: "nextStep".into(),
            value: value.into(),
        };
        let (one, other) = ([update("Llamar")], [update("Escribir")]);
        let key = apply_key("art_followup_0123456789abcdef0123", 1_795_186_800_000, &one);
        assert!(key.starts_with("crm-89abcdef0123-"));
        assert!((8..=64).contains(&key.len()));
        let same = |id: &str, updates: &[Update]| apply_key(id, 1_795_186_800_000, updates) == key;
        assert!(same("art_followup_0123456789abcdef0123", &one));
        assert!(!same("art_followup_0123456789abcdef0123", &other));
    }
}
