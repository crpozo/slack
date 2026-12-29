//! The sales of the invented server: some clients of the team's and the guided demo, which can
//! be taken away and brought back. The assistant answers after a second, always the same; the
//! strategy fails the first time, and the agenda always.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Map, Value, json};
use slack_core::apps::sales::roi::Model;
use slack_core::apps::sales::text::{Known, iso_moment, utc_day};
use slack_core::apps::sales::{
    Account, DEMO_ACCOUNT, DEMO_MEETING, DEMO_OPPORTUNITY, DEMO_PAST_MEETING,
};
use ulid::Ulid;

use super::apps::{App, Call, Reply};
use super::{ME, PEOPLE, text_of, user_id};

const DAY: i64 = 24 * 60 * 60_000;
/// The person from outside, who isn't of the team.
const TEAM: usize = 16;
const THINKS: Duration = Duration::from_secs(1);
const REP: &str = "Lucía Vera (DEMO)";
/// What is written down when it changes.
const TRACKED: [&str; 16] = [
    "name",
    "title",
    "status",
    "strategic",
    "stage",
    "forecastCategory",
    "amount",
    "currency",
    "closeDate",
    "nextStep",
    "nextStepDate",
    "risks",
    "criteria",
    "process",
    "role",
    "ownerName",
];

const TRANSCRIPT: &str = "\
[00:01:10] Lucía: Gracias por el tiempo. ¿Qué es lo que más les duele hoy del proceso de pedidos?
[00:01:42] Marta Salazar: Los pedidos llegan por WhatsApp y correo, y los digitamos a mano. Tenemos cerca de un 7 por ciento de pedidos con errores.
[00:06:48] Diego Paredes: Mi preocupación es la integración con el ERP. Ya tuvimos un proyecto que se atrasó ocho meses.
[00:07:30] Lucía: Entiendo. Podemos hacer una prueba de integración de dos semanas antes de firmar.
[00:11:15] Marta Salazar: El presupuesto lo aprueba el gerente financiero. Todavía no le hemos presentado esto.
[00:15:40] Diego Paredes: También estamos viendo a PedidoYa Empresas. Nos ofrecieron un piloto gratis de tres meses.";

pub struct Sales {
    records: Vec<Value>,
    artifacts: Vec<Value>,
    changes: Vec<Value>,
    /// The confirmed ones, by their key.
    applied: HashMap<String, Value>,
    /// Asked for once already.
    strategy: bool,
}

/// `with` over `first`.
fn join(mut first: Value, with: Value) -> Value {
    if let (Some(first), Value::Object(with)) = (first.as_object_mut(), with) {
        first.extend(with);
    }
    first
}

impl Sales {
    pub fn new(now: i64) -> Self {
        let mut sales = Self {
            records: clients(now),
            artifacts: Vec::new(),
            changes: Vec::new(),
            applied: HashMap::new(),
            strategy: false,
        };
        sales
            .changes
            .push(json!({ "id": "chg_1", "recordKind": "opportunity",
            "recordId": "opp_soporte", "accountId": "acct_clinica", "label": "Soporte anual",
            "field": "stage", "from": "propuesta", "to": "negociacion", "by": user_id(1),
            "byName": PEOPLE[1], "at": now - 3 * DAY }));
        sales.put_demo(now);
        sales
    }

    fn put_demo(&mut self, now: i64) {
        self.take_demo();
        self.records.extend(demo(now));
        self.artifacts.extend(written(now));
        let change = |field: &str, from: String, to: String, days: i64| {
            json!({ "id": format!("demo_chg_{field}"), "recordKind": "opportunity",
                "recordId": DEMO_OPPORTUNITY, "accountId": DEMO_ACCOUNT,
                "label": "Plataforma de pedidos B2B (DEMO)", "field": field, "from": from,
                "to": to, "by": "demo_rep", "byName": REP, "at": now - days * DAY,
                "demo": true })
        };
        self.changes.extend([
            change("amount", "72000".into(), "84000".into(), 5),
            change("forecastCategory", "best_case".into(), "commit".into(), 12),
            change(
                "closeDate",
                utc_day(now + 40 * DAY),
                utc_day(now + 9 * DAY),
                12,
            ),
        ]);
    }

    fn take_demo(&mut self) {
        for rows in [&mut self.records, &mut self.artifacts, &mut self.changes] {
            rows.retain(|it| it["demo"] != true);
        }
    }

