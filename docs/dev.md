# Developer notes

## Toolchain

- Rust 1.100.1, pinned in `rust-toolchain.toml` (rustfmt and clippy included). rustup lives in
  `~/.cargo/bin`.
- C code (build scripts, `-sys` crates) is compiled and linked with **zig 0.17.1**
  (`~/.local/opt/zig/zig`). `~/.cargo/config.toml` points the host linker and `CC`/`CXX`/`AR` at the
  wrappers `~/.local/opt/zig/bin/{zigcc,zigc++,zigar}`, which run `zig cc -target
  x86_64-linux-gnu.2.28`. So even debug builds link against a glibc 2.28 floor. It also sets
  `incremental = false` and line-tables-only debug info, to keep the shared target directory small.
- `cargo-zigbuild` 0.25.1 builds the release binary. With target == host it sets
  `target-applies-to-host=false`, and build scripts then call a literal `cc`, so
  `~/.local/opt/zig/bin` (which has `cc` and `c++` symlinks) must be on `PATH`. `scripts/cargo.sh`
  does this.
- The container has no `readelf`/`objdump`/`strings`; use `scripts/elf_needed.py`.
- No system headers or pkg-config: do not enable egui/eframe features that pull gtk,
  fontconfig-sys or pkg-config. The workspace uses eframe with
  `default-features = false, features = ["glow", "wayland", "x11", "default_fonts", "clipboard"]`.
  `clipboard` is required: without it copied text never leaves the app, and no UI test notices.

## Scripts

Always use these, never call `cargo` directly.

| Script | What it does |
| --- | --- |
| `scripts/cargo.sh <args>` | Sets up the zig environment and runs cargo in a memory-capped scope; keeps worktrees that share a target directory apart (see below). `locked CMD...` runs a command holding the build lock. |
| `scripts/check.sh` | A check for colours outside `theme.rs` (see Colours below), `fmt --check`, `clippy -D warnings`, a check that the clipboard backends are linked, `test`, for the whole workspace. Run before every commit. |
| `scripts/release.sh` | Portable release build (`cargo zigbuild`, glibc 2.28), then checks the binary with `elf_needed.py`. It prints the binary's path: with a shared target directory that is a copy in this tree, `target/dist/gitextrust`. |
| `scripts/test-shared-target.sh` | Regression test for `cargo.sh` with a shared target directory, on a tiny scratch workspace. Run it after changing `cargo.sh`. |
| `scripts/elf_needed.py BIN` | Lists `DT_NEEDED` and the highest `GLIBC_` version; fails if a non-glibc library is needed or the version exceeds 2.28. Run with `python3 -I`. |
| `scripts/third-party-licenses.py` | Regenerates `THIRD-PARTY-LICENSES.md` and the crate list in `NOTICE.md`. Run with `python3 -I` after every dependency change (`Cargo.toml` or `Cargo.lock`) and commit the result. |
| `scripts/new-worktree.sh <name>` | New worktree and branch (see below). |
| `scripts/remove-worktree.sh <name>` | Removes the worktree and deletes the branch, refusing if unmerged. |
| `scripts/install-user.sh [BINARY]` | Installs or updates binary, launcher entry and icons for the current user (see below). |

## Install on a desktop

`scripts/install-user.sh [BINARY]` needs no root and can be run again to update. `BINARY` defaults
to the output of this tree's last `scripts/release.sh`. It writes:

- `~/.local/bin/gitextrust`
- `~/.local/share/applications/io.github.alessandrotelesca.gitextrust.desktop`, with `Exec`
  rewritten to the absolute binary path
- `~/.local/share/icons/hicolor/{48x48,128x128,256x256,scalable}/apps/io.github.alessandrotelesca.gitextrust.*`

`scripts/install-user.sh --uninstall` removes those files; settings in `~/.config/gitextrust` stay.

To install on another machine, copy the binary plus `scripts/install-user.sh` and `packaging/`
(keeping that layout) into a temporary directory there and run
`scripts/install-user.sh ./gitextrust`.

