//! AI News of the invented server: stories, an analysis with its audio, and the posts of two
//! accounts. Another analysis takes twenty seconds and its audio fifteen more; the second one
//! that is asked for fails, and so on by turns. A question that says "falla" does too.

use serde_json::{Value, json};
use slack_core::dates;
use time::OffsetDateTime;
use time::macros::format_description;

use super::apps::{App, Call, Reply};

const TAKES: i64 = 20_000;
const AUDIO_TAKES: i64 = 15_000;
const HOUR: i64 = 60 * 60_000;

/// Who publishes, and whether it answered.
const SOURCES: [(&str, bool); 7] = [
    ("Máquina Abierta", true),
    ("El Diario del Código", true),
    ("Nube Azul", true),
    ("Laboratorio Sur", true),
    ("Bitácora de una ingeniera con un nombre larguísimo", true),
    ("Señal y Ruido", true),
    ("La Gaceta Técnica", false),
];

const TITLES: [&str; 9] = [
    "Un equipo pequeño entrena un modelo que cabe en un teléfono",
    "Anthropic is set to launch Claude Opus 6 next week",
    "Los agentes ya revisan el código antes que las personas",
    "La nube sube el precio de sus tarjetas gráficas",
    "Cómo medir si un asistente ayuda de verdad: guía para quien no tiene tiempo de leer guías",
    "Nueva librería para probar prompts",
    "Tres errores al poner un chatbot en una tienda",
    "Un buscador que explica por qué encontró lo que encontró",
    "Así se ahorra la mitad en inferencia",
];

const POSTS: [(&str, bool, bool); 5] = [
    (
        "Lo que un modelo puede hacer hoy en tu teléfono 📱\n\nGuárdalo para luego.",
        true,
        false,
    ),
    ("Cinco herramientas que probamos esta semana.", false, true),
    (
        "Un texto largo de los que hay que desplegar: primero cuenta qué pasó, después por qué \
         importa, luego qué cambia para quien trabaja con esto cada día y, al final, invita a \
         comentar. Aquí ya debería estar cortado, y lo que sigue solo se lee al pulsar.",
        false,
        false,
    ),
    ("", false, false),
    ("Sin imagen: su enlace funciona igual.", true, false),
];

pub struct News {
    /// When the server started: what is signed then keeps its address.
    started: i64,
    insights: Value,
    /// When the audio of the analysis is ready.
    audio_at: i64,
    /// When the one under way was asked for.
    asked: Option<i64>,
    /// How many have been asked for.
    count: u32,
    failure: Option<Value>,
    refreshed: u32,
}

impl News {
    pub fn new(now: i64) -> Self {
        Self {
            started: now,
            insights: insights(now - 5 * HOUR, now),
            audio_at: now,
            asked: None,
            count: 0,
            failure: None,
            refreshed: 0,
        }
    }

    /// Time does the work.
    fn settle(&mut self, now: i64) {
        if self.asked.is_some_and(|asked| now - asked >= TAKES) {
            self.asked = None;
            match self.count % 2 {
                0 => {
                    self.failure =
                        Some(json!({ "error": "El servicio de IA está ocupado.", "at": now }));
                }
                _ => {
                    self.insights = insights(now, self.started);
                    self.audio_at = now + AUDIO_TAKES;
                    self.failure = None;
                }
            }
        }
    }

    fn latest(&self, now: i64) -> Value {
        let mut insights = self.insights.clone();
        let ready = now >= self.audio_at;
        if ready {
            insights["audio"] = json!({ "url": signed(7, self.started), "seconds": 6,
                "voice": "polly", "note": "sin cuota este mes" });
        }
        let mut answer = json!({ "insights": insights, "audioPending": !ready });
        if let Some(failure) = &self.failure {
            answer["failure"] = failure.clone();
        }
        answer
    }

