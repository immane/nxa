use super::*;

fn temp_directory(label: &str) -> PathBuf {
    let nonce = SAVE_NONCE.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "nxa-projects-{label}-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn paths_are_canonical_bounded_and_not_broad_roots() {
    let root = temp_directory("validate");
    let project = root.join("workspace");
    std::fs::create_dir_all(&project).unwrap();
    let canonical = std::fs::canonicalize(&project).unwrap();
    assert_eq!(validate_project_root(&project).unwrap(), canonical);
    assert!(validate_project_root(Path::new("/")).is_err());
    if Path::new("/etc").is_dir() {
        assert!(validate_project_root(Path::new("/etc")).is_err());
    }
    assert!(validate_project_root(Path::new("relative")).is_err());
    assert!(validate_project_root(&root.join("missing")).is_err());
    assert!(validate_project_root(&project.join("file")).is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn catalog_adds_removes_and_round_trips() {
    let root = temp_directory("catalog");
    let one = root.join("one");
    let two = root.join("two");
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();
    let mut catalog = ProjectCatalog::default();
    let first = catalog.add("First", &one).unwrap();
    assert_eq!(first.id, "project-1");
    assert_eq!(first.name, "First");
    assert_eq!(
        catalog.add("Again", &one).unwrap_err().kind(),
        ProjectErrorKind::Conflict
    );
    let second = catalog.add("Second", &two).unwrap();
    assert_eq!(second.id, "project-2");
    assert_eq!(catalog.projects().len(), 2);

    let encoded = catalog.to_json();
    let decoded = ProjectCatalog::from_json(&encoded).unwrap();
    assert_eq!(decoded, catalog);

    let path = root.join("projects.json");
    catalog.save(&path).unwrap();
    assert_eq!(ProjectCatalog::load(&path).unwrap(), Some(catalog.clone()));
    catalog.remove(&second.id).unwrap();
    assert!(catalog.find(&second.id).is_none());
    assert!(catalog.remove(&second.id).is_err());
    assert_eq!(
        ProjectCatalog::load(&root.join("missing.json")).unwrap(),
        None
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn oversized_rename_does_not_overwrite_catalog() {
    let root = temp_directory("rename-size");
    let path = root.join("projects.json");
    let mut catalog = ProjectCatalog::default();
    // Use synthetic entries to hit the document boundary independently of
    // the host filesystem's path length limit.
    for index in 1..=MAX_PROJECTS {
        catalog.projects.push(Project {
            id: format!("project-{index}"),
            name: "a".to_owned(),
            path: root.join(index.to_string()),
        });
    }
    let padding = MAX_DOCUMENT_BYTES - catalog.to_json().len();
    for (index, project) in catalog.projects.iter_mut().enumerate() {
        project.path.push(
            "x".repeat(padding / MAX_PROJECTS - 1 + usize::from(index < padding % MAX_PROJECTS)),
        );
    }
    let original = catalog.to_json();
    assert_eq!(original.len(), MAX_DOCUMENT_BYTES);
    catalog.save(&path).unwrap();
    catalog.rename("project-1", "ab", None).unwrap();
    assert_eq!(
        catalog.save(&path).unwrap_err().kind(),
        ProjectErrorKind::Invalid
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn startup_rename_rejects_non_utf8_root() {
    use std::os::unix::ffi::OsStrExt;

    let root = Path::new(std::ffi::OsStr::from_bytes(b"/workspace/\xff"));
    let mut catalog = ProjectCatalog::default();
    assert_eq!(
        catalog
            .rename(DEFAULT_PROJECT_ID, "New name", Some(root.to_owned()))
            .unwrap_err()
            .kind(),
        ProjectErrorKind::Invalid
    );
    assert!(catalog.startup_name(root).is_none());
}

#[test]
fn invalid_documents_are_rejected() {
    for text in [
        "not-json",
        "[]",
        r#"{"revision":2,"projects":[]}"#,
        r#"{"revision":1,"projects":[{"id":"bad","name":"x","path":"/"}]}"#,
        r#"{"revision":1,"projects":[{"id":"project-1","name":"","path":"/"}]}"#,
        r#"{"revision":1,"projects":[],"extra":true}"#,
        r#"{"revision":1,"revision":1,"projects":[]}"#,
    ] {
        assert!(ProjectCatalog::from_json(text).is_err(), "{text}");
    }
}

#[test]
fn conflict_constructor_is_static_and_typed() {
    let error = ProjectError::conflict("custom conflict");
    assert_eq!(error.kind(), ProjectErrorKind::Conflict);
    assert_eq!(error.message(), "custom conflict");
    assert_eq!(error.to_string(), "custom conflict");
}

#[test]
fn id_high_water_survives_deletion_and_reload() {
    let root = temp_directory("high-water");
    let one = root.join("one");
    let two = root.join("two");
    let three = root.join("three");
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();
    std::fs::create_dir_all(&three).unwrap();
    let canonical_one = std::fs::canonicalize(&one).unwrap();

    let mut catalog = ProjectCatalog::default();
    let first = catalog.add("One", &one).unwrap();
    let second = catalog.add("Two", &two).unwrap();
    assert_eq!(first.id, "project-1");
    assert_eq!(second.id, "project-2");
    catalog.remove(&second.id).unwrap();
    let encoded = catalog.to_json();
    assert_eq!(ProjectCatalog::from_json(&encoded).unwrap(), catalog);

    let path = root.join("projects.json");
    catalog.save(&path).unwrap();
    let mut loaded = ProjectCatalog::load(&path).unwrap().unwrap();
    assert_eq!(loaded, catalog);
    let third = loaded.add("Three", &three).unwrap();
    assert_eq!(third.id, "project-3");

    loaded.save(&path).unwrap();
    let mut reloaded = ProjectCatalog::load(&path).unwrap().unwrap();
    reloaded.remove(&first.id).unwrap();
    reloaded.save(&path).unwrap();
    let mut restarted = ProjectCatalog::load(&path).unwrap().unwrap();
    assert_eq!(restarted.projects().len(), 1);
    assert_eq!(restarted.add("Again", &one).unwrap().id, "project-4");

    // A legacy document without the optional high-water field derives it
    // from stored IDs and remains readable.
    let legacy = format!(
        r#"{{"revision":1,"projects":[{{"id":"project-7","name":"Seven","path":{}}}]}}"#,
        serde_json::json!(canonical_one.to_str().unwrap())
    );
    let mut legacy_catalog = ProjectCatalog::from_json(&legacy).unwrap();
    assert_eq!(legacy_catalog.add("Eight", &two).unwrap().id, "project-8");

    for text in [
        r#"{"revision":1,"projects":[],"next":0}"#.to_owned(),
        r#"{"revision":1,"projects":[],"next":"2"}"#.to_owned(),
        format!(
            r#"{{"revision":1,"projects":[{{"id":"project-2","name":"Two","path":{}}}],"next":2}}"#,
            serde_json::json!(std::fs::canonicalize(&two).unwrap().to_str().unwrap())
        ),
    ] {
        assert!(ProjectCatalog::from_json(&text).is_err(), "{text}");
    }
    let mut explicit =
        ProjectCatalog::from_json(r#"{"revision":1,"projects":[],"next":5}"#).unwrap();
    assert_eq!(explicit.add("One", &one).unwrap().id, "project-5");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn missing_project_roots_are_preserved_and_never_silently_valid() {
    let root = temp_directory("missing-root");
    let canonical_root = std::fs::canonicalize(&root).unwrap();
    let one = root.join("one");
    let two = root.join("two");
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();
    let path = root.join("projects.json");
    let mut catalog = ProjectCatalog::default();
    let first = catalog.add("One", &one).unwrap();
    catalog.save(&path).unwrap();

    std::fs::remove_dir_all(&one).unwrap();
    let loaded = ProjectCatalog::load(&path).unwrap().unwrap();
    assert_eq!(loaded.projects().len(), 1);
    assert_eq!(loaded.projects()[0], first);
    assert!(!loaded.projects()[0].available());

    let added = ProjectCatalog::update(&path, |latest| {
        assert_eq!(latest.projects().len(), 1);
        assert!(!latest.projects()[0].available());
        latest.add("Two", &two)
    })
    .unwrap();
    assert_eq!(added.id, "project-2");
    let loaded = ProjectCatalog::load(&path).unwrap().unwrap();
    assert_eq!(loaded.projects().len(), 2);
    assert!(!loaded.projects()[0].available());
    assert!(loaded.projects()[1].available());

    // Recreating the directory validates it again; availability was never
    // cached as true while the root was missing.
    std::fs::create_dir_all(&first.path).unwrap();
    assert!(loaded.projects()[0].available());
    let reloaded = ProjectCatalog::load(&path).unwrap().unwrap();
    assert!(reloaded.projects()[0].available());

    let missing = canonical_root.join("missing").join("deep");
    let document = serde_json::json!({
        "revision": 1,
        "projects": [{"id": "project-9", "name": "Missing", "path": missing.to_str().unwrap()}]
    });
    let parsed = ProjectCatalog::from_json(&document.to_string()).unwrap();
    assert_eq!(parsed.projects()[0].path, missing);
    assert!(!parsed.projects()[0].available());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn stored_paths_reject_invalid_and_changed_symlink_identities() {
    use std::os::unix::fs::symlink;

    let root = temp_directory("identity");
    let canonical_root = std::fs::canonicalize(&root).unwrap();
    let project = root.join("project");
    let other = root.join("other");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let path = root.join("projects.json");
    let mut catalog = ProjectCatalog::default();
    let entry = catalog.add("Project", &project).unwrap();
    catalog.save(&path).unwrap();
    assert!(entry.available());

    for bad in [
        "relative/path".to_owned(),
        "/".to_owned(),
        "/etc".to_owned(),
        format!("{}/", canonical_root.display()),
        format!("{}/one/../two", canonical_root.display()),
        format!("{}/one//two", canonical_root.display()),
        format!("{}\0bad", canonical_root.display()),
    ] {
        let document = serde_json::json!({
            "revision": 1,
            "projects": [{"id": "project-1", "name": "Bad", "path": bad}]
        });
        assert!(
            ProjectCatalog::from_json(&document.to_string()).is_err(),
            "{bad}"
        );
    }
    let alias = root.join("alias");
    symlink(std::fs::canonicalize(&project).unwrap(), &alias).unwrap();
    let document = serde_json::json!({
        "revision": 1,
        "projects": [{"id": "project-1", "name": "Alias", "path": alias.to_str().unwrap()}]
    });
    assert!(ProjectCatalog::from_json(&document.to_string()).is_err());

    // Replacing the admitted directory with a symlink to another directory
    // changes its identity and is refused instead of following the target.
    std::fs::remove_dir_all(&project).unwrap();
    symlink(std::fs::canonicalize(&other).unwrap(), &project).unwrap();
    assert_eq!(
        ProjectCatalog::load(&path).unwrap_err().kind(),
        ProjectErrorKind::Invalid
    );
    assert!(!entry.available());

    std::fs::remove_file(&project).unwrap();
    symlink(root.join("nowhere"), &project).unwrap();
    assert!(ProjectCatalog::load(&path).is_err());

    std::fs::remove_file(&project).unwrap();
    std::fs::write(&project, b"not a directory").unwrap();
    assert!(ProjectCatalog::load(&path).is_err());
    std::fs::remove_file(&project).unwrap();
    let missing = ProjectCatalog::load(&path).unwrap().unwrap();
    assert!(!missing.projects()[0].available());
    std::fs::create_dir_all(&project).unwrap();
    assert!(ProjectCatalog::load(&path).unwrap().unwrap().projects()[0].available());

    let tree = root.join("tree");
    let child = tree.join("child");
    std::fs::create_dir_all(&child).unwrap();
    let nested_path = root.join("nested-projects.json");
    let mut nested = ProjectCatalog::default();
    nested.add("Child", &child).unwrap();
    nested.save(&nested_path).unwrap();
    let moved = root.join("tree-moved");
    std::fs::rename(&tree, &moved).unwrap();
    symlink(&moved, &tree).unwrap();
    assert!(ProjectCatalog::load(&nested_path).is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn update_locks_reloads_rechecks_and_saves_only_when_changed() {
    let root = temp_directory("update");
    let one = root.join("one");
    let two = root.join("two");
    let startup = root.join("startup");
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();
    std::fs::create_dir_all(&startup).unwrap();
    let path = root.join("projects.json");

    let value = ProjectCatalog::update(&path, |catalog| {
        assert!(catalog.projects().is_empty());
        Ok(5u8)
    })
    .unwrap();
    assert_eq!(value, 5);
    assert!(!path.exists());

    let first = ProjectCatalog::update(&path, |catalog| catalog.add("One", &one)).unwrap();
    assert_eq!(first.id, "project-1");
    let before = std::fs::read(&path).unwrap();
    let unchanged = ProjectCatalog::update(&path, |catalog| Ok(catalog.projects().len())).unwrap();
    assert_eq!(unchanged, 1);
    assert_eq!(std::fs::read(&path).unwrap(), before);

    let rejected = ProjectCatalog::update(&path, |catalog| -> Result<(), ProjectError> {
        catalog.add("Two", &two).unwrap();
        Err(ProjectError::conflict("stop"))
    })
    .unwrap_err();
    assert_eq!(rejected, ProjectError::conflict("stop"));
    assert_eq!(std::fs::read(&path).unwrap(), before);

    let second = ProjectCatalog::update(&path, |catalog| {
        assert!(catalog.find(&first.id).is_some());
        catalog.add("Two", &two)
    })
    .unwrap();
    assert_eq!(second.id, "project-2");
    assert_eq!(
        ProjectCatalog::load(&path)
            .unwrap()
            .unwrap()
            .projects()
            .len(),
        2
    );

    use std::os::unix::fs::PermissionsExt;
    let lock = root.join(PROJECT_LOCK_FILE_NAME);
    assert_eq!(
        std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    std::fs::write(&path, b"not-json").unwrap();
    let called = std::cell::Cell::new(false);
    let result: Result<(), ProjectError> = ProjectCatalog::update(&path, |_| {
        called.set(true);
        Ok(())
    });
    assert!(result.is_err());
    assert!(!called.get());
    assert_eq!(std::fs::read(&path).unwrap(), b"not-json");
    std::fs::write(&path, &before).unwrap();

    let startup_root = std::fs::canonicalize(&startup).unwrap();
    ProjectCatalog::update(&path, |catalog| {
        catalog.rename(DEFAULT_PROJECT_ID, "Startup", Some(startup_root.clone()))
    })
    .unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "a startup label edit does not rewrite the catalog document"
    );
    assert_eq!(
        ProjectCatalog::load(&path)
            .unwrap()
            .unwrap()
            .startup_name(&startup_root),
        Some("Startup")
    );

    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock)
        .unwrap();
    held.try_lock().unwrap();
    let started = Instant::now();
    let busy_called = std::cell::Cell::new(false);
    let busy: Result<(), ProjectError> = ProjectCatalog::update(&path, |_| {
        busy_called.set(true);
        Ok(())
    });
    assert!(
        matches!(busy, Err(ref error) if error.kind() == ProjectErrorKind::Io && error.message() == "project list is busy"),
        "{busy:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!busy_called.get());
    drop(held);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn concurrent_updates_merge_without_losing_or_duplicating_projects() {
    use std::sync::{Arc, Barrier};

    let root = temp_directory("race");
    let path = root.join("projects.json");
    let count = 6usize;
    let mut dirs = Vec::new();
    for index in 0..count {
        let directory = root.join(format!("dir-{index}"));
        std::fs::create_dir_all(&directory).unwrap();
        dirs.push(directory);
    }
    let barrier = Arc::new(Barrier::new(count));
    let mut handles = Vec::new();
    for (index, directory) in dirs.iter().cloned().enumerate() {
        let path = path.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            ProjectCatalog::update(&path, |catalog| {
                std::thread::sleep(Duration::from_millis(25));
                catalog.add(&format!("Dir {index}"), &directory)
            })
        }));
    }
    let mut ids = std::collections::BTreeSet::new();
    for handle in handles {
        let project = handle.join().unwrap().unwrap();
        assert!(ids.insert(project.id.clone()), "duplicate {}", project.id);
    }
    let loaded = ProjectCatalog::load(&path).unwrap().unwrap();
    assert_eq!(loaded.projects().len(), count);
    for directory in &dirs {
        let canonical = std::fs::canonicalize(directory).unwrap();
        assert_eq!(
            loaded
                .projects()
                .iter()
                .filter(|project| project.path == canonical)
                .count(),
            1
        );
    }

    let same = root.join("same");
    std::fs::create_dir_all(&same).unwrap();
    let same_path = same.join("projects.json");
    let shared_directory = same.join("workspace");
    std::fs::create_dir_all(&shared_directory).unwrap();
    let barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let path = same_path.clone();
        let directory = shared_directory.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            ProjectCatalog::update(&path, |catalog| {
                std::thread::sleep(Duration::from_millis(20));
                catalog.add("Workspace", &directory)
            })
        }));
    }
    let mut winners = 0;
    let mut conflicts = 0;
    for handle in handles {
        match handle.join().unwrap() {
            Ok(_) => winners += 1,
            Err(error) => {
                assert_eq!(error.kind(), ProjectErrorKind::Conflict);
                conflicts += 1;
            }
        }
    }
    assert_eq!((winners, conflicts), (1, 3));
    assert_eq!(
        ProjectCatalog::load(&same_path)
            .unwrap()
            .unwrap()
            .projects()
            .len(),
        1
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn catalog_keeps_the_32_project_cap() {
    let root = temp_directory("cap");
    let canonical_root = std::fs::canonicalize(&root).unwrap();
    let mut dirs = Vec::new();
    for index in 1..=MAX_PROJECTS + 1 {
        let directory = canonical_root.join(format!("p-{index}"));
        std::fs::create_dir_all(&directory).unwrap();
        dirs.push(directory);
    }
    let mut catalog = ProjectCatalog::default();
    for (index, directory) in dirs.iter().take(MAX_PROJECTS).enumerate() {
        catalog.add(&format!("P{}", index + 1), directory).unwrap();
    }
    assert_eq!(catalog.projects().len(), MAX_PROJECTS);
    let full = catalog.add("Overflow", &dirs[MAX_PROJECTS]).unwrap_err();
    assert_eq!(full.kind(), ProjectErrorKind::Conflict);
    assert_eq!(full.message(), "project list is full");

    let highest = catalog.projects()[MAX_PROJECTS - 1].clone();
    catalog.remove(&highest.id).unwrap();
    let replacement = catalog.add("Replacement", &dirs[MAX_PROJECTS]).unwrap();
    assert_eq!(replacement.id, "project-33");
    assert_eq!(catalog.projects().len(), MAX_PROJECTS);
    assert_eq!(
        ProjectCatalog::from_json(&catalog.to_json()).unwrap(),
        catalog
    );
    let _ = std::fs::remove_dir_all(root);
}
