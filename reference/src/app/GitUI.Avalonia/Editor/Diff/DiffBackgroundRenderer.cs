using Avalonia.Controls;
using Avalonia.Media;
using AvaloniaEdit.Document;
using AvaloniaEdit.Rendering;
using GitExtUtils.GitUI.Theming;
using GitUI.Compat;
using GitUI.Theming;
using MediaColor = Avalonia.Media.Color;

namespace GitUI.Editor.Diff;

internal sealed class DiffBackgroundRenderer : IBackgroundRenderer
{
    private readonly Control _owner;
    private DiffHighlightService? _highlightService;

    public DiffBackgroundRenderer(Control owner)
    {
        _owner = owner;
    }

    public KnownLayer Layer => KnownLayer.Background;

    public void SetHighlightService(DiffHighlightService? highlightService)
    {
        _highlightService = highlightService;
    }

    public void Draw(TextView textView, DrawingContext drawingContext)
    {
        DiffHighlightService? service = _highlightService;
        if (service is null || !textView.VisualLinesValid)
        {
            return;
        }

        if (service.UseBackgroundColoring)
        {
            foreach (DiffTextMarker marker in service.TextMarkers)
            {
                IBrush brush = marker.BackColor is System.Drawing.Color backColor
                    ? new SolidColorBrush(AvaloniaThemeResources.ToMediaColor(backColor))
                    : GetMarkerBrush(marker.Kind);
                DrawSegment(textView, drawingContext, marker.Offset, marker.Length, brush, extendToFullWidth: true);
            }

            foreach (DiffInlineMarker marker in service.InlineMarkers)
            {
                IBrush dimBrush = marker.IsRemoved
                    ? GetBrush("GitExtensionsDiffRemovedDimBrush", GetDimmedAppColor(AppColor.AnsiTerminalRedBackNormal, count: 2))
                    : GetBrush("GitExtensionsDiffAddedDimBrush", GetDimmedAppColor(AppColor.AnsiTerminalGreenBackNormal, count: 2));
                DrawSegment(textView, drawingContext, marker.Offset, marker.Length, dimBrush, extendToFullWidth: false);
            }
        }
    }

    private IBrush GetMarkerBrush(DiffMarkerKind kind)
        => kind switch
        {
            DiffMarkerKind.Removed => GetBrush("GitExtensionsDiffRemovedBrush", GetAppColor(AppColor.AnsiTerminalRedBackNormal)),
            DiffMarkerKind.Added => GetBrush("GitExtensionsDiffAddedBrush", GetAppColor(AppColor.AnsiTerminalGreenBackNormal)),
            DiffMarkerKind.MovedRemoved => GetBrush("GitExtensionsDiffMovedRemovedBrush", GetAppColor(AppColor.AnsiTerminalMagentaBackNormal)),
            DiffMarkerKind.MovedAdded => GetBrush("GitExtensionsDiffMovedAddedBrush", GetAppColor(AppColor.AnsiTerminalBlueBackNormal)),
            _ => Brushes.Transparent,
        };

    /// <summary>
    ///  Fills a segment's background. A marker that covers whole lines (added/removed lines, hunk headers)
    ///  runs to the right edge of the viewport so the colour spans the full row; markers on part of a line
    ///  (word-level highlights) stay on their text.
    /// </summary>
    private static void DrawSegment(TextView textView, DrawingContext context, int offset, int length, IBrush brush, bool extendToFullWidth)
    {
        if (length <= 0 || textView.Document is null || offset >= textView.Document.TextLength)
        {
            return;
        }

        SimpleSegment segment = new(offset, Math.Min(length, textView.Document.TextLength - offset));
        bool coversWholeLines = extendToFullWidth
            && textView.Document.GetLineByOffset(segment.Offset).Offset == segment.Offset
            && segment.EndOffset >= textView.Document.GetLineByOffset(segment.EndOffset).EndOffset;
        foreach (Avalonia.Rect rectangle in BackgroundGeometryBuilder.GetRectsForSegment(textView, segment))
        {
            // The builder stops at the end of the text, so widen the rectangle to the viewport ourselves.
            context.FillRectangle(brush, coversWholeLines && rectangle.Right < textView.Bounds.Width
                ? rectangle.WithWidth(textView.Bounds.Width - rectangle.X)
                : rectangle);
        }
    }

    private IBrush GetBrush(string key, MediaColor fallback) => DiffBrushes.Get(_owner, key, fallback);

    private static MediaColor GetAppColor(AppColor name)
        => AvaloniaThemeResources.ToMediaColor(AvaloniaThemeResources.ResolveAppColor(ThemeModule.Settings, name));

    private static MediaColor GetDimmedAppColor(AppColor name, int count)
    {
        System.Drawing.Color color = AvaloniaThemeResources.ResolveAppColor(ThemeModule.Settings, name);
        for (int index = 0; index < count; index++)
        {
            color = color.DimColor();
        }

        return AvaloniaThemeResources.ToMediaColor(color);
    }
}
