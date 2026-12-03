using System.Net;
using System.Text.RegularExpressions;

namespace WhoIsMarkdown.Core.Markdown;

/// <summary>
/// Resolves Markdown image paths against the current document directory and
/// converts local paths to a WebView2 virtual-host URL. Web images, SVG and data
/// images are passed through without extension-based or SVG-content filtering.
/// </summary>
public sealed partial class LocalImageUrlResolver : ILocalImageUrlResolver
{
    public const string VirtualHostName = "wimd-document.invalid";
    private const string CacheQueryParameter = "wimd-cache";

    private const string InertPixel =
        "data:image/gif;base64,R0lGODlhAQABAAAAACw=";

    public string RewriteGeneratedHtml(
        string bodyHtml,
        string? documentPath,
        RemoteImagePolicy? remoteImagePolicy = null,
        string? localImageCacheToken = null)
    {
        ArgumentNullException.ThrowIfNull(bodyHtml);
        if (bodyHtml.Length == 0)
        {
            return bodyHtml;
        }

        string? documentDirectory = GetDocumentDirectory(documentPath);
        return ImageSourceRegex().Replace(
            bodyHtml,
            match => string.Concat(
                match.Groups[1].Value,
                RewriteSource(
                    match.Groups[2].Value,
                    documentDirectory,
                    remoteImagePolicy ?? RemoteImagePolicy.TrustAll,
                    localImageCacheToken),
                match.Groups[3].Value));
    }

    private static string RewriteSource(
        string encodedSource,
        string? documentDirectory,
        RemoteImagePolicy remoteImagePolicy,
        string? localImageCacheToken)
    {
        string source = WebUtility.HtmlDecode(encodedSource);
        if (source.StartsWith("data:image/", StringComparison.OrdinalIgnoreCase))
        {
            return encodedSource;
        }

        if (string.IsNullOrWhiteSpace(source))
        {
            return InertPixel;
        }

        if (source.StartsWith("//", StringComparison.Ordinal)) source = "https:" + source;
        if (Uri.TryCreate(source, UriKind.Absolute, out Uri? absoluteUri)
            && !absoluteUri.IsFile)
        {
            return remoteImagePolicy.Allows(absoluteUri)
                ? WebUtility.HtmlEncode(absoluteUri.AbsoluteUri)
                : InertPixel;
        }

        if (documentDirectory is null)
        {
            return InertPixel;
        }

        try
        {
            string pathPart = RemoveQueryAndFragment(Uri.UnescapeDataString(source.Trim()));
            string candidate = Path.IsPathFullyQualified(pathPart)
                ? Path.GetFullPath(pathPart)
                : Path.GetFullPath(pathPart, documentDirectory);

            if (!IsWithinDirectory(candidate, documentDirectory))
            {
                return InertPixel;
            }

            string relativePath = Path.GetRelativePath(documentDirectory, candidate);
            string escapedPath = string.Join(
                '/',
                relativePath.Split(
                    [Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar],
                    StringSplitOptions.RemoveEmptyEntries)
                    .Select(Uri.EscapeDataString));
            // F5 replaces the preview body, but an unchanged virtual-host URL can
            // still be served from Chromium's image cache. A full-document refresh
            // supplies a new opaque token so only local images bypass that cache.
            string cacheSuffix = string.IsNullOrWhiteSpace(localImageCacheToken)
                ? string.Empty
                : $"?{CacheQueryParameter}={Uri.EscapeDataString(localImageCacheToken)}";
            // SVG uses Chromium's native image mode, exactly like raster images;
            // no application sanitizer rewrites or rejects the SVG document.
            return $"https://{VirtualHostName}/{escapedPath}{cacheSuffix}";
        }
        catch (Exception exception) when (exception is ArgumentException
            or NotSupportedException
            or PathTooLongException
            or UriFormatException)
        {
            return InertPixel;
        }
    }

    private static string? GetDocumentDirectory(string? documentPath)
    {
        if (string.IsNullOrWhiteSpace(documentPath))
        {
            return null;
        }

        try
        {
            string fullPath = Path.GetFullPath(documentPath);
            return Path.GetDirectoryName(fullPath);
        }
        catch (Exception exception) when (exception is ArgumentException
            or NotSupportedException
            or PathTooLongException)
        {
            return null;
        }
    }

    private static bool IsWithinDirectory(string candidate, string directory)
    {
        string relativePath = Path.GetRelativePath(directory, candidate);
        return !Path.IsPathFullyQualified(relativePath)
            && !relativePath.Equals("..", StringComparison.Ordinal)
            && !relativePath.StartsWith(
                string.Concat("..", Path.DirectorySeparatorChar),
                StringComparison.Ordinal)
            && !relativePath.StartsWith(
                string.Concat("..", Path.AltDirectorySeparatorChar),
                StringComparison.Ordinal);
    }

    /// <summary>
    /// Recognizes only document-host URLs that are safe to resolve back to disk.
    /// The reload token is an opaque cache key, not a path or remote URL capability.
    /// </summary>
    internal static bool IsDocumentVirtualHostUri(Uri uri)
    {
        if (uri.Scheme != Uri.UriSchemeHttps
            || !uri.IsDefaultPort
            || !string.IsNullOrEmpty(uri.UserInfo)
            || !string.IsNullOrEmpty(uri.Fragment)
            || !uri.IdnHost.Equals(VirtualHostName, StringComparison.OrdinalIgnoreCase))
        {
            return false;
        }

        return uri.Query.Length == 0 || CacheQueryRegex().IsMatch(uri.Query);
    }

    private static string RemoveQueryAndFragment(string source)
    {
        int delimiter = source.IndexOfAny(['?', '#']);
        return delimiter >= 0 ? source[..delimiter] : source;
    }

    [GeneratedRegex(
        "(<img\\b[^>]*\\bsrc=\")([^\"]*)(\")",
        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant,
        matchTimeoutMilliseconds: 500)]
    private static partial Regex ImageSourceRegex();

    [GeneratedRegex(
        "^\\?wimd-cache=[A-Za-z0-9_-]{1,64}$",
        RegexOptions.CultureInvariant)]
    private static partial Regex CacheQueryRegex();
}
