//! Adding a catalog: finding what is behind the address the reader typed,
//! and in which versions of OPDS. This only looks and saves nothing; what
//! the reader then keeps is up to the caller.

use crate::catalog::refused;
use crate::net::{self, Auth, Login, Reply};
use crate::opds::Version;
use serde::Serialize;
use std::collections::VecDeque;
use url::Url;

/// A catalog found on a server, in one version of the format.
#[derive(Debug, PartialEq, Serialize)]
pub struct Found {
    pub version: Version,
    pub url: String,
    /// The catalog's own name ("" when it gives none).
    pub title: String,
}

/// The versions looked for, the one to prefer first.
const VERSIONS: [Version; 2] = [Version::V2, Version::V1];

/// Finds the catalogs behind `typed`, at most one in each version, the
/// preferred version first. With `chosen` versions it finds exactly those,
/// or fails. `login` is the one being saved, so a refused password never
/// replaces a working one.
pub fn find(typed: &Url, chosen: Option<&[Version]>, login: Option<&Login>) -> Result<Vec<Found>, String> {
    let address = settled(typed, net::landing(typed.as_str())?);
    find_with(&address, chosen, |url, accept| net::get(url, login, Auth::OnChallenge, accept))
}

/// The typed address on the server it really leads to: the same site with or
/// without `www.`, or moved up to https. Any other redirect is ignored, as
/// the login is meant for the site the reader typed.
fn settled(typed: &Url, landed: Url) -> Url {
    let site = |url: &Url| url.host_str().map(|h| h.trim_start_matches("www.").to_string());
    let downgraded = typed.scheme() == "https" && landed.scheme() != "https";
    if landed.origin() == typed.origin() || site(&landed) != site(typed) || downgraded {
        return typed.clone();
    }
    let mut settled = landed;
    settled.set_path(typed.path());
    settled.set_query(typed.query());
    settled.set_fragment(None);
    settled
}

/// `url` with `segment` added to its path.
fn under(url: &Url, segment: &str) -> Url {
    let mut under = url.clone();
    under.set_path(&format!("{}/{segment}", url.path().trim_end_matches('/')));
    under.set_query(None);
    under
}

/// Where a catalog may be: the typed address itself, `/opds` under it or at
/// the server's root (Calibre-Web, CWA, the Calibre Content Server), and
/// there the usual places of a server that keeps each version apart.
fn addresses(typed: &Url) -> VecDeque<Url> {
    let mut root = typed.clone();
    root.set_path("/");
    let bases = [typed.clone(), under(typed, "opds"), under(&root, "opds")];
    let versioned = bases.iter().filter(|b| b.path().trim_end_matches('/').ends_with("/opds")).flat_map(|b| [under(b, "v2"), under(b, "v1.2")]);
    let mut addresses = VecDeque::new();
    for address in bases.iter().cloned().chain(versioned) {
        if !addresses.contains(&address) {
            addresses.push_back(address);
        }
    }
    addresses
}

