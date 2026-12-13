//! `golf`: the command-line tool for GOLF documents.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, Command};
use golf_core::{Diagnostic, Format, ResourceKind, Severity};

mod render;

fn cli() -> Command {
    Command::new("golf")
        .about("Tools for GOLF, the Graphics Overlaid Layer Format")
        .version(env!("CARGO_PKG_VERSION"))
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("check")
                .about("Validate GOLF documents and report profile violations")
                .long_about(
                    "Validate GOLF documents against the 0.1 draft.\n\n\
                     Reports malformed structure, invalid time values, unresolved references, \
                     features outside the declared profile, and fonts or images that are \
                     missing from disk.\n\n\
                     Exits with 0 when every file is valid, 1 when any file has an error, \
                     and 2 when a file cannot be read.",
                )
                .arg(
                    Arg::new("files")
                        .value_name("FILE")
                        .help("The .gol, .golx or .golj documents to check")
                        .required(true)
                        .num_args(1..)
                        .value_parser(clap::value_parser!(PathBuf)),
                )
                .arg(
                    render::updates_arg()
                        .help("A file of live updates to check against the one document given"),
                )
                .arg(
                    Arg::new("no-resources")
                        .long("no-resources")
                        .help("Do not check that fonts and images exist on disk")
                        .action(ArgAction::SetTrue),
                )
                .arg(
                    Arg::new("quiet")
                        .short('q')
                        .long("quiet")
                        .help("Print errors only: no warnings and no summary")
                        .action(ArgAction::SetTrue),
                ),
        )
        .subcommand(
            Command::new("convert")
                .about("Convert a document between its XML and JSON serialisations")
                .long_about(
                    "Convert a GOLF document between its two serialisations: XML (.gol, .golx) \
                     and JSON (.golj).\n\n\
                     Both carry the same document, so converting one way and back loses \
                     nothing a reader uses. Comments and layout are not part of a document \
                     and are not carried.\n\n\
                     The output's serialisation is the one --to names, or else the one the \
                     output file's extension names, or else the one the input is not in.",
                )
                .arg(
                    Arg::new("file")
                        .value_name("FILE")
                        .help("The document to convert, in either serialisation")
                        .required(true)
                        .value_parser(clap::value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("output")
                        .short('o')
                        .long("output")
                        .value_name("FILE")
                        .help("Where to write the result; standard output when not given")
                        .value_parser(clap::value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("to")
                        .long("to")
                        .value_name("FORMAT")
                        .help("The serialisation to write")
                        .value_parser(["xml", "json"]),
                ),
        )
        .subcommand(render::frame_command())
        .subcommand(render::render_command())
}

fn main() -> ExitCode {
    let matches = cli().get_matches();
    match matches.subcommand() {
        Some(("check", args)) => {
            let files: Vec<&PathBuf> = args.get_many("files").unwrap_or_default().collect();
            check(
                &files,
                args.get_one::<PathBuf>("updates"),
                !args.get_flag("no-resources"),
                args.get_flag("quiet"),
            )
        }
        Some(("convert", args)) => report(convert(args)),
        Some(("frame", args)) => report(render::frame(args)),
        Some(("render", args)) => report(render::render(args)),
        _ => unreachable!("clap requires a subcommand"),
    }
}

/// Turns a command's result into an exit code, printing any failure.
fn report(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("golf: {message}");
            ExitCode::from(2)
        }
    }
}

/// `golf convert`: writes a document in the other serialisation, or the one
/// asked for.
fn convert(args: &clap::ArgMatches) -> Result<(), String> {
    let path: &PathBuf = args.get_one("file").expect("clap requires the file");
    let output: Option<&PathBuf> = args.get_one("output");
    let source = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: cannot read file: {e}", path.display()))?;
    let named = match args.get_one::<String>("to").map(String::as_str) {
        Some("xml") => Some(Format::Xml),
        Some("json") => Some(Format::Json),
        _ => output
            .and_then(|o| o.extension())
            .and_then(|e| e.to_str())
            .and_then(Format::from_extension),
    };
    let to = named.unwrap_or(match Format::detect(&source) {
        Format::Xml => Format::Json,
        Format::Json => Format::Xml,
    });
    let converted =
        golf_core::convert(&source, to).map_err(|d| format!("{}:{d}", path.display()))?;
    match output {
        Some(output) => std::fs::write(output, converted)
            .map_err(|e| format!("{}: cannot write file: {e}", output.display())),
        None => {
            print!("{converted}");
            Ok(())
        }
    }
}

