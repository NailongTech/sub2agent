//! `sub login`, `sub sync` and `sub acp --login` against the real server.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;

use sub_remote::account::{Prompts, acp_login, fetch_transcript_key};
use sub_remote::push::Pusher;
use sub_wire::Secret;
use sub_wire::config;

use crate::server::{Server, pty};
use crate::transcripts::{SID_B, claude, machine, read, run, session_file, with_key};

/// Go: TestSubSyncUploadsLocalHistory. `sub sync` uploads a project's local
/// history the sessions did not; a machine with nothing then resumes the
/// whole session, complete lines only.
#[tokio::test(flavor = "multi_thread")]
async fn sub_sync_uploads_local_history() {
    let script = claude("");
    let agents = [pty("claude", &script)];
    let Some(server) = Server::start_keepalive(&agents, "8m", "2s") else {
        return;
    };
    let config = with_key(&server).await;
    let here = machine(&server, "home1");
    let cwd = here.cwd.display().to_string();
    let pad = "x".repeat(1000);
    let body = format!(
        "{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"fix the parser\"}},\"cwd\":\"{cwd}\"}}\n{}",
        format!("{{\"type\":\"assistant\",\"pad\":\"{pad}\"}}\n").repeat(6000)
    ); // ~6 MB: two chunks
    let file = session_file(&here, SID_B);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, format!("{body}{{\"half\":")).unwrap();

    let mut pusher = Pusher::new(&config, &here.cwd).unwrap();
    pusher.home = here.home.clone();
    let plan = pusher.plan().await.unwrap();
    assert_eq!(plan.len(), 1, "{plan:?}");
    assert_eq!(plan[0].id, SID_B);
    assert_eq!(plan[0].title.as_deref(), Some("fix the parser"));
    assert_eq!(plan[0].bytes, body.len() as i64);
    let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let told = sent.clone();
    pusher
        .push(&plan[0], move |n| told.lock().unwrap().push(n))
        .await
        .unwrap();
    let sent = sent.lock().unwrap().clone();
    assert!(sent.len() >= 2, "{sent:?}");
    assert_eq!(sent.last(), Some(&(body.len() as i64)));
    assert!(pusher.plan().await.unwrap().is_empty());

    let mut other = machine(&server, "home2");
    other.resume_id = SID_B.into();
    let resumed = session_file(&other, SID_B);
    run(&config, other).await;
    assert!(read(&resumed) == body, "the archive gave back another file");
}

/// A file that does not continue the archive's copy is skipped and named.
#[tokio::test(flavor = "multi_thread")]
async fn sub_sync_skips_a_diverged_file() {
    let Some(server) = Server::start(&[pty("claude", &claude(""))]) else {
        return;
    };
    let config = with_key(&server).await;
    let here = machine(&server, "home1");
    let file = session_file(&here, SID_B);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "{\"n\":1}\n").unwrap();
    let mut pusher = Pusher::new(&config, &here.cwd).unwrap();
    pusher.home = here.home.clone();
    let plan = pusher.plan().await.unwrap();
    pusher.push(&plan[0], |_| {}).await.unwrap();

    std::fs::write(&file, "{\"n\":\"other\"}\n{\"n\":2}\n").unwrap();
    let plan = pusher.plan().await.unwrap();
    let error = pusher.push(&plan[0], |_| {}).await.unwrap_err();
    assert_eq!(
        error,
        format!("local transcript does not continue the archive's copy: {SID_B}")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn login_with_a_wrong_password_is_refused() {
    let Some(server) = Server::start(&[pty("claude", "pass")]) else {
        return;
    };
    let config = server.config();
    let wrong = Secret::new("not it");
    let error = fetch_transcript_key(&server.url, &config.token, &wrong)
        .await
        .unwrap_err();
    assert_eq!(error, "the server refused the password: wrong password");
    let error = fetch_transcript_key(&server.url, &Secret::new("sub_k_nope"), &wrong)
        .await
        .unwrap_err();
    assert_eq!(error, "the server refused the API token");
    let mut pusher_config = config.clone();
    pusher_config.transcript.key = Secret::default();
    let error = Pusher::new(&pusher_config, server.dir.path())
        .err()
        .unwrap();
    assert_eq!(error, "no transcript key: run `sub login` first");
}

/// Signs in with these answers, the server's first, as Go's tests do: one
/// source answers both prompts.
async fn sign_in(path: &std::path::Path, lines: &[&str]) -> (Result<(), String>, String) {
    let queue = RefCell::new(lines.iter().map(|l| l.to_string()).collect::<VecDeque<_>>());
    let next = |_: &str| {
        let line = queue.borrow_mut().pop_front();
        line.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "EOF"))
    };
    let (mut read, mut read_secret) = (next, next);
    let prompts = Prompts {
        read: &mut read,
        read_secret: &mut read_secret,
    };
    let mut out = Vec::new();
    let done = acp_login(path, &mut out, prompts).await;
    (done, String::from_utf8(out).unwrap())
}

