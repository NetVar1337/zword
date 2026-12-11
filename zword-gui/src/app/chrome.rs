use eframe::egui::{
    self, Align, Layout, Rect, RichText, Role, Sense, Stroke, Ui, WidgetInfo, vec2,
};

use super::{BACK, Direction, Editor, FORWARD, OPEN, QUICK, Workspace};
use crate::panes::{self, ACCENT, BACKGROUND, BORDER, MUTED, SELECTED, TEXT};

const INSPECT: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::L);

#[derive(Clone, Copy)]
enum Icon {
    Code,
    Strings,
    Recon,
    Back,
    Forward,
    Inspector,
    Close,
}

fn icon(ui: &mut Ui, icon: Icon, label: &str, active: bool, enabled: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        vec2(32.0, 29.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    let paint = ui.painter();
    let hovered = enabled && (response.hovered() || response.has_focus());
    if active || hovered {
        paint.rect_filled(rect.shrink(1.0), 4.0, SELECTED);
    }
    if response.has_focus() {
        paint.rect_stroke(
            rect.shrink(1.0),
            4.0,
            Stroke::new(1.0, ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    let color = if active {
        ACCENT
    } else if hovered {
        TEXT
    } else if enabled {
        MUTED
    } else {
        MUTED.gamma_multiply(0.5)
    };
    let stroke = Stroke::new(1.4, color);
    let center = rect.center();
    let p = |x, y| center + vec2(x, y);
    let line = |a, b| paint.line_segment([a, b], stroke);
    match icon {
        Icon::Code => {
            line(p(-3.0, -5.0), p(-8.0, 0.0));
            line(p(-8.0, 0.0), p(-3.0, 5.0));
            line(p(3.0, -5.0), p(8.0, 0.0));
            line(p(8.0, 0.0), p(3.0, 5.0));
            line(p(2.0, -7.0), p(-2.0, 7.0));
        }
        Icon::Strings => {
            line(p(-7.0, -4.0), p(7.0, -4.0));
            line(p(-7.0, 0.0), p(4.0, 0.0));
            line(p(-7.0, 4.0), p(1.0, 4.0));
        }
        Icon::Recon => {
            paint.circle_stroke(center, 7.0, stroke);
            paint.circle_filled(p(0.0, -3.0), 0.9, color);
            line(p(0.0, -0.5), p(0.0, 4.0));
        }
        Icon::Back | Icon::Forward => {
            let d = if matches!(icon, Icon::Back) {
                -1.0
            } else {
                1.0
            };
            line(p(-6.0 * d, 0.0), p(6.0 * d, 0.0));
            line(p(1.0 * d, -5.0), p(6.0 * d, 0.0));
            line(p(6.0 * d, 0.0), p(1.0 * d, 5.0));
        }
        Icon::Inspector => {
            paint.rect_stroke(
                Rect::from_center_size(center, vec2(16.0, 12.0)),
                2.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            line(p(2.0, -6.0), p(2.0, 6.0));
        }
        Icon::Close => {
            line(p(-5.0, -5.0), p(5.0, 5.0));
            line(p(-5.0, 5.0), p(5.0, -5.0));
        }
    }
    response.on_hover_text(label)
}

fn mark(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let center = rect.center();
    for (radius, color) in [(size * 0.42, ACCENT), (size * 0.28, BORDER)] {
        let points = [
            center + vec2(0.0, -radius),
            center + vec2(radius, 0.0),
            center + vec2(0.0, radius),
            center + vec2(-radius, 0.0),
        ];
        ui.painter().add(egui::Shape::closed_line(
            points.into(),
            Stroke::new(1.0, color),
        ));
    }
    let r = 0.15 * size;
    ui.painter().add(egui::Shape::line(
        vec![
            center + vec2(-r, -r),
            center + vec2(r, -r),
            center + vec2(-r, r),
            center + vec2(r, r),
        ],
        Stroke::new(1.3, TEXT),
    ));
}

impl Workspace {
    pub(super) fn header(&mut self, ui: &mut Ui) {
        let ready = self.pending.is_none() && self.quick.is_none();
        let loaded = self.binary.is_some();
        let (mut open, mut quick, mut back, mut forward, mut inspector) = ui.input_mut(|keys| {
            (
                keys.consume_shortcut(&OPEN),
                keys.consume_shortcut(&QUICK),
                keys.consume_shortcut(&BACK),
                keys.consume_shortcut(&FORWARD),
                keys.consume_shortcut(&INSPECT),
            )
        });
        let mut close = false;
        let mut tab = self.editor;
        egui::MenuBar::new().ui(ui, |ui| {
            mark(ui, 20.0);
            ui.label(RichText::new("Zword").strong());
            ui.separator();
            ui.menu_button("File", |ui| {
                open |= menu_item(ui, ready, "Open Binary…", Some(&OPEN));
                close |= menu_item(ui, ready && loaded, "Close Binary", None);
            });
            ui.menu_button("Go", |ui| {
                quick |= menu_item(ui, ready && loaded, "Quick Open…", Some(&QUICK));
                back |= menu_item(
                    ui,
                    ready && self.trail.can_step(Direction::Back),
                    "Back",
                    Some(&BACK),
                );
                forward |= menu_item(
                    ui,
                    ready && self.trail.can_step(Direction::Forward),
                    "Forward",
                    Some(&FORWARD),
                );
            });
            ui.menu_button("View", |ui| {
                inspector |= menu_item(
                    ui,
                    loaded,
                    if self.inspector_visible {
                        "Hide Inspector"
                    } else {
                        "Show Inspector"
                    },
                    Some(&INSPECT),
                );
                ui.separator();
                for (mode, label) in MODES {
                    if menu_item(ui, ready && loaded, label, None) {
                        tab = mode;
                    }
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(controller) = &self.controller {
                    panes::badge(ui, "MCP")
                        .on_hover_text(format!("Local MCP · {}", controller.root().display()));
                }
            });
        });
        if let Some(binary) = &self.binary {
            ui.separator();
            ui.horizontal(|ui| {
                back |= icon(
                    ui,
                    Icon::Back,
                    "Back",
                    false,
                    ready && self.trail.can_step(Direction::Back),
                )
                .clicked();
                forward |= icon(
                    ui,
                    Icon::Forward,
                    "Forward",
                    false,
                    ready && self.trail.can_step(Direction::Forward),
                )
                .clicked();
                ui.add(egui::Label::new(RichText::new(&binary.name).strong()).truncate())
                    .on_hover_text(&binary.id);
                panes::badge(ui, binary.observed.kind.to_ascii_uppercase());
                if let Some(arch) = &binary.observed.architecture {
                    panes::badge(ui, arch.as_str());
                }
                if let Some(count) = binary.functions.total {
                    panes::badge(ui, format!("{count} functions"));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close |= icon(ui, Icon::Close, "Close binary", false, ready).clicked();
                    inspector |= icon(
                        ui,
                        Icon::Inspector,
                        "Toggle inspector",
                        self.inspector_visible,
                        true,
                    )
                    .clicked();
                    quick |= ui
                        .add_enabled(ready, egui::Button::new("Quick Open…"))
                        .on_hover_text(ui.ctx().format_shortcut(&QUICK))
                        .clicked();
                });
            });
        }
        if inspector && loaded {
            self.inspector_visible = !self.inspector_visible;
            if self.inspector_visible {
                self.set_inspector(self.inspector);
            } else {
                self.remember();
            }
        }
        if !ready {
            return;
        }
        if open {
            self.picker();
        } else if close {
            self.clear_document();
        } else if quick && loaded {
            self.open_quick();
        } else if back {
            self.step_history(Direction::Back);
        } else if forward {
            self.step_history(Direction::Forward);
        } else if tab != self.editor {
            self.set_editor(tab);
        }
    }

    pub(super) fn activity(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            let analysis = is_analysis(self.editor);
            let ready = self.pending.is_none();
            if icon(ui, Icon::Code, "Analysis", analysis, ready).clicked() && !analysis {
                self.set_editor(self.analysis_editor);
            }
            if icon(
                ui,
                Icon::Strings,
                "Strings",
                self.editor == Editor::Strings,
                ready,
            )
            .clicked()
            {
                self.set_editor(Editor::Strings);
            }
            if icon(
                ui,
                Icon::Recon,
                "Recon",
                self.editor == Editor::Overview,
                ready,
            )
            .clicked()
            {
                self.set_editor(Editor::Overview);
            }
        });
    }

    pub(super) fn editor_tabs(&mut self, ui: &mut Ui) {
        let ready = self.pending.is_none() && self.quick.is_none();
        let mut next = self.editor;
        ui.add_enabled_ui(ready, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (mode, label) in [
                    (self.analysis_editor, "Analysis"),
                    (Editor::Strings, "Strings"),
                    (Editor::Overview, "Recon"),
                ] {
                    let active = if is_analysis(mode) {
                        is_analysis(self.editor)
                    } else {
                        self.editor == mode
                    };
                    if panes::tab(ui, active, label).clicked() {
                        next = mode;
                    }
                }
                if is_analysis(self.editor) {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        for (mode, label) in [
                            (Editor::Pseudocode, "Decompile"),
                            (Editor::Graph, "Graph"),
                            (Editor::Disassembly, "Linear"),
                        ] {
                            if panes::tab(ui, self.editor == mode, label).clicked() {
                                next = mode;
                            }
                        }
                    });
                }
            });
        });
        ui.separator();
        if next != self.editor {
            self.set_editor(next);
        }
    }

    pub(super) fn welcome(&mut self, ui: &mut Ui) {
        let enabled = self.pending.is_none();
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.18).max(20.0));
            mark(ui, 82.0);
            ui.add_space(13.0);
            ui.label(RichText::new("Zword").size(30.0).strong());
            ui.weak("Explore a binary with Zword’s local analysis engine.");
            ui.add_space(20.0);
            let button =
                egui::Button::new(RichText::new("Open Binary…").strong().color(BACKGROUND))
                    .fill(TEXT)
                    .min_size(vec2(142.0, 36.0));
            if ui.add_enabled(enabled, button).clicked() {
                self.picker();
            }
            ui.add_space(7.0);
            ui.weak(ui.ctx().format_shortcut(&OPEN));
        });
    }
}

pub(super) fn is_analysis(editor: Editor) -> bool {
    matches!(
        editor,
        Editor::Pseudocode | Editor::Disassembly | Editor::Graph
    )
}

const MODES: [(Editor, &str); 5] = [
    (Editor::Disassembly, "Linear Disassembly"),
    (Editor::Graph, "Control Flow Graph"),
    (Editor::Pseudocode, "Decompile"),
    (Editor::Strings, "Strings"),
    (Editor::Overview, "Recon"),
];

fn menu_item(
    ui: &mut Ui,
    enabled: bool,
    label: &str,
    shortcut: Option<&egui::KeyboardShortcut>,
) -> bool {
    let mut button = egui::Button::new(label).frame(false);
    if let Some(keys) = shortcut {
        button = button.shortcut_text(ui.ctx().format_shortcut(keys));
    }
    let clicked = ui.add_enabled(enabled, button).clicked();
    if clicked {
        ui.close();
    }
    clicked
}
