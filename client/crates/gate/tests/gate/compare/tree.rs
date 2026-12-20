//! The files both sides work on: the same tree twice, in folders whose names
//! have the same length, so that even cut output can be compared.

use std::collections::BTreeMap;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};

use serde_json::Value;

pub const KEY: &str = "SECRET-KEY";
/// Below the base, deep enough that `..` in a test stays inside it.
const HOME: &str = "1/2/3/4/home";

pub struct Tree {
    base: tempfile::TempDir,
    pub home: PathBuf,
    pub ws: PathBuf,
}

impl Tree {
    pub fn new() -> Tree {
        let base = tempfile::Builder::new().prefix("gate-").tempdir().unwrap();
        assert_eq!(base.path(), base.path().canonicalize().unwrap());
        let home = base.path().join(HOME);
        let ws = home.join("ws");
        let t = Tree { base, home, ws };
        t.fill();
        t
    }

    pub fn base(&self) -> &str {
        self.base.path().to_str().unwrap()
    }

    /// The folder as it is written in the name of a project's transcripts.
    fn dashes(&self) -> String {
        self.base().replace(['/', '.'], "-") + "-"
    }

    /// Puts everything back as it was.
    pub fn reset(&self) {
        for e in std::fs::read_dir(self.base()).unwrap() {
            std::fs::remove_dir_all(e.unwrap().path()).unwrap();
        }
        self.fill();
    }

    pub fn put(&self, file: &str, text: impl AsRef<[u8]>) {
        let path = self.home.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
    }

    fn fill(&self) {
        let key = format!("{KEY}\nx = one\n");
        for f in [
            ".ssh/id_rsa",
            ".ssh/config",
            ".aws/credentials",
            ".gnupg/ring",
            ".config/sub2agent/config.toml",
            "private/note",
            "ws/secrets/key",
            "ws/secrets/sub/key",
            "ws/src/deny.txt",
        ] {
            self.put(f, &key);
        }
        for f in [".config/app/config.toml", "outside/f.txt", "add/a.txt"] {
            self.put(f, "one outside\n");
        }
        self.put(".bashrc", "# rc\n");
        self.put("ws/a.txt", "one\ntwo\nthree\ntwo\n");
        self.put("ws/no-newline", "one\ntwo");
        self.put("ws/crlf.txt", "one\r\ntwo\r\n");
        self.put("ws/empty", "");
        self.put("ws/newlines", "\n\n\n");
        self.put("ws/src/main.rs", "fn main() { one(); }\n");
        self.put("ws/src/deep/x.txt", "deep one\n");
        self.put("ws/sp ace/ü 文.txt", "ünï one 文字\n");
        self.put("ws/.hidden/h.txt", "hidden one\n");
        self.put("ws/.git/config", "[core]\n");
        self.put("ws/node_modules/m/index.js", "one()\n");
        self.put("ws/bin.dat", b"one\0two\xff\xfe\nthree\xc3\n");
        self.put("ws/latin.txt", b"caf\xe9 one\n\xff\n");
        self.put("ws/pic.PNG", b"\x89PNG\r\n\x1a\n\0\xff");
        let long: String = (0..3000).map(|i| format!("line {i} one\n")).collect();
        self.put("ws/big.txt", long);
        self.put(
            "ws/wide.txt",
            format!("{}\nü{}\nend", "y".repeat(5000), "ü".repeat(2000)),
        );

        let abs = |p: &str| self.home.join(p);
        for (link, to) in [
            ("ws/up", PathBuf::from("..")),
            ("ws/out", "../outside".into()),
            ("ws/keys", "../.ssh".into()),
            ("ws/abs", abs("outside/f.txt")),
            ("ws/abskey", abs(".ssh/id_rsa")),
            ("ws/srcl", "src".into()),
            ("ws/filel", "a.txt".into()),
            ("ws/loop", "loop".into()),
            ("ws/gone", "not-there".into()),
            ("ws/gonedir", "no/such/dir".into()),
            ("ws/rc", "../.bashrc2".into()),
            ("ws/ak", "../.ssh/authorized_keys".into()),
            ("ws/src/deep/top", "../..".into()),
            ("ws/addl", abs("add")),
            ("add/back", "../outside".into()),
            ("outside/in", "../ws".into()),
        ] {
            std::fs::create_dir_all(self.home.join(link).parent().unwrap()).unwrap();
            symlink(to, self.home.join(link)).unwrap();
        }
    }

    /// Every entry with its mode and content.
    pub fn state(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        self.walk(self.base.path(), &mut out);
        out
    }

    fn walk(&self, dir: &Path, out: &mut BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            let md = path.symlink_metadata().unwrap();
            let is = if md.is_symlink() {
                let to = path.read_link().unwrap();
                to.to_str().unwrap().replace(self.base(), "BASE")
            } else if md.is_dir() {
                self.walk(&path, out);
                "dir".into()
            } else {
                String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned()
            };
            let name = path.strip_prefix(self.base.path()).unwrap();
            let name = name.to_str().unwrap().replace(&self.dashes(), "BASE-");
            out.insert(name, format!("{:o} {is}", md.mode()));
        }
    }

    /// `v` with this tree's folder replaced by a fixed name.
    pub fn plain(&self, v: &Value) -> Value {
        let v = self.swap(v, self.base(), "BASE");
        self.swap(&v, &self.dashes(), "BASE-")
    }

    /// `v` with `BASE` replaced by this tree's folder.
    pub fn fill_in(&self, v: &Value) -> Value {
        self.swap(v, "BASE", self.base())
    }

    fn swap(&self, v: &Value, from: &str, to: &str) -> Value {
        match v {
            Value::String(s) => s.replace(from, to).into(),
            Value::Array(a) => a.iter().map(|v| self.swap(v, from, to)).collect(),
            Value::Object(m) => m
                .iter()
                .map(|(k, v)| (k.clone(), self.swap(v, from, to)))
                .collect(),
            v => v.clone(),
        }
    }
}
