//! Writes the reader's corrections into a new copy of an EPUB or FB2 file.
//! Only the corrected words and the mark of a fixed copy change: every other
//! byte of the text, and every other file in the archive, stays as it was.

use crate::metadata::{opf_path, read_entry, zip_error};
use crate::store::Correction;
use crate::xml::{attr, invalid, local_name};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, BufReader, Write};
use std::ops::Range;
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

/// Text around a correction shorter than this may stand anywhere, so it names no place.
const SHORTEST: usize = 12;

/// Where the reading page finds a correction. Offsets count UTF-16 units of
/// the text without its white space, as the page's strings do.
#[derive(Debug, Clone, Deserialize)]
pub struct Spot {
    id: String,
    /// The chapter's file in an EPUB; `None` for an FB2, which is one text.
    file: Option<String>,
    /// `None` when the correction's place leads nowhere.
    offset: Option<usize>,
    /// How long that whole text is: when the file has another length, the offset isn't trusted.
    total: usize,
}

/// What becomes of a correction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Fate {
    /// Its text is there: it goes into the copy.
    Ready,
    /// The book has no such text at its place.
    Missing,
    /// A later correction changes the same words.
    Overlaps,
}

/// One character of a book's text that is no white space, and where it stands in the file's text.
struct Letter {
    c: char,
    /// UTF-16 units before it.
    offset: usize,
    at: Range<usize>,
    /// Letters of one run have no markup between them.
    run: usize,
    /// In a CDATA section, which has no escapes.
    raw: bool,
}

/// A piece of a file's text and what stands there instead.
type Edit = (Range<usize>, String);

/// White space as the page's `\s` counts it.
fn is_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

/// A text without its white space.
fn strip(text: &str) -> Vec<char> {
    text.chars().filter(|c| !is_space(*c)).collect()
}

/// The letters of a document's bodies, in order.
fn letters(xml: &str) -> io::Result<Vec<Letter>> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<String> = Vec::new();
    let mut found: Vec<Letter> = Vec::new();
    let (mut offset, mut run) = (0, 0);
    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(invalid)?;
        let end = reader.buffer_position() as usize;
        let in_body = stack.get(1).is_some_and(|name| name == "body");
        let mut add = |c: char, at: Range<usize>, run: usize, raw: bool| {
            if !is_space(c) {
                found.push(Letter { c, offset, at, run, raw });
                offset += c.len_utf16();
            }
        };
        match event {
            Event::Text(_) if in_body => {
                xml[start..end].char_indices().for_each(|(i, c)| add(c, start + i..start + i + c.len_utf8(), run, false));
            }
            Event::GeneralRef(name) if in_body => {
                let text = match name.resolve_char_ref().map_err(invalid)? {
                    Some(c) => c.to_string(),
                    None => quick_xml::escape::resolve_html5_entity(&name).ok_or_else(|| invalid("an unknown entity"))?.to_string(),
                };
                text.chars().for_each(|c| add(c, start..end, run, false));
            }
            Event::CData(text) if in_body => {
                let from = start + "<![CDATA[".len();
                text.char_indices().for_each(|(i, c)| add(c, from + i..from + i + c.len_utf8(), run + 1, true));
                run += 2;
            }
            Event::Start(e) => {
                stack.push(local_name(&e));
                run += 1;
            }
            Event::End(_) => {
                stack.pop();
                run += 1;
            }
            Event::Eof => return Ok(found),
            Event::Text(_) | Event::GeneralRef(_) => {}
            _ => run += 1,
        }
    }
}

