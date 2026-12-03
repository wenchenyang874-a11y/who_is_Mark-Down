using System.Net;
using System.Net.Http.Headers;
using System.Text;
using WhoIsMarkdown.Core.Images;
using WhoIsMarkdown.Core.Markdown;
using WhoIsMarkdown.Core.Settings;

namespace WhoIsMarkdown.Core.Tests.Images;

public sealed class PreviewImageSaveServiceTests
{
    [Fact]
    public async Task 预览缓存物化_已有浏览器响应_不访问网络并识别格式补齐矢量尺寸()
    {
        RecordingHandler handler = new(_ => throw new InvalidOperationException("Cached image must never be fetched again."));
        using PreviewImageSaveService service = new(handler);
        using TemporaryDirectory temporary = new();
        PreviewImageSaveSource source = service.Resolve("https://example.com/badge", null, "badge", RemoteImagePolicy.TrustAll);
        byte[] bytes = Encoding.UTF8.GetBytes("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 120 40\"><rect width=\"120\" height=\"40\"/></svg>");
        PreparedPreviewImage image = await service.PrepareCachedAsync(source, bytes, "image/svg+xml; charset=utf-8",
            Path.Combine(temporary.Path, "cache"), TestContext.Current.CancellationToken);
        Assert.Equal(".svg", image.Extension);
        Assert.Contains("width=\"120\"", await File.ReadAllTextAsync(image.FilePath, TestContext.Current.CancellationToken), StringComparison.Ordinal);
        Assert.Equal(0, handler.RequestCount);
        Assert.True(await service.SavePreparedAsync(image, Path.Combine(temporary.Path, "saved.svg"), TestContext.Current.CancellationToken));
    }

    [Fact]
    public async Task 预览缓存物化_空内容_不创建缓存文件()
    {
        using PreviewImageSaveService service = new();
        using TemporaryDirectory temporary = new();
        PreviewImageSaveSource source = service.Resolve("https://example.com/image", null, null, RemoteImagePolicy.TrustAll);
        string cache = Path.Combine(temporary.Path, "cache");
        await Assert.ThrowsAsync<PreviewImageSaveException>(() => service.PrepareCachedAsync(source, [], "image/png", cache,
            TestContext.Current.CancellationToken));
        Assert.False(Directory.Exists(cache));
    }

    [Theory]
    [InlineData("https://example.com/api/badge")]
    [InlineData("https://example.com/badge.svg?branch=main")]
    [InlineData("http://localhost:7351/badge.png")]
    public async Task RemoteBadge_UsesResponseFormatRatherThanUrlSuffix(string url)
    {
        const string svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 120 40\"><animate attributeName=\"x\"/><rect width=\"120\" height=\"40\"/></svg>";
        RecordingHandler handler = new(_ => new HttpResponseMessage(HttpStatusCode.OK)
        {
            Content = new StringContent(svg, Encoding.UTF8, "image/svg+xml"),
        });
        using PreviewImageSaveService service = new(handler);
        using TemporaryDirectory temporary = new();
        PreviewImageSaveSource source = service.Resolve(url, null, "badge", RemoteImagePolicy.TrustAll);
        PreparedPreviewImage image = await service.PrepareAsync(source, Path.Combine(temporary.Path, "cache"),
            TestContext.Current.CancellationToken);
        Assert.Equal(".svg", image.Extension);
        Assert.EndsWith(".svg", image.SuggestedFileName, StringComparison.Ordinal);
        string target = Path.Combine(temporary.Path, "saved.svg");
        Assert.True(await service.SavePreparedAsync(image, target, TestContext.Current.CancellationToken));
        Assert.Contains("<animate", await File.ReadAllTextAsync(target, TestContext.Current.CancellationToken), StringComparison.Ordinal);
        Assert.Equal(1, handler.RequestCount);
    }

