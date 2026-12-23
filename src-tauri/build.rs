#[cfg(windows)]
use sha2::{Digest, Sha256};

fn main() {
    println!(
        "cargo:rustc-env=PROGRAVITY_BUILD_PROFILE={}",
        std::env::var("PROFILE").expect("Cargo profile")
    );
    // `cfg(harness)`: this build has Harness², which needs Windows and its Cargo feature.
    println!("cargo:rustc-check-cfg=cfg(harness)");
    let windows = std::env::var_os("CARGO_CFG_WINDOWS").is_some();
    if windows && std::env::var_os("CARGO_FEATURE_HARNESS").is_some() {
        println!("cargo:rustc-cfg=harness");
    }
    if windows {
        verify_windows_cloudflared();
    }
    tauri_build::build()
}

#[cfg(windows)]
fn verify_windows_cloudflared() {
    const PIN: &str = "assets/cloudflared.json";
    const BINARY: &str = "assets/cloudflared.exe";
    println!("cargo:rerun-if-changed={PIN}");
    println!("cargo:rerun-if-changed={BINARY}");
    assert_eq!(
        std::env::var("TARGET").as_deref(),
        Ok("x86_64-pc-windows-msvc"),
        "The bundled cloudflared supports the Windows x64 release target"
    );
    let pin: serde_json::Value = serde_json::from_str(include_str!("assets/cloudflared.json"))
        .expect("Invalid cloudflared pin");
    let bytes = std::fs::read(BINARY).expect("Run node scripts/fetch-cloudflared.mjs first");
    let digest: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert!(
        pin["sha256"].as_str() == Some(digest.as_str()),
        "cloudflared SHA-256 mismatch. Remove the invalid asset and run node scripts/fetch-cloudflared.mjs"
    );
}

#[cfg(not(windows))]
fn verify_windows_cloudflared() {}
