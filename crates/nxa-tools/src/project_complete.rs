//! Bounded `@path` completion beneath one canonical project root.
//!
//! The in-process TUI and the stdio child both call
//! [`complete_project_paths`], so filters, ordering and budgets cannot drift
//! between the two transports. Completion only returns relative names; it
//! never opens, attaches or executes file contents.

use std::path::{Component, Path};
use std::time::{Duration, Instant};

/// Maximum returned paths for one completion request.
pub use nxa_core::PROJECT_COMPLETION_MAX_RESULTS as MAX_RESULTS;
/// Maximum filesystem entries visited for one completion request.
pub const MAX_VISITED: usize = 1_000;
/// Maximum directory depth below the root.
pub const MAX_DEPTH: usize = 5;
/// Maximum wall-clock budget for one completion request.
pub const BUDGET: Duration = Duration::from_millis(12);

const EXCLUDED: &[&str] = &[
    ".git",
    ".nxa",
    ".next",
    ".venv",
    "__pycache__",
    "build",
    "dist",
    "node_modules",
    "target",
    "vendor",
];

/// One bounded completion result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectCompletion {
    /// Relative paths, directories with a trailing `/`, in completion order.
    pub paths: Vec<String>,
    /// True when the scan or the result limit stopped the traversal early.
    pub truncated: bool,
}

/// Completion prioritizes prefix matches; browsing prioritizes directories.
/// Within each group paths are lexical, so tied entries are interchangeable.
pub(crate) fn rank_paths(paths: &mut Vec<(String, bool)>, limit: usize) -> bool {
    paths.sort_unstable_by(|(a, priority_a), (b, priority_b)| {
        priority_b.cmp(priority_a).then_with(|| a.cmp(b))
    });
    let truncated = paths.len() > limit;
    paths.truncate(limit);
    truncated
}

/// Completes `query` beneath `root`.
///
/// The prefix is matched case-insensitively against relative paths. Prefix
/// matches sort first, then lexicographically. Absolute prefixes and any
/// prefix containing a parent-directory component are refused, and symlinks
/// are neither offered nor traversed, so no result can escape the root.
pub fn complete_project_paths(root: &Path, query: &str, limit: usize) -> ProjectCompletion {
    let Ok(root) = std::fs::canonicalize(root) else {
        return ProjectCompletion::default();
    };
    if !root.is_dir() || escapes_root(query) {
        return ProjectCompletion::default();
    }
    let limit = limit.min(MAX_RESULTS);
    if limit == 0 {
        return ProjectCompletion::default();
    }
    let query = query.to_lowercase();
    let started = Instant::now();
    let mut visited = 0usize;
    let mut stack = vec![(root, String::new(), 0usize)];
    let mut matches = Vec::new();
    let mut truncated = false;
    while let Some((directory, prefix, depth)) = stack.pop() {
        if visited >= MAX_VISITED || started.elapsed() >= BUDGET {
            truncated = true;
            break;
        }
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        let remaining = MAX_VISITED.saturating_sub(visited);
        let mut entries: Vec<_> = entries
            .take(remaining.saturating_add(1))
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            visited += 1;
            if visited > MAX_VISITED || started.elapsed() >= BUDGET {
                truncated = true;
                break;
            }
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !valid_name(&name) {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // `file_type` does not follow symlinks; symlink targets are never
            // traversed or offered as paths.
            if file_type.is_symlink() {
                continue;
            }
            let relative = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let is_dir = file_type.is_dir();
            if !is_dir || depth < MAX_DEPTH {
                let needle = relative.to_lowercase();
                if query.is_empty() || needle.contains(&query) {
                    let display = if is_dir {
                        format!("{relative}/")
                    } else {
                        relative.clone()
                    };
                    matches.push((display, needle.starts_with(&query)));
                }
            }
            if is_dir && depth < MAX_DEPTH && !EXCLUDED.contains(&name.as_str()) {
                stack.push((entry.path(), relative, depth + 1));
            }
        }
    }
    truncated |= rank_paths(&mut matches, limit);
    ProjectCompletion {
        paths: matches.into_iter().map(|(path, _)| path).collect(),
        truncated,
    }
}

/// Refuses absolute prefixes and any parent-directory component. A plain
/// substring query cannot otherwise resolve outside the canonical root.
fn escapes_root(query: &str) -> bool {
    let path = Path::new(query);
    path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
}

/// Matches the TUI presentation filter: no empty names and no control or
/// bidirectional formatting characters that could rewrite a terminal line.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|character| character.is_control() || is_bidi_format(character))
}

fn is_bidi_format(character: char) -> bool {
    matches!(
        character,
        '\u{061C}'
            | '\u{200E}' | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{206A}'..='\u{206F}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(std::path::PathBuf);

    impl Fixture {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "nxa-project-complete-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            std::fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn write(&self, relative: &str) {
            let path = self.0.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, "contents").unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn completion_is_bounded_ordered_and_jailed() {
        let temp = Fixture::new();
        temp.write("src/main.rs");
        temp.write("src/lib.rs");
        temp.write(".env");
        temp.write(".git/secret");
        temp.write("target/generated.rs");
        #[cfg(unix)]
        let _outside = {
            let outside = Fixture::new();
            outside.write("secret.txt");
            std::os::unix::fs::symlink(&outside.0, temp.0.join("escape")).unwrap();
            outside
        };
        let completion = complete_project_paths(&temp.0, "src/mai", MAX_RESULTS);
        assert_eq!(completion.paths, ["src/main.rs"]);
        assert!(!completion.truncated);

        let completion = complete_project_paths(&temp.0, ".env", MAX_RESULTS);
        assert_eq!(completion.paths, [".env"]);

        for prefix in [".git/", "target/"] {
            assert!(
                complete_project_paths(&temp.0, prefix, MAX_RESULTS)
                    .paths
                    .is_empty(),
                "{prefix} must not expose excluded content"
            );
        }
        #[cfg(unix)]
        assert!(
            complete_project_paths(&temp.0, "escape/", MAX_RESULTS)
                .paths
                .is_empty(),
            "a symlink leaving the root is never returned"
        );
        for prefix in ["../x", "/etc", "src/../src"] {
            assert!(
                complete_project_paths(&temp.0, prefix, MAX_RESULTS)
                    .paths
                    .is_empty(),
                "{prefix} must be refused"
            );
        }

        for index in 0..4 {
            temp.write(&format!("notes-{index}.txt"));
        }
        let completion = complete_project_paths(&temp.0, "notes-", 2);
        assert_eq!(completion.paths.len(), 2);
        assert!(completion.truncated, "the result limit reports truncation");
        let completion = complete_project_paths(&temp.0, "notes-", usize::MAX);
        assert_eq!(completion.paths.len(), 4, "limit above the cap is capped");
        assert!(!completion.truncated);
    }
}
