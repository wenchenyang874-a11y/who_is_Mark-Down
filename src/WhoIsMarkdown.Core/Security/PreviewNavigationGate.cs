namespace WhoIsMarkdown.Core.Security;

/// <summary>
/// Grants exactly one navigation to a generated preview document. WebView2 may
/// represent NavigateToString as either about:blank or a data:text/html URI, so URI
/// scheme alone cannot distinguish trusted host content from a document link.
/// </summary>
public sealed class PreviewNavigationGate
{
    private bool generatedNavigationPending;

    public void BeginGeneratedNavigation()
    {
        generatedNavigationPending = true;
    }

    public bool TryAllowGeneratedNavigation(string rawUri)
    {
        bool wasPending = generatedNavigationPending;
        generatedNavigationPending = false;

        return wasPending && IsGeneratedPreviewUri(rawUri);
    }

    /// <summary>
    /// Returns true only for a fragment-only navigation within the currently loaded
    /// generated preview. WebView2 raises NavigationStarting for same-document anchors,
    /// and the one-shot generated-navigation permission is already consumed by the
    /// initial preview. Treating that fragment as an ordinary link canceled every
    /// table-of-contents jump. Comparing the complete URI before the fragment keeps
    /// external URLs and author-supplied data documents subject to the normal gate.
    /// </summary>
    public static bool IsSameDocumentFragmentNavigation(string currentDocumentUri, string targetUri)
    {
        if (string.IsNullOrWhiteSpace(targetUri))
        {
            return false;
        }

        // Chromium normally reports an absolute URI, but a fragment-only value is
        // intrinsically same-document and remains harmless if a future runtime uses it.
        if (targetUri[0] == '#')
        {
            return true;
        }

        if (string.IsNullOrWhiteSpace(currentDocumentUri))
        {
            return false;
        }

        int currentFragmentIndex = currentDocumentUri.IndexOf('#');
        int targetFragmentIndex = targetUri.IndexOf('#');
        if (targetFragmentIndex < 0)
        {
            return false;
        }

        ReadOnlySpan<char> currentBase = currentFragmentIndex < 0
            ? currentDocumentUri.AsSpan()
            : currentDocumentUri.AsSpan(0, currentFragmentIndex);
        ReadOnlySpan<char> targetBase = targetUri.AsSpan(0, targetFragmentIndex);
        return !targetBase.IsEmpty && targetBase.SequenceEqual(currentBase);
    }

    public void CancelGeneratedNavigation()
    {
        generatedNavigationPending = false;
    }

    private static bool IsGeneratedPreviewUri(string rawUri)
    {
        if (string.IsNullOrWhiteSpace(rawUri))
        {
            return false;
        }

        return rawUri.Equals("about:blank", StringComparison.OrdinalIgnoreCase)
            || rawUri.StartsWith("data:text/html", StringComparison.OrdinalIgnoreCase);
    }
}