    [Fact]
    public async Task ExtensionlessBadge_MissingMimeType_DetectsPngSignature()
    {
        byte[] bytes = [137, 80, 78, 71, 13, 10, 26, 10];
        using PreviewImageSaveService service = new(new RecordingHandler(_ =>
            new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(bytes) }));
        using TemporaryDirectory temporary = new();
        PreviewImageSaveSource source = service.Resolve("https://example.com/api/badge", null, "badge", RemoteImagePolicy.TrustAll);
        PreparedPreviewImage image = await service.PrepareAsync(source, temporary.Path, TestContext.Current.CancellationToken);
        Assert.Equal(".png", image.Extension);
        Assert.Equal(bytes, await File.ReadAllBytesAsync(image.FilePath, TestContext.Current.CancellationToken));
    }

    [Fact]
    public async Task SvgDataUri_PercentEncoding_PreservesContentWithoutFiltering()
    {
        const string svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"120\" height=\"40\"><foreignObject width=\"120\" height=\"40\"/></svg>";
        using PreviewImageSaveService service = new();
        using TemporaryDirectory temporary = new();
        PreviewImageSaveSource source = service.Resolve("data:image/svg+xml," + Uri.EscapeDataString(svg), null, null, RemoteImagePolicy.TrustAll);
        PreparedPreviewImage image = await service.PrepareAsync(source, temporary.Path, TestContext.Current.CancellationToken);
        Assert.Equal(".svg", image.Extension);
        Assert.Contains("foreignObject", await File.ReadAllTextAsync(image.FilePath, TestContext.Current.CancellationToken), StringComparison.Ordinal);
    }

    [Fact]
    public async Task AuthorSvg_SizeReaderCannotParse_DoesNotBecomeContentFilter()
    {
        const string svg = "<!DOCTYPE svg [<!ENTITY label 'badge'>]><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"120\" height=\"40\"><text>&label;</text></svg>";
        using PreviewImageSaveService service = new();
        using TemporaryDirectory temporary = new();
        PreviewImageSaveSource source = service.Resolve("data:image/svg+xml;base64," + Convert.ToBase64String(Encoding.UTF8.GetBytes(svg)), null, null, RemoteImagePolicy.TrustAll);
        PreparedPreviewImage image = await service.PrepareAsync(source, temporary.Path, TestContext.Current.CancellationToken);
        Assert.Equal(svg, await File.ReadAllTextAsync(image.FilePath, TestContext.Current.CancellationToken));
    }

    [Fact]
    public async Task 保存_文档虚拟主机图片_复制中文路径文件()
    {
        using TemporaryDirectory temporary = new();
        string documentPath = Path.Combine(temporary.Path, "说明.md");
        string imageDirectory = Path.Combine(temporary.Path, "img");
        Directory.CreateDirectory(imageDirectory);
        await File.WriteAllTextAsync(documentPath, "# test", TestContext.Current.CancellationToken);
        byte[] expected = [1, 2, 3, 4, 5];
        await File.WriteAllBytesAsync(
            Path.Combine(imageDirectory, "截图.png"),
            expected,
            TestContext.Current.CancellationToken);
        using PreviewImageSaveService service = new(new RecordingHandler(
            _ => throw new InvalidOperationException("本地图片不应联网")));
        PreviewImageSaveSource source = service.Resolve(
            "https://wimd-document.invalid/img/%E6%88%AA%E5%9B%BE.png",
            documentPath,
            "截图",
            RemoteImagePolicy.BlockAll);
        string target = Path.Combine(temporary.Path, "副本.png");

        bool saved = await service.SaveAsync(
            source,
            target,
            TestContext.Current.CancellationToken);

        Assert.True(saved);
        Assert.Equal(expected, await File.ReadAllBytesAsync(
            target,
            TestContext.Current.CancellationToken));
        Assert.Equal("截图.png", source.SuggestedFileName);
    }

    [Fact]
    public async Task 保存_带重载令牌的文档虚拟主机图片_仍读取本地最新文件()
    {
        using TemporaryDirectory temporary = new();
        string documentPath = Path.Combine(temporary.Path, "说明.md");
        string imageDirectory = Path.Combine(temporary.Path, "img");
        Directory.CreateDirectory(imageDirectory);
        await File.WriteAllTextAsync(documentPath, "# test", TestContext.Current.CancellationToken);
        byte[] expected = [8, 6, 7, 5, 3, 0, 9];
        await File.WriteAllBytesAsync(
            Path.Combine(imageDirectory, "截图.png"),
            expected,
            TestContext.Current.CancellationToken);
        using PreviewImageSaveService service = new(new RecordingHandler(
            _ => throw new InvalidOperationException("本地图片不应联网")));

        PreviewImageSaveSource source = service.Resolve(
            "https://wimd-document.invalid/img/%E6%88%AA%E5%9B%BE.png?wimd-cache=reload-a",
            documentPath,
            "截图",
            RemoteImagePolicy.BlockAll);
        string target = Path.Combine(temporary.Path, "副本.png");
        bool saved = await service.SaveAsync(
            source,
            target,
            TestContext.Current.CancellationToken);

        Assert.True(saved);
        Assert.Equal(expected, await File.ReadAllBytesAsync(
            target,
            TestContext.Current.CancellationToken));
    }

    [Fact]
    public void 文档虚拟主机图片_未知查询参数不按本地文件处理()
    {
        using TemporaryDirectory temporary = new();
        string documentPath = Path.Combine(temporary.Path, "说明.md");
        using PreviewImageSaveService service = new(new RecordingHandler(
            _ => throw new InvalidOperationException("此测试不发起网络请求")));

        PreviewImageSaveSource source = service.Resolve(
            "https://wimd-document.invalid/img/source.png?path=outside",
            documentPath,
            "图片",
            RemoteImagePolicy.TrustAll);

        Assert.True(source.RequiresNetwork);
    }

    [Fact]
    public async Task 准备后另存_原图被修改_保存查看器已验证的字节()
    {
        using TemporaryDirectory temporary = new();
        string documentPath = Path.Combine(temporary.Path, "README.md");
        string sourcePath = Path.Combine(temporary.Path, "source.png");
        byte[] expected = [137, 80, 78, 71, 1, 2, 3];
        await File.WriteAllTextAsync(documentPath, "# test", TestContext.Current.CancellationToken);
        await File.WriteAllBytesAsync(sourcePath, expected, TestContext.Current.CancellationToken);
        using PreviewImageSaveService service = new(new RecordingHandler(
            _ => throw new InvalidOperationException("本地图片不应联网")));
        PreviewImageSaveSource source = service.Resolve(
            "https://wimd-document.invalid/source.png",
            documentPath,
            null,
            RemoteImagePolicy.BlockAll);
        string cacheDirectory = Path.Combine(temporary.Path, "viewer-cache");
        PreparedPreviewImage prepared = await service.PrepareAsync(
            source,
            cacheDirectory,
            TestContext.Current.CancellationToken);
        await File.WriteAllBytesAsync(sourcePath, [9, 9, 9], TestContext.Current.CancellationToken);
        string target = Path.Combine(temporary.Path, "saved.png");

        bool saved = await service.SavePreparedAsync(
            prepared,
            target,
            TestContext.Current.CancellationToken);

        Assert.True(saved);
        Assert.Equal(expected, await File.ReadAllBytesAsync(
            target,
            TestContext.Current.CancellationToken));
        Assert.Equal("source.png", prepared.SuggestedFileName);
    }

    [Fact]
    public async Task 准备_生成的图表只有百分比宽度_按viewBox补齐像素尺寸()
    {
        using TemporaryDirectory temporary = new();
        // Mermaid's own shape: a percentage width, no height attribute after
        // sanitization, and the real extent only in the viewBox. Chromium reports its
        // 300x150 default for such a file, which made the viewer fit against 300.
        string svg = string.Concat(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100%\" ",
            "viewBox=\"0 0 1234 160\"><rect width=\"1234\" height=\"160\"/></svg>");
        string payload = Convert.ToBase64String(Encoding.UTF8.GetBytes(svg));
        using PreviewImageSaveService service = new();
        PreviewImageSaveSource source = service.ResolveGeneratedSvgDataUri(
            $"data:image/svg+xml;base64,{payload}",
            "Mermaid 图表");

        PreparedPreviewImage prepared = await service.PrepareAsync(
            source,
            Path.Combine(temporary.Path, "viewer-cache"),
            TestContext.Current.CancellationToken);

        string materialized = await File.ReadAllTextAsync(
            prepared.FilePath,
            TestContext.Current.CancellationToken);
        Assert.Contains("width=\"1234\"", materialized, StringComparison.Ordinal);
        Assert.Contains("height=\"160\"", materialized, StringComparison.Ordinal);
        Assert.DoesNotContain("100%", materialized, StringComparison.Ordinal);
    }

    [Fact]
    public async Task 准备_生成的图表没有任何尺寸_使用回退的像素尺寸()
    {
        using TemporaryDirectory temporary = new();
        string svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"10\" height=\"10\"/></svg>";
        string payload = Convert.ToBase64String(Encoding.UTF8.GetBytes(svg));
        using PreviewImageSaveService service = new();
        PreviewImageSaveSource source = service.ResolveGeneratedSvgDataUri(
            $"data:image/svg+xml;base64,{payload}",
            "Mermaid 图表");

        PreparedPreviewImage prepared = await service.PrepareAsync(
            source,
            Path.Combine(temporary.Path, "viewer-cache"),
            TestContext.Current.CancellationToken);

        // A file with neither an absolute size nor a viewBox still has to end up with
        // dimensions a viewer can fit against, instead of the browser default.
        string materialized = await File.ReadAllTextAsync(
            prepared.FilePath,
            TestContext.Current.CancellationToken);
        Assert.Contains("width=\"1024\"", materialized, StringComparison.Ordinal);
        Assert.Contains("height=\"768\"", materialized, StringComparison.Ordinal);
    }

    [Fact]
    public void 解析_虚拟主机地址包含编码穿越_拒绝越出文档目录()
    {
        using TemporaryDirectory temporary = new();
        string documentPath = Path.Combine(temporary.Path, "readme.md");
        using PreviewImageSaveService service = new(new RecordingHandler(
            _ => throw new InvalidOperationException("不应联网")));

        PreviewImageSaveException exception = Assert.Throws<PreviewImageSaveException>(() =>
            service.Resolve(
                "https://wimd-document.invalid/%2E%2E%2Fsecret.png",
                documentPath,
                null,
                RemoteImagePolicy.BlockAll));

        Assert.Contains("不安全", exception.Message, StringComparison.Ordinal);
    }

    [Fact]
    public async Task 保存_内嵌Png图片_解码后原子写入目标()
    {
        using TemporaryDirectory temporary = new();
        byte[] expected = [137, 80, 78, 71, 13, 10, 26, 10];
        string dataUri = $"data:image/png;base64,{Convert.ToBase64String(expected)}";
        using PreviewImageSaveService service = new(new RecordingHandler(
            _ => throw new InvalidOperationException("内嵌图片不应联网")));
        PreviewImageSaveSource source = service.Resolve(
            dataUri,
            null,
            "演示截图",
            RemoteImagePolicy.BlockAll);
        string target = Path.Combine(temporary.Path, "演示截图.png");

        await service.SaveAsync(source, target, TestContext.Current.CancellationToken);

        Assert.Equal(expected, await File.ReadAllBytesAsync(
            target,
            TestContext.Current.CancellationToken));
    }

    [Fact]
    public async Task Mermaid图表_安全Svg_可在查看器缓存并另存矢量文件()
    {
        using TemporaryDirectory temporary = new();
        const string svg = """
            <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 40">
              <style>#node { fill: #eef0fa; } #arrow { marker-end: url(#tip); }</style>
              <defs><marker id="tip"><path d="M0 0L4 2L0 4Z" /></marker></defs>
              <rect id="node" width="80" height="30" />
              <path id="arrow" d="M80 15L110 15" />
            </svg>
            """;
        string dataUri = $"data:image/svg+xml;base64,{Convert.ToBase64String(Encoding.UTF8.GetBytes(svg))}";
        using PreviewImageSaveService service = new(new RecordingHandler(
            _ => throw new InvalidOperationException("生成的 SVG 不应联网")));

        PreviewImageSaveSource source = service.ResolveGeneratedSvgDataUri(dataUri, "训练流程");
        PreparedPreviewImage prepared = await service.PrepareAsync(
            source,
            Path.Combine(temporary.Path, "cache"),
            TestContext.Current.CancellationToken);
        string target = Path.Combine(temporary.Path, "训练流程.svg");
        bool saved = await service.SavePreparedAsync(
            prepared,
            target,
            TestContext.Current.CancellationToken);

        Assert.True(saved);
        Assert.Equal(".svg", prepared.Extension);
        Assert.Equal("训练流程.svg", prepared.SuggestedFileName);
        string savedSvg = await File.ReadAllTextAsync(
            target,
            TestContext.Current.CancellationToken);
        // The diagram's own content, styles and markers survive the round trip, and the
        // only addition is the explicit pixel size that lets a consumer fit the file
        // instead of falling back to the browser's 300x150 default.
        Assert.Contains("<style>#node { fill: #eef0fa; }", savedSvg, StringComparison.Ordinal);
        Assert.Contains("<marker id=\"tip\">", savedSvg, StringComparison.Ordinal);
        Assert.Contains("viewBox=\"0 0 120 40\"", savedSvg, StringComparison.Ordinal);
        Assert.Contains("width=\"120\"", savedSvg, StringComparison.Ordinal);
        Assert.Contains("height=\"40\"", savedSvg, StringComparison.Ordinal);
        Assert.DoesNotContain("<?xml", savedSvg, StringComparison.Ordinal);
    }

    [Fact]
    public async Task 本地Svg_打开查看器并另存_不做内容过滤()
    {
        using TemporaryDirectory temporary = new();
        string documentPath = Path.Combine(temporary.Path, "README.md");
        string sourcePath = Path.Combine(temporary.Path, "flow.svg");
        const string sourceSvg = """
            <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 40">
              <script>alert(1)</script>
              <rect width="120" height="40" onclick="alert(2)" />
            </svg>
            """;
        await File.WriteAllTextAsync(documentPath, "# test", TestContext.Current.CancellationToken);
        await File.WriteAllTextAsync(sourcePath, sourceSvg, TestContext.Current.CancellationToken);
        using PreviewImageSaveService service = new(new RecordingHandler(
            _ => throw new InvalidOperationException("本地 SVG 不应联网")));

        PreviewImageSaveSource source = service.Resolve(
            "https://wimd-document.invalid/flow.svg",
            documentPath,
            "流程图",
            RemoteImagePolicy.BlockAll);
        PreparedPreviewImage prepared = await service.PrepareAsync(
            source,
            Path.Combine(temporary.Path, "cache"),
            TestContext.Current.CancellationToken);
        string target = Path.Combine(temporary.Path, "saved.svg");
        await service.SavePreparedAsync(prepared, target, TestContext.Current.CancellationToken);
        string saved = await File.ReadAllTextAsync(target, TestContext.Current.CancellationToken);

        Assert.Equal(".svg", prepared.Extension);
        Assert.Contains("<script>alert(1)</script>", saved, StringComparison.Ordinal);
        Assert.Contains("onclick=\"alert(2)\"", saved, StringComparison.Ordinal);
        Assert.Contains("<rect", saved, StringComparison.Ordinal);
    }

    [Fact]
    public void Mermaid图表_含脚本的Svg_拒绝进入查看器()
    {
        const string unsafeSvg =
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
        string dataUri = $"data:image/svg+xml;base64,{Convert.ToBase64String(Encoding.UTF8.GetBytes(unsafeSvg))}";
        using PreviewImageSaveService service = new(new RecordingHandler(
            _ => throw new InvalidOperationException("生成的 SVG 不应联网")));

        PreviewImageSaveException exception = Assert.Throws<PreviewImageSaveException>(() =>
            service.ResolveGeneratedSvgDataUri(dataUri, null));

        Assert.Contains("不安全元素", exception.Message, StringComparison.Ordinal);
    }

    [Fact]
    public void 普通图片解析_用户提供Svg数据_允许()
    {
        const string dataUri = "data:image/svg+xml;base64,PHN2Zy8+";
        using PreviewImageSaveService service = new(new RecordingHandler(
            _ => throw new InvalidOperationException("不应联网")));

        PreviewImageSaveSource source = service.Resolve(
            dataUri,
            null,
            null,
            RemoteImagePolicy.TrustAll);
        Assert.Equal(".svg", source.Extension);
    }

    [Fact]
    public async Task 保存_受信任Https图片_校验类型并下载()
    {
        byte[] expected = [137, 80, 78, 71];
        RecordingHandler handler = new(request =>
        {
            Assert.Equal("trusted.example", request.RequestUri?.Host);
            ByteArrayContent content = new(expected);
            content.Headers.ContentType = new MediaTypeHeaderValue("image/png");
            return new HttpResponseMessage(HttpStatusCode.OK) { Content = content };
        });
        using PreviewImageSaveService service = new(handler);
        RemoteImagePolicy policy = new(RemoteImageTrustMode.AllowList, ["domain:trusted.example"]);
        PreviewImageSaveSource source = service.Resolve(
            "https://trusted.example/picture.png",
            null,
            null,
            policy);
        using TemporaryDirectory temporary = new();
        string target = Path.Combine(temporary.Path, "picture.png");

        await service.SaveAsync(source, target, TestContext.Current.CancellationToken);

        Assert.Equal(expected, await File.ReadAllBytesAsync(
            target,
            TestContext.Current.CancellationToken));
        Assert.Equal(1, handler.RequestCount);
        Assert.True(source.RequiresNetwork);
    }

    [Fact]
    public async Task 保存_远程图片重定向到未信任域名_下载前拒绝目标()
    {
        RecordingHandler handler = new(_ =>
        {
            HttpResponseMessage response = new(HttpStatusCode.Redirect);
            response.Headers.Location = new Uri("https://blocked.example/picture.png");
            return response;
        });
        using PreviewImageSaveService service = new(handler);
        RemoteImagePolicy policy = new(RemoteImageTrustMode.AllowList, ["domain:trusted.example"]);
        PreviewImageSaveSource source = service.Resolve(
            "https://trusted.example/picture.png",
            null,
            null,
            policy);
        using TemporaryDirectory temporary = new();

        PreviewImageSaveException exception = await Assert.ThrowsAsync<PreviewImageSaveException>(() =>
            service.SaveAsync(
                source,
                Path.Combine(temporary.Path, "picture.png"),
                TestContext.Current.CancellationToken));

        Assert.Contains("未受信任", exception.Message, StringComparison.Ordinal);
        Assert.Equal(1, handler.RequestCount);
    }

    [Fact]
    public void 解析_远程图片不在信任策略内_不提供保存来源()
    {
        using PreviewImageSaveService service = new(new RecordingHandler(
            _ => throw new InvalidOperationException("不应联网")));

        PreviewImageSaveException exception = Assert.Throws<PreviewImageSaveException>(() =>
            service.Resolve(
                "https://blocked.example/picture.png",
                null,
                null,
                RemoteImagePolicy.BlockAll));

        Assert.Contains("不允许", exception.Message, StringComparison.Ordinal);
    }

    private sealed class RecordingHandler(
        Func<HttpRequestMessage, HttpResponseMessage> responseFactory) : HttpMessageHandler
    {
        public int RequestCount { get; private set; }

        protected override Task<HttpResponseMessage> SendAsync(
            HttpRequestMessage request,
            CancellationToken cancellationToken)
        {
            RequestCount++;
            return Task.FromResult(responseFactory(request));
        }
    }
}
