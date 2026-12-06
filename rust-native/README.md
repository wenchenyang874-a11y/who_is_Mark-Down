# WIMD 原生便携原型

Windows x64 原生原型使用 Win32、Scintilla 与 DirectWrite / Direct2D。支持新建、打开 UTF-8 Markdown、保存、另存为、未保存确认、F9 三种视图和双向源码行滚动。可显示标题、段落、列表、引用、代码、表格和独立段落中的本地栅格图片。窗口尺寸、分栏比例和视图模式写入原生版独立设置目录。“帮助 → 导出本次诊断日志”可将当前会话日志保存到本地。

双击便携目录中的程序可新建空文档。命令行可直接传入 Markdown 路径，或者使用 `--state-dir <独立测试目录>` 和 `--log <新 JSONL 文件>` 运行隔离测试。默认数据目录为 `%LocalAppData%\WIMD.NativePreview`。正式版、Tauri 废案和原生原型的设置及日志分别保存。

## 工作区和目录导航

- 使用左栏“工作区 / 最近 / 目录”切换，或从“视图 → 侧栏”进入。工作区由“文件 → 打开工作区文件夹”选择，也支持传入 `--workspace <文件夹>`。双击工作区文件或按 Enter 打开，右键可以在独立窗口打开。
- 文档目录来自同一份 Markdown 语义模型。选择标题后编辑区和预览区同步定位，同名标题按源码位置区分。正文滚动时粗体标记当前章节，窄窗口可临时展开侧栏。F6 和 Shift+F6 在可见窗格间切换焦点。
- 预览的标题左侧按钮可折叠正文。由目录跳入折叠章节时会打开相应祖先。点击任务框更新一个源码标记，可在编辑区一次撤销。
- 重新激活窗口时检查当前文件是否被外部修改。F5 重新加载并尽量恢复编辑定位，未保存的文档会先确认。

## 查找与格式

编辑菜单的 `Ctrl+F` 和 `Ctrl+H` 在编辑区顶部打开查找或替换。支持整篇字面查找、大小写开关和循环定位。`F3` / `Shift+F3` 向前或向后查找，查找框里的 `Enter` / `Shift+Enter` 也可定位，`Esc` 关闭查找栏并回到编辑区。全部替换合并为一次撤销，保留选区方向和原先的可见行。后台查找结果绑定当前文档修订和请求，日志记录阶段、耗时和匹配数。

编辑菜单提供粗体 `Ctrl+B`、斜体 `Ctrl+I`、删除线 `Ctrl+Shift+X`、行内代码和一级至三级标题。行内命令可对选中内容应用或取消，保留中文及 Unicode 字节位置。输入法组词期间，快捷键优先交给当前输入控件处理。

## Markdown 模块

`crates/wimd-markdown` 是可独立编译和测试的 Rust crate。`Document::parse` 使用 WIMD 语法配置，`Document::parse_with_options` 可选择 CommonMark 基线，或显式启用表格、任务列表、删除线及公式识别。模块接收 UTF-8 源码，输出语义树、标题索引和逻辑块。Win32、文件与图片 I/O、链接处理及 DirectWrite / Direct2D 由宿主负责。

```text
Markdown 源码 → Document（语义、源码范围、标题）
             → Layout（逻辑块、行内片段、标题与源行索引）
             → ViewportFlow（向后端请求测量时的逻辑位置）
             → Windows 排版与绘制
```

段落、标题、列表、任务项和表格单元格共用 `RichText`。行内片段分别保留显示文本的 UTF-8 范围与原始 Markdown 词元范围，实体、转义和代码分隔符可以改变两者长度。样式和链接可跨多个片段。代码块单独保留语言标记与正文，预览提供复制。围栏代码块使用独立底色，行内代码按实际换行位置绘制同色背景。大纲、同页链接和折叠共用标题索引；链接接受中文及百分号编码的片段，同名标题由各自锚点区分。普通绝对链接交给 Windows 处理。

原生宿主把显示范围转为 DirectWrite 的 UTF-16 位置，使用排版结果命中换行后的链接。自动排版仍按视口需求执行。同一文档修订和窗格宽度下，重绘复用最多 192 条文本布局，另设 192 KiB 文本和范围预算。文档修订、DPI、宽度或绘图设备变化时按关联资源失效。首帧及首次缓存命中记录创建数和复用数，日志使用修订号和耗时定位问题。

公式、Mermaid 与图片由模型产生资源请求。Windows 宿主按需调用随包附带的 Typst 与 MiTeX 排版公式，使用 Mermaid Rust 后端生成图表，再以 resvg 绘制 SVG。预览和 PDF 共用资源解析。独立图片与行内图片支持本地路径、HTTP(S) 和图像 data URI，相对本地图片位于当前文档目录内。常见 HTML 表格、折叠详情和基础行内标签转换为 Markdown 使用的同一套逻辑块，脚本与样式不执行。解析失败或资源不可用时保留可读文字。

鼠标可跨段落和表格单元格选择可见预览文本，`Ctrl+C` 复制。预览获得焦点后可用 `Tab`、`Shift+Tab` 与 `Enter` 操作可见链接和控件。视图菜单提供「辅助阅读预览」，以系统只读文本控件呈现当前预览快照。围栏语言标记用于语法着色，超出窗格的代码可用块内箭头横向移动。跨文档 Markdown 链接经过普通打开与未保存确认流程，再跳到目标锚点。

文件菜单「导出为 PDF」使用当前编辑快照独立分页，包含折叠内容。PDF 保留可搜索的正文、链接、重复表格表头及矢量资源。进度显示在所属窗口，失败和取消保留原目标文件。诊断按操作号记录资源、分页及文件替换阶段。

## 图片查看器

