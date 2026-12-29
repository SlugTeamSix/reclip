//! Local comparison using the same export path as the gallery. Pass one MP4
//! and optionally a directory to keep the results. No filenames in the table.
//! Add --codecs to try optional formats. Use --codecs alone to check support.
use std::{
    env,
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{Result, bail, ensure};
use reclip_media::{ExportOptions, Info, Quality, export, optional_encoders, probe};

fn row(mode: &str, info: &Info, elapsed_ms: u128) {
    println!(
        "{mode}\t{}\t{}\t{:.2}\t{}\t{}\t{}\t{elapsed_ms}",
        info.width,
        info.height,
        info.fps,
        info.duration_ms,
        info.has_audio(),
        info.bytes
    );
}

fn run(
    source: &Path,
    info: &Info,
    output: &Path,
    mode: &str,
    options: ExportOptions,
) -> Result<()> {
    let begin = Instant::now();
    let path = export(
        source,
        &output.join(mode),
        0,
        info.duration_ms,
        options,
        |_| {},
    )?;
    let elapsed = begin.elapsed();
    let result = probe(&path)?;
    row(mode, &result, elapsed.as_millis());
    Ok(())
}

fn main() -> Result<()> {
    let mut codecs = false;
    let mut args = env::args_os().skip(1).filter(|arg| {
        if arg == "--codecs" {
            codecs = true;
            return false;
        }
        true
    });
    let source = args.next().map(PathBuf::from);
    let output = args.next().map(PathBuf::from);
    ensure!(
        args.next().is_none(),
        "Expected one source and an optional output directory"
    );
    let mut modes = vec![
        ("compact", Quality::Compact),
        ("10mb", Quality::Fit10),
        ("20mb", Quality::Fit20),
    ];
    if codecs {
        let support = optional_encoders();
        for (mode, quality, status) in [
            ("hevc", Quality::Hevc, support.hevc),
            ("av1", Quality::Av1, support.av1),
        ] {
            match status {
                Ok(()) if source.is_none() => println!("{mode}\tavailable"),
                Ok(()) => modes.push((mode, quality)),
                Err(reason) => eprintln!("{mode} skipped. {reason}"),
            }
        }
        if source.is_none() {
            return Ok(());
        }
    }
    let Some(source) = source else {
        bail!("Usage: compare [--codecs] <source.mp4> [output directory]");
    };
    let scratch;
    let dest = if let Some(dir) = &output {
        dir.as_path()
    } else {
        scratch = tempfile::tempdir()?;
        scratch.path()
    };
    let input = probe(&source)?;
    println!("mode\twidth\theight\tfps\tduration_ms\taudio\tbytes\texport_ms");
    row("original", &input, 0);
    let mut failures = 0;
    for (mode, quality) in modes {
        let options = ExportOptions::from(quality);
        let detail = options.detail_variant(&input, 0, input.duration_ms);
        for setting in std::iter::once(options).chain(detail) {
            let name = if setting.prefer_detail {
                format!("{mode}-detail")
            } else {
                mode.to_string()
            };
            if let Err(e) = run(&source, &input, dest, &name, setting) {
                eprintln!("{name} failed. {e:#}");
                failures += 1;
            }
        }
    }
    ensure!(failures == 0, "{failures} export(s) could not be completed");
    Ok(())
}
