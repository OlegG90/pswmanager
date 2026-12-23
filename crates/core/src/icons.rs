//! Site icons for entries: fetched directly from each site, cached in the data
//! folder under names that do not say the host, never written into the database.

use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use ureq::http::Uri;
use url::Url;
use zeroize::Zeroizing;

/// A site that had no icon is asked again after this long.
const RETRY_AFTER: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const PAGE_LIMIT: u64 = 512 * 1024;
const ICON_LIMIT: u64 = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
const PARALLEL_FETCHES: usize = 6;
/// Redirects followed for one address, as many as ureq follows by default.
const MAX_REDIRECTS: usize = 10;

/// An entry's URL as a web address on a named site. A URL without a scheme
/// (`example.com/login`, as SafeInCloud stores them) counts as https. Bare
/// words ("router", "localhost") and IP addresses are not sites.
pub fn web_url(url: &str) -> Option<Url> {
    let parsed = http_url(url)?;
    let is_site = matches!(parsed.host(), Some(url::Host::Domain(d)) if d.trim_end_matches('.').contains('.'));
    is_site.then_some(parsed)
}

/// A field's value as an address to open in the browser (#254): a site, as
/// [web_url] takes it, or a web address on an IP address or a local name
/// (`192.168.1.10`, `nas:5000`, `http://router`). A bare word without a
/// scheme or a port is not one: it is more likely text than an address. Nor
/// is a number: `12` or `1.2` parse as IPv4 addresses (0.0.0.12), so an IPv4
/// address counts only as written in full.
pub fn link(url: &str) -> Option<Url> {
    let parsed = http_url(url)?;
    let named = match parsed.host()? {
        url::Host::Domain(d) => d.trim_end_matches('.').contains('.') || url.contains("://") || parsed.port().is_some(),
        url::Host::Ipv4(ip) => written_host(url) == ip.to_string(),
        url::Host::Ipv6(_) => true,
    };
    named.then_some(parsed)
}

/// The host as `url` spells it: after the scheme, up to a port or a path.
fn written_host(url: &str) -> &str {
    let url = url.trim();
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split([':', '/', '?', '#']).next().unwrap_or_default()
}

/// `url` as an http or https address; one without a scheme counts as https.
/// `example.com:8443/login` parses as the scheme `example.com`, so a value
/// without `://` whose first colon is followed by a port (digits up to a path,
/// not `user:1234@host`) is read as one too.
fn http_url(url: &str) -> Option<Url> {
    let url = url.trim();
    if url.is_empty() || url.chars().any(char::is_whitespace) {
        return None;
    }
    let with_https = || Url::parse(&format!("https://{url}")).ok();
    let has_port = || {
        let port = url.split_once(':').map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default());
        !url.contains("://") && port.is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
    };
    let parsed = match Url::parse(url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => u,
        Ok(_) if has_port() => with_https()?,
        Err(url::ParseError::RelativeUrlWithoutBase) => with_https()?,
        _ => return None,
    };
    (matches!(parsed.scheme(), "http" | "https") && parsed.host().is_some()).then_some(parsed)
}

/// The site of an entry's URL, for its icon.
pub fn host_of(url: &str) -> Option<String> {
    let host = web_url(url)?.host_str()?.trim_end_matches('.').to_string();
    is_safe_host(&host).then_some(host)
}

/// True for an https address on a named host: where a site may send the app
/// for its page or icon (its own domain, another domain it moved to, the CDN
/// it keeps its icons on). Never plain http or an IP address: neither a page
/// nor its redirects can make the app contact one, though a name the DNS
/// resolves to the local network still passes.
fn fetchable(url: &Url) -> bool {
    url.scheme() == "https" && matches!(url.host(), Some(url::Host::Domain(d)) if d.trim_end_matches('.').contains('.'))
}

/// Hosts become file names, so only plain host characters are allowed.
fn is_safe_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && !host.starts_with('.')
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// The image type of `bytes`, from their signature; `None` for anything that
/// is not an image (an HTML error page served as favicon.ico, for example).
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).trim_start().to_ascii_lowercase();
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0, 0, 1, 0, ..] => Some("image/x-icon"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ if text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg")) => Some("image/svg+xml"),
        _ => None,
    }
}

