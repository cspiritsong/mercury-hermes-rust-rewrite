//! The chat warning for a plugin the host refused because another Python built its packages. The
//! plugin's tools and checks are off, so an attended chat is told once in each session.

use std::collections::BTreeSet;

pub(crate) struct RefusedPlugin {
    pub(crate) id: String,
    pub(crate) title: String,
}

/// What one session has told its user.
#[derive(Default)]
pub(crate) struct RefusalNotices {
    told: BTreeSet<String>,
    pending: Vec<String>,
    warning: Option<String>,
}

impl RefusalNotices {
    /// Warn about plugins this session has not been told about. `unread` marks a turn nobody is
    /// chatting in (child, scheduled, unattended or hosted): it says nothing. `send` returns whether
    /// the chat took the warning.
    pub(crate) fn warn(&mut self, refused: &[RefusedPlugin], unread: [bool; 4], send: impl FnOnce(&str) -> bool) {
        let unread = unread.contains(&true);
        let new: Vec<&RefusedPlugin> = refused.iter()
            .filter(|plugin| !unread && !self.told.contains(&plugin.id))
            .collect();
        self.pending = new.iter().map(|plugin| plugin.id.clone()).collect();
        self.warning = warning(&new);
        if let Some(text) = &self.warning
            && !send(text)
        {
            self.pending.clear();
        }
    }

    /// Only a completed turn counts: a reply that failed or was stopped may not have arrived.
    pub(crate) fn settle(&mut self, completed: bool) {
        let pending = std::mem::take(&mut self.pending);
        if completed {
            self.told.extend(pending);
        }
    }

    /// The warning of the last turn, taken once.
    pub(crate) fn take(&mut self) -> Option<String> {
        self.warning.take()
    }
}

fn warning(plugins: &[&RefusedPlugin]) -> Option<String> {
    let names: Vec<String> = plugins.iter()
        .map(|plugin| format!("\"{}\"", if plugin.title.is_empty() { &plugin.id } else { &plugin.title }))
        .collect();
    let names = names.join(", ");
    match plugins.len() {
        0 => None,
        1 => Some(format!(
            "The plugin {names} is off: its Python packages were built for another Python. Its tools and \
             its checks are off, and Mercury's own tools run without those checks. To install it again, \
             remove it on the Plugins page, then install it again."
        )),
        _ => Some(format!(
            "These plugins are off: {names}. Their Python packages were built for another Python. Their \
             tools and their checks are off, and Mercury's own tools run without those checks. To install \
             each one again, remove it on the Plugins page, then install it again."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAT: [bool; 4] = [false; 4];

    fn refused(id: &str, title: &str) -> RefusedPlugin {
        RefusedPlugin { id: id.into(), title: title.into() }
    }

    fn told(notices: &mut RefusalNotices, plugins: &[RefusedPlugin], unread: [bool; 4]) -> Option<String> {
        let mut sent = None;
        notices.warn(plugins, unread, |text| {
            sent = Some(text.to_owned());
            true
        });
        sent
    }

    #[test]
    fn a_session_is_told_again_until_a_turn_completes() {
        let mut notices = RefusalNotices::default();
        let plugins = [refused("old", "Old")];
        let first = told(&mut notices, &plugins, CHAT);
        assert!(first.is_some());
        assert_eq!(notices.take(), first);
        assert_eq!(notices.take(), None, "a warning is taken once");
        notices.settle(false);
        assert_eq!(told(&mut notices, &plugins, CHAT), first, "the turn failed or was stopped");
        notices.settle(true);
        assert_eq!(told(&mut notices, &plugins, CHAT), None);
        assert_eq!(notices.take(), None);
    }

    #[test]
    fn a_later_refusal_names_only_the_new_plugins() {
        let mut notices = RefusalNotices::default();
        told(&mut notices, &[refused("old", "Old")], CHAT);
        notices.settle(true);
        let both = [refused("old", "Old"), refused("other", "")];
        let next = told(&mut notices, &both, CHAT).unwrap();
        assert!(next.starts_with("The plugin \"other\" is off"), "{next}");
        let two = told(&mut RefusalNotices::default(), &both, CHAT).unwrap();
        assert!(two.starts_with("These plugins are off: \"Old\", \"other\"."), "{two}");
    }

    #[test]
    fn a_turn_nobody_reads_says_nothing_and_counts_for_nothing() {
        let plugins = [refused("old", "Old")];
        for flag in 0..4 {
            let mut unread = CHAT;
            unread[flag] = true;
            let mut notices = RefusalNotices::default();
            assert_eq!(told(&mut notices, &plugins, unread), None, "{unread:?}");
            notices.settle(true);
            assert!(told(&mut notices, &plugins, CHAT).is_some());
        }
    }

    #[test]
    fn a_warning_that_cannot_be_sent_is_not_counted_as_told() {
        let mut notices = RefusalNotices::default();
        notices.warn(&[refused("old", "Old")], CHAT, |_| false);
        notices.settle(true);
        assert!(told(&mut notices, &[refused("old", "Old")], CHAT).is_some());
    }
}
