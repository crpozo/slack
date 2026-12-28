//! The AI of a conversation, which always says the same.

use serde_json::json;

use super::apps::{App, Call, Reply};

pub struct Assistant;

impl App for Assistant {
    fn answer(&mut self, call: &Call) -> Option<Reply> {
        let ("POST", ["channels", _, "ask"]) = (call.method, call.path) else {
            return None;
        };
        if call.body["question"].as_str() == Some("falla") {
            return Some(Reply::refused(
                503,
                "La IA no responde ahora. Prueba en un momento.",
            ));
        }
        Some(Reply::ok(json!({
            "answer": "Quedan **dos cosas**:\n\n1. Íñigo tiene el presupuesto de la segunda página.\n2. María José falta de confirmar la reunión del *lunes*.",
            "read": 48,
        })))
    }
}
