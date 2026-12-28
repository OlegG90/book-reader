//! HTTP for the catalogs and sync: GET and PUT with the server's login,
//! HTTP Basic (Calibre-Web-Automated) or Digest (the Calibre Content Server).

use md5::{Digest, Md5};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use ureq::config::RedirectAuthHeaders;
use ureq::tls::TlsConfig;
use ureq::{Agent, ResponseExt};

/// A server login.
#[derive(Clone)]
pub struct Login {
    pub user: String,
    pub password: String,
}

/// How a request offers the login.
#[derive(Clone, Copy, PartialEq)]
pub enum Auth {
    /// When the server asks for it, the way it asks: a Digest server never
    /// sees the password itself. A server that asked for Basic once gets it
    /// with the first request from then on.
    OnChallenge,
    /// Basic with the first request, for a service that never asks (CWA's KOSync).
    Basic,
}

#[cfg(test)]
impl Reply {
    /// An answer for tests elsewhere.
    pub fn for_test(status: u16, body: &[u8]) -> Self {
        Self::for_test_from("", status, body)
    }

    /// The same, from an address.
    pub fn for_test_from(url: &str, status: u16, body: &[u8]) -> Self {
        Reply { status, url: url.into(), body: body.to_vec(), challenge: None }
    }
}

/// Servers (origins) that asked for Basic: they get it without asking again.
static BASIC_SERVERS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// What a request brought back.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    /// Where it came from, after any redirects.
    pub url: String,
    pub body: Vec<u8>,
    /// The `WWW-Authenticate` header, on a 401.
    challenge: Option<String>,
}

/// The largest download accepted: a big illustrated book, with room to spare.
/// A book handed to the app on Android has the same cap (`MAX_OUTSIDE_BYTES`
/// in `SystemPlugin.kt`).
const MAX_BODY: u64 = 300 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(60);
/// How long to wait for a server to pick up: one that is off says nothing at all.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// TLS for the app's requests: rustls on ring, whatever provider the process has.
// ring's provider is deprecated for lacking post-quantum key exchange; the app
// stays on it with SyncKit, as aws-lc-rs would add a C build with cmake.
#[allow(deprecated)]
fn tls() -> TlsConfig {
    TlsConfig::builder().unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider())).build()
}

/// One client for the app, so connections to a server are reused.
fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            // 401 is an answer to act on (Digest), not an error.
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .user_agent(concat!("BookReader/", env!("CARGO_PKG_VERSION")))
            .redirect_auth_headers(RedirectAuthHeaders::SameHost)
            .tls_config(tls())
            .build()
            .into()
    })
}

/// GET `url`, with the login if there is one.
pub fn get(url: &str, login: Option<&Login>, auth: Auth, accept: &str) -> Result<Reply, String> {
    send(url, login, auth, accept, None)
}

/// Where `url` leads after redirects, even to another server. Asks without
/// a login, so none can leave the server it is for.
pub fn landing(url: &str) -> Result<url::Url, String> {
    let response = agent().get(url).call().map_err(|e| failure(&e, url))?;
    url::Url::parse(&response.get_uri().to_string()).map_err(|e| e.to_string())
}

/// PUT a JSON body to `url`.
pub fn put_json(url: &str, login: Option<&Login>, auth: Auth, accept: &str, body: &str) -> Result<Reply, String> {
    send(url, login, auth, accept, Some(body))
}

/// A GET, or with a body a PUT.
fn send(url: &str, login: Option<&Login>, auth: Auth, accept: &str, body: Option<&str>) -> Result<Reply, String> {
    let origin = origin_of(url);
    let basic_first = login.is_some() && (auth == Auth::Basic || BASIC_SERVERS.lock().unwrap().contains(&origin));
    let first = if basic_first { login.map(basic_header) } else { None };
    let reply = request(url, accept, first.as_deref(), body)?;
    let Some(login) = login.filter(|_| reply.status == 401 && !basic_first) else { return Ok(reply) };
    let challenge = reply.challenge.as_deref().unwrap_or_default();
    let header = match DigestChallenge::parse(challenge) {
        Some(digest) => {
            let method = if body.is_some() { "PUT" } else { "GET" };
            digest.header(login, method, &request_uri(url), &new_cnonce())
        }
        None if challenge.trim_start().to_ascii_lowercase().starts_with("basic") => basic_header(login),
        None => return Ok(reply),
    };
    let reply = request(url, accept, Some(&header), body)?;
    if reply.status != 401 && header.starts_with("Basic") {
        BASIC_SERVERS.lock().unwrap().insert(origin);
    }
    Ok(reply)
}

