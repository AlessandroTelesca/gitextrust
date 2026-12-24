//! The Git Extensions 16x16 icons as an [`Icon`] enum with a lazily-filled texture cache.
//!
//! On the dark theme the monochrome and dark glyphs are drawn with their lightness adapted, as GE
//! does (see [`Icon::adapts_to_dark`]); the coloured ones are drawn as they are.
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

use egui::{
    Color32, ColorImage, Context, Id, Image, TextureHandle, TextureOptions, load::SizedTexture,
};

use crate::theme::{Palette, metrics::ICON_SIZE, palette};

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
    RepoCreate => "repo_create", "Create new repository";
    GitGui => "git_gui", "Git GUI";
    Gitk => "gitk", "GitK";
    GitCommandLog => "git_command_log", "Git command log";
    Settings => "settings", "Settings";
    EditGitIgnore => "edit_git_ignore", "Edit .gitignore";
    Maintenance => "maintenance", "Git maintenance";
    CompressGitDatabase => "compress_git_database", "Compress git database";
    RecoverLostObjects => "recover_lost_objects", "Recover lost objects";
    DeleteIndexLock => "delete_index_lock", "Delete index.lock";
    EditGitConfig => "edit_git_config", "Edit .git/config";
    CommitClean => "commit_clean", "Commit button, clean working tree";
    CommitDirty => "commit_dirty", "Commit button, unstaged changes";
    CommitStaged => "commit_staged", "Commit button, staged changes";
    CommitMixed => "commit_mixed", "Commit button, staged and unstaged changes";
    CommitUntracked => "commit_untracked", "Commit button, only untracked files";
    CommitUnknown => "commit_unknown", "Commit button, status unknown";
    CommitDirtySubmodules => "commit_dirty_submodules", "Commit button, only dirty submodules";
    ResetWorkingDirChanges => "reset_changes", "Reset changes of the work tree or index";
    ResetCurrentBranchToHere => "reset_current_branch_to_here", "Reset the current branch";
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
    FunnelPencil => "funnel_pencil", "Advanced filter, nothing filtered";
    FunnelExclamation => "funnel_exclamation", "Advanced filter, a filter is applied";
    EditFilter => "edit_filter", "What a filter box of the toolbar offers";
    BranchFilter => "branch_filter", "Show the current or filtered branches only";
    Book => "book", "Show reflog";
    ShowOnlyFirstParent => "show_only_first_parent", "Show only first parent";
    Search => "search", "Search / find (magnifier)";
    Merge => "merge", "Merge";
    Rebase => "rebase", "Rebase";
    CherryPick => "cherry_pick", "Cherry pick";
    Remote => "remote", "A remote (cloud)";
    Remotes => "remotes", "Manage remotes";
    FolderOpen => "folder_open", "Open folder";
    FolderClosed => "folder_closed", "Closed folder";
    EyeClosed => "eye_closed", "A closed eye (the inactive remotes)";
    File => "file", "File";
    FileTree => "file_tree", "File tree tab";
    Diff => "diff", "Diff tab";
    CommitSummary => "commit_summary", "Commit summary tab";
    Key => "key", "Key (GPG / SSH)";
    Console => "console", "Console / terminal";
    FileExplorer => "file_explorer", "Browse in file explorer";
    Worktree => "worktree", "Worktrees";
    Submodules => "submodules", "Submodules";
    SubmodulesUpdate => "submodules_update", "Update submodules";
    SubmodulesSync => "submodules_sync", "Synchronize submodules";
    FolderSubmodule => "folder_submodule", "A submodule in the submodule drop-down and tree";
    NavigateUp => "navigate_up", "Go to the superproject";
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
    ArchiveRevision => "archive_revision", "Archive revision";
    Bisect => "bisect", "Bisect";
    BisectGood => "bisect_good", "Mark revision as good";
    BisectBad => "bisect_bad", "Mark revision as bad";
    BisectSkip => "bisect_skip", "Skip revision (bisect)";
    PatchFormat => "patch_format", "Format patch";
    PatchApply => "patch_apply", "Apply patch";
    PatchView => "patch_view", "View patch file";
    PluginBackgroundFetch => "plugin_background_fetch", "Plugin: periodic background fetch";
    PluginCreateLocalBranches => "plugin_create_local_branches", "Plugin: create local tracking branches";
    PluginDeleteBranches => "plugin_delete_branches", "Plugin: delete obsolete branches";
    PluginFindLargeFiles => "plugin_find_large_files", "Plugin: find large files";
    PluginGource => "plugin_gource", "Plugin: Gource";
    PluginImpact => "plugin_impact", "Plugin: impact graph";
    PluginReleaseNotes => "plugin_release_notes", "Plugin: release notes generator";
    PluginStatistics => "plugin_statistics", "Plugin: statistics";
    PluginProxySwitcher => "plugin_proxy_switcher", "Plugin: proxy switcher";
    WorkingDirChanges => "working_dir_changes", "Toggle between artificial and HEAD commits";
    GotoCurrentRevision => "goto_current_revision", "Go to current revision";
    GotoCommit => "goto_commit", "Go to commit";
    GotoChildCommit => "goto_child_commit", "Go to child commit";
    GotoParentCommit => "goto_parent_commit", "Go to parent commit";
    GotoFirstParentCommit => "goto_first_parent_commit", "Go to first parent commit";
    GotoLastParentCommit => "goto_last_parent_commit", "Go to last parent commit";
    GotoMergeBaseCommit => "goto_merge_base_commit", "Go to common ancestor";
    NavigateBackward => "navigate_backward", "Navigate backward";
    NavigateForward => "navigate_forward", "Navigate forward";
    ShowThisBranchOnly => "show_this_branch_only", "Filter for selected";
    LayoutSidebarLeft => "layout_sidebar_left", "Toggle left panel";
    LayoutFooter => "layout_footer", "Toggle split view layout";
    LayoutFooterTab => "layout_footer_tab", "Commit info below the graph";
    LayoutSidebarTopLeft => "layout_sidebar_top_left", "Commit info left of the graph";
    LayoutSidebarTopRight => "layout_sidebar_top_right", "Commit info right of the graph";
    GotoManual => "goto_manual", "User manual";
    Changelog => "changelog", "Changelog";
    Translate => "translate", "Translate";
    DollarSign => "dollar_sign", "Donate";
    BugReport => "bug_report", "Report an issue";
    CheckForUpdates => "check_for_updates", "Check for updates";
}

