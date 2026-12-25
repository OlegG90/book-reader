//! Adding a catalog: finding what is behind the address the reader typed,
//! and in which versions of OPDS. This only looks and saves nothing; what
//! the reader then keeps is up to the caller.

use crate::catalog::{refused, too_many};
use crate::net::{self, Auth, Login, Reply};
use crate::opds::Version;
use serde::Serialize;
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use url::Url;

/// A catalog found on a server, in one version of the format.
#[derive(Debug, PartialEq, Serialize)]
pub struct Found {
    pub version: Version,
    pub url: String,
    /// The catalog's own name ("" when it gives none).
    pub title: String,
}

/// Why no catalog was found.
#[derive(Debug, PartialEq)]
pub struct Failure {
    pub message: String,
    /// The server is out of reach or out of order, which says nothing about
    /// the catalog: it may be there later.
    pub offline: bool,
}

impl Failure {
    /// The server answered, and there is no catalog for this reader.
    fn answered(message: String) -> Self {
        Failure { message, offline: false }
    }

    /// The server can't say now.
    fn offline(message: String) -> Self {
        Failure { message, offline: true }
    }
}

/// The versions looked for, the one to prefer first.
const VERSIONS: [Version; 2] = [Version::V2, Version::V1];

/// After this long a failed request ends the search: a server that hangs at
/// one address would keep the reader waiting at each of them.
const PATIENCE: Duration = Duration::from_secs(30);

/// Finds the catalogs behind `typed`, at most one in each version, the
/// preferred version first. With `chosen` versions it finds exactly those,
/// or fails. `login` is the one being saved, so a refused password never
/// replaces a working one.
pub fn find(typed: &Url, chosen: Option<&[Version]>, login: Option<&Login>) -> Result<Vec<Found>, Failure> {
    let address = settled(typed, net::landing(typed.as_str()).map_err(Failure::offline)?);
    find_with(&address, chosen, login.is_some(), |url, accept| net::get(url, login, Auth::OnChallenge, accept))
}

