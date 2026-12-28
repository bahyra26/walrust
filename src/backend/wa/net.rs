//! How WhatsApp is reached. Networks are often half broken: IPv6 is there but leads nowhere,
//! one port is closed, or the page that names the current version does not load.
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::task::JoinSet;
use tokio::time::timeout;
use whatsapp_rust::TokioRuntime;
use whatsapp_rust::http::{HttpClient, HttpError, HttpRequest, HttpResponse, UreqHttpClient};
use whatsapp_rust::transport::{
    BoxedStream, RacingTransportFactory, StreamDialer, TokioTransportError,
    TokioWebSocketTransportFactory, WHATSAPP_WEB_WS_URL_FALLBACK,
};
use whatsapp_rust::version::{WA_WEB_VERSION, parse_sw_js};
use whatsapp_rust::wacore::net::{StreamingHttpResponse, UploadBody};
use whatsapp_rust::wacore::stats::HttpResourceReport;

/// The next address is tried this long after the last one, unless that failed sooner.
const HEAD_START: Duration = Duration::from_millis(300);
/// The library gives up on everything together after 20 seconds.
const VERSION_WAIT: Duration = Duration::from_secs(9);
/// The page that names the current version of WhatsApp Web.
const VERSION_PAGE: &str = "/sw.js";
/// The last one that page named, in the data folder.
const VERSION_FILE: &str = "version";

const NONE: u8 = 0;
const V4: u8 = 4;
const V6: u8 = 6;

/// What is known about the way to WhatsApp, shared with the engine.
#[derive(Default)]
pub struct Way {
    /// The family of the last connection, until WhatsApp answered over it.
    unproven: AtomicU8,
    /// Whether any address answered since the last look.
    reached: AtomicBool,
}

impl Way {
    /// WhatsApp answered, so the last address was a good one.
    pub fn proven(&self) {
        self.unproven.store(NONE, Ordering::Relaxed);
    }

    /// Whether any server answered since this was last asked.
    pub fn take_reached(&self) -> bool {
        self.reached.swap(false, Ordering::Relaxed)
    }
}

/// Connects to whichever address of a name answers first.
struct Dialer(Arc<Way>);

/// The addresses in the order to try them: families in turn, and one that connected last
/// time without WhatsApp ever answering comes second.
fn in_turn(found: impl Iterator<Item = SocketAddr>, unproven: u8) -> Vec<SocketAddr> {
    let (six, four): (Vec<_>, Vec<_>) = found.partition(SocketAddr::is_ipv6);
    let (first, second) = match unproven {
        V6 => (four, six),
        _ => (six, four),
    };
    let (mut first, mut second) = (first.into_iter(), second.into_iter());
    let mut all = vec![];
    loop {
        let pair = [first.next(), second.next()];
        if pair == [None, None] {
            return all;
        }
        all.extend(pair.into_iter().flatten());
    }
}

async fn connect(addresses: Vec<SocketAddr>) -> std::io::Result<TcpStream> {
    let mut waiting = addresses.into_iter();
    // Dropping it stops the others.
    let mut tries = JoinSet::new();
    let mut failed = std::io::ErrorKind::HostUnreachable.into();
    loop {
        let more = waiting.next().map(|a| tries.spawn(TcpStream::connect(a)));
        if tries.is_empty() {
            return Err(failed);
        }
        let ended = match more {
            Some(_) => match timeout(HEAD_START, tries.join_next()).await {
                Ok(ended) => ended,
                Err(_) => continue,
            },
            None => tries.join_next().await,
        };
        match ended {
            Some(Ok(Ok(stream))) => return Ok(stream),
            Some(Ok(Err(e))) => failed = e,
            _ => {}
        }
    }
}

#[whatsapp_rust::async_trait]
impl StreamDialer for Dialer {
    async fn dial(&self, host: &str, port: u16) -> Result<BoxedStream, TokioTransportError> {
        let found = tokio::net::lookup_host((host, port)).await?;
        let addresses = in_turn(found, self.0.unproven.load(Ordering::Relaxed));
        let stream = connect(addresses).await?;
        // Small messages go out at once.
        let _ = stream.set_nodelay(true);
        let family = match stream.peer_addr()?.is_ipv6() {
            true => V6,
            false => V4,
        };
        self.0.unproven.store(family, Ordering::Relaxed);
        self.0.reached.store(true, Ordering::Relaxed);
        Ok(Box::new(stream))
    }
}

/// Both ports at once, as WhatsApp Web does it.
pub fn transport(way: &Arc<Way>) -> RacingTransportFactory {
    let factory = || TokioWebSocketTransportFactory::new().with_dialer(Dialer(way.clone()));
    RacingTransportFactory::new(
        Arc::new(factory()),
        Arc::new(factory().with_url(WHATSAPP_WEB_WS_URL_FALLBACK)),
        Arc::new(TokioRuntime),
    )
}

/// The requests of the library. Without the page that names the version it would not even
/// try to connect; here the last known one is used then.
pub struct Http {
    inner: UreqHttpClient,
    home: PathBuf,
}

impl Http {
    pub fn new(home: PathBuf) -> Self {
        let inner = UreqHttpClient::new();
        Self { inner, home }
    }

    /// The newer of the last one we heard of and the one the library was made with.
    fn known_version(&self) -> u32 {
        let saved = std::fs::read_to_string(self.home.join(VERSION_FILE));
        let saved = saved.ok().and_then(|s| s.trim().parse().ok());
        saved.unwrap_or(0).max(WA_WEB_VERSION.2)
    }

