//! Feeds the same bytes, keys and sizes to the Go client and to this one, and
//! compares the whole state and what each writes to the terminal.

mod go;

use std::time::{Duration, Instant};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde_json::{Value, json};

use crate::predict::Predictor;
use go::{Go, Random};

struct Pair {
    go: Go,
    rust: Predictor,
    start: Instant,
    /// Microseconds since `start`.
    at: u64,
    /// The latest steps, to explain a difference.
    steps: Vec<String>,
}

impl Pair {
    fn new(always: bool, cols: usize, rows: usize) -> Option<Self> {
        let mut pair = Self {
            go: go::start()?,
            rust: Predictor::new(always, cols, rows),
            start: Instant::now(),
            at: 0,
            steps: Vec::new(),
        };
        pair.begin(always, cols, rows);
        Some(pair)
    }

    fn begin(&mut self, always: bool, cols: usize, rows: usize) {
        self.rust = Predictor::new(always, cols, rows);
        self.steps.clear();
        let mode = if always { "always" } else { "adaptive" };
        self.check(
            json!({"op": "new", "mode": mode, "cols": cols, "rows": rows}),
            b"",
            &[],
        );
    }

    fn now(&self) -> Instant {
        self.start + Duration::from_micros(self.at)
    }

    fn server(&mut self, data: &[u8]) {
        let wrote = self.rust.server(data, self.now());
        self.check(json!({"op": "server"}), data, &wrote);
    }

    fn key(&mut self, data: &[u8]) {
        let wrote = self.rust.key(data, self.now());
        self.check(json!({"op": "key"}), data, &wrote);
    }

    fn tick(&mut self) {
        let wrote = self.rust.tick(self.now());
        self.check(json!({"op": "tick"}), b"", &wrote);
    }

    fn status(&mut self) {
        let wrote = self.rust.lose_track();
        self.check(json!({"op": "status"}), b"", &wrote);
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        self.rust.resize(cols, rows);
        self.check(
            json!({"op": "resize", "cols": cols, "rows": rows}),
            b"",
            &[],
        );
    }

    fn check(&mut self, mut request: Value, data: &[u8], wrote: &[u8]) {
        self.steps
            .push(format!("{request} {:?}", String::from_utf8_lossy(data)));
        request["data"] = BASE64_STANDARD.encode(data).into();
        request["at"] = self.at.into();
        let go = self.go.ask(&request);
        let go_wrote = BASE64_STANDARD
            .decode(go["wrote"].as_str().unwrap())
            .unwrap();
        let state = self.rust.dump();
        let same = go["state"].as_str() == Some(&state) && go_wrote == wrote;
        assert!(
            same,
            "after {}\n\nGo: {}\nwrote {:?}\n\nRust: {state}\nwrote {:?}",
            self.steps[self.steps.len().saturating_sub(12)..].join("\n"),
            go["state"].as_str().unwrap(),
            String::from_utf8_lossy(&go_wrote),
            String::from_utf8_lossy(wrote),
        );
    }

    /// Sends `data` in pieces that end anywhere, with keys in between.
    fn server_in_pieces(&mut self, mut data: &[u8], max: usize, random: &mut Random) {
        while !data.is_empty() {
            let (piece, rest) = data.split_at((1 + random.below(max)).min(data.len()));
            self.server(piece);
            data = rest;
            self.at += random.below(60_000) as u64;
            if random.below(6) == 0 {
                self.key(random.pick(KEYS).as_bytes());
            }
            if random.below(20) == 0 {
                self.tick();
            }
        }
    }
}

const KEYS: &[&str] = &[
    "a",
    "b",
    "hello",
    "中",
    "é",
    "e\u{301}",
    "😀",
    " ",
    "\x7f",
    "\x7f\x7f",
    "\x08",
    "\r",
    "\x03",
    "\x1b[A",
    "\t",
    "\u{85}",
    "\u{fffd}",
    "ab\x7f",
    "\x1b[200~x\x1b[201~",
];

