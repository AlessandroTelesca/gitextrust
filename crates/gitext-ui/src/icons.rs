//! The Git Extensions 16x16 icons as an [`Icon`] enum with a lazily-filled texture cache.
//!
//! The PNGs live in `assets/icons/` and are embedded with `include_bytes!`. Provenance and licences
//! (Fugue, CC BY 3.0, and others) are listed per file in the root `NOTICE.md`.
//!
//! ```no_run
//! # fn ui(ui: &mut egui::Ui) {
//! use gitext_ui::icons::{self, Icon};
//! ui.add(icons::image(ui.ctx(), Icon::Refresh));
//! # }
//! ```

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use egui::{ColorImage, Context, Id, Image, TextureHandle, TextureOptions, load::SizedTexture};

use crate::theme::metrics::ICON_SIZE;

macro_rules! icons {
    ($($variant:ident => $file:literal, $doc:literal;)+) => {
        /// An icon of the browse window.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Icon {
            $(#[doc = $doc] $variant,)+
        }

        impl Icon {
            /// Every icon, in declaration order.
            pub const ALL: &'static [Icon] = &[$(Icon::$variant,)+];

            /// The embedded PNG file.
            pub fn png_bytes(self) -> &'static [u8] {
                match self {
                    $(Icon::$variant => include_bytes!(concat!("../assets/icons/", $file, ".png")),)+
                }
            }

            /// File stem under `assets/icons/`, also used as the texture name.
            pub fn file_stem(self) -> &'static str {
                match self {
                    $(Icon::$variant => $file,)+
                }
            }
        }
    };
}

icons! {
    OpenRepo => "open_repo", "Open repository (toolbar, File menu)";
    Refresh => "refresh", "Refresh / reload revisions";
    RecentRepos => "recent_repos", "Recent repositories";
    CloneRepoGit => "clone_repo", "Clone repository (start page, Start menu)";
    Settings => "settings", "Settings";
    CommitClean => "commit_clean", "Commit button, clean working tree";
    CommitDirty => "commit_dirty", "Commit button, unstaged changes";
    CommitStaged => "commit_staged", "Commit button, staged changes";
    CommitMixed => "commit_mixed", "Commit button, staged and unstaged changes";
    CommitUntracked => "commit_untracked", "Commit button, only untracked files";
    CommitUnknown => "commit_unknown", "Commit button, status unknown";
    CommitDirtySubmodules => "commit_dirty_submodules", "Commit button, only dirty submodules";
    ResetWorkingDirChanges => "reset_changes", "Reset changes of the work tree or index";
    Pull => "pull", "Pull";
    PullMerge => "pull_merge", "Pull (merge)";
    PullRebase => "pull_rebase", "Pull (rebase)";
    Push => "push", "Push";
    Fetch => "fetch", "Fetch";
    FetchAll => "fetch_all", "Fetch all";
    Branch => "branch", "Branch (toolbar branch selector, generic)";
    BranchLocal => "branch_local", "Local branch (left panel)";
    BranchRemote => "branch_remote", "Remote branch (left panel)";
    BranchCreate => "branch_create", "Create branch";
    BranchCheckout => "branch_checkout", "Checkout branch";
    BranchDelete => "branch_delete", "Delete branch";
    Tag => "tag", "Tag";
    TagCreate => "tag_create", "Create tag";
    TagDelete => "tag_delete", "Delete tag";
    Stash => "stash", "Stash";
    Filter => "filter", "Filter (funnel)";
    Search => "search", "Search / find (magnifier)";
    Merge => "merge", "Merge";
    Rebase => "rebase", "Rebase";
    CherryPick => "cherry_pick", "Cherry pick";
    Remote => "remote", "A remote (cloud)";
    Remotes => "remotes", "Manage remotes";
    FolderOpen => "folder_open", "Open folder";
    FolderClosed => "folder_closed", "Closed folder";
    File => "file", "File";
    FileTree => "file_tree", "File tree tab";
    Diff => "diff", "Diff tab";
    CommitSummary => "commit_summary", "Commit summary tab";
    Key => "key", "Key (GPG / SSH)";
    Console => "console", "Console / terminal";
    FileExplorer => "file_explorer", "Browse in file explorer";
    Worktree => "worktree", "Worktrees";
    Submodules => "submodules", "Submodules";
    SubmoduleDirty => "submodule_dirty", "Submodule with changes of its own";
    SubmoduleRevisionDown => "submodule_revision_down", "Submodule at another commit";
    Warning => "warning", "Warning";
    Information => "information", "Information";
    ArrowUp => "arrow_up", "Arrow up (commits ahead)";
    ArrowDown => "arrow_down", "Arrow down (commits behind)";
    Added => "added", "File status added";
    Modified => "modified", "File status modified";
    Removed => "removed", "File status removed";
    Renamed => "renamed", "File status renamed";
    Copied => "copied", "File status copied";
    Star => "star", "Star / favourite";
    Blame => "blame", "Blame";
    FileHistory => "file_history", "File history";
    ViewFile => "view_file", "View file";
    Stage => "stage", "Stage files (commit dialog)";
    Unstage => "unstage", "Unstage files (commit dialog)";
    StageAll => "stage_all", "Stage all files";
    UnstageAll => "unstage_all", "Unstage all files";
    SolveMerge => "solve_merge", "Resolve merge conflicts (commit dialog)";
}

