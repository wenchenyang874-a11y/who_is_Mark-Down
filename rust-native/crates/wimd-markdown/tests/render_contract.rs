use wimd_markdown::{
    BlockContent, Document, InlineKind, Layout, Node, NodeKind, ParseOptions, RowAlignment,
};

fn visits(nodes: &[Node], test: impl Fn(&NodeKind) -> bool + Copy) -> bool {
    nodes
        .iter()
        .any(|node| test(&node.kind) || visits(&node.children, test))
}

#[test]
fn anchors_and_line_mapping_use_original_utf8_and_crlf() {
    let source = "# 1. 问题定义\r\n\r\n正文\r\n\r\n## 1. 问题定义\r\n";
    let doc = Document::parse(source);
    assert_eq!(doc.headings[0].anchor, "1-问题定义");
    assert_eq!(doc.headings[1].anchor, "1-问题定义-1");
    assert_eq!(doc.headings[1].source.start_line, 4);
    assert_eq!(doc.headings[1].depth, 2);
    assert!(source[doc.headings[1].source.bytes.clone()].starts_with("## 1. 问题定义"));
    let layout = Layout::from_document(&doc);
    assert_eq!(layout.blocks()[layout.row_at_line(3)].source.start_line, 2);
    assert_eq!(layout.blocks()[layout.row_at_line(4)].source.start_line, 4);
}

#[test]
fn code_tasks_tables_and_images_retain_semantics() {
    let doc = Document::parse(
        "```markdown\n# 围栏\n```\n\n> - [x] 已完成\n\n| 名称 | 数量 |\n| :--- | ---: |\n| 测试 | 2 |\n\n![示例](img/a.png)\n",
    );
    assert!(doc.headings.is_empty());
    assert!(visits(&doc.nodes, |kind| matches!(
        kind,
        NodeKind::Inline(InlineKind::Task(true))
    )));
    assert!(visits(
        &doc.nodes,
        |kind| matches!(kind, NodeKind::CodeBlock(Some(language)) if language == "markdown")
    ));
    let layout = Layout::from_document(&doc);
    assert!(layout.blocks().iter().any(
        |row| matches!(&row.content, BlockContent::TableRow { header: true, cells, align }
        if cells.iter().map(|cell| cell.text.as_str()).eq(["名称", "数量"]) && align == &[RowAlignment::Left, RowAlignment::Right])
    ));
    assert!(layout.blocks().iter().any(
        |row| matches!(&row.content, BlockContent::Graphic { fallback, graphic: wimd_markdown::Graphic::Image(destination) }
        if fallback == "示例" && destination.as_ref() == "img/a.png")
    ));
}

#[test]
fn raw_markup_is_inert_and_nested_blocks_remain_source_ordered() {
    let doc = Document::parse("<script>alert(1)</script>\n\n> 1. 条目\n>    - 子项\n\n结尾\n");
    assert!(visits(&doc.nodes, |kind| matches!(
        kind,
        NodeKind::RawHtml(_)
    )));
    let layout = Layout::from_document(&doc);
    assert!(layout.blocks().len() >= 3);
    assert!(
        layout
            .blocks()
            .windows(2)
            .all(|rows| rows[0].source.start_line <= rows[1].source.start_line)
    );
    assert!(layout.blocks().iter().all(
        |row| !matches!(&row.content, BlockContent::Text(text) if text.text.contains("alert"))
    ));
}

#[test]
fn flow_uses_measured_heights_and_stops_below_the_viewport() {
    use wimd_markdown::ViewportFlow;
    let mut flow = ViewportFlow::new(480.0, 100.0);
    assert_eq!(flow.position(1), Some((38.0, 22.0, 418.0)));
    flow.advance(32.0, false);
    assert_eq!(flow.position(0), Some((24.0, 66.0, 432.0)));
    assert_eq!(ViewportFlow::column_width(432.0, 3), 144.0);
    flow.advance(34.0, true);
    assert_eq!(flow.position(0), None);

    let mut wide = ViewportFlow::new(1200.0, 200.0).with_width_limit(740.0);
    assert_eq!(wide.position(0), Some((230.0, 22.0, 740.0)));
    wide.advance_with_gap(30.0, 20.0);
    assert_eq!(wide.position(1), Some((244.0, 72.0, 726.0)));
    let narrow = ViewportFlow::new(200.0, 200.0).with_width_limit(740.0);
    assert_eq!(narrow.position(8), Some((80.0, 22.0, 96.0)));
}

