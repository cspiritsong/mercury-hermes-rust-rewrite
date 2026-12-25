//! A channel reader sees only replies. The plugin warning of a turn travels with its receipt and
//! leads the reply.

use super::Message;
use crate::authority::Receipt;
use mercury_engine::Session;
use serde_json::{Value, json};
use std::collections::HashMap;

const KEY: &str = "plugin_warning";

/// The warning that the reply of this turn carries, from the engine that ran the turn: in a group
/// chat, the member's engine. Only a completed turn with reply text sends a reply. After a silent,
/// blank, failed or stopped turn, the engine keeps the warning for the next one.
pub(crate) fn take(
    admission: &Receipt, engine: &mut Session, members: &mut HashMap<String, Session>, status: &str, text: &str,
) -> Option<String> {
    let ran = match &admission.group {
        Some(member) => members.get_mut(&member.name)?,
        None => engine,
    };
    ran.take_plugin_warning(status == "complete" && !text.trim().is_empty())
}

/// Keep the warning on the result of a channel turn. Other clients already got the warning event.
pub(crate) fn keep(payload: &mut Value, channel: bool, warning: Option<String>) {
    if channel && let Some(warning) = warning {
        payload[KEY] = json!(warning);
    }
}

/// Added after the reply is parsed, so a plugin title can never become a `MEDIA:` line.
pub(super) fn lead(message: &mut Message, result: &Value) {
    let Some(warning) = result[KEY].as_str() else { return };
    message.text = if message.text.is_empty() {
        warning.to_owned()
    } else {
        format!("{warning}\n\n{}", message.text)
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_channel_receipt_keeps_the_warning() {
        let mut payload = json!({"text": "answer"});
        keep(&mut payload, false, Some("off".into()));
        assert_eq!(payload, json!({"text": "answer"}), "another client has the warning event");
        keep(&mut payload, true, None);
        assert_eq!(payload, json!({"text": "answer"}));
        keep(&mut payload, true, Some("off".into()));
        assert_eq!(payload, json!({"text": "answer", "plugin_warning": "off"}));
    }
}
