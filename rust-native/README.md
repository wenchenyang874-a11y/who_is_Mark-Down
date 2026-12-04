# WIMD 原生便携原型

Windows x64 原生原型使用 Win32、Scintilla 与 DirectWrite / Direct2D。支持新建、打开 UTF-8 Markdown、保存、另存为、未保存确认、F9 三种视图和双向源码行滚动。可显示标题、段落、列表、引用、代码、表格和独立段落中的本地栅格图片。窗口尺寸、分栏比例和视图模式写入原生版独立设置目录。“帮助 → 导出本次诊断日志”可将当前会话日志保存到本地。

双击便携目录中的程序可新建空文档。命令行可直接传入 Markdown 路径，或者使用 `--state-dir <独立测试目录>` 和 `--log <新 JSONL 文件>` 运行隔离测试。默认数据目录为 `%LocalAppData%\WIMD.NativePreview`。正式版、Tauri 废案和原生原型的设置及日志分别保存。

## 工作区和目录导航

- 使用左栏“工作区 / 最近 / 目录”切换，或从“视图 → 侧栏”进入。工作区由“文件 → 打开工作区文件夹”选择，也支持传入 `--workspace <文件夹>`。双击工作区文件或按 Enter 打开，右键可以在独立窗口打开。
- 文档目录来自同一份 Markdown 语义模型。选择标题后编辑区和预览区同步定位，同名标题按源码位置区分。正文滚动时粗体标记当前章节，窄窗口可临时展开侧栏。F6 和 Shift+F6 在可见窗格间切换焦点。
- 预览的标题左侧按钮可折叠正文。由目录跳入折叠章节时会打开相应祖先。点击任务框更新一个源码标记，可在编辑区一次撤销。
- 重新激活窗口时检查当前文件是否被外部修改。F5 重新加载并尽量恢复编辑定位，未保存的文档会先确认。

## Markdown 模块

`crates/wimd-markdown` 是独立 Rust crate，可单独编译和测试。它使用 `pulldown-cmark` 构建带 UTF-8 字节范围及源行的语义模型，生成标题锚点和通用布局输入。Win32、文件读取、图片解码、链接处理和 DirectWrite / Direct2D 均由宿主或适配层负责。

```text
Markdown 源码 → Document（语义、源码范围、标题）
             → Layout（逻辑块、源行索引）
             → ViewportFlow（向后端请求测量时的逻辑位置）
             → Windows 排版与绘制
```

支持范围由转换规则和测试明确，原始 HTML 与资源地址作为模型数据传递。网页特性、完整 CommonMark/GFM 对照、富文本命中测试和 PDF 共用布局可在该接口上分阶段验收。

## 构建和验证

构建需要 Windows x64 Rust/MSVC、系统 VC 运行库及 Cargo.lock 对应的本地依赖缓存。使用 [Scintilla 官方下载页](https://www.scintilla.org/SciTEDownload.html) 的 SciTE 5.6.9 x64 发布包：

```powershell
cargo test --workspace --offline --locked
cargo clippy --workspace --all-targets --offline --locked -- -D warnings
.\build-portable.ps1 -ScintillaArchive <wscite569.zip 的路径> -OutputDirectory <新的便携目录>
```

脚本按 SHA-256 检查官方包和 Scintilla DLL。便携产物包含程序、`Scintilla.dll` 及官方许可。Windows 行为测试使用 `qa/round2.py`、`qa/round2_dialogs.py`、`qa/round3.py`、`qa/round3_interactions.py` 和 `qa/round3_shell.py`，向它们传入产物 EXE 与各自的新测试输出目录。脚本使用自建合成文档和独立设置，窗口操作只发送给本次启动的测试进程。
