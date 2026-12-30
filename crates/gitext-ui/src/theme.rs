//! Git Extensions 6.x light and dark themes for egui.
//!
//! [`LIGHT`] is taken from the C# Avalonia port and [`DARK`] from it and from GE's `dark.css` where
//! they have a value; a value that differs or has no source says that it is derived. Paths are
//! relative to `src/app/GitUI.Avalonia/` unless they start with `src/` or `tests/`, and the line
//! numbers refer to the checkout this crate was ported from:
//!
//! * `Styles/GitExtensionsVisualParity.axaml`: light-theme brush table (lines 318-479), ref colours
//!   (493-500), `Button`/`CheckBox` styles (1005-1020, 2239-2246).
//! * `src/app/GitUI/Themes/invariant.css` (`Selection`, `GraphBranch1..7`, `Branch`, `Tag`, ...).
//! * `CommandsDialogs/FormBrowse.axaml` (toolbar, menu and layout metrics).
//! * `UserControls/RevisionGrid/*` (row height, ref label geometry).
//!
//! [`apply`] configures an [`egui::Context`] for a theme; [`palette`] gives the named colours of
//! the active theme that the app needs outside of egui's own widgets.
//!
//! **This file is the only place with colour values** (`scripts/check.sh` enforces it). Draw with a
//! [`Palette`] field or with egui's visuals, and do not keep a colour beyond the frame: the theme
//! can change while a window is open.

use std::cell::Cell;

use egui::{
    Color32, Context, CornerRadius, FontFamily, FontId, Id, Margin, Popup, Shadow, Stroke, Style,
    TextEdit, TextStyle, ThemePreference, Ui, Vec2,
    class::HasClasses,
    style::{ScrollFadeStyle, ScrollStyle, WidgetVisuals},
    theme::{DefaultStyle, StyleProvider},
    widget_style::{CheckboxStyle, StyleArgs, TextEditStyle, WidgetState},
};

pub use egui::Theme;

/// Build a [`Color32`] from `0xRRGGBB`.
const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Pixel and point metrics of the Avalonia port, in egui points (one DIP = one point).
pub mod metrics {
    /// Default UI font size: Segoe UI/Selawik 9 pt = 12 DIP.
    /// `Compat/AvaloniaFontSettings.cs:14` (`DefaultUiFontSizeInPoints = 9F`), `:13`
    /// (96/72 DIP per point), `Styles/GitExtensionsVisualParity.axaml:15`
    /// (`GitExtensionsUiFontSize` = 12).
    pub const UI_FONT_SIZE: f32 = 12.0;
    /// Default monospace font size (Consolas 9 pt, here Cascadia Mono):
    /// `GitExtensionsMonospaceFontSize` = 12, `Styles/GitExtensionsVisualParity.axaml:27`;
    /// `AppSettings.cs:682`.
    pub const MONO_FONT_SIZE: f32 = 12.0;
    /// Default diff/editor font size (Consolas 10 pt = 13.33 DIP):
    /// `GitExtensionsFixedWidthFontSize`, `Styles/GitExtensionsVisualParity.axaml:23`;
    /// `AppSettings.cs:670`.
    pub const DIFF_FONT_SIZE: f32 = 40.0 / 3.0;
    /// Size of toolbar, menu and tree icons: `Classes="gitextensions-icon-16"`.
    pub const ICON_SIZE: f32 = 16.0;

    /// Height of the toolbar row, `CommandsDialogs/FormBrowse.axaml:48,61`.
    pub const TOOLBAR_HEIGHT: f32 = 25.0;
    /// Height of a button inside the toolbar, `FormBrowse.axaml:30`.
    pub const TOOLBAR_BUTTON_HEIGHT: f32 = 22.0;
    /// Width of an icon-only toolbar button, `FormBrowse.axaml:39`.
    pub const TOOLBAR_ICON_BUTTON_WIDTH: f32 = 23.0;
    /// Width of an icon-only split button (icon plus drop-down arrow), `FormBrowse.axaml:44`.
    pub const TOOLBAR_SPLIT_BUTTON_WIDTH: f32 = 32.0;
    /// Width of a toolbar separator slot (the line is drawn in the middle), `FormBrowse.axaml:62`.
    pub const TOOLBAR_SEPARATOR_WIDTH: f32 = 6.0;
    /// Height of the menu bar, `FormBrowse.axaml:89`.
    pub const MENU_BAR_HEIGHT: f32 = 27.0;
    /// Height of a top-level menu item, `FormBrowse.axaml:80`.
    pub const MENU_ITEM_HEIGHT: f32 = 19.0;
    /// Height of text boxes, combo boxes and numeric boxes,
    /// `tests/app/UnitTests/GitUI.Avalonia.Tests/TypographyAndMetricsTests.cs:46-48`.
    pub const TEXT_BOX_HEIGHT: f32 = 23.0;
    /// Height of check boxes and radio buttons, `TypographyAndMetricsTests.cs:49-50`.
    pub const CHECK_BOX_HEIGHT: f32 = 19.0;
    /// Height of a dialog action button, `TypographyAndMetricsTests.cs:51`;
    /// minimum width is 75, `Styles/GitExtensionsVisualParity.axaml:1006`.
    pub const DIALOG_BUTTON_HEIGHT: f32 = 25.0;
    /// Minimum width of a dialog action button.
    pub const DIALOG_BUTTON_MIN_WIDTH: f32 = 75.0;

    /// Margin around the browse window's main content, `FormBrowse.axaml:~490`
    /// (`mainContentGrid Margin="6"`).
    pub const CONTENT_MARGIN: f32 = 6.0;
    /// Width of the (invisible) splitter drag target between browse panes,
    /// `FormBrowse.axaml` (`ColumnDefinitions="260,6,*"`).
    pub const SPLITTER_WIDTH: f32 = 6.0;
    /// Default width of the left (repo objects) panel, `FormBrowse.axaml` (`260`).
    pub const LEFT_PANEL_WIDTH: f32 = 260.0;
    /// Default height of the revision grid above the diff/file panes, `FormBrowse.axaml` (`211`).
    pub const REVISION_GRID_HEIGHT: f32 = 211.0;
    /// Default browse window size, `FormBrowse.axaml:14`.
    pub const BROWSE_WINDOW_SIZE: (f32, f32) = (923.0, 573.0);
    /// Thickness of pane/section borders (`Border.gitextensions-section`).
    pub const SECTION_BORDER_WIDTH: f32 = 1.0;

    /// Extra height added to the text height to get a revision-grid row,
    /// `UserControls/RevisionGrid/RevisionGridControl.axaml.cs:117` (`RowSpacing = 9`) and
    /// `:4631-4651` (`CalculateRowHeight`).
    pub const GRID_ROW_SPACING: f32 = 9.0;
    /// Row height used before the font is known: a 16 px text line plus [`GRID_ROW_SPACING`].
    pub const DEFAULT_GRID_ROW_HEIGHT: f32 = 25.0;

    /// Ref label capsule vertical padding, `RevisionGridRefRenderer.cs:37`; the capsule is
    /// `text height + 2 * 2 - 1` tall (`:498`).
    pub const REF_LABEL_PADDING_Y: f32 = 2.0;
    /// Ref label horizontal text padding (1 for an empty label), `RevisionGridRefRenderer.cs:51`.
    pub const REF_LABEL_PADDING_X: f32 = 4.0;
    /// Padding each side of a ref label icon, `RevisionGridRefRenderer.cs:40`.
    pub const REF_LABEL_ICON_PADDING: f32 = 3.0;
    /// Space to the right of a ref label, `RevisionGridRefRenderer.cs:28`.
    pub const REF_LABEL_MARGIN_RIGHT: f32 = 5.0;
    /// Corner arc radius of a ref label: the C# renderer passes `RefLabelCornerRadius = 5` (`:43`)
    /// and uses half of it as the arc radius (`:63`, `radius / 2d`), so the capsule is nearly square.
    pub const REF_LABEL_CORNER_RADIUS: f32 = 2.5;

    /// Ratio of the line height GDI reports (`MeasureString`/`TextRenderer.MeasureText`, which the
    /// C# row and ref label metrics are built on) to the font size, for Segoe UI/Selawik: a 12 px
    /// font measures 16 px, whereas egui's `row_height` is only the 14 px of ascent plus descent.
    pub const GDI_LINE_HEIGHT_FACTOR: f32 = 1.33;

    /// Height of one line of text as GE measures it: `ceil(font_size * 1.33)`, so 16 at 12 px.
    /// Use this, not egui's `row_height`, for [`grid_row_height`] and the ref label capsule
    /// (`WinFormsTextMeasurer.MeasureTextRendererNoPadding`, `RevisionGridRefRenderer.cs:498`).
    pub fn text_line_height(font_size: f32) -> f32 {
        (font_size * GDI_LINE_HEIGHT_FACTOR).ceil()
    }

    /// Height of a revision-grid row for a text line `text_height` points tall.
    ///
    /// `RevisionGridControl.axaml.cs:4631`: `text height (truncated) + 9`. Pass
    /// [`text_line_height`] (16 at the default font size, which gives the 25 px row).
    pub fn grid_row_height(text_height: f32) -> f32 {
        text_height.trunc() + GRID_ROW_SPACING
    }

    /// Width and height of a scroll bar, `Styles/GitExtensionsVisualParity.axaml:2941-2947`
    /// (`ScrollBar:vertical Width=17`, `:horizontal Height=17`).
    pub const SCROLL_BAR_WIDTH: f32 = 17.0;
}

/// Number of graph lane colours ([`Palette::lanes`]).
pub const LANE_COLOR_COUNT: usize = 7;

/// Number of blame age colours ([`Palette::blame_age`]).
pub const BLAME_AGE_COUNT: usize = 7;

/// Number of pie slice colours ([`Palette::chart`]); they repeat after that.
pub const CHART_COLOR_COUNT: usize = 13;

