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

/// The spec's example declares `vector` but uses a filter, and its fonts are
/// not in the repository, so `golf check` reports three errors.
#[test]
fn the_example_reports_its_profile_violation_and_missing_fonts() {
    let output = golf(&repo_root(), &["check", "examples/workshop-vlog.gol"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        [
            "examples/workshop-vlog.gol:9:5: error[resource]: the font `fonts/Inter-Regular.woff2` does not exist",
            "examples/workshop-vlog.gol:10:5: error[resource]: the font `fonts/Inter-Bold.woff2` does not exist",
            "examples/workshop-vlog.gol:11:5: error[profile]: the `filter` attribute needs profile `full`, but the document declares `vector`",
        ]
    );
    assert_eq!(stderr(&output), "1 file checked: 3 errors, 0 warnings\n");
}

#[test]
fn no_resources_skips_the_font_files() {
    let output = golf(
        &repo_root(),
        &["check", "--no-resources", "examples/workshop-vlog.gol"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output).len(), 1);
    assert!(stdout(&output)[0].contains("error[profile]"));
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
    std::fs::write(dir.join("doc.golj"), "{}").unwrap();
    let output = golf(&dir, &["check", "missing.gol", "doc.golj", "ok.gol"]);
    assert_eq!(output.status.code(), Some(2));
    let err = stderr(&output);
    assert!(err.contains("missing.gol: cannot read file"), "{err}");
    assert!(
        err.contains("doc.golj: the JSON serialisation is not defined yet"),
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