    /// Every third time that they are read again, nobody answers.
    fn list(&mut self, again: bool, now: i64) -> Value {
        self.refreshed += u32::from(again);
        let articles: Vec<Value> = (0..30)
            .map(|n| {
                let title = TITLES[n % TITLES.len()];
                let title = match n / TITLES.len() {
                    0 => title.to_owned(),
                    turn => format!("{title} ({})", turn + 1),
                };
                json!({
                    "title": title,
                    "link": link(n),
                    "snippet": "Dos líneas de lo que cuenta la historia, con tildes y eñes, para \
                        ver dónde se corta cuando no cabe en la tarjeta que le toca.",
                    "pubDate": iso(now - (n as i64 * 80 + 4) * 60_000),
                    "imageUrl": picture(n, self.started),
                    "sourceName": SOURCES[n % 6].0,
                })
            })
            .collect();
        let sources = SOURCES.iter().enumerate().map(|(n, (name, connected))| {
            json!({ "name": name, "connected": connected,
                "stories": if *connected && n != 5 { 6 - n } else { 0 }, "withImage": 3 })
        });
        let sources: Vec<Value> = sources.collect();
        json!({ "articles": articles, "sources": sources, "source": "", "fetchedAt": now,
            "stale": again && self.refreshed.is_multiple_of(3) })
    }

    fn social(&self, now: i64) -> Value {
        let posts: Vec<Value> = POSTS
            .iter()
            .enumerate()
            .map(|(n, (caption, video, album))| {
                json!({ "id": format!("p{n}"), "sourceKey": "instagram#ideas.nuevas",
                    "caption": caption, "isVideo": video, "isAlbum": album,
                    "permalink": format!("https://example.com/p/{n}/"),
                    "publishedAt": iso(now - (n as i64 * 30 + 3) * HOUR),
                    "imageUrl": if n == 4 { None } else { Some(signed(1 + n % 3 * 2, self.started)) } })
            })
            .collect();
        json!({ "posts": posts, "sources": [
            { "key": "instagram#ideas.nuevas", "type": "instagram", "username": "ideas.nuevas",
              "displayName": "Ideas Nuevas", "active": true, "status": "error",
              "followers": 4_900_000 },
            { "key": "instagram#taller", "type": "instagram", "username": "taller",
              "displayName": "El Taller", "active": true, "status": "pending" },
        ] })
    }
}

impl App for News {
    fn answer(&mut self, call: &Call) -> Option<Reply> {
        let ["news", path @ ..] = call.path else {
            return None;
        };
        let now = call.now;
        self.settle(now);
        match (call.method, path) {
            ("GET", []) => {
                let again = call.query.get("refresh").is_some_and(|it| it == "1");
                Some(Reply::ok(self.list(again, now)))
            }
            ("GET", ["insights"]) => Some(Reply::ok(self.latest(now))),
            ("POST", ["refresh"]) => {
                if self.asked.is_some() {
                    return Some(Reply::ok(
                        json!({ "queued": false, "retryAfterSeconds": 60 }),
                    ));
                }
                self.asked = Some(now);
                self.count += 1;
                Some(Reply::ok(json!({ "queued": true })))
            }
            ("GET", ["social"]) => Some(Reply::ok(self.social(now))),
            ("POST", ["ask"]) => {
                let question = call.body["question"].as_str().unwrap_or_default();
                if question.contains("falla") {
                    let why = "No se pudo responder ahora. Intenta de nuevo.";
                    return Some(Reply::refused(502, why));
                }
                Some(Reply::ok(json!({
                    "answer": "Lo más importante es que **un modelo ya cabe en un teléfono** [1], \
                        y eso cambia dos cosas:\n\n- Se puede probar sin pagar por uso [1][4].\n\
                        - Hay que medir si ayuda de verdad [5].\n\nNo hay más datos en [42].",
                    "sources": Value::from_iter([1, 4, 5].map(|n: usize| json!({ "n": n,
                        "title": TITLES[n - 1], "link": link(n - 1),
                        "sourceName": SOURCES[(n - 1) % 6].0 }))),
                })))
            }
            _ => None,
        }
    }
}

fn link(n: usize) -> String {
    format!("https://example.com/noticias/{n}")
}

fn iso(at: i64) -> String {
    let format = format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].000Z");
    moment(at).format(format).unwrap()
}

fn moment(at: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(at / 1000).unwrap()
}