/// The typed address on the server it really leads to: the same site with or
/// without `www.`, or moved up to https. Any other redirect (to another site
/// or port) is ignored, as the login is meant for the server the reader typed.
fn settled(typed: &Url, landed: Url) -> Url {
    let site = |url: &Url| url.host_str().map(|h| h.trim_start_matches("www.").to_string());
    let same_door = landed.scheme() == typed.scheme() && landed.port() == typed.port();
    let secured = typed.scheme() == "http" && landed.scheme() == "https";
    if landed.origin() == typed.origin() || site(&landed) != site(typed) || !(same_door || secured) {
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
/// there the usual places of a server that keeps each version apart. From
/// one such place (a catalog being edited) the others are looked at too.
fn addresses(typed: &Url) -> VecDeque<Url> {
    let mut root = typed.clone();
    root.set_path("/");
    let path = typed.path().trim_end_matches('/');
    let above = ["/v2", "/v1.2"].iter().find_map(|v| path.strip_suffix(v)).filter(|p| p.ends_with("/opds")).map(|path| {
        let mut above = typed.clone();
        above.set_path(path);
        above
    });
    let below = (!path.ends_with("/opds")).then(|| under(typed, "opds"));
    let bases: Vec<Url> = [typed.clone()].into_iter().chain(above).chain(below).chain([under(&root, "opds")]).collect();
    let versioned = bases.iter().filter(|b| b.path().trim_end_matches('/').ends_with("/opds")).flat_map(|b| [under(b, "v2"), under(b, "v1.2")]);
    let mut addresses = VecDeque::new();
    for address in bases.iter().cloned().chain(versioned) {
        if !addresses.contains(&address) {
            addresses.push_back(address);
        }
    }
    addresses
}

/// `find` from a settled address, with the requests made by `get` (address,
/// accepted types). The search goes the same way whatever is chosen, so a
/// version offered once is found again when the reader takes it.
fn find_with(
    typed: &Url,
    chosen: Option<&[Version]>,
    has_login: bool,
    get: impl Fn(&str, &str) -> Result<Reply, String>,
) -> Result<Vec<Found>, Failure> {
    let server = typed.host_str().unwrap_or("The server");
    let needed = chosen.unwrap_or(&VERSIONS);
    let has = |found: &[Found], version: Version| found.iter().any(|f| f.version == version);
    let started = Instant::now();
    let mut queue = addresses(typed);
    let mut tried: Vec<Url> = Vec::new();
    let mut found: Vec<Found> = Vec::new();
    // Why nothing was found, when the server said more than "not here".
    let mut trouble: Option<Failure> = None;
    'search: while let Some(address) = queue.pop_front() {
        if tried.contains(&address) {
            continue;
        }
        tried.push(address.clone());
        // One address may give either version, depending on what it is asked for.
        for asked in VERSIONS {
            if needed.iter().all(|v| has(&found, *v)) {
                break 'search;
            }
            if has(&found, asked) {
                continue;
            }
            let reply = match get(address.as_str(), asked.accept()) {
                Ok(reply) => reply,
                Err(e) => {
                    trouble.get_or_insert(Failure::answered(e));
                    if started.elapsed() > PATIENCE {
                        break 'search;
                    }
                    break;
                }
            };
            match reply.status {
                200..=299 => {}
                // No more tries with a wrong password: servers lock out those who keep trying.
                401 if has_login => {
                    trouble = Some(Failure::answered(refused(server)));
                    break 'search;
                }
                // Asking on would only keep the limit up. A catalog already
                // found will do, unless another version was chosen.
                429 if !found.is_empty() && chosen.is_none() => break 'search,
                429 => {
                    // A login that is missing is the reason to tell, as waiting won't help.
                    let refusal = trouble.filter(|t| found.is_empty() && t.message == refused(server));
                    return Err(refusal.unwrap_or_else(|| Failure::answered(too_many(server))));
                }
                // Says more than a server out of order at another address.
                401 | 403 => {
                    if trouble.as_ref().is_none_or(|t| t.offline) {
                        trouble = Some(Failure::answered(refused(server)));
                    }
                    continue;
                }
                500.. => {
                    trouble.get_or_insert_with(|| Failure::offline(format!("{server} answered with an error ({})", reply.status)));
                    continue;
                }
                _ => continue,
            }
            // A server may ignore what it was asked for, so see what it is.
            let read = VERSIONS.iter().find_map(|v| Some((*v, v.parse_feed(&reply.body, &reply.url).ok()?)));
            let Some((version, feed)) = read else { continue };
            if let Some(other) = feed.alternate.and_then(|a| Url::parse(&a).ok()).filter(|a| a.origin() == typed.origin()) {
                queue.push_front(other);
            }
            if !has(&found, version) {
                found.push(Found { version, url: reply.url, title: feed.title });
            }
        }
    }
    if let Some(trouble) = trouble.filter(|_| found.is_empty()) {
        return Err(trouble);
    }
    let missing = chosen.and_then(|c| c.iter().find(|v| !has(&found, **v)));
    if found.is_empty() || missing.is_some() {
        let tried: Vec<&str> = tried.iter().map(Url::as_str).collect();
        let message = format!("No {} catalog found: tried {}", missing.map_or("OPDS", |v| v.label()), tried.join(", "));
        return Err(Failure::answered(message));
    }
    found.retain(|f| needed.contains(&f.version));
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
        find_with(&url(typed), chosen, false, |address, accept| {
            let asked = if accept == Version::V2.accept() { Version::V2 } else { Version::V1 };
            let (status, body) = server(url(address).path(), asked);
            Ok(Reply::for_test_from(address, status, body.as_bytes()))
        })
        .map_err(|failure| failure.message)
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
        // Only the 2.0 feed gives it, and only to those who ask for 2.0.
        let linked = |path: &str, asked| match path {
            "/opds" if asked == Version::V2 => (200, r#"{"metadata": {"title": "New"}, "navigation": [], "links": [{"rel": "alternate", "type": "application/atom+xml;profile=opds-catalog", "href": "/old/feed"}]}"#),
            "/old/feed" => (200, ATOM),
            _ => (404, ""),
        };
        assert_eq!(look(None, linked), Ok(vec![found(Version::V2, "/opds"), found(Version::V1, "/old/feed")]));
        assert_eq!(look(Some(&[Version::V1]), linked), Ok(vec![found(Version::V1, "/old/feed")]), "also when only that one is wanted");
        let elsewhere = look(None, |path, _| match path {
            "/opds" => (200, r#"{"metadata": {}, "navigation": [], "links": [{"rel": "alternate", "type": "application/atom+xml;profile=opds-catalog", "href": "https://other.example/opds"}]}"#),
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
        let private = look(None, |path, _| if path == "/opds" { (200, ATOM) } else { (401, "") });
        assert_eq!(private, Ok(vec![found(Version::V1, "/opds")]));
        // Nor is it blamed for a version the server doesn't have.
        let error = look(Some(&[Version::V2]), |path, _| if path == "/opds" { (200, ATOM) } else { (403, "") }).unwrap_err();
        assert!(error.starts_with("No OPDS 2.0 catalog found"), "{error}");
    }

    #[test]
    fn only_a_server_out_of_order_may_have_the_catalog_later() {
        let offline = |server: fn(&str) -> u16| {
            let get = |address: &str, _: &str| Ok(Reply::for_test_from(address, server(url(address).path()), b""));
            find_with(&url("https://books.example"), None, false, get).unwrap_err().offline
        };
        assert!(offline(|_| 503));
        assert!(!offline(|_| 404));
        assert!(!offline(|_| 401));
        assert!(!offline(|path| if path == "/opds" { 401 } else { 503 }), "a refused login is the answer");
    }

    #[test]
    fn a_wrong_password_is_tried_once() {
        let asked = std::cell::Cell::new(0);
        let error = find_with(&url("https://books.example"), None, true, |_, _| {
            asked.set(asked.get() + 1);
            Ok(Reply::for_test(401, b""))
        });
        assert_eq!((error.unwrap_err().message.as_str(), asked.get()), ("books.example didn't accept the user name or password", 1));
    }

    #[test]
    fn a_server_that_limits_requests_is_asked_no_more() {
        let limited = "books.example takes no more requests for now: wait a minute, then try again";
        for chosen in [None, Some(&[Version::V1][..])] {
            let asked = std::cell::Cell::new(0);
            let error = look(chosen, |_, _| {
                asked.set(asked.get() + 1);
                (429, "")
            });
            assert_eq!((error.unwrap_err().as_str(), asked.get()), (limited, 1));
        }
        let asked = std::cell::Cell::new(0);
        let one_then_limited = |path: &str, version| match (path, version) {
            ("/opds", Version::V2) => (200, JSON),
            ("/", _) => (404, ""),
            _ => {
                asked.set(asked.get() + 1);
                (429, "")
            }
        };
        assert_eq!(look(None, one_then_limited), Ok(vec![found(Version::V2, "/opds")]), "what was found is kept");
        assert_eq!(asked.get(), 1);
        assert_eq!(look(Some(&[Version::V1]), one_then_limited).unwrap_err(), limited, "not that the server lacks it");
        let refused_then_limited = look(None, |path, _| if path == "/" { (401, "") } else { (429, "") });
        assert_eq!(refused_then_limited.unwrap_err(), "books.example didn't accept the user name or password");
    }

    #[test]
    fn a_server_that_fails_on_the_other_version() {
        let picky = look(None, |path, asked| if path == "/opds" && asked == Version::V1 { (200, ATOM) } else { (500, "") });
        assert_eq!(picky, Ok(vec![found(Version::V1, "/opds")]));
    }

    #[test]
    fn a_failed_request_doesnt_end_the_search() {
        let search = |catalog: &'static str| {
            find_with(&url("https://books.example"), None, false, |address, _| match url(address).path() {
                "/" => Err("books.example sent the request on to another server".into()),
                path if path == catalog => Ok(Reply::for_test_from(address, 200, ATOM.as_bytes())),
                _ => Ok(Reply::for_test(404, b"")),
            })
        };
        assert_eq!(search("/opds"), Ok(vec![found(Version::V1, "/opds")]));
        assert_eq!(search("/nowhere").unwrap_err(), Failure::answered("books.example sent the request on to another server".into()));
    }

    #[test]
    fn looks_at_the_usual_addresses() {
        let paths = |typed: &str| addresses(&url(typed)).iter().map(|a| a.path().to_string()).collect::<Vec<_>>();
        assert_eq!(paths("https://books.example"), ["/", "/opds", "/opds/v2", "/opds/v1.2"]);
        assert_eq!(paths("https://books.example/opds"), ["/opds", "/opds/v2", "/opds/v1.2"]);
        let beside = paths("https://books.example/books/opds/v2");
        assert!(beside.iter().any(|p| p == "/books/opds") && beside.iter().any(|p| p == "/books/opds/v1.2"), "{beside:?}");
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
        assert_eq!(settle("http://books.example:8083/", "http://books.example:5000/"), "http://books.example:8083/", "another port");
    }
}
