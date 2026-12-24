//! A channel reader sees only replies. The plugin warning of a turn travels with its receipt and
//! leads the reply.

use super::Message;
use serde_json::{Value, json};

const KEY: &str = "plugin_warning";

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
