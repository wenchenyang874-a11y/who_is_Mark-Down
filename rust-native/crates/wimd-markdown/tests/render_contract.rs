use wimd_markdown::{BlockContent, Document, InlineKind, Layout, Node, NodeKind, RowAlignment};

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
    assert_eq!(layout.blocks[layout.row_at_line(3)].source.start_line, 2);
    assert_eq!(layout.blocks[layout.row_at_line(4)].source.start_line, 4);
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
    assert!(layout.blocks.iter().any(
        |row| matches!(&row.content, BlockContent::TableRow { header: true, cells, align }
        if cells == &["名称", "数量"] && align == &[RowAlignment::Left, RowAlignment::Right])
    ));
    assert!(layout.blocks.iter().any(
        |row| matches!(&row.content, BlockContent::Image { alt, destination }
        if alt == "示例" && destination == "img/a.png")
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
    assert!(layout.blocks.len() >= 3);
    assert!(
        layout
            .blocks
            .windows(2)
            .all(|rows| rows[0].source.start_line <= rows[1].source.start_line)
    );
    assert!(
        layout
            .blocks
            .iter()
            .all(|row| !matches!(&row.content, BlockContent::Text(text) if text.contains("alert")))
    );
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
}

#[test]
fn nested_sections_and_task_marker_bytes_are_backend_neutral() {
    use std::collections::HashSet;
    use wimd_markdown::task_replacement;

    let source = "# 根\r\n\r\n> - [X] 中文任务\r\n\r\n## 分节\r\n\r\n当前内容\r\n\r\n# 后续\r\n";
    let layout = Layout::from_document(&Document::parse(source));
    let task = layout
        .blocks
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
