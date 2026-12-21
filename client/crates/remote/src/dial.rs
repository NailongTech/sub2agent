//! Opens the WebSocket: directly or through the environment's proxy, with
//! TLS against the system's certificates.

use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use sub_wire::Secret;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_socks::tcp::Socks5Stream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{self, Error as WsError};
use tokio_tungstenite::{WebSocketStream, client_async_with_config};
use url::{Host, Url};

use crate::Error;
use crate::hints::explain_dial;
use crate::proxy::ProxyEnv;

/// An ACP message may have 30 MiB, plus its envelope. Anything far over that
/// is not from our server.
const MAX_FRAME: usize = 64 << 20;
/// How long one address family may keep the other one waiting.
const FALLBACK: Duration = Duration::from_millis(300);
const MAX_PROXY_ANSWER: usize = 16 << 10;

pub(crate) trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

pub(crate) type Socket = WebSocketStream<Box<dyn Stream>>;

/// How to reach servers: the proxy and the trusted certificates.
#[derive(Clone)]
pub struct Network {
    proxy: ProxyEnv,
    roots: Arc<RootCertStore>,
}

impl Network {
    /// `HTTPS_PROXY`, `HTTP_PROXY` and `NO_PROXY`, and the certificates this
    /// system trusts (or those in `SSL_CERT_FILE` and `SSL_CERT_DIR`).
    pub fn from_env() -> Self {
        let get = |name: &str| std::env::var(name).ok();
        Self::new(get, rustls_native_certs::load_native_certs().certs)
    }

    /// Explicit settings: `get` looks up the proxy variables.
    pub fn new(
        get: impl Fn(&str) -> Option<String>,
        trusted: Vec<rustls::pki_types::CertificateDer<'static>>,
    ) -> Self {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(trusted);
        Network {
            proxy: ProxyEnv::new(get),
            roots: Arc::new(roots),
        }
    }
}

/// Why there is no WebSocket; see `explain_dial` for the words.
#[derive(Debug)]
pub(crate) enum Failure {
    Status(u16),
    Untrusted(String),
    UnknownHost(String),
    TimedOut,
    Other(String),
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::ConnectionRefused => Failure::Other("connection refused".into()),
            io::ErrorKind::TimedOut => Failure::TimedOut,
            _ => Failure::Other(e.to_string()),
        }
    }
}

/// `config` is the config file named in the advice of an error.
pub(crate) async fn dial(
    net: &Network,
    url: &Url,
    token: &Secret,
    limit: Duration,
    config: Option<&Path>,
) -> Result<Socket, Error> {
    let proxy = net.proxy.pick(url);
    match timeout(limit, open(net, url, token, proxy)).await {
        Ok(Ok(socket)) => Ok(socket),
        Ok(Err(failure)) => Err(explain_dial(&failure, url, proxy, config)),
        Err(_) => Err(explain_dial(&Failure::TimedOut, url, proxy, config)),
    }
}

async fn open(
    net: &Network,
    url: &Url,
    token: &Secret,
    proxy: Option<&Url>,
) -> Result<Socket, Failure> {
    let other = |e: &dyn std::fmt::Display| Failure::Other(e.to_string());
    let (host, port) = host_port(url).ok_or_else(|| other(&"the address has no host"))?;

    let mut request = url.as_str().into_client_request().map_err(|e| other(&e))?;
    let mut bearer = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
        .map_err(|_| other(&"the API key has characters that no key has"))?;
    bearer.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, bearer);

    let tcp = match proxy {
        Some(proxy) => through(proxy, &host, port).await?,
        None => connect_tcp(&host, port).await?,
    };
    let stream: Box<dyn Stream> = if url.scheme() == "wss" {
        tls(net, &host, tcp).await?
    } else {
        tcp
    };
    let limits = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME));
    match client_async_with_config(request, stream, Some(limits)).await {
        Ok((socket, _)) => Ok(socket),
        Err(WsError::Http(response)) => Err(Failure::Status(response.status().as_u16())),
        Err(tungstenite::Error::Io(e)) => Err(e.into()),
        Err(e) => Err(other(&e)),
    }
}

/// The host without the brackets of an IPv6 address.
fn host_port(url: &Url) -> Option<(String, u16)> {
    let host = match url.host()? {
        Host::Ipv6(ip) => ip.to_string(),
        host => host.to_string(),
    };
    let port = match url.scheme() {
        "socks5" | "socks5h" => url.port().unwrap_or(1080),
        _ => url.port_or_known_default()?,
    };
    Some((host, port))
}

async fn tls(net: &Network, host: &str, tcp: Box<dyn Stream>) -> Result<Box<dyn Stream>, Failure> {
    let other = |e: &dyn std::fmt::Display| Failure::Other(e.to_string());
    // The provider with post-quantum key exchange is harder to cross-compile.
    #[expect(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| other(&e))?
        .with_root_certificates(net.roots.clone())
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_string()).map_err(|e| other(&e))?;
    let connected = TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await;
    match connected {
        Ok(stream) => Ok(Box::new(stream)),
        Err(e) => {
            let inner = e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>());
            match inner {
                Some(rustls::Error::InvalidCertificate(why)) => {
                    Err(Failure::Untrusted(why.to_string()))
                }
                _ => Err(e.into()),
            }
        }
    }
}

/// Connects to the first address that answers. A dead IPv6 route must not
/// hold up a working IPv4 one, so the second family starts a little later
/// beside the first.
async fn connect_tcp(host: &str, port: u16) -> Result<Box<dyn Stream>, Failure> {
    let found = tokio::net::lookup_host((host, port)).await;
    let all: Vec<SocketAddr> = found
        .map_err(|_| Failure::UnknownHost(host.to_string()))?
        .collect();
    connect_resolved(host, all).await
}

