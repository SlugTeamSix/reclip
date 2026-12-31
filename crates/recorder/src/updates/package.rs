//! A release's setup program and the small signed file that describes it.
//! Only the holder of the private key can make one that Reclip accepts, so a
//! hijacked download or GitHub account can't install anything.
use std::{
    fmt,
    fs::File,
    io::{self, Read},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    ptr::{null, null_mut},
};

use reclip_core::updates::Release;
use serde::{Deserialize, Serialize};
use windows_sys::Win32::Security::Cryptography::*;

pub const MANIFEST: &str = "reclip-update.txt";
pub const SETUP: &str = "Reclip-Setup.exe";
pub const MAX_MANIFEST: u64 = 4096;
/// Release.ps1 asks the new recorder whether users' copies would accept it.
pub const CHECK: &str = "--check-update-file";
const MAX_SETUP: u64 = 256 * 1024 * 1024;

/// The two 32 byte halves of a P-256 point in hexadecimal. A build for
/// testing uses its own key. Release.ps1 never makes one of those.
const PUBLIC_KEY: &str = match option_env!("RECLIP_TEST_KEY") {
    Some(key) => key,
    None => include_str!("../../../../packaging/update-key.txt"),
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Problem {
    Offline,
    /// The release has no setup program or no signed description of it.
    Missing,
    Untrusted,
    Disk(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Problem::Offline => {
                f.write_str("Couldn't download the update. Check your connection and try again.")
            }
            Problem::Missing => {
                f.write_str("This release can't be installed from here. Get it from GitHub.")
            }
            Problem::Untrusted => f.write_str(
                "The download failed Reclip's security check, so nothing was installed.",
            ),
            Problem::Disk(error) => write!(f, "Couldn't store the update. {error}"),
        }
    }
}

impl std::error::Error for Problem {}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        Problem::Disk(error.to_string())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Package {
    pub size: u64,
    sha256: [u8; 32],
}

impl Package {
    /// Check the signature before looking at anything else. The version has to
    /// match too, or an older signed release could stand in for this one.
    pub fn read(bytes: &[u8], release: &Release) -> Result<Self, Problem> {
        Self::read_signed(bytes, release, PUBLIC_KEY.trim_end())
    }

    fn read_signed(bytes: &[u8], release: &Release, key: &str) -> Result<Self, Problem> {
        let parse = || {
            let text = std::str::from_utf8(bytes).ok()?;
            let end = text.find("\nsignature ")? + 1;
            let (signed, signature) = text.split_at(end);
            let signature: [u8; 64] =
                hex(signature.strip_prefix("signature ")?.strip_suffix('\n')?)?;
            if !verify(signed.as_bytes(), &signature, &hex(key)?) {
                return None;
            }
            let mut lines = signed.lines();
            let mut field = |name: &str| lines.next()?.strip_prefix(name)?.strip_prefix(' ');
            if field("reclip-update")? != "1"
                || Release::parse(field("version")?)?.version() != release.version()
                || field("file")? != SETUP
            {
                return None;
            }
            let size = field("size")?.parse().ok()?;
            let sha256 = hex(field("sha256")?)?;
            (lines.next().is_none() && (1..=MAX_SETUP).contains(&size))
                .then_some(Self { size, sha256 })
        };
        parse().ok_or(Problem::Untrusted)
    }

    pub fn matches(&self, size: u64, sha256: [u8; 32]) -> bool {
        self.size == size && self.sha256 == sha256
    }

    /// Open the setup program and check all of it. Nothing can change or
    /// replace the file while the result is held, but it can still be run.
    pub fn open(&self, path: &Path) -> Result<File, Problem> {
        const FILE_SHARE_READ: u32 = 1;
        let mut file = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 256 * 1024];
        let mut size = 0;
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            size += count as u64;
            hash.update(&buffer[..count]);
        }
        if self.matches(size, hash.finish()) {
            Ok(file)
        } else {
            Err(Problem::Untrusted)
        }
    }
}

pub fn check(folder: &Path) {
    let release = Release::installed();
    match stored(folder, &release).and_then(|package| package.open(&folder.join(SETUP))) {
        Ok(_) => println!("accepted"),
        Err(problem) => println!("rejected. {problem}"),
    }
}

/// The description stored beside a setup program that has been downloaded.
pub fn stored(folder: &Path, release: &Release) -> Result<Package, Problem> {
    let mut bytes = Vec::new();
    File::open(folder.join(MANIFEST))?
        .take(MAX_MANIFEST)
        .read_to_end(&mut bytes)?;
    Package::read(&bytes, release)
}

fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; N];
    for (byte, digits) in bytes.iter_mut().zip(text.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
    }
    Some(bytes)
}

/// Windows' own SHA-256, so Reclip needs no cryptography library.
pub struct Sha256 {
    handle: BCRYPT_HASH_HANDLE,
    failed: bool,
}

