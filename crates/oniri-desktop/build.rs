// Script de build: incrusta icono, metadatos de versión, canal de compilación y commit git.
use std::path::Path;
use std::process::Command;

fn resolve_git_sha() -> String {
    if let Ok(env_sha) = std::env::var("ONIRI_GIT_SHA") {
        let trimmed = env_sha.trim();
        if !trimmed.is_empty() {
            return trimmed.to_lowercase();
        }
    }
    let out = Command::new("git").args(["rev-parse", "HEAD"]).output();
    match out {
        Ok(o) if o.status.success() => {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_lowercase();
            if s.is_empty() {
                "unknown".into()
            } else {
                s
            }
        }
        _ => "unknown".into(),
    }
}

fn main() {
    println!("cargo:rerun-if-changed=assets/oniri.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ONIRI_BUILD_CHANNEL");
    println!("cargo:rerun-if-env-changed=ONIRI_GIT_SHA");

    let git_head = Path::new("../../.git/HEAD");
    if git_head.exists() {
        println!("cargo:rerun-if-changed=../../.git/HEAD");
        if let Ok(head_contents) = std::fs::read_to_string(git_head) {
            if let Some(ref_rel) = head_contents.trim().strip_prefix("ref: ") {
                let ref_path = Path::new("../../.git").join(ref_rel.trim());
                if ref_path.exists() {
                    println!("cargo:rerun-if-changed={}", ref_path.display());
                }
            }
        }
    }

    let channel = match std::env::var("ONIRI_BUILD_CHANNEL") {
        Ok(val) if val.trim().eq_ignore_ascii_case("stable") => "stable",
        _ => "dev",
    };
    let git_sha = resolve_git_sha();
    let short_sha = if git_sha == "unknown" {
        "unknown".to_string()
    } else {
        git_sha.chars().take(7).collect()
    };

    println!("cargo:rustc-env=ONIRI_BUILD_CHANNEL={channel}");
    println!("cargo:rustc-env=ONIRI_GIT_SHA={git_sha}");
    println!("cargo:rustc-env=ONIRI_GIT_SHORT_SHA={short_sha}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.2.0".into());
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/oniri.ico");
        res.set("ProductName", "Oniri");
        res.set("FileDescription", "Oniri — Estudio de Ilustración y Animación 2D");
        res.set("ProductVersion", &ver);
        res.set("FileVersion", &ver);
        if let Err(e) = res.compile() {
            println!("cargo:warning=no se pudo incrustar el icono: {e}");
        }
    }
}