/// `bytes` as a `data:` URL for an `<img>`, if they are an image.
pub fn data_url(bytes: &[u8]) -> Option<String> {
    let mime = sniff(bytes)?;
    Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// Candidate icon URLs a site's page declares, best first: icons with a
/// declared size of 32px or more, then Apple touch icons, then the rest.
fn icon_links(html: &str, base: &Url) -> Vec<Url> {
    let mut found: Vec<(u8, Url)> = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut rest = 0;
    while let Some(start) = lower[rest..].find("<link").map(|i| rest + i) {
        let end = lower[start..].find('>').map_or(lower.len(), |i| start + i);
        let tag = &html[start..end];
        rest = end;
        let (Some(rel), Some(href)) = (attr(tag, "rel"), attr(tag, "href")) else { continue };
        let rel = rel.to_ascii_lowercase();
        if !rel.split_whitespace().any(|r| r == "icon" || r == "apple-touch-icon") {
            continue;
        }
        let Ok(url) = base.join(href.trim()) else { continue };
        if !fetchable(&url) {
            continue;
        }
        let big = attr(tag, "sizes").is_some_and(|s| largest_size(&s) >= 32);
        let rank = match (big, rel.contains("apple-touch-icon")) {
            (true, false) => 0,
            (_, true) => 1,
            (false, false) => 2,
        };
        found.push((rank, url));
    }
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, url)| url).collect()
}

/// The value of attribute `name` in a tag, quoted or not.
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name).map(|i| from + i) {
        from = i + name.len();
        let before_ok = i > 0 && lower.as_bytes()[i - 1].is_ascii_whitespace();
        let after = lower[from..].trim_start();
        if !before_ok || !after.starts_with('=') {
            continue;
        }
        let value_start = tag.len() - after.len() + 1;
        let value = tag[value_start..].trim_start();
        return Some(match value.chars().next()? {
            q @ ('"' | '\'') => value[1..].split(q).next()?.to_string(),
            _ => value.split(|c: char| c.is_whitespace() || c == '/').next()?.to_string(),
        });
    }
    None
}

/// The largest square size in a `sizes` attribute ("16x16 32x32" → 32).
fn largest_size(sizes: &str) -> u32 {
    sizes
        .split_whitespace()
        .filter_map(|s| s.to_ascii_lowercase().split('x').next()?.parse().ok())
        .max()
        .unwrap_or(0)
}

/// Written into a `.miss` marker. Markers without it come from versions that
/// could not check most sites' certificates, and are tried again at once.
const MISS_MARK: &[u8] = b"2";

/// The secret holding the key the cache's file names are made with ([crate::secrets]).
const KEY_NAME: &str = "icon-cache-key";

/// The icon cache: `<dir>/<name>` holds an icon, `<dir>/<name>.miss` marks a
/// site that had none, where `<name>` is the host hashed with a key only this
/// user has ([Cache::name]): the folder does not say which sites the
/// databases hold. Without the key (the secret store refused it), the
/// icons are kept in memory for the session only.
pub struct Cache {
    dir: PathBuf,
    kept: Kept,
}

/// Where the icons are kept.
enum Kept {
    /// In the folder, named with this key.
    Files(Zeroizing<[u8; 32]>),
    /// Without a key: each host's icon, or none, for this session.
    Memory(Mutex<HashMap<String, Option<Vec<u8>>>>),
}

impl Cache {
    /// The cache in `icons` beside the state file, with this user's
    /// key (made on first use), its folder tidied ([Cache::migrate]).
    pub fn in_data_dir(data_dir: &Path) -> Self {
        let (key, fresh) = cache_key().map_or((None, false), |(key, fresh)| (Some(key), fresh));
        Self::with_key(data_dir, key, fresh)
    }

    fn with_key(data_dir: &Path, key: Option<Zeroizing<[u8; 32]>>, fresh: bool) -> Self {
        let kept = key.map_or_else(|| Kept::Memory(Mutex::default()), Kept::Files);
        let cache = Cache { dir: data_dir.join("icons"), kept };
        cache.migrate(fresh);
        cache
    }