/// Decode an icon's PNG into an egui image (RGBA, straight alpha).
pub fn decode(icon: Icon) -> Result<ColorImage, png::DecodingError> {
    let mut decoder = png::Decoder::new(Cursor::new(icon.png_bytes()));
    // Expand palettes, bit depths below 8 and tRNS chunks into plain 8-bit samples.
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0; reader.output_buffer_size().unwrap_or(0)];
    let frame = reader.next_frame(&mut buf)?;
    let (w, h) = (frame.width as usize, frame.height as usize);
    let data = &buf[..frame.buffer_size()];
    let rgba: Vec<u8> = match frame.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[g, a]| [g, g, g, a])
            .collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => {
            return Err(png::DecodingError::LimitsExceeded); // EXPAND removes this case
        }
    };
    Ok(ColorImage::from_rgba_unmultiplied([w, h], &rgba))
}

type Cache = Arc<Mutex<HashMap<Icon, TextureHandle>>>;

/// The icon's texture, decoded and uploaded on first use and cached in the context.
///
/// # Panics
/// If an embedded PNG fails to decode. The unit tests decode every icon, so this cannot happen in
/// a released build.
pub fn texture(ctx: &Context, icon: Icon) -> TextureHandle {
    let cache: Cache = ctx.data_mut(|d| {
        d.get_temp_mut_or_insert_with::<Cache>(Id::unique("gitext_ui::icons"), Default::default)
            .clone()
    });
    let mut cache = cache.lock().expect("icon cache poisoned");
    cache
        .entry(icon)
        .or_insert_with(|| {
            let image = decode(icon)
                .unwrap_or_else(|e| panic!("embedded icon {} is broken: {e}", icon.file_stem()));
            ctx.load_texture(
                format!("icon/{}", icon.file_stem()),
                image,
                TextureOptions::LINEAR,
            )
        })
        .clone()
}

/// An [`egui::Image`] of the icon at its natural 16x16 size, with no tint.
pub fn image(ctx: &Context, icon: Icon) -> Image<'static> {
    let texture = texture(ctx, icon);
    Image::from_texture(SizedTexture::new(
        texture.id(),
        egui::vec2(ICON_SIZE, ICON_SIZE),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_decodes_to_16x16_with_some_visible_pixels() {
        assert!(Icon::ALL.len() >= 50);
        for &icon in Icon::ALL {
            let img = decode(icon).unwrap_or_else(|e| panic!("{icon:?} does not decode: {e}"));
            assert_eq!(img.resolution(), [16, 16], "{icon:?} is not 16x16");
            assert!(
                img.pixels().iter().any(|p| p.a() > 0),
                "{icon:?} is fully transparent"
            );
        }
    }

    #[test]
    fn file_stems_are_unique() {
        let mut stems: Vec<_> = Icon::ALL.iter().map(|i| i.file_stem()).collect();
        stems.sort_unstable();
        stems.dedup();
        assert_eq!(stems.len(), Icon::ALL.len());
    }

    #[test]
    fn texture_is_cached_per_context() {
        let ctx = Context::default();
        let a = texture(&ctx, Icon::Refresh);
        let b = texture(&ctx, Icon::Refresh);
        assert_eq!(a.id(), b.id());
        assert_ne!(a.id(), texture(&ctx, Icon::Push).id());
    }
}
