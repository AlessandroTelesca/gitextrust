//! Which terminal "Git bash" opens.
//!
//! There is no single way on Linux to open the user's terminal, so these are asked in turn: the
//! command of the settings, `$TERMINAL`, `xdg-terminal-exec` and the terminals that are known by
//! name. A terminal starts in the repository folder; those that hand their window to a process
//! that already runs are told the folder by their own option.

use gitext_i18n::{tr, trf};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};

use crate::desktop::{Desktop, Launch};

/// What an argument of a command says the folder with.
const FOLDER: &str = "{dir}";

/// Program, name and the arguments that name the folder.
const KNOWN: [(&str, &str, &[&str]); 10] = [
    (
        "ptyxis",
        "Ptyxis",
        &["--new-window", "--working-directory={dir}"],
    ),
    ("kgx", "Console", &["--working-directory={dir}"]),
    (
        "gnome-terminal",
        "GNOME Terminal",
        &["--working-directory={dir}"],
    ),
    ("konsole", "Konsole", &["--workdir", "{dir}"]),
    (
        "xfce4-terminal",
        "Xfce Terminal",
        &["--working-directory={dir}"],
    ),
    ("kitty", "kitty", &["--directory", "{dir}"]),
    ("alacritty", "Alacritty", &["--working-directory", "{dir}"]),
    ("foot", "foot", &["--working-directory={dir}"]),
    ("wezterm", "WezTerm", &["start", "--cwd", "{dir}"]),
    // It starts where it is started.
    ("xterm", "XTerm", &[]),
];

const XDG: &str = "xdg-terminal-exec";

/// A terminal that is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Terminal {
    pub(crate) name: String,
    pub(crate) program: PathBuf,
    args: Vec<String>,
}

impl Terminal {
    /// It, in `dir`.
    pub(crate) fn launch(&self, dir: &Path) -> Launch {
        Launch {
            program: self.program.clone(),
            args: self.args.iter().map(|a| with_folder(a, dir)).collect(),
            dir: dir.to_owned(),
        }
    }
}

/// `argument` with the folder in it, byte for byte.
fn with_folder(argument: &str, dir: &Path) -> OsString {
    let parts: Vec<&[u8]> = argument.split(FOLDER).map(str::as_bytes).collect();
    OsString::from_vec(parts.join(dir.as_os_str().as_bytes()))
}

/// The words of a command line: blanks separate, quotes and `\` keep them. No shell reads it, so
/// nothing else means anything.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (Some(q), c) if c == q => quote = None,
            (None | Some('"'), '\\') => {
                let word = word.get_or_insert_default();
                word.push(chars.next().unwrap_or('\\'));
            }
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// The terminal of a command line. A bare program that is known by name gets the option that
/// names the folder; arguments that were typed are taken as they are.
fn of_command(desktop: &Desktop, line: &str) -> Option<Terminal> {
    let mut words = words(line).into_iter();
    let program = desktop.find(&words.next()?)?;
    let mut args: Vec<String> = words.collect();
    let file = program.file_name().and_then(OsStr::to_str).unwrap_or("");
    let known = KNOWN.iter().find(|k| k.0 == file);
    let name = known.map_or(file, |k| k.1).to_owned();
    if args.is_empty()
        && let Some((_, _, folder)) = known
    {
        args = folder.iter().map(|a| (*a).to_owned()).collect();
    }
    Some(Terminal {
        name,
        program,
        args,
    })
}

/// Every terminal there is, the one to open first. `setting` is the command of the settings.
pub(crate) fn all(desktop: &Desktop, setting: &str) -> Vec<Terminal> {
    let mut all: Vec<Terminal> = Vec::new();
    let mut add = |terminal: Option<Terminal>| {
        if let Some(terminal) = terminal
            && !all.iter().any(|t| t.program == terminal.program)
        {
            all.push(terminal);
        }
    };
    add(of_command(desktop, setting));
    let env = desktop.var("TERMINAL");
    add(env
        .as_deref()
        .and_then(OsStr::to_str)
        .and_then(|line| of_command(desktop, line)));
    add(desktop.find(XDG).map(|program| Terminal {
        name: trf("the default terminal ({0})", &[&XDG]),
        program,
        args: Vec::new(),
    }));
    for (program, name, args) in KNOWN {
        add(desktop.find(program).map(|program| Terminal {
            name: name.to_owned(),
            program,
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        }));
    }
    all
}

