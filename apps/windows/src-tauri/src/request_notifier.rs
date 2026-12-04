//! When a request is news: the decision behind the generic "New request" toast, with no window and no
//! toast in it.
//!
//! The Windows copy of the Android `RequestNotifier` (`apps/android/.../notify/RequestNotifier.kt`, and its
//! `RequestNotifierTest`) and of the Apple `RequestNotifierState`: it follows what the core already holds, so
//! the same list is fed by the sync that a wake-up of the doorbell triggers.
//!
//! * the first look is the history: it never announces (a sync that ran before would otherwise announce what
//!   was already there);
//! * a request that waits for an answer and was not in the last look is news; one that was already known is
//!   not, whatever state it became (a re-read of the same list announces nothing);
//! * the relay turning contacts on (or the first session that told so) lists what was already held: a new
//!   baseline, not news;
//! * several requests at once are one announcement, and nothing waits any more: the toast is taken down.
//!
//! Where it is shown (not while the person looks, not in the demo, not without a space, not when the person
//! turned notifications off) is the host's: `events.rs`.

use std::collections::HashSet;

use crate::contacts::{ContactRequest, RequestStatus};

/// What to do after a look at the requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Notice {
    /// Nothing waits for an answer any more (answered here or on another device, expired, the contact
    /// removed): the toast goes.
    pub take_down: bool,
    /// A request that waits for an answer is new: the toast is shown (one fixed toast, replaced, never
    /// stacked).
    pub announce: bool,
}

/// The requests as the last look saw them.
#[derive(Debug, Default)]
pub struct RequestNotifierState {
    /// The offer ids of the last look; `None` until the first one (the history).
    known: Option<HashSet<String>>,
    was_available: bool,
}

impl RequestNotifierState {
    /// Reads a look at the requests (`available`: the relay offers contacts and this PC can use them; the list
    /// is empty when it is not).
    pub fn observe(&mut self, available: bool, requests: &[ContactRequest]) -> Notice {
        let previous = self
            .known
            .replace(requests.iter().map(|r| r.offer_id.clone()).collect());
        let turned_on = !self.was_available && available;
        self.was_available = available;
        let pending = || {
            requests
                .iter()
                .filter(|r| r.status == RequestStatus::Pending)
        };
        let take_down = pending().next().is_none();
        // The first look is the history: it must not announce.
        let Some(previous) = previous else {
            return Notice {
                take_down,
                announce: false,
            };
        };
        let fresh = pending().any(|r| !previous.contains(&r.offer_id));
        Notice {
            take_down,
            announce: fresh && !turned_on,
        }
    }

    /// Back to the history: the next look announces nothing (this PC left its space).
    pub fn forget(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: &str, status: RequestStatus) -> ContactRequest {
        ContactRequest {
            offer_id: id.into(),
            from: None,
            status,
            received_at: 0,
            expires_at: 0,
            handled_elsewhere: false,
            reason: None,
            item_id: None,
            preview: None,
        }
    }

    fn pending(id: &str) -> ContactRequest {
        request(id, RequestStatus::Pending)
    }

    const NOTHING: Notice = Notice {
        take_down: false,
        announce: false,
    };

    #[test]
    fn the_first_look_is_history_and_announces_nothing() {
        let mut s = RequestNotifierState::default();
        assert_eq!(s.observe(true, &[pending("a")]), NOTHING);
        // Nothing at all: the history is empty, and taken down for good measure.
        let mut s = RequestNotifierState::default();
        assert_eq!(
            s.observe(true, &[]),
            Notice {
                take_down: true,
                announce: false
            }
        );
    }

    #[test]
    fn a_new_pending_request_is_announced_once() {
        let mut s = RequestNotifierState::default();
        s.observe(true, &[]);
        let n = s.observe(true, &[pending("a")]);
        assert_eq!(
            n,
            Notice {
                take_down: false,
                announce: true
            }
        );
        // A re-read of the same list announces nothing more.
        assert_eq!(s.observe(true, &[pending("a")]), NOTHING);
    }

    #[test]
    fn a_request_that_is_not_pending_is_not_news() {
        let mut s = RequestNotifierState::default();
        s.observe(true, &[]);
        for status in [
            RequestStatus::Accepting,
            RequestStatus::Accepted,
            RequestStatus::Refused,
            RequestStatus::Rejected,
            RequestStatus::Expired,
        ] {
            let mut s2 = RequestNotifierState::default();
            s2.observe(true, &[]);
            assert!(
                !s2.observe(true, &[request("x", status)]).announce,
                "{status:?}"
            );
        }
        assert!(!s.observe(true, &[]).announce);
    }

    #[test]
    fn two_new_requests_at_once_are_one_announcement() {
        let mut s = RequestNotifierState::default();
        s.observe(true, &[]);
        let n = s.observe(true, &[pending("a"), pending("b")]);
        assert!(n.announce && !n.take_down);
    }

    #[test]
    fn a_known_request_that_becomes_pending_again_is_not_news() {
        // A request whose import failed on the network is pending again: nothing to announce, the person
        // answered it a moment ago.
        let mut s = RequestNotifierState::default();
        s.observe(true, &[pending("a")]);
        s.observe(true, &[request("a", RequestStatus::Accepting)]);
        assert!(!s.observe(true, &[pending("a")]).announce);
    }

    #[test]
    fn the_toast_is_taken_down_when_nothing_is_pending_any_more() {
        let mut s = RequestNotifierState::default();
        s.observe(true, &[]);
        s.observe(true, &[pending("a")]);
        let n = s.observe(true, &[request("a", RequestStatus::Accepted)]);
        assert_eq!(
            n,
            Notice {
                take_down: true,
                announce: false
            }
        );
        let n = s.observe(true, &[]);
        assert!(n.take_down);
    }

    #[test]
    fn the_toast_stays_while_another_request_is_still_pending() {
        let mut s = RequestNotifierState::default();
        s.observe(true, &[]);
        s.observe(true, &[pending("a"), pending("b")]);
        let n = s.observe(true, &[request("a", RequestStatus::Refused), pending("b")]);
        assert_eq!(n, NOTHING);
    }

    #[test]
    fn the_feature_turning_on_lists_what_was_held_and_announces_nothing() {
        let mut s = RequestNotifierState::default();
        // Not available yet: nothing to read.
        assert!(s.observe(false, &[]).take_down);
        // The first session that told: what was held comes in at once.
        let n = s.observe(true, &[pending("held")]);
        assert!(!n.announce, "a new baseline, not news");
        // And from then on a new one is news.
        assert!(s.observe(true, &[pending("held"), pending("new")]).announce);
    }

    #[test]
    fn a_pc_that_left_its_space_starts_from_the_history_again() {
        let mut s = RequestNotifierState::default();
        s.observe(true, &[]);
        s.forget();
        assert!(!s.observe(true, &[pending("a")]).announce);
    }
}
