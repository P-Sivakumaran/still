//! Authenticated media URLs, the next sync path, and the ciphertext hash gate.
//!
//! Spec v1.11 downloads live at `/_matrix/client/v1/media/...`. The access
//! token goes in the Authorization header on that homeserver request. A 307
//! or 308, the CDN case in `authed-content-repo.yaml`, is followed once the
//! bearer is removed. `/sync` lives under `/_matrix/client/v3`. `since` is
//! the previous `next_batch`, and `timeout` is how long the server may wait
//! before an empty response. `https://` uses rustls. The encryption module
//! says clients must verify the SHA-256 of the ciphertext before using the bytes.

use anyhow::{bail, Context, Result};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::sync::{Arc, Once};
use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mxc {
    pub server: String,
    pub media_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UseDecision {
    Use,
    Refuse(&'static str),
}

pub fn parse_mxc(uri: &str) -> Option<Mxc> {
    let rest = uri.strip_prefix("mxc://")?;
    if rest.contains(['?', '#', ' ', '\r', '\n']) {
        return None;
    }
    let (server, media_id) = rest.split_once('/')?;
    // Both parts land in a request that carries the bearer, so `..`, `/`, and `%` are refused.
    let server_ok = server.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.:[]".contains(&b));
    let id_ok = media_id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
    if server.is_empty() || media_id.is_empty() || !server_ok || !id_ok || server.starts_with('.') {
        return None;
    }
    Some(Mxc { server: server.to_string(), media_id: media_id.to_string() })
}

pub fn download_path(mxc: &Mxc) -> String {
    format!("/_matrix/client/v1/media/download/{}/{}", mxc.server, mxc.media_id)
}

pub fn thumbnail_path(mxc: &Mxc) -> String {
    format!("/_matrix/client/v1/media/thumbnail/{}/{}", mxc.server, mxc.media_id)
}

/// Desired still size. `width` and `height` are required. `animated` is omitted
/// so the server should return a still, not a GIF or APNG.
pub fn thumbnail_query(mxc: &Mxc) -> String {
    format!("{}?width=320&height=240&method=scale", thumbnail_path(mxc))
}

pub fn media_path(mxc: &Mxc, prefetch: bool) -> String {
    if prefetch { thumbnail_query(mxc) } else { download_path(mxc) }
}

/// `since` is the `next_batch` from the previous `/sync`. The first sync omits it.
/// `timeout_ms` is the server's long-poll wait. `0` means return immediately.
pub fn sync_path(since: Option<&str>, timeout_ms: Option<u64>) -> String {
    let mut pairs = Vec::new();
    if let Some(token) = since.map(str::trim).filter(|token| !token.is_empty()) {
        pairs.push(format!("since={}", query_escape(token)));
    }
    if let Some(timeout) = timeout_ms {
        pairs.push(format!("timeout={timeout}"));
    }
    if pairs.is_empty() {
        "/_matrix/client/v3/sync".to_string()
    } else {
        format!("/_matrix/client/v3/sync?{}", pairs.join("&"))
    }
}

fn query_escape(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Thumbnails are fetched without asking each time, so the token may only go out
/// over https, or over http to this machine.
pub fn check_homeserver(base: &str) -> Result<()> {
    let target = parse_http_url(base)?;
    if base.contains(['?', '#', '@', ' ', '\r', '\n']) {
        bail!("homeserver url must be a plain https address");
    }
    if !target.tls && !matches!(target.host.as_str(), "127.0.0.1" | "localhost") {
        bail!("refusing to send the access token over http to {}", target.host);
    }
    Ok(())
}

pub fn bearer(token: &str) -> Option<String> {
    let token = token.trim();
    if token.is_empty() || token.contains(['\r', '\n']) {
        None
    } else {
        Some(format!("Bearer {token}"))
    }
}

/// Encrypted attachments must carry `file.hashes.sha256` (unpadded base64).
/// View-once is refused even when the hash matches. Plain media has no hash.
pub fn decide_use(view_once: bool, encrypted: bool, bytes: &[u8], hash: Option<&str>) -> UseDecision {
    if view_once {
        return UseDecision::Refuse("view-once");
    }
    if encrypted {
        let Some(expected) = hash.filter(|value| !value.is_empty()) else {
            return UseDecision::Refuse("missing-hash");
        };
        if !ciphertext_matches(bytes, expected) {
            return UseDecision::Refuse("hash-mismatch");
        }
    }
    UseDecision::Use
}

pub fn ciphertext_matches(bytes: &[u8], unpadded_b64: &str) -> bool {
    let Ok(expected) = STANDARD_NO_PAD.decode(unpadded_b64.trim().trim_end_matches('=')) else {
        return false;
    };
    Sha256::digest(bytes).as_slice() == expected.as_slice()
}

pub fn http_get(url: &str, token: &str) -> Result<Vec<u8>> {
    http_get_with(url, token, Duration::from_secs(5), None)
}

/// `wait` is how long this process holds the connection open. `roots_pem`
/// replaces the public root set, which is how a private homeserver CA is trusted.
pub fn http_get_with(url: &str, token: &str, wait: Duration, roots_pem: Option<&[u8]>) -> Result<Vec<u8>> {
    http_get_capped(url, token, wait, roots_pem, usize::MAX)
}

/// The same request, refused once the response passes `cap` bytes.
pub fn http_get_capped(url: &str, token: &str, wait: Duration, roots_pem: Option<&[u8]>, cap: usize) -> Result<Vec<u8>> {
    let authorization = bearer(token).context("refusing an empty or folded access token")?;
    http_exchange(url, Some(authorization), 0, wait, roots_pem, cap)
}

fn http_exchange(
    url: &str,
    authorization: Option<String>,
    hops: u8,
    wait: Duration,
    roots_pem: Option<&[u8]>,
    cap: usize,
) -> Result<Vec<u8>> {
    if hops > 3 {
        bail!("media redirect limit");
    }
    if url.contains("access_token=") {
        bail!("refusing a media url that carries an access token");
    }
    let target = parse_http_url(url)?;
    let mut tcp = connect(&target, wait)?;
    let slice = wait.clamp(Duration::from_millis(20), Duration::from_millis(200));
    tcp.set_read_timeout(Some(slice))?;
    let auth_line = match &authorization {
        Some(value) => format!("Authorization: {value}\r\n"),
        None => String::new(),
    };
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\n{auth_line}Connection: close\r\n\r\n",
        path = target.path,
        host = target.host_header(),
    );
    let raw = if target.tls {
        let mut tls = tls_client(tcp, &target.host, roots_pem)?;
        tls.write_all(request.as_bytes())?;
        read_response(&mut tls, wait, cap)?
    } else {
        tcp.write_all(request.as_bytes())?;
        read_response(&mut tcp, wait, cap)?
    };
    let sep = raw.windows(4).position(|window| window == b"\r\n\r\n").context("media response had no header end")?;
    let head = String::from_utf8_lossy(&raw[..sep]);
    let status = head.lines().next().context("media response had no status")?;
    let code = status.split_whitespace().nth(1).context("media status had no code")?;
    if code == "307" || code == "308" {
        let location = header_value(&head, "location").context("media redirect had no location")?;
        let next = resolve_location(&target, location)?;
        return http_exchange(&next, None, hops + 1, wait, roots_pem, cap);
    }
    if matches!(code, "301" | "302" | "303") {
        bail!("refusing media redirect {code}");
    }
    if code != "200" {
        bail!("media download status {code}");
    }
    let body = &raw[sep + 4..];
    if is_chunked(&head) {
        return dechunk(body).context("media response was cut short");
    }
    if header_value(&head, "content-length").and_then(|n| n.parse::<usize>().ok()).is_some_and(|n| body.len() < n) {
        bail!("media response was cut short");
    }
    Ok(body.to_vec())
}

/// One https connection to one site, for several small files that need no login.
#[cfg(target_os = "windows")]
pub struct Site {
    host: String,
    agent: String,
    stream: StreamOwned<ClientConnection, TcpStream>,
}

#[cfg(target_os = "windows")]
impl Site {
    const WAIT: Duration = Duration::from_secs(10);

    pub fn open(host: &str, agent: &str) -> Result<Self> {
        let tcp = connect(&HttpTarget { host: host.to_string(), port: 443, path: String::new(), tls: true }, Self::WAIT)?;
        tcp.set_read_timeout(Some(Duration::from_millis(200)))?;
        Ok(Self { host: host.to_string(), agent: agent.to_string(), stream: tls_client(tcp, host, None)? })
    }

    pub fn get(&mut self, path: &str, cap: usize) -> Result<Vec<u8>> {
        write!(self.stream, "GET {path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\nAccept: */*\r\n\r\n", self.host, self.agent)?;
        self.stream.flush()?;
        let raw = read_response(&mut self.stream, Self::WAIT, cap)?;
        let sep = raw.windows(4).position(|window| window == b"\r\n\r\n").context("no header end")?;
        let head = String::from_utf8_lossy(&raw[..sep]);
        if head.split_whitespace().nth(1) != Some("200") {
            bail!("{} said {}", self.host, head.lines().next().unwrap_or(""));
        }
        let body = &raw[sep + 4..];
        if is_chunked(&head) { dechunk(body).context("cut short") } else { Ok(body.to_vec()) }
    }
}

/// Each resolved address gets `wait`, instead of the system's minute or more.
fn connect(target: &HttpTarget, wait: Duration) -> Result<TcpStream> {
    let wait = wait.max(Duration::from_millis(20));
    let mut last = None;
    for addr in (target.host.as_str(), target.port)
        .to_socket_addrs()
        .with_context(|| format!("resolve {}", target.host))?
    {
        match TcpStream::connect_timeout(&addr, wait) {
            Ok(tcp) => return Ok(tcp),
            Err(err) => last = Some(err),
        }
    }
    match last {
        Some(err) => Err(err).with_context(|| format!("connect {}", target.host)),
        None => bail!("no address for {}", target.host),
    }
}

fn is_chunked(head: &str) -> bool {
    header_value(head, "transfer-encoding").is_some_and(|value| value.to_ascii_lowercase().contains("chunked"))
}

/// None until the zero-length chunk has arrived.
fn dechunk(mut body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let end = body.windows(2).position(|pair| pair == b"\r\n")?;
        let line = std::str::from_utf8(&body[..end]).ok()?;
        let size = usize::from_str_radix(line.split(';').next()?.trim(), 16).ok()?;
        body = &body[end + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(body.get(..size)?);
        body = body[size..].strip_prefix(b"\r\n")?;
    }
}

#[allow(deprecated)] // ring has no post-quantum suites; this client does not need them
fn crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
    Arc::new(rustls::crypto::ring::default_provider())
}

fn root_store(pem: Option<&[u8]>) -> Result<RootCertStore> {
    let Some(pem) = pem else {
        return Ok(RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.into() });
    };
    let mut roots = RootCertStore::empty();
    let mut count = 0;
    for cert in CertificateDer::pem_slice_iter(pem) {
        roots.add(cert?)?;
        count += 1;
    }
    if count == 0 {
        bail!("tls root pem contained no certificate");
    }
    Ok(roots)
}