    fn state(&self) -> Reply {
        let mut changes = self.changes.clone();
        changes.sort_by_key(|it| -it["at"].as_i64().unwrap_or(0));
        let people: Vec<Value> = (0..TEAM)
            .map(|n| json!({ "userId": user_id(n), "name": PEOPLE[n] }))
            .collect();
        Reply::ok(json!({
            "records": self.records,
            "artifacts": self.artifacts,
            "changes": changes,
            "people": people,
            "projects": [
                { "channelId": "ch_10", "name": "Página web", "hasExternals": true,
                  "clientNames": [PEOPLE[16]], "people": 4, "hours30": 92.5, "hoursPrev30": 61,
                  "hoursTotal": 640.5, "lastEntry": "2026-12-27", "billed30": 4162.5,
                  "billedTotal": 28822.5, "unpricedHours30": 8 },
                { "channelId": "ch_11", "name": "Aplicación móvil", "hasExternals": false,
                  "clientNames": [], "people": 2, "hours30": 0, "hoursPrev30": 34,
                  "hoursTotal": 212, "lastEntry": "2026-11-14", "billed30": 0,
                  "billedTotal": 9540, "unpricedHours30": 0 },
                { "channelId": "ch_15", "name": "Señalética", "hasExternals": true,
                  "clientNames": [], "people": 0, "hours30": 0, "hoursPrev30": 0,
                  "hoursTotal": 0, "lastEntry": "", "billed30": 0, "billedTotal": 0,
                  "unpricedHours30": 0 },
            ],
        }))
    }

    fn at(&self, id: &str) -> Option<usize> {
        self.records.iter().position(|it| text_of(it, "id") == id)
    }

    /// Puts it in its place, and writes down what is different.
    fn put(&mut self, record: Value, now: i64) -> Vec<Value> {
        let was = self.at(text_of(&record, "id"));
        let before = was.map(|at| self.records[at].clone());
        let label = ["name", "title"]
            .map(|key| text_of(&record, key))
            .into_iter()
            .find(|it| !it.is_empty())
            .unwrap_or_default();
        let account = match text_of(&record, "kind") {
            "account" => text_of(&record, "id"),
            _ => text_of(&record, "accountId"),
        };
        let change = |field: &str, from: String, to: String| {
            json!({ "id": Ulid::new().to_string(), "recordKind": record["kind"],
                "recordId": record["id"], "accountId": account, "label": label, "field": field,
                "from": from, "to": to, "by": user_id(ME), "byName": PEOPLE[ME], "at": now,
                "demo": record["demo"] == true })
        };
        let changes: Vec<Value> = match &before {
            None => vec![change("creado", String::new(), label.to_owned())],
            Some(before) => TRACKED
                .iter()
                .map(|field| (field, said(&before[field]), said(&record[field])))
                .filter(|(_, from, to)| from != to)
                .map(|(field, from, to)| change(field, from, to))
                .collect(),
        };
        self.changes.extend(changes.iter().cloned());
        match was {
            Some(at) => self.records[at] = record,
            None => self.records.push(record),
        }
        changes
    }

    fn save(&mut self, id: &str, call: &Call) -> Reply {
        let mut record = call.body.clone();
        if text_of(&record, "id") != id {
            return Reply::refused(400, "El id no coincide");
        }
        let named = matches!(text_of(&record, "kind"), "account" | "opportunity");
        if named && text_of(&record, "name").trim().is_empty() {
            return Reply::refused(
                400,
                "name: Too small: expected string to have >=1 characters",
            );
        }
        let was = self.at(id).map(|at| self.records[at].clone());
        let owner = text_of(&record, "ownerId").to_owned();
        let person = (0..TEAM).find(|n| user_id(*n) == owner);
        match (person, &was) {
            (Some(person), _) => record["ownerName"] = PEOPLE[person].into(),
            (None, Some(was)) => {
                record["ownerId"] = was["ownerId"].clone();
                record["ownerName"] = was["ownerName"].clone();
            }
            (None, None) => {
                record["ownerId"] = user_id(ME).into();
                record["ownerName"] = PEOPLE[ME].into();
            }
        }
        let made = was.map_or(call.now.into(), |was| was["createdAt"].clone());
        record["createdAt"] = made;
        record["updatedAt"] = call.now.into();
        let changes = self.put(record.clone(), call.now);
        Reply::ok(json!({ "record": record, "changes": changes }))
    }

    fn delete(&mut self, id: &str) -> Reply {
        if self.at(id).is_none() {
            return missing();
        }
        self.records
            .retain(|it| text_of(it, "id") != id && text_of(it, "accountId") != id);
        self.artifacts.retain(|it| {
            ["accountId", "opportunityId", "meetingId"]
                .iter()
                .all(|key| text_of(it, key) != id)
        });
        Reply::ok(json!({ "deleted": [id] }))
    }