const TEXT: &[&str] = &[
    "a",
    "Z",
    " ",
    "word ",
    "0123456789",
    "中",
    "文字",
    "한",
    "ｗ",
    "ﾊ",
    "é",
    "\u{301}",
    "\u{36f}",
    "\u{483}",
    "😀",
    "👨\u{200d}👩",
    "\u{fe0f}",
    "⌚",
    "★",
    "─",
    "│",
    "\u{ad}",
    "\u{a0}",
    "\u{85}",
    "\u{fffd}",
    "\u{e000}",
    "\u{10ffff}",
    "𠀀",
    "\u{2028}",
    "ก",
    "\u{5d0}",
    "⚡",
];
const CONTROLS: &[&str] = &[
    "\r", "\n", "\r\n", "\x08", "\t", "\x0b", "\x0c", "\x0e", "\x0f", "\x07", "\0", "\x7f", "\x18",
    "\x1a", "\x1b",
];
const ESCAPES: &[&str] = &[
    "7", "8", "D", "E", "M", "H", "c", "N", "O", "=", ">", "\\", "(B", "(0", ")0", ")B", "(U",
    "*0", "#8", "#3", "%G", " F", "$x", "Z", "1", "((B", "(\x1b(B",
];
const STRINGS: &[&str] = &[
    "\x1b]0;title 中\x07",
    "\x1b]8;;http://x\x1b\\",
    "\x1bPq#0~~\x1b\\",
    "\x1bP+q544e\x1b\\",
    "\x1bP1;2q~\x1b\\",
    "\x1b_Gf=32;AAAA\x1b\\",
    "\x1b_other\x07more\x1b\\",
    "\x1b^pm\x1b\\",
    "\x1bXsos\x1b[1;1H",
    "\x1b]2;cut\x18",
    "\x1bP\x1b[2J",
];
const FINALS: &[&str] = &[
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "P", "S", "T", "X", "Z", "@",
    "`", "a", "b", "c", "d", "e", "f", "g", "h", "i", "l", "m", "n", "p", "q", "r", "s", "t", "u",
    "x", "y", "~", "^",
];
const ARGUMENTS: &[&str] = &[
    "",
    "",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "7",
    "12",
    "20",
    "99",
    "99999999999999999999",
    "65537",
    ";",
    "1;1",
    "2;5",
    "3;3",
    "5;2",
    "2;4",
    "4:3",
    "4:0",
    "1:2",
    ";3",
    "2;",
    "<",
    "1;2;3;4;5",
];
const SGR: &[&str] = &[
    "",
    "0",
    "1",
    "2",
    "3",
    "4",
    "4:3",
    "4:0",
    "5",
    "6",
    "7",
    "8",
    "9",
    "21",
    "22",
    "23",
    "24",
    "25",
    "27",
    "28",
    "29",
    "31",
    "37",
    "39",
    "42",
    "49",
    "53",
    "55",
    "59",
    "90",
    "107",
    "38;5;174",
    "48;2;1;2;3",
    "38:2::1:2:3",
    "58;5;3",
    "58:5:9",
    "38",
    "38;5",
    "48;2;1",
    "38;7;1",
    "73",
];
const PRIVATE_MODES: &[&str] = &[
    "1", "3", "6", "7", "25", "47", "1047", "1049", "69", "1000", "2004", "2026", "1049;25", "6;7",
];

/// One piece of output: mostly what programs really send.
fn piece(random: &mut Random) -> String {
    match random.below(20) {
        0..=5 => random.text(TEXT, 8),
        6 => random.text(CONTROLS, 3),
        7 | 8 => format!("\x1b[{};{}H", random.below(12), random.below(40)),
        9 => format!("\x1b{}", random.pick(ESCAPES)),
        10 => random.pick(STRINGS).to_string(),
        11 | 12 => format!("\x1b[{};{}m", random.pick(SGR), random.pick(SGR)),
        13 => {
            let on = random.pick(&["h", "l", "h", "l", "J", "K", "n", "y"]);
            format!("\x1b[?{}{on}", random.pick(PRIVATE_MODES))
        }
        14 => format!("\x1b[{};{}r", random.below(8), random.below(12)),
        15 => format!(
            "\x1b[{}{}{}",
            random.pick(ARGUMENTS),
            random.pick(&["!", "$", " ", "!!", "\n", "\x1b", "中"]),
            random.pick(FINALS)
        ),
        16 => format!(
            "\x1b[{}{}",
            random.pick(&[">1", "<", "=2", "?2", "?"]),
            random.pick(FINALS)
        ),
        _ => format!("\x1b[{}{}", random.pick(ARGUMENTS), random.pick(FINALS)),
    }
}

