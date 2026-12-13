//! Runs the `golf` binary on real files.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn golf(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_golf"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("the golf binary runs")
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn stdout(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A scratch directory under the build's temp dir, emptied on each use.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const VALID: &str = r#"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core" frameRate="25">
  <head><canvas width="1920" height="1080"/></head>
  <body><layer begin="0s" dur="2s"><text>Hi</text></layer></body>
</golf>
"#;

/// The spec's example is valid, and the two Inter fonts it names are in
/// `examples/fonts/`, so `golf check` finds nothing to report.
#[test]
fn the_example_passes() {
    let output = golf(&repo_root(), &["check", "examples/workshop-vlog.gol"]);
    assert_eq!(output.status.code(), Some(0), "{:?}", stdout(&output));
    assert!(stdout(&output).is_empty());
    assert_eq!(stderr(&output), "1 file checked: 0 errors, 0 warnings\n");
}

/// Checked from another directory, the example's fonts are still found,
/// because they are looked up beside the document.
#[test]
fn the_example_passes_from_another_directory() {
    let example = repo_root().join("examples/workshop-vlog.gol");
    let output = golf(&scratch("elsewhere"), &["check", example.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{:?}", stdout(&output));
}

#[test]
fn a_valid_file_exits_zero() {
    let dir = scratch("valid");
    std::fs::write(dir.join("ok.gol"), VALID).unwrap();
    let output = golf(&dir, &["check", "ok.gol"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).is_empty());
    assert_eq!(stderr(&output), "1 file checked: 0 errors, 0 warnings\n");
}

#[test]
fn resources_are_found_relative_to_the_document() {
    let dir = scratch("resources");
    std::fs::create_dir_all(dir.join("show/fonts")).unwrap();
    std::fs::write(dir.join("show/fonts/a.woff2"), b"").unwrap();
    let doc = VALID.replace(
        "</head>",
        r#"<font id="a" src="fonts/a.woff2"/><font id="b" src="fonts/b.woff2"/></head>"#,
    );
    std::fs::write(dir.join("show/overlay.gol"), doc).unwrap();
    let output = golf(&dir, &["check", "show/overlay.gol"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        ["show/overlay.gol:2:79: error[resource]: the font `fonts/b.woff2` does not exist"]
    );
}

#[test]
fn warnings_do_not_fail_and_quiet_hides_them() {
    let dir = scratch("warnings");
    let doc = VALID.replace("<text>Hi</text>", r#"<image src="logo.png"/>"#);
    std::fs::write(dir.join("w.gol"), doc).unwrap();

    let output = golf(&dir, &["check", "--no-resources", "w.gol"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output).len(), 1);
    assert!(stdout(&output)[0].starts_with("w.gol:3:36: warning[alt]:"));
    assert_eq!(stderr(&output), "1 file checked: 0 errors, 1 warning\n");

    let quiet = golf(&dir, &["check", "--no-resources", "--quiet", "w.gol"]);
    assert_eq!(quiet.status.code(), Some(0));
    assert!(stdout(&quiet).is_empty());
    assert!(stderr(&quiet).is_empty());
}

#[test]
fn malformed_xml_is_an_error_with_a_position() {
    let dir = scratch("malformed");
    std::fs::write(
        dir.join("bad.gol"),
        "<golf xmlns=\"urn:x-golf:0.1\">\n  <head>\n</golf>",
    )
    .unwrap();
    let output = golf(&dir, &["check", "bad.gol"]);
    assert_eq!(output.status.code(), Some(1));
    let lines = stdout(&output);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with("bad.gol:3:"), "{lines:?}");
    assert!(
        lines[0].contains("error[xml]: not well-formed XML"),
        "{lines:?}"
    );
}

#[test]
fn unreadable_files_exit_two_and_the_rest_are_still_checked() {
    let dir = scratch("unreadable");
    std::fs::write(dir.join("ok.gol"), VALID).unwrap();
    std::fs::write(dir.join("doc.golz"), "PK").unwrap();
    let output = golf(&dir, &["check", "missing.gol", "doc.golz", "ok.gol"]);
    assert_eq!(output.status.code(), Some(2));
    let err = stderr(&output);
    assert!(err.contains("missing.gol: cannot read file"), "{err}");
    assert!(
        err.contains("doc.golz: bundles are not supported yet"),
        "{err}"
    );
    assert!(
        err.contains("3 files checked: 0 errors, 0 warnings, 2 unreadable"),
        "{err}"
    );
}

#[test]
fn check_needs_a_file() {
    let output = golf(&repo_root(), &["check"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("FILE"));
}

#[test]
fn frame_writes_a_png_of_the_requested_size() {
    let dir = scratch("frame");
    let out = dir.join("still.png");
    let output = golf(
        &repo_root(),
        &[
            "frame",
            "examples/workshop-vlog.gol",
            "-t",
            "00:00:08:00",
            "--size",
            "640x360",
            "-o",
            out.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let bytes = std::fs::read(&out).unwrap();
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    // IHDR: width then height, big-endian, at bytes 16..24.
    assert_eq!(&bytes[16..24], &[0, 0, 2, 128, 0, 0, 1, 104]);
}

#[test]
fn frame_refuses_an_invalid_document() {
    let dir = scratch("frame-invalid");
    std::fs::write(
        dir.join("bad.gol"),
        VALID.replace("dur=\"2s\"", "dur=\"soon\""),
    )
    .unwrap();
    let output = golf(&dir, &["frame", "bad.gol", "-t", "1s", "-o", "out.png"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("bad.gol"), "{}", stderr(&output));
    assert!(!dir.join("out.png").exists());
}

#[test]
fn frame_rejects_a_bad_time() {
    let output = golf(
        &repo_root(),
        &[
            "frame",
            "examples/workshop-vlog.gol",
            "-t",
            "later",
            "-o",
            "x.png",
        ],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("--time"), "{}", stderr(&output));
}

#[test]
fn frame_renders_the_showcase_over_a_colour() {
    let dir = scratch("frame-showcase");
    let out = dir.join("still.png");
    let output = golf(
        &repo_root(),
        &[
            "frame",
            "examples/showcase.gol",
            "-t",
            "1s",
            "--size",
            "480x270",
            "--background",
            "#336699",
            "-o",
            out.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stderr(&output), "");
    let bytes = std::fs::read(&out).unwrap();
    // IHDR: 480x270, 8 bits, colour type 2 (RGB).
    assert_eq!(&bytes[16..26], &[0, 0, 1, 224, 0, 0, 1, 14, 8, 2]);
}

#[test]
fn converts_to_json_and_back() {
    let dir = scratch("convert");
    std::fs::write(dir.join("a.gol"), VALID).unwrap();

    // The output's extension chooses the serialisation.
    let output = golf(&dir, &["convert", "a.gol", "-o", "a.golj"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let json = std::fs::read_to_string(dir.join("a.golj")).unwrap();
    assert!(json.starts_with("{\n  \"element\": \"golf\","), "{json}");

    // With nothing to choose it, the output is in the other serialisation.
    let output = golf(&dir, &["convert", "a.golj"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let xml = stdout(&output).join("\n");
    assert!(xml.contains("<text>Hi</text>"), "{xml}");

    // `--to` overrides both.
    let output = golf(&dir, &["convert", "a.golj", "--to", "json"]);
    assert_eq!(stdout(&output).join("\n") + "\n", json);

    // The JSON form checks like the XML one.
    let output = golf(&dir, &["check", "a.golj", "a.gol"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("2 files checked: 0 errors, 0 warnings"));
}

#[test]
fn a_json_error_names_its_line() {
    let dir = scratch("json-error");
    std::fs::write(
        dir.join("bad.golj"),
        "{\n  \"element\": \"golf\",\n  \"attrs\": { \"version\": 0.1 }\n}\n",
    )
    .unwrap();
    let output = golf(&dir, &["check", "bad.golj"]);
    assert_eq!(output.status.code(), Some(1));
    let lines = stdout(&output);
    assert!(
        lines[0].starts_with("bad.golj:3:14: error[json]"),
        "{lines:?}"
    );
    assert!(
        lines[0].contains("every attribute value is a string"),
        "{lines:?}"
    );
}

/// The live example's updates all apply, and a file of updates is checked
/// against the one document given.
#[test]
fn updates_are_checked_against_their_document() {
    let root = repo_root();
    let output = golf(
        &root,
        &[
            "check",
            "examples/live-score.gol",
            "--updates",
            "examples/live-score-updates.xml",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{:?}", stdout(&output));
    assert!(stdout(&output).is_empty());

    let dir = scratch("updates");
    std::fs::write(dir.join("a.gol"), VALID).unwrap();
    std::fs::write(
        dir.join("u.xml"),
        r#"<updates xmlns="urn:x-golf:0.1">
  <update at="1s"><s key="any">text</s></update>
  <update at="2s"><set ref="nobody" attr="x" value="1"/></update>
</updates>"#,
    )
    .unwrap();
    let output = golf(&dir, &["check", "a.gol", "--updates", "u.xml"]);
    assert_eq!(output.status.code(), Some(1));
    let lines = stdout(&output);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("u.xml:3:"), "{lines:?}");
    assert!(lines[0].contains("matches no element"), "{lines:?}");

    // A file's updates need their own times, and one document to apply to.
    std::fs::write(
        dir.join("untimed.xml"),
        r#"<update xmlns="urn:x-golf:0.1"><s key="any">text</s></update>"#,
    )
    .unwrap();
    let output = golf(&dir, &["check", "a.gol", "--updates", "untimed.xml"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("needs `at`"),
        "{}",
        stderr(&output)
    );
    let output = golf(&dir, &["check", "a.gol", "a.gol", "--updates", "u.xml"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn frame_applies_updates_up_to_its_time() {
    let root = repo_root();
    let dir = scratch("frame-updates");
    let png = |name: &str, time: &str, updates: bool| {
        let out = dir.join(name);
        let mut args = vec!["frame", "examples/live-score.gol", "-t", time, "-o"];
        args.push(out.to_str().unwrap());
        if updates {
            args.extend(["--updates", "examples/live-score-updates.xml"]);
        }
        let output = golf(&root, &args);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        std::fs::read(out).unwrap()
    };
    let template = png("template.png", "5s", false);
    let goal = png("goal.png", "5s", true);
    let after = png("after.png", "9s", true);
    assert_ne!(template, goal);
    assert_ne!(goal, after, "the lower third has gone by 9 s");
    assert!(goal.len() > after.len());
}
