//! Shared resources for the two desktop executables.
use std::{env, path::Path};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // A hard import would stop the loader before the recorder can explain
    // how to enable Windows media on an N edition. The gallery has no direct
    // MFPlat imports. Delay-load only in the recorder binary.
    if env::var("CARGO_PKG_NAME").as_deref() == Ok("reclip-recorder") {
        match env::var("CARGO_CFG_TARGET_ENV").as_deref() {
            Ok("msvc") => {
                println!("cargo:rustc-link-lib=delayimp");
                println!("cargo:rustc-link-arg-bin=reclip=/DELAYLOAD:mfplat.dll");
            }
            Ok("gnu") => {
                println!("cargo:rustc-link-arg-bin=reclip=-Wl,--delayload=mfplat.dll");
            }
            _ => {}
        }
    }
    let resources = Path::new("../../assets/windows");
    println!("cargo:rerun-if-changed={}", resources.display());
    embed_resource::compile(
        resources.join("reclip.rc"),
        embed_resource::ParamsIncludeDirs([resources]),
    )
    .manifest_required()
    .expect("compile Windows icon and manifest");
}