The id `io.github.alessandrotelesca.gitextrust` is the desktop file's basename, its
`StartupWMClass` and `Icon`, and `APP_ID` in `crates/gitext-app/src/lib.rs`; keep them equal.

### Memory cap (mandatory)

Uncapped builds froze this container twice. `scripts/cargo.sh` runs cargo as
`systemd-run --user --scope -p MemoryMax=6G -p MemorySwapMax=1G -- cargo ...` and adds `-j4` to
build/test/check/clippy/zigbuild/bench/run/doc. If a capped build is OOM-killed, report it and do
not retry uncapped.

### Target directory

The scripts respect `CARGO_TARGET_DIR`. If it is unset and a directory named `gitextrust-target`
exists next to the main checkout, `scripts/cargo.sh` uses that; otherwise cargo's own default
applies (normally `target/` in the repository). `scripts/cargo.sh target-dir` prints the result.

In the development container `/home/claude/work/gitextrust-target` exists, so all worktrees share
it and dependencies are compiled once. Disk is tight, so do not create extra target directories. If
that directory is ever removed (`cargo clean` does this), create it again with `mkdir`, or every
worktree starts its own `target/`.

Sharing needs care. Cargo names the artifacts of the workspace crates the same in every worktree (the
hash covers the package's path relative to the workspace root only) and calls them fresh when no
source is newer than them. A check could so pass or fail on another tree's code, and a `cargo test`
could run a test binary that another tree wrote meanwhile. `scripts/cargo.sh` prevents both:

- It holds `.cargo-sh.lock` in the target directory while cargo runs, tests and `run` included, so
  builds from parallel workers take turns. `fmt`, `tree`, `metadata` and `target-dir` do not wait.
  `check.sh` and `release.sh` hold it from start to end. Holding an outer `flock` on another file
  (`.heavy.lock`) around these scripts is fine; do not take such a lock inside `cargo.sh locked`.
- `.cargo-sh.owner` in the target directory names the tree that built last. When that was another
  one, or something built without recording itself, it touches `crates/` first, and the workspace
  crates (not the dependencies) are compiled again. Nothing has to be touched by hand.

This holds for builds made through `cargo.sh`. What lies in the shared directory after a script has
returned can be another tree's: run programs with `cargo.sh run`, and take the release binary from
the path `release.sh` prints.

## Worktree flow

```sh
scripts/new-worktree.sh <name>      # /home/claude/work/gitextrust-wt/<name>, branch <name> from main
cd /home/claude/work/gitextrust-wt/<name>
# work, then
scripts/check.sh
git commit ...
scripts/remove-worktree.sh <name>   # after the branch is merged into main
```

Worktrees are sparse-checked-out **without `reference/`** (the C# tree), using a per-worktree
sparse setting (`extensions.worktreeConfig`), so the main checkout still has it. Read the C# source
in `/home/claude/work/gitextensions` instead.

## Colours and themes

The app has a light and a dark theme (View menu), switched at runtime. Every new window and dialog
must work in both:

- Colour values are written only in `crates/gitext-ui/src/theme.rs`. Draw with a field of
  `gitext_ui::palette()` or with egui's visuals (plain widgets need nothing). A new colour is a new
  `Palette` field with a value in `LIGHT` and in `DARK`, and its source in the comment.
- Text on a new background goes into `text_pairs` in the tests of `theme.rs`, which asks for a
  contrast of 4.5:1 (3:1 for disabled text).
- Do not keep colours, or galleys and layout jobs that carry them, beyond the frame. Keep what they
  stand for (as the blame view keeps the age of a line).
- Icons come from `icons::image`/`icons::texture` each frame, with `theme::icon_tint(enabled)`. A
  new monochrome or dark icon is listed in `Icon::adapts_to_dark`.

`scripts/check.sh` fails on `Color32::...` constants and constructors and on `rgb(..)` elsewhere
(`TRANSPARENT` and `PLACEHOLDER` are allowed). A line that really needs one says why in a
`// theme-exempt: <reason>` comment.

## Translations

`gitext-i18n` holds Git Extensions' translations (D18): they are looked up by the English text,
texts only gitextrust has stay English, and English is the default.

```rust
use gitext_i18n::{Language, set_language, tr, tr_in, trf};

set_language(Language::from_code("de").unwrap_or_default()); // any time; unpacks once
ui.button(tr("Cancel"));                       // &'static str in, &'static str out
ui.label(tr_in("FormPush", "Push"));           // the wording of one window
ui.label(trf("{0} {1:day|days} ago", &[&n, &n]));
```

- Write the English text as Git Extensions has it, without mnemonics. Case, punctuation and
  spaces must match; a trailing `...`/`…` or `:` may differ. A context is the `original` of a
  `<file>` in the .xlf files (the C# class). Without one, the most common translation is used.
- Placeholders are .NET's (`{0}`), not Rust's, and `trf` fills them; a translated text can not
  be a `format!` template.
- A language is process-wide. A test that calls `set_language` needs its own test binary; use
  `Language::tr` and friends instead, which change nothing.
- `Language::all()`, `code()`, `name()` (in the language itself), `english_name()`,
  `completeness()` and `is_right_to_left()` are for the settings page.

### In the program

- Every text the user reads goes through `tr`, `tr_in` or `trf` when it is drawn. A composed text
  is a `trf` template, in Git Extensions' wording where it has one, and a count takes .NET's plural
  forms (`{0} {1:commit|commits}`). A noun such as "Commit" needs `tr_in`, as the verb is commoner.
- Never translated: what git prints, commands, ref names, paths, stored values, config keys, the
  command log, and texts sent to a server or written into a commit. A name that is shown and also
  stored (`ServerKind::name()`) is translated only where it is shown.
- No widget id comes from a translated text (`id_salt`, `Id::unique`, `from_id_salt`): a switch
  would lose open lists, scroll positions and column widths.
- The choice is `gitext-app/src/language.rs` (`language.txt`); `language::apply` sets it and draws
  every window again. The right-to-left languages and `vi-VN` are left out. A text that a window
  keeps in its state (a notice, an error, a question) stays in the language it was made in.
- Fonts: `gitext-ui/src/fonts.rs` gives egui the fonts of the system (`egui_system_font_provider`,
  which loads libfontconfig at run time) for the characters the bundled ones lack. They are listed
  when first needed, or when the settings open (`fonts::list_ahead`); a language that needs them (`ja`, `ko`, `zh-Hans`, `zh-Hant`, `th`, `ta`)
  lists them at once, on a thread, with its code as the locale, so that Chinese and Japanese get
  their own glyph shapes.
- A dialog that the window does not hold scrolls, and longer texts must fit: buttons and columns
  take their size from their text.

### Tests

- `gitext-app/tests/literals.rs` reads the sources of gitext-app and gitext-ui and fails on a
  literal given straight to a widget or helper that shows it. A new helper that shows one of its
  arguments goes into its `METHODS` or `FUNCTIONS` table. A literal that is not to be translated
  (a product name, a word of git's) has a comment `untranslated` on its line or the line above.
  It does not see a text that reaches the screen through a variable.
- `gitext-app/tests/translations.rs` is a test binary of its own, as the language is the whole
  process's; its tests take turns. One opens every menu dialog and settings page in English and in
  German, at 923x640 and 480x320, and fails where German has more texts shortened or drawn over
  each other, or a dialog that reaches further out of the window; at 923x640 also more texts cut
  off.

### The tables

The tables in `crates/gitext-i18n/data/` (about 1 MB, deflated) are generated from the .xlf files
of Git Extensions and committed; nothing reads the .xlf files at build time. After they change:

```sh
scripts/cargo.sh run -p gitext-i18n --example generate -- <gitextensions>/src/app/GitUI/Translation
scripts/cargo.sh test -p gitext-i18n
```

The same files give the same bytes. A new language is a new entry in `src/language.rs` and an
empty `data/<code>.bin` before running it.

Which texts of the program have a translation, nearly have one or have none (the string literals
of `gitext-app` and `gitext-ui`, so an estimate):

```sh
scripts/cargo.sh run -p gitext-i18n --example coverage -- --language de --out coverage.txt
```

## UI tests

Decision: UI tests run headlessly through `egui_kittest` and AccessKit, with no rendering (the
container has no display or GPU; the wgpu/snapshot features of `egui_kittest` are not used).
Look-and-feel is checked by the user on real desktops.
Visual checks on a real desktop: see CLAUDE.md → Visual testing.

UI tests are one test binary, `crates/gitext-app/tests/app.rs`, with one module per area in
`tests/app/<area>.rs`; the fixtures and helpers that areas share are in `tests/app/support.rs`. They
build a real git fixture repository (`make_fixture`), start `GitExtApp::with_options(...)` inside an `egui_kittest` harness
(`Harness::builder().build_eframe(...)`), step frames until the background load finishes
(`wait_until`), and query the accessibility tree with role-aware lookups: grid rows are
`Role::ListItem` nodes labelled with the commit subject, ref labels are `Role::Label` nodes.

```rust
fn open_fixture(name: &str) -> (Harness<'static, GitExtApp>, PathBuf) {
    let dir = make_fixture(name);
    let app = GitExtApp::with_options(options(None, Some(&dir)));
    let mut h = harness(app);
    wait_until(&mut h, "the history to load", loaded);
    (h, dir)
}

// in a test:
row(&h, subject);       // h.get_by_role_and_label(Role::ListItem, subject)
ref_label(&h, "main");  // h.get_by_role_and_label(Role::Label, "main")
```

Query traits come from `egui_kittest::kittest::Queryable`.

The tests never see the developer's home. Before `main`, `tests/app/support.rs` points `HOME` and the
XDG directories of the test process at an empty temporary folder (with a `.gitconfig` that only names
an author) and makes it the current directory, so the application, git and every other child get
those. A dialog that proposes a folder therefore proposes one of the tests'.

Each integration-test file is its own binary, and the debug test binaries are ~270 MB each, so a
new UI test goes into the module of its area in `tests/app/` (a new area: a new file there, declared
in `tests/app.rs`), never into a new file in `tests/`. `scripts/cargo.sh test -p gitext-app --test
app <area>::` runs one area.

## Crate layout

Five independent crates under `crates/`; adding code to one should not require editing another.
Shared dependency versions are in `[workspace.dependencies]` in the root `Cargo.toml`.

- `gitext-git`: git CLI runner, caches, parsers, operations. No UI dependencies.
- `gitext-graph`: revision graph lane layout. No UI dependencies.
- `gitext-i18n`: Git Extensions' translations (see Translations below). No UI dependencies.
- `gitext-ui`: theme, fonts, icons, reusable egui widgets.
- `gitext-app`: the `gitextrust` binary (`src/main.rs`) and the testable `GitExtApp` (`src/lib.rs`).
  Depends on the four libraries and on `eframe`.

A new menu entry goes into `crates/gitext-app/src/ui_chrome/menus/<menu>.rs`, a toolbar button into
`ui_chrome/toolbar/`; the module docs of `ui_chrome/mod.rs` list the other files of the chrome.

Another program (file manager, terminal, browser, ...) is started only through
`gitext_app::desktop::Desktop`, never with `std::process::Command`: the UI tests run with a desktop
that has no programs, or with one of their own that writes down what it was asked to start. A test
of "Create new repository" sets a clone destination in a temporary folder first.

A web API is asked only through `gitext_app::http::Client` (GET, POST and PATCH with JSON), from a
thread of its own, and only when the user asks for something that needs it. A UI test points it at a
server of its own on this computer (`set_update_api` in `update.rs`, `set_github_api` for GitHub,
`set_build_server_api` for the public build services); no test contacts a real one.

Build server integration is `gitext-app/src/build_server/`: one adapter per server in `adapters/`
(blocking, turning answers into `BuildInfo`), `watcher.rs` (the polling thread), `settings.rs` (per
repository, in the program's configuration folder), `login.rs` (git's credential helpers),
`page.rs` (the settings page). `GitExtApp::set_build_server_second` shortens the watcher's pauses in
tests.
