use std::{env, process::Command};

fn main() {
    println!("cargo:rerun-if-env-changed=TUNE_TUI_BUILD_COMMIT");

    let commit = env::var("TUNE_TUI_BUILD_COMMIT")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(env::var_os("CARGO_MANIFEST_DIR")?)
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_else(|| "unknown".into());

    println!("cargo:rustc-env=TUNE_TUI_BUILD_COMMIT={commit}");
}