/// Which letters a correction is about: those at its place when they are its
/// text, else the only place where its text stands between the same words.
fn find(letters: &[Letter], spot: &Spot, correction: &Correction) -> Option<Range<usize>> {
    let text = strip(&correction.text);
    if text.is_empty() {
        return None;
    }
    let is_at = |start: usize, piece: &[char]| {
        letters.get(start..start + piece.len()).is_some_and(|there| there.iter().map(|l| l.c).eq(piece.iter().copied()))
    };
    let total = letters.last().map_or(0, |l| l.offset + l.c.len_utf16());
    if let Some(offset) = spot.offset.filter(|_| spot.total == total) {
        let start = letters.partition_point(|l| l.offset < offset);
        if is_at(start, &text) {
            return Some(start..start + text.len());
        }
    }
    let before = strip(&correction.before);
    let around = [before.clone(), text.clone(), strip(&correction.after)].concat();
    if around.len() < text.len() + SHORTEST {
        return None;
    }
    let mut places = (0..letters.len()).filter(|start| is_at(*start, &around));
    let start = places.next().filter(|_| places.next().is_none())? + before.len();
    Some(start..start + text.len())
}

/// Puts `fix` in the place of some letters. When markup runs through them, it
/// stays, and the whole fix stands where the first of them stood.
fn replace(letters: &[Letter], fix: &str) -> Vec<Edit> {
    letters
        .chunk_by(|a, b| a.run == b.run)
        .enumerate()
        .map(|(i, run)| {
            let text = match (i, run[0].raw) {
                (0, true) => fix.replace("]]>", "]]]]><![CDATA[>"),
                (0, false) => quick_xml::escape::partial_escape(fix).into_owned(),
                _ => String::new(),
            };
            (run[0].at.start..run[run.len() - 1].at.end, text)
        })
        .collect()
}

/// What becomes of the corrections of one text, and the edits that bring in
/// those that go. Of several about the same words the latest goes.
fn correct(xml: &str, corrections: &[(&Spot, &Correction)]) -> (Vec<(String, Fate)>, Vec<Edit>) {
    let letters = letters(xml).unwrap_or_default();
    let mut latest: Vec<_> = corrections.to_vec();
    latest.sort_by_key(|(_, c)| std::cmp::Reverse(c.changed));
    let mut taken: Vec<(Range<usize>, &str)> = Vec::new();
    let (mut fates, mut edits) = (Vec::new(), Vec::new());
    for (spot, correction) in latest {
        let fate = match find(&letters, spot, correction) {
            None => Fate::Missing,
            Some(place) => match taken.iter().find(|(t, _)| t.start < place.end && place.start < t.end) {
                // Noted on two devices: once in the book, both are done.
                Some((same, fix)) if *same == place && *fix == correction.fix => Fate::Ready,
                Some(_) => Fate::Overlaps,
                None => {
                    edits.extend(replace(&letters[place.clone()], &correction.fix));
                    taken.push((place, &correction.fix));
                    Fate::Ready
                }
            },
        };
        fates.push((correction.id.clone(), fate));
    }
    (fates, edits)
}

/// A file's text and how it was written, to write it back byte for byte.
struct Source {
    text: String,
    encoding: &'static encoding_rs::Encoding,
    mark: Vec<u8>,
}

impl Source {
    /// Reads a text in the encoding it states; fails when writing it back would change it.
    fn read(bytes: &[u8]) -> io::Result<Self> {
        let (encoding, mark) = match encoding_rs::Encoding::for_bom(bytes) {
            Some((encoding, length)) => (encoding, &bytes[..length]),
            None => (crate::metadata::stated_encoding(bytes), &bytes[..0]),
        };
        let (text, _) = encoding.decode_without_bom_handling(&bytes[mark.len()..]);
        let source = Source { text: text.into_owned(), encoding, mark: mark.to_vec() };
        if source.write(&[]) != bytes {
            return Err(invalid("its text can't be written back as it was"));
        }
        Ok(source)
    }

    /// The file with these edits; a character its encoding lacks is written as a reference.
    fn write(&self, edits: &[Edit]) -> Vec<u8> {
        let mut edits: Vec<&Edit> = edits.iter().collect();
        edits.sort_by_key(|(at, _)| at.start);
        let (mut text, mut done) = (String::with_capacity(self.text.len()), 0);
        for (at, with) in edits {
            text.push_str(&self.text[done..at.start]);
            text.push_str(with);
            done = at.end;
        }
        text.push_str(&self.text[done..]);
        [&self.mark, &*self.encoding.encode(&text).0].concat()
    }
}

