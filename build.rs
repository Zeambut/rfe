use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/rfe.rc");
    println!("cargo:rerun-if-changed=assets/rfe.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc_file = manifest_dir.join("assets").join("rfe.rc");
    let res_file = out_dir.join("rfe.res");

    let rc_tool = env::var("RC").unwrap_or_else(|_| "llvm-rc".to_string());
    let status = Command::new(&rc_tool)
        .arg("/fo")
        .arg(&res_file)
        .arg(&rc_file)
        .status()
        .unwrap_or_else(|e| panic!("failed to run {}: {}", rc_tool, e));

    assert!(status.success(), "{} failed to compile {:?}", rc_tool, rc_file);
    println!("cargo:rustc-link-arg={}", res_file.display());
}
