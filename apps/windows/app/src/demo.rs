//! `--demo`: invented conversations and no server, to look at the interface on its own.

use serde_json::{Value, json};
use slack_core::model::{ClientAction, Role, ServerEvent, SessionUser};
use slack_core::store::Store;

const ME: &str = "00000000-0000-4000-8000-000000000000";
const MESSAGES: i64 = 1000;

const TEXTS: [&str; 9] = [
    "Listo, ya está subido. Mañana lo reviso con más calma ñandú, pingüino, ¿sí?",
    "**Resumen de hoy**\n- Cerrado el diseño\n- Falta revisar el `login`\n- Mañana a las 10:00 reunión",
    "¿Alguien puede mirar https://example.test/informe/2026 cuando tenga un momento?",
    "Perfecto 👍🎉 gracias 👨‍👩‍👧‍👦 🇪🇨 ❤️ 🙌🏽",
    "```\nconst total = items.reduce((a, b) => a + b.price, 0);\nconsole.log(total);\n```",
    "He revisado el documento entero y creo que hay un par de cosas que cambiar antes de \
     enviarlo al cliente: el presupuesto de la segunda página no cuadra con el anexo, faltan \
     las fechas de entrega y la introducción repite dos veces la misma idea.",
    "Primera línea\nSegunda línea\nTercera, con acentos: áéíóú ÁÉÍÓÚ üÜ ñÑ ¿¡",
    "> Lo que dijo el cliente\n\nDe acuerdo con *casi* todo.",
    "ok",
];

fn event(value: Value) -> ServerEvent {
    serde_json::from_value(value).expect("the demo speaks the protocol")
}

pub fn store() -> Store {
    let mut store = Store::new(SessionUser {
        user_id: ME.into(),
        email: "persona0@example.test".into(),
        role: Role::Admin,
    });
    let id = |i: i64| format!("00000000-0000-4000-8000-{i:012}");
    let users: Vec<_> = (0..25)
        .map(|i| {
            json!({ "userId": id(i), "email": format!("persona{i}@example.test"),
                "displayName": format!("Persona {i}"), "updatedAt": 0 })
        })
        .collect();
    let online: Vec<_> = (1..8).map(id).collect();
    let now = crate::chat::now_ms();
    let channels: Vec<_> = (0..40)
        .map(|i| {
            let dm = i >= 24;
            let channel_id = match (i, dm) {
                (0, _) => "ch_general".to_owned(),
                (_, true) => format!("dm_{ME}_{}", id(i - 23)),
                _ => format!("ch_{i}"),
            };
            json!({ "channelId": channel_id,
                "name": if i == 0 { "general".into() } else { format!("Proyecto {i}") },
                "type": if dm { "dm" } else if i % 3 == 1 { "private" } else { "public" },
                "topic": "Todo lo del proyecto", "lastMessageAt": now - i * 3_600_000 })
        })
        .collect();
    store.apply(
        event(json!({ "type": "user.list", "users": users, "online": online })),
        false,
    );
    store.apply(
        event(json!({ "type": "channel.list", "channels": channels,
            "unread": { "ch_3": 4, "ch_8": 120, (format!("dm_{ME}_{}", id(2))): 2 } })),
        false,
    );
    store.open("ch_general");
    let _: Option<ClientAction> = store.load_newest();
    let items: Vec<_> = (0..MESSAGES)
        .map(|n| {
            let at = now - (MESSAGES - n) * 420_000;
            let mut message = json!({ "messageId": format!("m{n}"), "channelId": "ch_general",
                "sk": format!("{at}#{n:026}"), "userId": id((n / 2) % 25), "userEmail": "",
                "text": TEXTS[n as usize % TEXTS.len()], "attachments": [], "createdAt": at });
            if n % 7 == 0 {
                message["reactions"] = json!({ "👍": [id(1), id(2)], "🎉": [id(3)] });
            }
            message
        })
        .collect();
    store.apply(
        event(
            json!({ "type": "history.page", "channelId": "ch_general", "items": items,
            "nextCursor": null }),
        ),
        false,
    );
    store
}
