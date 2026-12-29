//! KOReader progress sync (KOSync), as Calibre-Web-Automated serves it: at
//! `/kosync` on the server, with the CWA login over HTTP Basic.

use crate::catalog::{self, Source};
use crate::formats;
use crate::net::{self, Auth};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// Bytes read at each sample point.
const SAMPLE: u64 = 1024;
/// Sample points: 0, then 1 KiB × 4ⁿ (1K, 4K, 16K … 1G), as KOReader's
/// `partialMD5` reads them (its first shift, by -2, comes out as 0).
const SAMPLES: u32 = 12;

/// The document id KOSync knows a book by: KOReader's partial MD5, an MD5 over
/// 1 KiB samples spread through the file. CWA computes the same for the files
/// in its library, so a book downloaded from it matches its library entry.
pub fn document_id(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut md5 = Md5::new();
    let mut buffer = Vec::with_capacity(SAMPLE as usize);
    for i in 0..SAMPLES {
        let offset = if i == 0 { 0 } else { SAMPLE << (2 * (i - 1)) };
        file.seek(SeekFrom::Start(offset))?;
        buffer.clear();
        (&mut file).take(SAMPLE).read_to_end(&mut buffer)?;
        if buffer.is_empty() {
            break;
        }
        md5.update(&buffer);
    }
    Ok(net::hex(&md5.finalize()))
}

const ACCEPT: &str = "application/vnd.koreader.v1+json";

/// What goes to the server as the place of a book that has none (marked as
/// finished without being opened): CWA refuses a position whose place is empty.
const NO_PLACE: &str = "no-place";

/// A reading position as the server keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// Where in the book: a CFI from Book Reader (KOReader puts its own xpointers here);
    /// empty when only the share read is known.
    pub progress: String,
    /// Share read, 0–1.
    pub percentage: f64,
    /// Which device: "Book Reader on Android"…
    pub device: String,
    pub device_id: String,
    /// When the server got it, in seconds since the Unix epoch.
    pub timestamp: u64,
}

/// What the server sends back for a book (`{}` when it has nothing).
#[derive(Deserialize)]
struct Stored {
    progress: Option<String>,
    percentage: Option<f64>,
    device: Option<String>,
    device_id: Option<String>,
    timestamp: Option<u64>,
}

/// `https://host/kosync`: the sync service next to the source's catalog.
fn base(source: &Source) -> Result<String, String> {
    let url = catalog::check_url(&source.url)?;
    Ok(format!("{}/kosync", url.origin().ascii_serialization()))
}

/// Turns the server's answer into a result, with CWA's errors as sentences.
fn check(source: &Source, reply: net::Reply) -> Result<net::Reply, String> {
    match reply.status {
        200..=299 => Ok(reply),
        503 => Err(format!("Progress sync is turned off on {}", source.name)),
        // CWA answers a refused login with 400 and error 2001.
        400 if String::from_utf8_lossy(&reply.body).contains("2001") => Err(catalog::refused(&source.name)),
        401 | 403 => Err(catalog::refused(&source.name)),
        status => Err(format!("{} answered with an error ({status})", source.name)),
    }
}

/// The position the server has for a book, if any.
pub fn pull(source: &Source, document: &str) -> Result<Option<Progress>, String> {
    let url = format!("{}/syncs/progress/{document}", base(source)?);
    let reply = check(source, net::get(&url, catalog::login(source).as_ref(), Auth::Basic, ACCEPT)?)?;
    let stored: Stored = serde_json::from_slice(&reply.body).map_err(|e| e.to_string())?;
    Ok(stored.position())
}

impl Stored {
    /// The position in the server's answer, if it has one.
    fn position(self) -> Option<Progress> {
        let (Some(progress), Some(percentage)) = (self.progress, self.percentage) else { return None };
        Some(Progress {
            progress: if progress == NO_PLACE { String::new() } else { progress },
            // CWA stores percents; the protocol speaks of a 0–1 share.
            percentage: if percentage > 1.0 { percentage / 100.0 } else { percentage },
            device: self.device.unwrap_or_default(),
            device_id: self.device_id.unwrap_or_default(),
            timestamp: self.timestamp.unwrap_or_default(),
        })
    }
}

/// What a book is called, as KOReader sends it ("Send document metadata"):
/// CWA 5 finds the book by it when it doesn't know the file itself, such as
/// one downloaded from another server.
#[derive(Debug, PartialEq, Serialize)]
pub struct Details {
    title: String,
    /// One name a line.
    authors: String,
    /// The file's name, never its folder; the server reads the format from it.
    filename: String,
}

