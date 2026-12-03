//! UnifiedPush sender (`api-v1.md` §6.5).
//!
//! UnifiedPush has no central service: each device registers with a *distributor* app (ntfy,
//! NextPush, ...) that gives it an **endpoint URL**, and whoever wants to wake the device POSTs to
//! that URL. The relay therefore POSTs to a URL that a device handed to it, which is a
//! server-side request forgery vector: this module is mostly about refusing what must not be
//! reached.
//!
//! * [`validate_endpoint`] is the registration-time check (and is repeated before every send):
//!   `https` only, a DNS name (never an IP literal, never a name that only exists on a private
//!   network), no user information, bounded length, printable ASCII;
//! * [`UnifiedPushPoster`] is the real HTTP client: no redirect is followed, no proxy from the
//!   environment, a short timeout, and its resolver refuses every address that is not a public
//!   one. A name that resolves to a private address (DNS rebinding) never gets a connection;
//! * the message has a **constant** content ([`BODY`], [`CONTENT_TYPE`]); only the endpoint and
//!   the urgency vary. The endpoint is a secret (whoever knows it can ring the device): it is never
//!   logged, and [`crate::push::PushTarget`] already redacts it from `Debug`.
//!
//! **Nothing here has been run against a real distributor** by the unit tests: the HTTP layer is
//! the [`HttpPost`] trait and the tests plug a double. The real client is exercised only for what
//! it refuses.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

use crate::fcm::{HttpPost, HttpReply};
use crate::push::{PushError, PushSender, PushTarget, Urgency};

/// The `provider` of a registration: the token is the endpoint URL.
pub const PROVIDER: &str = "unifiedpush";

/// Longest endpoint accepted (real ones are well under 512 characters).
pub const MAX_ENDPOINT_LEN: usize = 2048;

/// The body of every wake-up: the same bytes as the data of an FCM message.
pub const BODY: &[u8] = br#"{"w":"1"}"#;
/// The only `Content-Type` ever sent.
pub const CONTENT_TYPE: &str = "application/json";
/// How long the distributor may keep an undelivered wake-up (seconds), as for FCM.
const TTL_SECS: u32 = 86_400;
/// Overall timeout of one POST (name resolution, connection, answer).
const TIMEOUT: Duration = Duration::from_secs(10);

/// What the poster reports when the name resolved only to forbidden addresses.
pub const BLOCKED: &str = "blocked_address";

/// Why [`validate_endpoint`] refused (a fixed text, never the endpoint itself).
pub type Refusal = &'static str;

/// Whether `endpoint` may be registered and POSTed to.
pub fn validate_endpoint(endpoint: &str) -> Result<(), Refusal> {
    if endpoint.is_empty() || endpoint.len() > MAX_ENDPOINT_LEN {
        return Err("expected 1 to 2048 characters");
    }
    // No backslash (read as a slash by some parsers) and no fragment.
    if !endpoint.bytes().all(|b| (0x21..=0x7e).contains(&b)) || endpoint.contains(['\\', '#']) {
        return Err("expected printable ASCII characters");
    }
    if !endpoint
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
    {
        return Err("expected an https URL");
    }
    let uri: Uri = endpoint.parse().map_err(|_| "expected a valid URL")?;
    if uri.scheme_str() != Some("https") {
        return Err("expected an https URL");
    }
    let Some(authority) = uri.authority() else {
        return Err("expected a valid URL");
    };
    if authority.as_str().contains('@') {
        return Err("a URL with user information is refused");
    }
    // The parser may hide a port that does not fit in 16 bits: look at the digits themselves
    // (there is no user information at this point, so the last `:` starts the port; a host with
    // brackets is refused below anyway).
    if let Some((_, port)) = authority.as_str().rsplit_once(':') {
        if !matches!(port.parse::<u16>(), Ok(n) if n != 0) {
            return Err("expected a valid port");
        }
    }
    match uri.host() {
        Some(host) if is_public_hostname(host) => Ok(()),
        Some(_) => Err("expected a public host name (no IP address, no local name)"),
        None => Err("expected a valid URL"),
    }
}

