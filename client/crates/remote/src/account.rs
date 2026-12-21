//! The account calls of the command line, as the Go client makes them: the
//! transcript key for the portal password (`sub login`), who an API key
//! belongs to, and the terminal sign-in of `sub acp --login`. Asking the
//! person is the caller's: prompts come in as functions.

use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use reqwest::{Method, StatusCode, redirect};
use serde::Deserialize;
use sub_wire::Secret;
use sub_wire::config;
use sub_wire::proto::MeResponse;
use tokio::time::Instant;
use url::{Host, Url};

use crate::address::session_url;
use crate::error::plain;

const SESSION_PATH: &str = "/v1/session";
const TRANSCRIPT_KEY_PATH: &str = "/v1/transcript-key";
const ME_PATH: &str = "/v1/me";

pub(crate) const NO_TOKEN: &str = "no API token: run `sub init` first";

/// The https address of `path` beside the session endpoint, for requests
/// that carry the password or the transcript key: plain http only to this
/// machine.
pub fn secret_url(server: &str, path: &str) -> Result<Url, String> {
    let mut url = session_url(server).map_err(|e| e.to_string())?;
    let scheme = if url.scheme() == "wss" {
        "https"
    } else if loopback(&url) {
        "http"
    } else {
        return Err(format!(
            "server {server:?} is not TLS (ws://): refusing to send secrets; use wss://"
        ));
    };
    beside(&mut url, scheme, path)?;
    Ok(url)
}

/// `path` on the host and scheme the session dials: the key already goes
/// there, so reading the account adds no exposure.
fn account_url(server: &str, path: &str) -> Result<Url, String> {
    let mut url = session_url(server).map_err(|e| e.to_string())?;
    let scheme = if url.scheme() == "wss" {
        "https"
    } else {
        "http"
    };
    beside(&mut url, scheme, path)?;
    Ok(url)
}

fn beside(url: &mut Url, scheme: &str, path: &str) -> Result<(), String> {
    url.set_scheme(scheme)
        .map_err(|()| format!("server: cannot use {scheme}"))?;
    let base = url.path();
    let base = base.strip_suffix(SESSION_PATH).unwrap_or(base).to_string();
    url.set_path(&(base + path));
    url.set_query(None);
    url.set_fragment(None);
    Ok(())
}

fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// An answer: its status line ("404 Not Found") and at most `cap` bytes of
/// its body.
pub(crate) struct Answer {
    pub status: StatusCode,
    pub body: Vec<u8>,
}

impl Answer {
    /// The body for a message: one trimmed text without control characters.
    pub fn text(&self) -> String {
        plain(String::from_utf8_lossy(&self.body).trim())
    }

    pub fn status_line(&self) -> String {
        self.status.to_string()
    }
}

/// Sends a request with the API key. Redirects are not followed: one could
/// take the key or the password elsewhere.
pub(crate) async fn call(
    method: Method,
    url: Url,
    token: &Secret,
    body: Option<Vec<u8>>,
    timeout: Duration,
    cap: usize,
) -> Result<Answer, String> {
    let mut builder = reqwest::Client::builder()
        .redirect(redirect::Policy::none())
        .timeout(timeout);
    if loopback(&url) {
        builder = builder.no_proxy();
    }
    let client = builder.build().map_err(connect_error)?;
    let mut request = client.request(method, url).bearer_auth(token.expose());
    if let Some(body) = body {
        request = request
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
    }
    let mut response = request.send().await.map_err(connect_error)?;
    let status = response.status();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(connect_error)? {
        let room = cap - body.len();
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if body.len() == cap {
            break;
        }
    }
    Ok(Answer { status, body })
}

/// The innermost cause says what went wrong: "Connection refused".
fn connect_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        return "the server did not answer in time".into();
    }
    let error = error.without_url();
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(inner) = cause {
        text = inner.to_string();
        cause = inner.source();
    }
    format!("no connection to the server: {text}")
}

