//! Storage for credentials that must not sit in the SQLite file in clear text.
//!
//! Values go to the OS credential store (Keychain, Windows Credential Manager,
//! Secret Service). When no store is reachable — headless Linux, a locked-down
//! session — callers fall back to the settings table so the app keeps working.

/// Settings keys whose values are credentials or key material.
const SECRET_KEYS: &[&str] = &[
    "gdrive_client_secret",
    "gdrive_refresh_token",
    "s3_config",
    "sync_encrypted_key",
];

pub fn is_secret(key: &str) -> bool {
    SECRET_KEYS.contains(&key)
}

pub fn secret_keys() -> &'static [&'static str] {
    SECRET_KEYS
}

#[cfg_attr(test, allow(dead_code))]
pub enum Lookup {
    Found(String),
    Missing,
    /// No usable credential store; the caller should use its fallback.
    Unavailable,
}

#[cfg(not(test))]
mod store {
    use super::Lookup;
    use keyring::{Entry, Error};

    const SERVICE: &str = "com.ezprofile.app";

    fn entry(key: &str) -> Option<Entry> {
        // Escape hatch for sessions where the store misbehaves, and for tests
        // that must not touch the real keyring.
        if std::env::var_os("EZPROFILE_NO_KEYRING").is_some() {
            return None;
        }
        Entry::new(SERVICE, key).ok()
    }

    pub fn get(key: &str) -> Lookup {
        let Some(entry) = entry(key) else { return Lookup::Unavailable };
        match entry.get_password() {
            Ok(v) => Lookup::Found(v),
            Err(Error::NoEntry) => Lookup::Missing,
            Err(e) => {
                eprintln!("[Secrets] credential store unavailable for {key}: {e}");
                Lookup::Unavailable
            }
        }
    }

    pub fn set(key: &str, value: &str) -> bool {
        let Some(entry) = entry(key) else { return false };
        match entry.set_password(value) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("[Secrets] could not store {key} in the credential store: {e}");
                false
            }
        }
    }

    pub fn delete(key: &str) {
        if let Some(entry) = entry(key) {
            let _ = entry.delete_credential();
        }
    }
}

/// Unit tests never talk to the developer's real keyring; they exercise the
/// settings-table fallback instead.
#[cfg(test)]
mod store {
    use super::Lookup;
    pub fn get(_key: &str) -> Lookup { Lookup::Unavailable }
    pub fn set(_key: &str, _value: &str) -> bool { false }
    pub fn delete(_key: &str) {}
}

pub use store::{delete, get, set};
