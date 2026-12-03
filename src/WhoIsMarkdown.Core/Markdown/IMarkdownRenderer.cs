namespace WhoIsMarkdown.Core.Markdown;

public interface IMarkdownRenderer
{
    public MarkdownRenderResult RenderDocument(
        string markdown,
        string? documentPath,
        RemoteImagePolicy? remoteImagePolicy,
        CancellationToken cancellationToken,
        string? localImageCacheToken = null)
    {
        cancellationToken.ThrowIfCancellationRequested();
        MarkdownRenderResult result = RenderDocument(
            markdown,
            documentPath,
            remoteImagePolicy,
            localImageCacheToken);
        cancellationToken.ThrowIfCancellationRequested();
        return result;
    }

    public MarkdownRenderResult RenderDocument(
        string markdown,
        string? documentPath = null,
        RemoteImagePolicy? remoteImagePolicy = null,
        string? localImageCacheToken = null)
        => MarkdownRenderResult.Create([RenderBody(markdown, documentPath, remoteImagePolicy, localImageCacheToken)]);

    public string RenderBody(
        string markdown,
        string? documentPath = null,
        RemoteImagePolicy? remoteImagePolicy = null,
        string? localImageCacheToken = null);
}
