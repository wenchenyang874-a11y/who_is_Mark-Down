using System.IO;
using WhoIsMarkdown.App.Services;
using Xunit;

namespace WhoIsMarkdown.App.Tests;

public sealed class ScrollSynchronizationTests
{
    [Fact]
    public void 预览滚动事件_保留源码行与首尾边界()
    {
        PreviewScrollChangedEventArgs eventArgs = new(
            ratio: 0.42,
            sourceLine: 123.75,
            atTop: false,
            atBottom: true);

        Assert.Equal(0.42, eventArgs.Ratio);
        Assert.Equal(123.75, eventArgs.SourceLine);
        Assert.False(eventArgs.AtTop);
        Assert.True(eventArgs.AtBottom);
    }

    [Fact]
    public void 自由滚动_双向使用源码行锚点而不是整页百分比()
    {
        string repositoryRoot = FindRepositoryRoot();
        string mainWindow = File.ReadAllText(Path.Combine(
            repositoryRoot,
            "src",
            "WhoIsMarkdown.App",
            "MainWindow.ScrollSync.cs"));
        string previewService = File.ReadAllText(Path.Combine(
            repositoryRoot,
            "src",
            "WhoIsMarkdown.App",
            "Services",
            "PreviewWebViewService.cs"));
        string navigation = File.ReadAllText(Path.Combine(
            repositoryRoot,
            "src",
            "WhoIsMarkdown.App",
            "Services",
            "SourceLineNavigationScript.cs"));

        Assert.Contains("GetDocumentLineByVisualTop", mainWindow, StringComparison.Ordinal);
        Assert.Contains("GetVisualTopByDocumentLine", mainWindow, StringComparison.Ordinal);
        Assert.Contains("expectedProgrammaticEditorOffset", mainWindow, StringComparison.Ordinal);
        Assert.Contains("IsProgrammaticEditorScrollEcho", mainWindow, StringComparison.Ordinal);
        Assert.Contains("suppressAllEditorScrollUntilTick", mainWindow, StringComparison.Ordinal);
        Assert.Contains("ProgrammaticEditorOffsetTolerance", mainWindow, StringComparison.Ordinal);
        Assert.Contains("Math.Abs(Editor.VerticalOffset - expected) <= ProgrammaticEditorOffsetTolerance",
            mainWindow,
            StringComparison.Ordinal);
        Assert.Contains("ScrollSourceLineToViewportAsync", mainWindow, StringComparison.Ordinal);
        Assert.Contains("ScrollSourceLineToViewportAsync", previewService, StringComparison.Ordinal);
        Assert.Contains("sourceLine: source?.line ?? null", previewService, StringComparison.Ordinal);
        Assert.Contains("atTop:", previewService, StringComparison.Ordinal);
        Assert.Contains("atBottom:", previewService, StringComparison.Ordinal);
        Assert.Contains("viewportPosition(viewportRatio)", navigation, StringComparison.Ordinal);
        Assert.Contains("scrollLineToViewport(line, viewportRatio)", navigation, StringComparison.Ordinal);
        Assert.Contains("before.line + (after.line - before.line) * fraction", navigation,
            StringComparison.Ordinal);
    }

    private static string FindRepositoryRoot()
    {
        DirectoryInfo? directory = new(AppContext.BaseDirectory);
        while (directory is not null)
        {
            if (File.Exists(Path.Combine(directory.FullName, "WhoIsMarkdown.sln")))
            {
                return directory.FullName;
            }

            directory = directory.Parent;
        }

        throw new DirectoryNotFoundException("Could not locate the repository root.");
    }
}