/// The headers every request carries.
fn headers<B>(req: ureq::RequestBuilder<B>, accept: &str, auth: Option<&str>) -> ureq::RequestBuilder<B> {
    let req = req.header("Accept", accept);
    match auth {
        Some(auth) => req.header("Authorization", auth),
        None => req,
    }
}

fn request(url: &str, accept: &str, auth: Option<&str>, body: Option<&str>) -> Result<Reply, String> {
    let response = match body {
        Some(body) => headers(agent().put(url), accept, auth).header("Content-Type", "application/json").send(body),
        None => headers(agent().get(url), accept, auth).call(),
    };
    finish(response, url)
}

/// Reads a request's answer, failing closed on errors and off-server redirects.
fn finish(response: Result<ureq::http::Response<ureq::Body>, ureq::Error>, url: &str) -> Result<Reply, String> {
    let failed = |e: ureq::Error| failure(&e, url);
    let mut response = response.map_err(failed)?;
    // A redirect may not lead off the server the request was meant for.
    let answered = response.get_uri().to_string();
    if origin_of(&answered) != origin_of(url) {
        return Err(format!("{} sent the request on to another server", host_of(url)));
    }
    let status = response.status().as_u16();
    let challenge = response.headers().get("www-authenticate").and_then(|v| v.to_str().ok()).map(str::to_string);
    let body = response.body_mut().with_config().limit(MAX_BODY).read_to_vec().map_err(failed)?;
    Ok(Reply { status, url: answered, body, challenge })
}

/// Why a request got no answer, as a sentence for the reader. Only what has no
/// plain words of its own keeps the system's.
fn failure(error: &ureq::Error, url: &str) -> String {
    use std::io::ErrorKind;
    let host = host_of(url);
    let not_found = || format!("{host} wasn't found: check the address and the internet connection");
    let insecure = || format!("The secure connection to {host} failed: its certificate may not be valid");
    match error {
        ureq::Error::Timeout(ureq::Timeout::Connect) | ureq::Error::ConnectionFailed => format!("{host} doesn't answer"),
        ureq::Error::Timeout(_) => format!("{host} took too long to answer"),
        ureq::Error::HostNotFound => not_found(),
        ureq::Error::TooManyRedirects => format!("{host} keeps sending the request on"),
        ureq::Error::BodyExceedsLimit(_) => format!("{host} sent more than the app can take"),
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => insecure(),
        ureq::Error::Io(e) => match e.kind() {
            ErrorKind::ConnectionRefused => format!("Nothing answers at this address on {host}: the server may be off, or its port another"),
            ErrorKind::TimedOut => format!("{host} doesn't answer"),
            ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => {
                format!("{host} broke the connection off")
            }
            ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable | ErrorKind::NetworkDown => {
                format!("{host} can't be reached: check the network connection")
            }
            // How rustls reports a certificate or handshake it doesn't take.
            ErrorKind::InvalidData => insecure(),
            // A name that isn't known has no kind: Windows numbers it, the other systems say so.
            _ if matches!(e.raw_os_error(), Some(11001..=11004)) || e.to_string().contains("lookup address") => not_found(),
            _ => format!("{host} can't be reached ({e})"),
        },
        other => format!("{host} can't be reached ({other})"),
    }
}

/// Whether a server is on the home network: a private or link-local address,
/// a name without a domain, or one under `.local`, `.lan`, `.home.arpa` or
/// `.internal`. Tailscale (`100.64.0.0/10`, `*.ts.net`) goes through its VPN,
/// and this device itself is not the network. Android 17 asks the reader
/// before the app reaches such a host (see `platform::may_reach`).
pub fn on_home_network(url: &str) -> bool {
    match url::Url::parse(url.trim()).ok().and_then(|u| u.host().map(|h| h.to_owned())) {
        Some(url::Host::Ipv4(ip)) => ip.is_private() || ip.is_link_local(),
        // Unique local (fc00::/7, but for Tailscale's fd7a:115c:a1e0::/48) and link-local (fe80::/10).
        Some(url::Host::Ipv6(ip)) => {
            let [a, b, c, ..] = ip.segments();
            ((a & 0xfe00) == 0xfc00 && [a, b, c] != [0xfd7a, 0x115c, 0xa1e0]) || (a & 0xffc0) == 0xfe80
        }
        Some(url::Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            (!name.contains('.') && name != "localhost") || [".local", ".lan", ".home.arpa", ".internal"].iter().any(|d| name.ends_with(d))
        }
        None => false,
    }
}