    fn ask(&mut self, call: &Call) -> Reply {
        // It holds the whole server meanwhile: there is only one person asking.
        std::thread::sleep(THINKS);
        let ask = call.body;
        let flow = text_of(ask, "flow");
        let first = flow == "strategy" && !std::mem::replace(&mut self.strategy, true);
        if first || flow == "agenda" {
            let says = "El asistente no pudo responder ahora. Intenta de nuevo.";
            return Reply::refused(502, says);
        }
        let refs = ["accountId", "opportunityId", "meetingId"].map(|key| text_of(ask, key));
        let id = match refs.concat().is_empty() {
            true => format!("art_{flow}_mine"),
            false => format!("art_{flow}_{}", refs.join("_")),
        };
        let artifact = json!({ "id": id, "kind": "artifact", "flow": flow, "accountId": refs[0],
            "opportunityId": refs[1], "meetingId": refs[2], "ownerId": user_id(ME),
            "ownerName": PEOPLE[ME], "result": self.writes(flow, refs, text_of(ask, "input")),
            "createdAt": call.now, "updatedAt": call.now });
        self.artifacts.retain(|it| text_of(it, "id") != id);
        self.artifacts.push(artifact.clone());
        Reply::ok(json!({ "artifact": artifact }))
    }

    fn writes(&self, flow: &str, [account, opportunity, meeting]: [&str; 3], input: &str) -> Value {
        let from: Vec<&str> = [meeting, opportunity, account]
            .into_iter()
            .filter(|id| !id.is_empty())
            .collect();
        let item = |kind: &str, text: &str| {
            json!({ "text": text, "kind": kind, "sources": from,
            "quote": "", "owner": "", "due": "" })
        };
        let quote = |words: &str, text: &str| join(item("cita", text), json!({ "quote": words }));
        match flow {
            "discovery" => json!({
                "title": "Empresas que encajan",
                "summary": "Cuatro empresas de las fuentes pegadas.",
                "sections": [
                    { "heading": "Segmentos", "items": [
                        item("hecho", "Dos distribuidoras y dos clínicas."),
                    ] },
                    { "heading": "Datos que faltan", "items": [
                        item("pendiente", "El tamaño de Clínica del Valle no consta."),
                    ] },
                ],
                "leads": leads(),
            }),
            "answer" => {
                let doc = json!({ "sources": ["demo_doc_erp"] });
                json!({
                    "title": "Respuesta",
                    "summary": format!("Sobre: {input}"),
                    "sections": [
                        { "heading": "Respuesta", "items": [
                            join(quote("Una integración estándar toma de 3 a 5 semanas.",
                                "Lo dice la ficha de integraciones."), doc.clone()),
                        ] },
                        { "heading": "Experto o responsable", "items": [
                            join(item("hecho", "Andrés Cueva, responsable técnico."), doc),
                        ] },
                        { "heading": "Sin respaldo en los documentos", "items": [
                            item("pendiente", "El precio exacto no está en ningún documento."),
                        ] },
                    ],
                    "draft": { "subject": "", "body": "Hola:\n\nUna integración estándar toma \
                        de 3 a 5 semanas. Para otros sistemas hacemos antes una evaluación de \
                        dos semanas.\n\nQuedo atento." },
                })
            }
            "followup" => json!({
                "title": "Seguimiento de la reunión",
                "summary": "Hay interés y una fecha; falta quien aprueba el presupuesto.",
                "sections": [
                    { "heading": "Acuerdos", "items": [item("accion", "Enviar la propuesta.")] },
                    { "heading": "Objeciones", "items": [item("parafrasis", "Les preocupa el plazo.")] },
                ],
                "draft": { "subject": "Resumen de nuestra reunión",
                    "body": "Hola:\n\nGracias por su tiempo. Les envío lo que acordamos.\n\nSaludos" },
                "crmUpdates": [
                    { "recordId": opportunity, "field": "nextStep", "value": "Enviar la propuesta",
                      "reason": "Se acordó en la reunión.", "sources": from },
                    { "recordId": opportunity, "field": "stage", "value": "propuesta",
                      "reason": "Ya pidieron precios.", "sources": from },
                    { "recordId": account, "field": "status", "value": "cliente",
                      "reason": "Aceptaron la primera fase.", "sources": [] },
                ],
            }),
            "quotes" => json!({
                "title": format!("Citas sobre \"{input}\""),
                "summary": "1 fragmento exacto en 1 fuente.",
                "sections": [{ "heading": "Citas", "items": [
                    quote("Mi preocupación es la integración con el ERP.",
                        "Descubrimiento con Operaciones y Sistemas · habla Diego Paredes"),
                ] }],
            }),
            "deck" => json!({
                "title": "Presentación comercial",
                "summary": "Para el gerente financiero.",
                "slides": [
                    { "title": "Una sola plataforma", "bullets": ["Menos errores", "Más tiempo"],
                      "notes": "Empezar por el problema." },
                    { "title": "Cómo se trabaja", "bullets": ["Por fases", "Con entregas cada dos semanas"],
                      "notes": "" },
                ],
            }),
            "outreach" => json!({
                "title": "Primer contacto",
                "sections": [{ "heading": "Motivo para escribir", "items": [
                    item("hipotesis", "Se acerca su temporada alta."),
                ] }],
                "draft": { "subject": "Una idea para su temporada alta",
                    "body": "Hola:\n\nVi que se acerca su temporada alta. ¿Hablamos 20 minutos?" },
            }),
            _ => json!({
                "title": "",
                "summary": "Lo que dicen los registros, en pocas palabras.",
                "sections": [
                    { "heading": "Lo que se sabe", "items": [
                        item("hecho", "Hay una oportunidad abierta con fecha de cierre."),
                        item("hipotesis", "Quieren empezar antes de la temporada alta."),
                    ] },
                    { "heading": "Próximos pasos", "items": [
                        join(item("accion", "Confirmar quién aprueba el presupuesto."),
                            json!({ "owner": PEOPLE[ME], "due": "esta semana" })),
                    ] },
                ],
            }),
        }
    }

