use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// How much of the file start is hashed; enough to tell books apart cheaply.
const HEAD_LEN: u64 = 64 * 1024;

/// Identifies a book for its saved reading position.
///
/// Books are identified by content (size + hash of their start), so the
/// position survives moving or renaming the file.
pub fn fingerprint(path: &Path) -> io::Result<String> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut head = Vec::new();
    file.take(HEAD_LEN).read_to_end(&mut head)?;
    let hash = Sha256::digest(&head);
    let hex: String = hash[..12].iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{size:x}-{hex}"))
}

/// Whether an id from elsewhere (a cloud) is made only of a fingerprint's
/// characters, so it is safe in a file name.
pub fn looks_like_one(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// The SHA-256 of bytes already in memory.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The file's full SHA-256, streamed: the fingerprint above covers only the
/// head, so this proves the bytes the cloud keeps.
pub fn full_sha256(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn full_sha256_matches_the_known_vector() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.epub");
        fs::write(&a, b"abc").unwrap();
        assert_eq!(
            full_sha256(&a).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn same_content_same_fingerprint_regardless_of_name() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.epub");
        let b = dir.path().join("renamed.epub");
        fs::write(&a, b"book content").unwrap();
        fs::write(&b, b"book content").unwrap();
        assert_eq!(fingerprint(&a).unwrap(), fingerprint(&b).unwrap());
    }

    #[test]
    fn different_content_different_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.epub");
        let b = dir.path().join("b.epub");
        fs::write(&a, b"book one").unwrap();
        fs::write(&b, b"book two").unwrap();
        assert_ne!(fingerprint(&a).unwrap(), fingerprint(&b).unwrap());
    }

    #[test]
    fn size_distinguishes_books_with_equal_heads() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.epub");
        let b = dir.path().join("b.epub");
        let head = vec![7u8; HEAD_LEN as usize];
        fs::write(&a, [head.as_slice(), b"x"].concat()).unwrap();
        fs::write(&b, [head.as_slice(), b"xy"].concat()).unwrap();
        assert_ne!(fingerprint(&a).unwrap(), fingerprint(&b).unwrap());
    }

    #[test]
    fn missing_file_is_an_error() {
        assert!(fingerprint(Path::new(r"Z:\no\such\book.epub")).is_err());
    }
}
