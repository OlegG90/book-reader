//! OPDS 2.0 catalogs: reading their JSON feeds into the same `Feed` the Atom
//! ones (opds.rs) give, so the catalog screen shows both alike.

use crate::metadata::clean;
use crate::opds::{resolve, Book, BookFile, Entry, Feed, FileFormat, Search};
use crate::xml::invalid;
use serde_json::Value;
use std::io;
use url::Url;

/// The relations of a link to the whole book, free to download. Samples and
/// books to buy or borrow have others.
const DOWNLOAD: [&str; 2] = ["http://opds-spec.org/acquisition", "http://opds-spec.org/acquisition/open-access"];

/// The items of `key`, or none when it is missing.
fn items<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

/// A text of the feed, its spaces tidied; one given in several languages comes in one of them.
fn text(value: &Value) -> String {
    let text = value.as_str().or_else(|| value.as_object()?.values().find_map(Value::as_str));
    clean(text.unwrap_or_default())
}

/// A link's relations: one, or a list of them.
fn has_rel(link: &Value, rel: &str) -> bool {
    link["rel"] == rel || items(link, "rel").iter().any(|r| r == rel)
}

/// Where a link leads, made absolute; a template is no address.
fn href(base: &Url, link: &Value) -> Option<String> {
    if link["templated"] == true {
        return None;
    }
    resolve(base, link["href"].as_str()?)
}

/// Whether a link leads to another page of the catalog, not to a web page.
fn is_page(link: &Value) -> bool {
    link["type"].as_str().is_none_or(|t| t.starts_with("application/opds+json") || t.starts_with("application/json"))
}

/// The folders of a `navigation` list.
fn folders<'a>(base: &'a Url, value: &'a Value) -> impl Iterator<Item = Entry> + 'a {
    items(value, "navigation")
        .iter()
        .filter(|link| is_page(link))
        .filter_map(|link| Some(Entry::Folder { title: text(&link["title"]), href: href(base, link)?, summary: String::new() }))
}

/// The authors' names: a name, an object with one, or a list of either.
fn authors(value: &Value) -> Vec<String> {
    let name = |author: &Value| text(if author["name"].is_null() { author } else { &author["name"] });
    let names: Vec<String> = match value {
        Value::Array(list) => list.iter().map(name).collect(),
        one => vec![name(one)],
    };
    names.into_iter().filter(|n| !n.is_empty()).collect()
}

/// The cover for a list: the thumbnail, else the smallest image.
fn cover(base: &Url, publication: &Value) -> Option<String> {
    let images = items(publication, "images");
    let thumbnail = images.iter().find(|i| has_rel(i, "http://opds-spec.org/image/thumbnail"));
    let image = thumbnail.or_else(|| images.iter().min_by_key(|i| i["width"].as_u64().unwrap_or(u64::MAX)))?;
    href(base, image)
}

/// The books of a `publications` list that have a file the reader opens.
fn books<'a>(base: &'a Url, value: &'a Value) -> impl Iterator<Item = Entry> + 'a {
    items(value, "publications").iter().filter_map(|publication| {
        let links = items(publication, "links");
        let files: Vec<BookFile> = links
            .iter()
            .filter(|link| DOWNLOAD.iter().any(|rel| has_rel(link, rel)))
            .filter_map(|link| {
                let href = href(base, link)?;
                let format = FileFormat::of(link["type"].as_str().unwrap_or_default(), &href)?;
                Some(BookFile { href, format })
            })
            .collect();
        if files.is_empty() {
            return None;
        }
        let metadata = &publication["metadata"];
        let itself = || links.iter().find(|l| has_rel(l, "self")).and_then(|l| href(base, l));
        Some(Entry::Book(Book {
            id: metadata["identifier"].as_str().map(str::to_string).or_else(itself).unwrap_or_default(),
            title: text(&metadata["title"]),
            authors: authors(&metadata["author"]),
            summary: metadata["description"].as_str().unwrap_or_default().trim().to_string(),
            cover: cover(base, publication),
            files,
        }))
    })
}

/// What a group adds to its page: its folders, and its books behind one
/// folder that opens all of them (the page itself has only a few). A group
/// that has no page of its own gives its books here.
fn group(base: &Url, value: &Value) -> Vec<Entry> {
    let mut entries: Vec<Entry> = folders(base, value).collect();
    if items(value, "publications").is_empty() {
        return entries;
    }
    let page = items(value, "links").iter().filter(|l| has_rel(l, "self") && is_page(l)).find_map(|l| href(base, l));
    match page.filter(|page| page.trim_end_matches('/') != base.as_str().trim_end_matches('/')) {
        Some(href) => entries.push(Entry::Folder { title: text(&value["metadata"]["title"]), href, summary: String::new() }),
        None => entries.extend(books(base, value)),
    }
    entries
}

