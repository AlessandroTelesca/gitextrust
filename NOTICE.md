# Notice

gitextrust is a Rust port of [Git Extensions](https://github.com/gitextensions/gitextensions)
(GPL-3.0, copyright the Git Extensions contributors), made via the Avalonia port
[AlessandroTelesca/gitext-linux](https://github.com/AlessandroTelesca/gitext-linux).
It is derived from and translates that code, so it is licensed under the GNU General Public
License, version 3 only (`GPL-3.0-only`, see `LICENSE`).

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

One more Fugue icon, `eye_closed.png` (`Icon::EyeClosed`), is the port's `EyeClosed.png`, which its
`NOTICE.md` records as replaced by Fugue's shadowless `eye-close.png`; it has not been compared with
the download as the 28 above were.

**Modified or composite icons.** These 84 files have no pixel-identical Fugue icon: they are
recoloured, redrawn or combined versions made by the Avalonia/Git Extensions authors, and the original
authors' `NOTICE.md` states that all shipped icons come from the sets in the table above (Fugue,
FatCow, LED, Octicons, Boolean, Clean 3D), with the non-commercial ones replaced. Their individual source
is not recorded upstream. The branch icons (`branch*.png`) descend from the LED set's branch icon
(`branch-led-orig.png` upstream); the submodule icon is built on the FatCow "yellow submarine".

Six further icons of the Repository menu are unchanged copies of upstream Git Extensions'
`src/app/GitUI/Resources/Icons/` and have not been compared with the Fugue download:
`edit_git_ignore.png`, `maintenance.png`, `compress_git_database.png`, `recover_lost_objects.png`,
`delete_index_lock.png` and `edit_git_config.png` (upstream `EditGitIgnore.png`, `Maintenance.png`,
`CompressGitDatabase.png`, `RecoverLostObjects.png`, `DeleteIndexLock.png`, `EditGitConfig.png`).

Nine icons of the built-in plugins are unchanged copies of those of the upstream Git Extensions
plugins (`src/plugins/*/Resources/`) and have not been compared with the Fugue download either:
`plugin_background_fetch.png`, `plugin_create_local_branches.png`, `plugin_delete_branches.png`,
`plugin_proxy_switcher.png`, `plugin_find_large_files.png`, `plugin_gource.png`,
`plugin_impact.png`, `plugin_release_notes.png` and `plugin_statistics.png` (upstream
`IconBackgroundFetch.png`, `IconCreateLocalBranches.png`, `IconDeleteUnusedBranches.png`,
`IconProxySwitcher.png`, `IconFindLargeFiles.png`, `IconGource.png`, `IconGitImpact.png`,
`IconReleaseNotesGenerator.png`, `IconGitStatistics.png`).

| File | Variant |
| --- | --- |
| `open_repo.png` | `Icon::OpenRepo` |
| `clone_repo.png` | `Icon::CloneRepoGit` (upstream `CloneRepoGit.png`) |
| `repo_create.png` | `Icon::RepoCreate` (upstream `RepoCreate.png`) |
| `git_gui.png` | `Icon::GitGui` (upstream `GitGui.png`) |
| `gitk.png` | `Icon::Gitk` (upstream `Gitk.png`) |
| `git_command_log.png` | `Icon::GitCommandLog` (upstream `GitCommandLog.png`) |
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
| `submodules_update.png` | `Icon::SubmodulesUpdate` (upstream `SubmodulesUpdate.png`) |
| `submodules_sync.png` | `Icon::SubmodulesSync` (upstream `SubmodulesSync.png`) |
| `folder_submodule.png` | `Icon::FolderSubmodule` (upstream `FolderSubmodule.png`) |
| `navigate_up.png` | `Icon::NavigateUp` (upstream `NavigateUp.png`) |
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
| `commit_dirty_submodules.png` | `Icon::CommitDirtySubmodules` (upstream `RepoStateDirtySubmodules.png`) |
| `reset_changes.png` | `Icon::ResetWorkingDirChanges` (upstream `ResetWorkingDirChanges.png`) |
| `submodule_dirty.png` | `Icon::SubmoduleDirty` (upstream `SubmoduleDirty.png`) |
| `submodule_revision_down.png` | `Icon::SubmoduleRevisionDown` (upstream `SubmoduleRevisionDown.png`) |
| `funnel_pencil.png` | `Icon::FunnelPencil` (upstream `FunnelPencil.png`) |
| `funnel_exclamation.png` | `Icon::FunnelExclamation` (upstream `FunnelExclamation.png`) |
| `edit_filter.png` | `Icon::EditFilter` (upstream `EditFilter.png`) |
| `branch_filter.png` | `Icon::BranchFilter` (upstream `BranchFilter.png`) |
| `book.png` | `Icon::Book` (upstream `Book.png`) |
| `show_only_first_parent.png` | `Icon::ShowOnlyFirstParent` (upstream `ShowOnlyFirstParent.png`) |
| `archive_revision.png` | `Icon::ArchiveRevision` (upstream `ArchiveRevision.png`) |
| `bisect.png` | `Icon::Bisect` (upstream `Bisect.png`) |
| `bisect_good.png` | `Icon::BisectGood` (upstream `BisectGood.png`) |
| `bisect_bad.png` | `Icon::BisectBad` (upstream `BisectBad.png`) |
| `bisect_skip.png` | `Icon::BisectSkip` (upstream `BisectSkip.png`) |
| `patch_format.png` | `Icon::PatchFormat` (upstream `PatchFormat.png`) |
| `patch_apply.png` | `Icon::PatchApply` (upstream `PatchApply.png`) |
| `patch_view.png` | `Icon::PatchView` (upstream `PatchView.png`) |
| `working_dir_changes.png` | `Icon::WorkingDirChanges` (upstream `WorkingDirChanges.png`) |
| `goto_current_revision.png` | `Icon::GotoCurrentRevision` (upstream `GotoCurrentRevision.png`) |
| `goto_commit.png` | `Icon::GotoCommit` (upstream `GotoCommit.png`) |
| `goto_child_commit.png` | `Icon::GotoChildCommit` (upstream `GoToChildCommit.png`) |
| `goto_parent_commit.png` | `Icon::GotoParentCommit` (upstream `GoToParentCommit.png`) |
| `goto_first_parent_commit.png` | `Icon::GotoFirstParentCommit` (upstream `GoToFirstParentCommit.png`) |
| `goto_last_parent_commit.png` | `Icon::GotoLastParentCommit` (upstream `GoToLastParentCommit.png`) |
| `goto_merge_base_commit.png` | `Icon::GotoMergeBaseCommit` (upstream `GoToMergeBaseCommit.png`) |
| `navigate_backward.png` | `Icon::NavigateBackward` (upstream `NavigateBackward.png`) |
| `navigate_forward.png` | `Icon::NavigateForward` (upstream `NavigateForward.png`) |
| `show_this_branch_only.png` | `Icon::ShowThisBranchOnly` (upstream `ShowThisBranchOnly.png`) |
| `layout_sidebar_left.png` | `Icon::LayoutSidebarLeft` (upstream `LayoutSidebarLeft.png`) |
| `layout_footer.png` | `Icon::LayoutFooter` (upstream `LayoutFooter.png`) |
| `layout_footer_tab.png` | `Icon::LayoutFooterTab` (upstream `LayoutFooterTab.png`) |
| `layout_sidebar_top_left.png` | `Icon::LayoutSidebarTopLeft` (upstream `LayoutSidebarTopLeft.png`) |
| `layout_sidebar_top_right.png` | `Icon::LayoutSidebarTopRight` (upstream `LayoutSidebarTopRight.png`) |
| `goto_manual.png` | `Icon::GotoManual` (upstream `GotoManual.png`) |
| `changelog.png` | `Icon::Changelog` (upstream `Changelog.png`) |
| `translate.png` | `Icon::Translate` (upstream `Translate.png`) |
| `dollar_sign.png` | `Icon::DollarSign` (upstream `DollarSign.png`) |
| `reset_current_branch_to_here.png` | `Icon::ResetCurrentBranchToHere` (upstream `ResetCurrentBranchToHere.png`) |
| `bug_report.png` | `Icon::BugReport` (upstream `BugReport.png`) |
| `check_for_updates.png` | `Icon::CheckForUpdates` (upstream `CheckForUpdates.png`) |

### Translations

The texts in `crates/gitext-i18n/data/` are generated from the translation files of Git Extensions
(`src/app/GitUI/Translation/*.xlf`), GPL-3.0, copyright the Git Extensions contributors; they were
written by the project's translators. gitextrust changes their form only: mnemonics are removed,
one translation is chosen where a text has several, and translations with broken placeholders are
left out.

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

The binary also embeds the fallback fonts of egui's `epaint_default_fonts` crate, unmodified.
Their licence texts are reproduced in [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md).

| Font | Licence |
| --- | --- |
| Hack | MIT, with the Bitstream Vera Licence for the parts from Bitstream Vera Sans Mono |
| Ubuntu Light | Ubuntu Font Licence 1.0 |
| Noto Emoji | SIL OFL 1.1 |
| emoji-icon-font, and its subset egui-icons | MIT |

### Rust crate dependencies

The binary statically links the crates below (normal dependencies on x86_64-unknown-linux-gnu;
build tools, procedural macros and test-only crates are left out) and the Rust standard library
(MIT OR Apache-2.0). The copyright lines and the full licence texts of the crates, including the
permissive ones (MIT, BSD, Apache-2.0, Zlib, ISC, Unicode-3.0), are reproduced in
[THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md). Where a crate offers a choice of licences,
`self_cell` (Apache-2.0 OR GPL-2.0-only) is used under Apache-2.0.

Three crates carry parts under other licences than their metadata names: `accesskit` derives from
Chromium (BSD-3-Clause), `wayland-protocols-plasma` generates code from KDE protocol files, of which
the blur protocol used by `winit` is LGPL-2.1-or-later, and `wayland-protocols-misc` (used by the
clipboard's `smithay-client-toolkit`) generates code from, among others, KDE's server decoration
protocol, which is LGPL-2.1-or-later.

<!-- BEGIN crate list (generated by scripts/third-party-licenses.py) -->

164 crates, by the licence expression in their metadata.

**(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0** (1): epaint_default_fonts 0.38.1

**(MIT OR Apache-2.0) AND Unicode-3.0** (1): unicode-properties 0.1.5

**0BSD OR MIT OR Apache-2.0** (1): adler2 2.0.1

**Apache-2.0** (6): gethostname 1.1.0, glutin 0.32.3, glutin_egl_sys 0.7.1, glutin_glx_sys 0.6.1, unicode-general-category 1.1.0, winit 0.30.13

**Apache-2.0 AND ISC** (1): ring 0.17.14

**Apache-2.0 AND MIT** (1): dpi 0.1.2

**Apache-2.0 OR GPL-2.0-only** (1): self_cell 1.3.0

**Apache-2.0 OR ISC OR MIT** (2): rustls 0.23.49, rustls-native-certs 0.8.5

**Apache-2.0 OR MIT** (17): color 0.3.3, equivalent 1.0.3, fearless_simd 1.3.0, fontique 0.13.0, glifo 0.5.0, indexmap 2.15.0, kurbo 0.13.2, linebender_resource_handle 0.1.1, nohash-hasher 0.2.0, parlance 0.1.2, peniko 0.6.1, pin-project-lite 0.2.19, polling 3.12.0, uuid 1.29.3, vello_common 0.4.0, vello_cpu 0.4.0, zeroize 1.9.2

**Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT** (4): linux-raw-sys 0.12.1, linux-raw-sys 0.4.15, rustix 0.38.44, rustix 1.1.6

**BSD-2-Clause OR Apache-2.0 OR MIT** (1): zerocopy 0.8.66

**BSD-3-Clause** (1): subtle 2.6.1

**BSD-3-Clause OR Apache-2.0** (2): moxcms 0.8.2, pxfm 0.2.2

**ISC** (3): libloading 0.8.9, rustls-webpki 0.103.17, untrusted 0.9.0

**MIT** (33): bytes 1.12.2, calloop 0.13.0, calloop 0.14.5, calloop-wayland-source 0.3.0, calloop-wayland-source 0.4.2, dlib 0.5.3, glutin-winit 0.5.0, harfrust 0.15.0, nom 8.0.0, os_pipe 1.2.4, simd-adler32 0.3.10, slab 0.4.12, smithay-client-toolkit 0.19.2, smithay-client-toolkit 0.20.0, smithay-clipboard 0.7.3, tracing 0.1.45, tracing-core 0.1.37, tree_magic_mini 3.2.2, wayland-backend 0.3.17, wayland-client 0.31.15, wayland-csd-frame 0.3.0, wayland-cursor 0.31.14, wayland-protocols 0.32.13, wayland-protocols-experimental 20250721.0.1, wayland-protocols-misc 0.3.12, wayland-protocols-plasma 0.3.12, wayland-protocols-wlr 0.3.12, wayland-sys 0.31.11, x11-dl 2.21.0, xcursor 0.3.12, xkbcommon-dl 0.4.2, yeslogic-fontconfig-sys 6.0.2, zmij 1.0.23

**MIT OR Apache-2.0** (73): accesskit 0.25.2, ahash 0.8.17, arboard 3.7.0, arrayvec 0.7.9, as-raw-xcb-connection 1.0.1, base64 0.23.1, bitflags 2.13.2, cfg-if 1.0.5, crc32fast 1.5.6, ecolor 0.38.1, eframe 0.38.1, egui 0.38.1, egui-winit 0.38.1, egui_glow 0.38.1, egui_system_font_provider 0.38.1, either 1.19.0, emath 0.38.1, epaint 0.38.1, euclid 0.22.14, fdeflate 0.3.7, fixedbitset 0.5.9, flate2 1.1.11, font-types 0.12.7, getrandom 0.2.17, getrandom 0.4.4, hashbrown 0.15.5, hashbrown 0.17.2, http 1.6.0, httparse 1.10.1, image 0.25.10, itertools 0.15.0, itoa 1.0.19, libc 0.2.192, lock_api 0.4.14, log 0.4.35, memmap2 0.9.12, num-traits 0.2.19, once_cell 1.21.4, openssl-probe 0.2.2, parking_lot 0.12.5, parking_lot_core 0.9.12, percent-encoding 2.3.2, petgraph 0.8.3, png 0.18.1, poll-promise 0.3.0, polycool 0.4.0, profiling 1.0.18, read-fonts 0.46.0, regex 1.13.2, regex-automata 0.4.19, regex-syntax 0.8.12, rustls-pki-types 1.16.0, rustls-platform-verifier 0.7.1, scopeguard 1.2.0, serde_core 1.0.230, serde_json 1.0.157, skrifa 0.49.0, smallvec 1.16.7, smol_str 0.2.2, stable_deref_trait 1.2.1, static_assertions 1.1.0, sys-locale 0.3.2, thiserror 1.0.69, thiserror 2.0.21, unicode-script 0.5.9, unicode-segmentation 1.14.0, ureq 3.6.0, ureq-proto 0.7.2, utf8-zero 0.8.1, web-time 1.1.0, wl-clipboard-rs 0.9.5, x11rb 0.13.2, x11rb-protocol 0.13.2

**MIT OR Apache-2.0 OR Zlib** (4): cursor-icon 1.2.0, glow 0.17.0, raw-window-handle 0.6.2, xkeysym 0.2.1

**MIT OR Zlib OR Apache-2.0** (2): miniz_oxide 0.8.9, miniz_oxide 0.9.1

**MIT/Apache-2.0** (3): downcast-rs 1.2.1, guillotiere 0.7.0, scoped-tls 1.0.1

**Unicode-3.0** (2): yoke 0.8.4, zerofrom 0.1.8

**Unlicense OR MIT** (2): byteorder-lite 0.1.0, memchr 2.8.4

**Zlib** (2): foldhash 0.1.5, foldhash 0.2.0

**Zlib OR Apache-2.0 OR MIT** (1): bytemuck 1.25.2

<!-- END crate list -->