    fn apply(&mut self, call: &Call) -> Reply {
        let key = text_of(call.body, "key").to_owned();
        if let Some(applied) = self.applied.get(&key) {
            return Reply::ok(json!({ "applied": applied, "repeated": true }));
        }
        let mut applied = Vec::new();
        for update in call.body["updates"].as_array().into_iter().flatten() {
            let (id, field) = (text_of(update, "recordId"), text_of(update, "field"));
            let Some(at) = self.at(id) else {
                return missing();
            };
            let mut record = self.records[at].clone();
            record[field] = match field {
                "amount" => text_of(update, "value").parse::<f64>().unwrap_or(0.).into(),
                _ => update["value"].clone(),
            };
            applied.extend(self.put(record, call.now));
        }
        self.applied.insert(key, applied.clone().into());
        Reply::ok(json!({ "applied": applied, "repeated": false }))
    }

    fn import(&mut self, call: &Call) -> Reply {
        let (mut added, mut skipped) = (Vec::new(), Vec::new());
        for lead in call.body["leads"].as_array().into_iter().flatten() {
            let accounts = self.records.iter();
            let accounts = accounts.filter(|it| text_of(it, "kind") == "account");
            let accounts: Vec<Account> = accounts
                .filter_map(|it| serde_json::from_value(it.clone()).ok())
                .collect();
            let company = text_of(lead, "company");
            if Known::new(accounts.iter()).has(company, text_of(lead, "domain")) {
                skipped.push(json!({ "company": company, "accountId": "" }));
                continue;
            }
            let own = json!({ "ownerId": user_id(ME), "ownerName": PEOPLE[ME],
                "source": lead["source"], "sourceDate": utc_day(call.now),
                "createdAt": call.now, "updatedAt": call.now });
            let id = format!("acct_{}", Ulid::new()).to_lowercase();
            let account = join(
                own.clone(),
                json!({ "kind": "account", "id": id, "name": company,
                "domain": lead["domain"], "industry": lead["industry"],
                "country": lead["country"], "size": lead["size"], "status": "prospecto" }),
            );
            self.put(account.clone(), call.now);
            added.push(account);
            if lead["contactName"] != "" || lead["contactTitle"] != "" {
                let contact = join(
                    own,
                    json!({ "kind": "contact",
                    "id": format!("ct_{}", Ulid::new()).to_lowercase(), "accountId": id,
                    "name": lead["contactName"], "title": lead["contactTitle"],
                    "email": lead["email"], "role": "" }),
                );
                self.put(contact.clone(), call.now);
                added.push(contact);
            }
        }
        Reply::ok(json!({ "added": added, "skipped": skipped }))
    }
}

impl App for Sales {
    fn answer(&mut self, call: &Call) -> Option<Reply> {
        let ["sales", path @ ..] = call.path else {
            return None;
        };
        Some(match (call.method, path) {
            ("GET", []) => self.state(),
            ("PUT", ["records", id]) => self.save(id, call),
            ("DELETE", ["records", id]) => self.delete(id),
            ("POST", ["ai"]) => self.ask(call),
            ("POST", ["crm", "apply"]) => self.apply(call),
            ("POST", ["import"]) => self.import(call),
            ("POST", ["demo", "reset"]) => {
                match call.body["clear"] == true {
                    true => self.take_demo(),
                    false => self.put_demo(call.now),
                }
                self.state()
            }
            _ => return None,
        })
    }
}

fn missing() -> Reply {
    Reply::refused(404, "Registro no encontrado")
}

/// A value as the log of changes has it.
fn said(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        // Not `84000.0`.
        Value::Number(number) => number
            .as_f64()
            .map_or_else(String::new, |it| it.to_string()),
        other => other.to_string(),
    }
}