/// Go: TestACPLoginRejectedKeyKeepsConfig. A key the server refuses is
/// never saved, and the config that was there stays as it was.
#[tokio::test(flavor = "multi_thread")]
async fn acp_login_rejected_key_keeps_config() {
    let Some(server) = Server::start(&[pty("claude", "pass")]) else {
        return;
    };
    let path = server.path("config.toml");
    config::update_client(&path, |c| {
        c.server = server.url.clone();
        c.token = Secret::new("sub_k_old");
    })
    .unwrap();
    let before = std::fs::read(&path).unwrap();
    let (done, _) = sign_in(&path, &["", "sub_k_wrong_key_0123456789"]).await;
    let error = done.unwrap_err();
    assert!(
        error.starts_with("the key was not accepted, nothing was saved: the server refused"),
        "{error}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);

    let (done, _) = sign_in(&path, &["", "  "]).await;
    assert_eq!(done.unwrap_err(), "sign-in cancelled: no API key entered");
    let (done, _) = sign_in(&path, &[""]).await;
    assert_eq!(done.unwrap_err(), "sign-in cancelled: EOF");
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

/// Go: TestACPLoginSavesVerifiedKey. A verified key is written, and a change
/// of identity drops the transcript key derived for the old one; the same
/// identity keeps it.
#[tokio::test(flavor = "multi_thread")]
async fn acp_login_saves_verified_key() {
    let Some(server) = Server::start(&[pty("claude", "pass")]) else {
        return;
    };
    let path = server.path("config.toml");
    config::update_client(&path, |c| {
        c.server = "https://old.example.com".into();
        c.token = Secret::new("sub_k_old");
        c.transcript.key = Secret::new("b2xkLWtleQ");
    })
    .unwrap();
    let (done, said) = sign_in(&path, &[&server.url, &server.key]).await;
    done.unwrap();
    assert_eq!(
        said,
        format!(
            "Signed in to {} as tester. Saved to {}.\nThe transcript key belonged to the \
             previous sign-in and was removed: run `sub login` to sync sessions again.\n",
            server.url,
            path.display()
        )
    );
    let saved = config::read_client_file(&path).unwrap();
    assert_eq!(saved.server, server.url);
    assert_eq!(saved.token.expose(), server.key);
    assert!(saved.transcript.key.is_empty());
    assert_mode_0600(&path);

    // Same server and user: the transcript key stays.
    let key = with_key(&server).await.transcript.key;
    config::update_client(&path, |c| c.transcript.key = key.clone()).unwrap();
    let (done, said) = sign_in(&path, &["", &server.key]).await;
    done.unwrap();
    assert!(!said.contains("transcript key"), "{said}");
    assert_eq!(config::read_client_file(&path).unwrap().transcript.key, key);
}

pub fn assert_mode_0600(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "{}", path.display());
}
