//! Shared resources for the two desktop executables.
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// Cargo supplies both executables' version. Keep the full SemVer string for
/// Explorer and use the preview number as the fourth 16-bit resource field.
fn version_header(recorder: bool) -> PathBuf {
    let part = |key| {
        env::var(key)
            .unwrap()
            .parse::<u16>()
            .expect("Windows version field")
    };
    let (major, minor, patch) = (
        part("CARGO_PKG_VERSION_MAJOR"),
        part("CARGO_PKG_VERSION_MINOR"),
        part("CARGO_PKG_VERSION_PATCH"),
    );
    let pre = env::var("CARGO_PKG_VERSION_PRE").unwrap();
    let build = pre
        .rsplit('.')
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let (name, description) = if recorder {
        ("reclip.exe", "Reclip recorder")
    } else {
        ("reclip-gallery.exe", "Reclip gallery")
    };
    let flags = if pre.is_empty() { 0 } else { 2 }; // VS_FF_PRERELEASE
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let header = format!(
        r#"#define RECLIP_VERSION "{version}\0"
#define RECLIP_NUMERIC {major},{minor},{patch},{build}
#define RECLIP_FLAGS {flags}
#define RECLIP_FILENAME "{name}\0"
#define RECLIP_DESCRIPTION "{description}\0"
"#
    );
    fs::write(output.join("reclip-version.h"), header).expect("write Windows version header");
    output
}

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // Load the media platform after the N edition check and WinHTTP only
    // when the user actually needs release information. The gallery uses
    // neither of these import thunks.
    let recorder = env::var("CARGO_PKG_NAME").as_deref() == Ok("reclip-recorder");
    if recorder {
        let prefix = match env::var("CARGO_CFG_TARGET_ENV").as_deref() {
            Ok("msvc") => {
                println!("cargo:rustc-link-lib=delayimp");
                Some("/DELAYLOAD:")
            }
            Ok("gnu") => Some("-Wl,--delayload="),
            _ => None,
        };
        if let Some(prefix) = prefix {
            for dll in ["mfplat.dll", "winhttp.dll"] {
                println!("cargo:rustc-link-arg-bin=reclip={prefix}{dll}");
            }
        }
    }
    let resources = Path::new("../../assets/windows");
    println!("cargo:rerun-if-changed={}", resources.display());
    let include = version_header(recorder);
    embed_resource::compile(
        resources.join("reclip.rc"),
        embed_resource::ParamsIncludeDirs([resources, include.as_path()]),
    )
    .manifest_required()
    .expect("compile Windows icons, version and manifest");
}
