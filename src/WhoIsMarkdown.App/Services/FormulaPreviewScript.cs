using System.Text.Json;

namespace WhoIsMarkdown.App.Services;

/// <summary>
/// Builds the host-owned, offline KaTeX integration. The Markdown page keeps
/// script-src 'none'; WebView2 injects this fixed script, just as it does Mermaid.
/// </summary>
internal static class FormulaPreviewScript
{
    internal const string VirtualHost = "wimd-katex.invalid";

    private const int MaximumLibraryLength = 4 * 1024 * 1024;
    private const int MaximumStyleLength = 128 * 1024;
    private const string RelativeFontPrefix = "url(fonts/";
    private const string IntegrationScript = """
        ;(() => {
          if (window.wimdMath) return;

          const previewSelector = 'main.preview-document';
          const styleId = 'wimd-katex-style';
          const styleSheet = __WIMD_KATEX_STYLE__;
          let renderQueue = Promise.resolve();

          const installStyle = () => {
            const existing = document.getElementById(styleId);
            if (existing) return;
            const style = document.createElement('style');
            style.id = styleId;
            style.textContent = styleSheet;
            document.head.append(style);
          };

          const renderAll = async () => {
            try {
              installStyle();
              const preview = document.querySelector(previewSelector);
              if (!preview || typeof window.renderMathInElement !== 'function') return;

              window.renderMathInElement(preview, {
                delimiters: [
                  { left: '$$', right: '$$', display: true },
                  { left: '\\[', right: '\\]', display: true },
                  { left: '$', right: '$', display: false },
                  { left: '\\(', right: '\\)', display: false },
                  { left: '\\begin{equation}', right: '\\end{equation}', display: true },
                  { left: '\\begin{align}', right: '\\end{align}', display: true },
                  { left: '\\begin{alignat}', right: '\\end{alignat}', display: true },
                  { left: '\\begin{gather}', right: '\\end{gather}', display: true }
                ],
                ignoredTags: ['script', 'noscript', 'style', 'textarea', 'pre', 'code', 'option', 'svg', 'math'],
                ignoredClasses: ['katex', 'katex-display', 'wimd-mermaid-diagram'],
                trust: false,
                throwOnError: false,
                strict: 'ignore',
                maxSize: 20,
                maxExpand: 1000,
                output: 'htmlAndMathml',
                errorCallback: () => {}
              });

              // KaTeX generates the formula synchronously, then Chromium loads the
              // local math fonts. Bound the wait so a broken profile cannot hang the
              // preview or PDF path; the host adds its own outer timeout as well.
              const fontsSettled = document.fonts?.ready || Promise.resolve();
              await Promise.race([
                fontsSettled,
                new Promise(resolve => setTimeout(resolve, 8000))
              ]);
            } finally {
              document.dispatchEvent(new CustomEvent('wimd:math-rendered'));
            }
          };

          const queueRender = () => {
            renderQueue = renderQueue.then(renderAll, renderAll);
            return renderQueue;
          };

          window.wimdMath = Object.freeze({
            renderAll: queueRender,
            whenIdle: () => renderQueue
          });

          const start = () => queueRender();
          if (document.readyState === 'loading') {
            document.addEventListener('DOMContentLoaded', start, { once: true });
          } else {
            start();
          }
          document.addEventListener('wimd:preview-updated', queueRender);
        })();
        """;

    public static string Build(
        string libraryScript,
        string autoRenderScript,
        string styleSheet)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(libraryScript);
        ArgumentException.ThrowIfNullOrWhiteSpace(autoRenderScript);
        ArgumentException.ThrowIfNullOrWhiteSpace(styleSheet);
        if (libraryScript.Length + autoRenderScript.Length > MaximumLibraryLength)
        {
            throw new ArgumentException("KaTeX 运行库大小异常。");
        }

        if (styleSheet.Length > MaximumStyleLength)
        {
            throw new ArgumentException("KaTeX 样式表大小异常。", nameof(styleSheet));
        }

        string localFontPrefix = $"url(https://{VirtualHost}/fonts/";
        string normalizedStyleSheet = styleSheet.Replace(
            RelativeFontPrefix,
            localFontPrefix,
            StringComparison.Ordinal);
        string encodedStyleSheet = JsonSerializer.Serialize(normalizedStyleSheet);
        string integrationScript = IntegrationScript.Replace(
            "__WIMD_KATEX_STYLE__",
            encodedStyleSheet,
            StringComparison.Ordinal);
        return string.Concat(
            libraryScript,
            Environment.NewLine,
            autoRenderScript,
            Environment.NewLine,
            integrationScript);
    }
}
