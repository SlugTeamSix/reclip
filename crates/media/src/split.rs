//! A Reclip mix and its game stem are both stereo AAC. Validate the recorder's
//! track IDs, order, default and labels before a native decoder selects by
//! index. Only inspect marked recordings. Never read a sample or index table.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    ops::Range,
};

use anyhow::{Context, Result, bail, ensure};

pub(super) type Atom = ([u8; 4], Range<u64>);

pub(super) fn prefix<const N: usize>(file: &mut File, span: &Range<u64>) -> Result<[u8; N]> {
    ensure!(span.end - span.start >= N as u64, "Truncated MP4 header");
    file.seek(SeekFrom::Start(span.start))?;
    let mut bytes = [0; N];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

// Only descend into moov, its traks and their mdias. Limit each
// list independently so malformed input cannot trigger unbounded work.
pub(super) fn children(file: &mut File, mut span: Range<u64>) -> Result<Vec<Atom>> {
    let mut atoms = Vec::new();
    while span.start < span.end {
        ensure!(atoms.len() < 64, "Too many MP4 boxes");
        let header = prefix::<8>(file, &span)?;
        let size = u32::from_be_bytes(header[..4].try_into()?);
        let (size, header_len) = match size {
            1 => {
                let extended = prefix(file, &(span.start + 8..span.end))?;
                (u64::from_be_bytes(extended), 16)
            }
            _ => (u64::from(size), 8),
        };
        ensure!(
            (header_len..=span.end - span.start).contains(&size),
            "Invalid MP4 box size"
        );
        let end = span.start + size;
        atoms.push((header[4..].try_into()?, span.start + header_len..end));
        span.start = end;
    }
    Ok(atoms)
}

pub(super) fn one(atoms: &[Atom], kind: &[u8; 4]) -> Result<Range<u64>> {
    let mut matches = atoms.iter().filter(|(name, _)| name == kind);
    let (_, span) = matches.next().context("Missing MP4 header")?;
    ensure!(matches.next().is_none(), "Duplicate MP4 header");
    Ok(span.clone())
}

/// Expect one video followed by the first `tracks` of these labels.
pub(super) fn verify_roles(file: &mut File, marker_start: u64, tracks: usize) -> Result<()> {
    const LABELS: [&[u8]; 4] = [b"Reclip Mix\0", b"Game\0", b"Microphone\0", b"Apps\0"];
    let labels = &LABELS[..tracks];
    let top = children(file, 0..marker_start)?;
    let movie = children(file, one(&top, b"moov")?)?;
    let mut tracks = movie.iter().filter(|(kind, _)| kind == b"trak");
    let mut video_id = 0;
    for index in 0..=labels.len() {
        let (_, track) = tracks.next().context("Missing Reclip track")?;
        let parts = children(file, track.clone())?;
        let header = prefix::<24>(file, &one(&parts, b"tkhd")?)?;
        let offset = match header[0] {
            0 => 12,
            1 => 20,
            _ => bail!("Invalid MP4 track header version"),
        };
        let id = u32::from_be_bytes(header[offset..offset + 4].try_into()?);
        let media = children(file, one(&parts, b"mdia")?)?;
        let handler = one(&media, b"hdlr")?;
        let description = prefix::<24>(file, &handler)?;
        if index == 0 {
            ensure!(
                id > 0 && &description[8..12] == b"vide",
                "Expected video first"
            );
            video_id = id;
            continue;
        }
        let expected = labels[index - 1];
        ensure!(
            video_id.checked_add(index as u32) == Some(id)
                && (header[3] & 1 != 0) == (index == 1)
                && &description[8..12] == b"soun"
                && handler.end - handler.start == 24 + expected.len() as u64,
            "Unexpected Reclip audio track order or type"
        );
        // prefix left the cursor at the NUL-terminated handler name.
        let mut name = [0; 11];
        file.read_exact(&mut name[..expected.len()])?;
        ensure!(
            &name[..expected.len()] == expected,
            "Unexpected Reclip audio label"
        );
    }
    ensure!(tracks.next().is_none(), "Unexpected extra Reclip track");
    Ok(())
}

#[test]
fn bounded_mp4_headers_handle_extended_sizes_and_reject_invalid_regions() -> Result<()> {
    use std::io::Write;

    let scan = |bytes: &[u8]| -> Result<Vec<Atom>> {
        let mut file = tempfile::tempfile()?;
        file.write_all(bytes)?;
        children(&mut file, 0..bytes.len() as u64)
    };
    let wide = b"\0\0\0\x01mdat\0\0\0\0\0\0\0\x14abcd";
    assert_eq!(scan(wide)?, vec![(*b"mdat", 16..20)]);
    for truncated in 1..wide.len() {
        assert!(scan(&wide[..truncated]).is_err());
    }
    assert!(scan(b"\0\0\0\0moov").is_err());
    assert!(scan(b"\0\0\0\x04hdlr").is_err());
    assert!(scan(b"\0\0\0\x01mdat\xff\xff\xff\xff\xff\xff\xff\xff").is_err());
    let duplicate = scan(&b"\0\0\0\x08tkhd".repeat(2))?;
    assert!(one(&duplicate, b"tkhd").is_err());
    assert!(scan(&b"\0\0\0\x08free".repeat(65)).is_err());
    Ok(())
}