- 点击预览中的独立图片、行内图片或 Mermaid 图表打开原生查看窗口。带链接的图片左键打开链接。右键菜单提供「查看图片」「复制图片」，带链接时还有「打开链接」。键盘可在预览中 `Tab` 到图片并按 `Enter`。
- 「复制图片」在后台重用原图数据并准备 Windows `CF_DIBV5` 位图，保留透明度。超出完整解码上限时使用预览分辨率并在状态栏提示。日志记录读取、解码、剪贴板写入的结果和耗时。
- 编辑器可继续使用。查看窗口复用同一个窗口显示最近选中的图片。打开时适应窗口，按 `0` 恢复适配，`1` 切到 100%，`+` / `−` 调整比例。滚轮以指针为中心缩放，拖拽或方向键平移，`Esc` 关闭。栅格图的 100% 对应显示器的物理像素。状态栏显示尺寸和比例。
- 「另存原格式」保留原始字节，「另存 PNG」输出解码后的图像并保留透明度。栅格图使用完整分辨率，动画与多帧图像在查看和 PNG 导出时取第一帧。SVG 和 Mermaid 查看时栅格化，可另存原始 SVG。另存保护源文件路径，确认后先写并同步临时文件，复查目的文件后再原子替换。
- 预览和查看器最多共享 8 份、合计 24 MiB 的压缩原图。查看器最多并行解码两张图，等待队列只保留最近一次请求。栅格图单边最多 8192 像素、总量最多 32 Mi 像素，SVG 栅格化单边最多 4096 像素。日志以操作号关联读取、解码、显示和另存，记录耗时、缓存命中及失败阶段。

## 外观设置

「视图 → 外观设置」提供跟随 Windows、浅色和深色。Windows 高对比度启用时，应用内容使用系统颜色。编辑区与预览区各自选择本机字体和 8 到 48 pt 的独立字号。两种主题都给行内代码和代码块独立底色。系统菜单、对话框及控件的原生部件随 Windows 绘制。

「应用」保存并留在设置窗口，「保存」应用后关闭，「取消」丢弃尚未应用的改动。设置保存在原生应用独立数据目录的 `appearance.json`。切换颜色更新现有绘制资源，调整预览字体会重新排版。光标、选区、首个可见源码行和预览锚点随当前文档保留。日志记录 `appearance_applied` 与 `appearance_preview_drawn`，便于查看缓存命中和重绘耗时。

## 构建和验证

构建需要 Windows x64 Rust/MSVC、系统 VC 运行库及 Cargo.lock 对应的本地依赖缓存。使用 [Scintilla 官方下载页](https://www.scintilla.org/SciTEDownload.html) 的 SciTE 5.6.9 x64 发布包：

```powershell
cargo test --workspace --offline --locked
cargo test -p wimd-markdown --offline --locked
cargo clippy --workspace --all-targets --offline --locked -- -D warnings
.\build-portable.ps1 -ScintillaArchive <SciTE-x64.zip> `
  -TypstArchive <Typst-x64.zip> -MermaidArchive <mmdr-x64.zip> `
  -MermaidLicense <mmdr-LICENSE> -MiTeXArchive <mitex-0.2.7.tar.gz> `
  -OutputDirectory <新的便携目录>
```

脚本按 SHA-256 检查官方发布归档和可执行文件。便携目录包含程序、`Scintilla.dll`、官方许可和 `render-tools`。移动时请保留这些同目录文件。后端从同目录按需启动。固定来源为 [Scintilla 5.6.9](https://www.scintilla.org/SciTEDownload.html)、[Typst 0.15.1](https://github.com/typst/typst/releases/tag/v0.15.1)、[Mermaid Rust 0.3.1](https://github.com/1jehuang/mermaid-rs-renderer/releases/tag/v0.3.1)、[MiTeX 0.2.7](https://typst.app/universe/package/mitex/)。

Windows 行为测试使用 `qa/round2.py`、`qa/round2_dialogs.py`、`qa/round3.py`、`qa/round3_interactions.py` 和 `qa/round3_shell.py`，向它们传入产物 EXE 与各自的新测试输出目录。脚本使用自建合成文档和独立设置，窗口操作只发送给本次启动的测试进程。

`qa/round4_render.py <EXE> <输出目录> --baseline <第三轮 EXE>` 验证 emoji 后的折行链接能定位正确同名标题、光标与文档未被改动，并检查重绘的排版复用。交替比较同一篇合成长文档的首次绘制点、解析到逻辑模型耗时和重复重绘往返。往返测量包含 Windows 消息派发与呈现耗时。

`qa/round5_render.py <EXE> <输出目录>` 需要 Pillow、pypdf 与 pypdfium2。它经实际窗口验证公式、图表、图片、预览选择、跨文档链接和辅助阅读，经系统对话框导出 PDF，再检查中文文本提取、字体嵌入、链接及跨页表头。

`qa/round6_editing.py <EXE> <输出目录>` 验证中文查找、循环定位、单次和全部替换、撤销、查找栏焦点、窄窗排布及跨显示器操作，使用独立测试目录。`qa/scroll_ime_probe.py` 仅在确认测试窗口属于本次启动的进程并取得前台后投递实际输入法按键，结果记录可用键盘布局和组词覆盖情况。

`qa/round7_viewer.py <EXE> <输出目录>` 验证独立窗口、图片与链接入口、连续换图、100% 像素显示、原格式和 PNG 另存、取消与错误处理，并抓取查看窗口截图。

`qa/round8_appearance.py <EXE> <输出目录>` 通过原生外观窗口验证深浅配色、缓存复用、独立字体和字号、设置持久化及草稿取消，检查实际图片菜单中的复制入口。位图头和像素格式由 Rust 测试验证。