/// Asks the server for the transcript key the portal password derives. The
/// key, not the password, is what `sub login` saves.
pub async fn fetch_transcript_key(
    server: &str,
    token: &Secret,
    password: &Secret,
) -> Result<Secret, String> {
    if token.is_empty() {
        return Err(NO_TOKEN.into());
    }
    let url = secret_url(server, TRANSCRIPT_KEY_PATH)?;
    let body = serde_json::to_vec(&serde_json::json!({ "password": password.expose() }))
        .map_err(|e| e.to_string())?;
    let answer = call(
        Method::POST,
        url,
        token,
        Some(body),
        Duration::from_secs(60),
        64 << 10,
    )
    .await?;
    match answer.status {
        StatusCode::OK => {}
        StatusCode::UNAUTHORIZED => return Err("the server refused the API token".into()),
        StatusCode::FORBIDDEN => {
            return Err(format!(
                "the server refused the password: {}",
                answer.text()
            ));
        }
        StatusCode::NOT_FOUND => return Err("this server does not keep transcripts".into()),
        _ => {
            return Err(format!(
                "transcript key: {}: {}",
                answer.status_line(),
                answer.text()
            ));
        }
    }
    #[derive(Deserialize)]
    struct Key {
        #[serde(default)]
        key: Secret,
    }
    // The parser's message could quote the key.
    let key: Key = sub_wire::json::from_slice(&answer.body)
        .map_err(|_| "transcript key: the server's answer is not JSON".to_string())?;
    match STANDARD.decode(key.key.expose()) {
        Ok(bytes) if bytes.len() == 32 => Ok(key.key),
        _ => Err("transcript key: the server sent no valid key".into()),
    }
}

/// Why the account could not be read.
#[derive(Debug, PartialEq)]
pub enum AccountError {
    /// A server without `/v1/me` (an older sub2agentd).
    NoAccountData,
    Failed(String),
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AccountError::NoAccountData => f.write_str("this server does not report usage"),
            AccountError::Failed(why) => f.write_str(why),
        }
    }
}

/// `GET /v1/me`: who the key belongs to.
pub async fn fetch_me(server: &str, token: &Secret) -> Result<MeResponse, AccountError> {
    let failed = AccountError::Failed;
    if token.is_empty() {
        return Err(failed(NO_TOKEN.into()));
    }
    let url = account_url(server, ME_PATH).map_err(failed)?;
    let answer = call(
        Method::GET,
        url,
        token,
        None,
        Duration::from_secs(10),
        1 << 20,
    )
    .await
    .map_err(failed)?;
    match answer.status {
        // The body may echo credentials. Only a verified, nonempty user
        // name is eligible to appear in a sign-in confirmation.
        StatusCode::OK => {
            let me = sub_wire::json::from_slice::<MeResponse>(&answer.body)
                .map_err(|_| failed(format!("{ME_PATH}: invalid account data")))?;
            if me.user.trim().is_empty() || me.user.contains(token.expose()) {
                return Err(failed(format!("{ME_PATH}: missing account identity")));
            }
            Ok(me)
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            Err(failed("the server refused the API token".into()))
        }
        StatusCode::NOT_FOUND => Err(AccountError::NoAccountData),
        _ => Err(failed(format!("{ME_PATH}: {}", answer.status_line()))),
    }
}

/// How `acp_login` asks: one answer per prompt; `read_secret` does not
/// echo on a terminal.
pub struct Prompts<'a> {
    pub read: &'a mut dyn FnMut(&str) -> io::Result<String>,
    pub read_secret: &'a mut dyn FnMut(&str) -> io::Result<String>,
}

fn config_name(path: &Path) -> String {
    if path.as_os_str().is_empty() {
        return "your config file".into();
    }
    path.display().to_string()
}

