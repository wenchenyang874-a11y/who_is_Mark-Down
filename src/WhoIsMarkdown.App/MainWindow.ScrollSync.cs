using System.Windows.Threading;
using WhoIsMarkdown.App.Services;
using WhoIsMarkdown.Core.Settings;

namespace WhoIsMarkdown.App;

/// <summary>
/// Synchronizes editor and preview position. Caret moves use Markdig's source-line
/// anchors for semantic alignment; free scrolling interpolates between the same
/// anchors so headings, formulas, tables, and code blocks keep their source context.
/// </summary>
public partial class MainWindow
{
    private const int ProgrammaticPreviewScrollSuppressionMilliseconds = 250;
    private const int ProgrammaticEditorEchoSuppressionMilliseconds = 180;
    private const int ProgrammaticEditorExpectedOffsetMilliseconds = 300;
    private const double ProgrammaticEditorOffsetTolerance = 24;
    private const double ScrollSyncViewportRatio = 0.5;

    private readonly DispatcherTimer editorScrollSyncTimer = new()
    {
        Interval = TimeSpan.FromMilliseconds(35),
    };

    private bool applyingPreviewScrollToEditor;
    private bool applyingEditorScrollToPreview;
    private int pendingCaretSynchronizations;
    private long suppressPreviewScrollUntilTick;
    private long suppressAllEditorScrollUntilTick;
    private long suppressExpectedEditorOffsetUntilTick;
    private double? expectedProgrammaticEditorOffset;

    private void InitializeScrollSynchronization()
    {
        editorScrollSyncTimer.Tick += EditorScrollSyncTimer_Tick;
        Editor.TextArea.TextView.ScrollOffsetChanged += EditorTextView_ScrollOffsetChanged;
    }

    private void EditorTextView_ScrollOffsetChanged(object? sender, EventArgs eventArgs)
    {
        if (applyingPreviewScrollToEditor
            || IsProgrammaticEditorScrollEcho()
            || suppressEditorDrivenPreviewSyncUntilReady
            || workspaceViewMode is not WorkspaceViewMode.EditorAndPreview)
        {
            return;
        }

        editorScrollSyncTimer.Stop();
        editorScrollSyncTimer.Start();
    }

    private async void EditorScrollSyncTimer_Tick(object? sender, EventArgs eventArgs)
    {
        editorScrollSyncTimer.Stop();
        if (previewService is null
            || applyingPreviewScrollToEditor
            || IsProgrammaticEditorScrollEcho()
            || suppressEditorDrivenPreviewSyncUntilReady)
        {
            return;
        }

        double maximum = Math.Max(0, Editor.ExtentHeight - Editor.ViewportHeight);
        double ratio = maximum <= 0 ? 0 : Math.Clamp(Editor.VerticalOffset / maximum, 0, 1);
        applyingEditorScrollToPreview = true;
        SuppressPreviewScrollEcho();
        try
        {
            if (Editor.VerticalOffset <= 0.5)
            {
                await previewService.ScrollToRatioAsync(0);
            }
            else if (Editor.VerticalOffset >= maximum - 0.5)
            {
                await previewService.ScrollToRatioAsync(1);
            }
            else if (TryGetEditorCenterSourceLine(out int sourceLine))
            {
                await previewService.ScrollSourceLineToViewportAsync(
                    sourceLine,
                    ScrollSyncViewportRatio);
            }
            else
            {
                await previewService.ScrollToRatioAsync(ratio);
            }
        }
        catch (Exception exception) when (exception is InvalidOperationException or ObjectDisposedException)
        {
            UpdateStatus($"预览滚动同步失败：{exception.Message}");
        }
        finally
        {
            applyingEditorScrollToPreview = false;
        }
    }

    private void PreviewService_ScrollRatioChanged(
        object? sender,
        PreviewScrollChangedEventArgs eventArgs)
    {
        if (applyingEditorScrollToPreview || pendingCaretSynchronizations > 0
            || IsPreviewScrollEchoSuppressed()
            || workspaceViewMode is not WorkspaceViewMode.EditorAndPreview)
        {
            return;
        }

        double maximum = Math.Max(0, Editor.ExtentHeight - Editor.ViewportHeight);
        applyingPreviewScrollToEditor = true;
        try
        {
            if (eventArgs.AtTop)
            {
                ScrollEditorFromPreview(0);
            }
            else if (eventArgs.AtBottom)
            {
                ScrollEditorFromPreview(maximum);
            }
            else if (eventArgs.SourceLine is not { } sourceLine
                || !TryScrollEditorToSourceLine(sourceLine, ScrollSyncViewportRatio))
            {
                ScrollEditorFromPreview(maximum * eventArgs.Ratio);
            }
        }
        finally
        {
            applyingPreviewScrollToEditor = false;
        }
    }

    private bool TryGetEditorCenterSourceLine(out int zeroBasedLine)
    {
        zeroBasedLine = 0;
        if (Editor.Document.LineCount == 0 || Editor.ViewportHeight <= 0)
        {
            return false;
        }

        try
        {
            double visualCenter = Editor.VerticalOffset + Editor.ViewportHeight * ScrollSyncViewportRatio;
            zeroBasedLine = Math.Max(
                0,
                Editor.TextArea.TextView.GetDocumentLineByVisualTop(visualCenter).LineNumber - 1);
            return true;
        }
        catch (ICSharpCode.AvalonEdit.Rendering.VisualLinesInvalidException)
        {
            return false;
        }
    }

