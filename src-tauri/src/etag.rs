//! Checks if a local file matches one already in R2, using its ETag (MD5).

use md5::{Digest, Md5};
use std::fs::File;
use std::io::Read;
use std::path::Path;

const MIB: u64 = 1024 * 1024;
const MB: u64 = 1_000_000;
// Part sizes that common upload tools use.
const PART_SIZES: [u64; 16] = [
    8 * MIB,
    5 * MIB,
    16 * MIB,
    10 * MIB,
    15 * MIB,
    20 * MIB,
    25 * MIB,
    32 * MIB,
    50 * MIB,
    64 * MIB,
    100 * MIB,
    128 * MIB,
    256 * MIB,
    5 * MB,
    50 * MB,
    100 * MB,
];
const MAX_GUESSES: usize = 4;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Verdict {
    Same,
    Different,
    Unknown,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn md5_hex(bytes: &[u8]) -> String {
    hex(&Md5::digest(bytes))
}

fn is_md5(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_full(file: &mut File, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        let read = file.read(&mut buffer[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(filled)
}

/// MD5 of the whole file, or of its parts for multipart uploads.
fn hash_file(path: &Path, part_size: Option<u64>) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; MIB as usize];
    let Some(part_size) = part_size else {
        let mut whole = Md5::new();
        loop {
            let read = read_full(&mut file, &mut buffer)?;
            if read == 0 {
                return Ok(hex(&whole.finalize()));
            }
            whole.update(&buffer[..read]);
        }
    };

    let mut digests = Md5::new();
    let mut parts = 0u64;
    loop {
        let mut part = Md5::new();
        let mut left = part_size;
        while left > 0 {
            let want = left.min(buffer.len() as u64) as usize;
            let read = read_full(&mut file, &mut buffer[..want])?;
            if read == 0 {
                break;
            }
            part.update(&buffer[..read]);
            left -= read as u64;
        }
        if left == part_size {
            break;
        }
        digests.update(part.finalize());
        parts += 1;
    }
    Ok(format!("{}-{parts}", hex(&digests.finalize())))
}

/// Compares a local file with a remote ETag.
pub fn compare(path: &Path, size: u64, etag: &str, own_part_size: u64) -> std::io::Result<Verdict> {
    let etag = etag.trim_matches('"').to_ascii_lowercase();
    let Some((digest, count)) = etag.split_once('-') else {
        if !is_md5(&etag) {
            return Ok(Verdict::Unknown);
        }
        return Ok(if hash_file(path, None)? == etag {
            Verdict::Same
        } else {
            Verdict::Different
        });
    };
    let Ok(count) = count.parse::<u64>() else {
        return Ok(Verdict::Unknown);
    };
    if !is_md5(digest) || size == 0 {
        return Ok(Verdict::Unknown);
    }

    let mut guesses = vec![own_part_size];
    guesses.extend(PART_SIZES.iter().copied().filter(|p| *p != own_part_size));
    guesses.retain(|part| size.div_ceil(*part) == count);
    guesses.truncate(if count == 1 { 1 } else { MAX_GUESSES });
    for part in guesses {
        if hash_file(path, Some(part))? == etag {
            return Ok(Verdict::Same);
        }
    }
    Ok(Verdict::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("r2-etag-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn single_part_etag_is_the_plain_md5() {
        let path = temp("single", b"hello");
        let etag = "\"5d41402abc4b2a76b9719d911017c592\"";
        assert_eq!(compare(&path, 5, etag, 8 * MIB).unwrap(), Verdict::Same);
        std::fs::write(&path, b"jello").unwrap();
        assert_eq!(compare(&path, 5, etag, 8 * MIB).unwrap(), Verdict::Different);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn multipart_etag_is_matched_for_our_and_other_part_sizes() {
        let bytes: Vec<u8> = (0..12 * MIB as u32).map(|i| (i % 251) as u8).collect();
        let path = temp("multi", &bytes);
        for part in [8 * MIB, 5 * MIB] {
            let mut digests = Vec::new();
            let mut count = 0;
            for chunk in bytes.chunks(part as usize) {
                digests.extend_from_slice(&Md5::digest(chunk));
                count += 1;
            }
            let etag = format!("{}-{count}", md5_hex(&digests));
            assert_eq!(compare(&path, bytes.len() as u64, &etag, 8 * MIB).unwrap(), Verdict::Same);
        }
        let other = format!("{}-2", md5_hex(b"other"));
        assert_eq!(compare(&path, bytes.len() as u64, &other, 8 * MIB).unwrap(), Verdict::Unknown);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn unreadable_etags_are_unknown() {
        let path = temp("odd", b"x");
        assert_eq!(compare(&path, 1, "", 8 * MIB).unwrap(), Verdict::Unknown);
        assert_eq!(compare(&path, 1, "abc-x", 8 * MIB).unwrap(), Verdict::Unknown);
        std::fs::remove_file(&path).unwrap();
    }
}
