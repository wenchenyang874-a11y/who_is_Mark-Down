# WIMD 原生技术样机

首轮样机验证 Win32、Scintilla 和 DirectWrite / Direct2D 的编辑与预览链路。双击便携目录中的程序可打开合成示例。程序接受 UTF-8 Markdown 路径作为第一个参数，使用 `--log 路径.jsonl` 可记录本次运行阶段。编辑只在内存中生效。样机通过双窗格显示、键盘输入和原生滚轮验证控件路线。预览布局先处理标题、文本、基础代码块和列表。

构建需要 Windows x64 Rust/MSVC 环境及 Cargo.lock 对应的本地依赖缓存。用 [Scintilla 官方下载页](https://www.scintilla.org/SciTEDownload.html) 提供的 SciTE 5.6.9 x64 发布包运行：

```powershell
.\build-portable.ps1 -ScintillaArchive <wscite569.zip 的路径> -OutputDirectory <新的便携目录>
```

脚本按 SHA-256 检查输入包及 Scintilla DLL，仅提取原生控件和官方许可。产物由主程序、`Scintilla.dll` 和 `License.txt` 组成。项目仓库外的阶段验证记录说明对照方法、抽样和兼容性边界。