/// A DNS name that can designate a public host. IP literals are refused whatever they are (a
/// certificate for one is rare, and `127.1`, `0x7f.1` or `2130706433` are all read as addresses
/// by the system resolver): the last label must contain letters only, which no number does.
fn is_public_hostname(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    if host.is_empty() || host.len() > 253 || host.starts_with('[') {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let label_ok = |l: &str| {
        (1..=63).contains(&l.len())
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    if !labels.iter().all(|l| label_ok(l)) {
        return false;
    }
    let tld = labels[labels.len() - 1];
    let tld_ok = tld.len() >= 2
        && (tld.bytes().all(|b| b.is_ascii_lowercase())
            || (tld.starts_with("xn--") && tld.len() > 4));
    if !tld_ok {
        return false;
    }
    // Names that only mean something on a private network, or nowhere.
    const LOCAL_SUFFIXES: [&str; 13] = [
        "localhost",
        "local",
        "localdomain",
        "internal",
        "intranet",
        "corp",
        "home",
        "lan",
        "private",
        "arpa",
        "test",
        "invalid",
        "onion",
    ];
    !LOCAL_SUFFIXES.contains(&tld)
}

/// Whether `ip` is a public unicast address (the only kind a wake-up may be sent to).
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || a == 0
        // 100.64.0.0/10, carrier-grade NAT
        || (a == 100 && (64..=127).contains(&b))
        // 192.0.0.0/24, IETF protocol assignments
        || (a == 192 && b == 0 && c == 0)
        // 198.18.0.0/15, benchmarking
        || (a == 198 && (b == 18 || b == 19))
        // 240.0.0.0/4, reserved
        || a >= 240)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    // An IPv4 address in disguise is judged as that IPv4 address.
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    let s = ip.segments();
    // ::a.b.c.d (IPv4-compatible, deprecated): judged as that IPv4 address (`::` and `::1` are
    // refused below, whatever they would be as IPv4).
    if s[..6].iter().all(|x| *x == 0) && (s[6] != 0 || s[7] > 1) {
        return is_public_v4(Ipv4Addr::new(
            (s[6] >> 8) as u8,
            s[6] as u8,
            (s[7] >> 8) as u8,
            s[7] as u8,
        ));
    }
    // 64:ff9b:1::/48, local-use NAT64: never public.
    if s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 1 {
        return false;
    }
    // 64:ff9b::/96 (NAT64), the last 32 bits are the IPv4 address.
    if s[0] == 0x0064 && s[1] == 0xff9b && s[2..6].iter().all(|x| *x == 0) {
        return is_public_v4(Ipv4Addr::new(
            (s[6] >> 8) as u8,
            s[6] as u8,
            (s[7] >> 8) as u8,
            s[7] as u8,
        ));
    }
    // 2002::/16 (6to4), bits 16..48 are the IPv4 address.
    if s[0] == 0x2002 {
        return is_public_v4(Ipv4Addr::new(
            (s[1] >> 8) as u8,
            s[1] as u8,
            (s[2] >> 8) as u8,
            s[2] as u8,
        ));
    }
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        // fc00::/7 unique local, fe80::/10 link-local, fec0::/10 site-local
        || (s[0] & 0xfe00) == 0xfc00
        || (s[0] & 0xffc0) == 0xfe80
        || (s[0] & 0xffc0) == 0xfec0
        // 2001::/23 IETF protocol assignments (Teredo, benchmarking, ...), 2001:10::/28 and
        // 2001:20::/28 ORCHID, 2001:db8::/32 documentation, 100::/64 discard
        || (s[0] == 0x2001
            && (s[1] < 0x0200 || (s[1] & 0xfff0) == 0x0010 || (s[1] & 0xfff0) == 0x0020 || s[1] == 0x0db8))
        || (s[0] == 0x0100 && s[1..4].iter().all(|x| *x == 0)))
}

/// Keeps the public addresses of `addrs`.
fn keep_public(addrs: impl IntoIterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    addrs.into_iter().filter(|a| is_public_ip(a.ip())).collect()
}

/// Marker error carried by the `io::Error` the resolver raises.
#[derive(Debug)]
struct Blocked;
impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(BLOCKED)
    }
}
impl std::error::Error for Blocked {}

/// The system resolver, but a name that resolves to anything that is not public is refused as a
/// whole (not "the public ones": a name with one private address is a rebinding attempt).
#[derive(Debug, Default)]
struct PublicOnlyResolver(DefaultResolver);

impl Resolver for PublicOnlyResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let all = self.0.resolve(uri, config, timeout)?;
        let public = keep_public(all.iter().copied());
        if public.len() != all.len() {
            return Err(ureq::Error::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                Blocked,
            )));
        }
        let mut out = self.empty();
        for a in public {
            out.push(a);
        }
        Ok(out)
    }
}

/// The real client of [`UnifiedPushSender`].
pub struct UnifiedPushPoster {
    agent: ureq::Agent,
}

