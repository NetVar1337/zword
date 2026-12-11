use std::borrow::Cow;

use eframe::egui::{
    self, Color32, Frame, Margin, RichText, ScrollArea, TextStyle, TextWrapMode, Ui,
};

use crate::{
    engine::{Binary, Function, Page, Reference, StringRow},
    navigation::{Location, hex_target},
};

pub(crate) const BACKGROUND: Color32 = Color32::from_rgb(6, 7, 10);
pub(crate) const PANEL: Color32 = Color32::from_rgb(10, 12, 17);
pub(crate) const BORDER: Color32 = Color32::from_rgb(32, 34, 39);
pub(crate) const TEXT: Color32 = Color32::from_rgb(233, 237, 243);
pub(crate) const MUTED: Color32 = Color32::from_rgb(154, 164, 178);
pub(crate) const ACCENT: Color32 = Color32::from_rgb(126, 200, 255);
pub(crate) const OBSERVED: Color32 = Color32::from_rgb(127, 214, 176);
pub(crate) const WARNING: Color32 = Color32::from_rgb(229, 192, 123);
pub(crate) const SELECTED: Color32 = Color32::from_rgb(23, 35, 46);
const SURFACE: Color32 = Color32::from_rgb(14, 17, 23);

pub(crate) fn theme(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "Inter".into(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/Inter.ttf")).into(),
    );
    fonts.font_data.insert(
        "JetBrains Mono".into(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/JetBrainsMono.ttf")).into(),
    );
    fonts
        .families
        .get_mut(&egui::FontFamily::Proportional)
        .unwrap()
        .insert(0, "Inter".into());
    fonts
        .families
        .get_mut(&egui::FontFamily::Monospace)
        .unwrap()
        .insert(0, "JetBrains Mono".into());
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.text_styles = [
        (TextStyle::Heading, egui::FontId::proportional(16.0)),
        (TextStyle::Body, egui::FontId::proportional(13.0)),
        (TextStyle::Button, egui::FontId::proportional(12.0)),
        (TextStyle::Small, egui::FontId::proportional(10.0)),
        (TextStyle::Monospace, egui::FontId::monospace(11.0)),
    ]
    .into();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = PANEL;
    style.visuals.window_fill = SURFACE;
    style.visuals.extreme_bg_color = BACKGROUND;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.weak_text_color = Some(MUTED);
    style.visuals.selection.bg_fill = SELECTED;
    style.visuals.selection.stroke = egui::Stroke::new(1.0, ACCENT);
    let widgets = &mut style.visuals.widgets;
    widgets.noninteractive.bg_stroke.color = BORDER;
    for widget in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        widget.corner_radius = egui::CornerRadius::same(4);
        widget.expansion = 0.0;
        widget.bg_stroke = egui::Stroke::new(1.0, BORDER);
        widget.fg_stroke.color = TEXT;
    }
    widgets.inactive.bg_fill = SURFACE;
    widgets.inactive.weak_bg_fill = SURFACE;
    widgets.hovered.bg_fill = Color32::from_rgb(20, 23, 29);
    widgets.hovered.weak_bg_fill = widgets.hovered.bg_fill;
    widgets.active.bg_fill = SELECTED;
    widgets.active.weak_bg_fill = SELECTED;
    widgets.open.bg_fill = SURFACE;
    widgets.open.weak_bg_fill = SURFACE;
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.floating_width = 6.0;
    ctx.set_global_style(style);
}

pub(crate) fn column() -> Frame {
    Frame::new()
        .fill(PANEL)
        .stroke(egui::Stroke::new(1.0, BORDER))
}

pub(crate) fn canvas() -> Frame {
    Frame::new()
        .fill(BACKGROUND)
        .stroke(egui::Stroke::new(1.0, BORDER))
}

pub(crate) fn band() -> Frame {
    Frame::new()
        .fill(SURFACE)
        .inner_margin(Margin::symmetric(12, 8))
}

pub(crate) fn badge(ui: &mut Ui, text: impl Into<RichText>) -> egui::Response {
    Frame::new()
        .fill(SELECTED)
        .corner_radius(4)
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(text.into().monospace().small().color(ACCENT))
        })
        .response
}

pub(crate) fn section(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).small().strong().color(MUTED));
}

pub(crate) fn tab(ui: &mut Ui, active: bool, text: &str) -> egui::Response {
    let text = RichText::new(text).color(if active { ACCENT } else { MUTED });
    ui.add(egui::Button::selectable(active, text))
}