impl Details {
    /// The details of a book in the file `path`; None for a file the reader
    /// doesn't open, or without a title or an author: by the title alone the
    /// server could take another author's book, and it keeps the link. An
    /// `.fb2.zip` is named as the FB2 it holds, the format a Calibre library
    /// keeps it in.
    pub fn new(title: &str, authors: &[String], path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy();
        let (stem, reader) = formats::split(&name)?;
        let filename = format!("{stem}.{}", reader.extension_for(&name)?.trim_end_matches(".zip"));
        let authors = authors.join("\n");
        let named = !title.trim().is_empty() && !authors.trim().is_empty();
        named.then(|| Details { title: title.into(), authors, filename })
    }
}

/// A book's position, as it goes to the server (which stamps the time itself).
#[derive(Serialize)]
pub struct Update<'a> {
    /// The book's `document_id`.
    pub document: &'a str,
    /// Where in the book; empty when it has no place there.
    #[serde(serialize_with = "serialize_place")]
    pub progress: &'a str,
    pub percentage: f64,
    pub device: &'a str,
    pub device_id: &'a str,
    /// Servers that don't know the field pass over it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<&'a Details>,
}

/// Writes a place for the server, which takes no empty one.
fn serialize_place<S: serde::Serializer>(progress: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(if progress.is_empty() { NO_PLACE } else { progress })
}

/// Sends a book's position to the server.
pub fn push(source: &Source, update: &Update) -> Result<(), String> {
    let body = serde_json::to_string(update).map_err(|e| e.to_string())?;
    let url = format!("{}/syncs/progress", base(source)?);
    check(source, net::put_json(&url, catalog::login(source).as_ref(), Auth::Basic, ACCEPT, &body)?).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The algorithm written out plainly, to check the loop against.
    fn expected(bytes: &[u8]) -> String {
        let mut md5 = Md5::new();
        for offset in [0usize, 1024, 4096, 16384, 65536, 262144] {
            if offset >= bytes.len() {
                break;
            }
            md5.update(&bytes[offset..(offset + 1024).min(bytes.len())]);
        }
        net::hex(&md5.finalize())
    }

    #[test]
    fn samples_at_koreaders_offsets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.epub");
        let bytes: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
        fs::write(&path, &bytes).unwrap();
        assert_eq!(document_id(&path).unwrap(), expected(&bytes));
    }

    #[test]
    fn the_sync_service_sits_at_the_servers_root() {
        let source = Source { id: "1".into(), name: "CWA".into(), url: "http://192.168.1.5:8083/opds".into(), user: "u".into(), sync: true, ..Default::default() };
        assert_eq!(base(&source).unwrap(), "http://192.168.1.5:8083/kosync");
    }

    #[test]
    fn a_position_names_its_book() {
        let sent = |details: Option<&Details>| {
            serde_json::to_value(Update { document: "d", progress: "epubcfi(/6/2)", percentage: 0.5, device: "PC", device_id: "1", metadata: details }).unwrap()
        };
        let details = Details::new("Часи", &["Ann Lee".into(), "Bo Ray".into()], Path::new("lib/Lee Ann/Часи.FB2.zip")).unwrap();
        assert_eq!(sent(Some(&details))["metadata"], serde_json::json!({ "title": "Часи", "authors": "Ann Lee\nBo Ray", "filename": "Часи.fb2" }));
        assert!(sent(None).get("metadata").is_none());
        let ann = ["Ann Lee".to_string()];
        assert_eq!(Details::new("A", &ann, Path::new("a.fbz")).unwrap().filename, "a.fbz", "a format of its own in Calibre");
        assert_eq!(Details::new(" ", &ann, Path::new("a.epub")), None);
        assert_eq!(Details::new("A", &[], Path::new("a.epub")), None);
        assert_eq!(Details::new("A", &ann, Path::new("a.txt")), None);
    }

    #[test]
    fn a_position_without_a_place_goes_there_and_back() {
        for (place, sent) in [("", NO_PLACE), ("epubcfi(/6/2)", "epubcfi(/6/2)")] {
            let update = serde_json::to_value(Update { document: "d", progress: place, percentage: 1.0, device: "PC", device_id: "1", metadata: None }).unwrap();
            assert_eq!(update["progress"], sent);
            let back = serde_json::from_value::<Stored>(update).unwrap().position().unwrap();
            assert_eq!((back.progress.as_str(), back.percentage), (place, 1.0));
        }
        assert_eq!(serde_json::from_str::<Stored>("{}").unwrap().position(), None);
    }

    #[test]
    fn small_files_hash_what_there_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tiny.fb2");
        fs::write(&path, b"tiny").unwrap();
        assert_eq!(document_id(&path).unwrap(), expected(b"tiny"));
    }
}
