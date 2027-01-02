use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_directory(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "nxa-projects-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).unwrap();
    std::fs::canonicalize(path).unwrap()
}

#[test]
fn default_workspace_creates_and_reuses_synthetic_home() {
    let home = temp_directory("default-reuse");
    let workspace = home.join("nxa-workspace");
    assert_eq!(create_default_workspace_at(&home), Some(workspace.clone()));
    assert!(workspace.is_dir());
    let marker = workspace.join("keep.txt");
    std::fs::write(&marker, b"keep").unwrap();
    assert_eq!(create_default_workspace_at(&home), Some(workspace.clone()));
    assert_eq!(std::fs::read(&marker).unwrap(), b"keep");
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn default_workspace_refuses_file_and_missing_parent() {
    let home = temp_directory("default-refuse");
    let workspace = home.join("nxa-workspace");
    std::fs::write(&workspace, b"not a directory").unwrap();
    assert_eq!(create_default_workspace_at(&home), None);
    assert_eq!(std::fs::read(&workspace).unwrap(), b"not a directory");
    assert_eq!(
        create_default_workspace_at(&home.join("missing").join("profile")),
        None
    );
    let _ = std::fs::remove_dir_all(home);
}