/// Named colours of a theme. The line references of the field comments are those of the light
/// values; [`DARK`] has its own.
///
/// All fields are plain [`Color32`]s so the struct can be copied around cheaply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Whether this is the dark palette: egui's `dark_mode`, and the adaptation of dark icons.
    pub dark: bool,

    // --- surfaces and text
    /// Window and panel background (`GitExtensionsWindowBackgroundBrush`, axaml:374).
    pub window_bg: Color32,
    /// Background of panels and lists (`GitExtensionsPanelBackgroundBrush`, axaml:341).
    pub panel_bg: Color32,
    /// Classic "Control" grey, used for flat button faces and read-only fields (axaml:437).
    pub control_bg: Color32,
    /// Normal text (`GitExtensionsWindowTextBrush`, axaml:359).
    pub text: Color32,
    /// Muted / disabled text (`GrayText`, axaml:404).
    pub text_muted: Color32,
    /// Text on a selection (`HighlightText`, axaml:472).
    pub text_on_selection: Color32,
    /// Hyperlink (`GitExtensionsXhtmlLinkForegroundBrush`, axaml:373).
    pub link: Color32,
    /// Accent / system highlight (`Highlight`, axaml:471).
    pub accent: Color32,
    /// Border of the focused button, text field and editable combo box.
    pub focus_border: Color32,
    /// Border of check boxes and radio buttons without hover.
    pub toggle_border: Color32,
    /// Pane and section borders (`GitExtensionsSectionBorderBrush`, axaml:484).
    pub border: Color32,
    /// Border of inputs and buttons without hover (`GitExtensionsControlBorderBrush`, axaml:455).
    pub control_border: Color32,
    /// Tooltip background (`Info`, axaml:439) and text (axaml:440).
    pub tooltip_bg: Color32,
    pub tooltip_text: Color32,
    /// Text on [`Self::tooltip_bg`] that says the input cannot work (the clone dialog's info line).
    pub tooltip_error: Color32,
    /// Background of text boxes and other fields to type in.
    pub input_bg: Color32,
    /// egui's warning and error text (`ui.visuals()`).
    pub warn_fg: Color32,
    pub error_fg: Color32,
    /// The build status of a commit, on the rows of the list and in the build report (GE's
    /// `BuildStatusColumnProvider`: DarkGreen, DarkRed, Blue, OrangeRed; stopped is
    /// [`Palette::text_muted`]).
    pub build_success: Color32,
    pub build_failure: Color32,
    pub build_running: Color32,
    pub build_unstable: Color32,
    /// Shadow of popups, menus and egui windows.
    pub popup_shadow: Color32,

    // --- dialogs
    /// Frame of a dialog window and the strip with its title.
    pub dialog_border: Color32,
    pub dialog_caption_bg: Color32,
    pub dialog_shadow: Color32,
    /// The close button of the caption under the pointer (the Windows close red).
    pub close_hover_bg: Color32,
    pub close_hover_fg: Color32,

    // --- buttons
    pub button_bg: Color32,
    pub button_border: Color32,
    pub button_hover_bg: Color32,
    pub button_hover_border: Color32,
    pub button_pressed_bg: Color32,
    pub button_pressed_border: Color32,
    pub button_disabled_bg: Color32,
    pub button_disabled_border: Color32,
    pub button_disabled_text: Color32,

    // --- menus and toolbar
    /// Popup menu background (`GitExtensionsMenuRenderedBackgroundBrush`, axaml:442).
    pub menu_popup_bg: Color32,
    /// Popup menu border (axaml:443).
    pub menu_popup_border: Color32,
    /// Hot menu item background / border (axaml:444-445).
    pub menu_selected_bg: Color32,
    pub menu_selected_border: Color32,
    /// Toolbar button hover / pressed / checked backgrounds (axaml:457-458, 461-462).
    pub toolbar_hover_bg: Color32,
    pub toolbar_hover_border: Color32,
    pub toolbar_pressed_bg: Color32,
    pub toolbar_checked_bg: Color32,
    /// Toolbar separator line (`GitExtensionsToolStripSeparatorDarkBrush`, axaml:406).
    pub toolbar_separator: Color32,
    /// The header of the open top-level menu: vertical gradient and border
    /// (`GitExtensionsNativeMenuOpenBackgroundBrush` / `...OpenBorderBrush`, axaml:446-450).
    pub menu_open_top: Color32,
    pub menu_open_bottom: Color32,
    pub menu_open_border: Color32,

    // --- scrollbars
    /// Scroll bar track (`GitExtensionsNativeScrollBarBackgroundBrush`, axaml:433).
    pub scrollbar_track: Color32,
    /// Scroll bar thumb at rest. The axaml only defines `GitExtensionsNativeScrollBarThumbBrush`
    /// (#858585, axaml:434, used here as the pressed colour); the rest/hover pair is the Windows
    /// scroll bar that WinForms GE 6.x shows (#CDCDCD / #A6A6A6).
    pub scrollbar_thumb: Color32,
    /// Thumb under the pointer.
    pub scrollbar_thumb_hover: Color32,
    /// Thumb while dragged (`GitExtensionsNativeScrollBarThumbBrush`, axaml:434).
    pub scrollbar_thumb_active: Color32,

    // --- tabs and panes
    /// Unselected browse tab (`GitExtensionsBrowseTabUnselectedBackgroundBrush`, axaml:432).
    pub tab_unselected_bg: Color32,
    /// Selected browse tab (`GitExtensionsBrowseTabSelectedBackgroundBrush`, axaml:431).
    pub tab_selected_bg: Color32,
    /// Tab border (`GitExtensionsNativeTabBorderBrush`, axaml:428).
    pub tab_border: Color32,
    /// Background of the commit message box: the window colour darker by 4 %
    /// (`AvaloniaThemeResources.cs:127`, `window.MakeDarkerBy(0.04)`).
    pub commit_message_bg: Color32,

    // --- tree views (left panel, file lists)
    /// Selected tree item while the tree has focus (`GitExtensionsNativeTreeSelectionBackgroundBrush`, axaml:361).
    pub tree_selection_bg: Color32,
    /// Its border (`GitExtensionsNativeTreeSelectionBorderBrush`, axaml:363).
    pub tree_selection_border: Color32,
    /// Selected tree item without focus (`GitExtensionsNativeTreeInactiveSelectionBackgroundBrush`, axaml:367).
    pub tree_selection_inactive_bg: Color32,
    /// Its border (`GitExtensionsNativeTreeInactiveSelectionBorderBrush`, axaml:369).
    pub tree_selection_inactive_border: Color32,
    /// Fluent chevron colour (approximation of the Fluent tree chevron foreground).
    pub tree_chevron: Color32,
    /// Background of search matches (`GitExtensionsNativeTreeSearchBackgroundBrush`).
    pub tree_search_bg: Color32,
    /// Border of the tree's search box: `SearchBoxBorderDefaultColor` (`Color.LightGray`),
    /// `...HoveredColor` (`SystemColors.Highlight`), `...FocusedColor` (`SystemColors.HotTrack`).
    pub search_border: Color32,
    pub search_border_hover: Color32,
    pub search_border_focus: Color32,
    /// The painted "Collapse all" icon (GE's `CollapseAll.png`).
    pub collapse_all_fg: Color32,
    /// The grey of the directory and old name of a file on a selected row (`Color.Silver`,
    /// `GitExtensionsFileStatusSelectionDecorationBrush`, axaml:477).
    pub file_selected_decoration: Color32,

    // --- revision grid
    /// Selected row while the grid has focus (`GitExtensionsDataGridViewSelectionBackgroundBrush`,
    /// axaml:382; applied in `RevisionGridControl.axaml:170-172`).
    pub grid_row_selected: Color32,
    /// Subject text on a focused selected row (`GitExtensionsRevisionSelectedSubjectBrush`, axaml:347).
    pub grid_row_selected_text: Color32,
    /// Body/secondary text on a selected row (axaml:353).
    pub grid_row_selected_body_text: Color32,
    /// Selected row without focus (`InactiveSelectionHighlight` in `invariant.css`, axaml:339).
    pub grid_row_selected_inactive: Color32,
    /// Alternating row background, drawn on even rows by default (axaml:343;
    /// `RevisionGridControl.axaml.cs:4833-4842`, `RevisionGraphDrawAlternateBackColor` defaults to true).
    pub grid_row_alt: Color32,
    /// Row authored by the current user, `AuthoredHighlight` in `invariant.css`.
    pub grid_row_authored: Color32,
    /// Hover highlight. GE does not highlight hovered rows; this is the toolstrip hot-track blue
    /// (axaml:457), for callers who want a hover effect anyway.
    pub grid_row_hover: Color32,
    /// Text of commits that are not relatives of the selection (axaml:349) and their body (axaml:355).
    pub grid_text_non_relative: Color32,
    pub grid_body_text_non_relative: Color32,
    /// Colour of the "text selection" highlight in commit/diff text (`Selection` in `invariant.css`,
    /// `GitExtensionsSelectionBackgroundBrush`, axaml:329-330). Also the selected lines of the diff
    /// and text views.
    pub text_selection_bg: Color32,

    // --- graph
    /// The lane colours in slot order (`GraphBranch1`..`GraphBranch7` of `invariant.css:55-61`;
    /// `GraphBranch8` is intentionally unset and so unused, as in
    /// `UserControls/RevisionGrid/Graph/RevisionGraphLaneColor.cs:33-43`).
    pub lanes: [Color32; LANE_COLOR_COUNT],
    /// Lane colour of commits that are not relatives of the selected commit (`GraphNonRelativeBranch`).
    pub graph_non_relative: Color32,

    // --- ref labels (base colours, see [`RefKind`])
    pub ref_local_branch: Color32,
    pub ref_remote_branch: Color32,
    pub ref_tag: Color32,
    /// Other refs and stashes (`OtherTag`, axaml:499).
    pub ref_other: Color32,
    /// Window colour the label fill/outline is mixed with (axaml:491).
    pub ref_label_bg: Color32,

    // --- diff and file status
    /// Added line background (`GitExtensionsDiffAddedBrush`, axaml:520;
    /// `AnsiTerminalGreenBackNormal`, `invariant.css:82`).
    pub diff_added_bg: Color32,
    /// The parts of an added line that are identical in its removed counterpart: GE dims them, so
    /// the changed words keep [`Self::diff_added_bg`] (`GitExtensionsDiffAddedDimBrush`,
    /// axaml:522; `Editor/Diff/DiffBackgroundRenderer.cs:56-62`).
    pub diff_added_dim_bg: Color32,
    /// Bold added background (`AnsiTerminalGreenBackBold`, `invariant.css:84`). Not used by GE's
    /// default (patch) view, which dims the unchanged parts instead.
    pub diff_added_word_bg: Color32,
    /// Added text (`AnsiTerminalGreenForeNormal`).
    pub diff_added_fg: Color32,
    /// Removed line background (`GitExtensionsDiffRemovedBrush`, axaml:519;
    /// `AnsiTerminalRedBackNormal`, `invariant.css:75`).
    pub diff_removed_bg: Color32,
    /// Unchanged parts of a changed removed line (`GitExtensionsDiffRemovedDimBrush`, axaml:521).
    pub diff_removed_dim_bg: Color32,
    /// Bold removed background (`AnsiTerminalRedBackBold`, `invariant.css:78`), see
    /// [`Self::diff_added_word_bg`].
    pub diff_removed_word_bg: Color32,
    /// Removed text (`AnsiTerminalRedForeNormal`).
    pub diff_removed_fg: Color32,
    /// Hunk/section header background in the line-number gutter (`GitExtensionsDiffSectionBrush`,
    /// axaml:518; `DiffSection`, `invariant.css:64`).
    pub diff_section_bg: Color32,
    /// Text of the `@@ .. @@` part of a hunk header: git's `color.diff.frag` cyan, which GE shows
    /// with its default `UseGitColoring` (`AnsiTerminalCyanForeNormal`, `invariant.css:101`).
    pub diff_hunk_header_fg: Color32,
    /// Background of a hunk header in the text area: the plain editor background, since GE's git
    /// colouring only sets the header's text colour (`Editor/Diff/AnsiEscapeUtilities.cs:570`;
    /// `GitExtensionsDiffEditorBackgroundBrush`, axaml:513).
    pub diff_hunk_header_bg: Color32,
    /// Line-number gutter of the diff view (`GitExtensionsDiffLineNumberBackgroundBrush`,
    /// axaml:515).
    pub gutter_bg: Color32,
    /// Line numbers (`GitExtensionsDiffLineNumberBrush`, axaml:516).
    pub line_number_fg: Color32,
    /// Line number of the current and of selected lines
    /// (`GitExtensionsDiffLineNumberSelectedBrush`, axaml:517).
    pub line_number_selected_fg: Color32,
    /// Line numbers in the gutter of an added or removed line.
    pub line_number_changed_fg: Color32,

    // --- blame
    /// Author/date text of the annotation margin (`GitExtensionsBlameAuthorBrush`, axaml:532).
    pub blame_author_fg: Color32,
    /// All lines of the commit under the pointer (`GitExtensionsBlameHighlightBrush`, axaml:531;
    /// `UserControls/BlameControl.axaml.cs:437-490`).
    pub blame_highlight_bg: Color32,
    /// Age markers of blame lines, oldest first (`GitExtensionsBlameAge0Brush`..`6`,
    /// axaml:533-539; `UserControls/BlameControl.axaml.cs:734-747`).
    pub blame_age: [Color32; BLAME_AGE_COUNT],

    /// File status colours (axaml:173-176). No UI code reads them today: the file lists show the
    /// status as an icon. In the light theme added and modified are darker than GE's, so that they
    /// can be read as text on white, alternating and hovered rows; a selected row needs its own
    /// text colour.
    pub status_added: Color32,
    pub status_modified: Color32,
    pub status_removed: Color32,
    pub status_renamed: Color32,

    // --- commit dialog
    /// "There are unresolved merge conflicts" (`GitExtensionsMergeConflictsBackgroundBrush` and
    /// its foreground, `GitExtensionsVisualParity.axaml:489-490`).
    pub merge_conflicts_bg: Color32,
    pub merge_conflicts_fg: Color32,

    // --- operations
    /// The reset modes of "Reset current branch", green to red (`axaml:507-512`), and the text
    /// on them.
    pub reset_soft_bg: Color32,
    pub reset_mixed_bg: Color32,
    pub reset_hard_bg: Color32,
    pub reset_mode_fg: Color32,
    /// The bar over the history while something is in progress (GE's `LightSkyBlue`), and with
    /// conflicts (its `Orange`, darkened on the dark theme).
    pub notice_bg: Color32,
    pub notice_fg: Color32,
    pub notice_conflict_bg: Color32,
    pub notice_conflict_fg: Color32,

    // --- dashboard (`CommandsDialogs/BrowseDialog/DashboardControl/Dashboard.axaml:12-24`,
    // `DashboardTheme.cs:17-36` in `src/app/GitUI/`)
    pub dash_logo_bg: Color32,
    pub dash_logo_fg: Color32,
    pub dash_start_bg: Color32,
    pub dash_contribute_bg: Color32,
    pub dash_link_text: Color32,
    /// The link hover colour (`AccentedText`).
    pub dash_link_hover: Color32,
    /// Section captions (`SecondaryHeadingText`).
    pub dash_caption: Color32,
    /// `DashboardGroupHeadingBrush` (`UserRepositoriesList.axaml:22`).
    pub dash_heading: Color32,
    /// A recent repository under the pointer (`DashboardRepositoryHoverBrush`,
    /// `UserRepositoriesList.axaml:12`).
    pub dash_row_hover_bg: Color32,
    /// The native search input of the Dashboard (`GitExtensionsNativeSearchInputTheme`,
    /// `GitExtensionsVisualParity.axaml:167-230`): a rim, an inner rim and an underline.
    pub dash_search_rim: Color32,
    pub dash_search_inner_rim: Color32,
    pub dash_search_underline: Color32,
    pub dash_search_underline_focus: Color32,

    // --- plugin charts
    /// Pie slices of the Statistics window (`FormGitStatistics.DecentColors`); the dark theme's
    /// brown, dark blue and purple are lightened to stay visible.
    pub chart: [Color32; CHART_COLOR_COUNT],
    /// The changed-lines numbers inside an author's blocks of the impact graph (GE draws them
    /// white; on the dark theme's lighter blocks they are dark). See [`Palette::author`].
    pub author_text: Color32,
}