impl Icon {
    /// Whether the dark theme draws the icon with adapted lightness. GE does so for `Branch`,
    /// `FileStatusRenamed*` and other single-colour images (`AdaptLightness()`, e.g.
    /// `UserControls/FileStatusList.axaml.cs:308-312`, `CommandsDialogs/FormCommit.axaml.cs:211`).
    /// The reset arrow and the removed-file status are added: they are dark red and nearly
    /// disappear; so is the black lettering of "Translate".
    pub fn adapts_to_dark(self) -> bool {
        matches!(
            self,
            Icon::Branch
                | Icon::Renamed
                | Icon::Removed
                | Icon::ResetWorkingDirChanges
                | Icon::Translate
        )
    }
}

/// GE's lightness adaptation (`Compat/BitmapLightnessExtensions.cs:76-100`, the same maths as
/// `LightnessCorrection.cs` in `src/app/GitExtUtils/GitUI/Theming/`): black gets the lightness of
/// the theme's text and white that of its window, keeping hue and (nearly) saturation.
fn adapt_lightness(color: Color32, p: &Palette) -> Color32 {
    let [r, g, b] = [color.r(), color.g(), color.b()].map(|v| f32::from(v) / 255.0);
    // `ColorHelper.Gamma`/`GammaTransform`: perceived lightness differs from HSL's by hue.
    let gamma = if r == g && g == b {
        1.0
    } else {
        (r + g + b) / (r * 0.8 + g * 1.75 + b * 0.45)
    };
    let transform = |l: f32, gamma: f32| {
        if l < gamma / (gamma + 1.0) {
            l / gamma
        } else {
            1.0 + gamma * (l - 1.0)
        }
    };
    let (hue, saturation, lightness) = hsl(r, g, b);
    let perceived = transform(lightness, gamma);
    // The hue of a near black is not visible, so neither should its saturation be.
    let saturation = if perceived > 0.1 {
        saturation
    } else {
        saturation * perceived / 0.1
    };
    let lightness_of = |c: Color32| {
        let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0);
        hsl(r, g, b).2
    };
    let (text, window) = (lightness_of(p.text), lightness_of(p.window_bg));
    let adapted = transform(text + perceived * (window - text), 1.0 / gamma);
    rgb_from_hsl(hue, saturation, adapted)
}

/// Hue, saturation and lightness, each in `0..=1`.
fn hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let lightness = f32::midpoint(max, min);
    let chroma = max - min;
    if chroma == 0.0 {
        return (0.0, 0.0, lightness);
    }
    let saturation = chroma / (1.0 - (2.0 * lightness - 1.0).abs());
    let sextant = if max == r {
        ((g - b) / chroma).rem_euclid(6.0)
    } else if max == g {
        (b - r) / chroma + 2.0
    } else {
        (r - g) / chroma + 4.0
    };
    (sextant / 6.0, saturation.min(1.0), lightness)
}

