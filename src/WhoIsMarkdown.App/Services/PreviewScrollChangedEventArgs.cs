namespace WhoIsMarkdown.App.Services;

public sealed class PreviewScrollChangedEventArgs(
    double ratio,
    double? sourceLine = null,
    bool atTop = false,
    bool atBottom = false) : EventArgs
{
    public double Ratio { get; } = Math.Clamp(ratio, 0, 1);

    /// <summary>
    /// Continuous zero-based source line at the preview viewport's midpoint.
    /// Null keeps the ratio fallback for pages without source anchors.
    /// </summary>
    public double? SourceLine { get; } = sourceLine is { } line && double.IsFinite(line)
        ? Math.Max(0, line)
        : null;

    public bool AtTop { get; } = atTop;

    public bool AtBottom { get; } = atBottom;
}
