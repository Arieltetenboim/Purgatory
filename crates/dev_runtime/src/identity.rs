use std::path::Path;
use std::process::Command;

use crate::paths::WorkspacePaths;

#[derive(Clone, Debug)]
pub struct CodeIdentity {
    pub version: String,
    pub phase: String,
    pub git: String,
}

impl CodeIdentity {
    pub fn load(paths: &WorkspacePaths) -> Self {
        Self {
            version: workspace_version(&paths.root),
            phase: phase_token(&paths.root),
            git: git_stamp(&paths.root),
        }
    }

    #[must_use]
    pub fn display(&self) -> String {
        let mut s = format!("v{} - Phase {}", self.version, self.phase);
        if !self.git.is_empty() {
            s.push_str(" - ");
            s.push_str(&self.git);
        }
        s
    }
}

fn workspace_version(root: &Path) -> String {
    let Ok(toml) = std::fs::read_to_string(root.join("Cargo.toml")) else {
        return "0.0.0".to_string();
    };
    let Some(idx) = toml.find("[workspace.package]") else {
        return "0.0.0".to_string();
    };
    let rest = &toml[idx..];
    for line in rest.lines().skip(1) {
        if line.starts_with('[') {
            break;
        }
        let t = line.trim();
        if let Some(v) = t.strip_prefix("version") {
            let v = v.trim().trim_start_matches('=').trim().trim_matches('"');
            if !v.is_empty() {
                return v.to_string();
            }
        }
    }
    "0.0.0".to_string()
}

fn phase_token(root: &Path) -> String {
    std::fs::read_to_string(root.join("PHASE"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "?".to_string())
}

fn git_command(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(root);
    // Same CREATE_NO_WINDOW path as Hub session children — avoids console flashes on Windows.
    crate::backend::apply_session_flags(&mut cmd);
    cmd
}

fn git_output(root: &Path, args: &[&str]) -> Option<String> {
    git_command(root)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn git_stamp(root: &Path) -> String {
    let Some(hash) = git_output(root, &["rev-parse", "--short", "HEAD"]) else {
        return String::new();
    };
    let branch =
        git_output(root, &["branch", "--show-current"]).unwrap_or_else(|| "detached".to_string());
    // Non-empty porcelain stdout means a dirty tree; empty success maps to None via git_output.
    let dirty = git_output(root, &["status", "--porcelain"]).is_some();
    let dirty_suffix = if dirty { "*" } else { "" };
    format!("{branch} @ {hash}{dirty_suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::WorkspacePaths;
    use std::path::PathBuf;

    #[test]
    fn git_stamp_matches_live_identity() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("workspace root")
            .to_path_buf();
        let paths = WorkspacePaths::from_root(root.clone()).expect("workspace root");
        let identity = CodeIdentity::load(&paths);
        assert!(
            !identity.git.is_empty(),
            "expected git stamp in a git checkout"
        );
        assert!(
            identity.git.contains(" @ "),
            "git stamp should include branch @ hash: {}",
            identity.git
        );
        let hash = git_output(&root, &["rev-parse", "--short", "HEAD"]).expect("rev-parse");
        assert!(
            identity.git.contains(&hash),
            "stamp {} should include hash {hash}",
            identity.git
        );
    }
}
