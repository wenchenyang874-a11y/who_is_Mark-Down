use std::collections::{HashMap, HashSet, VecDeque};

use wimd_markdown::{Graphic, Layout};

use crate::images::Pixels;

const MAX_ELEMENTS: usize = 192;
const MAX_BYTES: usize = 48 * 1024 * 1024;

#[derive(Default)]
pub struct Assets {
    pub ready: HashMap<Graphic, Option<Pixels>>,
    in_flight: HashSet<(u64, Graphic)>,
    history: VecDeque<Graphic>,
    bytes: usize,
    band: Option<(usize, usize)>,
    backward: bool,
    visible: HashSet<Graphic>,
    priority: Vec<Graphic>,
    attempted: HashSet<Graphic>,
}

impl Assets {
    pub fn reset(&mut self) {
        self.ready.clear();
        self.history.clear();
        self.bytes = 0;
        self.replan();
        // Keep outstanding tickets until their workers exit, even after a document switch.
    }

    pub fn replan(&mut self) {
        self.band = None;
        self.priority.clear();
        self.visible.clear();
        self.attempted.clear();
    }

    pub fn plan(&mut self, layout: &Layout, rows: &[usize], anchor: usize, count: usize) {
        let first = rows.partition_point(|&row| row < anchor);
        let end = first.saturating_add(count.clamp(12, 96)).min(rows.len());
        if self.band == Some((first, end)) {
            return;
        }
        if let Some((old, _)) = self.band
            && old != first
        {
            self.backward = first < old;
        }
        if self.band.is_none_or(|(old, _)| old != first) {
            self.attempted.clear();
        }
        self.band = Some((first, end));
        self.priority.clear();
        self.visible.clear();
        // The top inset can still show the preceding picture. Treat it as
        // visible for eviction and repaint when its asynchronous load finishes.
        let begin = if first > 0
            && matches!(
                &layout.blocks()[rows[first - 1]].content,
                wimd_markdown::BlockContent::Graphic {
                    graphic: Graphic::Image(_) | Graphic::Mermaid(_),
                    ..
                }
            ) {
            first - 1
        } else {
            first
        };
        let visible = rows[begin..end].iter().copied();
        let above = rows[first.saturating_sub(22)..begin].iter().rev().copied();
        let below = rows[end..rows.len().min(end + 36)].iter().copied();
        let mut seen = HashSet::new();
        for row in visible {
            for graphic in layout.blocks()[row].content.graphics() {
                if seen.insert(graphic.clone()) {
                    self.visible.insert(graphic.clone());
                    self.priority.push(graphic.clone());
                }
                if self.priority.len() >= MAX_ELEMENTS {
                    return;
                }
            }
        }
        let (ahead, behind): (
            Box<dyn Iterator<Item = usize>>,
            Box<dyn Iterator<Item = usize>>,
        ) = if self.backward {
            (Box::new(above), Box::new(below))
        } else {
            (Box::new(below), Box::new(above))
        };
        for row in ahead.chain(behind) {
            for graphic in layout.blocks()[row].content.graphics() {
                if seen.insert(graphic.clone()) {
                    self.priority.push(graphic.clone());
                }
                if self.priority.len() >= MAX_ELEMENTS {
                    return;
                }
            }
        }
    }

    pub fn request(&mut self, epoch: u64) -> Vec<(Graphic, bool)> {
        let mut capacity = [2_usize, 2, 1];
        for (_, graphic) in &self.in_flight {
            let slot = &mut capacity[lane(graphic)];
            *slot = slot.saturating_sub(1);
        }
        let mut requests = Vec::new();
        for graphic in &self.priority {
            let slot = &mut capacity[lane(graphic)];
            if *slot == 0
                || self.ready.contains_key(graphic)
                || self.attempted.contains(graphic)
                || !self.in_flight.insert((epoch, graphic.clone()))
            {
                continue;
            }
            self.attempted.insert(graphic.clone());
            requests.push((graphic.clone(), self.visible.contains(graphic)));
            *slot -= 1;
        }
        requests
    }

    pub fn finish(
        &mut self,
        epoch: u64,
        graphic: Graphic,
        pixels: Option<Pixels>,
        current: bool,
    ) -> bool {
        self.in_flight.remove(&(epoch, graphic.clone()));
        if !current {
            return false;
        }
        let mut repaint = self.visible.contains(&graphic);
        self.bytes += cost(&pixels);
        self.history.push_back(graphic.clone());
        self.ready.insert(graphic, pixels);
        while self.ready.len() > MAX_ELEMENTS || self.bytes > MAX_BYTES {
            let victim = self
                .history
                .iter()
                .position(|key| !self.visible.contains(key))
                .unwrap_or(0);
            let key = self
                .history
                .remove(victim)
                .expect("cache entries have an eviction order");
            if let Some(pixels) = self.ready.remove(&key) {
                self.bytes -= cost(&pixels);
                repaint |= self.visible.contains(&key);
            }
        }
        repaint
    }
}

fn lane(graphic: &Graphic) -> usize {
    match graphic {
        Graphic::Math { .. } => 0,
        Graphic::Image(source)
            if source.split_once(':').is_some_and(|(scheme, _)| {
                scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
            }) =>
        {
            2
        }
        _ => 1,
    }
}

fn cost(pixels: &Option<Pixels>) -> usize {
    pixels.as_ref().map_or(0, |image| image.values.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wimd_markdown::Document;

    #[test]
    fn picture_tail_repaints_after_the_anchor_moves() {
        let layout = Layout::from_document(&Document::parse("![a](a.png)\n\nnext paragraph"));
        let rows = layout.visible_rows(&HashSet::new());
        let mut assets = Assets::default();
        assets.plan(&layout, &rows, 0, 2);
        let (picture, visible) = assets.request(1).pop().unwrap();
        assert!(visible);
        assets.plan(&layout, &rows, 1, 1);
        assert!(assets.finish(1, picture, None, true));
    }

    #[test]
    fn new_viewport_reprioritizes_without_evicting_loaded_items() {
        let layout = Layout::from_document(&Document::parse(&format!(
            "$$a$$\n\n$$b$$\n\n![slow](https://example.test/a.png)\n\n{}$$c$$\n\n![local](near.png)\n\n$$d$$\n",
            "paragraph\n\n".repeat(90)
        )));
        let rows = layout.visible_rows(&HashSet::new());
        let mut assets = Assets::default();
        assets.plan(&layout, &rows, 0, 16);
        let active = assets.request(1);
        assert_eq!(active.len(), 3);
        assets.plan(&layout, &rows, 93, 16);
        let next = assets.request(1);
        assert!(
            matches!(&next[..], [(Graphic::Image(source), true)] if source.as_ref() == "near.png")
        );
        assert!(!assets.finish(1, active[0].0.clone(), None, true));
        assert!(
            matches!(&assets.request(1)[..], [(Graphic::Math { source, .. }, true)] if source.as_ref() == "c")
        );
        assets.plan(&layout, &rows, 0, 16);
        assert!(assets.ready.contains_key(&active[0].0));
        assert!(assets.request(1).is_empty());
    }
}
