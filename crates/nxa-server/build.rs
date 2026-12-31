use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var_os("CARGO_FEATURE_WEB").is_none() {
        return;
    }
    println!("cargo:rerun-if-env-changed=NXA_ESBUILD");
    let mut web = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web");
    if let Some(esbuild) = env::var_os("NXA_ESBUILD") {
        let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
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
