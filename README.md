<h1 align="center">
  <img src="packaging/linux/icons/hicolor/128x128/apps/io.github.alessandrotelesca.gitextrust.png" width="96" alt=""><br>
  gitextrust
</h1>

<p align="center">
  A native Rust rewrite of <a href="https://github.com/gitextensions/gitextensions">Git Extensions</a> for Linux.<br>
  <b>Early stage: today it is a read-only repository browser.</b>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-blue" alt="License: GPL-3.0"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20x86__64-lightgrey" alt="Platform: Linux x86_64">
  <img src="https://img.shields.io/badge/Rust%202024-egui-orange" alt="Rust 2024 edition, egui">
</p>

<p align="center">
  <a href="docs/images/browse.png"><img src="docs/images/browse.png" width="100%" alt="The browse window: branch, remote and tag tree on the left, commit graph with ref labels at the top, details of the selected merge commit below"></a>
</p>

## What it is

gitextrust brings the Git Extensions browse window to Linux as a native program written in Rust with
[egui](https://github.com/emilk/egui). It runs your installed `git` for every repository operation.

- **Small:** the portable release build is a single binary of about 11 MB that needs glibc 2.28 or
  newer.
- **Quick on big histories:** a 23,000-commit log is read and laid out in about 0.16 s
  (`gitextrust --bench-load`, on the author's desktop).
- **Familiar:** follows the light theme and layout of Git Extensions 6.x.

This is an independent project. It is not affiliated with or endorsed by the Git Extensions project.

## Status and roadmap

- [x] **Phase A:** foundation and read-only browse window with commit graph (now in visual polish)
- [ ] **Phase B:** diff viewer, blame and file history
- [ ] **Phase C:** commit dialog with hunk and line staging
- [ ] **Phase D:** branch actions

gitextrust cannot yet show diffs or change a repository. The menus and toolbar already follow Git
Extensions, so you will see entries such as Commit, Pull and Push: they do nothing for now (greyed
out, or marked "not implemented yet" in their tooltip).

## What works today

- **Commit graph** with coloured lanes over all branches, remotes and tags.
- **Ref labels** in the grid; a local branch and its remote branch share one label.
- **Commit details:** author, committer, dates, hash, full message, and clickable parent and child
  links.
- **Side panel** with a tree of branches, remotes and tags. Selecting a ref jumps to its commit, and
  the search box finds refs by name.
- **Keyboard navigation** in the grid (arrows, Page Up/Down, Home, End) and resizable author, date and
  hash columns.
- **Opening repositories** from the command line (`gitextrust [PATH]`), the Open dialog (Ctrl+O), or
  the list of recent repositories, which you can search on the start page.
- **Refresh** with F5.

## Screenshots

gitextrust browsing its own repository.

<table>
  <tr>
    <td colspan="2"><a href="docs/images/graph.png"><img src="docs/images/graph.png" width="100%" alt="Commit graph with a merged side branch and ref labels"></a><br><b>Commit graph</b></td>
  </tr>
  <tr>
    <td width="50%"><a href="docs/images/tree-search.png"><img src="docs/images/tree-search.png" width="100%" alt="Searching the side panel for v1 highlights the matching tags and jumps to the commit"></a><br><b>Ref search</b></td>
    <td width="50%"><a href="docs/images/recent-menu.png"><img src="docs/images/recent-menu.png" width="100%" alt="Start menu with the recent repositories submenu open"></a><br><b>Start menu</b></td>
  </tr>
  <tr>
    <td width="50%"><a href="docs/images/start-page.png"><img src="docs/images/start-page.png" width="100%" alt="Start page with a searchable list of recent repositories"></a><br><b>Start page</b></td>
    <td width="50%"></td>
  </tr>
</table>

## Install

There is no prebuilt release yet, so you build it yourself. You need:

- x86_64 Linux with Wayland or X11, and OpenGL
- `git` on your `PATH`
- [rustup](https://rustup.rs) and a C compiler (rustup fetches the pinned toolchain by itself)

```sh
git clone --depth 1 https://github.com/AlessandroTelesca/gitextrust
cd gitextrust
cargo build --release -p gitext-app
scripts/install-user.sh target/release/gitextrust
```

The install script needs no root. It puts the binary in `~/.local/bin` and adds a launcher entry,
**GitExtRust**, with its icon. Run it again to update. `scripts/install-user.sh --uninstall` removes
those files and keeps your settings.

### Portable build

The build above links against your own system's glibc. For a binary that also runs on older
distributions (glibc 2.28 or newer), use the release script. It additionally needs
[zig](https://ziglang.org) 0.17.1, [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild),
Python 3 and a systemd user session:

```sh
# the scripts' default directories are specific to the author's machine, so override them
export CARGO_TARGET_DIR="$PWD/target" TMPDIR=/tmp
scripts/release.sh
scripts/install-user.sh
```

## Development

[docs/dev.md](docs/dev.md) describes the toolchain, the scripts (`scripts/check.sh` runs format, lint
and tests), the crate layout and the headless UI tests.

The `reference/` folder holds the C# source being ported. It will be deleted once gitextrust reaches
parity.

## License and credits

gitextrust is licensed under the GNU General Public License, version 3. See [LICENSE](LICENSE).

It is derived from [Git Extensions](https://github.com/gitextensions/gitextensions), copyright the Git
Extensions contributors, by way of the Avalonia port
[gitext-linux](https://github.com/AlessandroTelesca/gitext-linux). The application icon is the Git
Extensions logo. [NOTICE.md](NOTICE.md) lists the sources and licences of the icons and fonts,
including [Fugue Icons](https://p.yusukekamiyamane.com/) by Yusuke Kamiyamane (CC BY 3.0).