/// Reads an OPDS 2.0 feed fetched from `url`; links come back absolute.
pub fn parse_feed(json: &str, url: &str) -> io::Result<Feed> {
    let base = Url::parse(url).map_err(invalid)?;
    let feed: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).map_err(invalid)?;
    let lists = ["navigation", "publications", "groups"];
    if !feed["metadata"].is_object() || !lists.iter().any(|key| feed[key].is_array()) {
        return Err(invalid("not an OPDS 2.0 feed"));
    }
    let links = items(&feed, "links");
    let mut entries: Vec<Entry> = folders(&base, &feed).collect();
    entries.extend(items(&feed, "groups").iter().flat_map(|g| group(&base, g)));
    entries.extend(books(&base, &feed));
    Ok(Feed {
        title: text(&feed["metadata"]["title"]),
        entries,
        next: links.iter().find(|l| has_rel(l, "next")).and_then(|l| href(&base, l)),
        search: links.iter().filter(|l| has_rel(l, "search")).find_map(|l| search_template(&base, l["href"].as_str()?)).map(Search::Template),
        alternate: links
            .iter()
            // An Atom feed may also be news; a catalog says so.
            .filter(|l| has_rel(l, "alternate") && l["type"].as_str().is_some_and(|t| t.starts_with("application/atom+xml") && t.contains("opds-catalog")))
            .find_map(|l| href(&base, l)),
    })
}

/// A `{...}` of a URI template: its operator (`?`, `&`...) and its variables.
fn expression(inside: &str) -> (Option<char>, impl Iterator<Item = &str>) {
    let operator = inside.chars().next().filter(|c| "?&+#/.;".contains(*c));
    let names = &inside[operator.map_or(0, char::len_utf8)..];
    (operator, names.split(',').map(|name| name.trim().trim_end_matches('*')))
}

/// A search link's template made absolute; None when it can't search for words (`query`).
fn search_template(base: &Url, template: &str) -> Option<String> {
    // `join` would percent-encode the braces, so resolve what is before them.
    let (before, after) = template.split_at(template.find('{')?);
    let searches = after.split('{').skip(1).any(|part| part.split_once('}').is_some_and(|(inside, _)| expression(inside).1.any(|name| name == "query")));
    if !searches {
        return None;
    }
    Some(format!("{}{after}", resolve(base, before)?))
}

