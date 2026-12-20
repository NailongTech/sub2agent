use pretty_assertions::assert_eq;
use sub_wire::proto::*;
use sub_wire::syncpolicy::*;
use sub_wire::{Base64, json};

use crate::go::{self, Random, Request};

#[test]
fn lists_and_limits_are_the_same() {
    let Some(mut go) = go::start() else {
        return;
    };
    let answer = go
        .ask(&Request {
            op: "lists",
            ..Request::default()
        })
        .unwrap();
    let mut ours: Vec<String> = Vec::new();
    ours.extend(INSTRUCTION_NAMES.iter().map(|s| (*s).to_owned()));
    ours.extend(extra_file_dirs().map(String::from));
    ours.extend(SKILL_ROOTS.iter().map(|s| (*s).to_owned()));
    for agent in ["claude", "codex", "gemini"] {
        let mut keys: Vec<_> = safe_setting_keys(agent)
            .map(|k| format!("{agent}.{k}"))
            .collect();
        keys.sort();
        ours.extend(keys);
    }
    let limits = [
        MAX_FILE_BYTES,
        MAX_INSTRUCTIONS,
        MAX_EXTRA_FILES,
        MAX_SKILLS,
        MAX_SKILL_FILES_LISTED,
        MAX_GIT_STATUS_BYTES,
        usize::try_from(VERSION).unwrap(),
        MAX_SUBPATH_ELEMS,
        MAX_CLIENT_PATH_LEN,
        USAGE_MAX_DAYS as usize,
        USAGE_DEFAULT_DAYS as usize,
    ];
    ours.extend(limits.map(|n| n.to_string()));
    ours.extend(
        [
            ME_PATH,
            USAGE_PATH,
            QUOTA_PATH,
            QUOTA_REFRESH_PATH,
            TRANSCRIPTS_PLAN_PATH,
            TRANSCRIPTS_APPEND_PATH,
        ]
        .map(String::from),
    );
    assert_eq!(ours, answer.list);
}

const PIECES: &[&str] = &[
    "@",
    "!",
    "`",
    "{",
    "}",
    "(",
    "[",
    "<",
    "\"",
    "'",
    " ",
    "\n",
    "\r\n",
    "\r",
    "\t",
    "\u{b}",
    "\u{85}",
    "\u{a0}",
    "\u{3000}",
    "\u{feff}",
    "\u{fffd}",
    "\u{200b}",
    "\u{1f600}",
    "a",
    "~/x",
    "../",
    "---",
    "---\n",
    "---\r\n",
    "--- \n",
    "name: x\n",
    "hooks:\n",
    "  - b\n",
    "\"tools\" : y\n",
    "'hooks': z\r\n",
    "#c\n",
    "-x\n",
    "name",
    ":",
    "desc ription: q\n",
    "description:\r\n",
    "\n\n",
];

#[test]
fn text_is_defused_the_same() {
    let Some(mut go) = go::start() else {
        return;
    };
    let mut random = Random(5);
    for i in 0..8000 {
        let mut text = random.text(PIECES, 14);
        if i % 2 == 0 {
            // Half of them start a frontmatter block that also ends.
            let newline = random.pick(&["\n", "\r\n"]);
            text = format!(
                "---{newline}{text}{newline}---{newline}{}",
                random.text(PIECES, 4)
            );
        }
        for (kind, ours) in [
            ("imports", neutralize_imports(&text)),
            ("instructions", sanitize_instructions(&text)),
            ("a.md", sanitize_prompt_file("a.md", &text)),
            ("a.toml", sanitize_prompt_file("a.toml", &text)),
        ] {
            assert_eq!(
                go.text("sanitize", kind, &text).unwrap(),
                ours,
                "{kind} {text:?}"
            );
        }
    }
}

#[test]
fn paths_get_the_same_verdict() {
    let Some(mut go) = go::start() else {
        return;
    };
    let starts = [
        ".claude/commands/",
        ".claude/skills/",
        ".gemini/commands/",
        ".codex/prompts",
        ".agents/skills/",
        ".claude/",
        "",
        "/",
        "./",
    ];
    let pieces = [
        "a", "b.md", ".md", ".toml", "/", "..", ".", "\\", "\0", "\n", "\u{85}", "\u{e9}", " ",
        "x/y/",
    ];
    let mut random = Random(6);
    let mut accepted = [0; 2];
    let long = (480..515).map(|n| format!(".claude/commands/{}.md", "a".repeat(n)));
    let random = (0..6000).map(|_| format!("{}{}", random.pick(&starts), random.text(&pieces, 9)));
    for path in long.chain(random) {
        for (i, (kind, ours)) in [
            ("file", extra_file_allowed(&path)),
            ("skill", skill_dir_allowed(&path)),
        ]
        .into_iter()
        .enumerate()
        {
            let ok = go.run("path", kind, path.as_bytes()).is_ok();
            assert_eq!(ours, ok, "{kind} {path:?}");
            accepted[i] += usize::from(ok);
        }
    }
    assert!(accepted.iter().all(|n| *n > 30), "{accepted:?}");
}

