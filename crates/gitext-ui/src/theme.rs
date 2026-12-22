//! Git Extensions 6.x light theme for egui.
//!
//! Every value is taken from the C# Avalonia port. Paths are relative to
//! `src/app/GitUI.Avalonia/` unless they start with `src/` or `tests/`, and the line numbers refer to
//! the checkout this crate was ported from:
//!
//! * `Styles/GitExtensionsVisualParity.axaml`: light-theme brush table (lines 318-479), ref colours
//!   (493-500), `Button`/`CheckBox` styles (1005-1020, 2239-2246).
//! * `src/app/GitUI/Themes/invariant.css` (`Selection`, `GraphBranch1..7`, `Branch`, `Tag`, ...).
//! * `CommandsDialogs/FormBrowse.axaml` (toolbar, menu and layout metrics).
//! * `UserControls/RevisionGrid/*` (row height, ref label geometry).
//!
//! [`apply`] configures an [`egui::Context`]; [`palette`] gives the named colours the app needs
//! outside of egui's own widgets.

use egui::{
    Color32, Context, CornerRadius, FontFamily, FontId, Margin, Shadow, Stroke, Style, TextStyle,
    Theme, ThemePreference, Vec2,
    style::{ScrollFadeStyle, ScrollStyle, WidgetVisuals},
};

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

/// Named colours of the light theme.
///
/// All fields are plain [`Color32`]s so the struct can be copied around cheaply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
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
    /// Pane and section borders (`GitExtensionsSectionBorderBrush`, axaml:484).
    pub border: Color32,
    /// Border of inputs and buttons without hover (`GitExtensionsControlBorderBrush`, axaml:455).
    pub control_border: Color32,
    /// Tooltip background (`Info`, axaml:439) and text (axaml:440).
    pub tooltip_bg: Color32,
    pub tooltip_text: Color32,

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

    // --- blame
    /// Author/date text of the annotation margin (`GitExtensionsBlameAuthorBrush`, axaml:532).
    pub blame_author_fg: Color32,
    /// All lines of the commit under the pointer (`GitExtensionsBlameHighlightBrush`, axaml:531;
    /// `UserControls/BlameControl.axaml.cs:437-490`).
    pub blame_highlight_bg: Color32,

    /// File status colours (axaml:173-176).
    pub status_added: Color32,
    pub status_modified: Color32,
    pub status_removed: Color32,
    pub status_renamed: Color32,

    // --- commit dialog
    /// "There are unresolved merge conflicts" (`GitExtensionsMergeConflictsBackgroundBrush` and
    /// its foreground, `GitExtensionsVisualParity.axaml:489-490`).
    pub merge_conflicts_bg: Color32,
    pub merge_conflicts_fg: Color32,
}

/// The graph lane colours in slot order (`GraphBranch1`..`GraphBranch7` of `invariant.css:55-61`;
/// `GraphBranch8` is intentionally unset and so unused, as in
/// `UserControls/RevisionGrid/Graph/RevisionGraphLaneColor.cs:33-43`).
pub const LANE_COLORS: [Color32; 7] = [
    rgb(0xF064A0),
    rgb(0x78B4E6),
    rgb(0x24C221),
    rgb(0xA078F0),
    rgb(0xDD3228),
    rgb(0x1AC6A6),
    rgb(0xE7B00F),
];

/// Lane colour for a colour slot as produced by the graph crate. Slots wrap around the palette,
/// like `RevisionGraphLaneColor.GetColorForLane` (`Math.Abs(seed) % count`).
pub fn lane_color(slot: usize) -> Color32 {
    LANE_COLORS[slot % LANE_COLORS.len()]
}

