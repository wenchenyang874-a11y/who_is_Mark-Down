using System.IO;
using System.Windows;
using System.Windows.Input;
using Microsoft.Win32;
using WhoIsMarkdown.App.Services;
using WhoIsMarkdown.App.ViewModels;
using WhoIsMarkdown.Core.Documents;
using WhoIsMarkdown.Core.Lifecycle;
using WhoIsMarkdown.Core.Markdown;

namespace WhoIsMarkdown.App;

/// <summary>
/// Hosts the editor shell and coordinates dialogs and document lifecycle events.
/// Persistence, Markdown conversion, settings, and WebView security remain in
/// focused services so the shell can evolve without absorbing core behavior.
/// </summary>
public partial class MainWindow : Window
{
    private const int PreviewDebounceMilliseconds = 100;

    private readonly IDocumentFileService fileService = DiagnosticLog.Measure(DiagnosticStage.WindowFileServiceCreate,
        () => new DocumentFileService());
    private readonly MarkdownRenderWorker markdownRenderer = DiagnosticLog.Measure(DiagnosticStage.WindowRenderWorkerCreate,
        () => new MarkdownRenderWorker());
    private readonly DocumentEditorViewModel document = DiagnosticLog.Measure(DiagnosticStage.WindowDocumentSessionCreate,
        () => new DocumentEditorViewModel());
    private readonly CancellationTokenSource windowLifetimeCancellation = new();

    private PreviewWebViewService? previewService;
    private CancellationTokenSource? previewCancellation;
    private string previewStyleSheet = string.Empty;
    private int untitledCounter = 1;
    private long previewVersion;
    private long documentOpenVersion;
    private bool applyingDocumentText;
    private bool applyingPreviewTaskEdit;
    private bool suppressEditorDrivenPreviewSyncUntilReady;
    private bool closeApproved;
    private bool closeWorkflowRunning;
    private bool windowClosed;
    private bool documentSaveRunning;