/// Lane colour for a colour slot as produced by the graph crate. Slots wrap around the palette,
/// like `RevisionGraphLaneColor.GetColorForLane` (`Math.Abs(seed) % count`).
pub fn lane_color(slot: usize) -> Color32 {
    palette().lane(slot)
}

/// What a ref label stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RefKind {
    /// A local branch (not checked out).
    LocalBranch,
    /// The checked-out branch or `HEAD`. Same colour as a local branch, drawn bold with an arrow.
    Head,
    /// A remote-tracking branch.
    RemoteBranch,
    /// A tag.
    Tag,
    /// A stash entry.
    Stash,
    /// Anything else (notes, superproject refs, ...).
    Other,
}

impl Palette {
    /// The base colour of a ref label (`GetBrushResourceKey`, `RevisionGridRefRenderer.cs:415-433`).
    pub fn ref_color(&self, kind: RefKind) -> Color32 {
        match kind {
            RefKind::LocalBranch | RefKind::Head => self.ref_local_branch,
            RefKind::RemoteBranch => self.ref_remote_branch,
            RefKind::Tag => self.ref_tag,
            RefKind::Stash | RefKind::Other => self.ref_other,
        }
    }

    /// The colour of an author's blocks in the impact graph, from a hash of the name: any hue
    /// (GE takes the hash itself as the colour), at the one brightness on which
    /// [`Self::author_text`] can be read and that stands out from the window.
    pub fn author(&self, hash: u64) -> Color32 {
        let hue = (hash % 360) as f32 / 60.0;
        let target = if self.dark { 0.40 } else { 0.16 };
        let at = |lightness: f32| {
            let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * 0.55;
            let second = chroma * (1.0 - (hue % 2.0 - 1.0).abs());
            let (r, g, b) = match hue as u32 {
                0 => (chroma, second, 0.0),
                1 => (second, chroma, 0.0),
                2 => (0.0, chroma, second),
                3 => (0.0, second, chroma),
                4 => (second, 0.0, chroma),
                _ => (chroma, 0.0, second),
            };
            let base = lightness - chroma / 2.0;
            let channel = |v: f32| ((v + base).clamp(0.0, 1.0) * 255.0).round() as u8;
            Color32::from_rgb(channel(r), channel(g), channel(b))
        };
        // Yellow is far brighter than blue at the same lightness: search for the lightness.
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..16 {
            let middle = f32::midpoint(low, high);
            if luminance(at(middle)) < target {
                low = middle;
            } else {
                high = middle;
            }
        }
        at(low)
    }

    /// Lane colour for a graph colour slot, wrapping around.
    pub fn lane(&self, slot: usize) -> Color32 {
        self.lanes[slot % LANE_COLOR_COUNT]
    }

    /// Text colour of a ref label. GE draws an unfilled label's text a quarter darker than its
    /// colour (`RevisionGridRefRenderer.cs:697`); on the dark background that falls below 4.5:1,
    /// so the dark theme keeps the colour itself.
    pub fn ref_label_text(&self, kind: RefKind, filled: bool) -> Color32 {
        let base = self.ref_color(kind);
        if filled || self.dark {
            base
        } else {
            lerp(base, Color32::BLACK, 0.25)
        }
    }
}

