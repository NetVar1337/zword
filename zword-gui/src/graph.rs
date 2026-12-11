use std::collections::{HashMap, VecDeque};

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Role, Sense, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, pos2, vec2,
};

use crate::{
    engine::{Block, Graph, Source, same_source},
    gui_mcp::Zoom,
    panes::{ACCENT, BACKGROUND, BORDER, MUTED, OBSERVED, PANEL, SELECTED, TEXT},
};

const CARD: Vec2 = vec2(430.0, 112.0);
const GAP: Vec2 = vec2(40.0, 65.0);
const PAD: f32 = 55.0;

struct Layout {
    nodes: Vec<Pos2>,
    edges: Vec<(usize, usize)>,
    size: Vec2,
    omitted: usize,
}

impl Layout {
    fn arrange(blocks: &[Block], entry: &str) -> Self {
        let indices: HashMap<_, _> = blocks
            .iter()
            .enumerate()
            .map(|(index, block)| (block.start.as_str(), index))
            .collect();
        let mut edges = Vec::new();
        let mut outgoing = vec![Vec::new(); blocks.len()];
        let mut omitted = 0;
        for (from, block) in blocks.iter().enumerate() {
            for target in &block.successors {
                if let Some(&to) = indices.get(target.as_str()) {
                    outgoing[from].push(to);
                    edges.push((from, to));
                } else {
                    omitted += 1;
                }
            }
        }
        let mut levels = Vec::<Vec<usize>>::new();
        let mut visited = vec![false; blocks.len()];
        if let Some(root) = indices
            .get(entry)
            .copied()
            .or_else(|| (!blocks.is_empty()).then_some(0))
        {
            visited[root] = true;
            let mut pending = VecDeque::from([(root, 0)]);
            while let Some((node, level)) = pending.pop_front() {
                if levels.len() == level {
                    levels.push(Vec::new());
                }
                levels[level].push(node);
                for &next in &outgoing[node] {
                    if !visited[next] {
                        visited[next] = true;
                        pending.push_back((next, level + 1));
                    }
                }
            }
        }
        let mut disconnected = visited
            .iter()
            .enumerate()
            .filter_map(|(index, seen)| (!seen).then_some(index))
            .peekable();
        while disconnected.peek().is_some() {
            levels.push(disconnected.by_ref().take(3).collect());
        }
        let stride = CARD + GAP;
        let widest = levels.iter().map(Vec::len).max().unwrap_or(1) as f32;
        let size = vec2(
            widest * stride.x - GAP.x + 2.0 * PAD,
            levels.len().max(1) as f32 * stride.y - GAP.y + 2.0 * PAD,
        );
        let mut nodes = vec![Pos2::ZERO; blocks.len()];
        for (row, columns) in levels.iter().enumerate() {
            let start = PAD + (widest - columns.len() as f32) * stride.x / 2.0;
            for (col, &node) in columns.iter().enumerate() {
                nodes[node] = pos2(start + col as f32 * stride.x, PAD + row as f32 * stride.y);
            }
        }
        Self {
            nodes,
            edges,
            size,
            omitted,
        }
    }
}

pub(crate) struct GraphView {
    graph: Graph,
    layout: Layout,
    zoom: f32,
    center: bool,
    focus: Option<usize>,
    pan: Vec2,
    fit: bool,
}

impl GraphView {
    pub fn new(graph: Graph, entry: &str) -> Self {
        let layout = Layout::arrange(&graph.blocks, entry);
        Self {
            graph,
            layout,
            zoom: 1.0,
            center: true,
            focus: None,
            pan: Vec2::ZERO,
            fit: false,
        }
    }

    pub fn data(&self) -> &Graph {
        &self.graph
    }

    pub fn zoom_percent(&self) -> u32 {
        (self.zoom * 100.0).round() as u32
    }

    pub fn restore_zoom(&mut self, percent: u32) {
        self.zoom = percent.clamp(10, 200) as f32 / 100.0;
        self.center = true;
    }

    pub fn change_zoom(&mut self, zoom: Zoom) {
        let previous = self.zoom;
        self.zoom = match zoom {
            Zoom::In => (self.zoom * 1.25).min(2.0),
            Zoom::Out => (self.zoom / 1.25).max(0.1),
            Zoom::Reset => 1.0,
        };
        self.center |= self.zoom != previous;
    }

