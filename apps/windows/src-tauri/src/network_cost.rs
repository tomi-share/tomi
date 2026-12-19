//! Tells the core whether the connection in use is metered, so that a history transfer can wait
//! for another one (`TomiCore::set_network_metered`, the setting of the Settings tab).
//!
//! Windows knows the cost of the connection (`NetworkInformation`, the "Set as metered connection"
//! switch of the Wi-Fi or Ethernet settings, and the data plan of a mobile connection). The core
//! cannot know it, and does not store it: it assumes "no" at every start, so the answer is given at
//! start and at every change.
//!
//! The watcher is a thread of its own (a WinRT call is made from a multithreaded apartment, never
//! from an async thread) that reads the cost when the system says the network changed and, as a
//! safety net, every [`POLL`] (a change of the "metered" switch does not always raise the event).
//! It only reports a change of the answer. A connection whose cost cannot be read, or that is
//! unknown, counts as "not metered": the setting is off by default and a doubt must not stop the
//! transfer of someone who turned it on forever.

use std::time::Duration;

/// How often the cost is read again when the system raised no event.
const POLL: Duration = Duration::from_secs(60);

/// `NetworkCostType` of the system (`Windows.Networking.Connectivity`): 0 unknown, 1 unrestricted,
/// 2 fixed (a data allowance), 3 variable (pay per use).
const COST_FIXED: i32 = 2;
const COST_VARIABLE: i32 = 3;

/// Whether a connection of this cost is metered: a fixed or variable cost, or one that is roaming
/// or about to go over (or over) its data limit. Unrestricted and unknown are not.
pub fn is_metered(
    cost_type: i32,
    roaming: bool,
    over_limit: bool,
    approaching_limit: bool,
) -> bool {
    matches!(cost_type, COST_FIXED | COST_VARIABLE) || roaming || over_limit || approaching_limit
}

/// How long [`start`] waits for the first answer, so that the core has it before the first sync.
#[cfg_attr(not(windows), allow(dead_code))]
const FIRST_ANSWER_WAIT: Duration = Duration::from_millis(500);

/// Starts the watcher: `on_change` is called with the first answer, then at every change of it,
/// from the watcher thread. It returns once the first answer was given (or after
/// [`FIRST_ANSWER_WAIT`]), so that a transfer resumed by the first sync does not start before the
/// core knows. Best effort: where the system gives no answer, nothing is reported.
#[cfg(windows)]
pub fn start(on_change: impl Fn(bool) + Send + 'static) {
    imp::start(Box::new(on_change));
}

#[cfg(not(windows))]
pub fn start(_on_change: impl Fn(bool) + Send + 'static) {}

#[cfg(windows)]
mod imp {
    use std::sync::mpsc;

    use windows::Networking::Connectivity::{NetworkInformation, NetworkStatusChangedEventHandler};
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    use super::{is_metered, FIRST_ANSWER_WAIT, POLL};

    /// The cost of the connection the system uses for the Internet, `None` when it cannot be read
    /// (no connection, no profile).
    fn read() -> Option<bool> {
        let profile = NetworkInformation::GetInternetConnectionProfile().ok()?;
        let cost = profile.GetConnectionCost().ok()?;
        Some(is_metered(
            cost.NetworkCostType().ok()?.0,
            cost.Roaming().unwrap_or(false),
            cost.OverDataLimit().unwrap_or(false),
            cost.ApproachingDataLimit().unwrap_or(false),
        ))
    }

    pub(super) fn start(on_change: Box<dyn Fn(bool) + Send>) {
        let (first, first_given) = mpsc::channel::<()>();
        let spawned = std::thread::Builder::new()
            .name("tomi-network-cost".into())
            .spawn(move || run(on_change, first));
        if spawned.is_err() {
            eprintln!("tomi: the cost of the connection is not watched");
            return;
        }
        // A slow or silent system only delays the start by this much.
        let _ = first_given.recv_timeout(FIRST_ANSWER_WAIT);
    }

    fn run(on_change: Box<dyn Fn(bool) + Send>, first: mpsc::Sender<()>) {
        // `S_FALSE` / `RPC_E_CHANGED_MODE` only say the thread was already initialised.
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let (wake, woken) = mpsc::channel::<()>();
        // The registration lives as long as the process: the thread never ends.
        let _registration = NetworkInformation::NetworkStatusChanged(
            &NetworkStatusChangedEventHandler::new(move |_| {
                let _ = wake.send(());
                Ok(())
            }),
        );
        let mut last: Option<bool> = None;
        let mut first = Some(first);
        loop {
            // Not read: the previous answer stays (a connection that blinks is not "not metered").
            if let Some(now) = read() {
                if last != Some(now) {
                    last = Some(now);
                    on_change(now);
                }
            }
            // The first reading is done, answered or not: `start` can return.
            if let Some(first) = first.take() {
                let _ = first.send(());
            }
            // An event, or the safety poll; a closed channel (never) ends the thread.
            if matches!(
                woken.recv_timeout(POLL),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ) {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_connection_is_not_metered() {
        // Unknown (0) and unrestricted (1): nothing to protect.
        assert!(!is_metered(0, false, false, false));
        assert!(!is_metered(1, false, false, false));
    }

    #[test]
    fn a_fixed_or_variable_cost_is_metered() {
        assert!(is_metered(2, false, false, false));
        assert!(is_metered(3, false, false, false));
    }

    #[test]
    fn roaming_and_data_limits_count_even_on_an_unrestricted_cost() {
        assert!(is_metered(1, true, false, false));
        assert!(is_metered(1, false, true, false));
        assert!(is_metered(1, false, false, true));
        assert!(is_metered(0, false, false, true));
    }
}
