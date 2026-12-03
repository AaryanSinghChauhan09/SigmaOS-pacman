//! Hook implementation
//!
//! Package hooks and scripts

use anyhow::Result;

/// Hook
pub struct Hook {
    pub event: String,
    pub package: String,
    pub command: String,
}

impl Hook {
    /// Create new hook
    pub fn new(event: &str, package: &str, command: &str) -> Result<Self> {
        Ok(Self {
            event: event.to_string(),
            package: package.to_string(),
            command: command.to_string(),
        })
    }

    /// Execute hook
    ///
    /// Runs the hook command via `sh -c`, matching pacman's hook
    /// semantics. Fails if the command exits non-zero.
    pub fn execute(&self) -> Result<()> {
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg(&self.command)
            .env("SIGMAOS_HOOK_EVENT", &self.event)
            .env("SIGMAOS_HOOK_PACKAGE", &self.package)
            .output()?;
        if output.status.success() {
            Ok(())
        } else {
            anyhow::bail!(
                "hook '{}' for package '{}' failed with status {}: {}",
                self.event,
                self.package,
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )
        }
    }

    /// Check if hook matches event and package
    pub fn matches(&self, event: &str, package: &str) -> bool {
        self.event == event && (self.package == package || self.package == "*")
    }
}

/// Parse a pacman hook file (`/etc/pacman.d/hooks/*.hook`).
///
/// Format: `[Trigger]` with `Operation`, `Type`, `Target`; `[Action]`
/// with `When`, `Exec`, optional `Depends`. Only `Type = Package`
/// (or unset) hooks are supported — file-trigger hooks are skipped.
/// Returns one [`Hook`] per file (pacman allows a single trigger +
/// action pair per file).
pub fn parse_hook_file(text: &str) -> Option<Hook> {
    let mut section = String::new();
    let mut operation = String::new();
    let mut htype = String::new();
    let mut target = "*".to_string();
    let mut when = String::new();
    let mut exec = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].to_string();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        match (section.as_str(), k) {
            ("Trigger", "Operation") => operation = v.to_string(),
            ("Trigger", "Type") => htype = v.to_string(),
            ("Trigger", "Target") => target = v.to_string(),
            ("Action", "When") => when = v.to_string(),
            ("Action", "Exec") => exec = v.to_string(),
            _ => {}
        }
    }
    if exec.is_empty() {
        return None;
    }
    // File-type hooks trigger on paths, which this engine doesn't
    // track — skip them.
    if !htype.is_empty() && !htype.eq_ignore_ascii_case("package") {
        return None;
    }
    let event = match (when.as_str(), operation.as_str()) {
        ("PreTransaction", _) => "pre-transaction",
        ("PostTransaction", _) => "post-transaction",
        ("PreOperation", "Install") => "pre-install",
        ("PostOperation", "Install") => "post-install",
        ("PreOperation", "Remove") => "pre-remove",
        ("PostOperation", "Remove") => "post-remove",
        ("PreOperation", "Upgrade") => "pre-upgrade",
        ("PostOperation", "Upgrade") => "post-upgrade",
        _ => return None,
    };
    Hook::new(event, &target, &exec).ok()
}

/// Load all `*.hook` files in `dir` (pacman `--hookdir` layout).
pub fn load_hook_dir(dir: &std::path::Path) -> Result<Vec<Hook>> {
    let mut out = Vec::new();
    let rd = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().map(|e| e == "hook").unwrap_or(false) {
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Some(h) = parse_hook_file(&text) {
                    out.push(h);
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_matches_wildcard() {
        let h = Hook::new("post-install", "*", "true").unwrap();
        assert!(h.matches("post-install", "anything"));
        assert!(!h.matches("pre-install", "anything"));
        let h2 = Hook::new("post-install", "foo", "true").unwrap();
        assert!(h2.matches("post-install", "foo"));
        assert!(!h2.matches("post-install", "bar"));
    }

    #[test]
    fn test_execute_success() {
        let h = Hook::new("post-install", "foo", "exit 0").unwrap();
        assert!(h.execute().is_ok());
    }

    #[test]
    fn test_parse_hook_file() {
        let text = "[Trigger]\nOperation = Install\nType = Package\nTarget = *\n\n[Action]\nWhen = PostTransaction\nExec = /usr/bin/foo --bar\n";
        let h = parse_hook_file(text).unwrap();
        assert_eq!(h.event, "post-transaction");
        assert_eq!(h.package, "*");
        assert_eq!(h.command, "/usr/bin/foo --bar");
    }

    #[test]
    fn test_parse_hook_file_maps_operations() {
        let mk = |when: &str, op: &str| {
            format!(
                "[Trigger]\nOperation = {}\n[Action]\nWhen = {}\nExec = true\n",
                op, when
            )
        };
        assert_eq!(
            parse_hook_file(&mk("PreOperation", "Install"))
                .unwrap()
                .event,
            "pre-install"
        );
        assert_eq!(
            parse_hook_file(&mk("PostOperation", "Remove"))
                .unwrap()
                .event,
            "post-remove"
        );
        assert_eq!(
            parse_hook_file(&mk("PostOperation", "Upgrade"))
                .unwrap()
                .event,
            "post-upgrade"
        );
        assert_eq!(
            parse_hook_file(&mk("PreTransaction", "")).unwrap().event,
            "pre-transaction"
        );
    }

    #[test]
    fn test_parse_hook_file_skips_file_hooks_and_bad() {
        assert!(parse_hook_file("[Trigger]\nType = File\nTarget = /etc/foo\n[Action]\nWhen = PostTransaction\nExec = true\n").is_none());
        assert!(parse_hook_file("[Action]\nWhen = PostTransaction\n").is_none());
        assert!(parse_hook_file("").is_none());
    }

    #[test]
    fn test_load_hook_dir() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.hook"),
            "[Trigger]\nOperation = Remove\n[Action]\nWhen = PreOperation\nExec = true\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("ignored.txt"), "junk").unwrap();
        let hooks = load_hook_dir(dir.path()).unwrap();
        assert_eq!(hooks.len(), 1);
        assert_eq!(hooks[0].event, "pre-remove");
        assert!(load_hook_dir(std::path::Path::new("/nonexistent-dir"))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn test_execute_failure_propagates() {
        let h = Hook::new("post-install", "foo", "exit 3").unwrap();
        let err = h.execute().unwrap_err().to_string();
        assert!(err.contains("failed with status"));
    }
}