#[test]
fn nested_sections_and_task_marker_bytes_are_backend_neutral() {
    use std::collections::HashSet;
    use wimd_markdown::task_replacement;

    let source = "# 根\r\n\r\n> - [X] 中文任务\r\n\r\n## 分节\r\n\r\n当前内容\r\n\r\n# 后续\r\n";
    let layout = Layout::from_document(&Document::parse(source));
    let task = layout
        .blocks()
        .iter()
        .find_map(|row| match &row.content {
            BlockContent::Task {
                marker, checked, ..
            } => Some((marker.clone(), *checked)),
            _ => None,
        })
        .expect("GFM task marker under a quote");
    let (position, value) = task_replacement(source, task.0, task.1).unwrap();
    assert_eq!(source.as_bytes()[position], b'X');
    assert_eq!(value, b' ');

    let mut folded = HashSet::from(["根".to_owned(), "分节".to_owned()]);
    assert_eq!(layout.visible_rows(&folded), [0, 4]);
    layout.reveal(4, &mut folded);
    assert!(folded.contains("分节"));
    assert_eq!(layout.visible_rows(&folded), [0, 1, 2, 4]);
}

#[test]
fn rich_runs_keep_nested_styles_links_and_original_token_ranges() {
    let source = "## [***中文🙂*** 和 `代码`](#下一节)\r\n\r\n> - [ ] ~~完成~~ &amp; $x^2$  \r\n>   第二行\r\n\r\n| [`a`](#下一节) |\r\n| --- |\r\n| **b** |\r\n\r\n## 下一节\r\n\r\n## 下一节\r\n";
    let layout = Layout::from_document(&Document::parse(source));
    let BlockContent::Text(heading) = &layout.blocks()[0].content else {
        panic!("heading")
    };
    assert_eq!(heading.text, "中文🙂 和 代码");
    let bold_italic = &heading.runs[0];
    assert!(bold_italic.style.strong && bold_italic.style.emphasis);
    assert_eq!(&heading.text[bold_italic.display.clone()], "中文🙂");
    assert_eq!(&source[bold_italic.source.bytes.clone()], "中文🙂");
    let code = heading.runs.last().unwrap();
    assert!(code.style.monospace);
    assert_eq!(&source[code.source.bytes.clone()], "`代码`");
    let link = &heading.links[0];
    assert_eq!(&heading.text[link.display.clone()], "中文🙂 和 代码");
    assert_eq!(link.destination, "#下一节");
    assert_eq!(
        layout
            .heading_for_fragment("#%E4%B8%8B%E4%B8%80%E8%8A%82-1")
            .unwrap()
            .source
            .start_line,
        11
    );
    assert!(layout.heading_for_fragment("#%E4%XX").is_none());

    let BlockContent::Task { text, .. } = &layout.blocks()[1].content else {
        panic!("task")
    };
    assert!(text.runs.iter().any(|run| run.style.strikethrough));
    assert!(
        text.runs
            .iter()
            .any(|run| &source[run.source.bytes.clone()] == "&amp;"
                && &text.text[run.display.clone()] == "&")
    );
    assert!(text.text.contains("$x^2$\n第二行"));
    let BlockContent::TableRow { cells, .. } = &layout.blocks()[2].content else {
        panic!("table")
    };
    assert_eq!(cells[0].links[0].destination, "#下一节");
    assert!(cells[0].runs[0].style.monospace);
}

#[test]
fn commonmark_profile_keeps_fenced_code_and_disables_extensions() {
    let source = "- [ ] 任务\n\n~~线~~ $a$\n\n```rust\nfn main() {}\n```\n";
    let layout = Layout::from_document(&Document::parse_with_options(
        source,
        ParseOptions::COMMONMARK,
    ));
    assert!(
        matches!(&layout.blocks()[0].content, BlockContent::Text(text) if text.text == "• [ ] 任务")
    );
    assert!(
        matches!(&layout.blocks()[1].content, BlockContent::Text(text) if text.text == "~~线~~ $a$")
    );
    assert!(
        matches!(&layout.blocks()[2].content, BlockContent::Code { text, language, .. }
        if text == "fn main() {}\n" && language.as_deref() == Some("rust"))
    );
}

