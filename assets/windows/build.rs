//! Shared resources for the two desktop executables.
use std::{env, path::Path};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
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
