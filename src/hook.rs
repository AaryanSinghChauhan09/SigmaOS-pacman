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
    fn test_execute_failure_propagates() {
        let h = Hook::new("post-install", "foo", "exit 3").unwrap();
        let err = h.execute().unwrap_err().to_string();
        assert!(err.contains("failed with status"));
    }
}