    public MainWindow()
        : this(
            state: null,
            new UpdateRestartSessionStore(Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "WIMD")))
    {
    }

    internal MainWindow(
        UpdateRestartWindowState? state,
        UpdateRestartSessionStore updateRestartSessionStore)
    {
        using DiagnosticOperation? construction = DiagnosticLog.Current?.Begin(DiagnosticStage.WindowConstructor, diagnosticWindowId);
        restoredWindowState = state?.Normalize();
        this.updateRestartSessionStore = updateRestartSessionStore
            ?? throw new ArgumentNullException(nameof(updateRestartSessionStore));
        // WPF lazily creates the dispatcher MediaContext/render channels. Expose
        // that synchronous boundary before BAML construction, not as unexplained
        // XAML time. This does not change rendering mode or promise a speedup.
        int renderTier = DiagnosticLog.Measure(DiagnosticStage.WpfRenderInitialize,
            () => System.Windows.Media.RenderCapability.Tier >> 16, diagnosticWindowId);
        DiagnosticLog.Current?.Mark(DiagnosticStage.WpfRenderTier, diagnosticWindowId, renderTier);
        DiagnosticLog.Measure(DiagnosticStage.WindowXaml, InitializeComponent, diagnosticWindowId);
        DiagnosticLog.Measure(DiagnosticStage.WindowControllers, () =>
        {
            DiagnosticLog.Measure(DiagnosticStage.WindowPlacement, ApplyRestoredWindowPlacement, diagnosticWindowId);
            DiagnosticLog.Measure(DiagnosticStage.WindowAppearanceController, InitializeAppearanceController, diagnosticWindowId);
            DiagnosticLog.Measure(DiagnosticStage.WindowPerformanceController, InitializePerformanceMonitor, diagnosticWindowId);
            DiagnosticLog.Measure(DiagnosticStage.WindowScrollController, InitializeScrollSynchronization, diagnosticWindowId);
        }, diagnosticWindowId);
        DiagnosticLog.Measure(DiagnosticStage.WindowDocumentBinding, () =>
        {
            DiagnosticLog.Measure(DiagnosticStage.WindowDataContext, () => DataContext = document, diagnosticWindowId);
            DiagnosticLog.Measure(DiagnosticStage.WindowNewDocument, () => document.StartNew(untitledCounter), diagnosticWindowId);
            DiagnosticLog.Measure(DiagnosticStage.WindowEditorDocument, () => Editor.Document = document.EditorDocument, diagnosticWindowId);
            Editor.TextArea.Caret.PositionChanged += EditorCaret_PositionChanged;
        }, diagnosticWindowId);
        construction?.Succeed();
    }

    private async void Window_Loaded(object sender, RoutedEventArgs eventArgs)
    {
        DiagnosticLog.Current?.Mark(DiagnosticStage.WindowLoaded, diagnosticWindowId);
        await (settingsInitialization ??= LoadApplicationSettingsAsync());
        if (windowClosed) return;
        PreparePreviewForFileOpen();
        // Bug fix: startup arguments can point at unavailable network, cloud, or
        // filter-backed paths. Do not call File.Exists/Directory.Exists while the
        // dispatcher is creating the first window. Classification is lexical; the
        // actual file-system access is delegated to the existing background open
        // operations so the shell paints immediately and remains responsive.
        string? startupPath = restoredWindowState is null
            ? GetStartupPathArgument()
            : null;
        string? startupWorkspacePath = restoredWindowState?.WorkspacePath;
        if (startupPath is not null && !HasMarkdownExtension(startupPath))
        {
            startupWorkspacePath = startupPath;
        }

        if (startupWorkspacePath is not null)
        {
            await OpenWorkspaceAsync(startupWorkspacePath);
        }

        if (windowClosed)
        {
            return;
        }

        if (restoredWindowState?.DocumentText is not null)
        {
            document.RestoreAfterUpdate(restoredWindowState);
            ApplyDocumentToEditor();
            if (restoredWindowState.DocumentPath is { } recoveredPath)
            {
                RecordRecentFile(recoveredPath);
            }

            UpdateStatus(document.IsDirty ? "已恢复安装前未保存的修改" : "已恢复安装前窗口");
        }
        else
        {
            string? startupDocumentPath = restoredWindowState is null
                ? startupPath is not null && HasMarkdownExtension(startupPath)
                    ? startupPath
                    : null
                : restoredWindowState.DocumentPath;
            if (startupDocumentPath is not null)
            {
                await OpenDocumentAsync(startupDocumentPath);
            }
        }

        if (windowClosed)
        {
            return;
        }

        RestoreWindowInteractionState();
        windowStartupComplete = true;
        DiagnosticLog.Current?.Mark(DiagnosticStage.StartupContentReady, diagnosticWindowId, (long)workspaceViewMode);
        if (workspaceViewMode == WhoIsMarkdown.Core.Settings.WorkspaceViewMode.EditorOnly)
            DiagnosticLog.Current?.Mark(DiagnosticStage.StartupPreviewDeferred, diagnosticWindowId);
        await EnsureVisiblePreviewAsync();
        if (!windowClosed)
        {
            Editor.Focus();
            _ = StartAutomaticUpdateCheckAsync();
        }
    }

    private async void New_Click(object sender, RoutedEventArgs eventArgs)
    {
        if (workspaceRootPath is not null)
        {
            string parentDirectory = GetWorkspaceParentDirectory(sender) ?? workspaceRootPath;
            await CreateWorkspaceFileAsync(parentDirectory);
            return;
        }

        if (!await ConfirmDiscardOrSaveAsync())
        {
            return;
        }

        if (windowClosed)
        {
            return;
        }

        Interlocked.Increment(ref documentOpenVersion);
        document.StartNew(++untitledCounter);
        ApplyDocumentToEditor();
        RefreshRecentFilesView();
        UpdateStatus("已新建文档");
    }

    private async void Open_Click(object sender, RoutedEventArgs eventArgs)
    {
        if (!await ConfirmDiscardOrSaveAsync())
        {
            return;
        }

        OpenFileDialog dialog = new()
        {
            Title = "打开 Markdown 文档",
            Filter = "Markdown 文档 (*.md;*.markdown)|*.md;*.markdown|所有文件 (*.*)|*.*",
            CheckFileExists = true,
            Multiselect = false,
        };

        if (dialog.ShowDialog(this) == true)
        {
            await OpenDocumentAsync(dialog.FileName);
        }
    }

    private async void Save_Click(object sender, RoutedEventArgs eventArgs)
    {
        await SaveCurrentDocumentAsync(forceSaveAs: false);
    }

    private async void SaveAs_Click(object sender, RoutedEventArgs eventArgs)
    {
        await SaveCurrentDocumentAsync(forceSaveAs: true);
    }

    private void Exit_Click(object sender, RoutedEventArgs eventArgs)
    {
        Close();
    }

    private void Editor_TextChanged(object sender, EventArgs eventArgs)
    {
        if (applyingDocumentText)
        {
            return;
        }

        bool preservePreviewPosition = applyingPreviewTaskEdit;
        if (!preservePreviewPosition)
        {
            suppressEditorDrivenPreviewSyncUntilReady = false;
        }

        SchedulePreview(synchronizePreviewToCaretWhenReady: !preservePreviewPosition);
        UpdateStatus();
    }

    private void EditorCaret_PositionChanged(object? sender, EventArgs eventArgs)
    {
        CaretText.Text = $"行 {Editor.TextArea.Caret.Line}，列 {Editor.TextArea.Caret.Column}";
        if (!suppressEditorDrivenPreviewSyncUntilReady)
        {
            _ = SynchronizePreviewToCaretAsync();
        }
    }

    private void Preview_PreviewMouseWheel(object sender, MouseWheelEventArgs eventArgs)
    {
        // WebView2 owns its native scroll handling. Scroll events are reported by a
        // host-injected script; this handler intentionally does not mark the event.
    }

    private async Task OpenDocumentAsync(string path)
    {
        if (windowClosed)
        {
            return;
        }

        // Workspace double-clicks may start overlapping asynchronous reads. Only the
        // latest request may update the editor; otherwise an older, slower read can
        // finish last and make switching appear to jump back to the previous file.
        long requestVersion = Interlocked.Increment(ref documentOpenVersion);
        using DiagnosticOperation? opening = DiagnosticLog.Current?.Begin(DiagnosticStage.DocumentOpen, diagnosticWindowId);
        try
        {
            // Bug fix: opening a path can block before an asynchronous file read is
            // established (notably on disconnected mapped drives). Run the complete
            // open operation off the dispatcher so a slow path cannot freeze WIMD.
            Task<LoadedDocument> read = ReadDocumentOffThreadAsync(path);
            PreparePreviewForFileOpen();
            LoadedDocument loadedDocument = await read;
            if (windowClosed || requestVersion != Volatile.Read(ref documentOpenVersion))
            {
                return;
            }

            using (DiagnosticOperation? apply = DiagnosticLog.Current?.Begin(DiagnosticStage.DocumentApply, diagnosticWindowId))
            {
                document.Load(loadedDocument);
                ApplyDocumentToEditor();
                DiagnosticLog.Current?.Mark(DiagnosticStage.DocumentCharacters, diagnosticWindowId, loadedDocument.Text.Length);
                DiagnosticLog.Current?.Mark(DiagnosticStage.DocumentLines, diagnosticWindowId, Editor.Document.LineCount);
                apply?.Succeed();
            }
            ApplyFileOpenViewMode();
            RecordRecentFile(loadedDocument.Path);
            UpdateStatus("文档已打开");
            opening?.Succeed();
        }
        catch (OperationCanceledException) when (windowClosed)
        {
            opening?.Cancel();
            // Stop waiting on close; the underlying filesystem may still be busy.
        }
        catch (DocumentFileException exception)
        {
            opening?.Fail(exception);
            if (!windowClosed && requestVersion == Volatile.Read(ref documentOpenVersion))
            {
                ShowFileError("无法打开文档", exception);
            }
        }
    }

    private Task<LoadedDocument> ReadDocumentOffThreadAsync(string path)
    {
        // Do not capture this Window in the worker. WaitAsync releases the UI
        // continuation on close even when a driver ignores read cancellation.
        IDocumentFileService service = fileService;
        CancellationToken token = windowLifetimeCancellation.Token;
        return DiagnosticLog.MeasureAsync(DiagnosticStage.DocumentRead,
            () => Task.Run(() => service.ReadAsync(path, token), token).WaitAsync(token), diagnosticWindowId);
    }

    private async Task<bool> SaveCurrentDocumentAsync(bool forceSaveAs)
    {
        if (documentSaveRunning || windowClosed)
        {
            return false;
        }

        string? targetPath = forceSaveAs || document.FilePath is null
            ? SelectSavePath()
            : document.FilePath;

        if (targetPath is null)
        {
            return false;
        }

        return await SaveDocumentToPathAsync(targetPath);
    }

    private async Task<bool> SaveDocumentToPathAsync(string targetPath)
    {
        if (documentSaveRunning || windowClosed) return false;
        documentSaveRunning = true;
        using DiagnosticOperation? saving = DiagnosticLog.Current?.Begin(DiagnosticStage.DocumentSave, diagnosticWindowId);
        EditorTextSnapshot snapshot = document.CaptureSnapshot();
        bool emitUtf8Bom = document.HasUtf8Bom;
        IDocumentFileService service = fileService;
        CancellationToken token = windowLifetimeCancellation.Token;
        try
        {
            // WIMD's own atomic save raises the external-change watcher events too.
            // The flag covers the window before MarkSaved publishes the new baseline
            // stamp, which is what the watcher compares against.
            applyingFileWrite = true;
            DocumentFileStamp stamp;
            try
            {
                stamp = await Task.Run(
                    () => service.WriteAsync(new DocumentWriteRequest(targetPath, snapshot.ReadText(), emitUtf8Bom), token),
                    token).WaitAsync(token);
                if (windowClosed)
                {
                    return false;
                }

                if (!document.MarkSaved(snapshot, targetPath, stamp))
                {
                    // A completed save belongs to its original document only.
                    // Switching/new/reload must never adopt an old save's path.
                    return false;
                }
            }
            finally
            {
                applyingFileWrite = false;
            }

            // Save-as moves the document to another directory, so the watcher has to
            // follow it; the same path keeps the existing watcher untouched.
            AttachExternalDocumentWatcher();
            RefreshPreviewStyleSheet();
            RecordRecentFile(targetPath);
            // Bug fix: saving does not move the caret or change the Markdown body.
            // Preserve the preview viewport when the refresh completes instead of
            // letting PreviewReady align it to a caret that may be near the top.
            SchedulePreview(synchronizePreviewToCaretWhenReady: false);
            UpdateStatus(document.IsDirty ? "已保存快照；仍有新的修改未保存" : "文档已保存");
            saving?.Succeed();
            // Close/open confirmation must not discard edits made during save.
            return !document.IsDirty;
        }
        catch (OperationCanceledException) when (windowClosed)
        {
            saving?.Cancel();
            return false;
        }
        catch (DocumentFileException exception)
        {
            saving?.Fail(exception);
            ShowFileError("无法保存文档", exception);
            return false;
        }
        finally
        {
            documentSaveRunning = false;
            if (externalChangeCheckPending)
            {
                externalChangeCheckPending = false;
                QueueExternalDocumentChangeCheck();
            }
        }
    }

    private async Task<bool> ConfirmDiscardOrSaveAsync()
    {
        if (windowClosed)
        {
            return false;
        }

        if (!document.IsDirty)
        {
            return true;
        }

        MessageBoxResult result = MessageBox.Show(
            this,
            $"“{document.DisplayName}”包含尚未保存的修改。是否保存？",
            "保存修改",
            MessageBoxButton.YesNoCancel,
            MessageBoxImage.Warning,
            MessageBoxResult.Yes);

        return result switch
        {
            MessageBoxResult.Yes => await SaveCurrentDocumentAsync(forceSaveAs: false),
            MessageBoxResult.No => true,
            _ => false,
        };
    }

    private string? SelectSavePath()
    {
        SaveFileDialog dialog = new()
        {
            Title = "保存 Markdown 文档",
            Filter = "Markdown 文档 (*.md)|*.md|Markdown 文档 (*.markdown)|*.markdown",
            DefaultExt = ".md",
            AddExtension = true,
            OverwritePrompt = true,
            FileName = document.DisplayName,
        };

        return dialog.ShowDialog(this) == true ? dialog.FileName : null;
    }

    private void ApplyDocumentToEditor(bool forcePreviewUpdate = false, bool preserveEditorPosition = false)
    {
        if (windowClosed)
        {
            return;
        }

        int caretOffset = preserveEditorPosition ? Editor.CaretOffset : 0;
        detailedRenderGeneration++;
        double verticalOffset = Editor.VerticalOffset;
        double horizontalOffset = Editor.HorizontalOffset;
        if (preserveEditorPosition)
        {
            suppressEditorDrivenPreviewSyncUntilReady = true;
            editorScrollSyncTimer.Stop();
        }
        applyingDocumentText = true;
        try
        {
            Editor.Document = document.EditorDocument;
            Editor.CaretOffset = Math.Min(caretOffset, Editor.Document.TextLength);
            if (preserveEditorPosition)
            {
                Editor.ScrollToVerticalOffset(verticalOffset);
                Editor.ScrollToHorizontalOffset(horizontalOffset);
            }
        }
        finally
        {
            applyingDocumentText = false;
        }

        // Single place where new document content is installed, so the external-change
        // watcher always follows the path that is actually being edited.
        AttachExternalDocumentWatcher();
        RefreshExternalChangeMenu();
        RefreshPreviewStyleSheet();
        SchedulePreview(synchronizePreviewToCaretWhenReady: !forcePreviewUpdate, forceBodyReplacement: forcePreviewUpdate);
        UpdateStatus();
        if (!preserveEditorPosition) Editor.Focus();
    }

    private void SchedulePreview(bool synchronizePreviewToCaretWhenReady = true, bool forceBodyReplacement = false)
    {
        previewNeedsRefresh = true;
        CancelPreviewWork();
        if (!windowStartupComplete || !previewInitialized || previewService is null || windowClosed
            || workspaceViewMode == WhoIsMarkdown.Core.Settings.WorkspaceViewMode.EditorOnly)
        {
            return;
        }

        previewNeedsRefresh = false;
        previewRenderPending = true;
        previewCancellation = new CancellationTokenSource();
        long version = ++previewVersion;
        // F5 and document replacement can change an image on disk without changing
        // its Markdown URL. Give this one full render an opaque local-resource token;
        // ordinary incremental typing keeps URLs stable and avoids reloading images.
        string? localImageCacheToken = forceBodyReplacement
            ? Guid.NewGuid().ToString("N")
            : null;
        RemoteImagePolicy remoteImagePolicy = CreateRemoteImagePolicy();
        _ = RefreshPreviewAsync(
            document.FilePath,
            remoteImagePolicy,
            version,
            synchronizePreviewToCaretWhenReady,
            forceBodyReplacement,
            localImageCacheToken,
            previewCancellation.Token);
    }

    /// <summary>
    /// Bug fix: preview rendering now carries the document path so relative images
    /// can be mapped safely, while stale asynchronous renders remain cancellable.
    /// </summary>
    private async Task RefreshPreviewAsync(
        string? documentPath,
        RemoteImagePolicy remoteImagePolicy,
        long version,
        bool synchronizePreviewToCaretWhenReady,
        bool forceBodyReplacement,
        string? localImageCacheToken,
        CancellationToken cancellationToken)
    {
        long diagnosticGeneration = detailedRenderGeneration;
        bool detailed = diagnosticGeneration != lastDetailedRenderGeneration;
        bool previousDetail = CoreDiagnosticBridge.Detailed.Value;
        CoreDiagnosticBridge.Detailed.Value = detailed;
        using DiagnosticOperation? rendering = DiagnosticLog.Current?.Begin(DiagnosticStage.PreviewRender, diagnosticWindowId, onlySlow: !detailed);
        try
        {
            await Task.Delay(PreviewDebounceMilliseconds, cancellationToken);
            cancellationToken.ThrowIfCancellationRequested();
            // Capture the latest rope on the dispatcher after debounce, not a
            // complete string on every input event. Only immutable data crosses
            // the worker boundary; queued obsolete snapshots stay unmaterialized.
            EditorTextSnapshot snapshot = document.CaptureSnapshot();
            MarkdownRenderResult rendered = await DiagnosticLog.MeasureAsync(DiagnosticStage.MarkdownParse,
                () => markdownRenderer.RenderSnapshotAsync(
                        snapshot.ReadText,
                        documentPath,
                        remoteImagePolicy,
                        cancellationToken,
                        localImageCacheToken)
                    .WaitAsync(cancellationToken), diagnosticWindowId, onlySlow: !detailed);
            cancellationToken.ThrowIfCancellationRequested();

            PreviewWebViewService? service = previewService;
            if (detailed)
            {
                DiagnosticLog.Current?.Mark(DiagnosticStage.PreviewBlocks, diagnosticWindowId, rendered.Blocks.Count);
                DiagnosticLog.Current?.Mark(DiagnosticStage.PreviewBodyCharacters, diagnosticWindowId, rendered.BodyHtml.Length);
            }
            if (!cancellationToken.IsCancellationRequested
                && version == previewVersion
                && service is not null)
            {
                // Replacing content can clamp WebView's scroll range. Suppress that
                // host-generated report so an edit never scrolls AvalonEdit.
                SuppressPreviewScrollEcho();
                await service.ShowAsync(
                    rendered,
                    previewStyleSheet,
                    previewAppearanceStyleSheet,
                    documentPath,
                    remoteImagePolicy,
                    snapshot.DocumentIdentity,
                    synchronizePreviewToCaretWhenReady,
                    forceBodyReplacement,
                    cancellationToken);
                lastDetailedRenderGeneration = diagnosticGeneration;
            }
            rendering?.Succeed();
        }
        catch (OperationCanceledException)
        {
            rendering?.Cancel();
            // A newer editor snapshot superseded this render request.
        }
        catch (Exception exception)
        {
            rendering?.Fail(exception);
            if (windowClosed || version != previewVersion)
            {
                return;
            }

            previewNeedsRefresh = true;
            if (!synchronizePreviewToCaretWhenReady && version == previewVersion)
            {
                ReleaseTaskPreviewPositionSuppression();
            }

            UpdateStatus($"预览失败：{exception.Message}");
        }
        finally
        {
            CoreDiagnosticBridge.Detailed.Value = previousDetail;
            if (version == previewVersion)
            {
                previewRenderPending = false;
            }
        }
    }

    private void CancelPreviewWork()
    {
        previewCancellation?.Cancel();
        previewCancellation?.Dispose();
        previewCancellation = null;
    }

    private static string ReadComponentTextResource(string fileName, string missingMessage)
    {
        // Bug fix: resolve the resource from WIMD's component assembly rather
        // than the process entry assembly. This keeps preview initialization
        // working when MainWindow is hosted by UI smoke-test executables.
        string assemblyName = typeof(MainWindow).Assembly.GetName().Name
            ?? throw new InvalidOperationException("无法确定预览资源程序集。");
        Uri resourceUri = new(
            $"/{assemblyName};component/Resources/{fileName}",
            UriKind.Relative);
        StreamResourceInfo? resource = Application.GetResourceStream(resourceUri);
        if (resource is null)
        {
            throw new InvalidOperationException(missingMessage);
        }

        using StreamReader reader = new(resource.Stream);
        return reader.ReadToEnd();
    }

    private void PreviewService_ExternalNavigationFailed(object? sender, string message)
    {
        UpdateStatus(message);
    }

    private void PreviewService_PreviewNavigationFailed(object? sender, string message)
    {
        previewNeedsRefresh = true;
        ReleaseTaskPreviewPositionSuppression();
        UpdateStatus(message);
    }

    private void PreviewService_CodeBlockCopyStatusChanged(object? sender, string message)
    {
        UpdateStatus(message);
    }

    private void About_Click(object sender, RoutedEventArgs eventArgs)
    {
        System.Version? version = typeof(MainWindow).Assembly.GetName().Version;
        string displayVersion = version is null ? "未知版本" : version.ToString(3);
        MessageBox.Show(
            this,
            $"WIMD v{displayVersion}\n\n本地、离线优先的 Markdown 实时预览编辑器。",
            "关于 WIMD",
            MessageBoxButton.OK,
            MessageBoxImage.Information);
    }

    private static string? GetStartupPathArgument()
    {
        // The CLR already splits the quoted shell command line. Treat the first
        // non-option value strictly as a path without asking the file system about
        // it on the startup thread. OpenWorkspaceAsync/OpenDocumentAsync perform
        // validation and I/O away from the dispatcher.
        return Environment.GetCommandLineArgs()
            .Skip(1)
            .FirstOrDefault(argument => !argument.StartsWith("--", StringComparison.Ordinal));
    }

    private static bool HasMarkdownExtension(string path)
    {
        string extension = Path.GetExtension(path);
        return extension.Equals(".md", StringComparison.OrdinalIgnoreCase)
            || extension.Equals(".markdown", StringComparison.OrdinalIgnoreCase);
    }

    private void ShowFileError(string title, DocumentFileException exception)
    {
        if (windowClosed)
        {
            return;
        }

        UpdateStatus(exception.Message);
        MessageBox.Show(this, exception.Message, title, MessageBoxButton.OK, MessageBoxImage.Error);
    }

    private void UpdateStatus(string? message = null)
    {
        if (windowClosed)
        {
            return;
        }

        if (message is not null)
        {
            StatusText.Text = message;
        }

        PathText.Text = document.FilePath ?? "未保存";
        CaretText.Text = $"行 {Editor.TextArea.Caret.Line}，列 {Editor.TextArea.Caret.Column}";
    }
}