/// One is already a client, and another has nobody.
fn leads() -> Value {
    let lead = |company: &str, domain: &str, industry: &str, name: &str, title: &str| {
        json!({ "company": company, "domain": domain, "industry": industry, "country": "Ecuador",
            "size": "120 empleados", "contactName": name, "contactTitle": title,
            "email": if name.is_empty() { "" } else { "contacto@ejemplo.test" },
            "fit": "Toma pedidos por WhatsApp y tiene el tamaño que se busca.",
            "source": "Directorio pegado (2026-11)" })
    };
    json!([
        lead(
            "Distribuidora Sierra",
            "sierra.ejemplo.test",
            "Distribución",
            "Elena Coronel",
            "Gerente de Operaciones"
        ),
        lead(
            "Alimentos del Austro",
            "",
            "Distribución",
            "",
            "Gerente de Logística"
        ),
        lead(
            "Clínica Santa Fe S.A.",
            "",
            "Salud",
            "Pablo Ríos",
            "Director"
        ),
        lead("Clínica del Valle", "valle.ejemplo.test", "Salud", "", ""),
    ])
}

/// The team's own ones.
fn clients(now: i64) -> Vec<Value> {
    let day = |days: i64| utc_day(now + days * DAY);
    let moment = |days: i64| iso_moment(now + days * DAY);
    let row = |kind: &str, id: &str, person: usize, more: Value| {
        let own = json!({ "kind": kind, "id": id, "ownerId": user_id(person),
            "ownerName": PEOPLE[person], "source": "", "sourceDate": "",
            "createdAt": now - 60 * DAY, "updatedAt": now - 2 * DAY });
        join(own, more)
    };
    let mut rows = vec![
        row(
            "account",
            "acct_clinica",
            ME,
            json!({ "name": "Clínica Santa Fe",
            "industry": "Salud", "size": "300 empleados", "country": "Ecuador",
            "segment": "Salud", "status": "cliente", "strategic": true,
            "watchers": [user_id(ME)], "channelId": "ch_10",
            "domain": "santafe.ejemplo.test", "source": "Referido de un cliente",
            "sourceDate": day(-200),
            "notes": "Empezaron con un discovery y siguen por fases." }),
        ),
        row(
            "account",
            "acct_transportes",
            ME,
            json!({ "name": "Transportes Quilotoa",
            "industry": "Logística", "country": "Ecuador", "status": "en_riesgo" }),
        ),
        row(
            "account",
            "acct_colegio",
            1,
            json!({ "name": "Colegio Los Álamos, una red de \
            veintidós planteles con un nombre que no cabe en una línea",
            "industry": "Educación", "country": "Colombia", "status": "prospecto" }),
        ),
        row(
            "account",
            "acct_antigua",
            2,
            json!({ "name": "Imprenta Antigua",
            "industry": "Servicios", "status": "inactivo" }),
        ),
        row(
            "contact",
            "ct_elena",
            ME,
            json!({ "accountId": "acct_clinica",
            "name": "Elena Suárez", "title": "Directora médica", "role": "decisor",
            "email": "elena@ejemplo.test", "phone": "099 000 0000" }),
        ),
        row(
            "contact",
            "ct_ivan",
            ME,
            json!({ "accountId": "acct_transportes",
            "name": "Iván Toapanta", "title": "Jefe de flota", "role": "bloqueador" }),
        ),
        row(
            "opportunity",
            "opp_soporte",
            ME,
            json!({ "accountId": "acct_clinica",
            "name": "Soporte anual", "type": "renovacion", "service": "soporte",
            "amount": 24_000, "currency": "USD", "stage": "negociacion",
            "forecastCategory": "commit", "closeDate": day(12), "nextStep": "Firmar el contrato",
            "nextStepDate": day(4), "criteria": "Que respondan el mismo día.",
            "process": "Firma la directora médica.", "risks": "" }),
        ),
        row(
            "opportunity",
            "opp_portal",
            ME,
            json!({ "accountId": "acct_clinica",
            "name": "Portal de pacientes", "type": "expansion", "service": "desarrollo",
            "amount": 61_500.5, "currency": "USD", "stage": "cerrada_ganada",
            "forecastCategory": "commit", "closeDate": day(-2) }),
        ),
        row(
            "opportunity",
            "opp_rutas",
            ME,
            json!({ "accountId": "acct_transportes",
            "name": "Planificador de rutas", "service": "ia", "amount": 18_000,
            "currency": "EUR", "stage": "descubrimiento", "forecastCategory": "best_case",
            "closeDate": day(-3), "nextStep": "Volver a llamar", "nextStepDate": day(-6) }),
        ),
        row(
            "opportunity",
            "opp_matriculas",
            1,
            json!({ "accountId": "acct_colegio",
            "name": "Matrículas en línea", "service": "", "amount": 0, "currency": "USD",
            "stage": "prospeccion", "forecastCategory": "pipeline", "closeDate": "" }),
        ),
        row(
            "meeting",
            "meet_firma",
            ME,
            json!({ "accountId": "acct_clinica",
            "opportunityId": "opp_soporte", "title": "Revisión del contrato",
            "date": moment(3), "attendees": "Elena Suárez", "goal": "Cerrar el alcance.",
            "notes": "" }),
        ),
        row(
            "meeting",
            "meet_flota",
            ME,
            json!({ "accountId": "acct_transportes",
            "opportunityId": "opp_rutas", "title": "Primera visita", "date": moment(-30),
            "attendees": "Iván Toapanta", "goal": "",
            "notes": "[00:02:10] Iván: Hoy planificamos las rutas en una pizarra." }),
        ),
        row(
            "doc",
            "doc_tarifas",
            1,
            json!({ "title": "Tarifas de 2026",
            "body": "La hora de desarrollo cuesta 45 dólares.", "expertName": PEOPLE[1],
            "tags": "precios", "url": "", "sourceDate": "2026-01-10" }),
        ),
        row(
            "competitor",
            "comp_agencia",
            2,
            json!({ "name": "Agencia Rápida",
            "strengths": "Entregan en semanas.", "weaknesses": "No dan soporte.",
            "pricing": "Desde 5.000 dólares por sitio.", "notes": "", "url": "" }),
        ),
    ];
    // Enough of them for the list to be long.
    rows.extend((1..=12).map(|n| {
        row(
            "account",
            &format!("acct_mas_{n}"),
            n % 5,
            json!({
            "name": format!("Comercial Número {n}"), "industry": "Retail",
            "country": "Ecuador", "status": "prospecto" }),
        )
    }));
    rows
}