impl Default for UnifiedPushPoster {
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .http_status_as_error(false)
            // The answer of a distributor is never followed anywhere.
            .max_redirects(0)
            // A proxy of the environment would receive the endpoint, and bypass the resolver.
            .proxy(None)
            .timeout_global(Some(TIMEOUT))
            .user_agent("tomi-relay")
            .build();
        Self {
            agent: ureq::Agent::with_parts(
                config,
                DefaultConnector::default(),
                PublicOnlyResolver::default(),
            ),
        }
    }
}

#[async_trait]
impl HttpPost for UnifiedPushPoster {
    async fn post(
        &self,
        url: &str,
        headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<HttpReply, String> {
        let agent = self.agent.clone();
        let url = url.to_owned();
        let headers: Vec<(String, String)> = headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        tokio::task::spawn_blocking(move || {
            let mut req = agent.post(&url);
            for (k, v) in &headers {
                req = req.header(k.as_str(), v.as_str());
            }
            let resp = req.send(&body[..]).map_err(|e| match &e {
                ureq::Error::Io(io) if io.get_ref().is_some_and(|i| i.is::<Blocked>()) => {
                    BLOCKED.to_owned()
                }
                // `ureq` messages can carry the URL: only the kind of failure is kept.
                _ => "transport".to_owned(),
            })?;
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok());
            // The answer of a distributor is not read: only its status matters.
            Ok(HttpReply {
                status: resp.status().as_u16(),
                retry_after,
                body: Vec::new(),
            })
        })
        .await
        .map_err(|_| "task".to_owned())?
    }
}

/// Maps a distributor's answer to the relay's reaction (§6.5).
pub fn classify(reply: &HttpReply) -> Result<(), PushError> {
    match reply.status {
        200..=299 => Ok(()),
        // The endpoint no longer exists (distributor uninstalled, application unregistered).
        404 | 410 => Err(PushError::Unregistered),
        429 | 500..=599 => Err(PushError::Transient {
            retry_after: reply.retry_after.map(Duration::from_secs),
        }),
        // Any other 4xx, and a redirect that was not followed: not the endpoint's fault, the
        // token is kept and the relay logs it.
        _ => Err(PushError::InvalidArgument),
    }
}

/// The UnifiedPush sender: a plain POST to the endpoint.
pub struct UnifiedPushSender {
    http: Arc<dyn HttpPost>,
}

impl UnifiedPushSender {
    pub fn new(http: Arc<dyn HttpPost>) -> Self {
        Self { http }
    }
}