    /// The icons kept in memory, without a key.
    fn memory(&self) -> Option<std::sync::MutexGuard<'_, HashMap<String, Option<Vec<u8>>>>> {
        match &self.kept {
            Kept::Memory(memory) => Some(memory.lock().unwrap()),
            Kept::Files(_) => None,
        }
    }

    /// The marker of a site named `name` that had no icon.
    fn miss(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.miss"))
    }

    /// The file name for `host`: HMAC-SHA256 of it with the key, in hex. A
    /// plain hash would not do: common hosts can be guessed and hashed.
    fn name(&self, host: &str) -> Option<String> {
        let Kept::Files(key) = &self.kept else { return None };
        let mut mac = Hmac::<Sha256>::new_from_slice(key.as_slice()).expect("HMAC takes a key of any length");
        mac.update(host.as_bytes());
        Some(crate::dbfile::hex(&mac.finalize().into_bytes()))
    }

    /// Tidies the folder at start: files an earlier version named by host (a
    /// host has a dot, a name made with the key does not) are renamed, or
    /// removed without a key; half-written files are removed; and with a
    /// `fresh` key, so are the files an earlier key named, which nothing finds
    /// any more.
    fn migrate(&self, fresh: bool) {
        let Ok(entries) = fs::read_dir(&self.dir) else { return };
        // Listed first: a file renamed here must not come up again as an earlier key's.
        let files: Vec<(PathBuf, String)> =
            entries.flatten().map(|e| (e.path(), e.file_name().to_string_lossy().into_owned())).collect();
        for (path, file) in files {
            let (host, suffix) = file.strip_suffix(".miss").map_or((file.as_str(), ""), |host| (host, ".miss"));
            if file.ends_with(".tmp") || (!host.contains('.') && fresh) {
                let _ = fs::remove_file(&path);
                continue;
            }
            if !host.contains('.') {
                continue;
            }
            let target = is_safe_host(host).then(|| self.name(host)).flatten().map(|name| self.dir.join(format!("{name}{suffix}")));
            if let Some(to) = target.filter(|to| !to.exists()) {
                if fs::rename(&path, to).is_ok() {
                    continue;
                }
            }
            let _ = fs::remove_file(&path);
        }
    }

    pub fn get(&self, host: &str) -> Option<Vec<u8>> {
        if !is_safe_host(host) {
            return None;
        }
        if let Some(memory) = self.memory() {
            return memory.get(host).and_then(Clone::clone);
        }
        fs::read(self.dir.join(self.name(host)?)).ok()
    }

    /// True when the host has an icon, or was tried recently without one (in
    /// memory, without a key: tried this session).
    fn is_settled(&self, host: &str, now: SystemTime) -> bool {
        if let Some(memory) = self.memory() {
            return memory.contains_key(host);
        }
        let Some(name) = self.name(host) else { return false };
        if self.dir.join(&name).is_file() {
            return true;
        }
        let marker = self.miss(&name);
        let current = fs::read(&marker).is_ok_and(|mark| mark == MISS_MARK);
        let missed = fs::metadata(&marker).and_then(|m| m.modified());
        current && missed.is_ok_and(|t| now.duration_since(t).unwrap_or_default() < RETRY_AFTER)
    }

    fn put(&self, host: &str, icon: Option<&[u8]>) -> std::io::Result<()> {
        if let Some(mut memory) = self.memory() {
            memory.insert(host.to_string(), icon.map(<[u8]>::to_vec));
            return Ok(());
        }
        let Some(name) = self.name(host) else { return Ok(()) };
        fs::create_dir_all(&self.dir)?;
        match icon {
            Some(bytes) => {
                let tmp = self.dir.join(format!("{name}.tmp"));
                fs::write(&tmp, bytes)?;
                fs::rename(&tmp, self.dir.join(&name))?;
                let _ = fs::remove_file(self.miss(&name));
                Ok(())
            }
            None => fs::write(self.miss(&name), MISS_MARK),
        }
    }

    /// Fetches the icons of `hosts` that are not settled yet, a few sites at a
    /// time so one slow site does not hold up the rest, calling `ready(host)`
    /// for each icon that arrived. Blocking; run it on a thread.
    pub fn fetch_missing(&self, hosts: Vec<String>, ready: impl Fn(&str) + Sync) {
        let now = SystemTime::now();
        let queue = Mutex::new(hosts.into_iter().filter(|h| is_safe_host(h) && !self.is_settled(h, now)));
        let agent = icon_agent(TIMEOUT);
        std::thread::scope(|scope| {
            for _ in 0..PARALLEL_FETCHES {
                scope.spawn(|| {
                    while let Some(host) = queue.lock().unwrap().next() {
                        let icon = fetch_icon(&agent, &host);
                        if self.put(&host, icon.as_deref()).is_ok() && icon.is_some() {
                            ready(&host);
                        }
                    }
                });
            }
        });
    }
}

