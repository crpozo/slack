//! Platform Insights of the invented server: the signed-in person is one of its owners. There
//! is a report from yesterday; another one takes ten seconds, and the third fails.

use serde_json::{Value, json};
use slack_core::dates;

use super::PEOPLE;
use super::apps::{App, Call, Reply};

const TAKES: i64 = 10_000;
const DAY: i64 = 24 * 60 * 60_000;

pub struct Insights {
    report: Value,
    /// When the one under way was asked for.
    asked: Option<i64>,
    /// How many have been asked for.
    count: u32,
    error: Option<&'static str>,
}

impl Insights {
    pub fn new(now: i64) -> Self {
        Self {
            report: report(now - DAY, true),
            asked: None,
            count: 0,
            error: None,
        }
    }

    /// Time does the work.
    fn settle(&mut self, now: i64) {
        if self.asked.is_some_and(|asked| now - asked >= TAKES) {
            self.asked = None;
            match self.count % 3 {
                0 => self.error = Some("No se pudieron leer los datos de la plataforma."),
                // Without the analysis, one of them.
                turn => self.report = report(now, turn == 1),
            }
        }
    }
}

impl App for Insights {
    fn answer(&mut self, call: &Call) -> Option<Reply> {
        let ["platform-insights", path @ ..] = call.path else {
            return None;
        };
        self.settle(call.now);
        match (call.method, path) {
            ("GET", ["access"]) => Some(Reply::ok(json!({ "allowed": true }))),
            ("GET", []) => {
                let mut answer = json!({ "report": self.report });
                if let Some(asked) = self.asked {
                    answer["generatingSince"] = asked.into();
                }
                if let Some(error) = self.error {
                    answer["error"] = error.into();
                }
                Some(Reply::ok(answer))
            }
            ("POST", []) => {
                if self.asked.is_none() {
                    self.asked = Some(call.now);
                    self.count += 1;
                    self.error = None;
                }
                Some(Reply::ok(json!({ "queued": true })))
            }
            _ => None,
        }
    }
}

fn report(at: i64, analyzed: bool) -> Value {
    let today = dates::company_date(at);
    let day = |back: i64| dates::iso(dates::add_days(today, -back));
    let per_day: Vec<Value> = (0..30)
        .rev()
        .map(|back| {
            let quiet = matches!(dates::day_of_week(dates::add_days(today, -back)), 0 | 6);
            let count = if quiet { back % 4 } else { 18 + back * 7 % 23 };
            json!({ "date": day(back), "count": count })
        })
        .collect();
    let total: i64 = per_day.iter().filter_map(|it| it["count"].as_i64()).sum();
    let per_hour: Vec<i64> = (0..24)
        .map(|hour| match hour {
            9..=12 | 15..=17 => 40 + hour * 3 % 17,
            8 | 13 | 14 | 18 => 14,
            7 | 19..=21 => 4,
            _ => 0,
        })
        .collect();
    let people: Vec<Value> = PEOPLE
        .iter()
        .enumerate()
        .map(|(n, name)| {
            let n = n as i64;
            json!({ "name": name, "role": if n == 16 { "guest" } else { "member" },
                "messages": 160 - n * 9, "activeDays": 22 - n, "lastActive": day(n % 5),
                "openTasks": n % 6, "tasksDone": 9 - n % 9, "hoursLogged": n as f64 * 2.5 })
        })
        .collect();
    let channels = [
        ("general", 210, 17, Some(0), false),
        ("Diseño", 96, 6, Some(1), false),
        ("Programación", 74, 5, Some(0), false),
        ("Página web", 41, 4, Some(3), true),
        ("Archivo de 2025", 0, 0, None, false),
    ];
    let channels = channels.map(|(name, messages, people, last, outside)| {
        json!({ "name": name, "type": "public", "messages": messages, "people": people,
            "lastMessage": last.map(day), "hasExternals": outside })
    });
    let mut report = json!({
        "generatedAt": at,
        "metrics": {
            "from": day(29), "to": day(0), "days": 30,
            "people": { "total": 17, "active": 14, "guests": 1, "list": people },
            "messages": {
                "total": total, "previous": total - 60, "inChannels": total - 120,
                "inDirectMessages": 120, "replies": 88, "withFiles": 61, "voice": 12,
                "perDay": per_day, "perHour": per_hour,
                "perWeekday": [92, 101, 88, 97, 74, 6, 3], "outsideHours": 37,
            },
            "channels": { "total": 24, "active": 19, "list": channels,
                "quiet": ["Archivo de 2025", "Ideas sueltas 💡"] },
            "tasks": { "boards": 6, "open": 43, "byStatus": { "TODO": 29, "IN_PROGRESS": 14 },
                "created": 31, "done": 27, "unassigned": 8, "stale": 11,
                "medianDaysToDone": 3.5 },
            "calls": { "withNotes": 9, "minutes": 312 },
            "time": { "hours": 187.5, "cost": 12_480.5, "byChannel": [
                { "name": "Página web", "hours": 92.5, "cost": 9_250 },
                { "name": "Diseño", "hours": 64, "cost": 3_230.5 },
                { "name": "Formación", "hours": 31, "cost": null },
            ] },
        },
    });
    if analyzed {
        report["analysis"] = json!({
            "summary": "El equipo conversa sobre todo en #general y en horas de oficina. Las \
                tareas se cierran en pocos días, pero once llevan dos semanas sin que nadie las \
                toque y ocho no tienen responsable.",
            "wins": ["Veintisiete tareas terminadas en el mes.",
                "Casi todo se escribe entre las 9:00 y las 18:00."],
            "risks": ["Ocho tareas abiertas no tienen responsable.",
                "Dos canales llevan todo el mes en silencio."],
            "recommendations": [
                { "title": "Repasar las tareas olvidadas",
                  "why": "11 de las 43 abiertas llevan más de 14 días sin cambios.",
                  "how": "Quince minutos cada lunes: cerrar, repartir o poner fecha a cada una.",
                  "impact": "alto" },
                { "title": "Mover las conversaciones de proyecto a su canal",
                  "why": "#general tiene más del doble de mensajes que cualquier otro.",
                  "how": "Responder allí y dejar #general para lo que es de todos.",
                  "impact": "medio" },
                { "title": "Archivar los canales en silencio",
                  "why": "2 de 24 no tuvieron ningún mensaje.",
                  "how": "Preguntar a quien los creó y archivarlos.",
                  "impact": "bajo" },
            ],
            "questions": ["¿Sigue haciendo falta el canal Ideas sueltas?",
                "¿Quién reparte las tareas nuevas?"],
        });
    } else {
        report["analysisError"] =
            "No se pudo escribir el análisis con IA. Los números sí están al día.".into();
    }
    report
}
