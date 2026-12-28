use super::*;
use std::collections::BTreeMap;

// Cached with text layouts so the same row always uses the same column
// boundaries, including when the table header scrolls out of view.
#[derive(Default)]
pub(super) struct Columns(BTreeMap<usize, (usize, Rc<[f32]>)>);

impl Columns {
    pub(super) fn fits_inactive_budget(&self) -> bool {
        // A long scroll can visit many tables. Bound both the inactive index
        // and the number of entries examined on a resize.
        self.0.len() <= 16 && self.0.values().map(|(_, cols)| cols.len()).sum::<usize>() <= 256
    }
}

pub(super) fn padding(width: f32, count: usize) -> f32 {
    (width / count.max(1) as f32 * 0.1 - 4.0).clamp(3.0, 12.0)
}

#[derive(Default, Clone, Copy)]
struct Span {
    minimum: f32,
    natural: f32,
}

// Reserve short labels and unbreakable words before sharing spare space.
// If even those cannot fit, wrap instead of pushing the grid off the page.
fn distribute(spans: &[Span], width: f32) -> Rc<[f32]> {
    let count = spans.len().max(1) as f32;
    let average = width / count;
    let minimum = |s: &Span| s.minimum.clamp((average * 0.6).min(42.0), average * 1.75);
    // Finish short columns first when the other columns can still fit
    // their longest words. This avoids wrapping a single trailing glyph.
    let compact = |s: &Span| {
        if s.natural <= average {
            minimum(s).max(s.natural)
        } else {
            minimum(s)
        }
    };
    let fits = spans.iter().map(compact).sum::<f32>() <= width;
    let floor = |s: &Span| if fits { compact(s) } else { minimum(s) };
    let demand = |s: &Span| (s.natural - floor(s)).max(0.0);
    let required = spans.iter().map(floor).sum::<f32>();
    let total = spans.iter().map(demand).sum::<f32>();
    let spare = width - required;
    spans
        .iter()
        .map(|s| {
            if spare < 0.0 {
                return floor(s) * width / required;
            }
            floor(s)
                + if total <= spare {
                    demand(s) + (spare - total) / count
                } else {
                    spare * demand(s) / total
                }
        })
        .collect()
}

impl Preview {
    pub(super) fn table_columns(
        &self,
        layout: &Layout,
        row: usize,
        width: f32,
        count: usize,
    ) -> Result<Rc<[f32]>> {
        let mut cache = self.layouts.borrow_mut();
        let tables = &mut cache.current.tables.0;
        if let Some((_, (end, columns))) = tables.range(..=row).next_back()
            && row < *end
            && columns.len() == count
        {
            return Ok(columns.clone());
        }
        let blocks = layout.blocks();
        let continuation = |i: usize| {
            blocks.get(i).is_some_and(|b| {
                b.indent == blocks[row].indent
                    && matches!(&b.content, BlockContent::TableRow { header: false, cells, .. } if cells.len() == count)
            })
        };
        let mut start = row;
        while start > 0
            && continuation(start)
            && matches!(&blocks[start - 1].content, BlockContent::TableRow { cells, .. } if cells.len() == count)
        {
            start -= 1;
        }
        let mut end = row + 1;
        while continuation(end) {
            end += 1;
        }
        let mut spans = vec![Span::default(); count];
        let gutter = padding(width, count) * 2.0 + 1.0;
        // Bound DirectWrite work on the paint thread. Include both ends
        // of long tables and cap the influence of pathological long cells.
        let samples = (end - start).min((256 / count.max(1)).clamp(2, 64));
        for k in 0..samples {
            let i = start + k * (end - start - 1) / (samples - 1).max(1);
            let BlockContent::TableRow { header, cells, .. } = &blocks[i].content else {
                continue;
            };
            let format = if *header {
                &self.typography.bold
            } else {
                &self.typography.body
            };
            for (cell, span) in cells.iter().zip(&mut spans) {
                if cell.text.is_empty() {
                    continue;
                }
                if cell.text.len() > 2048 {
                    span.natural = width;
                    continue;
                }
                let text: Vec<_> = cell.text.encode_utf16().collect();
                unsafe {
                    let probe = self
                        .text_factory
                        .CreateTextLayout(&text, format, 65536.0, 65536.0)?;
                    let mut offsets = Utf16Offsets::new(&cell.text);
                    for run in &cell.runs {
                        if run.style.strong || run.style.monospace {
                            let range = offsets.range(&run.display);
                            if run.style.strong {
                                self.typography.strong(&probe, &text, range)?;
                            }
                            if run.style.monospace {
                                self.typography.inline_font(&probe, range)?;
                            }
                        }
                    }
                    let mut metrics = DWRITE_TEXT_METRICS::default();
                    probe.GetMetrics(&mut metrics)?;
                    let preferred = metrics.width.ceil() + gutter;
                    let minimum = if *header {
                        preferred.min(96.0 + gutter)
                    } else {
                        probe.DetermineMinWidth()?.ceil() + gutter
                    };
                    span.minimum = span.minimum.max(minimum);
                    span.natural = span.natural.max(preferred.min(width));
                }
            }
        }
        let columns = distribute(&spans, width);
        tables.insert(start, (end, columns.clone()));
        Ok(columns)
    }
}