/// This user's key for the cache's file names, from the secret store, and
/// whether it was just made (none there, or not a key): made and
/// kept there then. `None` when it cannot be kept.
fn cache_key() -> Option<(Zeroizing<[u8; 32]>, bool)> {
    if let Some(key) = crate::secrets::read(KEY_NAME).and_then(|stored| parse_key(&stored)) {
        return Some((key, false));
    }
    let mut key = Zeroizing::new([0u8; 32]);
    getrandom::fill(key.as_mut()).ok()?;
    crate::secrets::write(KEY_NAME, &Zeroizing::new(crate::dbfile::hex(key.as_ref()))).ok()?;
    Some((key, true))
}

/// A key as [cache_key] keeps it: 64 hex digits.
fn parse_key(stored: &str) -> Option<Zeroizing<[u8; 32]>> {
    if stored.len() != 64 || !stored.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut key = Zeroizing::new([0u8; 32]);
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&stored[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(key)
}

/// An HTTP client with the platform's TLS (see [tls]).
/// With `status_as_error`, an answer that is not 2xx is an error.
pub fn http_agent(timeout: Duration, status_as_error: bool) -> ureq::Agent {
    http_config(timeout, status_as_error).build().into()
}

/// [http_agent]'s settings, for a client that needs one more.
fn http_config(timeout: Duration, status_as_error: bool) -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(status_as_error)
        .tls_config(tls())
}

/// The client icons are fetched with. It follows no redirect by itself: ureq
/// would send each hop before the app could see where it leads, so [fetch]
/// follows them and checks each one first. `timeout` covers an address with
/// all its redirects.
fn icon_agent(timeout: Duration) -> ureq::Agent {
    http_config(timeout, true).max_redirects(0).build().into()
}

/// The OS's TLS with Windows' own trust store (the default list is not there
/// without webpki-roots).
#[cfg(not(target_os = "android"))]
fn tls() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build()
}

/// rustls with the bundled Mozilla roots: native TLS on Android would need OpenSSL.
/// It runs on ring, whatever provider the process has.
// ring's provider is deprecated for lacking post-quantum key exchange; the app
// stays on it with SyncKit, as aws-lc-rs would add a C build with cmake.
#[cfg(target_os = "android")]
#[allow(deprecated)]
fn tls() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(ureq::tls::RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider()))
        .build()
}

/// Asks the site itself, over https: the icons its start page declares
/// (wherever the site keeps them), then `/favicon.ico` where the start page
/// ended up (a site may redirect to another domain), then on the host itself.
/// This is what a browser opening the site fetches; only the host is sent —
/// nothing from the entry — and no third-party icon service is asked.
fn fetch_icon(agent: &ureq::Agent, host: &str) -> Option<Vec<u8>> {
    let get = |url: &Url, limit: u64| fetch(agent, url, limit, fetchable);
    let start = Url::parse(&format!("https://{host}/")).ok()?;
    let mut candidates = Vec::new();
    if let Some((landed, html)) = get(&start, PAGE_LIMIT) {
        candidates = icon_links(&String::from_utf8_lossy(&html), &landed);
        candidates.extend(landed.join("/favicon.ico"));
    }
    candidates.extend(start.join("/favicon.ico"));
    candidates.dedup();
    candidates.into_iter().find_map(|url| get(&url, ICON_LIMIT).map(|(_, bytes)| bytes).filter(|b| sniff(b).is_some()))
}