fn rounds(default: usize) -> usize {
    std::env::var("SUB2AGENT_COMPARE_ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(default)
}

#[test]
fn generated_output_gives_the_same_state_as_go() {
    let Some(mut pair) = Pair::new(true, 20, 6) else {
        return;
    };
    for seed in 1..=rounds(60) as u64 {
        let mut random = Random(seed);
        let (cols, rows) = (1 + random.below(40), 1 + random.below(10));
        pair.begin(random.below(2) == 0, cols, rows);
        for _ in 0..150 {
            let mut data = (0..=random.below(6))
                .map(|_| piece(&mut random))
                .collect::<String>()
                .into_bytes();
            if random.below(10) == 0 {
                // Broken UTF-8, or a sequence cut short.
                let at = random.below(data.len());
                data[at] = (random.below(256)) as u8;
            }
            pair.server_in_pieces(&data, 40, &mut random);
            match random.below(40) {
                0 => pair.resize(1 + random.below(40), 1 + random.below(10)),
                1 => pair.status(),
                _ => {}
            }
        }
    }
}

#[test]
fn random_bytes_give_the_same_state_as_go() {
    let Some(mut pair) = Pair::new(true, 12, 4) else {
        return;
    };
    for seed in 1..=rounds(60) as u64 {
        let mut random = Random(seed << 20);
        pair.begin(true, 1 + random.below(20), 1 + random.below(6));
        for _ in 0..60 {
            let data: Vec<u8> = (0..60)
                .map(|_| match random.below(8) {
                    0 => 0x1b,
                    1 => b'[',
                    2 => b'0' + random.below(16) as u8,
                    _ => random.below(256) as u8,
                })
                .collect();
            pair.server_in_pieces(&data, 60, &mut random);
        }
    }
}

/// Like a line editor with a delay: predictions come true, and are shown.
#[test]
fn typing_with_a_delayed_echo_gives_the_same_state_as_go() {
    let Some(mut pair) = Pair::new(true, 30, 5) else {
        return;
    };
    let mut shown = 0;
    for seed in 1..=rounds(40) as u64 {
        let mut random = Random(seed << 10);
        pair.begin(random.below(2) == 0, 30, 5);
        pair.server(b"\x1b[2J\x1b[2;3H\x1b[33;44m");
        let delay = random.below(200_000) as u64;
        let mut echoes = std::collections::VecDeque::new();
        let mut text: Vec<char> = Vec::new();
        for _ in 0..80 {
            let key = random.pick(&["a", "b", "中", "é", "\x7f", "xy", "\r", "😀", "ｗ"]);
            pair.key(key.as_bytes());
            shown += usize::from(!pair.rust.shown.is_empty());
            for c in key.chars() {
                match c {
                    '\x7f' => drop(text.pop()),
                    '\r' => text.clear(),
                    // Now and then the program shows something else.
                    _ if random.below(15) == 0 => text.push('?'),
                    _ => text.push(c),
                }
            }
            let line: String = text.iter().collect();
            echoes.push_back((pair.at + delay, format!("\x1b[2;3H{line}\x1b[K")));
            pair.at += random.below(90_000) as u64;
            while let Some((_, echo)) = echoes.pop_front_if(|(due, _)| *due <= pair.at) {
                pair.server(echo.as_bytes());
            }
        }
        pair.at += 6_000_000;
        pair.tick();
    }
    assert!(shown > 100, "predictions were shown only {shown} times");
}

#[test]
fn recorded_programs_give_the_same_state_as_go() {
    let Some(mut pair) = Pair::new(true, 80, 24) else {
        return;
    };
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/streams");
    let mut seen = 0;
    for file in std::fs::read_dir(dir).unwrap() {
        let path = file.unwrap().path();
        let recording = std::fs::read_to_string(&path).unwrap();
        for (seed, max) in [(1, 4000), (2, 100), (3, 1500)] {
            let mut random = Random(seed);
            pair.begin(true, 80, 24);
            for line in recording.lines() {
                let step: Value = serde_json::from_str(line).unwrap();
                if let Some(out) = step["out"].as_str() {
                    pair.server_in_pieces(out.as_bytes(), max, &mut random);
                } else {
                    let size = |i: usize| usize::try_from(step["resize"][i].as_u64().unwrap());
                    pair.resize(size(0).unwrap(), size(1).unwrap());
                }
            }
        }
        seen += 1;
    }
    assert_eq!(seen, 6);
}
