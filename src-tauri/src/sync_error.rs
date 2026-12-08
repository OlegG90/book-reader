//! Why a sync step failed, so each kind gets its own handling: a cloud
//! without a login is skipped instead of failing, a rejected login drops the
//! kept access token, the rest is reported and retried. The message is what
//! the settings and the logs show; the kind is for the code.

use std::fmt;

/// The kind of a sync failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// No login is kept: nothing to sync with, not a failure.
    NotConnected,
    /// The request never got an answer (no network, a timeout, a refused connection).
    Offline,
    /// The server turned the login down (an expired or revoked token).
    Rejected,
    /// The server asks to slow down. Shown like any failure for now; it is
    /// kept apart for a back-off in the sync engine (#101).
    RateLimited,
    /// Any other answer that isn't a success.
    Http,
    /// The answer came, but it isn't what the app wrote (a foreign or broken file).
    Data,
    /// The cloud is full: the book waits until space frees.
    NoSpace,
    /// A failure from code that doesn't sort its failures (KOSync, the
    /// configuration, the local store).
    Other,
}

/// A sync failure: its kind and the sentence shown for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncError {
    pub kind: Kind,
    pub message: String,
    /// How long a store that asks to slow down wants us to wait, when it says.
    pub retry_after: Option<std::time::Duration>,
}

impl SyncError {
    /// A failure of `kind` saying `message`.
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        SyncError { kind, message: message.into(), retry_after: None }
    }

    /// A request that got no answer; `message` (from net) says why.
    pub fn offline(message: String) -> Self {
        SyncError::new(Kind::Offline, message)
    }

    /// A file that isn't what the app wrote.
    pub fn data(message: impl Into<String>) -> Self {
        SyncError::new(Kind::Data, message)
    }
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// Commands report failures as sentences.
impl From<SyncError> for String {
    fn from(e: SyncError) -> String {
        e.message
    }
}

/// A sentence from code that doesn't sort its failures (KOSync, the
/// configuration, the local store).
impl From<String> for SyncError {
    fn from(message: String) -> Self {
        SyncError::new(Kind::Other, message)
    }
}

/// The same, for a fixed sentence.
impl From<&str> for SyncError {
    fn from(message: &str) -> Self {
        SyncError::new(Kind::Other, message)
    }
}

/// A SyncKit failure in the sync code's kinds.
impl From<synckit::StoreError> for SyncError {
    fn from(e: synckit::StoreError) -> Self {
        let kind = match e.kind {
            synckit::Kind::NotConnected => Kind::NotConnected,
            synckit::Kind::Offline | synckit::Kind::Busy => Kind::Offline,
            synckit::Kind::SignIn => Kind::Rejected,
            synckit::Kind::RateLimited { .. } => Kind::RateLimited,
            synckit::Kind::Full => Kind::NoSpace,
            synckit::Kind::Data => Kind::Data,
            // The login was accepted but may not do this here: retried like any
            // server error, and the login and its token stay.
            synckit::Kind::Forbidden => Kind::Http,
            _ => Kind::Http,
        };
        let retry_after = match e.kind {
            synckit::Kind::RateLimited { after } => after,
            _ => None,
        };
        SyncError { retry_after, ..SyncError::new(kind, e.message) }
    }
}

/// A kind of failure in SyncKit's terms, which set the engine's retry: a
/// turned-down login waits for the reader, a full cloud waits without giving up.
impl From<Kind> for synckit::Kind {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::NotConnected => synckit::Kind::NotConnected,
            Kind::Offline => synckit::Kind::Offline,
            Kind::Rejected => synckit::Kind::SignIn,
            Kind::RateLimited => synckit::Kind::RateLimited { after: None },
            Kind::NoSpace => synckit::Kind::Full,
            Kind::Data => synckit::Kind::Data,
            Kind::Http | Kind::Other => synckit::Kind::Http { status: 0 },
        }
    }
}

/// A sync failure in SyncKit's terms; a rate limit keeps the wait it asked for.
impl From<SyncError> for synckit::StoreError {
    fn from(e: SyncError) -> Self {
        let kind = match e.kind {
            Kind::RateLimited => synckit::Kind::RateLimited { after: e.retry_after },
            kind => kind.into(),
        };
        synckit::StoreError::new(kind, e.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_alone_is_another_failure() {
        let e = SyncError::from("kosync: no answer".to_string());
        assert_eq!(e.kind, Kind::Other);
        assert_eq!(String::from(e), "kosync: no answer");
    }
}