/// The edit that marks a book as a fixed copy: `mark` before the end of
/// `parent`. None when `is_mark` says that the book has it already.
fn mark(xml: &str, parent: &str, is_mark: impl Fn(&quick_xml::events::BytesStart) -> bool, mark: impl Fn(&str) -> String) -> io::Result<Vec<Edit>> {
    let mut reader = Reader::from_str(xml);
    loop {
        let start = reader.buffer_position() as usize;
        match reader.read_event().map_err(invalid)? {
            Event::Start(e) | Event::Empty(e) if is_mark(&e) => return Ok(Vec::new()),
            Event::End(e) if e.local_name().as_ref() == parent => {
                let name = e.name();
                let prefix = name.as_ref().strip_suffix(parent).unwrap_or_default();
                return Ok(vec![(start..start, mark(prefix))]);
            }
            Event::Eof => return Err(invalid(format!("it has no {parent}"))),
            _ => {}
        }
    }
}

/// Marks an EPUB, in its OPF file.
fn mark_opf(xml: &str) -> io::Result<Vec<Edit>> {
    let marked = |e: &quick_xml::events::BytesStart| attr(e, "name").as_deref() == Some("book-reader:repair") && attr(e, "content").as_deref() == Some("Fixed");
    mark(xml, "metadata", marked, |prefix| format!(r#"<{prefix}meta name="book-reader:repair" content="Fixed"/>"#))
}

/// Marks an FB2, in its description.
fn mark_fb2(xml: &str) -> io::Result<Vec<Edit>> {
    let marked = |e: &quick_xml::events::BytesStart| local_name(e) == "custom-info" && attr(e, "info-type").as_deref() == Some("book-reader:repair");
    mark(xml, "description", marked, |prefix| format!(r#"<{prefix}custom-info info-type="book-reader:repair">Fixed</{prefix}custom-info>"#))
}

/// A book with its corrections looked up: what becomes of each, and the files that change.
pub struct Corrected {
    pub fates: Vec<(String, Fate)>,
    /// The new content of the archive's files by name; of an FB2 that is no archive, of "".
    changed: HashMap<String, Vec<u8>>,
}

/// Looks the corrections up in a book, and makes its corrected files; writes nothing.
pub fn look_up(book: &Path, corrections: &[Correction], spots: &[Spot]) -> io::Result<Corrected> {
    let name = crate::paths::file_name(book).to_lowercase();
    let mut zip = if name.ends_with(".fb2") { None } else { Some(ZipArchive::new(BufReader::new(File::open(book)?)).map_err(zip_error)?) };
    let mut read = |name: &str| match &mut zip {
        Some(zip) => read_entry(zip, name),
        None => std::fs::read(book),
    };
    let mut found = Corrected { fates: Vec::new(), changed: HashMap::new() };
    let mut by_file: BTreeMap<Option<&str>, Vec<(&Spot, &Correction)>> = BTreeMap::new();
    for spot in spots {
        if let Some(correction) = corrections.iter().find(|c| c.id == spot.id) {
            by_file.entry(spot.file.as_deref()).or_default().push((spot, correction));
        }
    }
    if name.ends_with(".epub") {
        for (file, list) in by_file {
            let source = file.and_then(|file| Source::read(&read(file).ok()?).ok());
            let (fates, edits) = correct(source.as_ref().map_or("", |s| &s.text), &list);
            found.fates.extend(fates);
            if let (Some(file), Some(source), false) = (file, source, edits.is_empty()) {
                found.changed.insert(file.into(), source.write(&edits));
            }
        }
        let opf = opf_path(&mut read)?;
        let source = Source::read(&read(&opf)?)?;
        found.changed.insert(opf, source.write(&mark_opf(&source.text)?));
    } else {
        let entry = match name.ends_with(".fb2") {
            true => String::new(),
            false => crate::formats::fb2_entry(&ZipArchive::new(BufReader::new(File::open(book)?)).map_err(zip_error)?)?,
        };
        let source = Source::read(&read(&entry)?)?;
        let list: Vec<_> = by_file.into_values().flatten().collect();
        let (fates, mut edits) = correct(&source.text, &list);
        found.fates = fates;
        edits.extend(mark_fb2(&source.text)?);
        found.changed.insert(entry, source.write(&edits));
    }
    Ok(found)
}

impl Corrected {
    /// Writes the corrected copy of `book` to the new file `target`.
    pub fn write(&self, book: &Path, target: &Path) -> io::Result<()> {
        if let Some(whole) = self.changed.get("") {
            return std::fs::write(target, whole);
        }
        let mut from = ZipArchive::new(BufReader::new(File::open(book)?)).map_err(zip_error)?;
        let mut to = ZipWriter::new(File::create_new(target)?);
        for i in 0..from.len() {
            let entry = from.by_index_raw(i).map_err(zip_error)?;
            let name = entry.name().map_err(zip_error)?.into_owned();
            match self.changed.get(&name) {
                None => to.raw_copy_file(entry).map_err(zip_error)?,
                Some(content) => {
                    let options = SimpleFileOptions::default().compression_method(entry.compression()).last_modified_time(entry.last_modified().unwrap_or_default());
                    to.start_file(name, options).map_err(zip_error)?;
                    to.write_all(content)?;
                }
            }
        }
        to.finish().map_err(zip_error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn correction(id: &str, text: &str, fix: &str) -> Correction {
        Correction { id: id.into(), text: text.into(), fix: fix.into(), changed: 1, ..Default::default() }
    }

    /// The spot of `text` as the page finds it in a body's text.
    fn spot(id: &str, file: Option<&str>, body: &str, text: &str) -> Spot {
        let body: String = strip(body).into_iter().collect();
        let text: String = strip(text).into_iter().collect();
        let units = |s: &str| s.encode_utf16().count();
        Spot { id: id.into(), file: file.map(String::from), offset: body.find(&text).map(|at| units(&body[..at])), total: units(&body) }
    }

    /// One document's body with one correction in it.
    fn corrected(body: &str, shown: &str, text: &str, fix: &str) -> (Fate, String) {
        let xml = format!("<html><head><title>{text}</title></head><body>{body}</body></html>");
        let (fates, edits) = correct(&xml, &[(&spot("a", None, shown, text), &correction("a", text, fix))]);
        let source = Source { text: xml, encoding: encoding_rs::UTF_8, mark: Vec::new() };
        let out = String::from_utf8(source.write(&edits)).unwrap();
        (fates[0].1, out.split_once("<body>").unwrap().1.replace("</body></html>", ""))
    }

    #[test]
    fn the_words_change_and_nothing_else_does() {
        let ready = |text: &str| (Fate::Ready, text.to_string());
        assert_eq!(corrected("<p>One  teh\r\n two</p>", "One teh two", "teh", "the"), ready("<p>One  the\r\n two</p>"));
        assert_eq!(corrected("<p>a&#8212;b &amp; wrnog&nbsp;c 😀 wrnog</p>", "a—b & wrnog c 😀 wrnog", "wrnog", "R&D <x>"), ready("<p>a&#8212;b &amp; R&amp;D &lt;x&gt;&nbsp;c 😀 wrnog</p>"));
        assert_eq!(corrected("<p>😀 in the end</p>", "😀 in the end", "in the", "within"), ready("<p>😀 within end</p>"));
        assert_eq!(corrected("<p>caf&eacute;s here</p>", "cafés here", "cafés", "café"), ready("<p>café here</p>"));
        assert_eq!(corrected("<p>so very odd</p>", "so very odd", "very", ""), ready("<p>so  odd</p>"));
        assert_eq!(corrected("<p><![CDATA[a wrnog b]]></p>", "a wrnog b", "wrnog", "x & y"), ready("<p><![CDATA[a x & y b]]></p>"));
        assert_eq!(corrected("<p>A<b>li</b>cs left</p>", "Alics left", "Alics", "Alice"), ready("<p>Alice<b></b> left</p>"));
    }

    #[test]
    fn a_text_that_is_not_at_its_place_goes_by_the_words_around_it() {
        let xml = "<html><head/><body><p>teh end of the first one</p><p>and teh end of the second one</p></body></html>";
        let mut c = correction("a", "teh", "the");
        let lost = Spot { id: "a".into(), file: None, offset: None, total: 0 };
        assert_eq!(correct(xml, &[(&lost, &c)]).0[0].1, Fate::Missing, "it stands there twice");
        c.before = "first one\n and ".into();
        c.after = " end of".into();
        let (fates, edits) = correct(xml, &[(&lost, &c)]);
        assert_eq!((fates[0].1, edits[0].0.start), (Fate::Ready, xml.rfind("teh").unwrap()));
        // The page counted another text: its offset would lead to other words.
        let off = Spot { offset: Some(0), total: 5, ..lost };
        assert_eq!(correct(xml, &[(&off, &c)]).1, edits);
    }

    #[test]
    fn of_two_about_the_same_words_the_later_goes() {
        let (xml, shown) = ("<html><head/><body><p>one wrnog word</p></body></html>", "one wrnog word");
        let (older, mut later, mut same) = (correction("old", "wrnog", "wring"), correction("later", "wrnog word", "wrong word"), correction("same", "wrnog word", "wrong word"));
        (later.changed, same.changed) = (3, 2);
        let spots = [spot("old", None, shown, "wrnog"), spot("later", None, shown, "wrnog word"), spot("same", None, shown, "wrnog word")];
        let (fates, edits) = correct(xml, &[(&spots[0], &older), (&spots[1], &later), (&spots[2], &same)]);
        assert_eq!(fates, [("later".into(), Fate::Ready), ("same".into(), Fate::Ready), ("old".into(), Fate::Overlaps)]);
        assert_eq!(edits.len(), 1);
    }

    /// The archive's files with their content, in order.
    fn files(path: &Path) -> Vec<(String, Vec<u8>)> {
        let mut zip = ZipArchive::new(File::open(path).unwrap()).unwrap();
        let names: Vec<String> = (0..zip.len()).map(|i| zip.name_for_index(i).unwrap().unwrap().into_owned()).collect();
        names.into_iter().map(|name| (name.clone(), read_entry(&mut zip, &name).unwrap())).collect()
    }

    #[test]
    fn an_epub_keeps_all_its_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let (book, copy) = (Path::new("../samples/alice-in-wonderland.epub"), dir.path().join("copy.epub"));
        let before = files(book);
        // A chapter, by a piece of its text that stands there once.
        let (text, around) = ("Caucus-Race", ("CHAPTER III. A ", " and a Long Tale"));
        let holds = |bytes: &[u8]| String::from_utf8_lossy(bytes).split("<body").nth(1).is_some_and(|b| b.matches("id=\"pgepubid00005\"").count() == 1);
        let (file, _) = before.iter().find(|(name, bytes)| name.ends_with("html") && holds(bytes)).unwrap();
        let mut c = correction("a", text, "Race");
        (c.before, c.after) = (around.0.into(), around.1.into());
        let spots = [Spot { id: "a".into(), file: Some(file.clone()), offset: None, total: 0 }, Spot { id: "gone".into(), file: Some("no.xhtml".into()), offset: None, total: 0 }];
        let found = look_up(book, &[c, correction("gone", "x", "y")], &spots).unwrap();
        assert_eq!(found.fates.iter().map(|(_, f)| *f).collect::<Vec<_>>(), [Fate::Ready, Fate::Missing]);
        found.write(book, &copy).unwrap();
        let after = files(&copy);
        let changed: Vec<_> = before.iter().zip(&after).filter(|(a, b)| a != b).map(|(a, b)| (a.0.clone(), a.1.len() as i64 - b.1.len() as i64)).collect();
        assert_eq!(before.len(), after.len());
        assert_eq!(changed.len(), 2, "the chapter and the OPF: {changed:?}");
        assert!(changed.contains(&(file.clone(), "Caucus-".len() as i64)));
        let (old, new) = (crate::formats::read(book).unwrap().book, crate::formats::read(&copy).unwrap().book);
        assert!(new.repaired && !old.repaired);
        assert_eq!(crate::metadata::Book { repaired: false, ..new }, old);
        // Corrected once more, it has one mark still.
        let again = look_up(&copy, &[], &[]).unwrap();
        assert!(after.iter().all(|(name, bytes)| again.changed.get(name).is_none_or(|c| c == bytes)));
    }

    #[test]
    fn an_fb2_keeps_its_encoding() {
        let dir = tempfile::tempdir().unwrap();
        let xml = "<?xml version=\"1.0\" encoding=\"windows-1251\"?>\r\n<FictionBook><description><title-info><book-title>Книга</book-title></title-info></description><body><section><p>Це помлка.</p></section></body><body name=\"notes\"><section><p>І ще одна помлка.</p></section></body></FictionBook>";
        let bytes = encoding_rs::WINDOWS_1251.encode(xml).0.into_owned();
        let shown = "Це помлка. І ще одна помлка.";
        let mut second = spot("b", None, shown, "одна помлка");
        second.offset = second.offset.map(|at| at + "одна".encode_utf16().count());
        let spots = [spot("a", None, shown, "помлка"), second];
        let corrections = [correction("a", "помлка", "помилка"), correction("b", "помлка", "помилка ∞")];
        let expected = xml.replacen("помлка", "помилка", 1).replace("помлка", "помилка &#8734;").replace("</description>", "<custom-info info-type=\"book-reader:repair\">Fixed</custom-info></description>");
        let expected = encoding_rs::WINDOWS_1251.encode(&expected).0.into_owned();

        let (plain, zipped) = (dir.path().join("book.fb2"), dir.path().join("book.fb2.zip"));
        std::fs::write(&plain, &bytes).unwrap();
        let mut zip = ZipWriter::new(File::create(&zipped).unwrap());
        for (name, content) in [("Книга.fb2", &bytes[..]), ("readme.txt", b"hello")] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(content).unwrap();
        }
        zip.finish().unwrap();
        for (book, copy) in [(plain, dir.path().join("copy.fb2")), (zipped, dir.path().join("copy.fb2.zip"))] {
            let found = look_up(&book, &corrections, &spots).unwrap();
            assert!(found.fates.iter().all(|(_, fate)| *fate == Fate::Ready));
            found.write(&book, &copy).unwrap();
            let inside = if copy.extension().unwrap() == "zip" { files(&copy) } else { vec![("Книга.fb2".into(), std::fs::read(&copy).unwrap())] };
            assert_eq!(inside[0], ("Книга.fb2".to_string(), expected.clone()));
            assert!(inside.get(1).is_none_or(|(_, bytes)| bytes == b"hello"));
            assert!(crate::formats::read(&copy).unwrap().book.repaired);
        }
    }

    #[test]
    fn a_text_that_would_not_come_back_the_same_is_left_alone() {
        assert!(Source::read(b"<p>broken \xff byte</p>").is_err());
        let with_mark = b"\xef\xbb\xbf<p>x</p>";
        assert_eq!(Source::read(with_mark).unwrap().write(&[]), with_mark);
        assert!(Source::read(b"\xff\xfe<\0p\0/\0>\0").is_err(), "UTF-16 can't be written back");
    }
}