pub(crate) fn overview(ui: &mut Ui, binary: &Binary, ready: bool) -> Option<String> {
    ui.add_space(12.0);
    section(ui, "BINARY IDENTITY");
    ui.heading(&binary.name);
    ui.weak("Header metadata and file identity reported by Zword.");
    ui.add_space(14.0);
    let info = &binary.observed;
    let mut jump = None;
    egui::Grid::new("binary overview")
        .num_columns(2)
        .spacing([18.0, 8.0])
        .show(ui, |ui| {
            ui.weak("Format");
            ui.monospace(info.kind.to_ascii_uppercase());
            ui.end_row();
            ui.weak("Architecture");
            ui.monospace(info.architecture.as_deref().unwrap_or("Not reported"));
            ui.end_row();
            ui.weak("File size");
            ui.monospace(format!("{} bytes", binary.size));
            ui.end_row();
            if let Some(segments) = info.segments {
                ui.weak("Segments");
                ui.monospace(segments.to_string());
                ui.end_row();
            }
            if let Some(base) = &info.image_base {
                ui.weak("Image base");
                ui.monospace(base);
                ui.end_row();
            }
            if let Some(entry) = &info.entry {
                ui.weak("Entry point");
                if ui
                    .add_enabled(
                        ready,
                        egui::Button::new(RichText::new(entry).monospace().color(ACCENT)),
                    )
                    .on_hover_text("Open the function at the entry point")
                    .clicked()
                {
                    jump = Some(entry.clone());
                }
                ui.end_row();
            }
            ui.weak("Function index");
            ui.label(&binary.functions.status);
            ui.end_row();
        });
    ui.add_space(14.0);
    section(ui, "SHA-256");
    ui.add(egui::Label::new(RichText::new(&binary.id).monospace()).wrap());
    if ui.button("Copy hash").clicked() {
        ui.ctx().copy_text(binary.id.clone());
    }
    jump
}

pub(crate) fn page_label<T>(page: &Page<T>) -> String {
    match page.total {
        Some(total) => format!("{} of {total} · {}", page.rows.len(), page.status),
        None => format!("{} loaded · {}", page.rows.len(), page.status),
    }
}

pub(crate) enum StringsAction {
    Search,
    More(usize),
    References(String),
}

fn display_string(text: &str) -> Cow<'_, str> {
    if !text.chars().any(char::is_control) {
        return Cow::Borrowed(text);
    }
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control() {
            output.extend(character.escape_default());
        } else {
            output.push(character);
        }
    }
    output.into()
}

pub(crate) fn strings(
    ui: &mut Ui,
    input: &mut String,
    page: Option<&Page<StringRow>>,
    revision: u64,
    ready: bool,
) -> Option<StringsAction> {
    ui.add_space(7.0);
    ui.horizontal_wrapped(|ui| {
        section(ui, "STRINGS");
        ui.weak("File text · Select a mapped address to inspect incoming references");
    });
    let search = ui
        .add_enabled_ui(ready, |ui| {
            ui.horizontal(|ui| {
                let field = ui.name_inputs("Search binary strings", |ui| {
                    ui.add(
                        egui::TextEdit::singleline(input)
                            .hint_text("Search strings…")
                            .desired_width((ui.available_width() - 86.0).clamp(80.0, 350.0))
                            .char_limit(256),
                    )
                });
                let submit = ui.button("Search").clicked();
                submit
                    || (field.lost_focus() && ui.input(|keys| keys.key_pressed(egui::Key::Enter)))
            })
        })
        .inner
        .inner;
    if search {
        return Some(StringsAction::Search);
    }
    let Some(page) = page else {
        ui.weak(if ready {
            "No string results yet. Select Search to load the index."
        } else {
            "Waiting for the string index…"
        });
        return None;
    };
    ui.weak(page_label(page));
    ui.separator();
    if page.rows.is_empty() {
        ui.weak("No matching strings in the available index.");
    }
    let mut action = None;
    let height = ui.text_style_height(&TextStyle::Monospace) + 6.0;
    ScrollArea::both()
        .id_salt(("binary strings", revision))
        .auto_shrink([false, false])
        .max_height(
            (ui.available_height() - if page.next.is_some() { 33.0 } else { 0.0 }).max(24.0),
        )
        .show_rows(ui, height, page.rows.len(), |ui, range| {
            for row in &page.rows[range] {
                ui.horizontal(|ui| {
                    ui.set_min_height(height);
                    let offset = format!("file +0x{:x}", row.file_offset);
                    if let Some(address) = &row.address {
                        if ui
                            .add_enabled(
                                ready,
                                egui::Button::new(RichText::new(address).monospace().color(ACCENT))
                                    .frame(false),
                            )
                            .on_hover_text("Find references to this string")
                            .clicked()
                        {
                            action = Some(StringsAction::References(address.clone()));
                        }
                    } else {
                        ui.weak(&offset);
                    }
                    ui.label(RichText::new(&row.encoding).small().weak())
                        .on_hover_text(row.section.as_deref().unwrap_or("No mapped section"));
                    let text = display_string(&row.text);
                    let tip = if row.text_truncated {
                        "Truncated by Zword. Right-click to copy the available text."
                    } else {
                        "Right-click to copy the string."
                    };
                    ui.add(
                        egui::Label::new(RichText::new(text.as_ref()).monospace())
                            .wrap_mode(TextWrapMode::Extend),
                    )
                    .on_hover_text(tip)
                    .context_menu(|ui| {
                        if ui.button("Copy string").clicked() {
                            ui.ctx().copy_text(row.text.clone());
                            ui.close();
                        }
                    });
                });
            }
        });
    if let Some(next) = page.next
        && ui
            .add_enabled(ready, egui::Button::new("More strings"))
            .clicked()
    {
        action = Some(StringsAction::More(next));
    }
    action
}