/// The demo's records: those of packages/shared/src/salesDemo.ts, somewhat shorter.
fn demo(now: i64) -> Vec<Value> {
    let day = |days: i64| utc_day(now + days * DAY);
    let moment = |days: i64| iso_moment(now + days * DAY);
    let row = |kind: &str, id: &str, more: Value| {
        let own = json!({ "kind": kind, "id": id, "ownerId": "demo_rep", "ownerName": REP,
            "source": "Datos ficticios de la demo", "sourceDate": "", "demo": true,
            "createdAt": now - 90 * DAY, "updatedAt": now - 2 * DAY });
        join(own, more)
    };
    vec![
        row(
            "account",
            DEMO_ACCOUNT,
            json!({ "name": "Farmacias Andina (DEMO · ficticia)",
            "domain": "farmacias-andina.ejemplo-demo.test",
            "industry": "Distribución farmacéutica", "size": "180 farmacias",
            "country": "Ecuador", "segment": "Estratégica", "strategic": true,
            "status": "prospecto", "notes": "Cadena ficticia para la demo. Toma pedidos de sus \
            farmacias por WhatsApp y correo; busca una plataforma de pedidos antes de enero." }),
        ),
        row(
            "account",
            "demo_acct_litoral",
            json!({
            "name": "Distribuidora Litoral (DEMO · ficticia)", "industry": "Distribución",
            "country": "Ecuador", "status": "cliente" }),
        ),
        row(
            "account",
            "demo_acct_ferretera",
            json!({
            "name": "Ferretera Central (DEMO · ficticia)", "industry": "Ferretería",
            "country": "Ecuador", "status": "prospecto" }),
        ),
        row(
            "contact",
            "demo_ct_marta",
            json!({ "accountId": DEMO_ACCOUNT,
            "name": "Marta Salazar", "title": "Gerente de Operaciones", "role": "campeon",
            "email": "marta@ejemplo-demo.test" }),
        ),
        row(
            "contact",
            "demo_ct_diego",
            json!({ "accountId": DEMO_ACCOUNT,
            "name": "Diego Paredes", "title": "Jefe de Sistemas", "role": "influenciador",
            "email": "diego@ejemplo-demo.test" }),
        ),
        row(
            "contact",
            "demo_ct_cfo",
            json!({ "accountId": DEMO_ACCOUNT, "name": "",
            "title": "Gerente Financiero", "role": "decisor", "email": "" }),
        ),
        row(
            "contact",
            "demo_ct_litoral",
            json!({ "accountId": "demo_acct_litoral",
            "name": "Paola Mora", "title": "Gerente General", "role": "decisor" }),
        ),
        row(
            "opportunity",
            DEMO_OPPORTUNITY,
            json!({ "accountId": DEMO_ACCOUNT,
            "name": "Plataforma de pedidos B2B (DEMO)", "type": "nueva",
            "service": "desarrollo", "amount": 84_000, "currency": "USD", "stage": "propuesta",
            "forecastCategory": "commit", "closeDate": day(9), "nextStep": "",
            "nextStepDate": "", "process": "",
            "criteria": "Reducir errores de pedidos e integrarse con el ERP sin atrasos.",
            "risks": "Competidor con piloto gratis; el presupuesto aún no lo ve Finanzas.",
            "roi": roi() }),
        ),
        row(
            "opportunity",
            "demo_opp_litoral",
            json!({ "accountId": "demo_acct_litoral",
            "name": "Renovación anual (DEMO)", "type": "renovacion", "service": "soporte",
            "amount": 36_000, "currency": "USD", "stage": "negociacion",
            "forecastCategory": "commit", "closeDate": day(15),
            "nextStep": "Enviar contrato firmado", "nextStepDate": day(3),
            "criteria": "Continuidad del servicio y soporte en sitio.",
            "process": "Aprueba el gerente general con visto bueno de Compras.", "risks": "" }),
        ),
        row(
            "opportunity",
            "demo_opp_ferretera",
            json!({ "accountId": "demo_acct_ferretera",
            "name": "Pedidos para mostrador (DEMO)", "service": "desarrollo", "amount": 52_000,
            "currency": "USD", "stage": "descubrimiento", "forecastCategory": "best_case",
            "closeDate": day(25), "nextStep": "Demo con el gerente comercial",
            "nextStepDate": day(5) }),
        ),
        row(
            "meeting",
            DEMO_PAST_MEETING,
            json!({ "accountId": DEMO_ACCOUNT,
            "opportunityId": DEMO_OPPORTUNITY, "date": moment(-26),
            "title": "Descubrimiento con Operaciones y Sistemas (DEMO)",
            "attendees": "Marta Salazar, Diego Paredes, Lucía Vera",
            "goal": "Entender el proceso de pedidos y quién decide.", "notes": TRANSCRIPT }),
        ),
        row(
            "meeting",
            DEMO_MEETING,
            json!({ "accountId": DEMO_ACCOUNT,
            "opportunityId": DEMO_OPPORTUNITY, "date": moment(2),
            "title": "Presentación del caso de negocio a Finanzas (DEMO)",
            "attendees": "Marta Salazar, Ing. Robles (Gerente Financiero), Lucía Vera",
            "goal": "Que Finanzas valide el retorno.", "notes": "" }),
        ),
        row(
            "call",
            "demo_call_4",
            json!({ "accountId": DEMO_ACCOUNT, "date": moment(-8),
            "title": "Descubrimiento · Farmacias Andina (DEMO)", "repName": "Lucía",
            "transcript": "[00:00:20] Lucía: ¿Qué cambió desde entonces?", "shareable": true }),
        ),
        row(
            "doc",
            "demo_doc_erp",
            json!({ "title": "Integraciones con ERP (DEMO)",
            "body": "Una integración estándar toma de 3 a 5 semanas.",
            "expertName": "Andrés Cueva (DEMO)", "tags": "integración, ERP, técnico",
            "url": "" }),
        ),
        row(
            "doc",
            "demo_doc_precios",
            json!({
            "title": "Política comercial y descuentos (DEMO)",
            "body": "Descuento máximo sin aprobación: 10 por ciento.",
            "expertName": "Gerencia Comercial (DEMO)", "tags": "precios, descuentos",
            "url": "" }),
        ),
        row(
            "competitor",
            "demo_comp_pedidoya",
            json!({
            "name": "PedidoYa Empresas (DEMO · ficticio)",
            "strengths": "Piloto gratuito de tres meses.",
            "weaknesses": "Sin integración nativa con ERP.",
            "pricing": "Comisión del 1,5 por ciento por pedido tras el piloto.",
            "notes": "Ficha ficticia para la demo.", "url": "" }),
        ),
    ]
}

