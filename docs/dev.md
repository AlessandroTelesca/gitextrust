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
  `default-features = false, features = ["glow", "wayland", "x11", "default_fonts"]`.

## Scripts

Always use these, never call `cargo` directly.

| Script | What it does |
| --- | --- |
| `scripts/cargo.sh <args>` | Sets up the zig environment and runs cargo in a memory-capped scope. |
| `scripts/check.sh` | `fmt --check`, `clippy -D warnings`, `test`, for the whole workspace. Run before every commit. |
| `scripts/release.sh` | Portable release build (`cargo zigbuild`, glibc 2.28), then checks the binary with `elf_needed.py`. |
| `scripts/elf_needed.py BIN` | Lists `DT_NEEDED` and the highest `GLIBC_` version; fails if a non-glibc library is needed or the version exceeds 2.28. Run with `python3 -I`. |
| `scripts/new-worktree.sh <name>` | New worktree and branch (see below). |
| `scripts/remove-worktree.sh <name>` | Removes the worktree and deletes the branch, refusing if unmerged. |

### Memory cap (mandatory)

Uncapped builds froze this container twice. `scripts/cargo.sh` runs cargo as
`systemd-run --user --scope -p MemoryMax=6G -p MemorySwapMax=1G -- cargo ...` and adds `-j4` to
build/test/check/clippy/zigbuild/bench/run/doc. If a capped build is OOM-killed, report it and do
not retry uncapped.

All worktrees share one target directory, `/home/claude/work/gitextrust-target`
(`CARGO_TARGET_DIR`). Cargo's build lock serialises concurrent builds from parallel workers, which
is intended: run only one heavy build at a time. Disk is tight, so do not create extra target
directories.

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

## UI tests

Decision: UI tests run headlessly through `egui_kittest` and AccessKit, with no rendering (the
container has no display or GPU; the wgpu/snapshot features of `egui_kittest` are not used).
Look-and-feel is checked by the user on real desktops.

Structure code so the UI is a plain `fn ui(&mut self, ui: &mut egui::Ui)`, and test it like
`crates/gitext-app/tests/placeholder_ui.rs`:

```rust
let mut app = GitExtApp::new();
let harness = Harness::new_ui(|ui| app.ui(ui));
harness.get_by_label("some label");
```

Query traits come from `egui_kittest::kittest::Queryable`.

## Crate layout

Four independent crates under `crates/`; adding code to one should not require editing another.
Shared dependency versions are in `[workspace.dependencies]` in the root `Cargo.toml`.

- `gitext-git`: git CLI runner, caches, parsers, operations. No UI dependencies.
- `gitext-graph`: revision graph lane layout. No UI dependencies.
- `gitext-ui`: theme, fonts, icons, reusable egui widgets.
- `gitext-app`: the `gitextrust` binary (`src/main.rs`) and the testable `GitExtApp` (`src/lib.rs`).
  Depends on the three libraries and on `eframe`.