/// Scheme, host and port of a URL ("" if it isn't one).
fn origin_of(url: &str) -> String {
    url::Url::parse(url).map(|u| u.origin().ascii_serialization()).unwrap_or_default()
}

/// "host" of a URL, for messages.
fn host_of(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| url.to_string())
}

/// The path and query a Digest response is computed over.
fn request_uri(url: &str) -> String {
    use url::Position;
    url::Url::parse(url).map_or_else(|_| url.to_string(), |u| u[Position::BeforePath..Position::AfterQuery].to_string())
}

fn basic_header(login: &Login) -> String {
    use base64::Engine;
    let raw = format!("{}:{}", login.user, login.password);
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(raw))
}

fn md5_hex(text: &str) -> String {
    hex(&Md5::digest(text.as_bytes()))
}

/// Bytes as lowercase hex digits, the usual form of an MD5 or a SHA-256.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A client nonce: unique per request, needn't be secret.
fn new_cnonce() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    md5_hex(&format!("{}-{}", crate::clock::now_nanos(), COUNTER.fetch_add(1, Ordering::Relaxed)))[..16].to_string()
}

/// A `WWW-Authenticate: Digest ...` challenge (RFC 2617, MD5).
#[derive(Debug, PartialEq)]
struct DigestChallenge {
    realm: String,
    nonce: String,
    opaque: Option<String>,
    /// "auth" when the server offers it.
    qop: Option<String>,
}

impl DigestChallenge {
    fn parse(header: &str) -> Option<DigestChallenge> {
        let rest = header.trim().strip_prefix("Digest").or_else(|| header.trim().strip_prefix("digest"))?;
        let mut params = std::collections::HashMap::new();
        for part in split_params(rest) {
            if let Some((key, value)) = part.split_once('=') {
                params.insert(key.trim().to_ascii_lowercase(), value.trim().trim_matches('"').to_string());
            }
        }
        if params.get("algorithm").is_some_and(|a| !a.eq_ignore_ascii_case("MD5")) {
            return None;
        }
        Some(DigestChallenge {
            realm: params.remove("realm")?,
            nonce: params.remove("nonce")?,
            opaque: params.remove("opaque"),
            qop: params.remove("qop").filter(|q| q.split(',').any(|o| o.trim() == "auth")).map(|_| "auth".into()),
        })
    }

