use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var_os("CARGO_FEATURE_WEB").is_none() {
        return;
    }
    println!("cargo:rerun-if-env-changed=NXA_ESBUILD");
    let mut web = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web");
    if let Some(esbuild) = env::var_os("NXA_ESBUILD") {
        let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
        println!("cargo:rerun-if-changed=web/index.html");
        let html =
            std::fs::read_to_string(web.join("index.html")).expect("could not read Web index");
        let trimmed: String = html
            .lines()
            .map(str::trim_start)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(output.join("index.html"), trimmed)
            .expect("could not write packaged Web index");
        for file in ["app.js", "app.css", "i18n.mjs", "zh-CN.mjs"] {
            println!("cargo:rerun-if-changed=web/{file}");
            let status = Command::new(&esbuild)
                .arg(web.join(file))
                .args(["--minify", "--charset=utf8", "--target=safari16"])
                .arg(format!("--outfile={}", output.join(file).display()))
                .status()
                .expect("could not run esbuild for packaged Web assets");
            assert!(status.success(), "failed to minify {file}");
        }
        web = output;
    }
    println!("cargo:rustc-env=NXA_WEB_DIR={}", web.display());
}