async fn connect_resolved(host: &str, all: Vec<SocketAddr>) -> Result<Box<dyn Stream>, Failure> {
    let Some(first) = all.first().copied() else {
        return Err(Failure::UnknownHost(host.to_string()));
    };
    let (now, later): (Vec<_>, Vec<_>) = all
        .into_iter()
        .partition(|a| a.is_ipv4() == first.is_ipv4());
    let tcp = connect_families(now, later).await?;
    // Every key typed is a frame of its own: never wait to fill a packet.
    tcp.set_nodelay(true)?;
    Ok(Box::new(tcp))
}

async fn connect_families(now: Vec<SocketAddr>, later: Vec<SocketAddr>) -> io::Result<TcpStream> {
    if later.is_empty() {
        return each(now).await;
    }
    // Stagger only while the preferred family is still trying. An immediate
    // refusal must leave the remaining dial budget to the other family.
    let mut first = std::pin::pin!(each(now));
    if let Ok(result) = timeout(FALLBACK, &mut first).await {
        return match result {
            Ok(tcp) => Ok(tcp),
            Err(e) => each(later).await.map_err(|_| e),
        };
    }
    let mut second = std::pin::pin!(each(later));
    tokio::select! {
        result = &mut first => match result {
            Ok(tcp) => Ok(tcp),
            Err(e) => second.await.map_err(|_| e),
        },
        result = &mut second => match result {
            Ok(tcp) => Ok(tcp),
            Err(_) => first.await,
        },
    }
}

#[tokio::test]
async fn refused_ipv6_does_not_consume_the_entire_ipv4_dial_budget() {
    // localhost can resolve to ::1 first, with a relay listening only on IPv4.
    // Port zero cannot have a listening service.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addresses = vec!["[::1]:0".parse().unwrap(), listener.local_addr().unwrap()];
    let mut stream = timeout(FALLBACK, connect_resolved("localhost", addresses))
        .await
        .expect("IPv4 was delayed after IPv6 already failed")
        .expect("IPv4 listener");
    stream.write_all(b"ok").await.unwrap();
    let (mut peer, _) = listener.accept().await.unwrap();
    let mut received = [0; 2];
    peer.read_exact(&mut received).await.unwrap();
    assert_eq!(&received, b"ok");
}

async fn each(addresses: Vec<SocketAddr>) -> io::Result<TcpStream> {
    let mut last = io::Error::other("no address");
    for address in addresses {
        match TcpStream::connect(address).await {
            Ok(tcp) => return Ok(tcp),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn through(proxy: &Url, host: &str, port: u16) -> Result<Box<dyn Stream>, Failure> {
    let other = |text: String| Failure::Other(text);
    let (proxy_host, proxy_port) =
        host_port(proxy).ok_or_else(|| other("the proxy address has no host".into()))?;
    let login = proxy.password().map(|password| {
        let decode = |s: &str| percent_decode(s);
        (decode(proxy.username()), decode(password))
    });
    match proxy.scheme() {
        "http" => {
            let mut tcp = connect_tcp(&proxy_host, proxy_port).await?;
            http_connect(&mut tcp, host, port, login).await?;
            Ok(tcp)
        }
        "socks5" | "socks5h" => {
            let tcp = connect_tcp(&proxy_host, proxy_port).await?;
            // The proxy looks the name up, as with the Go client.
            let target = (host, port);
            let tunnel = match &login {
                Some((user, password)) => {
                    Socks5Stream::connect_with_password_and_socket(tcp, target, user, password)
                        .await
                }
                None => Socks5Stream::connect_with_socket(tcp, target).await,
            };
            let tunnel = tunnel.map_err(|e| other(e.to_string()))?;
            Ok(Box::new(tunnel))
        }
        scheme => Err(other(format!("a {scheme} proxy is not supported"))),
    }
}

async fn http_connect(
    tcp: &mut Box<dyn Stream>,
    host: &str,
    port: u16,
    login: Option<(String, String)>,
) -> Result<(), Failure> {
    let target = match host.contains(':') {
        true => format!("[{host}]:{port}"),
        false => format!("{host}:{port}"),
    };
    let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some((user, password)) = login {
        let login = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        request += &format!("Proxy-Authorization: Basic {login}\r\n");
    }
    tcp.write_all((request + "\r\n").as_bytes()).await?;
    tcp.flush().await?;
    // Byte by byte: what follows the empty line belongs to the server.
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        if answer.len() == MAX_PROXY_ANSWER {
            return Err(Failure::Other("the proxy's answer makes no sense".into()));
        }
        answer.push(tcp.read_u8().await?);
    }
    let answer = String::from_utf8_lossy(&answer);
    let status = answer.lines().next().unwrap_or_default();
    let mut words = status.splitn(3, ' ');
    match (words.next(), words.next()) {
        (Some(http), Some("200")) if http.starts_with("HTTP/1.") => Ok(()),
        (Some(http), Some(_)) if http.starts_with("HTTP/1.") => {
            let why = words.next().unwrap_or(status);
            Err(Failure::Other(crate::error::plain(why)))
        }
        _ => Err(Failure::Other("the proxy's answer makes no sense".into())),
    }
}

fn percent_decode(text: &str) -> String {
    // `url` keeps a login encoded and has no decoder of its own; a form
    // decoder also turns `+` into a space, so that is protected first.
    let text = text
        .replace('+', "%2B")
        .replace('&', "%26")
        .replace('=', "%3D");
    url::form_urlencoded::parse(text.as_bytes())
        .next()
        .map(|(decoded, _)| decoded.into_owned())
        .unwrap_or_default()
}