#[test]
fn graphics_stay_typed_in_paragraphs_and_fenced_blocks() {
    use wimd_markdown::Graphic;
    let input = "中文 $x^2$ 和 [![图](a.svg)](#结尾)\n\n$$\\frac{1}{2}$$\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\n```rust\nlet value = \"$x$\";\n```\n\n## 结尾";
    let layout = Layout::from_document(&Document::parse(input));
    assert!(
        layout.blocks()[0]
            .content
            .graphics()
            .any(|graphic| matches!(graphic, Graphic::Math { source, display: false } if source.as_ref() == "x^2"))
    );
    assert!(
        layout.blocks()[0]
            .content
            .graphics()
            .any(|graphic| matches!(graphic, Graphic::Image(source) if source.as_ref() == "a.svg"))
    );
    assert!(matches!(
        &layout.blocks()[1].content,
        BlockContent::Graphic {
            graphic: Graphic::Math { display: true, .. },
            ..
        }
    ));
    assert!(matches!(
        &layout.blocks()[2].content,
        BlockContent::Graphic {
            graphic: Graphic::Mermaid(_),
            ..
        }
    ));
    assert!(
        matches!(&layout.blocks()[3].content, BlockContent::Code { highlights, text, .. }
        if highlights.len() > 2 && text.contains("$x$"))
    );
    assert!(layout.blocks()[3].content.graphics().next().is_none());
}

#[test]
fn multiline_display_math_takes_precedence_over_setext() {
    use wimd_markdown::Graphic;
    let equation =
        "g_{k,\\mathrm{opt}}\r\n=\r\n\\frac{\\mathbb{E}[d_ku_k^*]}\r\n{\\mathbb{E}[|u_k|^2]}";
    let input = format!(
        "# 前言\r\n\r\n$$\r\n{equation}\r\n$$\r\n\r\n后文\r\n\r\n```tex\r\n$$\r\n=\r\n$$\r\n```\r\n\r\n标题\r\n="
    );
    let model = Layout::from_document(&Document::parse(&input));
    assert_eq!(
        model
            .headings()
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        ["前言", "标题"]
    );
    let math = &model.blocks()[1];
    assert_eq!((math.source.start_line, math.source.end_line), (2, 7));
    assert!(matches!(&math.content, BlockContent::Graphic {
        graphic: Graphic::Math { source, display: true }, ..
    } if source.as_ref() == equation));
    assert!(
        matches!(&model.blocks()[3].content, BlockContent::Code { text, .. } if text.contains("$$\n=\n$$"))
    );
}

#[test]
fn static_html_details_cells_and_footnotes_share_source_navigation() {
    use std::collections::HashSet;
    let input = concat!(
        "<details>\n<summary>详情 <b>说明</b></summary>\n\n",
        "内部 *Markdown* 一段[^备注]。\n\n</details>\n\n",
        "<table><thead><tr><th>键</th><th>值</th></tr></thead>",
        "<tbody><tr><td>A</td><td>2 &amp; 3</td></tr></tbody></table>\n\n",
        "[^备注]: 脚注内容\n",
    );
    let layout = Layout::from_document(&Document::parse(input));
    let BlockContent::Details { summary, end, .. } = &layout.blocks()[0].content else {
        panic!("details")
    };
    assert_eq!(summary.text, "详情 说明");
    assert_eq!(*end, 2);
    assert!(!layout.visible_rows(&HashSet::new()).contains(&1));
    assert!(
        layout
            .visible_rows_with_details(&HashSet::new(), &HashSet::from([0]))
            .contains(&1)
    );
    let BlockContent::TableRow { cells, .. } = &layout.blocks()[3].content else {
        panic!("html table")
    };
    assert_eq!(cells[1].text, "2 & 3");
    assert_eq!(layout.line_for_fragment("#fn:备注"), Some(9));
}
