#!/bin/sh
# Run from the repo root. Only touch a fresh, disposable archive directory.
set -eu
revision=6585d29193254391a862ccc10db1ed6825f1967f
probes="$PWD/scripts/26b"
mkdir -p "$PWD/dist"
work=$(mktemp -d "$PWD/dist/26b.XXXXXX")
echo "Outputs: $work"
git archive "$revision" -o "$work/source.tar"
tar -xf "$work/source.tar" -C "$work"
cd "$work"
export CARGO_NET_OFFLINE=true
cli=crates/nxa-server/src/cli.rs
exec_rs=crates/nxa-tools/src/exec.rs
cp "$cli" original-cli
cp "$exec_rs" original-exec
for variant in base callback modes combined; do
    cp original-exec "$exec_rs"
    : > startup
    case "$variant" in
        callback|combined)
            echo '    let _peer = probe_callback().unwrap_or_else(|_| std::process::exit(2));' >> startup
            ;;
    esac
    case "$variant" in
        modes|combined)
            cat "$probes/modes.rs" >> "$exec_rs"
            cat >> startup <<'EOF'
    if let Ok(mode) = std::env::var("NXA_26B_MODE") {
        if !nxa_tools::SandboxedExecutor::probe_local_mode(&mode) {
            std::process::exit(2);
        }
        eprintln!("fixture passed: {mode}");
    }
EOF
            ;;
    esac
    grep -Fxq 'pub fn run(argv: &[String]) {' original-cli
    sed '/^pub fn run(argv: &\[String\]) {$/r startup
' original-cli > "$cli"
    case "$variant" in
        callback|combined) cat "$probes/callback.rs" >> "$cli" ;;
    esac
    sh scripts/package-macos-dmg.sh "$work/$variant"
    sh scripts/package-macos-dmg.sh "$work/$variant-repeat"
done
