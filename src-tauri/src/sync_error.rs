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

    /// An answer that isn't a success: "<what> failed (status): <what the
    /// server said>", sorted by status — 401 and 403 turn the login down, 429
    /// asks to slow down. Google Drive also slows clients down with a 403
    /// that names a rate limit, which counts as slowing down too.
    pub fn from_reply(what: &str, reply: &crate::net::Reply) -> Self {
        let said = String::from_utf8_lossy(&reply.body);
        let kind = match reply.status {
            // Dropbox answers a full account with 409, Drive with 403.
            409 | 403 if said.contains("insufficient_space") || said.contains("storageQuotaExceeded") => Kind::NoSpace,
            429 => Kind::RateLimited,
            403 if said.contains("ateLimitExceeded") => Kind::RateLimited,
            401 | 403 => Kind::Rejected,
            _ => Kind::Http,
        };
        SyncError::new(kind, format!("{what} failed ({}): {said}", reply.status))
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

    fn reply(status: u16) -> crate::net::Reply {
        crate::net::Reply::for_test(status, b"nope")
    }

    #[test]
    fn a_full_cloud_is_told_apart() {
        let dropbox = crate::net::Reply::for_test(409, br#"{"error_summary":"path/insufficient_space/.."}"#);
        let drive = crate::net::Reply::for_test(403, br#"{"error":{"errors":[{"reason":"storageQuotaExceeded"}]}}"#);
        assert_eq!(SyncError::from_reply("Dropbox upload", &dropbox).kind, Kind::NoSpace);
        assert_eq!(SyncError::from_reply("Google Drive upload", &drive).kind, Kind::NoSpace);
    }

    #[test]
    fn drive_rate_limits_are_not_a_rejected_login() {
        let throttled = crate::net::Reply::for_test(403, br#"{"error":{"errors":[{"reason":"userRateLimitExceeded"}]}}"#);
        assert_eq!(SyncError::from_reply("Google Drive list", &throttled).kind, Kind::RateLimited);
        assert_eq!(SyncError::from("kosync: no answer".to_string()).kind, Kind::Other);
    }

    #[test]
    fn answers_are_sorted_by_status() {
        assert_eq!(SyncError::from_reply("Dropbox download", &reply(401)).kind, Kind::Rejected);
        assert_eq!(SyncError::from_reply("Dropbox download", &reply(403)).kind, Kind::Rejected);
        assert_eq!(SyncError::from_reply("Dropbox download", &reply(429)).kind, Kind::RateLimited);
        let e = SyncError::from_reply("Dropbox download", &reply(500));
        assert_eq!(e.kind, Kind::Http);
        assert_eq!(e.to_string(), "Dropbox download failed (500): nope");
        assert_eq!(String::from(e), "Dropbox download failed (500): nope");
    }
}
