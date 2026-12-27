//! Why the server is stopping, recorded where the request arrives and logged
//! once when shutdown begins.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::platform::ServerQuitSignal;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShutdownReason {
    Signal(ServerQuitSignal),
    ApiStop { caller: Option<String> },
    HostShutdown,
    Unknown,
}

impl std::fmt::Display for ShutdownReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Signal(signal) => write!(f, "{signal}"),
            Self::ApiStop {
                caller: Some(caller),
            } => write!(f, "server.stop request from {caller}"),
            Self::ApiStop { caller: None } => f.write_str("server.stop request"),
            Self::HostShutdown => f.write_str("host shutdown"),
            Self::Unknown => f.write_str("unknown"),
        }
    }
}

/// The server's stop flag plus the reason recorded by the first stop request.
#[derive(Clone, Default)]
pub(crate) struct ServerStop {
    flag: Arc<AtomicBool>,
    reason: Arc<Mutex<Option<ShutdownReason>>>,
    #[cfg(herdr_pty_supervisor)]
    reserved: Arc<AtomicBool>,
}

impl ServerStop {
    pub(crate) fn flag(&self) -> &Arc<AtomicBool> {
        &self.flag
    }

    pub(crate) fn is_requested(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }

    #[cfg(herdr_pty_supervisor)]
    pub(crate) fn reserve(&self) -> std::io::Result<()> {
        let _guard = self.reason.lock().map_err(|_| std::io::ErrorKind::Other)?;
        if self.is_requested() || self.reserved.swap(true, Ordering::AcqRel) {
            return Err(std::io::Error::other(
                "session stopping or already reserved",
            ));
        }
        Ok(())
    }

    #[cfg(herdr_pty_supervisor)]
    pub(crate) fn cancel_reservation(&self) {
        self.reserved.store(false, Ordering::Release);
    }

    pub(crate) fn request(&self, reason: ShutdownReason) -> bool {
        if let Ok(mut recorded) = self.reason.lock() {
            #[cfg(herdr_pty_supervisor)]
            if self.reserved.load(Ordering::Acquire)
                && matches!(reason, ShutdownReason::ApiStop { .. })
            {
                return false;
            }
            recorded.get_or_insert(reason);
            self.flag.store(true, Ordering::Release);
            return true;
        }
        self.flag.store(true, Ordering::Release);
        true
    }

    pub(crate) fn take_reason(&self) -> Option<ShutdownReason> {
        self.reason.lock().ok()?.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(herdr_pty_supervisor)]
    #[test]
    fn deferred_handoff_reservation_excludes_stop_and_other_coordinators() {
        let stop = ServerStop::default();
        stop.reserve().unwrap();
        let other = stop.clone();
        std::thread::spawn(move || {
            assert!(other.reserve().is_err());
            assert!(!other.request(ShutdownReason::ApiStop { caller: None }));
        })
        .join()
        .unwrap();
        assert!(!stop.is_requested());
        stop.cancel_reservation();
        assert!(stop.request(ShutdownReason::ApiStop { caller: None }));
        assert!(stop.reserve().is_err());
    }

    #[test]
    fn first_stop_reason_wins() {
        let stop = ServerStop::default();
        assert!(!stop.is_requested());

        stop.request(ShutdownReason::HostShutdown);
        stop.request(ShutdownReason::ApiStop { caller: None });

        assert!(stop.is_requested());
        assert_eq!(stop.take_reason(), Some(ShutdownReason::HostShutdown));
        assert_eq!(stop.take_reason(), None);
    }

    #[test]
    fn api_stop_reason_names_the_caller() {
        let reason = ShutdownReason::ApiStop {
            caller: Some("pid 42 (herdr), parent pid 7 (zsh)".into()),
        };
        assert_eq!(
            reason.to_string(),
            "server.stop request from pid 42 (herdr), parent pid 7 (zsh)"
        );
    }
}