impl Surface {
    pub(super) fn table_row(&self, bounds: D2D_RECT_F, first: bool, last: bool, widths: &[f32]) {
        // Extend the rounded ends beyond internal seams and clip each row.
        let radius = 9.0_f32.min((bounds.right - bounds.left) * 0.25);
        let outline = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: bounds.left + 0.5,
                right: bounds.right - 0.5,
                top: bounds.top + if first { 0.5 } else { -radius - 1.0 },
                bottom: bounds.bottom + if last { -0.5 } else { radius + 1.0 },
            },
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.target
                .PushAxisAlignedClip(&bounds, D2D1_ANTIALIAS_MODE_ALIASED);
            if first {
                self.target
                    .FillRoundedRectangle(&outline, &self.code_background);
            }
            self.target
                .DrawRoundedRectangle(&outline, &self.border, 1.0, None);
            if !last {
                self.horizontal_line(bounds.left, bounds.right, bounds.bottom - 0.5);
            }
            let mut x = bounds.left;
            for span in widths.iter().take(widths.len().saturating_sub(1)) {
                x += span;
                self.target.DrawLine(
                    Vector2 {
                        X: x,
                        Y: bounds.top,
                    },
                    Vector2 {
                        X: x,
                        Y: bounds.bottom,
                    },
                    &self.border,
                    1.0,
                    None,
                );
            }
            self.target.PopAxisAlignedClip();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inactive_index_limits_both_table_count_and_total_columns() {
        let mut tables = Columns::default();
        for n in 0..16 {
            tables.0.insert(n, (n + 1, vec![12.; 16].into()));
        }
        assert!(tables.fits_inactive_budget());
        tables.0.insert(0, (1, vec![12.; 17].into()));
        assert!(!tables.fits_inactive_budget());
        tables.0.insert(0, (1, vec![12.; 1].into()));
        tables.0.insert(16, (17, vec![12.; 1].into()));
        assert!(!tables.fits_inactive_budget());
    }

    #[test]
    fn compact_labels_leave_room_for_long_columns() {
        let columns = [(41., 41.), (104., 270.), (73., 123.), (73., 310.)]
            .map(|(minimum, natural)| Span { minimum, natural });
        for width in [144., 320., 740., 1200.] {
            let w = distribute(&columns, width);
            assert!((w.iter().sum::<f32>() - width).abs() < 0.01);
            assert!(w[0] > 0. && w[0] < w[1]);
            if width >= 320. {
                assert!(w[1] >= 104.);
            }
        }
        assert!(distribute(&columns, 624.)[2] >= 123.);
        assert_eq!(&*distribute(&[Span::default(); 2], 320.), &[160., 160.]);
    }
}
