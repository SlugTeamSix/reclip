//! Bookmarks from a full recording. Reclip stores them as the chapter list that
//! common players already show, so they stay with the file when it is moved.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use anyhow::{Result, ensure};

use crate::split::{children, one};

/// 255 entries with the longest names.
const LIMIT: u64 = 9 + 255 * (9 + 255);

/// Times in milliseconds, in order. A file without any has an empty list.
pub fn bookmarks(path: &Path) -> Result<Vec<u64>> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let top = children(&mut file, 0..length)?;
    let movie = children(&mut file, one(&top, b"moov")?)?;
    let Ok(user) = one(&movie, b"udta") else {
        return Ok(Vec::new());
    };
    let user = children(&mut file, user)?;
    let Ok(list) = one(&user, b"chpl") else {
        return Ok(Vec::new());
    };
    ensure!(
        list.end - list.start <= LIMIT,
        "The chapter list is too long"
    );
    file.seek(SeekFrom::Start(list.start))?;
    let mut bytes = vec![0; (list.end - list.start) as usize];
    file.read_exact(&mut bytes)?;
    Ok(parse(&bytes))
}

fn parse(bytes: &[u8]) -> Vec<u64> {
    let mut times = Vec::new();
    let Some((&[version, _, _, _, _, _, _, _, count], mut rest)) = bytes.split_first_chunk::<9>()
    else {
        return times;
    };
    if version != 1 {
        return times;
    }
    for _ in 0..count {
        let Some((time, after)) = rest.split_first_chunk::<8>() else {
            break;
        };
        let Some((&name, after)) = after.split_first() else {
            break;
        };
        let Some(after) = after.get(usize::from(name)..) else {
            break;
        };
        times.push(u64::from_be_bytes(*time) / 10_000);
        rest = after;
    }
    times.sort_unstable();
    times
}

#[test]
fn a_damaged_chapter_list_keeps_what_is_readable() {
    let mut list = vec![1, 0, 0, 0, 0, 0, 0, 0, 3];
    for (time, name) in [(12_340_000_u64, "One"), (10_000, "")] {
        list.extend(time.to_be_bytes());
        list.push(name.len() as u8);
        list.extend(name.as_bytes());
    }
    assert_eq!(parse(&list), [1, 1_234]);
    for cut in 0..list.len() {
        assert!(parse(&list[..cut]).len() <= 2);
    }
    list[0] = 0;
    assert!(parse(&list).is_empty());
}