    private bool TryScrollEditorToSourceLine(double zeroBasedLine, double viewportRatio)
    {
        if (Editor.Document.LineCount == 0 || Editor.ViewportHeight <= 0)
        {
            return false;
        }

        int lineNumber = Math.Clamp((int)Math.Floor(zeroBasedLine) + 1, 1, Editor.Document.LineCount);
        double lineFraction = Math.Clamp(zeroBasedLine - (lineNumber - 1), 0, 1);
        try
        {
            double lineTop = Editor.TextArea.TextView.GetVisualTopByDocumentLine(lineNumber);
            double nextLineTop = lineNumber < Editor.Document.LineCount
                ? Editor.TextArea.TextView.GetVisualTopByDocumentLine(lineNumber + 1)
                : lineTop;
            double targetTop = lineTop + Math.Max(0, nextLineTop - lineTop) * lineFraction;
            double maximum = Math.Max(0, Editor.ExtentHeight - Editor.ViewportHeight);
            double offset = Math.Clamp(
                targetTop - Editor.ViewportHeight * viewportRatio,
                0,
                maximum);
            ScrollEditorFromPreview(offset);
            return true;
        }
        catch (ICSharpCode.AvalonEdit.Rendering.VisualLinesInvalidException)
        {
            return false;
        }
    }

    /// <summary>
    /// AvalonEdit can publish ScrollOffsetChanged after this method has returned.
    /// Record the exact offset so the delayed layout echo is ignored once, while a
    /// real user scroll that changes the offset can still start editor-to-preview sync.
    /// </summary>
    private void ScrollEditorFromPreview(double offset)
    {
        double maximum = Math.Max(0, Editor.ExtentHeight - Editor.ViewportHeight);
        double clamped = Math.Clamp(offset, 0, maximum);
        Editor.ScrollToVerticalOffset(clamped);
        expectedProgrammaticEditorOffset = Editor.VerticalOffset;
        long now = Environment.TickCount64;
        suppressAllEditorScrollUntilTick = now + ProgrammaticEditorEchoSuppressionMilliseconds;
        suppressExpectedEditorOffsetUntilTick = now + ProgrammaticEditorExpectedOffsetMilliseconds;
    }

    private bool IsProgrammaticEditorScrollEcho()
    {
        long now = Environment.TickCount64;
        if (now <= suppressAllEditorScrollUntilTick)
        {
            return true;
        }

        if (expectedProgrammaticEditorOffset is not { } expected)
        {
            return false;
        }

        if (now > suppressExpectedEditorOffsetUntilTick)
        {
            expectedProgrammaticEditorOffset = null;
            return false;
        }

        if (Math.Abs(Editor.VerticalOffset - expected) <= ProgrammaticEditorOffsetTolerance)
        {
            return true;
        }

        // The user scrolled away from the programmatic target; future changes are real.
        expectedProgrammaticEditorOffset = null;
        return false;
    }

    /// <summary>
    /// Bug fix: moving the caret scrolls only the preview, and only when its source
    /// anchor is outside the preview's 25%-75% comfort zone. WebView2 reports
    /// host-requested scrolling too, so the echo guard prevents that report from
    /// moving AvalonEdit after a simple mouse click.
    /// </summary>
    private async Task SynchronizePreviewToCaretAsync()
    {
        if (previewService is null || workspaceViewMode is WorkspaceViewMode.EditorOnly)
        {
            return;
        }

        SuppressPreviewScrollEcho();
        pendingCaretSynchronizations++;
        try
        {
            await previewService.EnsureSourceLineInComfortZoneAsync(Editor.TextArea.Caret.Line - 1);
        }
        catch (Exception exception) when (exception is InvalidOperationException or ObjectDisposedException
            or System.Runtime.InteropServices.COMException)
        {
            UpdateStatus($"预览定位失败：{exception.Message}");
        }
        catch (TimeoutException)
        {
            if (!windowClosed) UpdateStatus("预览定位等待超过 15 秒，底层脚本可能仍在执行。");
        }
        finally
        {
            pendingCaretSynchronizations--;
            SuppressPreviewScrollEcho();
        }
    }

    private void PreviewService_PreviewReady(object? sender, PreviewReadyEventArgs eventArgs)
    {
        if (!firstPreviewLogged)
        {
            firstPreviewLogged = true;
            DiagnosticLog.Current?.Mark(DiagnosticStage.StartupPreviewReady, diagnosticWindowId);
        }
        if (!eventArgs.SynchronizeToCaret)
        {
            // AvalonEdit can emit a delayed scroll-offset change after replacing
            // the one task marker. Keep that notification from overwriting the
            // preview scroll position restored by the DOM update.
            ReleaseTaskPreviewPositionSuppression();
            return;
        }

        _ = SynchronizePreviewToCaretAsync();
    }

    private void PreviewService_PreviewContentApplying(object? sender, EventArgs eventArgs)
    {
        // Background packaging may outlive the original scroll-echo interval.
        // Restart it immediately before a real DOM mutation, not before queuing.
        SuppressPreviewScrollEcho();
    }

    private void ReleaseTaskPreviewPositionSuppression()
    {
        editorScrollSyncTimer.Stop();
        suppressEditorDrivenPreviewSyncUntilReady = false;
    }

    private void SuppressPreviewScrollEcho()
    {
        suppressPreviewScrollUntilTick = Environment.TickCount64
            + ProgrammaticPreviewScrollSuppressionMilliseconds;
    }

    private bool IsPreviewScrollEchoSuppressed() =>
        Environment.TickCount64 <= suppressPreviewScrollUntilTick;

    private void DisposeScrollSynchronization()
    {
        editorScrollSyncTimer.Stop();
        editorScrollSyncTimer.Tick -= EditorScrollSyncTimer_Tick;
        Editor.TextArea.TextView.ScrollOffsetChanged -= EditorTextView_ScrollOffsetChanged;
    }
}