/// What checking one file produced.
enum Outcome {
    Checked(Vec<Diagnostic>),
    /// The file could not be read, or is a form this tool does not handle yet.
    Unreadable(String),
}

fn check(files: &[&PathBuf], updates: Option<&PathBuf>, resources: bool, quiet: bool) -> ExitCode {
    if updates.is_some() && files.len() != 1 {
        eprintln!(
            "golf: --updates checks updates against one document; {} were given",
            files.len()
        );
        return ExitCode::from(2);
    }
    let (mut errors, mut warnings, mut unreadable) = (0usize, 0usize, 0usize);
    if let (Some(updates), [document]) = (updates, files) {
        match check_updates(document, updates) {
            Err(why) => {
                unreadable += 1;
                eprintln!("{why}");
            }
            Ok(findings) => {
                for finding in &findings {
                    errors += 1;
                    println!("{}:{finding}", updates.display());
                }
            }
        }
    }
    for path in files {
        match check_file(path, resources) {
            Outcome::Unreadable(why) => {
                unreadable += 1;
                eprintln!("{}: {why}", path.display());
            }
            Outcome::Checked(findings) => {
                for finding in &findings {
                    match finding.severity {
                        Severity::Error => errors += 1,
                        Severity::Warning => warnings += 1,
                    }
                    if !quiet || finding.is_error() {
                        println!("{}:{finding}", path.display());
                    }
                }
            }
        }
    }
    if !quiet {
        let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
        let mut summary = format!(
            "{} checked: {}, {}",
            plural(files.len(), "file"),
            plural(errors, "error"),
            plural(warnings, "warning")
        );
        if unreadable > 0 {
            summary.push_str(&format!(", {unreadable} unreadable"));
        }
        eprintln!("{summary}");
    }
    if unreadable > 0 {
        ExitCode::from(2)
    } else if errors > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// Applies a file's updates to a document in turn, and returns why each one
/// that a player would refuse is refused.
fn check_updates(document: &Path, updates: &Path) -> Result<Vec<Diagnostic>, String> {
    let updates = render::load_updates(updates)?;
    let source = std::fs::read_to_string(document)
        .map_err(|e| format!("{}: cannot read file: {e}", document.display()))?;
    // A document that does not parse is reported when it is checked itself.
    let Ok(doc) = golf_core::parse(&source) else {
        return Ok(Vec::new());
    };
    let mut live = golf_core::Live::new(doc);
    Ok(updates
        .into_iter()
        .filter_map(|u| live.push(u, golf_core::Rational::ZERO).err())
        .collect())
}

fn check_file(path: &Path, resources: bool) -> Outcome {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if extension.as_deref() == Some("golz") {
        return Outcome::Unreadable(
            "bundles are not supported yet; unzip it and check the document inside".to_string(),
        );
    }
    let source = match std::fs::read_to_string(path) {
        Ok(source) => source,
        Err(e) => return Outcome::Unreadable(format!("cannot read file: {e}")),
    };
    let doc = match golf_core::parse(&source) {
        Ok(doc) => doc,
        Err(fatal) => return Outcome::Checked(vec![fatal]),
    };
    let mut findings = golf_core::check(&doc);
    if resources {
        let base = path.parent().unwrap_or(Path::new(""));
        for resource in doc.resources() {
            // Paths that are not relative are already reported by the core.
            if resource.src.contains("://")
                || resource.src.starts_with("data:")
                || Path::new(&resource.src).is_absolute()
            {
                continue;
            }
            if !base.join(&resource.src).is_file() {
                let kind = match resource.kind {
                    ResourceKind::Font => "font",
                    ResourceKind::Image => "image",
                };
                findings.push(Diagnostic::error(
                    "resource",
                    resource.pos,
                    format!("the {kind} `{}` does not exist", resource.src),
                ));
            }
        }
        findings.sort_by_key(|d| d.pos);
    }
    Outcome::Checked(findings)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_command_definition_is_consistent() {
        super::cli().debug_assert();
    }
}