    async fn version_page(&self, request: HttpRequest) -> HttpResponse {
        if let Ok(Ok(page)) = timeout(VERSION_WAIT, self.inner.execute(request)).await
            && page.status_code == 200
            && let Some(found) = std::str::from_utf8(&page.body).ok().and_then(parse_sw_js)
            // Zero is what the library makes of a page that names none.
            && found.2 > 0
        {
            // Only missed the next time that the page does not load.
            let _ = std::fs::write(self.home.join(VERSION_FILE), found.2.to_string());
            return page;
        }
        let known = format!("client_revision\":{};", self.known_version());
        HttpResponse::new(200, known.into_bytes())
    }
}

#[whatsapp_rust::async_trait]
impl HttpClient for Http {
    async fn execute(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        match request.url.ends_with(VERSION_PAGE) {
            true => Ok(self.version_page(request).await),
            false => self.inner.execute(request).await,
        }
    }

    fn supports_streaming(&self) -> bool {
        self.inner.supports_streaming()
    }

    fn execute_streaming(&self, request: HttpRequest) -> Result<StreamingHttpResponse, HttpError> {
        self.inner.execute_streaming(request)
    }

    fn supports_upload_streaming(&self) -> bool {
        self.inner.supports_upload_streaming()
    }

    fn execute_upload(
        &self,
        request: HttpRequest,
        body: UploadBody,
        length: u64,
    ) -> Result<HttpResponse, HttpError> {
        self.inner.execute_upload(request, body, length)
    }

    fn resource_report(&self) -> Option<HttpResourceReport> {
        self.inner.resource_report()
    }
}

/// The current version, asked anew. The library keeps the one it has for a day.
pub async fn newest_version(home: PathBuf) -> Option<(u32, u32, u32)> {
    let client: Arc<dyn HttpClient> = Arc::new(Http::new(home));
    let version = whatsapp_rust::version::fetch_latest_app_version(&client).await;
    version.ok()
}

/// Our addresses on the way to the internet; both empty without one. Nothing is sent for
/// this: Windows only looks up which network it would take.
pub fn way_out() -> [Option<IpAddr>; 2] {
    static TARGETS: OnceLock<[SocketAddr; 2]> = OnceLock::new();
    // Any public address would do.
    let targets = TARGETS.get_or_init(|| {
        [
            SocketAddr::from(([1, 1, 1, 1], 443)),
            SocketAddr::from(([0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111], 443)),
        ]
    });
    targets.map(|target| {
        let any: SocketAddr = match target.is_ipv6() {
            true => (std::net::Ipv6Addr::UNSPECIFIED, 0).into(),
            false => (std::net::Ipv4Addr::UNSPECIFIED, 0).into(),
        };
        let socket = UdpSocket::bind(any).ok()?;
        socket.connect(target).ok()?;
        let own = socket.local_addr().ok()?.ip();
        (!own.is_loopback() && !own.is_unspecified()).then_some(own)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[test]
    fn families_are_tried_in_turn() {
        let found = [
            "[2001:db8::1]:443",
            "[2001:db8::2]:443",
            "10.0.0.1:443",
            "10.0.0.2:443",
            "10.0.0.3:443",
        ];
        let order = |unproven| {
            let found = found.iter().map(|a| address(a));
            let order = in_turn(found, unproven).into_iter();
            order.map(|a| a.is_ipv6()).collect::<Vec<_>>()
        };
        assert_eq!(order(NONE), [true, false, true, false, false]);
        assert_eq!(order(V4), [true, false, true, false, false]);
        // It connected last time, but WhatsApp was never heard over it.
        assert_eq!(order(V6), [false, true, false, true, false]);
        assert!(in_turn(std::iter::empty(), NONE).is_empty());
    }

    #[tokio::test]
    async fn an_address_that_leads_nowhere_does_not_stop_the_others() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let good = server.local_addr().unwrap();
        // Kept for documentation: nobody answers there.
        let silent = address("192.0.2.1:443");
        let began = std::time::Instant::now();
        let stream = connect(vec![silent, good]).await.unwrap();
        assert_eq!(stream.peer_addr().unwrap(), good);
        assert!(began.elapsed() < Duration::from_secs(5));
        assert!(connect(vec![]).await.is_err());
    }

    #[tokio::test]
    async fn the_last_known_version_is_used_when_the_page_does_not_load() {
        let home = std::env::temp_dir().join(format!("walrust-version-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let http = Http::new(home.clone());
        // Nobody listens there.
        let page = || HttpRequest::get("http://127.0.0.1:1/sw.js");
        let version = async || {
            let answer = http.execute(page()).await.unwrap();
            parse_sw_js(std::str::from_utf8(&answer.body).unwrap()).unwrap()
        };
        assert_eq!(version().await, WA_WEB_VERSION);
        let newer = WA_WEB_VERSION.2 + 5;
        std::fs::write(home.join(VERSION_FILE), newer.to_string()).unwrap();
        assert_eq!(version().await, (2, 3000, newer));
        // An old one, or nonsense, is not used.
        for bad in ["12", "x"] {
            std::fs::write(home.join(VERSION_FILE), bad).unwrap();
            assert_eq!(version().await, WA_WEB_VERSION);
        }
        // Everything else fails as it did.
        assert!(
            http.execute(HttpRequest::get("http://127.0.0.1:1/a"))
                .await
                .is_err()
        );
        std::fs::remove_dir_all(&home).unwrap();
    }
}