/// The light palette.
pub const LIGHT: Palette = Palette {
    dark: false,
    window_bg: rgb(0xFFFFFF),
    panel_bg: rgb(0xFFFFFF),
    control_bg: rgb(0xF0F0F0),
    text: rgb(0x000000),
    text_muted: rgb(0x6D6D6D),
    text_on_selection: rgb(0xFFFFFF),
    link: rgb(0x0066CC),
    accent: rgb(0x0078D7),
    focus_border: rgb(0x0078D7),
    toggle_border: rgb(0xA0A0A0), // GE's `ControlBorder`, as its check boxes use
    border: rgb(0xE0E0E0),
    control_border: rgb(0xA0A0A0),
    tooltip_bg: rgb(0xFFFFE1),
    tooltip_text: rgb(0x000000),
    tooltip_error: rgb(0xD00000), // derived: GE's red #FF0000 is 3.9:1
    input_bg: rgb(0xFFFFFF),
    warn_fg: rgb(0xA8A800),
    error_fg: rgb(0xFF0000),
    build_success: rgb(0x006400),  // GE DarkGreen
    build_failure: rgb(0x8B0000),  // GE DarkRed
    build_running: rgb(0x0000FF),  // GE Blue
    build_unstable: rgb(0xA83200), // derived: GE OrangeRed #FF4500 is 3.4:1
    popup_shadow: Color32::from_black_alpha(48),

    dialog_border: rgb(0x808080),
    dialog_caption_bg: rgb(0xFFFFFF),
    dialog_shadow: Color32::from_black_alpha(70),
    close_hover_bg: rgb(0xE81123),
    close_hover_fg: rgb(0xFFFFFF),

    button_bg: rgb(0xFDFDFD),
    button_border: rgb(0xD0D0D0),
    button_hover_bg: rgb(0xE0EEF9),
    button_hover_border: rgb(0x0F80D6),
    button_pressed_bg: rgb(0xCCE4F7),
    button_pressed_border: rgb(0x005499),
    button_disabled_bg: rgb(0xF9F9F9),
    button_disabled_border: rgb(0xE9E9E9),
    button_disabled_text: rgb(0xA0A0A0),

    menu_popup_bg: rgb(0xFDFDFD),
    menu_popup_border: rgb(0x808080),
    menu_selected_bg: rgb(0xB3D7F2),
    menu_selected_border: rgb(0x0078D4),
    toolbar_hover_bg: rgb(0xE5F3FF),
    toolbar_hover_border: rgb(0x0078D4),
    toolbar_pressed_bg: rgb(0xCCE8FF),
    toolbar_checked_bg: rgb(0xCCE8FF),
    toolbar_separator: rgb(0xBDBDBD),
    menu_open_top: rgb(0xFCFCFC),
    menu_open_bottom: rgb(0xF8F8F8),
    menu_open_border: rgb(0x808080),

    scrollbar_track: rgb(0xF0F0F0),
    scrollbar_thumb: rgb(0xCDCDCD),
    scrollbar_thumb_hover: rgb(0xA6A6A6),
    scrollbar_thumb_active: rgb(0x858585),

    tab_unselected_bg: rgb(0xF3F3F3),
    tab_selected_bg: rgb(0xF9F9F9),
    tab_border: rgb(0xE5E5E5),
    commit_message_bg: rgb(0xF5F5F5),

    tree_selection_bg: rgb(0xCCE8FF),
    tree_selection_border: rgb(0x0078D4),
    tree_selection_inactive_bg: rgb(0xD9D9D9),
    tree_selection_inactive_border: rgb(0x949494),
    tree_chevron: rgb(0x6B6B6B),
    tree_search_bg: rgb(0xFFFFE1),
    search_border: rgb(0xD3D3D3),
    search_border_hover: rgb(0x0078D7),
    search_border_focus: rgb(0x0066CC),
    collapse_all_fg: rgb(0x424242),
    file_selected_decoration: rgb(0xC0C0C0),

    grid_row_selected: rgb(0x0078D7),
    grid_row_selected_text: rgb(0xFFFFFF),
    grid_row_selected_body_text: rgb(0xBCBCBC),
    grid_row_selected_inactive: rgb(0xE6E6E6),
    grid_row_alt: rgb(0xF9F9F9),
    grid_row_authored: rgb(0xEAF1FF),
    grid_row_hover: rgb(0xE5F3FF),
    grid_text_non_relative: rgb(0x6D6D6D),
    grid_body_text_non_relative: rgb(0x989898),
    text_selection_bg: rgb(0xC3C3FF),

    lanes: [
        rgb(0xF064A0),
        rgb(0x78B4E6),
        rgb(0x24C221),
        rgb(0xA078F0),
        rgb(0xDD3228),
        rgb(0x1AC6A6),
        rgb(0xE7B00F),
    ],
    graph_non_relative: rgb(0xD3D3D3),

    ref_local_branch: rgb(0x008000),
    ref_remote_branch: rgb(0x8B0009),
    ref_tag: rgb(0x00008B),
    ref_other: rgb(0x808080),
    ref_label_bg: rgb(0xFFFFFF),

    diff_added_bg: rgb(0xC8FFC8),
    diff_added_dim_bg: rgb(0xF1FFF1),
    diff_added_word_bg: rgb(0x87FF87),
    diff_added_fg: rgb(0x189100),
    diff_removed_bg: rgb(0xFFC8C8),
    diff_removed_dim_bg: rgb(0xFFF1F1),
    diff_removed_word_bg: rgb(0xFFA5A5),
    diff_removed_fg: rgb(0xD3000B),
    diff_section_bg: rgb(0xE6E6E6),
    diff_hunk_header_fg: rgb(0x00857A), // derived: GE's #00A89A is 3.0:1 on white
    diff_hunk_header_bg: rgb(0xFFFFFF),
    gutter_bg: rgb(0xEBEBEB),
    line_number_fg: rgb(0x666666),
    line_number_selected_fg: rgb(0x000000),
    line_number_changed_fg: rgb(0x666666),
    blame_author_fg: rgb(0x666666),
    blame_highlight_bg: rgb(0xE3E3E3),
    blame_age: [
        rgb(0xF7FCF5),
        rgb(0xC7E9C0),
        rgb(0xA1D99B),
        rgb(0x74C476),
        rgb(0x41AB5D),
        rgb(0x238B45),
        rgb(0x00441B),
    ],
    status_added: rgb(0x008000), // derived: GE's #00A800 is 3.2:1 on white
    status_modified: rgb(0x727200), // derived: GE's #A8A800 is 2.5:1 on white
    status_removed: rgb(0xFF0000),
    status_renamed: rgb(0xBD7CFF),
    merge_conflicts_bg: rgb(0xE66363),
    merge_conflicts_fg: rgb(0x000000),
    reset_soft_bg: rgb(0x80FF80),
    reset_mixed_bg: rgb(0xFFFF80),
    reset_hard_bg: rgb(0xFF8080),
    reset_mode_fg: rgb(0x000000),
    notice_bg: rgb(0x87CEFA),
    notice_fg: rgb(0x000000),
    notice_conflict_bg: rgb(0xFFA500),
    notice_conflict_fg: rgb(0x000000),
    dash_logo_bg: rgb(0x137AD4),
    dash_logo_fg: rgb(0xFFFFFF),
    dash_start_bg: rgb(0xDBEBF8),
    dash_contribute_bg: rgb(0xE6F1FA),
    dash_link_text: rgb(0x1E1E1E),
    dash_link_hover: rgb(0xB8860B),
    dash_caption: rgb(0x696969),
    dash_heading: rgb(0x003399),
    dash_row_hover_bg: rgb(0xDBEBF8),
    dash_search_rim: rgb(0xECECEC),
    dash_search_inner_rim: rgb(0xFFFFFF),
    dash_search_underline: rgb(0x838383),
    dash_search_underline_focus: rgb(0x0067C0),
    chart: [
        rgb(0xFF0000),
        rgb(0xFFFF00),
        rgb(0x1E90FF),
        rgb(0x90EE90),
        rgb(0xFF7F50),
        rgb(0xDAA520),
        rgb(0x9ACD32),
        rgb(0x9370DB),
        rgb(0xD3D3D3),
        rgb(0xA52A2A),
        rgb(0xFFC0CB),
        rgb(0x00008B),
        rgb(0x800080),
    ],
    author_text: rgb(0xFFFFFF),
};