/// The search address for `query`: its place in the template filled in, and
/// the other variables (title, author...) left out.
pub fn search_url(template: &str, query: &str) -> String {
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    // A plus is a space only in a query string; %20 is one everywhere.
    let encoded = encoded.replace('+', "%20");
    let mut parts = template.split('{');
    let mut url = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let (inside, after) = part.split_once('}').unwrap_or((part, ""));
        let (operator, mut names) = expression(inside);
        if names.any(|name| name == "query") {
            match operator {
                Some(mark @ ('?' | '&')) => url.push_str(&format!("{mark}query={encoded}")),
                Some('/') => url.push_str(&format!("/{encoded}")),
                _ => url.push_str(&encoded),
            }
        }
        url.push_str(after);
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://books.example/opds/";

    fn folder(entry: &Entry) -> (&str, &str) {
        let Entry::Folder { title, href, .. } = entry else { panic!("{entry:?}") };
        (title, href)
    }

    fn book(entry: &Entry) -> &Book {
        let Entry::Book(book) = entry else { panic!("{entry:?}") };
        book
    }

    /// A publication with one link to a file.
    fn publication(title: &str, rel: &str, media_type: &str, href: &str) -> Value {
        serde_json::json!({ "metadata": { "title": title }, "links": [{ "rel": rel, "type": media_type, "href": href }] })
    }

    #[test]
    fn reads_folders_books_and_feed_links() {
        let json = r#"{
          "metadata": { "title": "Books" },
          "links": [
            { "rel": "self", "href": "/opds/", "type": "application/opds+json" },
            { "rel": ["next"], "href": "?page=2", "type": "application/opds+json" },
            { "rel": "alternate", "href": "/news.atom", "type": "application/atom+xml" },
            { "rel": "alternate", "href": "/opds/v1", "type": "application/atom+xml;profile=opds-catalog" },
            { "rel": "search", "href": "/opds/search{?query,title,author}", "type": "application/opds+json", "templated": true }
          ],
          "navigation": [
            { "title": "Authors", "href": "authors", "type": "application/opds+json", "rel": "subsection" },
            { "title": "The web site", "href": "/", "type": "text/html" }
          ],
          "publications": [{
            "metadata": {
              "identifier": "urn:uuid:42",
              "title": { "uk": "Захар  Беркут" },
              "author": ["Іван Франко", { "name": "Second Author", "links": [] }],
              "description": " A & B "
            },
            "links": [
              { "rel": "self", "href": "/opds/42", "type": "application/opds-publication+json" },
              { "rel": "http://opds-spec.org/acquisition", "href": "/get/42.pdf", "type": "application/pdf" },
              { "rel": ["http://opds-spec.org/acquisition/open-access"], "href": "/get/42.epub", "type": "application/epub+zip" }
            ],
            "images": [
              { "href": "/big.jpg", "type": "image/jpeg", "width": 1400 },
              { "href": "/small.jpg", "type": "image/jpeg", "width": 200 }
            ]
          }]
        }"#;
        let feed = parse_feed(json, URL).unwrap();
        assert_eq!(feed.title, "Books");
        assert_eq!(feed.next.as_deref(), Some("https://books.example/opds/?page=2"));
        assert_eq!(feed.alternate.as_deref(), Some("https://books.example/opds/v1"));
        assert_eq!(feed.search, Some(Search::Template("https://books.example/opds/search{?query,title,author}".into())));
        assert_eq!(feed.entries.len(), 2, "a web page is no folder");
        assert_eq!(folder(&feed.entries[0]), ("Authors", "https://books.example/opds/authors"));
        let book = book(&feed.entries[1]);
        assert_eq!((book.id.as_str(), book.title.as_str(), book.summary.as_str()), ("urn:uuid:42", "Захар Беркут", "A & B"));
        assert_eq!(book.authors, ["Іван Франко", "Second Author"]);
        assert_eq!(book.cover.as_deref(), Some("https://books.example/small.jpg"));
        assert_eq!(book.files, [
            BookFile { href: "https://books.example/get/42.pdf".into(), format: FileFormat::Pdf },
            BookFile { href: "https://books.example/get/42.epub".into(), format: FileFormat::Epub },
        ]);
    }

    #[test]
    fn groups_become_folders() {
        let epub = || publication("Alice", "http://opds-spec.org/acquisition", "application/epub+zip", "/11.epub");
        let page = |href: &str| serde_json::json!([{ "rel": "self", "href": href, "type": "application/opds+json" }]);
        let json = serde_json::json!({
            "metadata": { "title": "Home" },
            "groups": [
                { "metadata": { "title": "Navigation" }, "navigation": [{ "title": "Shelves", "href": "/opds/shelves", "type": "application/opds+json" }] },
                { "metadata": { "title": "Popular" }, "links": page("/opds/search?sort=downloads"), "publications": [epub()] },
                { "metadata": { "title": "No page of its own" }, "publications": [epub()] },
                { "metadata": { "title": "This very page" }, "links": page("/opds"), "publications": [epub()] }
            ]
        });
        let feed = parse_feed(&json.to_string(), URL).unwrap();
        assert_eq!(feed.entries.len(), 4);
        assert_eq!(folder(&feed.entries[0]), ("Shelves", "https://books.example/opds/shelves"));
        assert_eq!(folder(&feed.entries[1]), ("Popular", "https://books.example/opds/search?sort=downloads"));
        assert_eq!(book(&feed.entries[2]).title, "Alice");
        assert_eq!(book(&feed.entries[3]).title, "Alice");
    }

    #[test]
    fn leaves_out_books_without_a_file_to_read() {
        let json = serde_json::json!({ "metadata": { "title": "Books" }, "publications": [
            publication("Only a web page", "http://opds-spec.org/acquisition/open-access", "text/html", "/ebooks/5"),
            publication("Only a sample", "http://opds-spec.org/acquisition/sample", "application/epub+zip", "/sample.epub"),
            publication("To buy", "http://opds-spec.org/acquisition/buy", "application/epub+zip", "/buy.epub"),
            publication("Only MOBI", "http://opds-spec.org/acquisition", "application/x-mobipocket-ebook", "/5.mobi"),
        ]});
        assert_eq!(parse_feed(&json.to_string(), URL).unwrap().entries, []);
    }

    #[test]
    fn rejects_what_is_not_a_feed() {
        for text in ["<html></html>", "[]", "{}", r#"{"metadata": "x", "links": []}"#, r#"{"metadata": {"title": "A book"}, "links": [], "images": []}"#] {
            assert!(parse_feed(text, URL).is_err(), "{text}");
        }
        // A search that found nothing is a feed, if an empty one.
        assert_eq!(parse_feed(r#"{"metadata": {"title": "Search"}, "publications": []}"#, URL).unwrap().entries, []);
    }

    #[test]
    fn search_templates() {
        let base = Url::parse(URL).unwrap();
        let found = |template: &str| search_template(&base, template).map(|t| search_url(&t, "Франко & co"));
        let query = "%D0%A4%D1%80%D0%B0%D0%BD%D0%BA%D0%BE%20%26%20co";
        assert_eq!(found("/opds/search{?query,title,author}"), Some(format!("https://books.example/opds/search?query={query}")));
        assert_eq!(found("search?sort=new{&title,query}"), Some(format!("https://books.example/opds/search?sort=new&query={query}")));
        assert_eq!(found("/find/{query}/books{?page}"), Some(format!("https://books.example/find/{query}/books")));
        assert_eq!(found("/find{/query}"), Some(format!("https://books.example/find/{query}")));
        assert_eq!(found("/search{?title}"), None, "no search by words");
        assert_eq!(found("/search"), None);
    }
}
