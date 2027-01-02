use super::*;
use nxa_core::ApprovedScope;
use std::time::Duration;

struct FailingReader;

impl Read for FailingReader {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("synthetic read failure"))
    }
}

#[test]
fn single_file_search_propagates_read_errors() {
    let searcher = ScopedSearcher::with_current_dir().expect("current directory opens");
    let context = ToolContext::new(
        1024,
        Duration::ZERO,
        false,
        ApprovedScope::new("read:test").expect("scope builds"),
    )
    .expect("context builds");
    let error = searcher
        .search_single_file(FailingReader, "file", 10, "needle", &context, 100)
        .expect_err("single-file read failure must not be reported as success");
    assert_eq!(error.message(), "search cannot be completed");
}

#[test]
fn unrestricted_file_policy_resolves_absolute_relative_and_new_targets() {
    let base = std::env::temp_dir().join(format!("nxa-unrestricted-policy-{}", std::process::id()));
    let root = base.join("project");
    let outside = base.join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(base);
    let root = root.canonicalize().unwrap();
    let outside_file = outside.join("file.txt");
    std::fs::write(&outside_file, "outside").unwrap();
    let outside_file = outside_file.canonicalize().unwrap();

    let policy = UnrestrictedFilePolicy::new(&root).unwrap();
    assert_eq!(policy.root(), root.as_path());
    assert_eq!(policy.resolve("../outside/file.txt").unwrap(), outside_file);
    assert_eq!(
        policy.resolve(outside_file.to_str().unwrap()).unwrap(),
        outside_file
    );
    assert_eq!(
        policy.resolve("new.txt").unwrap(),
        root.join("new.txt"),
        "new target resolves through its existing canonical parent"
    );
    assert_eq!(
        policy.scope("new.txt").unwrap(),
        nxa_permissions::file_scope(&root.join("new.txt")).unwrap()
    );
    assert_eq!(policy.resolve("").unwrap_err(), "tool path is invalid");
    assert_eq!(
        policy.resolve("missing/new.txt").unwrap_err(),
        "parent directory does not exist"
    );
    assert!(UnrestrictedFilePolicy::new(&root.join("missing")).is_err());
    assert!(UnrestrictedFilePolicy::new(&outside_file).is_err());
}
