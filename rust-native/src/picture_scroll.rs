//! Keep source anchors discrete while allowing a tall image to cross the viewport edge.
use super::*;

pub const SCROLL_TIMER: usize = 3;
// The default picture slot is 204 DIP, compared to 34 DIP for body rows.
// Keep these weights stable during a drag even as real dimensions arrive.
const EXTRA: usize = 5 * PREVIEW_SCROLL_STEPS;
#[derive(Default)]
pub(super) struct Scroll {
    pictures: Vec<usize>,
    pub(super) motion: Option<Motion>,
}
pub(super) struct Motion {
    from: usize,
    offset: f32,
    distance: f32,
    started: Instant,
    presented: (usize, f32),
}

impl Scroll {
    pub(super) fn rebuild(&mut self, rows: &[usize], layout: &Layout) {
        self.motion = None;
        self.pictures.clear();
        self.pictures
            .extend(rows.iter().enumerate().filter_map(|(rank, &row)| {
                matches!(
                    &layout.blocks()[row].content,
                    BlockContent::Graphic {
                        graphic: Graphic::Image(_) | Graphic::Mermaid(_),
                        ..
                    }
                )
                .then_some(rank)
            }));
    }
    pub(super) fn has_pictures(&self) -> bool {
        !self.pictures.is_empty()
    }
    pub(super) fn base(&self, rank: usize) -> usize {
        rank * PREVIEW_SCROLL_STEPS + self.pictures.partition_point(|&r| r < rank) * EXTRA
    }
    pub(super) fn span(&self, rank: usize) -> usize {
        if self.pictures.binary_search(&rank).is_ok() {
            PREVIEW_SCROLL_STEPS + EXTRA
        } else {
            PREVIEW_SCROLL_STEPS
        }
    }
    pub(super) fn rank(&self, units: usize, last: usize) -> usize {
        let mut lo = 0;
        let mut hi = last;
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if self.base(mid) <= units {
                lo = mid
            } else {
                hi = mid - 1
            }
        }
        lo
    }
}

impl App {
    pub fn preview_mark(&self, row: usize, height: usize) -> usize {
        let rank = self.visible_rows.partition_point(|&r| r < row);
        let total = self.picture_scroll.base(self.visible_rows.len()).max(1);
        (self.picture_scroll.base(rank) * height / total).min(height.saturating_sub(1))
    }

    pub(super) fn follow_picture(&mut self, row: usize, offset: f32) {
        let from = self
            .picture_scroll
            .motion
            .take()
            .map(|m| m.presented)
            .unwrap_or_else(|| (self.preview_rank(), self.preview_offset));
        let target = self.visible_rows.partition_point(|&r| r < row);
        let (a, b) = (from.0.min(target), from.0.max(target));
        // Also cover a picture entering at the bottom, even when both top
        // anchors are plain text. Never replay distant jumps or navigation.
        let first = self
            .picture_scroll
            .pictures
            .partition_point(|&r| r < a.saturating_sub(1));
        if b >= self.visible_rows.len()
            || b - a > 12
            || self
                .picture_scroll
                .pictures
                .get(first)
                .is_none_or(|&r| r > b + self.drawn_blocks)
        {
            return;
        }
        let height = (a..b).map(|r| self.preview_extent(r)).sum::<f32>();
        let distance = (if target >= from.0 { height } else { -height }) + offset - from.1;
        if distance.abs() < 48. || distance.abs() > self.preview_height.max(400.) * 1.5 {
            return;
        }
        let mut enabled = 0i32;
        if unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some(std::ptr::from_mut(&mut enabled).cast()),
                Default::default(),
            )
        }
        .is_err()
            || enabled == 0
        {
            return;
        }
        self.picture_scroll.motion = Some(Motion {
            from: from.0,
            offset: from.1,
            distance,
            started: Instant::now(),
            presented: from,
        });
    }

    pub fn paint_origin(&mut self) -> (usize, f32) {
        let target = (self.preview_start, self.preview_offset);
        let Some(mut motion) = self.picture_scroll.motion.take() else {
            return target;
        };
        let t = motion.started.elapsed().as_secs_f32() / 0.115;
        if t >= 1. || unsafe { SetTimer(Some(self.window.preview), SCROLL_TIMER, 15, None) } == 0 {
            return target;
        }
        // Repeated input may replace the target before the first timer tick.
        // Advance at least one frame so the view keeps up with the drag.
        let t = t.max(0.12);
        let mut rank = motion.from;
        let mut offset = motion.offset + motion.distance * t;
        while rank > 0 && offset < 0. {
            rank -= 1;
            offset += self.preview_extent(rank);
        }
        while rank + 1 < self.visible_rows.len() && offset >= self.preview_extent(rank) {
            offset -= self.preview_extent(rank);
            rank += 1;
        }
        motion.presented = (rank, offset.max(0.));
        self.picture_scroll.motion = Some(motion);
        (self.visible_rows[rank], offset.max(0.))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weighted_rail_is_reversible() {
        let scroll = Scroll {
            pictures: vec![0, 4, 5, 8],
            motion: None,
        };
        for rank in 0..=8 {
            for unit in scroll.base(rank)..scroll.base(rank + 1) {
                assert_eq!(scroll.rank(unit, 8), rank);
            }
            assert_eq!(scroll.base(rank + 1) - scroll.base(rank), scroll.span(rank));
        }
    }
}