impl Sha256 {
    pub fn new() -> Self {
        let mut handle = null_mut();
        // SAFETY: Windows allocates the hash object and returns one handle.
        let status = unsafe {
            BCryptCreateHash(
                BCRYPT_SHA256_ALG_HANDLE,
                &mut handle,
                null_mut(),
                0,
                null(),
                0,
                0,
            )
        };
        Self {
            handle,
            failed: status != 0,
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(1 << 20) {
            if !self.failed {
                // SAFETY: The handle is live and the length matches the slice.
                let status =
                    unsafe { BCryptHashData(self.handle, part.as_ptr(), part.len() as u32, 0) };
                self.failed = status != 0;
            }
        }
    }

    /// All zeros after a failure, which no signed description contains.
    pub fn finish(mut self) -> [u8; 32] {
        let mut digest = [0; 32];
        if !self.failed {
            // SAFETY: The output has the exact size of a SHA-256 digest.
            let status = unsafe {
                BCryptFinishHash(self.handle, digest.as_mut_ptr(), digest.len() as u32, 0)
            };
            self.failed = status != 0;
        }
        if self.failed { [0; 32] } else { digest }
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: This is the only owner of the handle.
            unsafe { BCryptDestroyHash(self.handle) };
        }
    }
}

/// ECDSA with P-256 and SHA-256.
fn verify(message: &[u8], signature: &[u8; 64], key: &[u8; 64]) -> bool {
    let mut hash = Sha256::new();
    hash.update(message);
    if hash.failed {
        return false;
    }
    let digest = hash.finish();
    let mut blob = Vec::with_capacity(72);
    blob.extend_from_slice(&BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
    blob.extend_from_slice(&32u32.to_le_bytes());
    blob.extend_from_slice(key);
    let mut handle = null_mut();
    // SAFETY: The blob holds the documented header and point. The key handle
    // is only used after a successful import and is destroyed once.
    unsafe {
        if BCryptImportKeyPair(
            BCRYPT_ECDSA_P256_ALG_HANDLE,
            null_mut(),
            BCRYPT_ECCPUBLIC_BLOB,
            &mut handle,
            blob.as_ptr(),
            blob.len() as u32,
            0,
        ) != 0
        {
            return false;
        }
        let status = BCryptVerifySignature(
            handle,
            null(),
            digest.as_ptr(),
            digest.len() as u32,
            signature.as_ptr(),
            signature.len() as u32,
            0,
        );
        BCryptDestroyKey(handle);
        status == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with a throwaway key by the same calls that Release.ps1 uses.
    const KEY: &str = include_str!("testdata/key.txt");
    const SIGNED: &str = include_str!("testdata/reclip-update.txt");

    fn read(text: &str, tag: &str) -> Result<Package, Problem> {
        let (text, key) = (text.replace('\r', ""), KEY.trim_end());
        Package::read_signed(text.as_bytes(), &Release::parse(tag).unwrap(), key)
    }

    #[test]
    fn windows_hashes_the_standard_test_vector() {
        let mut hash = Sha256::new();
        hash.update(b"a");
        hash.update(b"bc");
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(Some(hash.finish()), hex(expected));
    }

    #[test]
    fn a_signed_package_matches_only_its_own_file_and_version() {
        let package = read(SIGNED, "v1.2.3").unwrap();
        assert_eq!(package.size, 3);
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(SETUP);
        std::fs::write(&path, b"abc").unwrap();
        let held = package.open(&path).unwrap();
        // Readable, but locked against changes until it is released.
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        assert!(std::fs::write(&path, b"abd").is_err());
        drop(held);
        for other in [&b"abd"[..], b"ab", b"abcd", b""] {
            std::fs::write(&path, other).unwrap();
            assert_eq!(package.open(&path).unwrap_err(), Problem::Untrusted);
        }
        // An older signed release can't pose as a newer one.
        assert_eq!(read(SIGNED, "v1.2.4"), Err(Problem::Untrusted));
        assert!(read(SIGNED, "1.2.3").is_ok());
    }

    #[test]
    fn any_change_to_a_package_or_its_key_is_rejected() {
        let signed = SIGNED.replace('\r', "");
        for (index, byte) in signed.bytes().enumerate() {
            let mut changed = signed.clone().into_bytes();
            changed[index] = if byte == b'1' { b'2' } else { b'1' };
            let text = String::from_utf8(changed).unwrap();
            assert!(read(&text, "v1.2.3").is_err(), "byte {index}");
        }
        for text in [
            String::new(),
            signed.replace("signature ", ""),
            format!("{signed}\n"),
            format!("{signed}size 4\n"),
            format!("size 4\n{signed}"),
        ] {
            assert_eq!(read(&text, "v1.2.3"), Err(Problem::Untrusted));
        }
        // The key that ships is valid and a different one.
        let shipped = include_str!("../../../../packaging/update-key.txt").trim_end();
        assert!(hex::<64>(shipped).is_some());
        let release = Release::parse("v1.2.3").unwrap();
        assert!(Package::read_signed(signed.as_bytes(), &release, shipped).is_err());
    }
}