fn roi() -> Value {
    json!({
        "currency": "USD", "horizonMonths": 24, "investment": 84_000,
        "recurringMonthly": 2_500, "currentMonthlyCost": 14_000,
        "benefits": [
            { "name": "Menos errores en pedidos (reprocesos y devoluciones)", "monthly": 6_200 },
            { "name": "Horas del equipo de ventas liberadas", "monthly": 4_300 },
            { "name": "Pedidos adicionales por reposición automática", "monthly": 3_500 },
        ],
        "rampMonths": 4,
        "scenarios": { "conservador": 0.6, "base": 1, "optimista": 1.25 },
    })
}

/// What the demo has already written: how to prepare the meeting, its deck and the follow-up.
fn written(now: i64) -> Vec<Value> {
    let artifact = |flow: &str, meeting: &str, result: Value| {
        json!({ "id": format!("demo_art_{flow}"), "kind": "artifact", "flow": flow,
            "accountId": DEMO_ACCOUNT, "opportunityId": DEMO_OPPORTUNITY, "meetingId": meeting,
            "ownerId": "demo_rep", "ownerName": REP, "result": result, "createdAt": now,
            "updatedAt": now, "demo": true })
    };
    let item = |kind: &str, text: &str, sources: &[&str], more: Value| {
        let item = json!({ "text": text, "kind": kind, "sources": sources, "quote": "",
            "owner": "", "due": "" });
        join(item, more)
    };
    let none = || Value::Object(Map::new());
    let quote = |words: &str| json!({ "quote": words });
    let past = [DEMO_PAST_MEETING];
    let update = |field: &str, value: String, reason: &str| {
        json!({ "recordId": DEMO_OPPORTUNITY, "field": field, "value": value, "reason": reason,
            "sources": past })
    };
    let deck = serde_json::from_value(roi()).ok().and_then(Model::new);
    let deck = deck.map(|model| {
        model.deck(
            "Farmacias Andina (DEMO · ficticia)",
            "Plataforma de pedidos B2B (DEMO)",
            "Reducir errores de pedidos e integrarse con el ERP sin atrasos.",
            "",
        )
    });
    vec![
        artifact(
            "prep",
            DEMO_MEETING,
            json!({
                "title": "Preparación: presentación del caso de negocio a Finanzas",
                "summary": "Primera reunión con el decisor financiero. El objetivo es que valide el \
                    retorno y diga cómo se aprueba.",
                "sections": [
                    { "heading": "Asistentes", "items": [
                        item("hecho", "Marta Salazar, Gerente de Operaciones: impulsa el proyecto.",
                            &["demo_ct_marta"], none()),
                        item("pendiente", "Ing. Robles, Gerente Financiero: aprueba el presupuesto; \
                            no está identificado como contacto en el CRM.",
                            &["demo_ct_cfo", DEMO_PAST_MEETING], none()),
                    ] },
                    { "heading": "Historial de la cuenta", "items": [
                        item("cita", "Cerca del 7 por ciento de los pedidos llega con errores.", &past,
                            quote("Tenemos cerca de un 7 por ciento de pedidos con errores.")),
                    ] },
                    { "heading": "Preguntas sugeridas", "items": [
                        item("accion", "¿Qué retorno mínimo y en qué plazo exige Finanzas?", &[],
                            none()),
                        item("hipotesis", "¿La temporada de enero sigue siendo la fecha objetivo?",
                            &past, none()),
                    ] },
                ],
            }),
        ),
        artifact(
            "deck",
            DEMO_MEETING,
            json!({
                "title": "Caso de negocio: Plataforma de pedidos B2B",
                "summary": "Presentación de decisión generada desde el modelo de ROI de la \
                    oportunidad.",
                "slides": deck,
            }),
        ),
        artifact(
            "followup",
            DEMO_PAST_MEETING,
            json!({
                "title": "Seguimiento: descubrimiento con Operaciones y Sistemas",
                "summary": "Hay dolor claro (errores de pedidos) y una fecha deseada (enero), pero el \
                    decisor financiero no ha visto la propuesta.",
                "sections": [
                    { "heading": "Acuerdos", "items": [
                        item("cita", "Prueba de integración de dos semanas antes de firmar.", &past,
                            quote("Podemos hacer una prueba de integración de dos semanas antes de \
                                firmar.")),
                    ] },
                    { "heading": "Objeciones", "items": [
                        item("cita", "Riesgo de atraso en la integración con el ERP.", &past,
                            quote("Mi preocupación es la integración con el ERP.")),
                    ] },
                    { "heading": "Tareas", "items": [
                        item("accion", "Pedir a Finanzas un espacio la próxima semana.", &past,
                            json!({ "owner": "Marta Salazar" })),
                    ] },
                ],
                "draft": {
                    "subject": "Resumen de nuestra reunión y próximos pasos",
                    "body": "Hola Marta, hola Diego:\n\nGracias por la conversación. Resumo lo que \
                        acordamos:\n\n- Haremos una prueba de integración con su ERP de dos semanas \
                        antes de firmar.\n- Prepararé el caso de negocio para presentarlo al \
                        ingeniero Robles.\n\nSaludos,\nLucía",
                },
                "crmUpdates": [
                    update("nextStep",
                        "Presentar el caso de negocio al Gerente Financiero (Ing. Robles)".into(),
                        "El presupuesto lo aprueba Finanzas y aún no ha visto la propuesta."),
                    update("nextStepDate", utc_day(now + 2 * DAY),
                        "Fecha de la reunión agendada con Finanzas."),
                    update("process", "Aprueba el Gerente Financiero tras revisar el retorno.".into(),
                        "Lo dijo Operaciones en la reunión."),
                    update("forecastCategory", "best_case".into(),
                        "Sin validación de Finanzas no hay evidencia para mantenerla comprometida."),
                ],
            }),
        ),
    ]
}