#[test]
fn bundles_come_out_the_same() {
    let Some(mut go) = go::start() else {
        return;
    };
    let mut random = Random(7);
    let names = [
        "CLAUDE.md",
        "AGENTS.md",
        "GEMINI.md",
        "../x",
        ".claude/CLAUDE.md",
        ".claude/commands/a.md",
        ".claude/commands/b.md",
        ".claude/agents/a.md",
        ".gemini/commands/a.toml",
        ".claude/settings.json",
        ".claude/skills/a",
        ".claude/skills/b",
        ".codex/skills/c/d",
    ];
    let keys = [
        "model",
        "effortLevel",
        "alwaysThinkingEnabled",
        "outputStyle",
        "language",
        "hooks",
        "model_reasoning_effort",
        "model_verbosity",
        "web_search",
        "project_doc_max_bytes",
        "project_doc_fallback_filenames",
    ];
    let values = [
        r#""claude-x[1m]""#,
        r#""--x""#,
        r#""high""#,
        r#""ultra""#,
        r#""live""#,
        r#""a b""#,
        r#""a\nb""#,
        r#""日本語""#,
        "\"\"",
        "true",
        "null",
        "0",
        "-0",
        "-1",
        "1.5",
        "65536",
        "524288",
        "524289",
        "1e300",
        "-1e300",
        "[]",
        r#"["a.md"]"#,
        r#"["a/b"]"#,
        "[1]",
        "{}",
        r#"["1","2","3","4","5","6","7","8","9"]"#,
    ];
    for round in 0..600 {
        let mut bundle = SyncBundlePayload::default();
        let file = |random: &mut Random| SyncFile {
            rel_path: random.pick(&names).into(),
            content: random.text(PIECES, 6),
        };
        for _ in 0..random.below(14) {
            bundle.instructions.push(file(&mut random));
            bundle.extra_files.push(file(&mut random));
            bundle.skills.push(SyncSkill {
                dir: random.pick(&names).into(),
                skill_md: random.text(PIECES, 6),
                files: vec![random.pick(&names).into(), "SKILL.md".into()],
            });
        }
        for _ in 0..random.below(8) {
            bundle.safe_settings.insert(
                random.pick(&keys).into(),
                serde_json::from_str(random.pick(&values)).unwrap(),
            );
        }
        bundle.git_status = random.text(PIECES, 9);
        match round {
            // Past every limit, with a character cut in half at the last.
            0 => {
                let many = |n: usize| (0..n).map(move |i| format!("f{i}"));
                bundle.extra_files = many(300)
                    .map(|f| SyncFile {
                        rel_path: format!(".claude/rules/{f}.md"),
                        content: f,
                    })
                    .collect();
                bundle.skills = many(70)
                    .map(|f| SyncSkill {
                        dir: format!(".claude/skills/{f}"),
                        skill_md: f,
                        files: many(40).collect(),
                    })
                    .collect();
                bundle.git_status = format!("{}\u{1f600}x", "a".repeat(MAX_GIT_STATUS_BYTES - 2));
            }
            1 => {
                for n in [MAX_FILE_BYTES, MAX_FILE_BYTES + 1] {
                    let content = "a".repeat(n);
                    bundle.instructions.insert(
                        0,
                        SyncFile {
                            rel_path: "CLAUDE.md".into(),
                            content: content.clone(),
                        },
                    );
                    bundle.extra_files.insert(
                        0,
                        SyncFile {
                            rel_path: ".claude/rules/big.md".into(),
                            content: content.clone(),
                        },
                    );
                    bundle.skills.insert(
                        0,
                        SyncSkill {
                            dir: ".claude/skills/big".into(),
                            skill_md: content,
                            files: vec![],
                        },
                    );
                }
            }
            _ => {}
        }
        // What Rust sends is what Go reads, and a bundle already sanitized
        // passes through the server unchanged.
        for agent in ["claude", "codex", "pi"] {
            let sent = json::to_string(&bundle).unwrap();
            let want = go
                .ask(&Request {
                    op: "bundle",
                    kind: agent,
                    data: Base64::encode(&sent),
                    ..Request::default()
                })
                .unwrap();
            let (ours, dropped) = sanitize_bundle(agent, &bundle);
            assert_eq!(
                i64::try_from(dropped.len()).unwrap(),
                want.int,
                "{dropped:?}"
            );
            let ours = json::to_string(&ours).unwrap();
            assert_eq!(String::from_utf8(want.bytes()).unwrap(), ours);
        }
    }
}
