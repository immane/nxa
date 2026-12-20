//! Static instructions from the admitted workspace root.

use std::io::Read;
use std::path::Path;

use nxa_core::{MAX_INSTRUCTIONS_BYTES, ModelInstructions};

const HEADING: &str = "Workspace AGENTS.md (within existing permissions and approvals):\n";

/// Append the UTF-8 prefix of `AGENTS.md` that fits after existing instructions.
#[must_use]
pub fn with_workspace_instructions(
    root: Option<&Path>,
    base: ModelInstructions,
) -> ModelInstructions {
    let used = base.payload_bytes();
    let available =
        MAX_INSTRUCTIONS_BYTES.saturating_sub(used + usize::from(used > 0) * 2 + HEADING.len());
    if available == 0 {
        return base;
    }
    let Some(bytes) = root.and_then(|root| read_prefix(root, available)) else {
        return base;
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return base;
    };
    let text = text.trim();
    if text.is_empty() {
        return base;
    }
    let mut environment = base.environment().to_owned();
    if !environment.is_empty() {
        environment.push_str("\n\n");
    }
    environment.push_str(HEADING);
    environment.push_str(text);
    ModelInstructions::new(base.agent(), environment).unwrap_or(base)
}

fn read_prefix(root: &Path, limit: usize) -> Option<Vec<u8>> {
    let file = nxa_tools::open_workspace_instructions(root).ok()?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > limit {
        bytes.truncate(limit);
        // Only a cut through a final code point is recoverable.
        if let Err(error) = std::str::from_utf8(&bytes)
            && error.error_len().is_none()
        {
            bytes.truncate(error.valid_up_to());
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new(tag: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("nxa-instructions-{tag}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            #[cfg(unix)]
            let path = fs::canonicalize(path).unwrap();
            Self(path)
        }

        fn load(&self, base: &ModelInstructions) -> ModelInstructions {
            with_workspace_instructions(Some(&self.0), base.clone())
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_only_agents_md_and_preserves_existing_instructions() {
        let root = TempRoot::new("rules");
        let base = ModelInstructions::new("agent", "existing").unwrap();
        fs::write(root.0.join("AGENT.md"), "ignored").unwrap();
        assert_eq!(root.load(&base), base);
        let rules = "x".repeat(10_053);
        fs::write(root.0.join("AGENTS.md"), &rules).unwrap();
        let combined = root.load(&base);
        assert_eq!(combined.agent(), "agent");
        assert_eq!(
            combined.environment(),
            format!("existing\n\n{HEADING}{rules}")
        );
    }

    #[test]
    fn ignores_invalid_empty_and_linked_files() {
        let root = TempRoot::new("invalid");
        let base = ModelInstructions::default();
        let path = root.0.join("AGENTS.md");
        for bytes in [b" \n".as_slice(), b"invalid\xff", b"incomplete\xe7"] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(root.load(&base), base);
        }
        #[cfg(unix)]
        {
            fs::remove_file(&path).unwrap();
            fs::write(root.0.join("real.md"), "rules").unwrap();
            std::os::unix::fs::symlink("real.md", path).unwrap();
            assert_eq!(root.load(&base), base);
        }
    }

    #[test]
    fn truncates_only_at_utf8_boundaries_and_skips_empty_prefixes() {
        let root = TempRoot::new("budget");
        fs::write(
            root.0.join("AGENTS.md"),
            "界".repeat(MAX_INSTRUCTIONS_BYTES),
        )
        .unwrap();
        for remaining in 0..=6 {
            let size = MAX_INSTRUCTIONS_BYTES - HEADING.len() - 2 - remaining;
            let base = ModelInstructions::new("x".repeat(size), "").unwrap();
            let combined = root.load(&base);
            assert!(combined.payload_bytes() <= MAX_INSTRUCTIONS_BYTES);
            if remaining < 3 {
                assert_eq!(combined, base);
            } else {
                assert_eq!(
                    combined.environment(),
                    format!("{HEADING}{}", "界".repeat(remaining / 3))
                );
            }
        }
    }
}
