# Developer notes

## Toolchain

- Rust 1.100.1, pinned in `rust-toolchain.toml` (rustfmt and clippy included). rustup lives in
  `~/.cargo/bin`.
- C code (build scripts, `-sys` crates) is compiled and linked with **zig 0.17.1**
  (`~/.local/opt/zig/zig`). `~/.cargo/config.toml` points the host linker and `CC`/`CXX`/`AR` at the
  wrappers `~/.local/opt/zig/bin/{zigcc,zigc++,zigar}`, which run `zig cc -target
  x86_64-linux-gnu.2.28`. So even debug builds link against a glibc 2.28 floor.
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
| `scripts/cargo.sh <args>` | Sets up the zig environment and runs cargo in a memory-capped scope. |
| `scripts/check.sh` | A check for colours outside `theme.rs` (see Colours below), `fmt --check`, `clippy -D warnings`, a check that the clipboard backends are linked, `test`, for the whole workspace. Run before every commit. |
| `scripts/release.sh` | Portable release build (`cargo zigbuild`, glibc 2.28), then checks the binary with `elf_needed.py`. |
| `scripts/elf_needed.py BIN` | Lists `DT_NEEDED` and the highest `GLIBC_` version; fails if a non-glibc library is needed or the version exceeds 2.28. Run with `python3 -I`. |
| `scripts/third-party-licenses.py` | Regenerates `THIRD-PARTY-LICENSES.md` and the crate list in `NOTICE.md`. Run with `python3 -I` after every dependency change (`Cargo.toml` or `Cargo.lock`) and commit the result. |
| `scripts/new-worktree.sh <name>` | New worktree and branch (see below). |
| `scripts/remove-worktree.sh <name>` | Removes the worktree and deletes the branch, refusing if unmerged. |
| `scripts/install-user.sh [BINARY]` | Installs or updates binary, launcher entry and icons for the current user (see below). |

## Install on a desktop

`scripts/install-user.sh [BINARY]` needs no root and can be run again to update. `BINARY` defaults
to the output of `scripts/release.sh`. It writes:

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
it. Cargo's build lock serialises concurrent builds from parallel workers, which is intended: run
only one heavy build at a time. Disk is tight, so do not create extra target directories. If that
directory is ever removed (`cargo clean` does this), create it again with `mkdir`, or every worktree
starts its own `target/`.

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

## UI tests

Decision: UI tests run headlessly through `egui_kittest` and AccessKit, with no rendering (the
container has no display or GPU; the wgpu/snapshot features of `egui_kittest` are not used).
Look-and-feel is checked by the user on real desktops.
Visual checks on a real desktop: see CLAUDE.md → Visual testing.

UI tests live in `crates/gitext-app/tests/app.rs`. They build a real git fixture repository
(`make_fixture`), start `GitExtApp::with_options(...)` inside an `egui_kittest` harness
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

Each integration-test file is its own binary, and the debug test binaries are ~270 MB each, so add
new UI tests to `tests/app.rs` instead of creating new test files.

## Crate layout

Four independent crates under `crates/`; adding code to one should not require editing another.
Shared dependency versions are in `[workspace.dependencies]` in the root `Cargo.toml`.

- `gitext-git`: git CLI runner, caches, parsers, operations. No UI dependencies.
- `gitext-graph`: revision graph lane layout. No UI dependencies.
- `gitext-ui`: theme, fonts, icons, reusable egui widgets.
- `gitext-app`: the `gitextrust` binary (`src/main.rs`) and the testable `GitExtApp` (`src/lib.rs`).
  Depends on the three libraries and on `eframe`.
