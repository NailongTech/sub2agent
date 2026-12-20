use sub_wire::config::{ClientConfig, valid_keepalive};
use sub_wire::proto::*;

use crate::go::{self, Random, Request};

#[test]
fn identifiers_get_the_same_verdict() {
    let Some(mut go) = go::start() else {
        return;
    };
    type Check = fn(&str) -> bool;
    let checks: [(&str, Check); 5] = [
        ("session_id", |s| valid_session_id(s).is_ok()),
        ("model", |s| valid_model(s).is_ok()),
        ("agent", |s| valid_agent_name(s).is_ok()),
        ("subpath", |s| valid_subpath(s).is_ok()),
        ("client_path", |s| valid_client_path(s).is_ok()),
    ];
    let pieces = [
        "a", "B", "7", ".", "..", "-", "_", "/", "\\", ":", "@", "+", "[", "]", " ", "\0", "\n",
        "\x7f", "\u{85}", "é", "x.jsonl", ".json", ".jsonl", "C:", "~",
    ];
    let mut inputs = vec![String::new()];
    for n in [31, 32, 33, 127, 128, 129, 199, 200, 201, 4095, 4096, 4097] {
        inputs.push("a".repeat(n));
        inputs.push(format!("/{}", "a".repeat(n)));
    }
    for n in [119, 120, 121, 122, 123] {
        // Around the limits for one element and for the whole subpath.
        inputs.push(format!("{}.jsonl", "a".repeat(n)));
        inputs.push(format!(
            "{0}/{0}/{0}/{1}.jsonl",
            "a".repeat(128),
            "a".repeat(n)
        ));
    }
    let mut random = Random(3);
    inputs.extend((0..4000).map(|_| random.text(&pieces, 6)));
    let mut accepted = [0; 5];
    for input in &inputs {
        for (i, (kind, check)) in checks.iter().enumerate() {
            let ok = go.run("validate", kind, input.as_bytes()).is_ok();
            assert_eq!(check(input), ok, "{kind} {input:?}");
            accepted[i] += usize::from(ok);
        }
    }
    assert!(accepted.iter().all(|n| *n > 20), "{accepted:?}");
}

#[test]
fn durations_read_the_same() {
    let Some(mut go) = go::start() else {
        return;
    };
    let pieces = [
        "1",
        "20",
        "0",
        "999",
        ".",
        ".5",
        "1.75",
        "s",
        "ms",
        "us",
        "\u{b5}s",
        "\u{3bc}s",
        "ns",
        "m",
        "h",
        "-",
        "+",
        " ",
        "d",
        "33333333333333333333",
        "9223372036854775807",
        "9223372036854775808",
        "2562047",
        "0.1234567891234",
    ];
    let mut random = Random(4);
    let mut accepted = 0;
    let fixed = [
        "",
        "0",
        "+",
        "-",
        "1m30s",
        "9223372036854775807ns",
        "9223372036854775808ns",
        "2562047h47m16.854775807s",
    ];
    let inputs = fixed
        .map(String::from)
        .into_iter()
        .chain((0..6000).map(|_| random.text(&pieces, 5)));
    for input in inputs {
        let go_valid = go.run("validate", "keepalive", input.as_bytes()).is_ok();
        assert_eq!(valid_keepalive(&input).is_ok(), go_valid, "{input:?}");
        let request = Request {
            op: "keepalive",
            data: sub_wire::Base64::encode(&input),
            ..Request::default()
        };
        let config = ClientConfig {
            keepalive: input.clone(),
            ..ClientConfig::default()
        };
        assert_eq!(
            config.keepalive_interval().as_nanos(),
            u128::try_from(go.ask(&request).unwrap().int).unwrap(),
            "{input:?}"
        );
        accepted += usize::from(go_valid);
    }
    assert!(accepted > 100, "{accepted}");
}