pub(crate) enum RefAction {
    Load,
    More(usize),
    Jump(String),
}

pub(crate) fn references(
    ui: &mut Ui,
    subject: Option<&str>,
    page: Option<&Page<Reference>>,
    ready: bool,
) -> Option<RefAction> {
    section(ui, "INCOMING REFERENCES");
    let Some(subject) = subject else {
        ui.weak("Select a function or an addressed string first.");
        return None;
    };
    ui.monospace(subject);
    ui.separator();
    let Some(page) = page else {
        if ready && ui.button("Load references").clicked() {
            return Some(RefAction::Load);
        }
        if !ready {
            ui.weak("Waiting for the reference index…");
        }
        return None;
    };
    ui.weak(page_label(page));
    if page.rows.is_empty() {
        ui.weak("No incoming references found in the available index.");
    }
    let height = ui.text_style_height(&TextStyle::Monospace) + 6.0;
    let mut action = None;
    ScrollArea::vertical()
        .id_salt(("references", subject))
        .auto_shrink([false, false])
        .max_height(
            (ui.available_height() - if page.next.is_some() { 33.0 } else { 0.0 }).max(24.0),
        )
        .show_rows(ui, height, page.rows.len(), |ui, range| {
            for row in &page.rows[range] {
                ui.horizontal(|ui| {
                    ui.set_min_height(height);
                    if ui
                        .add_enabled(
                            ready,
                            egui::Button::new(RichText::new(&row.source).monospace().color(ACCENT))
                                .frame(false),
                        )
                        .on_hover_text("Open the function containing this reference site")
                        .clicked()
                    {
                        action = Some(RefAction::Jump(row.source.clone()));
                    }
                    ui.weak(row.kind.replace('_', " "));
                });
            }
        });
    if let Some(next) = page.next
        && ui
            .add_enabled(ready, egui::Button::new("More references"))
            .clicked()
    {
        action = Some(RefAction::More(next));
    }
    action
}

pub(crate) enum QuickAction {
    Location(Location),
    Address(String),
    Search(String),
}

pub(crate) fn quick_open(
    ctx: &egui::Context,
    input: &mut String,
    focus: bool,
    functions: &[Function],
) -> (Option<QuickAction>, bool) {
    let modal = egui::Modal::new(egui::Id::unique("zword quick open"))
        .frame(
            Frame::new()
                .fill(SURFACE)
                .stroke(egui::Stroke::new(1.0, BORDER))
                .corner_radius(10)
                .inner_margin(15),
        )
        .show(ctx, |ui| {
            let width = (ctx.content_rect().width() - 48.0).clamp(220.0, 520.0);
            ui.set_width(width);
            ui.heading("Quick open");
            ui.weak("Jump to an exact hex address, pick a loaded function, or search all names.");
            let edit = ui.name_inputs("Quick open query", |ui| {
                ui.add_sized(
                    [width, 27.0],
                    egui::TextEdit::singleline(input)
                        .hint_text("Function name or 0x address")
                        .char_limit(256),
                )
            });
            if focus {
                edit.request_focus();
            }
            let value = input.trim();
            let target = hex_target(value);
            let looks_like_address = value.starts_with("0x") || value.starts_with("0X");
            let enter = edit.lost_focus() && ui.input(|keys| keys.key_pressed(egui::Key::Enter));
            if let Some(address) = target {
                let clicked = ui.button(format!("Jump to {address}")).clicked();
                if clicked || enter {
                    return Some(QuickAction::Address(address));
                }
            } else if looks_like_address {
                ui.colored_label(WARNING, "Enter a valid 64-bit hexadecimal address.");
            } else {
                let query = value.to_ascii_lowercase();
                for row in functions
                    .iter()
                    .filter(|row| {
                        query.is_empty() || row.label().to_ascii_lowercase().contains(&query)
                    })
                    .take(8)
                {
                    if ui
                        .add_sized(
                            [width, 22.0],
                            egui::Button::new(
                                RichText::new(format!("{}   {}", row.address, row.label()))
                                    .monospace(),
                            )
                            .truncate(),
                        )
                        .clicked()
                    {
                        return Some(QuickAction::Location(row.into()));
                    }
                }
                let clicked = ui
                    .add_enabled(
                        !value.is_empty(),
                        egui::Button::new("Search all function names"),
                    )
                    .clicked();
                if clicked || (!value.is_empty() && enter) {
                    return Some(QuickAction::Search(value.to_owned()));
                }
            }
            None
        });
    let close = modal.should_close();
    (modal.inner, close)
}
