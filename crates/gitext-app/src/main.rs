use std::path::PathBuf;
use std::process::ExitCode;

use gitext_app::appearance::SchemeReader;
use gitext_app::config::ConfigDir;
use gitext_app::desktop::Desktop;
use gitext_app::{AppOptions, bench};

const USAGE: &str = "Usage: gitextrust [PATH]\n\nOpens the git repository that contains PATH (default: the current directory, if it is\ninside a repository; otherwise the start page is shown).\n\nOptions:\n  -h, --help            Show this help\n  -V, --version         Show the version\n  --bench-load <PATH>   Load the history of a repository without a window and print timings";

fn main() -> ExitCode {
    // git or ssh asking for a password or passphrase through this binary: no window.
    if gitext_git::askpass::is_helper_invocation() {
        return gitext_git::askpass::run_helper();
    }

    let mut args = std::env::args_os().skip(1);
    let mut path: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            Some("-V" | "--version") => {
                println!("gitextrust {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some("--bench-load") => {
                let Some(repo) = args.next() else {
                    eprintln!("--bench-load needs a repository path\n\n{USAGE}");
                    return ExitCode::from(2);
                };
                return run_bench(&PathBuf::from(repo));
            }
            Some(s) if s.starts_with('-') && s != "-" => {
                eprintln!("unknown option {s}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            _ => {
                if path.is_some() {
                    eprintln!("only one path is accepted\n\n{USAGE}");
                    return ExitCode::from(2);
                }
                path = Some(PathBuf::from(arg));
            }
        }
    }
    let quiet = path.is_none();
    let initial_path = path.or_else(|| std::env::current_dir().ok());
    let options = AppOptions {
        config_dir: ConfigDir::from_env(),
        initial_path,
        quiet_initial: quiet,
        scheme_reader: SchemeReader::portal(),
        git_env: Vec::new(),
        desktop: Desktop::system(),
    };
    match gitext_app::run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("gitextrust: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_bench(path: &std::path::Path) -> ExitCode {
    match bench::bench_load(path) {
        Ok(r) => {
            println!("commits:                 {}", r.commits);
            println!("first batch after:       {:?}", r.first_batch);
            println!(
                "log read + graph add:    {:?} (of which pump on UI thread: {:?})",
                r.log_and_add, r.pump
            );
            println!(
                "row layout (all rows):   {:?} in {} frames, slowest frame {:?}",
                r.layout, r.layout_frames, r.layout_max_frame
            );
            println!("paint data for all rows: {:?}", r.paint_all);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("bench-load failed: {e}");
            ExitCode::FAILURE
        }
    }
}
