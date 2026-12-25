//! A channel reader sees only replies. The plugin warning of a turn travels with its receipt and
//! leads the reply.

use super::Message;
use serde_json::{Value, json};

const KEY: &str = "plugin_warning";

/// Whether this turn sends a reply that can carry the warning. After a silent, blank, failed or
/// stopped turn, the engine that ran it keeps the warning for the next one.
pub(crate) fn goes_out(status: &str, text: &str) -> bool {
    status == "complete" && !text.trim().is_empty()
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
    fn only_a_completed_turn_with_reply_text_goes_out() {
        assert!(goes_out("complete", "answer"));
        assert!(goes_out("complete", "MEDIA:report.txt"));
        for (status, text) in [("complete", ""), ("complete", " \n "), ("error", "half an answer"), ("interrupted", "half an answer")] {
            assert!(!goes_out(status, text), "{status}: {text:?}");
        }
    }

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
