using System.Security.Cryptography;

namespace WhoIsMarkdown.Core.Tests.Presentation;

public sealed class MathPresentationTests
{
    private const string ExpectedKatexHash =
        "E8D885505949F3A5F4ABDD5DD0D53696BD1371AD26FFBF4F310DCD77C8CDAE89";
    private const string ExpectedAutoRenderHash =
        "BB53EB953394531AAE36FDD537065C4244EB8542901A3CE914601D932675B8AC";
    private const string ExpectedStyleHash =
        "19095127357ED6D29FE0A63A6B000C913A89F7F1963B765DD3715E97C9852E75";

    [Fact]
    public void KaTeX运行库_固定摘要并作为离线资源打包()
    {
        string repositoryRoot = FindRepositoryRoot();
        string resourceRoot = Path.Combine(
            repositoryRoot,
            "src",
            "WhoIsMarkdown.App",
            "Resources",
            "KaTeX");
        string project = File.ReadAllText(Path.Combine(
            repositoryRoot,
            "src",
            "WhoIsMarkdown.App",
            "WhoIsMarkdown.App.csproj"));
        string notice = File.ReadAllText(Path.Combine(repositoryRoot, "THIRD-PARTY-NOTICES.md"));
        string attributes = File.ReadAllText(Path.Combine(repositoryRoot, ".gitattributes"));

        Assert.Equal(ExpectedKatexHash, Hash(Path.Combine(resourceRoot, "katex.min.js")));
        Assert.Equal(ExpectedAutoRenderHash, Hash(Path.Combine(resourceRoot, "auto-render.min.js")));
        Assert.Equal(ExpectedStyleHash, Hash(Path.Combine(resourceRoot, "katex.min.css")));
        Assert.Equal(60, Directory.GetFiles(Path.Combine(resourceRoot, "fonts")).Length);
        Assert.True(File.Exists(Path.Combine(resourceRoot, "LICENSE.txt")));
        Assert.Contains("Resources\\KaTeX\\katex.min.js", project, StringComparison.Ordinal);
        Assert.Contains("Resources\\KaTeX\\auto-render.min.js", project, StringComparison.Ordinal);
        Assert.Contains("Resources\\KaTeX\\fonts\\**\\*", project, StringComparison.Ordinal);
        Assert.Contains(
            "<Link>KaTeX\\fonts\\%(Filename)%(Extension)</Link>",
            project,
            StringComparison.Ordinal);
        Assert.Contains("KaTeX 0.16.22", notice, StringComparison.Ordinal);
        Assert.Contains("The MIT License", notice, StringComparison.Ordinal);
        Assert.Contains(ExpectedKatexHash, notice, StringComparison.Ordinal);
        Assert.Contains(
            "src/WhoIsMarkdown.App/Resources/KaTeX/** -text -whitespace",
            attributes,
            StringComparison.Ordinal);
    }

    [Fact]
    public void 公式预览_保持页面禁脚本并限制宿主渲染()
    {
        string repositoryRoot = FindRepositoryRoot();
        string script = File.ReadAllText(Path.Combine(
            repositoryRoot,
            "src",
            "WhoIsMarkdown.App",
            "Services",
            "FormulaPreviewScript.cs"));
        string service = File.ReadAllText(Path.Combine(
            repositoryRoot,
            "src",
            "WhoIsMarkdown.App",
            "Services",
            "PreviewWebViewService.cs"));
        string lifecycle = File.ReadAllText(Path.Combine(
            repositoryRoot,
            "src",
            "WhoIsMarkdown.App",
            "MainWindow.PreviewLifecycle.cs"));
        string pageBuilder = File.ReadAllText(Path.Combine(
            repositoryRoot,
            "src",
            "WhoIsMarkdown.Core",
            "Markdown",
            "PreviewDocumentBuilder.cs"));

        Assert.Contains("trust: false", script, StringComparison.Ordinal);
        Assert.Contains("throwOnError: false", script, StringComparison.Ordinal);
        Assert.Contains("maxExpand: 1000", script, StringComparison.Ordinal);
        Assert.Contains("ignoredTags", script, StringComparison.Ordinal);
        Assert.Contains("'pre', 'code'", script, StringComparison.Ordinal);
        Assert.Contains("wimd:preview-updated", script, StringComparison.Ordinal);
        Assert.Contains("whenIdle", script, StringComparison.Ordinal);
        Assert.Contains("url(https://{VirtualHost}/fonts/", script, StringComparison.Ordinal);
        Assert.Contains("script-src 'none'", pageBuilder, StringComparison.Ordinal);
        Assert.Contains("font-src data: https://wimd-fonts.invalid https://wimd-katex.invalid",
            pageBuilder, StringComparison.Ordinal);
        Assert.Contains("WaitForFormulaRenderingAsync", service, StringComparison.Ordinal);
        Assert.Contains("AddScriptToExecuteOnDocumentCreatedAsync", service, StringComparison.Ordinal);
        Assert.Contains("\"KaTeX\", \"katex.min.js\"", lifecycle, StringComparison.Ordinal);
        Assert.Contains("\"KaTeX\", \"auto-render.min.js\"", lifecycle, StringComparison.Ordinal);
        Assert.Contains("\"KaTeX\", \"katex.min.css\"", lifecycle, StringComparison.Ordinal);
    }

    private static string Hash(string path)
        => Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(path)));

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
