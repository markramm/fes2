//! `fes2-conformance`: grade a program from the command line, as Pyrite's `conformance/run.py`
//! does.

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use fes2_conformance::{
    run, CommandAdapter, Error, KnownGaps, Level, Options, Report, Suite, Verdict,
};

/// Grade a knowledge-base tool against the shared KB format conformance suite.
///
/// Exit status: 0 when no case fails, 1 when one does, 2 when the run cannot be done, 130 when it
/// was interrupted.
#[derive(Parser)]
#[command(name = "fes2-conformance", version)]
struct Args {
    /// The suite: a folder with `fixtures/`, `expected/`, `meta/` and `meta-lists.json`
    #[arg(long, value_name = "DIR")]
    suite: PathBuf,
    /// The adapter executable, with any arguments (split like a shell command line)
    #[arg(long)]
    adapter: String,
    /// L0 (read) or L0+ (read and pin)
    #[arg(long)]
    level: String,
    /// Run only this fixture (repeatable)
    #[arg(long, value_name = "NAME")]
    fixture: Vec<String>,
    /// The adapter's known-gaps file (default: `known-gaps/<adapter file name>.txt` in the suite,
    /// if it exists)
    #[arg(long, value_name = "FILE")]
    known_gaps: Option<PathBuf>,
    /// Report every failing case as FAIL
    #[arg(long)]
    no_known_gaps: bool,
    /// Seconds each adapter call may take
    #[arg(long, value_name = "SECONDS", default_value_t = 120)]
    timeout: u64,
    /// Print the report as one JSON object
    #[arg(long)]
    json: bool,
    /// Print passing cases too
    #[arg(long, short)]
    verbose: bool,
}

/// What a shell reports for a program that Ctrl-C ended.
const INTERRUPTED: u8 = 130;

fn main() -> ExitCode {
    let args = Args::parse();
    let stop = Arc::new(AtomicBool::new(false));
    let handler = Arc::clone(&stop);
    let handled = ctrlc::set_handler(move || {
        if handler.swap(true, Ordering::SeqCst) {
            // Asked twice: do not wait for the clean-up.
            std::process::exit(INTERRUPTED.into());
        }
    });
    if let Err(why) = handled {
        eprintln!("cannot handle Ctrl-C: {why}");
        return ExitCode::from(2);
    }
    let result = grade(&args, &stop);
    if stop.load(Ordering::SeqCst) {
        eprintln!("interrupted");
        return ExitCode::from(INTERRUPTED);
    }
    match result {
        Ok(report) => {
            // A reader that has seen enough, such as `head`, does not change the verdict.
            let _ = print(&args, &report);
            ExitCode::from(u8::from(!report.is_success()))
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::from(2)
        }
    }
}

fn level(name: &str) -> Result<Level, String> {
    let level = Level::ALL.into_iter().find(|level| level.as_str() == name);
    level.ok_or_else(|| match name {
        "L1" | "L2" | "L3" => format!("level {name} is not in this suite yet"),
        _ => format!("unknown level {name:?}; this runner grades L0 and L0+"),
    })
}

fn grade(args: &Args, stop: &Arc<AtomicBool>) -> Result<Report, String> {
    let text = |e: Error| e.to_string();
    let level = level(&args.level)?;
    let adapter = CommandAdapter::from_command_line(&args.adapter)
        .map_err(text)?
        .with_timeout(Duration::from_secs(args.timeout))
        .stopped_by(Arc::clone(stop));
    let suite = Suite::load(&args.suite).map_err(text)?;
    let known_gaps = if args.no_known_gaps {
        KnownGaps::none()
    } else {
        let file = args.known_gaps.clone();
        let file = file.unwrap_or_else(|| suite.known_gaps_file(&adapter.name()));
        KnownGaps::read(&file).map_err(text)?
    };
    let options = Options {
        level,
        fixtures: args.fixture.clone(),
        known_gaps,
    };
    run(&suite, &adapter, &options).map_err(text)
}

fn print(args: &Args, report: &Report) -> io::Result<()> {
    let mut out = io::stdout().lock();
    if args.json {
        return writeln!(out, "{}", report.to_json());
    }
    for case in report.cases() {
        if case.verdict == Verdict::Pass && !args.verbose {
            continue;
        }
        let note = case.reason.iter().map(|why| format!("  -- {why}"));
        let note: String = note.collect();
        writeln!(out, "{:4} {}{note}", case.verdict.as_str(), case.name)?;
    }
    writeln!(
        out,
        "{}: {} passed, {} known gaps, {} failed ({} fixtures; adapter {})",
        report.level(),
        report.count(Verdict::Pass),
        report.count(Verdict::Gap),
        report.count(Verdict::Fail),
        report.fixtures().len(),
        args.adapter
    )
}
