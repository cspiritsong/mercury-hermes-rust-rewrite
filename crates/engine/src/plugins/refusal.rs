//! The chat warning for a plugin the host refused because another Python built its packages. The
//! plugin's tools and checks are off, so an attended chat is told once in each session.

use crate::{Event, Session, TurnControls};
use async_channel::Sender;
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
    /// Warn about plugins this session has not been told about. Nobody is chatting in a child,
    /// scheduled, unattended or hosted turn, so those say nothing.
    pub(crate) fn warn(
        &mut self,
        refused: &[RefusedPlugin],
        (child, scheduled): (bool, bool),
        controls: &TurnControls,
        events: &Sender<Event>,
    ) {
        let unread = child || scheduled || controls.unattended || controls.hosted_lease_expires_at_ms.is_some();
        let new: Vec<&RefusedPlugin> = refused.iter()
            .filter(|plugin| !unread && !self.told.contains(&plugin.id))
            .collect();
        self.pending = new.iter().map(|plugin| plugin.id.clone()).collect();
        self.warning = warning(&new);
        if let Some(text) = &self.warning
            && events.try_send(Event::Warning(text.clone())).is_err()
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

impl Session {
    /// The plugin warning of the last turn, for a chat surface that receives only replies.
    pub fn take_plugin_warning(&mut self) -> Option<String> {
        self.refusal_notices.warning.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(id: &str, title: &str) -> RefusedPlugin {
        RefusedPlugin { id: id.into(), title: title.into() }
    }

    fn told(notices: &mut RefusalNotices, plugins: &[RefusedPlugin], who: (bool, bool), controls: &TurnControls) -> Vec<String> {
        let (events, received) = async_channel::unbounded();
        notices.warn(plugins, who, controls, &events);
        std::iter::from_fn(|| received.try_recv().ok())
            .map(|event| match event { Event::Warning(text) => text, _ => panic!("only warnings") })
            .collect()
    }

    #[test]
    fn a_session_is_told_again_until_a_turn_completes() {
        let mut notices = RefusalNotices::default();
        let plugins = [refused("old", "Old")];
        let chat = TurnControls::default();
        let first = told(&mut notices, &plugins, (false, false), &chat);
        assert_eq!(first.len(), 1);
        notices.settle(false);
        assert_eq!(told(&mut notices, &plugins, (false, false), &chat), first, "the turn failed or was stopped");
        notices.settle(true);
        assert!(told(&mut notices, &plugins, (false, false), &chat).is_empty());
    }

    #[test]
    fn a_later_refusal_names_only_the_new_plugins() {
        let mut notices = RefusalNotices::default();
        let chat = TurnControls::default();
        told(&mut notices, &[refused("old", "Old")], (false, false), &chat);
        notices.settle(true);
        let both = [refused("old", "Old"), refused("other", "")];
        let next = told(&mut notices, &both, (false, false), &chat);
        assert_eq!(next.len(), 1);
        assert!(next[0].starts_with("The plugin \"other\" is off"), "{next:?}");
        let two = told(&mut RefusalNotices::default(), &both, (false, false), &chat);
        assert!(two[0].starts_with("These plugins are off: \"Old\", \"other\"."), "{two:?}");
    }

    #[test]
    fn a_turn_nobody_reads_says_nothing_and_counts_for_nothing() {
        let plugins = [refused("old", "Old")];
        let chat = TurnControls::default();
        let unattended = TurnControls { unattended: true, ..Default::default() };
        let hosted = TurnControls { hosted_lease_expires_at_ms: Some(1), ..Default::default() };
        for (who, controls) in [((true, false), &chat), ((false, true), &chat), ((false, false), &unattended), ((false, false), &hosted)] {
            let mut notices = RefusalNotices::default();
            assert!(told(&mut notices, &plugins, who, controls).is_empty(), "{who:?}");
            notices.settle(true);
            assert_eq!(told(&mut notices, &plugins, (false, false), &chat).len(), 1);
        }
    }

    #[test]
    fn a_warning_that_cannot_be_sent_is_not_counted_as_told() {
        let mut notices = RefusalNotices::default();
        let (events, received) = async_channel::unbounded();
        received.close();
        notices.warn(&[refused("old", "Old")], (false, false), &TurnControls::default(), &events);
        notices.settle(true);
        assert_eq!(told(&mut notices, &[refused("old", "Old")], (false, false), &TurnControls::default()).len(), 1);
    }
}