#[async_trait]
impl PushSender for UnifiedPushSender {
    async fn wake(&self, target: &PushTarget, urgency: Urgency) -> Result<(), PushError> {
        // Checked again here: the rules may have become stricter since the registration.
        if validate_endpoint(&target.token).is_err() {
            return Err(PushError::Unregistered);
        }
        let headers = [
            ("Content-Type", CONTENT_TYPE.to_owned()),
            ("TTL", TTL_SECS.to_string()),
            (
                "Urgency",
                match urgency {
                    Urgency::High | Urgency::Request => "high",
                    Urgency::Normal => "normal",
                }
                .to_owned(),
            ),
        ];
        match self.http.post(&target.token, &headers, BODY.to_vec()).await {
            Ok(reply) => classify(&reply),
            // The name resolves to a private address: this endpoint can never be served.
            Err(e) if e == BLOCKED => Err(PushError::Unregistered),
            Err(_) => Err(PushError::Transient { retry_after: None }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn reply(status: u16) -> HttpReply {
        HttpReply {
            status,
            retry_after: None,
            body: Vec::new(),
        }
    }

    #[test]
    fn real_endpoints_are_accepted() {
        for ok in [
            "https://ntfy.sh/upAbCdEf123456",
            "https://push.example.org:8443/UP?up=1&x=%20y",
            "HTTPS://Up.Example.ORG/abc",
            "https://up.nextcloud.example.co.uk/index.php/apps/uppush/push/abc-123",
            "https://xn--bcher-kva.example/abc",
            "https://sub.example.xn--p1ai/abc",
        ] {
            assert_eq!(validate_endpoint(ok), Ok(()), "{ok}");
        }
    }

    #[test]
    fn what_must_never_be_reached_is_refused() {
        let long = format!("https://a.example.org/{}", "a".repeat(MAX_ENDPOINT_LEN));
        let refused = [
            "",
            "http://ntfy.sh/up1",
            "ftp://ntfy.sh/up1",
            "ntfy.sh/up1",
            "//ntfy.sh/up1",
            "https:ntfy.sh/up1",
            "https://",
            "https:///up1",
            "https://user@ntfy.sh/up1",
            "https://user:pw@ntfy.sh/up1",
            "https://ntfy.sh@evil.example.org/up1",
            "https://ntfy.sh\\@evil.example.org/up1",
            "https://ntfy.sh/up 1",
            "https://ntfy.sh/up\n1",
            "https://ntfy.sh/up\u{e9}",
            "https://ntfy.sh/up#frag",
            "https://ntfy.sh:0/up1",
            "https://ntfy.sh:99999/up1",
            // IP literals, in every spelling the system resolver understands.
            "https://127.0.0.1/up1",
            "https://127.1/up1",
            "https://0x7f.1/up1",
            "https://0x7f000001/up1",
            "https://2130706433/up1",
            "https://017700000001/up1",
            "https://0.0.0.0/up1",
            "https://10.0.0.1/up1",
            "https://192.168.1.1/up1",
            "https://169.254.169.254/latest/meta-data",
            "https://8.8.8.8/up1",
            "https://[::1]/up1",
            "https://[::ffff:127.0.0.1]/up1",
            "https://[fd00::1]/up1",
            "https://[2001:db8::1]/up1",
            // Names that only exist on a private network.
            "https://localhost/up1",
            "https://localhost:8080/up1",
            "https://foo.localhost/up1",
            "https://nas/up1",
            "https://nas.local/up1",
            "https://nas.lan/up1",
            "https://router.home.arpa/up1",
            "https://db.internal/up1",
            "https://a.test/up1",
            "https://a.onion/up1",
            "https://example.org./up1",
            "https://-a.example.org/up1",
            "https://a..example.org/up1",
            "https://a_b.example.org/up1",
            "https://1.2.3.4.5/up1",
            long.as_str(),
        ];
        for bad in refused {
            assert!(validate_endpoint(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn only_public_addresses_are_public() {
        let public = [
            "8.8.8.8",
            "1.1.1.1",
            "93.184.216.34",
            "2606:4700:4700::1111",
        ];
        for ip in public {
            assert!(is_public_ip(ip.parse().unwrap()), "{ip}");
        }
        let private = [
            "0.0.0.0",
            "0.1.2.3",
            "127.0.0.1",
            "127.255.255.254",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.255",
            "192.0.0.8",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.7",
            "203.0.113.9",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::1",
            "2002:a00:1::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "2001:db8::1",
            "2001::1",
            "2001:2::1",
            "2001:10::1",
            "2001:20::1",
            "100::1",
            // IPv4-compatible and local-use NAT64 forms of private and metadata addresses.
            "::a9fe:a9fe",
            "::7f00:1",
            "::a00:1",
            "64:ff9b:1::7f00:1",
            "64:ff9b:1::808:808",
        ];
        for ip in private {
            assert!(!is_public_ip(ip.parse().unwrap()), "{ip}");
        }
        // 172.15 and 172.32 are outside 172.16/12.
        assert!(is_public_ip("172.15.0.1".parse().unwrap()));
        assert!(is_public_ip("172.32.0.1".parse().unwrap()));
        assert!(is_public_ip("::ffff:8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn a_name_with_one_private_address_is_not_served() {
        let pub1: SocketAddr = "8.8.8.8:443".parse().unwrap();
        let priv1: SocketAddr = "10.0.0.5:443".parse().unwrap();
        assert_eq!(keep_public([pub1]), vec![pub1]);
        assert_eq!(keep_public([pub1, priv1]), vec![pub1]);
        assert!(keep_public([priv1]).is_empty());
    }

    #[test]
    fn answers_are_classified_as_the_spec_says() {
        assert_eq!(classify(&reply(200)), Ok(()));
        assert_eq!(classify(&reply(201)), Ok(()));
        assert_eq!(classify(&reply(202)), Ok(()));
        assert_eq!(classify(&reply(404)), Err(PushError::Unregistered));
        assert_eq!(classify(&reply(410)), Err(PushError::Unregistered));
        assert!(matches!(
            classify(&reply(503)),
            Err(PushError::Transient { .. })
        ));
        assert!(matches!(
            classify(&reply(500)),
            Err(PushError::Transient { .. })
        ));
        let mut r = reply(429);
        r.retry_after = Some(7);
        assert_eq!(
            classify(&r),
            Err(PushError::Transient {
                retry_after: Some(Duration::from_secs(7))
            })
        );
        for other in [301, 302, 307, 400, 401, 403, 413, 418] {
            assert_eq!(
                classify(&reply(other)),
                Err(PushError::InvalidArgument),
                "{other}"
            );
        }
    }

    type Seen = Arc<Mutex<Vec<(String, Vec<(String, String)>, Vec<u8>)>>>;
    struct FakeHttp {
        seen: Seen,
        answer: Result<HttpReply, String>,
    }
    #[async_trait]
    impl HttpPost for FakeHttp {
        async fn post(
            &self,
            url: &str,
            headers: &[(&str, String)],
            body: Vec<u8>,
        ) -> Result<HttpReply, String> {
            let headers = headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect();
            self.seen
                .lock()
                .unwrap()
                .push((url.to_owned(), headers, body));
            self.answer.clone()
        }
    }

    fn sender(answer: Result<HttpReply, String>) -> (UnifiedPushSender, Seen) {
        let seen: Seen = Arc::default();
        let http = Arc::new(FakeHttp {
            seen: seen.clone(),
            answer,
        });
        (UnifiedPushSender::new(http), seen)
    }

    fn target(endpoint: &str) -> PushTarget {
        PushTarget {
            provider: PROVIDER.to_owned(),
            token: endpoint.to_owned(),
        }
    }

    #[tokio::test]
    async fn the_message_has_a_constant_content() {
        let (s, seen) = sender(Ok(reply(201)));
        s.wake(&target("https://ntfy.sh/upAAA"), Urgency::High)
            .await
            .unwrap();
        s.wake(&target("https://push.example.org/upBBB"), Urgency::Normal)
            .await
            .unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].0, "https://ntfy.sh/upAAA");
        assert_eq!(seen[1].0, "https://push.example.org/upBBB");
        assert_eq!(seen[0].2, BODY);
        assert_eq!(seen[1].2, BODY);
        let header = |i: usize, k: &str| {
            seen[i]
                .1
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
        };
        assert_eq!(header(0, "Content-Type").as_deref(), Some(CONTENT_TYPE));
        assert_eq!(header(1, "Content-Type").as_deref(), Some(CONTENT_TYPE));
        assert_eq!(header(0, "Urgency").as_deref(), Some("high"));
        assert_eq!(header(1, "Urgency").as_deref(), Some("normal"));
        assert_eq!(header(0, "TTL").as_deref(), Some("86400"));
        // Nothing else: no identifier, type, counter, nor anything of the token.
        assert_eq!(seen[0].1.len(), 3);
        assert_eq!(BODY, br#"{"w":"1"}"#);
    }

    #[tokio::test]
    async fn an_endpoint_that_must_not_be_reached_is_never_sent_to() {
        let (s, seen) = sender(Ok(reply(200)));
        for bad in [
            "http://ntfy.sh/up1",
            "https://127.0.0.1/up1",
            "https://localhost/up1",
            "https://u:p@ntfy.sh/up1",
        ] {
            assert_eq!(
                s.wake(&target(bad), Urgency::High).await,
                Err(PushError::Unregistered),
                "{bad}"
            );
        }
        assert!(seen.lock().unwrap().is_empty(), "nothing went out");
    }

    #[tokio::test]
    async fn the_failures_of_the_distributor_are_mapped() {
        let t = target("https://ntfy.sh/upAAA");
        let (s, _) = sender(Ok(reply(410)));
        assert_eq!(
            s.wake(&t, Urgency::Normal).await,
            Err(PushError::Unregistered)
        );
        let (s, _) = sender(Ok(reply(502)));
        assert!(matches!(
            s.wake(&t, Urgency::Normal).await,
            Err(PushError::Transient { .. })
        ));
        let (s, _) = sender(Ok(reply(400)));
        assert_eq!(
            s.wake(&t, Urgency::Normal).await,
            Err(PushError::InvalidArgument)
        );
        let (s, _) = sender(Err("transport".into()));
        assert!(matches!(
            s.wake(&t, Urgency::Normal).await,
            Err(PushError::Transient { .. })
        ));
        let (s, _) = sender(Err(BLOCKED.into()));
        assert_eq!(
            s.wake(&t, Urgency::Normal).await,
            Err(PushError::Unregistered)
        );
    }

    /// The real client, for what it must refuse: a name or address that is not public gets no
    /// connection at all (nothing listens on these ports anyway: the answer is the refusal
    /// itself, not a connection error).
    #[tokio::test]
    async fn the_real_client_refuses_private_addresses() {
        let poster = UnifiedPushPoster::default();
        for url in [
            "https://localhost:9/up1",
            "https://127.0.0.1:9/up1",
            "https://[::1]:9/up1",
            "https://10.0.0.1:9/up1",
        ] {
            let r = poster.post(url, &[], BODY.to_vec()).await;
            assert_eq!(r.unwrap_err(), BLOCKED, "{url}");
        }
        // And it never speaks plain HTTP.
        let r = poster
            .post("http://example.org/up1", &[], BODY.to_vec())
            .await;
        assert!(r.is_err());
    }
}
