//! Files that are not plain files, and calls that make no sense.

use std::time::{Duration, Instant};

use serde_json::json;
use sub_gate::*;

use crate::support::*;

/// Reading a pipe blocked for ever, and reading /dev/zero used up the
/// memory.
#[test]
fn devices_and_pipes_are_not_read() {
    let home = Home::new(&[]);
    let pipe = home.ws.join("pipe");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    let rt = home.runtime(Shell::Deny);
    let start = Instant::now();
    for p in [pipe.to_str().unwrap(), "/dev/zero", "/dev/tty"] {
        let why = read(&rt, p).unwrap_err();
        assert!(why.contains("not a regular file"), "{why}");
        run(&rt, "Grep", json!({"pattern": "x", "path": p})).unwrap_err();
        write(&rt, p, "x").unwrap_err();
    }
    assert!(start.elapsed() < Duration::from_secs(2));
}

/// The server closes a connection that sends a frame over 32 MiB.
#[test]
fn too_large_image_is_refused() {
    let home = Home::new(&[]);
    let rt = home.runtime(Shell::Deny);
    for (name, size, ok) in [
        ("fits.png", MAX_IMAGE_BYTES, true),
        ("big.png", MAX_IMAGE_BYTES + 1, false),
    ] {
        std::fs::File::create(home.ws.join(name))
            .unwrap()
            .set_len(size)
            .unwrap();
        let r = rt.execute(
            &call("Read", json!({"file_path": name})),
            &Cancel::default(),
        );
        assert_eq!(!r.is_error, ok, "{name}");
    }
}

/// A missing or mistyped content became an empty one and emptied the file.
#[test]
fn mistyped_arguments_do_not_become_empty_ones() {
    let home = Home::new(&[("proj/a", "keep")]);
    let rt = home.runtime(Shell::Deny);
    for (tool, args) in [
        ("Write", json!({"file_path": "a"})),
        ("Write", json!({"file_path": "a", "content": 5})),
        ("Write", json!({"file_path": "a", "content": null})),
        ("Edit", json!({"file_path": "a", "old_string": "keep"})),
        (
            "Edit",
            json!({"file_path": "a", "old_string": "keep", "new_string": ["x"]}),
        ),
        ("Write", json!(["a"])),
        ("Read", json!({"file_path": ["a"]})),
        ("Read", json!("a")),
        ("Glob", json!({"pattern": "*", "path": 1})),
    ] {
        run(&rt, tool, args).unwrap_err();
    }
    assert_eq!(std::fs::read(home.ws.join("a")).unwrap(), b"keep");
}

/// An empty name stands for the workspace, which the patch then deleted.
#[test]
fn patch_without_a_file_name_does_not_touch_the_workspace() {
    let home = Home::new(&[]);
    let rt = home.runtime(Shell::Deny);
    for name in ["", " ", ".", "./", "~/proj"] {
        let patch =
            format!("*** Begin Patch\n*** Add File: x\n+x\n*** Delete File: {name}\n*** End Patch");
        run(&rt, "apply_patch", json!({"input": patch})).unwrap_err();
        let _ = std::fs::remove_file(home.ws.join("x"));
        assert!(home.ws.exists(), "{name:?} deleted the workspace");
    }
}

#[test]
fn settings_that_cannot_be_read_are_errors() {
    for s in ["", "Allow", "ask", "yes"] {
        s.parse::<Shell>().unwrap_err();
    }
    let dir = std::path::Path::new("relative");
    assert!(Runtime::new(dir, Some(dir), "claude", "", policy(Shell::Deny)).is_err());
}

/// Writing below a link that leads nowhere made the folders it names.
#[test]
fn folders_named_only_by_a_dangling_link_are_not_made() {
    let home = Home::new(&[]);
    home.link("proj/dir", "no/such");
    home.link("proj/file", "made");
    let rt = home.runtime(Shell::Deny);
    write(&rt, "dir/x", "1").unwrap_err();
    write(&rt, "dir", "1").unwrap_err();
    assert!(!home.ws.join("no").exists());
    write(&rt, "file", "1").unwrap();
    assert_eq!(std::fs::read(home.ws.join("made")).unwrap(), b"1");
}

/// The Go gate gives up after 40 missing folders.
#[test]
fn a_write_does_not_make_folders_without_end() {
    let home = Home::new(&[]);
    let rt = home.runtime(Shell::Deny);
    write(&rt, "d/".repeat(41) + "x", "1").unwrap_err();
    assert!(!home.ws.join("d").exists());
    write(&rt, "d/".repeat(39) + "x", "1").unwrap();
}
