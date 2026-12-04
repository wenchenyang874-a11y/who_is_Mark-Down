using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Text.Json;
using System.Windows;
using System.Windows.Markup;
using System.Windows.Threading;
using System.Xml.Linq;
using ICSharpCode.AvalonEdit;
using Microsoft.Web.WebView2.Wpf;
using WhoIsMarkdown.App;
using WhoIsMarkdown.App.Services;
using WhoIsMarkdown.Core.Lifecycle;
using WhoIsMarkdown.Core.Settings;

internal static class Program
{
    private const BindingFlags Private = BindingFlags.NonPublic | BindingFlags.Instance;

    [STAThread]
    private static int Main(string[] args)
    {
        Stopwatch elapsed = Stopwatch.StartNew();
        if (args.Length != 3)
            return 2;

        string document = Path.GetFullPath(args[0]);
        string sourceXaml = Path.GetFullPath(args[1]);
        string run = Path.GetFullPath(args[2]);
        // The benchmark creates directories and a synthetic fixture within its
        // own run tree before launching this process. No production App is constructed.
        if (!Directory.Exists(run) || !File.Exists(document))
            return 2;
        Environment.SetEnvironmentVariable("WEBVIEW2_USER_DATA_FOLDER", Path.Combine(run, "browser"));
        var recovery = new UpdateRestartSessionStore(Path.Combine(run, "recovery"));
        var settings = new JsonApplicationSettingsStore(Path.Combine(run, "settings.json"));
        var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
        app.Startup += async (_, _) =>
        {
            var marks = new Dictionary<string, double>();
            try
            {
                marks["entry"] = 0;
                XElement resources = XDocument.Load(sourceXaml).Root!.Elements().Single();
                const string xmlns = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";
                const string x = "http://schemas.microsoft.com/winfx/2006/xaml";
                string dictionary = $"<ResourceDictionary xmlns=\"{xmlns}\" xmlns:x=\"{x}\">"
                    + string.Concat(resources.Elements()) + "</ResourceDictionary>";
                app.Resources = (ResourceDictionary)XamlReader.Parse(dictionary);
                MainWindow window = (MainWindow)Activator.CreateInstance(
                    typeof(MainWindow), Private, null, [null, recovery], null)!;
                Field("settingsStore").SetValue(window, settings);
                var editor = (TextEditor)window.FindName("Editor");
                var preview = (WebView2)window.FindName("Preview");
                var model = (INotifyPropertyChanged)Field("document").GetValue(window)!;
                PropertyInfo filePath = model.GetType().GetProperty("FilePath")!;
                model.PropertyChanged += (_, eventArgs) =>
                {
                    if (eventArgs.PropertyName == "FilePath" && Equals(filePath.GetValue(model), document))
                        marks.TryAdd("editor_document_applied", elapsed.Elapsed.TotalMilliseconds);
                };
                editor.GotKeyboardFocus += (_, _) =>
                {
                    if (Equals(filePath.GetValue(model), document))
                        marks.TryAdd("input_message_loop_ready", elapsed.Elapsed.TotalMilliseconds);
                };
                window.ContentRendered += (_, _) => marks.TryAdd("window_content_rendered", elapsed.Elapsed.TotalMilliseconds);
                window.Width = 1100;
                window.Height = 730;
                window.Show();
                marks["window_shown"] = elapsed.Elapsed.TotalMilliseconds;
                PreviewWebViewService? observedService = null;
                while (elapsed.Elapsed < TimeSpan.FromSeconds(35))
                {
                    if (observedService is null && Field("previewService").GetValue(window) is PreviewWebViewService service)
                    {
                        observedService = service;
                        service.PreviewReady += (_, _) =>
                        {
                            if (Equals(filePath.GetValue(model), document))
                                marks.TryAdd("preview_ready_event", elapsed.Elapsed.TotalMilliseconds);
                        };
                    }
                    if (preview.CoreWebView2 is not null && Equals(filePath.GetValue(model), document) &&
                        await preview.CoreWebView2.ExecuteScriptAsync("document.querySelector('h1')?.textContent?.includes('WIMD 原生基线') === true") == "true")
                    {
                        marks["preview_content_confirmed"] = elapsed.Elapsed.TotalMilliseconds;
                        await window.Dispatcher.InvokeAsync(() => { }, DispatcherPriority.ContextIdle);
                        File.WriteAllText(Path.Combine(run, "baseline.json"), JsonSerializer.Serialize(marks));
                        // Leave the known test window alive while the launcher observes it.
                        int hold = int.TryParse(Environment.GetEnvironmentVariable("WIMD_PROBE_HOLD_MS"), out int delay) ? Math.Clamp(delay, 0, 8000) : 8000; await Task.Delay(hold);
                        window.Close();
                        app.Shutdown(0);
                        return;
                    }
                    await Task.Delay(5);
                }
                string? heading = preview.CoreWebView2 is null ? null : await preview.CoreWebView2.ExecuteScriptAsync("document.querySelector('h1')?.textContent"); throw new TimeoutException(JsonSerializer.Serialize(new { marks, heading, init = Field("previewInitialized").GetValue(window), isFile = Equals(filePath.GetValue(model), document), status = ((System.Windows.Controls.TextBlock)window.FindName("StatusText")).Text }));
            }
            catch (Exception error)
            {
                File.WriteAllText(Path.Combine(run, "baseline-error.txt"), error.ToString());
                app.Shutdown(1);
            }
        };
        return app.Run();
    }

    private static FieldInfo Field(string name) => typeof(MainWindow).GetField(name, Private)!;
}