/// Age markers of blame lines, oldest first (`GitExtensionsBlameAge0Brush`..`6`, axaml:533-539;
/// `UserControls/BlameControl.axaml.cs:734-747`).
pub const BLAME_AGE_COLORS: [Color32; 7] = [
    rgb(0xF7FCF5),
    rgb(0xC7E9C0),
    rgb(0xA1D99B),
    rgb(0x74C476),
    rgb(0x41AB5D),
    rgb(0x238B45),
    rgb(0x00441B),
];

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

    /// Lane colour for a graph colour slot, wrapping around.
    pub fn lane(&self, slot: usize) -> Color32 {
        lane_color(slot)
    }
}

/// The light palette.
pub const LIGHT: Palette = Palette {
    window_bg: rgb(0xFFFFFF),
    panel_bg: rgb(0xFFFFFF),
    control_bg: rgb(0xF0F0F0),
    text: rgb(0x000000),
    text_muted: rgb(0x6D6D6D),
    text_on_selection: rgb(0xFFFFFF),
    link: rgb(0x0066CC),
    accent: rgb(0x0078D7),
    border: rgb(0xE0E0E0),
    control_border: rgb(0xA0A0A0),
    tooltip_bg: rgb(0xFFFFE1),
    tooltip_text: rgb(0x000000),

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
    diff_hunk_header_fg: rgb(0x00A89A),
    diff_hunk_header_bg: rgb(0xFFFFFF),
    gutter_bg: rgb(0xEBEBEB),
    line_number_fg: rgb(0x666666),
    line_number_selected_fg: rgb(0x000000),
    blame_author_fg: rgb(0x666666),
    blame_highlight_bg: rgb(0xE3E3E3),
    status_added: rgb(0x00A800),
    status_modified: rgb(0xA8A800),
    status_removed: rgb(0xFF0000),
    status_renamed: rgb(0xBD7CFF),
    merge_conflicts_bg: rgb(0xE66363),
    merge_conflicts_fg: rgb(0x000000),
};

/// The palette in use (always [`LIGHT`]; this port has no dark theme).
pub const fn palette() -> &'static Palette {
    &LIGHT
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

/// Install the Git Extensions look into the egui context: forces the light theme and overwrites
/// its [`Style`] (visuals, spacing, text styles, scrollbars, menus).
///
/// Call once at start-up (after [`crate::fonts::install`]); calling again is harmless.
pub fn apply(ctx: &Context) {
    ctx.set_theme(ThemePreference::Light);
    ctx.style_mut_of(Theme::Light, style_light);
}

/// Mutate a [`Style`] into the Git Extensions light look.
pub fn style_light(style: &mut Style) {
    let p = palette();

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
    v.dark_mode = false;
    v.override_text_color = None;
    v.weak_text_color = Some(p.text_muted);
    v.hyperlink_color = p.link;
    v.faint_bg_color = p.grid_row_alt;
    v.extreme_bg_color = p.window_bg; // text edits, scroll area backgrounds
    v.text_edit_bg_color = Some(p.window_bg);
    v.code.bg_color = p.control_bg;
    v.warn_fg_color = rgb(0xA8A800);
    v.error_fg_color = rgb(0xFF0000);
    v.panel_fill = p.window_bg;
    v.window_fill = p.window_bg;
    v.window_stroke = Stroke::new(1.0, p.menu_popup_border);
    v.window_corner_radius = CornerRadius::ZERO;
    v.menu_corner_radius = CornerRadius::ZERO;
    v.window_shadow = Shadow {
        offset: [2, 3],
        blur: 6,
        spread: 0,
        color: Color32::from_black_alpha(48),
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
        let n = LANE_COLORS.len();
        assert_eq!(
            n, 7,
            "GraphBranch8 has no colour so the palette has 7 slots"
        );
        for slot in 0..3 * n {
            assert_eq!(lane_color(slot), LANE_COLORS[slot % n]);
        }
        assert_eq!(palette().lane(n), palette().lane(0));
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
        apply(&ctx);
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

    #[test]
    fn apply_sets_light_ge_style() {
        let ctx = Context::default();
        apply(&ctx);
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
}