    pub fn focus(&mut self, index: usize) {
        self.focus = Some(index);
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        ready: bool,
        selected: Option<&Source>,
        revision: u64,
    ) -> Option<Source> {
        let available = ui.available_size().max(vec2(1.0, 1.0));
        let (canvas, response) = ui.allocate_exact_size(available, Sense::drag());
        let painter = ui.painter().with_clip_rect(canvas);
        painter.rect_filled(canvas, 0.0, BACKGROUND);

        if self.graph.blocks.is_empty() {
            painter.text(
                canvas.center(),
                Align2::CENTER_CENTER,
                "No basic blocks were returned.",
                FontId::proportional(13.0),
                MUTED,
            );
            return None;
        }

        if self.fit {
            self.zoom = ((canvas.width() - 48.0).max(1.0) / self.layout.size.x)
                .min((canvas.height() - 48.0).max(1.0) / self.layout.size.y)
                .clamp(0.1, 2.0);
            self.center = true;
            self.fit = false;
        }
        if let Some(index) = self
            .focus
            .take()
            .filter(|&index| index < self.layout.nodes.len())
        {
            let target = self.layout.nodes[index].to_vec2() + CARD / 2.0;
            self.pan = canvas.size() / 2.0 - target * self.zoom;
            self.center = false;
        } else if std::mem::take(&mut self.center) {
            let centered = (canvas.size() - self.layout.size * self.zoom) / 2.0;
            self.pan = vec2(centered.x, centered.y.max(0.0));
        }

        if response.dragged() {
            self.pan += response.drag_delta();
        }
        let (wheel, pointer) =
            ui.input(|input| (input.smooth_scroll_delta.y, input.pointer.hover_pos()));
        if let Some(pointer) = pointer.filter(|pointer| canvas.contains(*pointer)) {
            if wheel != 0.0 {
                let old = self.zoom;
                self.zoom = (old * (wheel * 0.002).exp()).clamp(0.1, 2.0);
                let anchor = pointer - canvas.min;
                self.pan = anchor - (anchor - self.pan) * (self.zoom / old);
            }
        }

        let s = self.zoom;
        let origin = canvas.min + self.pan;
        let spacing = (20.0 * s).max(12.0);
        let dot_start = pos2(
            canvas.left() + (origin.x - canvas.left()).rem_euclid(spacing),
            canvas.top() + (origin.y - canvas.top()).rem_euclid(spacing),
        );
        let dot_color = Color32::from_gray(48);
        let mut y = dot_start.y;
        while y < canvas.bottom() {
            let mut x = dot_start.x;
            while x < canvas.right() {
                painter.circle_filled(pos2(x, y), (0.8 * s).max(0.5), dot_color);
                x += spacing;
            }
            y += spacing;
        }
        let card = |node: usize| {
            Rect::from_min_size(origin + self.layout.nodes[node].to_vec2() * s, CARD * s)
        };
        for &(from, to) in &self.layout.edges {
            let a = card(from);
            let b = card(to);
            if !canvas.intersects(a.union(b).expand(46.0 * s)) {
                continue;
            }
            let (start, end, away, arrive) = if b.top() > a.bottom() {
                (
                    a.center_bottom(),
                    b.center_top(),
                    vec2(0.0, 26.0 * s),
                    vec2(0.0, -26.0 * s),
                )
            } else {
                let end = b.right_center()
                    + if from == to {
                        vec2(0.0, -26.0 * s)
                    } else {
                        Vec2::ZERO
                    };
                (
                    a.right_center(),
                    end,
                    vec2(36.0 * s, 0.0),
                    vec2(36.0 * s, 0.0),
                )
            };
            let control = end + arrive;
            let color = MUTED;
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                [start, start + away, control, end],
                false,
                Color32::TRANSPARENT,
                Stroke::new((1.2 * s).max(0.5), color),
            ));
            let direction = (end - control).normalized();
            let base = end - direction * (7.0 * s);
            let side = vec2(-direction.y, direction.x) * (3.25 * s);
            painter.add(egui::Shape::convex_polygon(
                vec![end, base + side, base - side],
                color,
                Stroke::NONE,
            ));
        }

        let mut picked = None;
        for (index, block) in self.graph.blocks.iter().enumerate() {
            let rect = card(index);
            if !canvas.intersects(rect) {
                continue;
            }
            let first = block
                .instructions
                .first()
                .map(|instruction| &instruction.source);
            let active = selected
                .zip(first)
                .is_some_and(|(selected, first)| same_source(selected, first));
            let sense = if ready && first.is_some() {
                Sense::click()
            } else {
                Sense::hover()
            };
            let response = ui.interact(
                rect.intersect(canvas),
                ui.make_persistent_id(("basic block", revision, &block.start)),
                sense,
            );
            response.widget_info(|| {
                WidgetInfo::labeled(
                    Role::Button,
                    ready && first.is_some(),
                    format!("Open block {}", block.start),
                )
            });
            let background = if active || response.hovered() {
                SELECTED
            } else {
                PANEL
            };
            let border = if active || response.has_focus() {
                ACCENT
            } else {
                BORDER
            };
            painter.rect(
                rect,
                3.0 * s,
                background,
                Stroke::new((s).max(0.5), border),
                StrokeKind::Inside,
            );
            let clipped = painter.with_clip_rect(canvas.intersect(rect.shrink(s)));
            let text = FontId::monospace(11.0 * s);
            clipped.text(
                rect.min + vec2(10.0, 7.0) * s,
                Align2::LEFT_TOP,
                &block.start,
                text.clone(),
                ACCENT,
            );
            clipped.text(
                rect.right_top() + vec2(-10.0, 7.0) * s,
                Align2::RIGHT_TOP,
                format!("{} insn", block.instructions.len()),
                text.clone(),
                MUTED,
            );
            clipped.hline(
                rect.x_range(),
                rect.top() + 25.0 * s,
                Stroke::new((s).max(0.5), BORDER),
            );
            for (line, instruction) in block.instructions.iter().take(4).enumerate() {
                let y = 32.0 + 17.0 * line as f32;
                let address_clip = clipped.with_clip_rect(canvas.intersect(Rect::from_min_max(
                    rect.min + vec2(9.0, y) * s,
                    rect.min + vec2(120.0, y + 16.0) * s,
                )));
                address_clip.text(
                    rect.min + vec2(10.0, y) * s,
                    Align2::LEFT_TOP,
                    &instruction.source.address,
                    text.clone(),
                    OBSERVED,
                );
                let bytes_clip = clipped.with_clip_rect(canvas.intersect(Rect::from_min_max(
                    rect.min + vec2(125.0, y) * s,
                    rect.min + vec2(245.0, y + 16.0) * s,
                )));
                bytes_clip.text(
                    rect.min + vec2(125.0, y) * s,
                    Align2::LEFT_TOP,
                    &instruction.source.bytes,
                    text.clone(),
                    MUTED,
                );
                clipped.text(
                    rect.min + vec2(250.0, y) * s,
                    Align2::LEFT_TOP,
                    &instruction.text,
                    text.clone(),
                    TEXT,
                );
            }
            if response.clicked() {
                picked = first.cloned();
            }
        }

        let controls =
            Rect::from_min_size(canvas.left_bottom() + vec2(12.0, -40.0), vec2(156.0, 28.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(controls), |ui| {
            ui.horizontal(|ui| {
                if ui.button("+").on_hover_text("Zoom in").clicked() {
                    self.change_zoom(Zoom::In);
                }
                if ui.button("−").on_hover_text("Zoom out").clicked() {
                    self.change_zoom(Zoom::Out);
                }
                if ui
                    .button("Fit")
                    .on_hover_text("Fit graph to view")
                    .clicked()
                {
                    self.fit = true;
                }
                if ui
                    .button(format!("{}%", self.zoom_percent()))
                    .on_hover_text("Reset zoom to 100%")
                    .clicked()
                {
                    self.change_zoom(Zoom::Reset);
                }
            });
        });
        let status = format!(
            "{} of {} blocks · {}{}",
            self.graph.blocks.len(),
            self.graph.total,
            self.graph.status,
            if self.layout.omitted > 0 {
                " · links outside preview"
            } else {
                ""
            }
        );
        painter.text(
            canvas.right_bottom() + vec2(-12.0, -12.0),
            Align2::RIGHT_BOTTOM,
            status,
            FontId::proportional(11.0),
            MUTED,
        );
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_share_a_level_and_cycles_do_not_duplicate_nodes() {
        let block = |start: &str, successors: &[&str]| Block {
            start: start.into(),
            successors: successors
                .iter()
                .map(|address| (*address).to_owned())
                .collect(),
            instructions: Vec::new(),
        };
        let blocks = [
            block("a", &["b", "c"]),
            block("b", &["d"]),
            block("c", &["d", "outside"]),
            block("d", &["a"]),
        ];
        let layout = Layout::arrange(&blocks, "a");
        assert_eq!(layout.nodes[1].y, layout.nodes[2].y);
        assert_ne!(layout.nodes[1].x, layout.nodes[2].x);
        assert!(layout.nodes[3].y > layout.nodes[2].y);
        assert!(layout.edges.contains(&(3, 0)));
        assert_eq!(layout.omitted, 1);
    }
}