    fn header(&self, login: &Login, method: &str, uri: &str, cnonce: &str) -> String {
        let ha1 = md5_hex(&format!("{}:{}:{}", login.user, self.realm, login.password));
        let ha2 = md5_hex(&format!("{method}:{uri}"));
        let nc = "00000001";
        let response = match &self.qop {
            Some(qop) => md5_hex(&format!("{ha1}:{}:{nc}:{cnonce}:{qop}:{ha2}", self.nonce)),
            None => md5_hex(&format!("{ha1}:{}:{ha2}", self.nonce)),
        };
        let mut header = format!(
            r#"Digest username="{}", realm="{}", nonce="{}", uri="{uri}", response="{response}", algorithm=MD5"#,
            login.user, self.realm, self.nonce
        );
        if let Some(qop) = &self.qop {
            header.push_str(&format!(r#", qop={qop}, nc={nc}, cnonce="{cnonce}""#));
        }
        if let Some(opaque) = &self.opaque {
            header.push_str(&format!(r#", opaque="{opaque}""#));
        }
        header
    }
}

/// Splits `a="x, y", b=z` at the commas outside quotes.
fn split_params(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quoted) = (0, false);
    for (i, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                parts.push(&text[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a TLS provider ureq would panic here instead of greeting the server.
    #[test]
    fn an_https_request_starts_a_tls_handshake() {
        use std::io::Read;
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}/", server.local_addr().unwrap());
        let (greeted, greeting) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut first = [0; 1];
            server.accept().unwrap().0.read_exact(&mut first).unwrap();
            let _ = greeted.send(first[0]);
        });
        assert!(get(&url, None, Auth::Basic, "*/*").is_err());
        // 22 is a TLS handshake record: the client's hello.
        assert_eq!(greeting.recv_timeout(Duration::from_secs(10)), Ok(22));
    }

    #[test]
    fn a_home_server_is_told_from_one_away() {
        for home in ["http://corn:5000/Sync/Books", "http://192.168.1.20:8083/opds", "https://nas.local/dav", "http://10.0.0.2", "http://nas.home.arpa.", "http://[fd00::5]:8083/", "http://[fe80::1]/"] {
            assert!(on_home_network(home), "{home}");
        }
        for away in ["https://dav.example.com/Books", "http://100.101.102.103/dav", "http://[fd7a:115c:a1e0::1]/", "https://nas.tail1234.ts.net/", "http://203.0.113.5", "http://localhost:8083", "http://127.0.0.1/", "not an address"] {
            assert!(!on_home_network(away), "{away}");
        }
    }

    #[test]
    fn digest_matches_rfc_2617() {
        let challenge = DigestChallenge::parse(
            r#"Digest realm="testrealm@host.com", qop="auth,auth-int", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#,
        )
        .unwrap();
        let login = Login { user: "Mufasa".into(), password: "Circle Of Life".into() };
        let header = challenge.header(&login, "GET", "/dir/index.html", "0a4f113b");
        assert!(header.contains(r#"response="6629fae49393a05397450978507c4ef1""#), "{header}");
        assert!(header.contains("qop=auth, nc=00000001"), "{header}");
        assert!(header.contains(r#"opaque="5ccc069c403ebaf9f0171e9517f40e41""#), "{header}");
    }

    #[test]
    fn other_challenges_are_not_digest() {
        assert_eq!(DigestChallenge::parse(r#"Basic realm="CWA""#), None);
        assert_eq!(DigestChallenge::parse(r#"Digest realm="x", nonce="y", algorithm=SHA-256"#), None);
    }

    #[test]
    fn request_uris_keep_the_query() {
        assert_eq!(request_uri("https://h/opds/search?query=a%20b"), "/opds/search?query=a%20b");
        assert_eq!(request_uri("https://h/opds"), "/opds");
    }

    #[test]
    fn basic_auth() {
        let login = Login { user: "Aladdin".into(), password: "open sesame".into() };
        assert_eq!(basic_header(&login), "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==");
    }

    #[test]
    fn a_failed_request_reads_as_a_sentence() {
        use std::io::{Error, ErrorKind};
        let says = |error: ureq::Error| failure(&error, "https://books.example/opds");
        assert_eq!(says(ureq::Error::Timeout(ureq::Timeout::Connect)), "books.example doesn't answer");
        assert_eq!(says(ureq::Error::Timeout(ureq::Timeout::Global)), "books.example took too long to answer");
        let unknown = "books.example wasn't found: check the address and the internet connection";
        assert_eq!(says(ureq::Error::HostNotFound), unknown);
        assert_eq!(says(ureq::Error::Io(Error::from_raw_os_error(11001))), unknown);
        assert_eq!(says(ureq::Error::Io(Error::other("failed to lookup address information: No address"))), unknown);
        assert!(says(ureq::Error::Io(ErrorKind::ConnectionRefused.into())).starts_with("Nothing answers at this address on books.example"));
        assert!(says(ureq::Error::Io(ErrorKind::InvalidData.into())).contains("certificate"));
        assert_eq!(says(ureq::Error::Io(Error::other("odd"))), "books.example can't be reached (odd)");
    }

    #[test]
    fn a_closed_port_and_an_unknown_name_are_told_apart() {
        // A port the system never hands out: one just freed can go to another test's server.
        let closed = landing("http://127.0.0.1:1/").unwrap_err();
        assert!(closed.starts_with("Nothing answers"), "{closed}");
        // A name that never exists (RFC 6761).
        assert!(landing("http://books.invalid/").unwrap_err().starts_with("books.invalid wasn't found"));
    }
}
