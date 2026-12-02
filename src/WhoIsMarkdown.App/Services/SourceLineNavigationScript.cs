namespace WhoIsMarkdown.App.Services;

/// <summary>
/// Host-only source index. Cache line-to-element references, never layout positions:
/// images, fonts and resizing can change geometry without changing source lines.
/// DOM replacement clears references immediately; the next lookup rebuilds once.
/// </summary>
internal static class SourceLineNavigationScript
{
    public const string Script = """
        (() => {
          let anchors = [];
          let dirty = true;
          const invalidate = () => { anchors = []; dirty = true; };
          const observer = new MutationObserver(invalidate);
          observer.observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ['id'] });
          document.addEventListener('wimd:preview-updated', invalidate);
          document.addEventListener('DOMContentLoaded', invalidate, { once: true });
          const rebuild = () => {
            anchors = [...document.querySelectorAll('main.preview-document [id^="pragma-line-"]')]
              .map(element => ({ element, line: /^pragma-line-(\d+)$/.exec(element.id)?.[1] }))
              .filter(item => item.line !== undefined)
              .map(item => ({ element: item.element, line: Number(item.line) }))
              .filter(item => Number.isSafeInteger(item.line))
              .sort((left, right) => left.line - right.line);
            dirty = false;
          };
          const visibleAnchors = () => {
            if (dirty) rebuild();
            const seen = new Set();
            return anchors
              .map(anchor => {
                const target = window.wimdHeadingFold?.visibleTarget(anchor.element) || anchor.element;
                if (!target?.isConnected || seen.has(anchor.line)) return null;
                const rect = target.getBoundingClientRect();
                if (rect.width <= 0 && rect.height <= 0) return null;
                seen.add(anchor.line);
                return {
                  line: anchor.line,
                  top: rect.top + scrollY,
                  height: rect.height
                };
              })
              .filter(item => item !== null)
              .sort((left, right) => left.line - right.line);
          };
          const pointForLine = line => {
            const layout = visibleAnchors();
            if (!layout.length) return null;
            let low = 0, high = layout.length;
            while (low < high) {
              const middle = low + Math.floor((high - low) / 2);
              if (layout[middle].line <= line) low = middle + 1;
              else high = middle;
            }
            const index = Math.max(0, low - 1);
            const before = layout[index];
            const after = layout[index + 1];
            const end = after?.top ?? before.top + before.height;
            const fraction = after && after.line > before.line
              ? Math.max(0, Math.min(1, (line - before.line) / (after.line - before.line)))
              : 0;
            return {
              line,
              top: before.top + (end - before.top) * fraction
            };
          };
          const ratio = () => {
            const root = document.scrollingElement || document.documentElement;
            const maximum = Math.max(0, root.scrollHeight - root.clientHeight);
            return maximum === 0 ? 0 : root.scrollTop / maximum;
          };
          window.wimdSourceNavigation = Object.freeze({
            ensureLine(line) {
              // Flush synchronous DOM mutations too; observer callbacks run later.
              if (observer.takeRecords().length) invalidate();
              const point = pointForLine(line);
              if (!point) return;
              const height = Math.max(1, window.innerHeight);
              const top = point.top - scrollY;
              const start = height * 0.25, end = height * 0.75;
              if (top >= start && top <= end) return;
              window.scrollTo(0, Math.max(0, top + window.scrollY - (top < start ? start : end)));
            },
            scrollLineToViewport(line, viewportRatio) {
              if (observer.takeRecords().length) invalidate();
              const point = pointForLine(line);
              if (!point) return false;
              const root = document.scrollingElement || document.documentElement;
              const maximum = Math.max(0, root.scrollHeight - root.clientHeight);
              const target = point.top - window.innerHeight * viewportRatio;
              window.scrollTo(0, Math.max(0, Math.min(maximum, target)));
              return true;
            },
            viewportPosition(viewportRatio) {
              if (observer.takeRecords().length) invalidate();
              const layout = visibleAnchors()
                .sort((left, right) => left.top - right.top);
              if (!layout.length) {
                return { line: null, ratio: ratio() };
              }

              const position = scrollY + window.innerHeight * viewportRatio;
              let before = layout[0];
              let after = null;
              for (const item of layout) {
                if (item.top <= position) before = item;
                else {
                  after = item;
                  break;
                }
              }

              if (!after) {
                return { line: before.line, ratio: ratio() };
              }

              const span = after.top - before.top;
              const fraction = span <= 0
                ? 0
                : Math.max(0, Math.min(1, (position - before.top) / span));
              return {
                line: before.line + (after.line - before.line) * fraction,
                ratio: ratio()
              };
            }
          });
        })();
        """;
}
