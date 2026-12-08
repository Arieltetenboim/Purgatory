//! Optional splash-bootstrap readiness handshake.
//!
//! When `PURGATORY_HUB_BOOTSTRAP_TOKEN` is set, the Hub writes a matching
//! ready or fail file after successful application init and first GUI paint.
//! Stale files from other launches are ignored by token mismatch.

use std::fs;
use std::path::{Path, PathBuf};

const TOKEN_ENV: &str = "PURGATORY_HUB_BOOTSTRAP_TOKEN";
const READY_ENV: &str = "PURGATORY_HUB_BOOTSTRAP_READY_FILE";
const FAIL_ENV: &str = "PURGATORY_HUB_BOOTSTRAP_FAIL_FILE";

#[derive(Debug, Default)]
pub struct BootstrapSignal {
    token: Option<String>,
    ready_path: Option<PathBuf>,
    fail_path: Option<PathBuf>,
    signaled: bool,
}

impl BootstrapSignal {
    #[must_use]
    pub fn from_env() -> Self {
        let token = std::env::var(TOKEN_ENV)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && is_safe_token(s));
        let ready_path = std::env::var(READY_ENV).ok().map(PathBuf::from);
        let fail_path = std::env::var(FAIL_ENV).ok().map(PathBuf::from);
        Self {
            token,
            ready_path,
            fail_path,
            signaled: false,
        }
    }

    #[must_use]
    pub fn active(&self) -> bool {
        self.token.is_some() && (self.ready_path.is_some() || self.fail_path.is_some())
    }

    pub fn signal_ready(&mut self) {
        if self.signaled {
            return;
        }
        self.signaled = true;
        let Some(token) = self.token.clone() else {
            return;
        };
        if let Some(path) = &self.ready_path
            && let Err(err) = write_token_file(path, &token)
        {
            eprintln!("PURGATORY warning: bootstrap ready signal failed: {err}");
        }
    }

    pub fn signal_fail(&mut self, reason: &str) {
        if self.signaled {
            return;
        }
        self.signaled = true;
        let Some(token) = self.token.clone() else {
            return;
        };
        if let Some(path) = &self.fail_path {
            let body = format!("{token}\n{reason}");
            if let Err(err) = write_atomic_text(path, &body) {
                eprintln!("PURGATORY warning: bootstrap fail signal failed: {err}");
            }
        }
    }
}

fn is_safe_token(token: &str) -> bool {
    // GUID / hex-ish launch ids only. Reject path separators and whitespace.
    !token.is_empty()
        && token.len() <= 128
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn write_token_file(path: &Path, token: &str) -> Result<(), String> {
    write_atomic_text(path, token)
}

fn write_atomic_text(path: &Path, body: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("writing");
    fs::write(&tmp, body).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))?;
    Ok(())
}

/// Splash-side helper: return Ok(()) only when file exists and first line matches token.
#[cfg(test)]
pub(crate) fn validate_ready_file(path: &Path, token: &str) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let first = text.lines().next().unwrap_or("").trim();
    if first == token {
        Ok(())
    } else {
        Err("token mismatch".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "purgatory-bootstrap-signal-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ready_file_requires_matching_token() {
        let dir = temp_dir("ready");
        let path = dir.join("ready.tmp");
        write_token_file(&path, "abc-123").unwrap();
        assert!(validate_ready_file(&path, "abc-123").is_ok());
        assert!(validate_ready_file(&path, "other").is_err());
    }

    #[test]
    fn stale_ready_file_with_wrong_token_is_rejected() {
        let dir = temp_dir("stale");
        let path = dir.join("ready.tmp");
        fs::write(&path, "old-token\n").unwrap();
        assert!(validate_ready_file(&path, "new-token").is_err());
    }

    #[test]
    fn unsafe_tokens_are_rejected() {
        assert!(!is_safe_token("../evil"));
        assert!(!is_safe_token("a b"));
        assert!(!is_safe_token(""));
        assert!(is_safe_token("a1b2-c3"));
    }

    #[test]
    fn signal_ready_writes_once() {
        let dir = temp_dir("once");
        let path = dir.join("ready.tmp");
        let mut signal = BootstrapSignal {
            token: Some("tok1".into()),
            ready_path: Some(path.clone()),
            fail_path: None,
            signaled: false,
        };
        signal.signal_ready();
        signal.signal_fail("should-not-overwrite");
        let body = fs::read_to_string(&path).unwrap();
        assert_eq!(body.trim(), "tok1");
    }
}
