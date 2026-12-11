use std::{mem, path::PathBuf};

use eframe::egui;

use super::{Editor, Workspace};
use crate::{
    engine::Binary,
    session::{Document, WindowLayout},
    worker::Request,
};

#[derive(Clone, Copy)]
enum Step {
    Opening,
    Functions,
    Strings,
    Tab,
    Graph,
    Zoom,
    Evidence,
    Inspector,
    Done,
}

pub(super) struct Recovery {
    document: Document,
    step: Step,
}

impl Workspace {
    pub(super) fn begin_restore(&mut self) {
        let Some(document) = self.session.saved.take() else {
            return;
        };
        let controller = self.controller.as_ref().expect("MCP workspace");
        match controller.open_sample(&document.sample) {
            Ok(path) => {
                self.recovery = Some(Recovery {
                    document,
                    step: Step::Opening,
                });
                self.send(Request::Open(path), "Restoring previous sample");
            }
            Err(error) => self.error = Some(format!("Previous sample was not restored: {error:#}")),
        }
    }

    pub(super) fn opened(&mut self, binary: Binary, path: PathBuf) {
        let recovery = self.recovery.take();
        self.clear_document();
        if let Some(mut recovery) = recovery {
            if !binary.id.eq_ignore_ascii_case(&recovery.document.binary_id) {
                self.error = Some("Previous sample was not restored: its SHA-256 changed. Open it again to analyze the new file.".into());
                return;
            }
            self.trail = mem::take(&mut recovery.document.trail);
            recovery.step = Step::Functions;
            self.recovery = Some(recovery);
        }
        let has_functions = !binary.functions.rows.is_empty();
        self.binary = Some(binary);
        self.opened_sample = Some(path);
        if self.trail.current().is_some() {
            self.load_location();
        } else if has_functions {
            self.select(0);
        }
    }

    pub(super) fn advance_restore(&mut self) {
        while self.pending.is_none() {
            let Some(mut recovery) = self.recovery.take() else {
                return;
            };
            let data = &mut recovery.document;
            recovery.step = match recovery.step {
                Step::Opening => return,
                Step::Functions => {
                    if !data.function_query.is_empty() {
                        self.search.clone_from(&data.function_query);
                        self.load_functions(mem::take(&mut data.function_query), 0);
                    }
                    Step::Strings
                }
                Step::Strings => {
                    self.string_input = mem::take(&mut data.string_query);
                    if data.tab == Editor::Strings || !self.string_input.is_empty() {
                        self.load_strings(0);
                    }
                    Step::Tab
                }
                Step::Tab => {
                    self.set_editor(data.tab);
                    Step::Graph
                }
                Step::Graph => {
                    if data.graph_zoom.is_some()
                        && self.graph.is_none()
                        && data.tab != Editor::Graph
                    {
                        self.load_graph();
                    }
                    Step::Zoom
                }
                Step::Zoom => {
                    if let (Some(graph), Some(zoom)) = (&mut self.graph, data.graph_zoom) {
                        graph.restore_zoom(zoom);
                    }
                    Step::Evidence
                }
                Step::Evidence => {
                    if let Some(source) = data.citation.take() {
                        self.select_citation(source);
                    }
                    Step::Inspector
                }
                Step::Inspector => {
                    self.inspector_visible = data.inspector_visible;
                    self.reference_subject = data.reference_subject.take();
                    self.set_inspector(data.inspector);
                    Step::Done
                }
                Step::Done => {
                    self.remember();
                    return;
                }
            };
            self.recovery = Some(recovery);
        }
    }

    pub(super) fn worker_error(&mut self, error: String) {
        self.error = Some(if self.recovery.take().is_some() {
            format!("Previous workspace could not be fully restored: {error}")
        } else {
            error
        });
    }

    pub(super) fn remember(&mut self) {
        if self.controller.is_some() {
            self.session.remember();
        }
    }

    fn saved_document(&self) -> Option<Document> {
        let binary = self.binary.as_ref()?;
        let samples = self.controller.as_ref()?.root();
        let sample = self
            .opened_sample
            .as_ref()?
            .strip_prefix(samples)
            .ok()?
            .to_owned();
        Some(Document {
            sample,
            binary_id: binary.id.clone(),
            trail: self.trail.saved(),
            tab: self.editor,
            inspector: self.inspector,
            inspector_visible: self.inspector_visible,
            reference_subject: self.reference_subject.clone(),
            function_query: self.query.clone(),
            string_query: self.string_query.clone(),
            graph_zoom: self.graph.as_ref().map(|graph| graph.zoom_percent()),
            citation: self.citation.clone(),
        })
    }

    pub(super) fn checkpoint(&mut self, force: bool) {
        if !self.session.due(force)
            || self.controller.is_some() && (self.pending.is_some() || self.recovery.is_some())
        {
            return;
        }
        let document = self.saved_document();
        if let Err(error) = self.session.save(document) {
            self.error = Some(format!("Could not save the workspace: {error:#}"));
        }
    }

    pub(super) fn layout(&self) -> WindowLayout {
        self.session.layout
    }

    pub(super) fn record_window_geometry(&mut self, ctx: &egui::Context) {
        let mut layout = self.session.layout;
        ctx.input(|input| {
            let viewport = input.viewport();
            if let Some(maximized) = viewport.maximized {
                layout.maximized = maximized;
            }
            if !layout.maximized && viewport.minimized != Some(true) {
                if let Some(rect) = viewport.outer_rect {
                    let position = rect.min * input.pixels_per_point();
                    if position.x.is_finite() && position.y.is_finite() {
                        layout.position_px =
                            Some([position.x.round() as i32, position.y.round() as i32]);
                    }
                }
                let Some(rect) = viewport.inner_rect else {
                    return;
                };
                let size = rect.size();
                if size.x.is_finite() && size.y.is_finite() && size.x >= 819.0 && size.y >= 479.0 {
                    layout.width = size.x.round() as u32;
                    layout.height = size.y.round() as u32;
                }
            }
        });
        if let Some(delay) = self.session.resize(layout) {
            ctx.request_repaint_after(delay);
        }
        // egui-winit does not request a repaint when only the window position changes.
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }

    pub(super) fn record_layout(
        &mut self,
        ctx: &egui::Context,
        functions: f32,
        inspector: Option<f32>,
    ) {
        let mut layout = self.session.layout;
        layout.functions = functions.round() as u32;
        if let Some(width) = inspector {
            layout.inspector = width.round() as u32;
        }
        if let Some(delay) = self.session.resize(layout) {
            ctx.request_repaint_after(delay);
        }
    }
}
