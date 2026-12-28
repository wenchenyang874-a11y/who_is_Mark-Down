use super::*;

fn renderer() -> Preview {
    Preview::new(
        &Font::new("Microsoft YaHei UI", 12),
        &Font::new("Consolas", 12),
    )
    .unwrap()
}

const BASE: TextContext = TextContext {
    revision: Some(1),
    image_revision: 1,
    dpi_bits: 96f32.to_bits(),
    number_style: 0,
};

fn prepare(preview: &mut Preview, width: u32) {
    preview.layouts.get_mut().prepare(width, BASE);
}

fn sample_table() -> Layout {
    let mut input = String::from("| 序号 | 说明 | 状态 |\n| --- | --- | --- |\n");
    for n in 0..24 {
        input.push_str(&format!("| {n} | **Markdown** 文本换行测试 {n} | 完成 |\n"));
    }
    Layout::from_document(&wimd_markdown::Document::parse(&input))
}

#[test]
fn sidebar_table_probe() {
    let mut preview = renderer();
    let layout = sample_table();
    let mut elapsed = Vec::new();
    let mut first: [Option<Rc<[f32]>>; 2] = [None, None];
    let mut hits = 0;
    for i in 0..62 {
        let index = i % 2;
        let width = [400, 520][index];
        let started = Instant::now();
        prepare(&mut preview, width);
        let columns = preview
            .table_columns(&layout, 1, (width - 68) as f32, 3)
            .unwrap();
        let micros = started.elapsed().as_secs_f64() * 1e6;
        if let Some(before) = &first[index] {
            elapsed.push(micros);
            assert_eq!(before, &columns);
            hits += usize::from(Rc::ptr_eq(before, &columns));
        } else {
            first[index] = Some(columns);
        }
    }
    elapsed.sort_by(f64::total_cmp);
    println!(
        "table hits={hits}/60 median_us={:.3} p95_us={:.3}",
        (elapsed[29] + elapsed[30]) / 2.,
        elapsed[56]
    );
    assert_eq!(hits, 60);
    assert_ne!(first[0], first[1]);
}

fn paragraph(preview: &Preview, row: usize, width: u32, frame: &mut Frame) -> Rc<MeasuredText> {
    let text = "中文段落和 Markdown mixed text 📘 with several words to wrap. ".repeat(3);
    preview
        .measure(
            (row, 0),
            TextSpec::plain(&text, &preview.typography.body, (width - 68) as f32),
            frame,
            &HashMap::new(),
        )
        .unwrap()
}

fn metrics(text: &MeasuredText) -> (f32, f32, u32, f32, f32) {
    let mut metrics = DWRITE_TEXT_METRICS::default();
    let mut hit = DWRITE_HIT_TEST_METRICS::default();
    let (mut x, mut y) = (0., 0.);
    unsafe {
        text.layout.GetMetrics(&mut metrics).unwrap();
        text.layout
            .HitTestTextPosition(58, false, &mut x, &mut y, &mut hit)
            .unwrap();
    }
    (text.width, text.height, metrics.lineCount, x, y)
}

#[test]
fn sidebar_reuses_exact_wraps_and_hit_positions_only_at_matching_width() {
    let mut preview = renderer();
    let mut frame = Frame::default();
    prepare(&mut preview, 300);
    let narrow = paragraph(&preview, 0, 300, &mut frame);
    let expected = metrics(&narrow);
    prepare(&mut preview, 620);
    let wide = paragraph(&preview, 0, 620, &mut frame);
    assert!(metrics(&wide).2 < expected.2);
    for (width, original) in [(300, &narrow), (620, &wide)] {
        prepare(&mut preview, width);
        let reused = paragraph(&preview, 0, width, &mut frame);
        assert!(Rc::ptr_eq(original, &reused));
        assert_eq!(metrics(&reused), metrics(original));
    }
    prepare(&mut preview, 301);
    paragraph(&preview, 0, 301, &mut frame);
    prepare(&mut preview, 300);
    let fresh = paragraph(&preview, 0, 300, &mut frame);
    assert!(!Rc::ptr_eq(&fresh, &narrow));
    assert_eq!(metrics(&fresh), expected);
    assert_eq!((frame.layouts_built, frame.layout_hits), (4, 2));
}

#[test]
fn edits_assets_dpi_numbering_fonts_and_device_changes_invalidate_both_widths() {
    let mut preview = renderer();
    let fill = |p: &mut Preview| {
        for width in [400, 520] {
            prepare(p, width);
            paragraph(p, 0, width, &mut Frame::default());
        }
        assert_eq!(p.layouts.get_mut().previous.entries.len(), 1);
    };
    let empty = |p: &Preview| {
        let cache = p.layouts.borrow();
        assert!(cache.current.entries.is_empty() && cache.previous.entries.is_empty());
    };
    for context in [
        TextContext {
            revision: Some(2),
            ..BASE
        },
        TextContext {
            revision: None,
            ..BASE
        },
        TextContext {
            image_revision: 2,
            ..BASE
        },
        TextContext {
            dpi_bits: 144f32.to_bits(),
            ..BASE
        },
        TextContext {
            number_style: 2,
            ..BASE
        },
    ] {
        fill(&mut preview);
        preview.layouts.get_mut().prepare(400, context);
        empty(&preview);
    }
    fill(&mut preview);
    preview.trim_inactive_layouts();
    assert!(preview.layouts.get_mut().previous.entries.is_empty());
    assert_eq!(preview.layouts.get_mut().current.entries.len(), 1);
    fill(&mut preview);
    preview.drop_images();
    empty(&preview);
    fill(&mut preview);
    preview.reset_surface();
    empty(&preview);
    fill(&mut preview);
    preview
        .set_font(&Font::new("Segoe UI", 14), &Font::new("Consolas", 12))
        .unwrap();
    empty(&preview);
}

#[test]
fn inactive_layouts_yield_to_the_visible_width_within_one_budget() {
    let mut preview = renderer();
    prepare(&mut preview, 400);
    let text = paragraph(&preview, 0, 400, &mut Frame::default());
    for (count, bytes) in [
        (TextCache::MAX_ENTRIES, 1),
        (2, TextCache::MAX_TEXT_BYTES / 2),
    ] {
        let mut cache = TextCache::default();
        cache.prepare(400, BASE);
        cache.insert((0, 0), text.clone(), bytes);
        cache.prepare(520, BASE);
        for row in 1..=count {
            cache.insert((row, 0), text.clone(), bytes);
            assert!(cache.current.bytes + cache.previous.bytes <= TextCache::MAX_TEXT_BYTES);
            assert!(
                cache.current.entries.len() + cache.previous.entries.len()
                    <= TextCache::MAX_ENTRIES
            );
        }
        assert_eq!(cache.current.entries.len(), count);
        assert!(cache.previous.entries.is_empty());
        cache.insert((count + 1, 0), text.clone(), bytes);
        assert!(!cache.current.entries.contains_key(&(1, 0)));
        assert_eq!(cache.current.entries.len(), count);
    }
}