fn tls_client(tcp: TcpStream, host: &str, roots_pem: Option<&[u8]>) -> Result<StreamOwned<ClientConnection, TcpStream>> {
    let config = ClientConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()
        .context("tls protocol versions")?
        .with_root_certificates(root_store(roots_pem)?)
        .with_no_client_auth();
    let server_name = ServerName::try_from(host)
        .map_err(|err| anyhow::anyhow!("https server name {host}: {err}"))?
        .to_owned();
    let conn = ClientConnection::new(Arc::new(config), server_name).context("tls client")?;
    Ok(StreamOwned::new(conn, tcp))
}

fn read_response(stream: &mut impl Read, wait: Duration, cap: usize) -> Result<Vec<u8>> {
    let deadline = Instant::now() + wait;
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        if raw.len() > cap {
            bail!("media response is too large");
        }
        if response_complete(&raw) {
            return Ok(raw);
        }
        match stream.read(&mut buf) {
            Ok(0) => {
                if raw.is_empty() {
                    bail!("media response was empty");
                }
                return Ok(raw);
            }
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(err) if err.kind() == ErrorKind::WouldBlock || err.kind() == ErrorKind::TimedOut => {
                if Instant::now() >= deadline {
                    bail!("media response timed out");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => return Err(err.into()),
        }
    }
}

fn response_complete(raw: &[u8]) -> bool {
    let Some(sep) = raw.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&raw[..sep]);
    if is_chunked(&head) {
        return raw.ends_with(b"0\r\n\r\n") && dechunk(&raw[sep + 4..]).is_some();
    }
    let Some(length) = header_value(&head, "content-length") else {
        return false;
    };
    let Ok(length) = length.parse::<usize>() else {
        return false;
    };
    raw.len() >= sep + 4 + length
}

fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim().trim_end_matches('\r'))
    })
}

fn resolve_location(current: &HttpTarget, location: &str) -> Result<String> {
    if location.contains("access_token=") {
        bail!("refusing a media url that carries an access token");
    }
    if location.starts_with("https://") || location.starts_with("http://") {
        return Ok(location.to_string());
    }
    if let Some(path) = location.strip_prefix('/') {
        let scheme = if current.tls { "https" } else { "http" };
        return Ok(format!("{scheme}://{}/{}", current.host_header(), path));
    }
    bail!("refusing a media redirect with no absolute location")
}

struct HttpTarget {
    host: String,
    port: u16,
    path: String,
    tls: bool,
}

impl HttpTarget {
    fn host_header(&self) -> String {
        let default_port = if self.tls { 443 } else { 80 };
        if self.port == default_port { self.host.clone() } else { format!("{}:{}", self.host, self.port) }
    }
}

fn parse_http_url(url: &str) -> Result<HttpTarget> {
    let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        bail!("media url must be http or https");
    };
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, format!("/{path}")),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() || path.contains("access_token=") {
        bail!("refusing a media url that carries an access token");
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => {
            (host.to_string(), port.parse().context("media port")?)
        }
        _ => (authority.to_string(), if tls { 443 } else { 80 }),
    };
    Ok(HttpTarget { host, port, path, tls })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{fold, Bytes, Kind};
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn download_path_is_authed_v1_and_has_no_token() {
        let mxc = parse_mxc("mxc://example.org/FHyPlCeYUSFFxlgbQYZmoEoe").unwrap();
        let path = download_path(&mxc);
        assert_eq!(path, "/_matrix/client/v1/media/download/example.org/FHyPlCeYUSFFxlgbQYZmoEoe");
        assert_eq!(
            thumbnail_path(&mxc),
            "/_matrix/client/v1/media/thumbnail/example.org/FHyPlCeYUSFFxlgbQYZmoEoe"
        );
        assert!(!path.contains("access_token"));
        let thumb = thumbnail_query(&mxc);
        assert_eq!(
            thumb,
            "/_matrix/client/v1/media/thumbnail/example.org/FHyPlCeYUSFFxlgbQYZmoEoe?width=320&height=240&method=scale"
        );
        assert!(!thumb.contains("animated"));
        assert!(!thumb.contains("access_token"));
        assert_eq!(media_path(&mxc, true), thumb);
        assert_eq!(media_path(&mxc, false), path);
        assert_eq!(sync_path(None, None), "/_matrix/client/v3/sync");
        assert_eq!(sync_path(Some("s72595_4483_1934"), None), "/_matrix/client/v3/sync?since=s72595_4483_1934");
        assert_eq!(sync_path(Some("s 1"), None), "/_matrix/client/v3/sync?since=s%201");
        assert_eq!(
            sync_path(Some("s72595_4483_1934"), Some(30_000)),
            "/_matrix/client/v3/sync?since=s72595_4483_1934&timeout=30000"
        );
        assert!(!sync_path(Some("s72595_4483_1934"), Some(30_000)).contains("access_token"));
        assert!(parse_mxc("https://example.org/file").is_none());
        for hostile in ["mxc://a/../../v3/logout", "mxc://../x", "mxc://a/..", "mxc://a/%2e%2e", "mxc://a/b/c", "mxc://a@b/c"] {
            assert!(parse_mxc(hostile).is_none(), "{hostile}");
        }
    }

    #[test]
    fn the_token_goes_over_https_or_to_this_machine() {
        assert!(check_homeserver("https://matrix.example.org").is_ok());
        assert!(check_homeserver("http://127.0.0.1:8008").is_ok());
        assert!(check_homeserver("http://matrix.example.org").is_err());
        assert!(check_homeserver("http://localhost@evil.example").is_err());
    }

    #[test]
    fn a_chunked_body_is_joined_and_a_cut_one_is_not() {
        assert_eq!(dechunk(b"3\r\nabc\r\n2;x=1\r\nde\r\n0\r\n\r\n").unwrap(), b"abcde");
        assert!(dechunk(b"3\r\nabc\r\n2\r\nd").is_none());
        assert!(dechunk(b"ffffffffffffffff\r\nabc").is_none());
        assert!(bearer("").is_none());
        assert!(bearer("bad\r\nX").is_none());
        assert_eq!(bearer("tok").as_deref(), Some("Bearer tok"));
    }

    #[test]
    fn hash_mismatch_and_view_once_are_refused() {
        let bytes = b"still-ciphertext";
        let digest = Sha256::digest(bytes);
        let hash = STANDARD_NO_PAD.encode(digest);
        assert!(ciphertext_matches(bytes, &hash));
        assert_eq!(decide_use(false, true, bytes, Some(&hash)), UseDecision::Use);
        assert_eq!(decide_use(false, true, b"other", Some(&hash)), UseDecision::Refuse("hash-mismatch"));
        assert_eq!(decide_use(false, true, bytes, None), UseDecision::Refuse("missing-hash"));
        assert_eq!(decide_use(true, true, bytes, Some(&hash)), UseDecision::Refuse("view-once"));
        assert_eq!(decide_use(false, false, b"plain", None), UseDecision::Use);
    }

    #[test]
    fn encrypted_sticker_keeps_the_mxc_and_the_hash() {
        let items = fold(&[json!({
            "type": "m.sticker",
            "event_id": "$stk",
            "room_id": "!room:local",
            "sender": "@a:local",
            "origin_server_ts": 1,
            "content": {
                "body": "cat",
                "file": {
                    "url": "mxc://example.org/sticker",
                    "v": "v2",
                    "hashes": {"sha256": "abc"}
                }
            }
        })]);
        assert_eq!(items[0].kind, Kind::Sticker);
        assert_eq!(items[0].bytes, Bytes::Encrypted);
        assert_eq!(items[0].mxc.as_deref(), Some("mxc://example.org/sticker"));
        assert_eq!(items[0].ciphertext_sha256.as_deref(), Some("abc"));
    }

    #[test]
    fn http_get_sends_bearer_and_strips_it_on_a_cdn_redirect() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("GET /_matrix/client/v1/media/download/example.org/ABC HTTP/1.1\r\n"), "{req}");
            assert!(req.contains("Authorization: Bearer secret-token\r\n"), "{req}");
            assert!(!req.contains("access_token"), "{req}");
            let body = b"cipher-bytes";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            sock.write_all(resp.as_bytes()).unwrap();
            sock.write_all(body).unwrap();
        });
        let url = format!("http://{addr}/_matrix/client/v1/media/download/example.org/ABC");
        let got = http_get(&url, "secret-token").unwrap();
        assert_eq!(got, b"cipher-bytes");

        let cdn = TcpListener::bind("127.0.0.1:0").unwrap();
        let cdn_addr = cdn.local_addr().unwrap();
        thread::spawn(move || {
            let (mut sock, _) = cdn.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("GET /obj HTTP/1.1\r\n"), "{req}");
            assert!(!req.to_ascii_lowercase().contains("authorization"), "{req}");
            assert!(!req.contains("access_token"), "{req}");
            let body = b"cdn-bytes";
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            sock.write_all(resp.as_bytes()).unwrap();
            sock.write_all(body).unwrap();
        });
        let redirector = TcpListener::bind("127.0.0.1:0").unwrap();
        let redirect_addr = redirector.local_addr().unwrap();
        thread::spawn(move || {
            let (mut sock, _) = redirector.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.contains("Authorization: Bearer secret-token\r\n"), "{req}");
            let location = format!("http://{cdn_addr}/obj");
            let resp = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 6\r\nConnection: close\r\n\r\nsecret"
            );
            sock.write_all(resp.as_bytes()).unwrap();
        });
        let redirect_url = format!("http://{redirect_addr}/_matrix/client/v1/media/download/example.org/ABC");
        let followed = http_get(&redirect_url, "secret-token").unwrap();
        assert_eq!(followed, b"cdn-bytes");

        let refused = TcpListener::bind("127.0.0.1:0").unwrap();
        let refused_addr = refused.local_addr().unwrap();
        thread::spawn(move || {
            let (mut sock, _) = refused.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).unwrap();
            sock.write_all(b"HTTP/1.1 301 Moved Permanently\r\nLocation: http://cdn.example/file\r\nContent-Length: 6\r\nConnection: close\r\n\r\nsecret").unwrap();
        });
        let refused_url = format!("http://{refused_addr}/_matrix/client/v1/media/download/example.org/ABC");
        let err = http_get(&refused_url, "secret-token").unwrap_err().to_string();
        assert!(err.contains("refusing media redirect"), "{err}");
        assert!(http_get("http://example.org/file?access_token=abc", "secret-token").is_err());
    }

    #[test]
    fn a_short_poll_waits_and_a_shorter_one_times_out() {
        let slow = TcpListener::bind("127.0.0.1:0").unwrap();
        let slow_addr = slow.local_addr().unwrap();
        thread::spawn(move || {
            let (mut sock, _) = slow.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).unwrap();
            thread::sleep(Duration::from_millis(400));
            let body = b"synced";
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            sock.write_all(resp.as_bytes()).unwrap();
            sock.write_all(body).unwrap();
        });
        let url = format!("http://{slow_addr}/_matrix/client/v3/sync?since=s1&timeout=30000");
        let got = http_get_with(&url, "secret-token", Duration::from_secs(2), None).unwrap();
        assert_eq!(got, b"synced");

        let stalled = TcpListener::bind("127.0.0.1:0").unwrap();
        let stalled_addr = stalled.local_addr().unwrap();
        thread::spawn(move || {
            let (mut sock, _) = stalled.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).unwrap();
            thread::sleep(Duration::from_secs(2));
        });
        let stalled_url = format!("http://{stalled_addr}/_matrix/client/v3/sync");
        let err = http_get_with(&stalled_url, "secret-token", Duration::from_millis(150), None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("timed out"), "{err}");
    }

    #[test]
    fn https_download_requires_the_trusted_root() {
        let (port, ca_pem, request) = tls_once(b"cipher-bytes");
        let url = format!("https://127.0.0.1:{port}/_matrix/client/v1/media/download/example.org/ABC");
        let got = http_get_with(&url, "secret-token", Duration::from_secs(2), Some(ca_pem.as_bytes())).unwrap();
        assert_eq!(got, b"cipher-bytes");
        let seen = request.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(seen.contains("Authorization: Bearer secret-token\r\n"), "{seen}");
        assert!(!seen.contains("access_token"), "{seen}");

        let (other, _, _) = tls_once(b"untrusted-secret");
        let untrusted = format!("https://127.0.0.1:{other}/file");
        let err = http_get_with(&untrusted, "secret-token", Duration::from_secs(2), None).unwrap_err().to_string();
        assert!(!err.contains("untrusted-secret"), "{err}");
    }

    fn tls_once(body: &'static [u8]) -> (u16, String, std::sync::mpsc::Receiver<String>) {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
        use rustls::ServerConfig;

        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca_params.key_usages.push(rcgen::KeyUsagePurpose::KeyCertSign);
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();
        let ca_pem = ca_cert.pem();
        let issuer = rcgen::Issuer::new(ca_params, ca_key);

        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let mut leaf_params = rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
        leaf_params.extended_key_usages.push(rcgen::ExtendedKeyUsagePurpose::ServerAuth);
        leaf_params.key_usages.push(rcgen::KeyUsagePurpose::DigitalSignature);
        let leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
        let cert = CertificateDer::from(leaf.der().to_vec());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der()));
        let config = Arc::new(
            ServerConfig::builder_with_provider(crypto_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert], key)
                .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let (mut tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut conn = rustls::ServerConnection::new(config).unwrap();
            let mut tls = rustls::Stream::new(&mut conn, &mut tcp);
            let mut raw = Vec::new();
            let mut buf = [0u8; 2048];
            while !raw.windows(4).any(|window| window == b"\r\n\r\n") {
                match tls.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => raw.extend_from_slice(&buf[..n]),
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&raw).into_owned());
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = tls.write_all(resp.as_bytes());
            let _ = tls.write_all(body);
            let _ = tls.flush();
        });
        (port, ca_pem, rx)
    }
}