fn rgb_from_hsl(hue: f32, saturation: f32, lightness: f32) -> Color32 {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let channel = |offset: f32| {
        let k = (offset + hue * 12.0).rem_euclid(12.0);
        let v = lightness - chroma / 2.0 * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    Color32::from_rgb(channel(0.0), channel(8.0), channel(4.0)) // theme-exempt: computed
}

/// Decode an icon's PNG into an egui image (RGBA, straight alpha).
pub fn decode(icon: Icon) -> Result<ColorImage, png::DecodingError> {
    let (size, rgba) = decode_rgba(icon)?;
    Ok(ColorImage::from_rgba_unmultiplied(size, &rgba))
}

/// The image the textures of the theme `p` are made of.
fn themed(icon: Icon, p: &Palette) -> Result<ColorImage, png::DecodingError> {
    let (size, mut rgba) = decode_rgba(icon)?;
    if p.dark && icon.adapts_to_dark() {
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let [r, g, b, _] = *pixel;
            let c = adapt_lightness(Color32::from_rgb(r, g, b), p); // theme-exempt: image data
            pixel[..3].copy_from_slice(&[c.r(), c.g(), c.b()]);
        }
    }
    Ok(ColorImage::from_rgba_unmultiplied(size, &rgba))
}

fn decode_rgba(icon: Icon) -> Result<([usize; 2], Vec<u8>), png::DecodingError> {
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
    Ok(([w, h], rgba))
}

/// Keyed by the icon and by whether it is the adapted variant.
type Cache = Arc<Mutex<HashMap<(Icon, bool), TextureHandle>>>;

/// The icon's texture for the active theme, decoded and uploaded on first use and cached in the
/// context. Ask again each frame: the theme can change.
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
    let p = palette();
    let adapted = p.dark && icon.adapts_to_dark();
    cache
        .entry((icon, adapted))
        .or_insert_with(|| {
            let image = themed(icon, p)
                .unwrap_or_else(|e| panic!("embedded icon {} is broken: {e}", icon.file_stem()));
            ctx.load_texture(
                format!(
                    "icon/{}{}",
                    icon.file_stem(),
                    if adapted { "/dark" } else { "" }
                ),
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

    /// Mean lightness of the pixels that are more there than not, 0..=1. ("Translate" has no
    /// fully opaque one.)
    fn lightness(image: &ColorImage) -> f32 {
        let solid = image.pixels().iter().filter(|p| p.a() >= 128);
        let (sum, n) = solid.fold((0.0, 0.0), |(sum, n), p| {
            let [r, g, b, _] = p.to_srgba_unmultiplied();
            let [r, g, b] = [r, g, b].map(|v| f32::from(v) / 255.0);
            (sum + hsl(r, g, b).2, n + 1.0)
        });
        sum / n
    }

    /// Lightness of the darkest visible pixel, 0..=1.
    fn darkest(image: &ColorImage) -> f32 {
        image
            .pixels()
            .iter()
            .filter(|p| p.a() > 0)
            .map(|p| {
                let [r, g, b, _] = p.to_srgba_unmultiplied();
                let [r, g, b] = [r, g, b].map(|v| f32::from(v) / 255.0);
                hsl(r, g, b).2
            })
            .fold(1.0, f32::min)
    }

    #[test]
    fn dark_glyphs_are_lightened_on_the_dark_theme_only() {
        let dark = Palette::of(egui::Theme::Dark);
        let light = Palette::of(egui::Theme::Light);
        for &icon in Icon::ALL {
            let original = decode(icon).unwrap();
            assert_eq!(themed(icon, light).unwrap(), original, "{icon:?}");
            let themed = themed(icon, dark).unwrap();
            if icon == Icon::Removed {
                // Only the outline is dark; the fill keeps about its lightness.
                let (was, is) = (darkest(&original), darkest(&themed));
                assert!(was < 0.3 && is > 0.45, "{icon:?}: {was} -> {is}");
            } else if icon.adapts_to_dark() {
                assert!(
                    lightness(&themed) > 0.55 && lightness(&original) < 0.4,
                    "{icon:?}: {} -> {}",
                    lightness(&original),
                    lightness(&themed)
                );
            } else {
                assert_eq!(themed, original, "{icon:?}");
            }
        }
    }

    #[test]
    fn lightness_adaptation_maps_black_to_the_text_and_white_to_the_window() {
        let p = Palette::of(egui::Theme::Dark);
        assert_eq!(adapt_lightness(Color32::BLACK, p), p.text); // theme-exempt: test input
        assert_eq!(adapt_lightness(Color32::WHITE, p), p.window_bg); // theme-exempt: test input
    }

    #[test]
    fn texture_is_cached_per_theme() {
        let ctx = Context::default();
        crate::theme::apply(&ctx, egui::Theme::Light);
        let light = texture(&ctx, Icon::Branch);
        let refresh = texture(&ctx, Icon::Refresh);
        crate::theme::apply(&ctx, egui::Theme::Dark);
        assert_ne!(light.id(), texture(&ctx, Icon::Branch).id());
        assert_eq!(refresh.id(), texture(&ctx, Icon::Refresh).id());
        crate::theme::apply(&ctx, egui::Theme::Light);
        assert_eq!(light.id(), texture(&ctx, Icon::Branch).id());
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
