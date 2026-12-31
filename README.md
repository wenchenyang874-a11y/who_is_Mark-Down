<div align="center">
  <img src="./assets/app-icon.png" width="96" alt="WIMD">
  <h1>WIMD</h1>
  <p>Windows 10/11 x64 · 本地 Markdown 编辑与实时预览 · Rust</p>
  <p><a href="https://github.com/wenchenyang874-a11y/who_is_Mark-Down/releases/latest">下载安装包</a> · <a href="./rust-native/README.md">使用与构建指南</a> · <a href="./CHANGELOG.md">更新日志</a></p>
</div>

## 使用

打开 Markdown 文件后，按 F9 切换编辑、分栏和预览。侧栏可浏览工作区、最近文件和章节目录。查找可在源码和预览之间切换，在源码中支持替换。格式栏提供标题、列表、表格和图片等操作。

按住 Alt 单击预览内容可定位到源码。按 Ctrl+P 查找文件，输入 `@摘要` 查找章节、`:120` 跳到第 120 行、`>分栏` 查找命令。用 Alt+← 和 Alt+→ 在访问过的位置之间往返。

预览支持本地图片、公式和 Mermaid 图表，可导出 PDF。编辑和本地预览可离线使用。网络图片和更新检查的行为见[详细说明](rust-native/README.md)。

## 从 1.9.5 升级

保存正在编辑的文件，运行安装程序并确认原安装目录。首次启动时，安装版将旧设置备份到 `%LOCALAPPDATA%\WIMD.v2\settings.v1.bak`，导入支持的设置。已存在新版配置时跳过迁移。新版配置和旧版配置分别保存。

## 开发

主线使用 Rust、Win32、Scintilla 和 DirectWrite / Direct2D。Cargo 工作区在 [rust-native](rust-native/)，共享字体与图标在 [assets](assets/)，Inno Setup 脚本在 [packaging](packaging/)。

在 Windows x64 上安装 Rust MSVC 工具链后运行以下命令。

```powershell
cd rust-native
cargo test --workspace --locked
```

运行程序还需要 Scintilla 和本地渲染工具。请按[构建和验证](rust-native/README.md#构建和验证)生成完整目录。旧版源码保留在 [WPF 1.9.5 归档分支](https://github.com/wenchenyang874-a11y/who_is_Mark-Down/tree/archive/wpf-v1.9.5)。

## 许可

[Apache-2.0](LICENSE) · [第三方组件和字体](THIRD-PARTY-NOTICES.md)