/// The dark palette.
///
/// Sources, named at each value: `axaml` is the `Dark` dictionary of
/// `Styles/GitExtensionsVisualParity.axaml:541-757` (by brush name without `GitExtensions` and
/// `Brush`), `css` is `src/app/GitUI/Themes/dark.css` (GE's runtime value of an application
/// colour, so it wins over the axaml fallback). `derived` marks values GE has none for, or whose
/// GE value is below the contrast the tests ask for.
pub const DARK: Palette = Palette {
    dark: true,
    window_bg: rgb(0x323232),  // axaml WindowBackground
    panel_bg: rgb(0x323232),   // css PanelBackground
    control_bg: rgb(0x202020), // axaml ControlBackground (`Control`)
    text: rgb(0xF0F0F0),       // axaml WindowText
    // derived: `GrayText` #969696 is 4.3:1 on the window and 3.6:1 on an inactive selection.
    text_muted: rgb(0xADADAD),
    text_on_selection: rgb(0xFFFFFF), // axaml FileStatusSelectionForeground
    // `DashboardTheme.cs:31` (dark `secondaryText`, LightSkyBlue). axaml XhtmlLinkForeground is
    // white, which does not read as a link.
    link: rgb(0x87CEFA),
    accent: rgb(0x2864B4),       // axaml HighlightBackground
    focus_border: rgb(0x60CDFF), // the highlight itself is darker than a button's border
    toggle_border: rgb(0x9B9B9B),
    border: rgb(0x4C4C4C),                       // axaml SectionBorder
    control_border: rgb(0x4A4A4A),               // axaml ControlBorder
    tooltip_bg: rgb(0x50503C),                   // axaml ToolTipBackground
    tooltip_text: rgb(0xC8C8C8),                 // derived: ToolTipForeground #BEBEBE is 4.4:1
    tooltip_error: rgb(0xFFB4B4),                // derived: error_fg #FF7070 is 3.1:1
    input_bg: rgb(0x2E2E2E),                     // axaml TextInputBackground
    warn_fg: rgb(0xE5E510),                      // css AnsiTerminalYellowForeNormal
    error_fg: rgb(0xFF7070),                     // derived: red #FF0000 is 3.2:1
    build_success: rgb(0x7FD97F),                // derived from DarkGreen
    build_failure: rgb(0xFF9E9E),                // derived from DarkRed
    build_running: rgb(0x9CC4FF),                // derived from Blue
    build_unstable: rgb(0xFFA466),               // derived from OrangeRed
    popup_shadow: Color32::from_black_alpha(96), // derived

    dialog_border: rgb(0x6B6B6B),     // axaml MenuRenderedBorder
    dialog_caption_bg: rgb(0x2E2E2E), // derived, as a dark window caption
    dialog_shadow: Color32::from_black_alpha(140), // derived
    close_hover_bg: rgb(0xE81123),
    close_hover_fg: rgb(0xFFFFFF),

    button_bg: rgb(0x333333),              // axaml NativeButtonBackground
    button_border: rgb(0x9B9B9B),          // axaml NativeButtonBorder
    button_hover_bg: rgb(0x454545),        // axaml NativeButtonPointerOverBackground
    button_hover_border: rgb(0x919191),    // axaml NativeButtonPointerOverBorder
    button_pressed_bg: rgb(0x666666),      // axaml NativeButtonPressedBackground
    button_pressed_border: rgb(0xA0A0A0),  // axaml NativeButtonPressedBorder
    button_disabled_bg: rgb(0x333333),     // axaml NativeButtonDisabledBackground
    button_disabled_border: rgb(0x373737), // axaml NativeButtonDisabledBorder
    // axaml DisabledForeground; NativeButtonDisabledForeground #CCCCCC looks enabled in menus.
    button_disabled_text: rgb(0x969696),

    menu_popup_bg: rgb(0x2F2F2F),        // axaml MenuRenderedBackground
    menu_popup_border: rgb(0x6B6B6B),    // axaml MenuRenderedBorder
    menu_selected_bg: rgb(0x2F4159),     // axaml NativeMenuSelectedBackground
    menu_selected_border: rgb(0x2864B4), // axaml NativeMenuSelectedBorder
    toolbar_hover_bg: rgb(0x2F4159),     // axaml NativeToolStripButtonSelected
    toolbar_hover_border: rgb(0x2864B4), // axaml NativeToolStripButtonBorder
    toolbar_pressed_bg: rgb(0x2D4B73),   // axaml NativeToolStripButtonPressed
    toolbar_checked_bg: rgb(0x2E3F56),   // axaml MenuCheckBackground
    toolbar_separator: rgb(0x404040),    // axaml ToolStripSeparatorDark
    menu_open_top: rgb(0x2E2E2E),        // axaml NativeMenuOpenBackground
    menu_open_bottom: rgb(0x292929),     // axaml NativeMenuOpenBackground
    menu_open_border: rgb(0x6B6B6B),     // axaml NativeMenuOpenBorder

    scrollbar_track: rgb(0x171717), // axaml NativeScrollBarBackground
    scrollbar_thumb: rgb(0x4D4D4D), // derived, the Windows dark scroll bar
    scrollbar_thumb_hover: rgb(0x6E6E6E), // derived
    scrollbar_thumb_active: rgb(0x959595), // axaml NativeScrollBarThumb

    tab_unselected_bg: rgb(0x202020), // axaml BrowseTabUnselectedBackground
    tab_selected_bg: rgb(0x323232),   // axaml BrowseTabSelectedBackground
    tab_border: rgb(0x3B3B3B),        // axaml NativeTabBorder
    // The window colour 4 % darker, as the light value (`AvaloniaThemeResources.cs:127`).
    commit_message_bg: rgb(0x282828),

    tree_selection_bg: rgb(0x626262), // axaml NativeTreeSelectionBackground
    tree_selection_border: rgb(0x60CDFF), // axaml NativeTreeSelectionBorder
    // axaml NativeListSelectionBackground; the tree's inactive #333333 is invisible on #323232.
    tree_selection_inactive_bg: rgb(0x28445B),
    tree_selection_inactive_border: rgb(0x426778), // axaml NativeTreeSelectionCorner
    tree_chevron: rgb(0xA0A0A0),                   // derived
    tree_search_bg: rgb(0x50503C),                 // axaml NativeTreeSearchBackground
    search_border: rgb(0x4A4A4A),                  // axaml ControlBorder
    search_border_hover: rgb(0x2864B4),            // `Highlight` of dark.css
    search_border_focus: rgb(0x60CDFF), // as `focus_border`: GE's dark `HotTrack` is too faint
    // `CollapseAll.png` under GE's lightness adaptation.
    collapse_all_fg: rgb(0xBFBFBF),
    // derived: FileStatusSelectionDecoration #969696 is 2:1 on the selection.
    file_selected_decoration: rgb(0xE4E4E4),

    grid_row_selected: rgb(0x2864B4), // axaml DataGridViewSelectionBackground
    grid_row_selected_text: rgb(0xFFFFFF), // axaml RevisionSelectedSubject
    // derived: RevisionSelectedBody #AAAA96 is 2.5:1.
    grid_row_selected_body_text: rgb(0xE6E6D2),
    // axaml NativeListSelectionBackground. css InactiveSelectionHighlight #436689 leaves the
    // remote branch, tag and grayed text below 4.5:1.
    grid_row_selected_inactive: rgb(0x28445B),
    grid_row_alt: rgb(0x373737),           // axaml RevisionAlternatingRow
    grid_row_authored: rgb(0x393920),      // css AuthoredHighlight
    grid_row_hover: rgb(0x2F4159),         // axaml ToolStripPointerOverBackground
    grid_text_non_relative: rgb(0xC0C0C0), // axaml RevisionNonRelativeSubject
    // derived: RevisionNonRelativeBody #828282 is 3.1:1.
    grid_body_text_non_relative: rgb(0xA0A0A0),
    text_selection_bg: rgb(0x00009B), // css Selection

    // css GraphBranch1..7
    lanes: [
        rgb(0xDB5B93),
        rgb(0x6FA7D4),
        rgb(0x1DA31B),
        rgb(0x8A67CF),
        rgb(0xC02A22),
        rgb(0x17AA8F),
        rgb(0xCA9B0D),
    ],
    graph_non_relative: rgb(0x707070), // css GraphNonRelativeBranch

    ref_local_branch: rgb(0x7FE28A),  // css Branch
    ref_remote_branch: rgb(0xFD9797), // css RemoteBranch
    ref_tag: rgb(0x40BAF7),           // css Tag
    ref_other: rgb(0xCFB3B3),         // css OtherTag
    ref_label_bg: rgb(0x202020),      // axaml RefLabelBackground

    diff_added_bg: rgb(0x076641),      // css AnsiTerminalGreenBackNormal
    diff_added_dim_bg: rgb(0x274439),  // axaml DiffAddedDim
    diff_added_word_bg: rgb(0x0D7A4E), // css AnsiTerminalGreenBackBold
    diff_added_fg: rgb(0x0DBC79),      // css AnsiTerminalGreenForeNormal
    diff_removed_bg: rgb(0x6E1919),    // css AnsiTerminalRedBackNormal
    diff_removed_dim_bg: rgb(0x453030), // axaml DiffRemovedDim
    diff_removed_word_bg: rgb(0x8A2C2C), // css AnsiTerminalRedBackBold
    // derived: AnsiTerminalRedForeNormal #CD3131 is 2.5:1.
    diff_removed_fg: rgb(0xFF7B7B),
    // Deviates from `DiffSection` #5F5E5E (dark.css:66), which shows as a grey block in the gutter
    // at each hunk header, where the light theme's section is all but invisible.
    diff_section_bg: rgb(0x3A3A3A),
    diff_hunk_header_fg: rgb(0x11A8CD), // css AnsiTerminalCyanForeNormal
    diff_hunk_header_bg: rgb(0x323232), // axaml DiffEditorBackground
    gutter_bg: rgb(0x252526),           // axaml DiffLineNumberBackground
    line_number_fg: rgb(0xAAAAAA),      // axaml DiffLineNumber
    line_number_selected_fg: rgb(0xFFFFFF), // axaml DiffLineNumberSelected
    // derived: #AAAAAA is 3:1 on the added background.
    line_number_changed_fg: rgb(0xD4D4D4),
    blame_author_fg: rgb(0xB8B8B8),    // axaml BlameAuthor
    blame_highlight_bg: rgb(0x414141), // axaml BlameHighlight
    // axaml BlameAge0..6
    blame_age: [
        rgb(0x263A2C),
        rgb(0x315B3C),
        rgb(0x347A47),
        rgb(0x2F9952),
        rgb(0x29B35B),
        rgb(0x46CA70),
        rgb(0x78E391),
    ],
    status_added: rgb(0x0DBC79),       // derived, as diff_added_fg
    status_modified: rgb(0xE5E510),    // derived, css AnsiTerminalYellowForeNormal
    status_removed: rgb(0xFF7070),     // derived
    status_renamed: rgb(0xBD7CFF),     // as the light value
    merge_conflicts_bg: rgb(0x701212), // axaml MergeConflictsBackground
    merge_conflicts_fg: rgb(0xFFFFFF), // axaml MergeConflictsForeground
    reset_soft_bg: rgb(0x63BE63),      // axaml ResetSoft
    reset_mixed_bg: rgb(0xBEBE63),     // axaml ResetMixed
    reset_hard_bg: rgb(0xBE6363),      // axaml ResetHard
    reset_mode_fg: rgb(0x000000),
    notice_bg: rgb(0x1F4E79), // GE keeps `LightSkyBlue`, which glares on the dark theme
    notice_fg: rgb(0xFFFFFF),
    notice_conflict_bg: rgb(0x8A5A00), // derived
    notice_conflict_fg: rgb(0xFFFFFF),

    dash_logo_bg: rgb(0x252525), // `Dashboard.axaml:20`
    dash_logo_fg: rgb(0xFFFFFF),
    dash_start_bg: rgb(0x303030),      // `Dashboard.axaml:21`
    dash_contribute_bg: rgb(0x383838), // `Dashboard.axaml:22`
    dash_link_text: rgb(0xF0F0F0),     // `DashboardTheme.cs:30` (`WindowText`)
    dash_link_hover: rgb(0xDAA520),    // `DashboardTheme.cs:32` (Goldenrod)
    // derived: `GrayText` #969696 is 4:1.
    dash_caption: rgb(0xADADAD),
    // derived: the heading blue #003399 is not themed by GE and unreadable; LightSkyBlue as links.
    dash_heading: rgb(0x87CEFA),
    dash_row_hover_bg: rgb(0x202020), // `UserRepositoriesList.axaml:16`
    // derived: GE leaves the native search box light in a dark theme.
    dash_search_rim: rgb(0x4A4A4A),
    dash_search_inner_rim: rgb(0x2E2E2E),
    dash_search_underline: rgb(0x969696),
    dash_search_underline_focus: rgb(0x60CDFF),
    chart: [
        rgb(0xF05050),
        rgb(0xE5E510),
        rgb(0x3A9BFF),
        rgb(0x8FDC8F),
        rgb(0xFF8A60),
        rgb(0xDAA520),
        rgb(0x9ACD32),
        rgb(0xA585E8),
        rgb(0xB8B8B8),
        rgb(0xD9806F),
        rgb(0xF0AFBB),
        rgb(0x7E90F0),
        rgb(0xC878D4),
    ],
    author_text: rgb(0x101010),
};