/// One of the files of #general, which `main` makes in this order: three pictures, each large
/// and small, and a voice message.
fn signed(file: usize, at: i64) -> String {
    let port = std::env::args().nth(1).unwrap_or_else(|| "4310".into());
    let format = format_description!("[year][month][day]T[hour][minute][second]Z");
    let date = moment(at).format(format).unwrap();
    format!(
        "http://127.0.0.1:{port}/files/attachments/ch_general/inventado-{file}\
         ?X-Amz-Date={date}&X-Amz-Expires=604800"
    )
}

/// Some come without one.
fn picture(n: usize, at: i64) -> Option<String> {
    (n % 4 != 3).then(|| signed(1 + n % 3 * 2, at))
}

fn insights(at: i64, signed_at: i64) -> Value {
    let story = |n: usize| {
        json!({
            "headline": TITLES[n], "link": link(n), "sourceName": SOURCES[n % 6].0,
            "summary": "Lo que pasó, en una o dos frases escritas por la IA: quién lo hizo, qué \
                cambia y desde cuándo se puede usar.",
            "whyItMatters": "Un equipo como este podría probarlo sin comprar máquinas nuevas ni \
                mandar los datos de sus clientes a otra parte.",
            "thumbnailUrl": picture(n, signed_at),
            "pubDate": iso(at - (n as i64 * 3 + 1) * HOUR),
        })
    };
    let evidence =
        |n: usize| json!({ "title": TITLES[n], "link": link(n), "sourceName": SOURCES[n % 6].0 });
    let trend = |topic: &str, text: &str, of: &[usize]| {
        let of: Vec<Value> = of.iter().map(|n| evidence(*n)).collect();
        json!({ "topic": topic, "text": text, "evidence": of })
    };
    json!({
        "day": dates::iso(dates::company_date(at)),
        "generatedAt": at,
        "storyCount": 38,
        "source": "",
        "articles": [],
        "stories": Value::from_iter([0, 2, 3, 4, 5, 6].map(story)),
        "trends": [
            trend("Modelos pequeños", "La carrera ya no es por el más grande sino por la \
                **eficiencia**: varios caben en un **teléfono**.", &[0, 8]),
            trend("Agentes", "Pasan de responder a **hacer**, casi siempre con alguien que \
                revisa.", &[2, 4, 6]),
            trend("Precios", "Suben las tarjetas y bajan los **precios por uso**.", &[3]),
        ],
        "takeaways": [
            { "lead": "Probar un modelo pequeño en la app de un cliente", "horizon": "ahora",
              "body": "Reduce lo que se paga por uso y funciona sin conexión.",
              "example": "Empezar por el resumen de notas, que ya tiene con qué compararse." },
            { "lead": "Medir antes de extenderlo", "horizon": "trimestre",
              "body": "Con veinte casos reales alcanza para saber si ayuda." },
            { "lead": "Seguir el precio de las tarjetas", "horizon": "vigilar",
              "body": "Si sigue subiendo conviene reservar." },
            { "lead": "Contarlo a los clientes", "body": "En la reunión de cada mes." },
        ],
        "deepDive": {
            "headline": "Un modelo que cabe en un teléfono, explicado",
            "link": link(0), "sourceName": SOURCES[0].0,
            "context": "Hasta ahora, un asistente útil necesitaba una máquina cara en otra parte. \
                Este equipo entrenó uno mucho menor con textos elegidos uno a uno, y en tareas \
                concretas se acerca a los grandes. No sirve para todo, pero cambia dónde puede \
                vivir una función de una aplicación.",
            "implications": ["Una app puede responder sin conexión.",
                "Los datos no salen del aparato.",
                "Hay que probar en teléfonos de hace tres años, no en el último."],
            "questions": ["¿Cuánta batería gasta en una hora?",
                "¿Quién lo mantiene cuando salga el siguiente?"],
        },
        "watchlist": [
            { "topic": "Precios de inferencia", "text": "Si bajan otra vez, cambia la cuenta." },
            { "topic": "Normas europeas", "text": "La guía sale este mes, y afecta a dos \
                clientes." },
        ],
    })
}