/// `sub acp --login`, the terminal sign-in an ACP client runs: asks for the
/// server and API key, verifies the key with the server, and only then
/// writes them. A cancelled or refused sign-in leaves the config as it was.
/// A switch of server or user drops the transcript key, which belongs to
/// the old identity.
pub async fn acp_login(
    config_path: &Path,
    out: &mut dyn Write,
    prompts: Prompts<'_>,
) -> Result<(), String> {
    let old = config::read_client_file(config_path).map_err(|e| e.to_string())?;
    let mut prompt = "sub2agent server".to_string();
    if !old.server.is_empty() {
        prompt += &format!(" [{}]", old.server);
    }
    let server = (prompts.read)(&(prompt + ": ")).map_err(|e| format!("sign-in cancelled: {e}"))?;
    let mut server = server.trim().to_string();
    if server.is_empty() {
        server = old.server.clone();
    }
    secret_url(&server, ME_PATH)?;
    let token = (prompts.read_secret)("API key (sub_k_...): ")
        .map_err(|e| format!("sign-in cancelled: {e}"))?;
    let token = Secret::new(token.trim());
    if token.is_empty() {
        return Err("sign-in cancelled: no API key entered".into());
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    let verify = |server: String, token: Secret| async move {
        let me = tokio::time::timeout_at(deadline, async { fetch_me(&server, &token).await });
        match me.await {
            Ok(me) => me.map(|me| me.user),
            Err(_) => Err(AccountError::Failed(
                "the server did not answer in time".into(),
            )),
        }
    };
    let user = match verify(server.clone(), token.clone()).await {
        Ok(user) => user,
        Err(AccountError::NoAccountData) => {
            return Err(format!(
                "{server} cannot verify API keys. Check the server address and version. Nothing was saved."
            ));
        }
        Err(e) => return Err(format!("the key was not accepted, nothing was saved: {e}")),
    };
    let mut old_user = String::new();
    if !old.token.is_empty() && old.server == server {
        old_user = verify(old.server.clone(), old.token.clone())
            .await
            .unwrap_or_default();
    }
    let same_identity = old.server == server && !old_user.is_empty() && old_user == user;
    let mut current = config::read_client_file(config_path).map_err(|e| e.to_string())?;
    if current.server != old.server || current.token != old.token {
        return Err("The sign-in changed during verification. Retry to switch accounts.".into());
    }
    current.server = server.clone();
    current.token = token;
    if !same_identity {
        current.transcript.key = Secret::default();
    }
    config::write_client(config_path, &current).map_err(|e| e.to_string())?;
    let mut said = writeln!(
        out,
        "Signed in to {server} as {}. Saved to {}.",
        plain(&user),
        config_name(config_path)
    );
    if !same_identity && !old.transcript.key.is_empty() {
        said = said.and(writeln!(
            out,
            "The transcript key belonged to the previous sign-in and was removed: \
             run `sub login` to sync sessions again."
        ));
    }
    said.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Go: TestLoginRefusesPlaintextRemoteServer. `sub login` sends the
    /// portal password: never over plain ws:// to another host.
    #[test]
    fn login_refuses_plaintext_remote_server() {
        for (server, want) in [
            (
                "wss://gw.example.com",
                "https://gw.example.com/v1/transcript-key",
            ),
            (
                "wss://gw.example.com/prefix/v1/session",
                "https://gw.example.com/prefix/v1/transcript-key",
            ),
            (
                "ws://127.0.0.1:8080",
                "http://127.0.0.1:8080/v1/transcript-key",
            ),
            (
                "ws://localhost:8080/v1/session",
                "http://localhost:8080/v1/transcript-key",
            ),
            ("ws://gw.example.com", ""),
            ("ws://10.0.0.2:8080", ""),
            ("http://localhost.evil.com", ""),
        ] {
            let got = secret_url(server, TRANSCRIPT_KEY_PATH);
            match (want, got) {
                ("", Err(e)) => assert!(e.contains("not TLS"), "{server}: {e}"),
                ("", Ok(url)) => panic!("{server}: sent the password to {url}"),
                (want, got) => assert_eq!(got.unwrap().as_str(), want, "{server}"),
            }
        }
    }

    #[tokio::test]
    async fn terminal_login_does_not_request_a_secret_for_an_insecure_remote_host() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let prompts = Prompts {
            read: &mut |_| Ok("http://example.invalid".into()),
            read_secret: &mut |_| panic!("requested a token for a plaintext remote address"),
        };
        let result = acp_login(&path, &mut Vec::new(), prompts).await;
        assert!(result.unwrap_err().contains("not TLS"));
        assert!(!path.exists());
    }

    #[test]
    fn account_calls_go_where_the_session_does() {
        for (server, want) in [
            ("ws://gw.example.com", "http://gw.example.com/v1/me"),
            (
                "https://gw.example.com/p/v1/session?x=1",
                "https://gw.example.com/p/v1/me",
            ),
        ] {
            assert_eq!(account_url(server, ME_PATH).unwrap().as_str(), want);
        }
    }
}