thread_local! {
    /// The theme of the pass being drawn. Per thread, not global: all viewports of an app are
    /// drawn on one thread, and tests that run in parallel do not disturb each other.
    static ACTIVE: Cell<Theme> = const { Cell::new(Theme::Light) };
}

/// The palette of the active theme: that of the last [`apply`] or egui pass on this thread.
pub fn palette() -> &'static Palette {
    Palette::of(ACTIVE.get())
}

impl Palette {
    /// The palette of `theme`.
    pub const fn of(theme: Theme) -> &'static Palette {
        match theme {
            Theme::Light => &LIGHT,
            Theme::Dark => &DARK,
        }
    }
}

/// The tint of an icon: none, or faded when it is disabled.
pub fn icon_tint(enabled: bool) -> Color32 {
    if enabled {
        Color32::WHITE
    } else if palette().dark {
        // At the light theme's alpha a disabled icon all but vanishes on the dark background.
        Color32::from_white_alpha(150)
    } else {
        Color32::from_white_alpha(90)
    }
}

/// WCAG relative luminance.
fn luminance(c: Color32) -> f32 {
    let linear = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}

/// Linear interpolation in sRGB, `amount` 0 gives `from`, 1 gives `to`. Matches
/// `ColorHelper.Lerp` (`GitExtUtils/GitUI/Theming/ColorHelper.cs:285`), which the ref label
/// renderer uses to derive fills, outlines and text colours.
pub fn lerp(from: Color32, to: Color32, amount: f32) -> Color32 {
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount).round() as u8;
    Color32::from_rgb(
        mix(from.r(), to.r()),
        mix(from.g(), to.g()),
        mix(from.b(), to.b()),
    )
}

fn widget(bg: Color32, stroke: Color32, fg: Color32, expansion: f32) -> WidgetVisuals {
    WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: bg,
        bg_stroke: Stroke::new(1.0, stroke),
        corner_radius: CornerRadius::ZERO,
        fg_stroke: Stroke::new(1.0, fg),
        expansion,
    }
}

/// Install the Git Extensions look into the egui context and switch it to `theme`: overwrites
/// both of egui's [`Style`]s (visuals, spacing, text styles, scrollbars, menus) and sets the theme
/// preference, which all viewports share and which the window decorations follow.
///
/// Call at start-up (after [`crate::fonts::install`]) and to switch. Windows that are already open
/// take the theme with their next frame, so request a repaint of each.
pub fn apply(ctx: &Context, theme: Theme) {
    for of in [Theme::Light, Theme::Dark] {
        ctx.style_mut_of(of, |style| style_palette(style, Palette::of(of)));
    }
    ctx.set_theme(ThemePreference::from(theme));
    ACTIVE.set(theme);
    let registered = Id::unique("gitext_ui::theme");
    if !ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(registered), true)) {
        // Every pass of every viewport draws with the palette of its own context.
        ctx.replace_widget_theme::<TextEditStyle>(GeTheme(DefaultStyle));
        ctx.replace_widget_theme::<CheckboxStyle>(GeTheme(DefaultStyle));
        ctx.on_begin_pass(
            "gitext_ui::theme",
            std::sync::Arc::new(|ui| {
                ACTIVE.set(ui.ctx().theme());
                style_focus(ui);
            }),
        );
    }
}

/// egui's widget styles with the two borders that its [`egui::Visuals`] have no colour of their
/// own for.
struct GeTheme(DefaultStyle);

impl StyleProvider<TextEditStyle> for GeTheme {
    /// egui outlines a focused text field with `selection.stroke`, which is also the colour of
    /// the selected text: white on a light field.
    fn style(&mut self, args: &StyleArgs<'_>) -> TextEditStyle {
        let mut style: TextEditStyle = self.0.style(args);
        if args.state == WidgetState::Active && !args.classes.has_class(&TextEdit::CLASS_READ_ONLY)
        {
            let p = Palette::of(theme_of(args));
            style.atom_layout.frame.stroke.color = p.focus_border;
        }
        style
    }
}

impl StyleProvider<CheckboxStyle> for GeTheme {
    /// The border of a button is too faint for a box of 13 px.
    fn style(&mut self, args: &StyleArgs<'_>) -> CheckboxStyle {
        let mut style: CheckboxStyle = self.0.style(args);
        if matches!(
            args.state,
            WidgetState::Inactive | WidgetState::Noninteractive
        ) {
            style.checkbox_frame.stroke.color = Palette::of(theme_of(args)).toggle_border;
        }
        style
    }
}

fn theme_of(args: &StyleArgs<'_>) -> Theme {
    if args.style.visuals.dark_mode {
        Theme::Dark
    } else {
        Theme::Light
    }
}

/// egui draws a focused widget like a pressed one (`widgets.active`). The pressed fill makes
/// the focused default button of a dialog look held down, so while no mouse button is down
/// `active` is the idle look with a border in the focus colour
/// (`Button.gitextensions-native-dialog-action:focus`, axaml:2293). Menus keep egui's look: there
/// the fill of `active` is what shows the focused item.
fn style_focus(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let theme = ctx.theme();
    let p = Palette::of(theme);
    let pressed = ctx.input(|i| i.pointer.any_down()) || Popup::is_any_open(&ctx);
    let active = if pressed {
        widget(p.button_pressed_bg, p.button_pressed_border, p.text, 0.0)
    } else {
        widget(p.button_bg, p.focus_border, p.text, 0.0)
    };
    if ctx.style_of(theme).visuals.widgets.active != active {
        ctx.style_mut_of(theme, |style| style.visuals.widgets.active = active);
    }
    // The root `Ui` of this pass already has its style.
    if ui.visuals().widgets.active != active {
        ui.visuals_mut().widgets.active = active;
    }
}

