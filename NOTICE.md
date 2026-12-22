# Notice

gitextrust is a Rust port of [Git Extensions](https://github.com/gitextensions/gitextensions)
(GPL-3.0, copyright the Git Extensions contributors), made via the Avalonia port
[AlessandroTelesca/gitext-linux](https://github.com/AlessandroTelesca/gitext-linux).
It is derived from and translates that code, so it is licensed under the GNU General Public
License, version 3 (see `LICENSE`).

The C# source being ported lives in `reference/` and keeps its original notices.

## Third-party assets

### Application icon

The launcher and window icon is the Git Extensions logo, copied unchanged from the Git Extensions
repository (`setup/assets/Logo/`, via the Avalonia port), GPL-3.0, copyright the Git Extensions
contributors. The files are in `packaging/linux/icons/hicolor/` under the application id:
`git-extensions-logo-48px.png`, `-128px.png`, `-256px.png` and `git-extensions-logo.svg`.

### Icons

The 16x16 icons in `crates/gitext-ui/assets/icons/` are copied unchanged from the Avalonia port
(`src/app/GitUI/Resources/Icons/`, the files that port ships), whose own `NOTICE.md` records their
sources. No CC BY-NC icons are bundled: the port had already replaced its non-commercial icons
(`CherryPick`, `Key`, `Merge`, `PullMerge`, `PullRebase`, ...) by Fugue ones, and those replacements are
the files used here.

Credit as required by CC BY 3.0: "Fugue Icons, (C) 2013 Yusuke Kamiyamane,
https://p.yusukekamiyamane.com/, licensed under CC BY 3.0
(http://creativecommons.org/licenses/by/3.0/)". Some icons were recoloured or combined, so some
bundled files are modified versions.

| Icon set | Author | Licence | Link |
| --- | --- | --- | --- |
| Fugue Icons (shadowless set), version 3.5.6 | Yusuke Kamiyamane | CC BY 3.0 | https://p.yusukekamiyamane.com/ |
| FatCow Free Icons (only in derived/composite files, see below) | FatCow Web Hosting | CC BY 3.0 US | https://www.fatcow.com/free-icons |
| LED icon set (basis of the branch icons, see below) | LED24 (led24.de) | Free for commercial and open source use if not passed off as your own, credit appreciated; the zip's licence file says CC BY-SA 3.0 | http://led24.de/iconset/ |

**Verified Fugue icons.** These 28 files are pixel-identical to the named icon in
`icons-shadowless/` of the Fugue 3.5.6 download (CC BY 3.0, checked by decoding both PNGs):

| File | Variant | Fugue icon |
| --- | --- | --- |
| `recent_repos.png` | `Icon::RecentRepos` | `clock-history.png` |
| `settings.png` | `Icon::Settings` | `gear.png` |
| `pull_merge.png` | `Icon::PullMerge` | `arrow-merge-270.png` |
| `pull_rebase.png` | `Icon::PullRebase` | `arrow-return-270.png` |
| `tag.png` | `Icon::Tag` | `tag.png` |
| `tag_create.png` | `Icon::TagCreate` | `tag--plus.png` |
| `tag_delete.png` | `Icon::TagDelete` | `tag--minus.png` |
| `filter.png` | `Icon::Filter` | `funnel.png` |
| `search.png` | `Icon::Search` | `magnifier.png` |
| `merge.png` | `Icon::Merge` | `arrow-merge.png` |
| `rebase.png` | `Icon::Rebase` | `zodiac-libra.png` |
| `cherry_pick.png` | `Icon::CherryPick` | `fruit.png` |
| `remote.png` | `Icon::Remote` | `network-cloud.png` |
| `remotes.png` | `Icon::Remotes` | `network-clouds.png` |
| `folder_open.png` | `Icon::FolderOpen` | `folder-horizontal-open.png` |
| `folder_closed.png` | `Icon::FolderClosed` | `folder-horizontal.png` |
| `file.png` | `Icon::File` | `document-text.png` |
| `commit_summary.png` | `Icon::CommitSummary` | `sealing-wax.png` |
| `key.png` | `Icon::Key` | `key.png` |
| `console.png` | `Icon::Console` | `application-terminal.png` |
| `file_explorer.png` | `Icon::FileExplorer` | `folder-horizontal.png` |
| `worktree.png` | `Icon::Worktree` | `tree.png` |
| `warning.png` | `Icon::Warning` | `exclamation-diamond-frame.png` |
| `information.png` | `Icon::Information` | `information.png` |
| `added.png` | `Icon::Added` | `plus.png` |
| `modified.png` | `Icon::Modified` | `pencil.png` |
| `removed.png` | `Icon::Removed` | `minus.png` |
| `star.png` | `Icon::Star` | `star.png` |

**Modified or composite icons.** These 34 files have no pixel-identical Fugue icon: they are
recoloured, redrawn or combined versions made by the Avalonia/Git Extensions authors, and the original
authors' `NOTICE.md` states that all shipped icons come from the sets in the table above (Fugue,
FatCow, LED, Octicons, Boolean, Clean 3D), with the non-commercial ones replaced. Their individual source
is not recorded upstream. The branch icons (`branch*.png`) descend from the LED set's branch icon
(`branch-led-orig.png` upstream); the submodule icon is built on the FatCow "yellow submarine".

| File | Variant |
| --- | --- |
| `open_repo.png` | `Icon::OpenRepo` |
| `refresh.png` | `Icon::Refresh` |
| `commit_clean.png` | `Icon::CommitClean` |
| `commit_dirty.png` | `Icon::CommitDirty` |
| `commit_staged.png` | `Icon::CommitStaged` |
| `commit_mixed.png` | `Icon::CommitMixed` |
| `commit_untracked.png` | `Icon::CommitUntracked` |
| `commit_unknown.png` | `Icon::CommitUnknown` |
| `pull.png` | `Icon::Pull` |
| `push.png` | `Icon::Push` |
| `fetch.png` | `Icon::Fetch` |
| `fetch_all.png` | `Icon::FetchAll` |
| `branch.png` | `Icon::Branch` |
| `branch_local.png` | `Icon::BranchLocal` |
| `branch_remote.png` | `Icon::BranchRemote` |
| `branch_create.png` | `Icon::BranchCreate` |
| `branch_checkout.png` | `Icon::BranchCheckout` |
| `branch_delete.png` | `Icon::BranchDelete` |
| `stash.png` | `Icon::Stash` |
| `file_tree.png` | `Icon::FileTree` |
| `diff.png` | `Icon::Diff` |
| `submodules.png` | `Icon::Submodules` |
| `arrow_up.png` | `Icon::ArrowUp` |
| `arrow_down.png` | `Icon::ArrowDown` |
| `renamed.png` | `Icon::Renamed` (upstream `FileStatusRenamed.png`) |
| `copied.png` | `Icon::Copied` (upstream `FileStatusCopied.png`) |
| `blame.png` | `Icon::Blame` |
| `file_history.png` | `Icon::FileHistory` |
| `view_file.png` | `Icon::ViewFile` |
| `stage.png` | `Icon::Stage` |
| `unstage.png` | `Icon::Unstage` |
| `stage_all.png` | `Icon::StageAll` |
| `unstage_all.png` | `Icon::UnstageAll` |
| `solve_merge.png` | `Icon::SolveMerge` (upstream `SolveMerge.png`) |

### Fonts

Both fonts are licensed under the SIL Open Font License, Version 1.1
(https://openfontlicense.org). They are embedded unmodified; the licence texts are in
`crates/gitext-ui/assets/fonts/`.

| Font | Files | Copyright | Licence text | Source |
| --- | --- | --- | --- | --- |
| Selawik | `Selawik-Regular.ttf`, `Selawik-Bold.ttf` | Copyright 2015, Microsoft Corporation, with Reserved Font Name Selawik | `OFL-Selawik.txt` | https://github.com/microsoft/Selawik |
| Cascadia Mono | `CascadiaMono-Regular.ttf` | Copyright (c) 2019 - Present, Microsoft Corporation, with Reserved Font Name Cascadia Code | `OFL-CascadiaCode.txt` | https://github.com/microsoft/cascadia-code |

The files are the ones the Avalonia port already bundles
(`src/app/GitUI.Avalonia/Resources/Fonts/`).

The binary also embeds the fallback fonts of egui's `epaint_default_fonts` crate, whose licence
texts ship with that crate: Hack, Ubuntu Light, egui-icons, Noto Emoji (SIL OFL 1.1) and
emoji-icon-font (MIT).

### Rust crate dependencies

TODO (to be filled in by a later step): list of crates and their licenses.