/// GETs `url` with the [icon_agent], following its redirects here as ureq
/// would: each address, the first one included, must pass `allowed`
/// ([fetchable]) before anything is sent to it, so not even a redirect makes
/// the app contact a plain-http or IP address. The agent's timeout covers the
/// whole chain, as it does when ureq follows the redirects itself. Gives where
/// the request ended up and the body, up to `limit`.
fn fetch(agent: &ureq::Agent, url: &Url, limit: u64, allowed: impl Fn(&Url) -> bool) -> Option<(Url, Vec<u8>)> {
    let deadline = agent.config().timeouts().global.map(|timeout| Instant::now() + timeout);
    let mut uri: Uri = url.as_str().parse().ok()?;
    for hop in 0..=MAX_REDIRECTS {
        let url = Url::parse(&uri.to_string()).ok()?;
        if !allowed(&url) {
            return None;
        }
        // The first request has all of the time, which is the agent's own
        // timeout, so it goes with the agent's settings: ureq keeps the TLS
        // setup only for those. The ones after it get what is left as settings
        // of their own, and reuse that setup.
        let request = agent.get(&uri);
        let response = if hop == 0 {
            request.call()
        } else {
            let left = deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
            if left.is_some_and(|left| left.is_zero()) {
                return None;
            }
            request.config().timeout_global(left).build().call()
        };
        // ureq takes a redirect whose headers break off before the blank line
        // after them only while it follows redirects itself, so here such an
        // answer fails the address.
        let mut response = response.ok()?;
        // 304 has no Location, and ureq does not take it for a redirect either.
        let status = response.status();
        if !status.is_redirection() || status == ureq::http::StatusCode::NOT_MODIFIED {
            return Some((url, response.body_mut().with_config().limit(limit).read_to_vec().ok()?));
        }
        // As ureq does, one redirect too many is given up on unread, and any
        // other's body is read to its end, with no limit, before it is followed:
        // a body that breaks off fails the address, and a whole one lets the
        // connection be used again. ureq reads it as it came, which its API does
        // not let a caller do, so here a body sent as gzip is unpacked on the
        // way, and one that is not gzip fails the address too.
        if hop == MAX_REDIRECTS {
            return None;
        }
        std::io::copy(&mut response.body_mut().as_reader(), &mut std::io::sink()).ok()?;
        // Of several, ureq follows the last one.
        let location = response.headers().get_all(ureq::http::header::LOCATION).iter().next_back()?.to_str().ok()?;
        uri = redirect_target(&uri, location)?;
    }
    None
}

