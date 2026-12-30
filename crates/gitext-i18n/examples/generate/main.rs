//! Writes the tables in `crates/gitext-i18n/data/` from the .xlf files of Git Extensions.
//!
//! ```sh
//! scripts/cargo.sh run -p gitext-i18n --example generate -- \
//!     <git-extensions>/src/app/GitUI/Translation
//! ```
//!
//! The same files give the same bytes. A language that the program does not know is reported;
//! add it to `src/language.rs` (with an empty `data/<code>.bin`) and run again.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use gitext_i18n::Language;
use gitext_i18n::pack::{Unit, pack};

mod xliff;

fn main() -> ExitCode {
    let Some(folder) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: generate <folder with the .xlf files>");
        return ExitCode::FAILURE;
    };
    match run(&folder, &Path::new(env!("CARGO_MANIFEST_DIR")).join("data")) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("generate: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Units of Git Extensions whose translation is wrong, as (language, English, translation): they
/// are left out, so that the text stays English. A unit that GE corrects no longer matches and
/// is taken again.
const WRONG: [(&str, &str, &str); 4] = [
    // "Automatic stash" for autosquash.
    ("de", "Autos&quash", "Automatischer &Stash"),
    // The verb, for the label of a patch file and the name of the operation.
    ("de", "Patch", "Patchen"),
    // The working directory row of the history shows a "B <-->" that belongs to the diff.
    (
        "zh-Hans",
        "Working directory",
        "B <--> \u{5de5}\u{4f5c}\u{76ee}\u{5f55}",
    ),
    (
        "zh-Hant",
        "Working directory",
        "B <--> \u{5de5}\u{4f5c}\u{76ee}\u{9304}",
    ),
];

/// `units` without those of [`WRONG`].
fn without_wrong(code: &str, mut units: Vec<Unit>) -> Vec<Unit> {
    units.retain(|unit| {
        !WRONG.iter().any(|&(language, english, translation)| {
            language == code
                && unit.source == english
                && unit.target.as_deref() == Some(translation)
        })
    });
    units
}

/// The units of `<name>.xlf` and `<name>.Plugins.xlf`.
fn read(folder: &Path, name: &str) -> Result<Vec<Unit>, String> {
    let mut units = Vec::new();
    for file in [format!("{name}.xlf"), format!("{name}.Plugins.xlf")] {
        let path = folder.join(file);
        let in_path = |error: String| format!("{}: {error}", path.display());
        let xml = std::fs::read_to_string(&path).map_err(|e| in_path(e.to_string()))?;
        units.extend(xliff::parse(&xml).map_err(in_path)?);
    }
    Ok(units)
}

fn run(folder: &Path, out: &Path) -> Result<(), String> {
    let known: Vec<Language> = Language::all()
        .filter(|&language| language != Language::ENGLISH)
        .collect();
    for entry in std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let file = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let Some(name) = file.strip_suffix(".xlf") else {
            continue;
        };
        let name = name.strip_suffix(".Plugins").unwrap_or(name);
        if name != "English" && !known.iter().any(|language| language.xlf_name() == name) {
            eprintln!("generate: {file}: unknown language, not included");
        }
    }

    let english = read(folder, "English")?;
    let languages = known
        .iter()
        .map(|language| {
            let units = read(folder, language.xlf_name())?;
            Ok((
                language.code().to_owned(),
                without_wrong(language.code(), units),
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let packed = pack(&english, &languages);

    let write = |name: &str, data: &[u8]| {
        let path = out.join(name);
        std::fs::write(&path, data).map_err(|e| format!("{}: {e}", path.display()))
    };
    write("keys.bin", &packed.keys)?;
    let mut size = packed.keys.len();
    println!("{} English texts, keys.bin {} bytes", packed.total, size);
    for (code, data, stats) in &packed.tables {
        write(&format!("{code}.bin"), data)?;
        size += data.len();
        println!(
            "{code:8} {:5} translated, {:3} context overrides, {} broken, {:6} bytes",
            stats.translated,
            stats.overrides,
            stats.broken.len(),
            data.len()
        );
        for english in &stats.broken {
            println!("         left out: {english:?}");
        }
    }
    println!("{} languages, {size} bytes in all", packed.tables.len());
    Ok(())
}
