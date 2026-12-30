#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use nxa_core::{
    ApprovedScope, CallId, CancellationToken, EffectState, ExecutionStatus, M0_REVISION,
    NormalizedArgs, RunId, ToolCall, ToolContext, ToolId, ToolPort, TurnId,
};
use serde_json::{Value, json};

use super::super::SandboxedExecutor;
use super::NativeExecutor;

static NEXT_TREE: AtomicUsize = AtomicUsize::new(0);

struct Tree(PathBuf);

impl Tree {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "nxa-native-exec-{tag}-{}-{}",
            std::process::id(),
            NEXT_TREE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("temp tree");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn call(args: Value) -> ToolCall {
    ToolCall::new(
        RunId::new("run-native").unwrap(),
        TurnId::new("turn-native").unwrap(),
        CallId::new("call-native").unwrap(),
        ToolId::new("host_exec", M0_REVISION).unwrap(),
        NormalizedArgs::new(args.to_string()).unwrap(),
    )
}

fn context(scope: String, output_budget_bytes: usize) -> ToolContext {
    ToolContext::new(
        output_budget_bytes,
        Duration::ZERO,
        false,
        ApprovedScope::new(scope).unwrap(),
    )
    .unwrap()
}

fn directory_scope(path: &Path) -> String {
    let cwd = path.canonicalize().expect("canonical directory");
    nxa_permissions::exec_directory_scope(&cwd).expect("exec scope")
}

#[test]
fn native_executor_runs_in_external_cwd_with_inherited_benign_env_and_exact_scope() {
    let tree = Tree::new("external");
    let root = tree.path().join("workspace");
    let external = tree.path().join("external");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    let external = external.canonicalize().unwrap();
    let executor = NativeExecutor::new(&root).unwrap();
    let scope = directory_scope(&external);
    assert_eq!(
        scope,
        nxa_permissions::exec_directory_scope(&external).unwrap()
    );

    let cwd = executor.execute(
        &call(json!({"argv": ["/bin/sh", "-c", "pwd -P"], "cwd": external.to_str().unwrap()})),
        &context(scope.clone(), 4096),
    );
    assert_eq!(
        cwd.status(),
        ExecutionStatus::Succeeded,
        "{}",
        cwd.content()
    );
    assert_eq!(cwd.content().trim(), external.to_str().unwrap());

    let inherited = executor.execute(
        &call(json!({
            "argv": ["/bin/sh", "-c", r#"test -n "${PATH:-}" && printf inherited"#],
            "cwd": external.to_str().unwrap()
        })),
        &context(scope.clone(), 4096),
    );
    assert_eq!(
        inherited.status(),
        ExecutionStatus::Succeeded,
        "{}",
        inherited.content()
    );
    assert_eq!(inherited.content(), "inherited");

    let wrong_scope = directory_scope(&root);
    let denied = executor.execute(
        &call(json!({"argv": ["/bin/sh", "-c", "exit 0"], "cwd": external.to_str().unwrap()})),
        &context(wrong_scope, 4096),
    );
    assert_eq!(denied.status(), ExecutionStatus::Denied);
    assert_eq!(denied.effect(), EffectState::NotStarted);
}

#[test]
fn native_executor_cancels_running_argv() {
    let tree = Tree::new("cancel");
    let root = tree.path().join("workspace");
    std::fs::create_dir_all(&root).unwrap();
    let executor = NativeExecutor::new(&root).unwrap();
    let scope = directory_scope(&root);
    let token = CancellationToken::new();
    let cancel = token.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        cancel.cancel();
    });
    let context = context(scope, 4096).with_control(token, Instant::now() + Duration::from_secs(5));
    let result = executor.execute(
        &call(json!({"argv": ["/bin/sleep", "5"], "cwd": root.to_str().unwrap()})),
        &context,
    );
    canceller.join().unwrap();
    assert_eq!(result.status(), ExecutionStatus::Cancelled);
    assert_eq!(result.effect(), EffectState::Unknown);
    assert!(result.content().contains("cancelled"));
}

#[test]
fn native_executor_bounds_captured_output() {
    let tree = Tree::new("bounded");
    let root = tree.path().join("workspace");
    std::fs::create_dir_all(&root).unwrap();
    let executor = NativeExecutor::new(&root).unwrap();
    let scope = directory_scope(&root);
    let result = executor.execute(
        &call(json!({
            "argv": [
                "/bin/sh",
                "-c",
                r#"i=0; while [ "$i" -lt 2000 ]; do printf x; i=$((i+1)); done"#
            ],
            "cwd": root.to_str().unwrap()
        })),
        &context(scope, 64),
    );
    assert_eq!(
        result.status(),
        ExecutionStatus::Succeeded,
        "{}",
        result.content()
    );
    assert!(result.is_truncated());
    assert!(result.content().contains("[output truncated]"));
    assert!(
        result
            .content()
            .bytes()
            .filter(|byte| *byte == b'x')
            .count()
            <= 64
    );
}

#[test]
fn sandbox_development_refuses_a_mismatched_external_write_grant() {
    let tree = Tree::new("sandbox");
    let root = tree.path().join("workspace");
    let external = tree.path().join("external");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    let external = external.canonicalize().unwrap();
    let executor = SandboxedExecutor::development(&root).unwrap();
    let result = executor.execute(
        &call(json!({
            "argv": ["/bin/sh", "-c", "exit 0"],
            "write_dir": external
        })),
        &context(nxa_permissions::exec_workspace_scope().to_owned(), 4096),
    );
    assert_eq!(result.status(), ExecutionStatus::Denied);
    assert_eq!(result.effect(), EffectState::NotStarted);
}