/// Where a redirect's `location` leads from `base`, worked out as ureq does
/// when it follows redirects itself (ureq-proto's `join`), so that what ureq
/// refuses (`..` above the root, a path a URI cannot hold) is refused here too.
fn redirect_target(base: &Uri, location: &str) -> Option<Uri> {
    if let Ok(uri) = location.parse::<Uri>() {
        if uri.scheme().is_some() {
            return Some(uri);
        }
    }
    let mut parts = base.clone().into_parts();
    if location.starts_with("//") {
        // A network-path reference keeps only the scheme.
        return format!("{}:{location}", parts.scheme.as_ref()?).parse().ok();
    }
    let path = if location.starts_with('/') {
        location.to_string()
    } else {
        // Relative to the base's last directory, with `.` and `..` resolved.
        let mut segments: Vec<&str> = parts.path_and_query.as_ref().map_or("/", |p| p.path()).split('/').collect();
        if segments.len() > 1 {
            segments.pop();
        }
        for segment in location.split('/') {
            match segment {
                "." => {}
                ".." if segments.len() == 1 => return None,
                ".." => {
                    segments.pop();
                }
                _ => segments.push(segment),
            }
        }
        segments.join("/")
    };
    parts.path_and_query = Some(path.parse().ok()?);
    Uri::from_parts(parts).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_come_from_web_addresses_only() {
        assert_eq!(host_of("https://Mail.Example.com/login?x=1").as_deref(), Some("mail.example.com"));
        assert_eq!(host_of("example.com").as_deref(), Some("example.com"));
        assert_eq!(host_of("example.com/path").as_deref(), Some("example.com"));
        assert_eq!(host_of("http://user:pw@example.org:8080/").as_deref(), Some("example.org"));
        let not_sites =
            ["", "router", "ftp://example.com", "mailto:me@example.com", "10 0 0 1", "http://localhost/", "192.168.1.1", "https://[::1]/"];
        for not_a_site in not_sites {
            assert_eq!(host_of(not_a_site), None, "{not_a_site}");
        }
    }

    #[test]
    fn web_urls_are_normalised() {
        let url = web_url(" example.com/?next=http://x ").unwrap();
        assert_eq!(url.as_str(), "https://example.com/?next=http://x");
        assert_eq!(web_url("http://example.com").unwrap().as_str(), "http://example.com/");
        assert_eq!(web_url("example.com:8443/login").unwrap().as_str(), "https://example.com:8443/login");
        assert_eq!(host_of("example.com:8443").as_deref(), Some("example.com"));
        assert!(web_url("192.168.1.10:5000").is_none());
    }

    #[test]
    fn links_take_ports_ip_addresses_and_local_names() {
        let opened = |url: &str| link(url).map(|u| u.to_string());
        assert_eq!(opened("example.com:8443/login").as_deref(), Some("https://example.com:8443/login"));
        assert_eq!(opened("192.168.1.10:5000").as_deref(), Some("https://192.168.1.10:5000/"));
        assert_eq!(opened("http://192.168.1.1").as_deref(), Some("http://192.168.1.1/"));
        assert_eq!(opened("10.0.0.1").as_deref(), Some("https://10.0.0.1/"));
        assert_eq!(opened("[::1]:8080").as_deref(), Some("https://[::1]:8080/"));
        assert_eq!(opened("localhost:8080").as_deref(), Some("https://localhost:8080/"));
        assert_eq!(opened("http://router/admin").as_deref(), Some("http://router/admin"));
        // Text, other schemes and bare words are not links.
        let not_links = ["router", "mailto:a@example.com", "tel:+380000", "ftp://example.com", "two words", "", "id:abc", "12", "1.2", "10:30", "user:1234@example.com"];
        for text in not_links {
            assert_eq!(link(text), None, "{text}");
        }
    }

    #[test]
    fn only_https_on_named_hosts_is_fetched() {
        let ok = |url: &str| fetchable(&Url::parse(url).unwrap());
        assert!(ok("https://www.example.com/i.png"));
        assert!(ok("https://cdn.example.net/i.png"));
        assert!(!ok("http://www.example.com/i.png"));
        assert!(!ok("https://192.168.1.1/i.png"));
        assert!(!ok("https://[::1]/i.png"));
        assert!(!ok("https://router/i.png"));
        assert!(!ok("file:///C:/i.png"));
    }

    /// A plain-http server on the loopback for the redirect tests: `answer`
    /// gives each path its status and `Location` headers, the body (a
    /// redirect's too) is the path, and the paths asked for are kept.
    fn serve(answer: fn(&str) -> (u16, &'static [&'static str])) -> (Url, std::sync::Arc<Mutex<Vec<String>>>) {
        listen(move |path| {
            let (status, locations) = answer(path);
            let location: String = locations.iter().map(|l| format!("Location: {l}\r\n")).collect();
            format!("HTTP/1.1 {status} X\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n{path}", path.len())
        })
    }

    /// [serve], with `reply` giving the whole answer to each path.
    fn listen(reply: impl Fn(&str) -> String + Send + 'static) -> (Url, std::sync::Arc<Mutex<Vec<String>>>) {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = Url::parse(&format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port())).unwrap();
        let asked = std::sync::Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = std::io::BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                // The whole request is read, so closing the connection does not reset it.
                let mut header = String::new();
                while reader.read_line(&mut header).unwrap_or(0) > 2 {
                    header.clear();
                }
                let path = line.split_whitespace().nth(1).unwrap_or_default().to_string();
                let reply = reply(&path);
                log.lock().unwrap().push(path);
                let _ = (&stream).write_all(reply.as_bytes());
            }
        });
        (base, asked)
    }

    #[test]
    fn redirects_are_followed_only_where_the_app_may_go() {
        let (base, asked) = serve(|path| match path {
            "/start" => (302, &["/moved"]),
            "/moved" => (301, &["page"]),
            "/away" => (302, &["/router"]),
            "/nowhere" => (302, &[]),
            // ureq follows the last of several.
            "/twice" => (302, &["/router", "/page"]),
            "/loop" => (307, &["/loop"]),
            _ => (200, &[]),
        });
        let agent = icon_agent(TIMEOUT);
        let allowed = |url: &Url| url.path() != "/router";
        let get = |path: &str| fetch(&agent, &base.join(path).unwrap(), PAGE_LIMIT, allowed);
        let (landed, page) = get("/start").unwrap();
        assert_eq!((landed.as_str(), page.as_slice()), (base.join("/page").unwrap().as_str(), b"/page".as_slice()));
        assert!(get("/away").is_none());
        assert!(get("/nowhere").is_none());
        assert_eq!(get("/twice").unwrap().0, base.join("/page").unwrap());
        assert!(get("/loop").is_none());
        // The hop the app may not go to was never asked, not even by ureq itself.
        let asked = asked.lock().unwrap();
        assert_eq!(asked[..7], ["/start", "/moved", "/page", "/away", "/nowhere", "/twice", "/page"]);
        assert!(!asked.iter().any(|path| path == "/router"));
        assert_eq!(asked[7..], vec!["/loop"; MAX_REDIRECTS + 1]);
    }

    #[test]
    fn a_redirect_is_followed_only_once_its_body_has_come_whole() {
        // ureq reads a redirect's body to its end before it follows it, and
        // gives up when the body breaks off.
        let (base, asked) = listen(|path| {
            let (head, body) = match path {
                "/whole" => ("302 X\r\nLocation: /page\r\nContent-Length: 100", "-".repeat(100)),
                "/cut" => ("302 X\r\nLocation: /page\r\nContent-Length: 100", "-".repeat(3)),
                _ => ("200 X\r\nContent-Length: 5", "/page".to_string()),
            };
            format!("HTTP/1.1 {head}\r\nConnection: close\r\n\r\n{body}")
        });
        let agent = icon_agent(TIMEOUT);
        let get = |path: &str| fetch(&agent, &base.join(path).unwrap(), PAGE_LIMIT, |_| true);
        assert_eq!(get("/whole").unwrap().1, b"/page");
        assert!(get("/cut").is_none());
        assert_eq!(*asked.lock().unwrap(), ["/whole", "/page", "/cut"]);
    }

    #[test]
    fn nothing_is_sent_to_an_address_that_is_not_fetchable() {
        let (base, asked) = serve(|_| (200, &[]));
        assert!(fetch(&icon_agent(TIMEOUT), &base, PAGE_LIMIT, fetchable).is_none());
        assert!(asked.lock().unwrap().is_empty());
    }

    #[test]
    fn the_timeout_covers_an_address_with_all_its_redirects() {
        // Every hop takes well under the timeout, and two of them do too; four do not.
        let (base, _) = serve(|path| {
            std::thread::sleep(Duration::from_millis(300));
            match path {
                "/1" => (302, &["/2"]),
                "/2" => (302, &["/3"]),
                "/3" => (302, &["/4"]),
                _ => (200, &[]),
            }
        });
        let agent = icon_agent(Duration::from_secs(1));
        let get = |path: &str| fetch(&agent, &base.join(path).unwrap(), PAGE_LIMIT, |_| true);
        assert!(get("/3").is_some());
        assert!(get("/1").is_none());
    }

    #[test]
    fn redirects_lead_where_ureq_would_take_them() {
        let base: Uri = "https://example.com/a/b".parse().unwrap();
        let target = |location: &str| redirect_target(&base, location).map(|uri| uri.to_string());
        assert_eq!(target("c/d").as_deref(), Some("https://example.com/a/c/d"));
        assert_eq!(target("./c").as_deref(), Some("https://example.com/a/c"));
        assert_eq!(target("../c?x=1").as_deref(), Some("https://example.com/c?x=1"));
        assert_eq!(target("/c").as_deref(), Some("https://example.com/c"));
        assert_eq!(target("//cdn.example.net/c").as_deref(), Some("https://cdn.example.net/c"));
        assert_eq!(target("https://www.example.org/").as_deref(), Some("https://www.example.org/"));
        // What ureq refuses: above the root, a space in the path.
        assert_eq!(target("../../c"), None);
        assert_eq!(target("/page 2"), None);
        assert_eq!(target("page 2"), None);
    }

    #[test]
    fn only_images_are_accepted() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n...."), Some("image/png"));
        assert_eq!(sniff(&[0, 0, 1, 0, 1, 0]), Some("image/x-icon"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff(b"  <svg xmlns='http://www.w3.org/2000/svg'/>"), Some("image/svg+xml"));
        assert_eq!(sniff(b"<?xml version='1.0'?><svg/>"), Some("image/svg+xml"));
        assert_eq!(sniff(b"<!doctype html><html>Not found</html>"), None);
        assert_eq!(sniff(b""), None);
        assert!(data_url(b"GIF89a....").unwrap().starts_with("data:image/gif;base64,"));
    }

    #[test]
    fn page_icons_are_ranked_and_resolved() {
        let base = Url::parse("https://example.com/app/").unwrap();
        let html = r#"<html><head>
            <link rel="stylesheet" href="/site.css">
            <LINK REL="shortcut icon" HREF="/favicon.ico">
            <link rel=apple-touch-icon href=touch.png>
            <link href='//cdn.example.com/i/64.png' sizes='16x16 64x64' rel='icon'>
            <link rel="icon" href="https://static.example.net/icon.png">
            <link rel="icon" href="http://example.com/plain.ico">
            <link rel="icon" href="https://10.0.0.1/local.ico">
            <link rel="icon" href="javascript:alert(1)">
        </head></html>"#;
        let urls: Vec<String> = icon_links(html, &base).iter().map(Url::to_string).collect();
        assert_eq!(
            urls,
            [
                "https://cdn.example.com/i/64.png",
                "https://example.com/app/touch.png",
                "https://example.com/favicon.ico",
                "https://static.example.net/icon.png",
            ]
        );
    }

    #[test]
    fn attributes_are_matched_whole() {
        assert_eq!(attr(r#"<link data-href="x" href="y">"#, "href").as_deref(), Some("y"));
        assert_eq!(attr("<link rel=icon/>", "rel").as_deref(), Some("icon"));
        assert_eq!(attr("<link rel>", "rel"), None);
    }

    /// Needs the network: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn certificates_are_checked_against_the_windows_store() {
        let agent = http_agent(TIMEOUT, true);
        assert!(agent.get("https://github.com/").call().is_ok());
        assert!(agent.get("https://self-signed.badssl.com/").call().is_err());
    }

    fn key(byte: u8) -> Option<Zeroizing<[u8; 32]>> {
        Some(Zeroizing::new([byte; 32]))
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir.join("icons")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn cache_keeps_icons_and_remembers_misses() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::with_key(dir.path(), key(1), false);
        let now = SystemTime::now();
        assert!(!cache.is_settled("example.com", now));
        cache.put("example.com", None).unwrap();
        assert!(cache.is_settled("example.com", now));
        assert!(!cache.is_settled("example.com", now + RETRY_AFTER + Duration::from_secs(1)));
        // A marker from an older version is tried again at once.
        let name = cache.name("old.example.com").unwrap();
        fs::write(dir.path().join("icons").join(format!("{name}.miss")), b"").unwrap();
        assert!(!cache.is_settled("old.example.com", now));
        cache.put("example.com", Some(b"\x89PNG....")).unwrap();
        assert_eq!(cache.get("example.com").unwrap(), b"\x89PNG....");
        assert!(!cache.miss(&cache.name("example.com").unwrap()).exists());
        assert_eq!(cache.get("../pswm.json"), None);
        // No file says a host.
        assert!(files(dir.path()).iter().all(|f| !f.contains("example")));
    }

    #[test]
    fn file_names_are_the_host_hashed_with_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let (one, other) = (Cache::with_key(dir.path(), key(1), false), Cache::with_key(dir.path(), key(2), false));
        let name = one.name("example.com").unwrap();
        assert_eq!(name.len(), 64);
        assert!(!name.contains('.'));
        assert_eq!(one.name("example.com").unwrap(), name);
        assert_ne!(other.name("example.com").unwrap(), name);
        assert_ne!(one.name("example.org").unwrap(), name);
    }

    #[test]
    fn a_stored_key_is_64_hex_digits() {
        let hex = "00ff".repeat(16);
        assert_eq!(parse_key(&hex).unwrap()[..2], [0x00, 0xff]);
        for bad in ["", "00ff", &"0g".repeat(32), &"+1".repeat(32), &"00".repeat(33)] {
            assert!(parse_key(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn host_named_files_are_renamed_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let icons = dir.path().join("icons");
        fs::create_dir_all(&icons).unwrap();
        fs::write(icons.join("example.com"), b"\x89PNG....").unwrap();
        fs::write(icons.join("missing.example.org.miss"), MISS_MARK).unwrap();
        fs::write(icons.join("half.example.net.tmp"), b"..").unwrap();

        let cache = Cache::with_key(dir.path(), key(1), false);
        assert_eq!(cache.get("example.com").unwrap(), b"\x89PNG....");
        assert!(cache.is_settled("missing.example.org", SystemTime::now()));
        assert_eq!(files(dir.path()).len(), 2);
        assert!(files(dir.path()).iter().all(|f| !f.contains("example")));

        // A half-written file goes; with a fresh key, so do an earlier key's files.
        fs::write(icons.join(format!("{}.tmp", cache.name("example.com").unwrap())), b"..").unwrap();
        let fresh = Cache::with_key(dir.path(), key(2), true);
        assert!(fs::read_dir(&icons).unwrap().next().is_none());
        drop(fresh);

        // Without a key nothing named by host stays, and icons live in memory.
        fs::write(icons.join("example.com"), b"\x89PNG....").unwrap();
        let keyless = Cache::with_key(dir.path(), None, false);
        assert!(!icons.join("example.com").exists());
        keyless.put("example.com", Some(b"\x89PNG....")).unwrap();
        assert_eq!(keyless.get("example.com").unwrap(), b"\x89PNG....");
        assert!(files(dir.path()).iter().all(|f| !f.contains("example")));
    }
}