/// Mutate a [`Style`] into the Git Extensions look with the colours `p`.
fn style_palette(style: &mut Style, p: &Palette) {
    // Text styles: GE uses one size for everything except tiny labels.
    let ui = metrics::UI_FONT_SIZE;
    style.text_styles = [
        (
            TextStyle::Small,
            FontId::new(ui - 2.0, FontFamily::Proportional),
        ),
        (TextStyle::Body, FontId::new(ui, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(ui, FontFamily::Proportional)),
        (
            TextStyle::Heading,
            FontId::new(ui + 4.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(metrics::MONO_FONT_SIZE, FontFamily::Monospace),
        ),
    ]
    .into();

    // Spacing: GE is compact (WinForms 3 px control margins, 23 px inputs, 25 px buttons).
    let spacing = &mut style.spacing;
    spacing.item_spacing = Vec2::new(6.0, 3.0);
    spacing.button_padding = Vec2::new(6.0, 2.0);
    spacing.window_margin = Margin::same(8);
    spacing.menu_margin = Margin::symmetric(2, 2);
    spacing.interact_size = Vec2::new(23.0, metrics::TEXT_BOX_HEIGHT - 3.0);
    spacing.indent = 14.0; // FileStatusList tree indent (axaml:30 notes the 14 DIP override)
    spacing.icon_width = 13.0;
    spacing.icon_width_inner = 7.0;
    spacing.icon_spacing = 4.0;
    spacing.combo_width = 100.0;
    spacing.text_edit_width = 200.0;
    spacing.tooltip_width = 400.0;
    spacing.menu_width = 150.0;
    spacing.menu_spacing = 0.0;
    // Scroll bars: always visible and fully opaque (`AllowAutoHide=False`, axaml:2941-2947), 17
    // px wide, and no fade-out gradient at the edge of a scroll area (GE has none). The track and
    // thumb colours cannot be set here: egui paints the thumb with `widgets.inactive.bg_fill`
    // and the track with `extreme_bg_color`, so see `widgets::scroll_area`.
    spacing.scroll = ScrollStyle {
        floating: false,
        content_margin: Margin::ZERO,
        bar_width: metrics::SCROLL_BAR_WIDTH,
        handle_min_length: 24.0,
        bar_inner_margin: 0.0,
        bar_outer_margin: 0.0,
        dormant_background_opacity: 1.0,
        active_background_opacity: 1.0,
        interact_background_opacity: 1.0,
        dormant_handle_opacity: 1.0,
        active_handle_opacity: 1.0,
        interact_handle_opacity: 1.0,
        fade: ScrollFadeStyle {
            strength: 0.0,
            ..ScrollFadeStyle::default()
        },
        ..ScrollStyle::solid()
    };

    style.interaction.tooltip_delay = 0.5;
    style.interaction.resize_grab_radius_side = metrics::SPLITTER_WIDTH / 2.0;
    style.animation_time = 0.05;

    let v = &mut style.visuals;
    v.dark_mode = p.dark;
    v.override_text_color = None;
    v.weak_text_color = Some(p.text_muted);
    v.hyperlink_color = p.link;
    v.faint_bg_color = p.grid_row_alt;
    v.extreme_bg_color = p.input_bg; // text edits, scroll area backgrounds
    v.text_edit_bg_color = Some(p.input_bg);
    v.code.bg_color = p.control_bg;
    v.warn_fg_color = p.warn_fg;
    v.error_fg_color = p.error_fg;
    v.panel_fill = p.window_bg;
    v.window_fill = p.window_bg;
    v.window_stroke = Stroke::new(1.0, p.menu_popup_border);
    v.window_corner_radius = CornerRadius::ZERO;
    v.menu_corner_radius = CornerRadius::ZERO;
    v.window_shadow = Shadow {
        offset: [2, 3],
        blur: 6,
        spread: 0,
        color: p.popup_shadow,
    };
    v.popup_shadow = v.window_shadow;
    v.window_highlight_topmost = false;
    v.button_frame = true;
    v.collapsing_header_frame = false;
    v.indent_has_left_vline = false;
    v.slider_trailing_fill = true;
    v.disabled_alpha = 0.5;

    // Selection (text selection and selected list items): system highlight.
    v.selection.bg_fill = p.accent;
    v.selection.stroke = Stroke::new(1.0, p.text_on_selection);

    // Widgets. Idle frames are quiet, hover turns light blue with a blue frame (axaml:421-426).
    let w = &mut v.widgets;
    w.noninteractive = widget(p.window_bg, p.border, p.text, 0.0);
    w.noninteractive.bg_stroke = Stroke::new(metrics::SECTION_BORDER_WIDTH, p.border);
    w.inactive = widget(p.button_bg, p.button_border, p.text, 0.0);
    w.hovered = widget(p.button_hover_bg, p.button_hover_border, p.text, 0.0);
    w.active = widget(p.button_pressed_bg, p.button_pressed_border, p.text, 0.0);
    w.open = widget(p.menu_popup_bg, p.menu_popup_border, p.text, 0.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_colors_wrap_around() {
        for p in [&LIGHT, &DARK] {
            for slot in 0..3 * LANE_COLOR_COUNT {
                assert_eq!(p.lane(slot), p.lanes[slot % LANE_COLOR_COUNT]);
            }
        }
        assert_eq!(lane_color(1), rgb(0x78B4E6));
    }

    #[test]
    fn lerp_matches_color_helper() {
        let white = rgb(0xFFFFFF);
        assert_eq!(lerp(rgb(0x008000), white, 0.0), rgb(0x008000));
        assert_eq!(lerp(rgb(0x008000), white, 1.0), white);
        // 0.5 between #008000 and white.
        assert_eq!(lerp(rgb(0x008000), white, 0.5), rgb(0x80C080));
    }

    #[test]
    fn ref_kinds_use_ge_colors() {
        let p = palette();
        assert_eq!(p.ref_color(RefKind::LocalBranch), rgb(0x008000));
        assert_eq!(p.ref_color(RefKind::Head), rgb(0x008000));
        assert_eq!(p.ref_color(RefKind::RemoteBranch), rgb(0x8B0009));
        assert_eq!(p.ref_color(RefKind::Tag), rgb(0x00008B));
        assert_eq!(p.ref_color(RefKind::Stash), rgb(0x808080));
    }

    #[test]
    fn grid_row_height_follows_csharp_formula() {
        assert_eq!(metrics::grid_row_height(16.0), 25.0);
        assert_eq!(metrics::grid_row_height(15.6), 24.0);
        // 12 px Selawik measures 16 px in GDI terms, which makes the 25 px row.
        assert_eq!(metrics::text_line_height(metrics::UI_FONT_SIZE), 16.0);
        assert_eq!(
            metrics::grid_row_height(metrics::text_line_height(metrics::UI_FONT_SIZE)),
            25.0
        );
        assert_eq!(
            metrics::DEFAULT_GRID_ROW_HEIGHT,
            metrics::grid_row_height(16.0)
        );
    }

    #[test]
    fn scroll_bars_are_always_visible_and_do_not_fade() {
        let ctx = Context::default();
        apply(&ctx, Theme::Light);
        let scroll = ctx.global_style().spacing.scroll;
        assert!(!scroll.floating);
        assert_eq!(scroll.bar_width, 17.0);
        assert_eq!(scroll.fade.strength, 0.0);
        for opacity in [
            scroll.dormant_background_opacity,
            scroll.active_background_opacity,
            scroll.interact_background_opacity,
            scroll.dormant_handle_opacity,
            scroll.active_handle_opacity,
            scroll.interact_handle_opacity,
        ] {
            assert_eq!(opacity, 1.0);
        }
        // Thumb and track must be told apart.
        assert_ne!(palette().scrollbar_thumb, palette().scrollbar_track);
        assert_ne!(palette().scrollbar_thumb, palette().window_bg);
    }

    /// One frame of `ctx`, returning the background of the palette it drew with.
    fn drawn_with(ctx: &Context) -> Color32 {
        let mut bg = Color32::TRANSPARENT;
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| bg = palette().window_bg);
        out.textures_delta.clear();
        bg
    }

    #[test]
    fn apply_switches_every_pass_of_its_context_and_no_other() {
        let dark = Context::default();
        let light = Context::default();
        apply(&dark, Theme::Dark);
        assert_eq!(palette(), &DARK);
        apply(&light, Theme::Light);
        assert_eq!(palette(), &LIGHT);
        // The pass picks the palette of its context, whatever was drawn before.
        assert_eq!(drawn_with(&dark), DARK.window_bg);
        assert_eq!(drawn_with(&light), LIGHT.window_bg);
        let style = dark.global_style();
        assert!(style.visuals.dark_mode);
        assert_eq!(style.visuals.panel_fill, DARK.window_bg);
        assert_eq!(style.visuals.text_edit_bg_color, Some(DARK.input_bg));
        apply(&dark, Theme::Light);
        assert!(!dark.global_style().visuals.dark_mode);
        assert_eq!(drawn_with(&dark), LIGHT.window_bg);
    }

    /// A frame with a focused button after `events`: the fill and border it was painted with.
    fn focused_button(ctx: &Context, events: Vec<egui::Event>) -> (Color32, Color32) {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut rect = egui::Rect::NOTHING;
        let mut out = ctx.run_ui(input, |ui| {
            let button = ui.button("OK");
            button.request_focus();
            rect = button.rect;
        });
        out.textures_delta.clear();
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if rect.expand(1.0).contains_rect(r.rect) => {
                    Some((r.fill, r.stroke.color))
                }
                _ => None,
            })
            .expect("the button has a frame")
    }

    #[test]
    fn focused_button_looks_pressed_only_while_pressed() {
        let press = |pressed| egui::Event::PointerButton {
            pos: egui::pos2(500.0, 500.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for theme in [Theme::Dark, Theme::Light] {
            let ctx = Context::default();
            apply(&ctx, theme);
            focused_button(&ctx, vec![]);
            let p = Palette::of(theme);
            let pressed = (p.button_pressed_bg, p.button_pressed_border);
            let focused = (p.button_bg, p.focus_border);
            assert_eq!(focused_button(&ctx, vec![]), focused, "{theme:?}");
            focused_button(&ctx, vec![press(true)]);
            // The button lost the focus to the click elsewhere and takes it again.
            assert_eq!(focused_button(&ctx, vec![]), pressed, "{theme:?}");
            focused_button(&ctx, vec![press(false)]);
            assert_eq!(focused_button(&ctx, vec![]), focused, "{theme:?}");
        }
    }

    /// The stroke colour of the first frame painted around a widget of `add`, which has the
    /// focus if `focus`.
    fn border_of(ctx: &Context, focus: bool, add: fn(&mut Ui) -> egui::Response) -> Color32 {
        let mut rect = egui::Rect::NOTHING;
        let mut run = || {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let response = add(ui);
                if focus {
                    response.request_focus();
                }
                rect = response.rect;
            });
            out.textures_delta.clear();
            out.shapes
        };
        run();
        run()
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r)
                    if r.stroke.width > 0.0 && rect.expand(2.0).contains_rect(r.rect) =>
                {
                    Some(r.stroke.color)
                }
                _ => None,
            })
            .expect("the widget has a border")
    }

    #[test]
    fn focused_field_and_idle_check_box_have_their_own_borders() {
        for theme in [Theme::Light, Theme::Dark] {
            let ctx = Context::default();
            apply(&ctx, theme);
            let p = Palette::of(theme);
            let field = |ui: &mut Ui| ui.text_edit_singleline(&mut String::from("text"));
            assert_eq!(border_of(&ctx, true, field), p.focus_border, "{theme:?}");
            // The selected text keeps its colour.
            let style = ctx.style_of(theme);
            assert_eq!(style.visuals.selection.stroke.color, p.text_on_selection);
            let toggle = |ui: &mut Ui| ui.checkbox(&mut false, "");
            let ctx = Context::default();
            apply(&ctx, theme);
            assert_eq!(border_of(&ctx, false, toggle), p.toggle_border, "{theme:?}");
        }
    }

    #[test]
    fn another_thread_keeps_its_own_palette() {
        apply(&Context::default(), Theme::Dark);
        std::thread::spawn(|| assert_eq!(palette(), &LIGHT))
            .join()
            .unwrap();
        assert_eq!(palette(), &DARK);
    }

    #[test]
    fn apply_sets_light_ge_style() {
        let ctx = Context::default();
        apply(&ctx, Theme::Light);
        let style = ctx.global_style();
        assert!(!style.visuals.dark_mode);
        assert_eq!(style.visuals.panel_fill, palette().window_bg);
        assert_eq!(style.visuals.selection.bg_fill, palette().accent);
        assert_eq!(style.visuals.window_corner_radius, CornerRadius::ZERO);
        assert_eq!(
            style.text_styles[&TextStyle::Body].size,
            metrics::UI_FONT_SIZE
        );
    }

    /// The WCAG 2 contrast ratio of two opaque colours.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Every text/background pair the app draws (and those the palette declares): name, text,
    /// background and the least contrast.
    fn text_pairs(p: &Palette) -> Vec<(String, Color32, Color32, f32)> {
        macro_rules! pairs {
            ($min:literal: $($fg:ident on $($bg:ident)+;)+) => {
                [$($((
                    format!("{} on {}", stringify!($fg), stringify!($bg)),
                    p.$fg,
                    p.$bg,
                    $min as f32,
                ),)+)+]
            };
        }
        let mut all = Vec::from(pairs! { 4.5:
            text on window_bg panel_bg control_bg input_bg commit_message_bg tab_selected_bg
                tab_unselected_bg menu_popup_bg menu_selected_bg menu_open_top menu_open_bottom
                toolbar_hover_bg toolbar_pressed_bg toolbar_checked_bg button_bg button_hover_bg
                button_pressed_bg tree_selection_bg tree_selection_inactive_bg tree_search_bg
                grid_row_alt grid_row_authored grid_row_hover grid_row_selected_inactive
                text_selection_bg diff_added_bg diff_added_dim_bg diff_added_word_bg
                diff_removed_bg diff_removed_dim_bg diff_removed_word_bg blame_highlight_bg
                dialog_caption_bg;
            text_muted on window_bg panel_bg control_bg input_bg grid_row_alt dash_start_bg
                dash_contribute_bg tree_selection_inactive_bg;
            text_on_selection on accent;
            link on window_bg panel_bg control_bg;
            tooltip_text on tooltip_bg;
            tooltip_error on tooltip_bg;
            warn_fg on window_bg;
            error_fg on window_bg control_bg;
            build_success on window_bg panel_bg grid_row_alt grid_row_authored grid_row_hover
                grid_row_selected_inactive;
            build_failure on window_bg panel_bg grid_row_alt grid_row_authored grid_row_hover
                grid_row_selected_inactive;
            build_running on window_bg panel_bg grid_row_alt grid_row_authored grid_row_hover
                grid_row_selected_inactive;
            build_unstable on window_bg panel_bg grid_row_alt grid_row_authored grid_row_hover
                grid_row_selected_inactive;
            close_hover_fg on close_hover_bg;
            file_selected_decoration on grid_row_selected;
            grid_row_selected_text on grid_row_selected;
            grid_row_selected_body_text on grid_row_selected;
            grid_text_non_relative on panel_bg grid_row_alt grid_row_selected_inactive;
            grid_body_text_non_relative on panel_bg grid_row_alt;
            diff_added_fg on window_bg;
            diff_removed_fg on window_bg;
            diff_hunk_header_fg on diff_hunk_header_bg text_selection_bg;
            line_number_fg on gutter_bg;
            line_number_selected_fg on gutter_bg diff_added_bg diff_removed_bg;
            line_number_changed_fg on diff_added_bg diff_removed_bg;
            blame_author_fg on window_bg blame_highlight_bg;
            status_added on window_bg;
            status_modified on window_bg;
            status_removed on window_bg;
            status_renamed on window_bg;
            merge_conflicts_fg on merge_conflicts_bg;
            reset_mode_fg on reset_soft_bg reset_mixed_bg reset_hard_bg;
            notice_fg on notice_bg;
            notice_conflict_fg on notice_conflict_bg;
            dash_logo_fg on dash_logo_bg;
            dash_link_text on dash_start_bg dash_contribute_bg dash_row_hover_bg;
            dash_link_hover on dash_start_bg dash_contribute_bg;
            dash_caption on dash_contribute_bg;
            dash_heading on window_bg;
        });
        // Disabled text may be fainter.
        all.extend(pairs! { 3.0:
            button_disabled_text on window_bg control_bg menu_popup_bg button_disabled_bg;
        });
        // Ref labels: on every row background, and in their own capsule. A selected row of the
        // focused grid has the label colour behind the text.
        for kind in [
            RefKind::LocalBranch,
            RefKind::RemoteBranch,
            RefKind::Tag,
            RefKind::Other,
        ] {
            let text = p.ref_label_text(kind, false);
            for (row, bg) in [
                ("panel_bg", p.panel_bg),
                ("grid_row_alt", p.grid_row_alt),
                ("grid_row_authored", p.grid_row_authored),
                ("grid_row_hover", p.grid_row_hover),
                ("grid_row_selected_inactive", p.grid_row_selected_inactive),
                ("ref_label_bg", p.ref_label_bg),
            ] {
                all.push((format!("{kind:?} label on {row}"), text, bg, 4.5));
            }
            // The gradient of a filled capsule, as `widgets::paint_capsule` mixes it.
            let base = p.ref_color(kind);
            let top = lerp(base, p.ref_label_bg, 0.92);
            for (end, bg) in [("top", top), ("bottom", lerp(top, p.ref_label_bg, 0.9))] {
                let text = p.ref_label_text(kind, true);
                all.push((format!("{kind:?} filled label {end}"), text, bg, 4.5));
            }
        }
        all
    }

    /// Pairs of the light theme below the limit. The values are GE's and stay, but for the one
    /// whose comment says otherwise.
    const LIGHT_EXEMPT: &[&str] = &[
        "text_muted on dash_start_bg",
        "text_muted on tree_selection_inactive_bg",
        "text_on_selection on accent",
        "file_selected_decoration on grid_row_selected",
        "grid_row_selected_text on grid_row_selected",
        "grid_row_selected_body_text on grid_row_selected",
        "grid_text_non_relative on grid_row_selected_inactive",
        "grid_body_text_non_relative on panel_bg",
        "grid_body_text_non_relative on grid_row_alt",
        "error_fg on window_bg",
        "error_fg on control_bg",
        "warn_fg on window_bg",
        "diff_added_fg on window_bg",
        // Not GE's value: the hunk header was darkened only as far as white asks (#00857A), and
        // keeps that colour on a selected line, at 2.7:1.
        "diff_hunk_header_fg on text_selection_bg",
        "line_number_changed_fg on diff_removed_bg",
        "blame_author_fg on blame_highlight_bg",
        "status_removed on window_bg",
        "status_renamed on window_bg",
        "dash_logo_fg on dash_logo_bg",
        "dash_link_hover on dash_start_bg",
        "dash_link_hover on dash_contribute_bg",
        "button_disabled_text on window_bg",
        "button_disabled_text on control_bg",
        "button_disabled_text on menu_popup_bg",
        "button_disabled_text on button_disabled_bg",
        "Other filled label top",
        "Other filled label bottom",
    ];

    fn too_faint(p: &Palette) -> Vec<String> {
        text_pairs(p)
            .into_iter()
            .filter(|&(_, fg, bg, min)| contrast(fg, bg) < min)
            .map(|(name, fg, bg, min)| {
                format!("{name}: {:.2} < {min} ({fg:?} on {bg:?})", contrast(fg, bg))
            })
            .collect()
    }

    /// The impact graph's blocks: every author colour can be told from the window and takes
    /// the numbers inside; the dark theme's pie slices can be told from the window (the light
    /// ones are GE's, and the slices have an outline).
    #[test]
    fn chart_colours_have_enough_contrast() {
        for p in [&LIGHT, &DARK] {
            for hash in 0..360 {
                let colour = p.author(hash);
                assert!(contrast(p.author_text, colour) >= 4.5, "{hash} {colour:?}");
                assert!(contrast(colour, p.window_bg) >= 3.0, "{hash} {colour:?}");
            }
        }
        for colour in DARK.chart {
            assert!(contrast(colour, DARK.window_bg) >= 3.0, "{colour:?}");
        }
    }

    /// Darker than GE's, down to what the darkest of these rows asks. Only the light theme: no
    /// UI code draws these two yet, and dark "added" is 4.2:1 on a hovered row.
    #[test]
    fn light_status_colours_can_be_read_on_every_row() {
        let p = &LIGHT;
        for colour in [p.status_added, p.status_modified] {
            for bg in [p.window_bg, p.grid_row_alt, p.grid_row_hover] {
                assert!(contrast(colour, bg) >= 4.5, "{colour:?} on {bg:?}");
            }
        }
    }

    #[test]
    fn dark_text_has_enough_contrast() {
        assert_eq!(too_faint(&DARK), Vec::<String>::new());
    }

    #[test]
    fn light_text_has_enough_contrast_but_for_ge_values() {
        let failed = too_faint(&LIGHT);
        let mut names: Vec<&str> = failed
            .iter()
            .map(|f| f.split(':').next().unwrap())
            .collect();
        names.sort_unstable();
        let mut exempt = LIGHT_EXEMPT.to_vec();
        exempt.sort_unstable();
        assert_eq!(names, exempt, "{failed:#?}");
    }
}
