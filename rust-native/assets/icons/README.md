# 外壳图标资产清单

来源：`microsoft/fluentui-system-icons`，固定提交 `22975127fa97406fba794a2e383b2eabd24a82f9`，变体为 20 px 网格的 `regular`（单色描边/填充）。

许可：MIT，版权归 Microsoft Corporation，全文见同目录 `LICENSE`。资产随便携包离线使用，运行时不下载任何内容；不得改写颜色以外的路径数据，也不得单独再分发。

| 文件 | 用途 | 上游路径 | SHA-256 |
| --- | --- | --- | --- |
| `ic_fluent_navigation_20_regular.svg` | 工具栏「菜单」 | `assets/Navigation/SVG/ic_fluent_navigation_20_regular.svg` | `59538fecbf6bbd3de61f776f5d6472adb76492e05aff5c236417dd79bdf3086a` |
| `ic_fluent_folder_open_20_regular.svg` | 工具栏「打开」 | `assets/Folder Open/SVG/ic_fluent_folder_open_20_regular.svg` | `c5f8b2db9af20a454c1f05ce6eda4b21c99f1b8677b14b6d7d07d5817140a487` |
| `ic_fluent_folder_20_regular.svg` | 工具栏「工作区」、侧栏文件夹 | `assets/Folder/SVG/ic_fluent_folder_20_regular.svg` | `7fb7fb2567a518b9e09997c9ddd4588a78c9e02fd1c3e2bb714efa7798a2e560` |
| `ic_fluent_save_20_regular.svg` | 工具栏「保存」 | `assets/Save/SVG/ic_fluent_save_20_regular.svg` | `fdfbcf9c469ff958782a3f8ab4659c7f1c48062752bb6324b07e5bbb70f52969` |
| `ic_fluent_search_20_regular.svg` | 工具栏「查找」 | `assets/Search/SVG/ic_fluent_search_20_regular.svg` | `5ac1eac82df532662cd1bad2c8e55763846e1b258740bcbb0612a48d22630d40` |
| `ic_fluent_shirt_20_regular.svg` | 工具栏「外观」 | `assets/Shirt/SVG/ic_fluent_shirt_20_regular.svg` | `a9b3128901eb05502e6101fbd3bf4c08c7db3bd091c8f27ab657b076392d1d4b` |
| `ic_fluent_panel_left_20_regular.svg` | 侧栏开关 | `assets/Panel Left/SVG/ic_fluent_panel_left_20_regular.svg` | `be665db4761d910a85eddf2c55dbcaffb816bbc46d2c1c1e68377220c776009f` |
| `ic_fluent_document_20_regular.svg` | 侧栏文档行（当前文档与普通文档共用） | `assets/Document/SVG/ic_fluent_document_20_regular.svg` | `9a4df1411feac56af539710455c0da05ed81c72b65f8c66c9775ca2f63552980` |

原始 SVG 以 `#212121` 填充。应用不修改文件内容，只把渲染结果的 alpha 通道当作覆盖率，用当前主题前景色重新着色（`chrome_paint::render_icon`）。因此同一份资产在亮色、深色与高对比度下都不需要另存副本。

渲染尺寸按最终物理像素取整：16 DIP 槽在 100% / 125% / 150% 下分别为 16 / 20 / 24 像素，由 resvg 在该尺寸直接栅格化，不做二次缩放。
