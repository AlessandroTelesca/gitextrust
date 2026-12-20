//! Streams the whole history of a repository (all refs) and prints count and wall time.
//!
//! ```text
//! scripts/cargo.sh run --release -p gitext-git --example log_bench -- /path/to/repo
//! ```
//!
//! With a second argument `raw`, only runs `git log` with the same format and counts bytes
//! (no parsing), to show how much of the time is git itself.

use std::io::Read;
use std::time::Instant;

use gitext_git::{LOG_FORMAT, LogOptions, LogReader, RefsSnapshot, discover};

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| ".".to_owned());
    let raw = args.next().as_deref() == Some("raw");
    let repo = discover(&path).unwrap_or_else(|e| {
        eprintln!("error: {e}");
        std::process::exit(1);
    });
    let runner = repo.runner();
    let start = Instant::now();

    if raw {
        let mut stream = runner
            .stream([
                "log",
                "-z",
                &format!("--pretty=format:{LOG_FORMAT}"),
                "--all",
                "--",
            ])
            .expect("start git");
        let mut bytes = 0usize;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = stream.read(&mut buf).expect("read");
            if n == 0 {
                break;
            }
            bytes += n;
        }
        stream.finish().expect("git failed");
        println!(
            "raw git log: {bytes} bytes in {:.3} s",
            start.elapsed().as_secs_f64()
        );
        return;
    }

    let options = LogOptions::default();
    let reader = LogReader::open(&runner, &options).expect("start log");
    let ref_count = reader.refs().len();
    let refs_time = start.elapsed();
    let mut commits = 0usize;
    let mut decorated = 0usize;
    let mut first_at = None;
    let mut reader = reader;
    for rev in reader.by_ref() {
        let rev = rev.expect("log failed");
        if first_at.is_none() {
            first_at = Some(start.elapsed());
        }
        commits += 1;
        decorated += usize::from(!rev.refs.is_empty());
    }
    let total = start.elapsed();
    // A second, separate measurement of the refs alone.
    let t = Instant::now();
    let snap = RefsSnapshot::load(&runner, &options.refs).expect("refs");
    let refs_alone = t.elapsed();
    println!(
        "{commits} commits ({decorated} decorated), {ref_count} refs ({} on reload), parse errors {}",
        snap.len(),
        reader.parse_errors()
    );
    println!(
        "refs loaded after {:.3} s (alone {:.3} s), first commit after {:.3} s, total {:.3} s",
        refs_time.as_secs_f64(),
        refs_alone.as_secs_f64(),
        first_at.map_or(0.0, |d| d.as_secs_f64()),
        total.as_secs_f64()
    );
}