/// `find` from a settled address, with the requests made by `get` (address, accepted types).
fn find_with(typed: &Url, chosen: Option<&[Version]>, get: impl Fn(&str, &str) -> Result<Reply, String>) -> Result<Vec<Found>, String> {
    let server = typed.host_str().unwrap_or("The server");
    let mut queue = addresses(typed);
    let mut tried: Vec<Url> = Vec::new();
    let mut found: Vec<Found> = Vec::new();
    // Why nothing was found, when the server said more than "not here".
    let mut trouble = None;
    while let Some(address) = queue.pop_front() {
        if tried.contains(&address) {
            continue;
        }
        // One address may give either version, depending on what it is asked for.
        for asked in VERSIONS {
            let wanted = |version: Version, found: &[Found]| chosen.is_none_or(|c| c.contains(&version)) && found.iter().all(|f| f.version != version);
            if !wanted(asked, &found) {
                continue;
            }
            let reply = match get(address.as_str(), asked.accept()) {
                Ok(reply) => reply,
                // The server can't be reached: no use in trying the rest.
                Err(e) if found.is_empty() => return Err(e),
                Err(_) => break,
            };
            match reply.status {
                200..=299 => {}
                401 if found.is_empty() => return Err(refused(server)),
                403 => trouble = Some(refused(server)),
                status @ 500.. => trouble = Some(format!("{server} answered with an error ({status})")),
                _ => {}
            }
            // Not this version, but maybe the other.
            if reply.status == 406 {
                continue;
            }
            if !(200..=299).contains(&reply.status) {
                break;
            }
            // A server may ignore what it was asked for, so see what it is.
            let read = VERSIONS.iter().find_map(|v| Some((*v, v.parse_feed(&reply.body, &reply.url).ok()?)));
            let Some((version, feed)) = read else { continue };
            if let Some(other) = feed.alternate.and_then(|a| Url::parse(&a).ok()).filter(|a| a.origin() == typed.origin()) {
                queue.push_front(other);
            }
            if wanted(version, &found) {
                found.push(Found { version, url: reply.url, title: feed.title });
            }
        }
        tried.push(address);
    }
    let missing = chosen.and_then(|c| c.iter().find(|v| found.iter().all(|f| f.version != **v)));
    if found.is_empty() || missing.is_some() {
        let tried: Vec<&str> = tried.iter().map(Url::as_str).collect();
        let what = missing.map_or("OPDS", |v| v.label());
        return Err(trouble.unwrap_or_else(|| format!("No {what} catalog found: tried {}", tried.join(", "))));
    }
    found.sort_by_key(|f| VERSIONS.iter().position(|v| *v == f.version));
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATOM: &str = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Old</title></feed>"#;
    const JSON: &str = r#"{"metadata": {"title": "New"}, "links": [], "navigation": []}"#;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    /// Looks behind https://books.example with a server that answers by path and by what it is asked for.
    fn look(chosen: Option<&[Version]>, server: impl Fn(&str, Version) -> (u16, &'static str)) -> Result<Vec<Found>, String> {
        look_at("https://books.example", chosen, server)
    }

    fn look_at(typed: &str, chosen: Option<&[Version]>, server: impl Fn(&str, Version) -> (u16, &'static str)) -> Result<Vec<Found>, String> {
        find_with(&url(typed), chosen, |address, accept| {
            let asked = if accept == Version::V2.accept() { Version::V2 } else { Version::V1 };
            let (status, body) = server(url(address).path(), asked);
            let mut reply = Reply::for_test(status, body.as_bytes());
            reply.url = address.into();
            Ok(reply)
        })
    }

    fn found(version: Version, path: &str) -> Found {
        let title = if version == Version::V1 { "Old" } else { "New" };
        Found { version, url: format!("https://books.example{path}"), title: title.into() }
    }

    #[test]
    fn one_version_only() {
        let old = look(None, |path, _| match path {
            "/" => (200, "<html>Login</html>"),
            "/opds" => (200, ATOM),
            _ => (404, ""),
        });
        assert_eq!(old, Ok(vec![found(Version::V1, "/opds")]));
        let new = look(None, |path, _| if path == "/opds" { (200, JSON) } else { (404, "") });
        assert_eq!(new, Ok(vec![found(Version::V2, "/opds")]));
    }

    #[test]
    fn both_versions_at_their_own_addresses() {
        let both = look(None, |path, _| match path {
            "/opds/v1.2" => (200, ATOM),
            "/opds/v2" => (200, JSON),
            _ => (404, ""),
        });
        assert_eq!(both, Ok(vec![found(Version::V2, "/opds/v2"), found(Version::V1, "/opds/v1.2")]));
    }

    #[test]
    fn both_versions_at_one_address() {
        let by_accept = |path: &str, asked| match (path, asked) {
            ("/opds", Version::V1) => (200, ATOM),
            ("/opds", Version::V2) => (200, JSON),
            _ => (404, ""),
        };
        assert_eq!(look(None, by_accept), Ok(vec![found(Version::V2, "/opds"), found(Version::V1, "/opds")]));
        assert_eq!(look(Some(&[Version::V1]), by_accept), Ok(vec![found(Version::V1, "/opds")]));
    }

    #[test]
    fn a_version_the_server_links_to() {
        let linked = |path: &str, _| match path {
            "/opds" => (200, r#"{"metadata": {"title": "New"}, "links": [{"rel": "alternate", "type": "application/atom+xml", "href": "/old/feed"}]}"#),
            "/old/feed" => (200, ATOM),
            _ => (404, ""),
        };
        assert_eq!(look(None, linked), Ok(vec![found(Version::V2, "/opds"), found(Version::V1, "/old/feed")]));
        assert_eq!(look(Some(&[Version::V1]), linked), Ok(vec![found(Version::V1, "/old/feed")]), "also when only that one is wanted");
        let elsewhere = look(None, |path, _| match path {
            "/opds" => (200, r#"{"metadata": {}, "links": [{"rel": "alternate", "type": "application/atom+xml", "href": "https://other.example/opds"}]}"#),
            _ => (404, ""),
        });
        assert_eq!(elsewhere.unwrap().len(), 1, "the login is for this server only");
    }

    #[test]
    fn no_catalog_names_what_was_tried() {
        let error = look(None, |_, _| (404, "")).unwrap_err();
        assert!(error.starts_with("No OPDS catalog found: tried https://books.example/, https://books.example/opds"), "{error}");
        let error = look(Some(&[Version::V2]), |path, _| if path == "/opds" { (200, ATOM) } else { (404, "") }).unwrap_err();
        assert!(error.starts_with("No OPDS 2.0 catalog found"), "{error}");
    }

    #[test]
    fn a_refused_login_or_a_broken_server_is_told_apart() {
        let refused = "books.example didn't accept the user name or password";
        assert_eq!(look(None, |path, _| if path == "/opds" { (401, "") } else { (404, "") }).unwrap_err(), refused);
        assert_eq!(look(None, |_, _| (403, "")).unwrap_err(), refused);
        assert_eq!(look(None, |_, _| (503, "")).unwrap_err(), "books.example answered with an error (503)");
        // A closed page of the site doesn't hide the catalog beside it.
        let open = look(None, |path, _| if path == "/opds" { (200, ATOM) } else { (403, "") });
        assert_eq!(open, Ok(vec![found(Version::V1, "/opds")]));
    }

    #[test]
    fn an_unreachable_server_is_asked_once() {
        let asked = std::cell::Cell::new(0);
        let error = find_with(&url("https://books.example"), None, |_, _| {
            asked.set(asked.get() + 1);
            Err("books.example: timed out".into())
        });
        assert_eq!((error.unwrap_err().as_str(), asked.get()), ("books.example: timed out", 1));
    }

    #[test]
    fn looks_at_the_usual_addresses() {
        let paths = |typed: &str| addresses(&url(typed)).iter().map(|a| a.path().to_string()).collect::<Vec<_>>();
        assert_eq!(paths("https://books.example"), ["/", "/opds", "/opds/v2", "/opds/v1.2"]);
        assert_eq!(paths("https://books.example/opds"), ["/opds", "/opds/opds", "/opds/v2", "/opds/v1.2", "/opds/opds/v2", "/opds/opds/v1.2"]);
        assert_eq!(paths("https://books.example/books/")[..3], ["/books/", "/books/opds", "/opds"]);
        let typed = look_at("https://books.example/my/feed", None, |path, _| if path == "/my/feed" { (200, ATOM) } else { (404, "") });
        assert_eq!(typed, Ok(vec![found(Version::V1, "/my/feed")]));
    }

    #[test]
    fn follows_a_redirect_within_the_site_only() {
        let settle = |typed: &str, landed: &str| settled(&url(typed), url(landed)).to_string();
        assert_eq!(settle("https://books.example/opds", "https://www.books.example/opds/?x=1"), "https://www.books.example/opds");
        assert_eq!(settle("http://books.example/", "https://books.example/login"), "https://books.example/");
        assert_eq!(settle("https://books.example/", "https://books.example/login"), "https://books.example/");
        assert_eq!(settle("https://books.example/", "https://login.example/"), "https://books.example/", "another site");
        assert_eq!(settle("https://books.example/", "http://www.books.example/"), "https://books.example/", "never down to http");
    }
}
