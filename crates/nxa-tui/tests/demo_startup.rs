#[test]
fn removed_demo_option_is_not_advertised_or_accepted() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_nxa-tui"))
        .arg("--demo")
        .output()
        .expect("run TUI");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("--demo"), "{stderr}");
    assert!(!stderr.contains("Demo support"), "{stderr}");
}