/// The terminal to open, or why there is none. A command of the settings that cannot be run is
/// not replaced by another terminal without saying so.
pub(crate) fn preferred(desktop: &Desktop, setting: &str) -> Result<Terminal, String> {
    const WHERE: &str = "Tools > Settings..., page General, \"Terminal\"";
    if !setting.trim().is_empty() {
        return of_command(desktop, setting).ok_or_else(|| {
            trf(
                "The terminal of the settings was not found:\n{0}\n\nChange it in {1}.",
                &[&setting, &tr(WHERE)],
            )
        });
    }
    all(desktop, "").into_iter().next().ok_or_else(|| {
        trf(
            "No terminal was found.\n\nSet the command that opens yours in {0}.",
            &[&tr(WHERE)],
        )
    })
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;
    use crate::desktop::Host;

    /// A desktop with these programs and this `$TERMINAL`.
    struct Fake(&'static [&'static str], Option<&'static str>);

    impl Host for Fake {
        fn find(&self, program: &str) -> Option<PathBuf> {
            let name = program.strip_prefix("/usr/bin/").unwrap_or(program);
            self.0
                .contains(&name)
                .then(|| PathBuf::from(format!("/usr/bin/{name}")))
        }

        fn var(&self, name: &str) -> Option<OsString> {
            self.1.filter(|_| name == "TERMINAL").map(OsString::from)
        }

        fn start(&self, _: &Launch, _: Box<dyn FnOnce(String) + Send>) -> io::Result<()> {
            unreachable!("nothing is started here")
        }
    }

    fn line(terminal: &Terminal, dir: &str) -> String {
        let launch = terminal.launch(Path::new(dir));
        assert_eq!(launch.dir, Path::new(dir));
        let mut words = vec![launch.program.display().to_string()];
        words.extend(launch.args.iter().map(|a| a.to_string_lossy().into_owned()));
        words.join("|")
    }

    fn opened(fake: Fake, setting: &str) -> Result<String, String> {
        preferred(&Desktop::of(fake), setting).map(|t| line(&t, "/a b/c"))
    }

    #[test]
    fn the_setting_then_the_variable_then_xdg_then_the_known_ones() {
        const ALL: &[&str] = &["foot", "xdg-terminal-exec", "konsole", "mine", "xterm"];
        let fake = || Fake(ALL, Some("konsole"));
        let names: Vec<_> = all(&Desktop::of(fake()), "mine -x")
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(
            names,
            [
                "mine",
                "Konsole",
                "the default terminal (xdg-terminal-exec)",
                "foot",
                "XTerm"
            ]
        );
        assert_eq!(opened(fake(), "mine -x"), Ok("/usr/bin/mine|-x".into()));
        assert_eq!(
            opened(fake(), ""),
            Ok("/usr/bin/konsole|--workdir|/a b/c".into())
        );
        assert_eq!(
            opened(Fake(ALL, None), ""),
            Ok("/usr/bin/xdg-terminal-exec".into())
        );
        // A variable that names nothing is passed over.
        assert_eq!(
            opened(Fake(&["xterm"], Some("gone")), ""),
            Ok("/usr/bin/xterm".into())
        );
    }

    #[test]
    fn each_known_terminal_is_told_the_folder_its_way() {
        for (program, _, args) in KNOWN {
            let programs: &'static [&'static str] = Box::leak(Box::new([program]));
            let opened = opened(Fake(programs, None), "").unwrap();
            let expected = std::iter::once(format!("/usr/bin/{program}"))
                .chain(args.iter().map(|a| a.replace(FOLDER, "/a b/c")))
                .collect::<Vec<_>>()
                .join("|");
            assert_eq!(opened, expected);
        }
    }

    #[test]
    fn a_typed_command_keeps_its_arguments() {
        let fake = || Fake(&["kitty", "my term"], None);
        assert_eq!(
            opened(fake(), "kitty"),
            Ok("/usr/bin/kitty|--directory|/a b/c".into())
        );
        assert_eq!(
            opened(
                fake(),
                r#""my term" --title 'a  b' --cwd={dir} x\ y "" $HOME;"#
            ),
            Ok("/usr/bin/my term|--title|a  b|--cwd=/a b/c|x y||$HOME;".into())
        );
    }

    #[test]
    fn what_is_missing_is_said() {
        let none = opened(Fake(&[], None), "").unwrap_err();
        assert!(none.starts_with("No terminal was found."), "{none}");
        assert!(none.contains("Settings"), "{none}");
        // The known one is not opened in place of what was asked for.
        let gone = opened(Fake(&["xterm"], None), "gone --x").unwrap_err();
        assert!(
            gone.contains("gone --x") && gone.contains("not found"),
            "{gone}"
        );
    }
}
