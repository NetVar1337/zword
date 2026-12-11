mod chrome;
mod control;
mod restore;

use std::{
    path::PathBuf,
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};

use anyhow::Result;
use eframe::egui::{self, RichText, ScrollArea, TextStyle, TextWrapMode};

use crate::{
    engine::{Binary, Decompilation, Page, Reference, Source, StringRow, same_source},
    graph::GraphView,
    gui_mcp::{Controller, InspectorTab as Inspector, Tab as Editor},
    navigation::{Direction, Location, Trail},
    panes::{self, ACCENT, OBSERVED, QuickAction, RefAction, SELECTED, StringsAction, WARNING},
    session::Session,
    worker::{Reply, Request, Worker},
};

const OPEN: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::O);
const QUICK: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::P);
const BACK: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::ALT, egui::Key::ArrowLeft);
const FORWARD: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::ALT, egui::Key::ArrowRight);

const FILTER_DELAY: Duration = Duration::from_millis(180);

#[derive(Default)]
struct QuickOpen {
    input: String,
    focused: bool,
}

fn merge_page<T>(current: &mut Option<Page<T>>, mut next: Page<T>, append: bool) {
    if append && let Some(current) = current {
        current.rows.append(&mut next.rows);
        current.next = next.next;
        current.status = next.status;
        current.total = next.total;
    } else {
        *current = Some(next);
    }
}

pub(crate) struct Workspace {
    worker: Worker,
    controller: Option<Controller>,
    session: Session,
    recovery: Option<restore::Recovery>,
    opened_sample: Option<PathBuf>,
    pending: Option<&'static str>,
    binary: Option<Binary>,
    trail: Trail,
    code: Option<Decompilation>,
    graph: Option<GraphView>,
    citation: Option<Source>,
    jump: Option<usize>,
    search: String,
    filter_at: Option<Instant>,
    query: String,
    list_revision: u64,
    code_revision: u64,
    editor: Editor,
    analysis_editor: Editor,
    inspector: Inspector,
    inspector_visible: bool,
    quick: Option<QuickOpen>,
    string_input: String,
    string_query: String,
    strings: Option<Page<StringRow>>,
    strings_revision: u64,
    reference_subject: Option<String>,
    references: Option<Page<Reference>>,
    error: Option<String>,
}

impl Workspace {
    pub fn new(
        ctx: &egui::Context,
        data: PathBuf,
        open: Option<PathBuf>,
        mut session: Session,
    ) -> Result<Self> {
        let worker = Worker::start(ctx.clone(), data)?;
        let controller = session
            .samples
            .as_deref()
            .map(|root| Controller::start(ctx, root))
            .transpose()?;
        let warning = session.warning.take();
        panes::theme(ctx);
        let mut app = Self {
            worker,
            controller,
            session,
            recovery: None,
            opened_sample: None,
            pending: None,
            binary: None,
            trail: Trail::default(),
            code: None,
            graph: None,
            citation: None,
            jump: None,
            search: String::new(),
            filter_at: None,
            query: String::new(),
            list_revision: 0,
            code_revision: 0,
            editor: Editor::Pseudocode,
            analysis_editor: Editor::Pseudocode,
            inspector: Inspector::Evidence,
            inspector_visible: true,
            quick: None,
            string_input: String::new(),
            string_query: String::new(),
            strings: None,
            strings_revision: 0,
            reference_subject: None,
            references: None,
            error: warning,
        };
        if let Some(path) = open {
            app.send(Request::Open(path), "Opening binary");
        } else {
            app.begin_restore();
        }
        Ok(app)
    }

    fn send(&mut self, request: Request, task: &'static str) {
        if self.pending.is_some() {
            return;
        }
        if self.worker.requests.send(request).is_ok() {
            self.error = None;
            self.pending = Some(task);
        } else {
            self.error =
                Some("The analysis worker stopped. Restart Zword GUI to reconnect.".into());
        }
    }

    fn clear_document(&mut self) {
        self.binary = None;
        self.opened_sample = None;
        self.recovery = None;
        self.trail = Trail::default();
        self.code = None;
        self.graph = None;
        self.citation = None;
        self.jump = None;
        self.search.clear();
        self.filter_at = None;
        self.query.clear();
        self.editor = Editor::Pseudocode;
        self.analysis_editor = self.editor;
        self.inspector = Inspector::Evidence;
        self.quick = None;
        self.string_input.clear();
        self.string_query.clear();
        self.strings = None;
        self.reference_subject = None;
        self.references = None;
        self.list_revision += 1;
        self.code_revision += 1;
        self.strings_revision += 1;
        self.error = None;
        self.remember();
    }

    fn step_history(&mut self, direction: Direction) -> bool {
        if self.trail.step(direction).is_none() {
            return false;
        }
        self.load_location();
        true
    }

    fn set_editor(&mut self, tab: Editor) {
        self.editor = tab;
        if chrome::is_analysis(tab) {
            self.analysis_editor = tab;
        }
        self.remember();
        match tab {
            Editor::Strings if self.strings.is_none() => self.load_strings(0),
            Editor::Graph if self.graph.is_none() => self.load_graph(),
            _ => {}
        }
    }

    fn set_inspector(&mut self, tab: Inspector) {
        self.inspector = tab;
        self.remember();
        if self.inspector_visible
            && tab == Inspector::References
            && self.pending.is_none()
            && self.references.is_none()
        {
            self.load_references(0);
        }
    }

    fn load_functions(&mut self, query: String, from: usize) {
        if from == 0 {
            self.filter_at = None;
        }
        if let Some(binary) = &self.binary {
            self.send(
                Request::Functions {
                    id: binary.id.clone(),
                    query,
                    from,
                },
                "Loading functions",
            );
        }
    }

    fn load_code_page(&mut self, from: usize) {
        if let (Some(binary), Some(code)) = (&self.binary, &self.code) {
            self.send(
                Request::MoreCode {
                    id: binary.id.clone(),
                    entry: code.address.clone(),
                    pin: code.decompilation.artifact_id.clone(),
                    from,
                },
                "Loading saved pseudocode",
            );
        }
    }

    fn select(&mut self, index: usize) {
        if let Some(row) = self
            .binary
            .as_ref()
            .and_then(|binary| binary.functions.rows.get(index))
        {
            self.navigate(row.into());
        }
    }

    fn navigate(&mut self, location: Location) {
        self.trail.visit(location);
        self.load_location();
    }

    fn load_location(&mut self) {
        let (Some(binary), Some(location)) = (&self.binary, self.trail.current()) else {
            return;
        };
        let id = binary.id.clone();
        let address = location.address.clone();
        self.editor = self.analysis_editor;
        self.inspector = Inspector::Evidence;
        self.reference_subject = Some(address.clone());
        self.references = None;
        self.code = None;
        self.graph = None;
        self.citation = None;
        self.jump = None;
        self.code_revision += 1;
        self.remember();
        self.send(Request::Decompile { id, address }, "Decompiling function");
    }

    fn load_graph(&mut self) {
        if let (Some(binary), Some(code)) = (&self.binary, &self.code)
            && let Some(pin) = &code.decompilation.graph_artifact_id
        {
            self.send(
                Request::Graph {
                    id: binary.id.clone(),
                    entry: code.address.clone(),
                    pin: pin.clone(),
                },
                "Loading control flow",
            );
        }
    }

    fn jump_to(&mut self, address: String) {
        if let Some(binary) = &self.binary {
            self.send(
                Request::FindAddress {
                    id: binary.id.clone(),
                    address,
                },
                "Locating function",
            );
        }
    }

    fn load_strings(&mut self, from: usize) {
        let Some(binary) = &self.binary else {
            return;
        };
        if from == 0 {
            self.string_query = self.string_input.trim().to_owned();
            self.strings = None;
            self.strings_revision += 1;
        }
        self.send(
            Request::Strings {
                id: binary.id.clone(),
                query: self.string_query.clone(),
                from,
            },
            "Loading strings",
        );
        if from == 0 {
            self.remember();
        }
    }

    fn show_references(&mut self, address: String) {
        self.inspector = Inspector::References;
        self.inspector_visible = true;
        self.remember();
        if self.reference_subject.as_deref() != Some(&address) {
            self.reference_subject = Some(address);
            self.references = None;
        }
        if self.references.is_none() {
            self.load_references(0);
        }
    }

    fn load_references(&mut self, from: usize) {
        if let (Some(binary), Some(address)) = (&self.binary, &self.reference_subject) {
            self.send(
                Request::References {
                    id: binary.id.clone(),
                    address: address.clone(),
                    from,
                },
                "Loading references",
            );
        }
    }

    fn open_quick(&mut self) {
        if self.binary.is_some() && self.pending.is_none() && self.quick.is_none() {
            self.quick = Some(QuickOpen::default());
        }
    }

    fn quick_open(&mut self, ctx: &egui::Context) {
        let (Some(quick), Some(binary)) = (&mut self.quick, &self.binary) else {
            return;
        };
        let (action, close) = panes::quick_open(
            ctx,
            &mut quick.input,
            !quick.focused,
            &binary.functions.rows,
        );
        quick.focused = true;
        if close || action.is_some() {
            self.quick = None;
        }
        match action {
            Some(QuickAction::Location(location)) => self.navigate(location),
            Some(QuickAction::Address(address)) => self.jump_to(address),
            Some(QuickAction::Search(query)) => {
                self.search.clone_from(&query);
                self.load_functions(query, 0);
            }
            None => {}
        }
    }

    fn apply(&mut self, reply: Reply) {
        match reply {
            Reply::Opened { binary, path } => self.opened(binary, path),
            Reply::Functions {
                query,
                append,
                mut page,
            } => {
                let binary = self.binary.as_mut().expect("active image");
                if append {
                    binary.functions.rows.append(&mut page.rows);
                } else {
                    binary.functions.rows = page.rows;
                    self.list_revision += 1;
                }
                binary.functions.next = page.next;
                binary.functions.status = page.status;
                binary.functions.total = page.total;
                self.query = query;
                if !append {
                    self.remember();
                }
            }
            Reply::Located(function) => self.navigate(Location::from(&function)),
            Reply::Strings { append, page } => merge_page(&mut self.strings, page, append),
            Reply::References { append, page } => merge_page(&mut self.references, page, append),
            Reply::Decompiled(code) => {
                self.code = Some(code);
                if self.editor == Editor::Graph {
                    self.load_graph();
                }
            }
            Reply::Graph(graph) => {
                let code = self.code.as_ref().expect("active graph function");
                self.graph = Some(GraphView::new(graph, &code.address));
            }
            Reply::MoreCode(mut page) => {
                let code = self.code.as_mut().expect("active pseudocode");
                code.lines.append(&mut page.rows);
                code.next_offset = page.next;
            }
            Reply::Instruction(row) => {
                let rows = &mut self
                    .code
                    .as_mut()
                    .expect("active disassembly")
                    .instruction_evidence
                    .rows;
                let key = |address: &str| {
                    u64::from_str_radix(address.trim_start_matches("0x"), 16).unwrap_or(u64::MAX)
                };
                let position = rows
                    .partition_point(|entry| key(&entry.source.address) < key(&row.source.address));
                self.citation = Some(row.source.clone());
                rows.insert(position, row);
                self.jump = Some(position);
                self.remember();
            }
        }
    }

    fn footer(&self, ui: &mut egui::Ui) {
        if let Some(error) = &self.error {
            ui.colored_label(WARNING, error);
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(task) = self.pending {
                ui.spinner();
                ui.label(task);
            } else if let Some(code) = &self.code {
                ui.monospace(&code.address);
                ui.separator();
                ui.label(format!("{} pseudocode", code.decompilation.status));
                if let Some(ir) = &code.decompilation.ir_status {
                    ui.label(format!("· {ir} IR"));
                }
            } else {
                ui.weak("Ready · Local analysis only");
            }
            if let Some(binary) = &self.binary {
                ui.separator();
                ui.weak(format!("Zword MCP {}", binary.version));
            }
        });
    }

    fn functions(&mut self, ui: &mut egui::Ui) {
        panes::section(ui, "FUNCTIONS");
        let Some(binary) = &self.binary else {
            ui.weak("Open a binary to browse functions.");
            return;
        };
        let ready = self.pending.is_none();
        let page = &binary.functions;
        let field = ui.name_inputs("Filter functions by name", |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Filter functions…")
                    .char_limit(256)
                    .desired_width(f32::INFINITY),
            )
        });
        let submit = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        if submit || field.changed() {
            let delay = if submit { Duration::ZERO } else { FILTER_DELAY };
            self.filter_at = Some(Instant::now() + delay);
            ui.ctx().request_repaint_after(delay);
        }
        let count = page.rows.len();
        ui.weak(panes::page_label(page));
        let row_height = ui.text_style_height(&TextStyle::Monospace) + 6.0;
        let more = page.next;
        let mut picked = None;
        if count == 0 {
            ui.weak("No matching functions in the available index.");
        } else {
            ScrollArea::vertical()
                .id_salt(("functions", self.list_revision))
                .auto_shrink([false, false])
                .max_height(
                    (ui.available_height() - if more.is_some() { 34.0 } else { 0.0 }).max(24.0),
                )
                .show_rows(ui, row_height, count, |ui, range| {
                    for index in range {
                        let function = &page.rows[index];
                        let is_selected = self
                            .trail
                            .current()
                            .is_some_and(|location| location.address == function.address);
                        let name = function.label();
                        let size = egui::vec2(ui.available_width(), row_height);
                        let (rect, response) = ui.allocate_exact_size(
                            size,
                            if ready {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            },
                        );
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::Button,
                                ready,
                                is_selected,
                                name.as_ref(),
                            )
                        });
                        if is_selected || (ready && response.hovered()) {
                            ui.painter().rect_filled(rect, 4.0, SELECTED);
                        }
                        if response.has_focus() {
                            ui.painter().rect_stroke(
                                rect,
                                4.0,
                                egui::Stroke::new(1.0, ACCENT),
                                egui::StrokeKind::Inside,
                            );
                        }
                        let font = TextStyle::Monospace.resolve(ui.style());
                        let mut text = egui::text::LayoutJob::default();
                        text.wrap.max_width = (rect.width() - 12.0).max(0.0);
                        text.wrap.max_rows = 1;
                        text.append(
                            &function.address,
                            0.0,
                            egui::TextFormat::simple(font.clone(), panes::MUTED),
                        );
                        text.append(&name, 8.0, egui::TextFormat::simple(font, panes::TEXT));
                        let text = ui.fonts_mut(|fonts| fonts.layout_job(text));
                        ui.painter().galley(
                            rect.left_center() + egui::vec2(6.0, -text.size().y / 2.0),
                            text,
                            panes::TEXT,
                        );
                        let clicked = response.clicked();
                        if response.hovered() {
                            response.on_hover_text(format!("{} · {name}", function.address));
                        }
                        if clicked {
                            picked = Some(index);
                        }
                    }
                });
        }
        let more = more.filter(|_| {
            ui.add_enabled(ready, egui::Button::new("More functions"))
                .clicked()
        });
        if let Some(from) = more {
            self.load_functions(self.query.clone(), from);
        } else if let Some(index) = picked {
            self.select(index);
        }
    }

    fn pseudocode(&mut self, ui: &mut egui::Ui) {
        let Some(location) = self.trail.current() else {
            ui.weak("Select a function to decompile it.");
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&location.label).strong());
            panes::badge(ui, location.address.as_str());
            ui.weak("Inferred pseudocode");
        });
        ui.separator();
        let Some(code) = &self.code else {
            ui.weak(if self.pending.is_some() {
                "Waiting for Zword…"
            } else {
                "Pseudocode is unavailable. Select the function to retry."
            });
            return;
        };
        let ready = self.pending.is_none();
        let mut citation = None;
        let row_height = ui.text_style_height(&TextStyle::Monospace) + 4.0;
        let more = code.next_offset;
        ScrollArea::both()
            .id_salt(("pseudocode", self.code_revision))
            .auto_shrink([false, false])
            .max_height((ui.available_height() - if more.is_some() { 34.0 } else { 0.0 }).max(24.0))
            .show_rows(ui, row_height, code.lines.len(), |ui, range| {
                for index in range {
                    let line = &code.lines[index];
                    let label = RichText::new(format!(
                        "{:>4} {} {}",
                        index + 1,
                        if line.source.is_some() { ">" } else { " " },
                        line.text
                    ))
                    .monospace();
                    ui.horizontal(|ui| {
                        ui.set_min_height(row_height);
                        if let Some(source) = &line.source {
                            let active = self
                                .citation
                                .as_ref()
                                .is_some_and(|chosen| same_source(chosen, source));
                            let button = egui::Button::selectable(active, label)
                                .wrap_mode(TextWrapMode::Extend);
                            if ui
                                .add_enabled(ready, button)
                                .on_hover_text(format!(
                                    "Show cited instruction at {}",
                                    source.address
                                ))
                                .clicked()
                            {
                                citation = Some(source.clone());
                            }
                        } else {
                            ui.add(egui::Label::new(label).wrap_mode(TextWrapMode::Extend));
                        }
                    });
                }
            });
        if let Some(from) = more
            && ui
                .add_enabled(ready, egui::Button::new("More pseudocode"))
                .clicked()
        {
            self.load_code_page(from);
        } else if let Some(source) = citation {
            self.select_citation(source);
        }
    }

    fn select_citation(&mut self, source: Source) {
        let (Some(code), Some(binary)) = (&self.code, &self.binary) else {
            return;
        };
        self.inspector = Inspector::Evidence;
        self.inspector_visible = true;
        self.error = None;
        if let Some(index) = code
            .instruction_evidence
            .rows
            .iter()
            .position(|row| same_source(&row.source, &source))
        {
            self.citation = Some(source);
            self.jump = Some(index);
        } else {
            self.send(
                Request::Instruction {
                    id: binary.id.clone(),
                    source,
                },
                "Reading exact instruction bytes",
            );
        }
        self.remember();
    }

    fn graph(&mut self, ui: &mut egui::Ui) {
        let ready = self.pending.is_none();
        if let Some(graph) = &mut self.graph {
            let zoom = graph.zoom_percent();
            let source = graph.show(ui, ready, self.citation.as_ref(), self.code_revision);
            if graph.zoom_percent() != zoom {
                self.remember();
            }
            if let Some(source) = source {
                self.select_citation(source);
            }
        } else if ready {
            if self
                .code
                .as_ref()
                .is_some_and(|code| code.decompilation.graph_artifact_id.is_some())
            {
                if ui.button("Load control flow").clicked() {
                    self.load_graph();
                }
            } else {
                ui.weak("Zword has no saved control-flow graph for this selection.");
            }
        } else {
            ui.weak("Waiting for the saved control-flow graph…");
        }
    }

    fn evidence(&mut self, ui: &mut egui::Ui, compact: bool) {
        panes::section(ui, "INSTRUCTION EVIDENCE");
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(OBSERVED, "Observed file bytes");
            ui.label("· Decoded assembly");
        });
        ui.separator();
        if let Some(citation) = &self.citation {
            ui.label(
                RichText::new(format!("{}   {}", citation.address, citation.bytes))
                    .monospace()
                    .color(OBSERVED),
            );
        } else {
            ui.weak("Select a pseudocode citation or a graph block.");
        }
        if compact {
            ui.weak("The full instruction listing is in the Linear view.");
            return;
        }
        let Some(code) = &self.code else {
            return;
        };
        ui.label(
            RichText::new(format!("{:<14} {:<17} {}", "Address", "Bytes", "Assembly"))
                .monospace()
                .weak(),
        );
        let rows = &code.instruction_evidence.rows;
        let row_height = ui.text_style_height(&TextStyle::Monospace) + 5.0;
        let mut scroll = ScrollArea::both()
            .id_salt(("instruction rows", self.code_revision))
            .auto_shrink([false, false]);
        if let Some(index) = self.jump.take() {
            scroll = scroll
                .vertical_scroll_offset(index as f32 * (row_height + ui.spacing().item_spacing.y));
        }
        scroll.show_rows(ui, row_height, rows.len(), |ui, range| {
            for row in &rows[range] {
                let active = self
                    .citation
                    .as_ref()
                    .is_some_and(|source| same_source(source, &row.source));
                let text = RichText::new(format!(
                    "{:<14} {:<17} {}",
                    row.source.address, row.source.bytes, row.instruction
                ))
                .monospace();
                let text = if active {
                    text.color(ACCENT).background_color(SELECTED)
                } else {
                    text
                };
                let response = ui
                    .horizontal(|ui| {
                        ui.set_min_height(row_height);
                        ui.add(egui::Label::new(text).wrap_mode(TextWrapMode::Extend))
                    })
                    .inner;
                if let Some(offset) = row.file_offset {
                    response.on_hover_text(format!("File offset 0x{offset:x}"));
                }
            }
        });
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let ready = self.pending.is_none() && self.quick.is_none();
        self.editor_tabs(ui);
        let Some(binary) = &self.binary else {
            return;
        };
        match self.editor {
            Editor::Pseudocode => self.pseudocode(ui),
            Editor::Disassembly => self.evidence(ui, false),
            Editor::Graph => self.graph(ui),
            Editor::Strings => match panes::strings(
                ui,
                &mut self.string_input,
                self.strings.as_ref(),
                self.strings_revision,
                self.pending.is_none(),
            ) {
                Some(StringsAction::Search) => self.load_strings(0),
                Some(StringsAction::More(from)) => self.load_strings(from),
                Some(StringsAction::References(address)) => self.show_references(address),
                None => {}
            },
            Editor::Overview => {
                if let Some(address) = panes::overview(ui, binary, ready) {
                    self.jump_to(address);
                }
            }
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        panes::section(ui, "INSPECTOR");
        ui.horizontal(|ui| {
            if panes::tab(ui, self.inspector == Inspector::Evidence, "Evidence").clicked() {
                self.set_inspector(Inspector::Evidence);
            }
            if panes::tab(ui, self.inspector == Inspector::References, "References").clicked() {
                self.set_inspector(Inspector::References);
            }
        });
        ui.separator();
        match self.inspector {
            Inspector::Evidence => self.evidence(ui, self.editor == Editor::Disassembly),
            Inspector::References => match panes::references(
                ui,
                self.reference_subject.as_deref(),
                self.references.as_ref(),
                self.pending.is_none(),
            ) {
                Some(RefAction::Load) => self.load_references(0),
                Some(RefAction::More(from)) => self.load_references(from),
                Some(RefAction::Jump(address)) => self.jump_to(address),
                None => {}
            },
        }
    }
}

impl eframe::App for Workspace {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        match self.worker.replies.try_recv() {
            Ok(reply) => {
                self.pending = None;
                match reply {
                    Ok(reply) => self.apply(reply),
                    Err(error) => self.worker_error(format!("{error:#}")),
                }
            }
            Err(TryRecvError::Disconnected) if self.pending.take().is_some() => {
                self.worker_error(
                    "The analysis worker stopped. Restart Zword GUI to reconnect.".into(),
                );
            }
            Err(_) => {}
        }
        self.advance_restore();
        self.record_window_geometry(ctx);
        self.checkpoint(false);
        self.poll_control(ctx);
        if self.pending.is_none()
            && self
                .filter_at
                .is_some_and(|deadline| Instant::now() >= deadline)
        {
            let query = self.search.trim();
            if query == self.query {
                self.filter_at = None;
            } else {
                self.load_functions(query.to_owned(), 0);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("toolbar")
            .frame(panes::band())
            .show(ui, |ui| self.header(ui));
        egui::Panel::bottom("status")
            .frame(panes::band())
            .show(ui, |ui| self.footer(ui));
        if self.binary.is_some() {
            egui::Panel::left("activity")
                .exact_size(42.0)
                .frame(panes::column().inner_margin(egui::Margin::symmetric(2, 5)))
                .show(ui, |ui| self.activity(ui));
            let layout = self.layout();
            let functions = egui::Panel::left("functions")
                .resizable(true)
                .frame(panes::column().inner_margin(egui::Margin::symmetric(8, 7)))
                .default_size(layout.functions as f32)
                .size_range(136.0..=(ui.available_width() * 0.32).max(136.0))
                .show(ui, |ui| self.functions(ui))
                .response
                .rect
                .width();
            let inspector = self.inspector_visible.then(|| {
                let available = ui.available_width();
                let max_width = (available - 325.0).min(available * 0.58).max(168.0);
                egui::Panel::right("inspector")
                    .resizable(true)
                    .frame(panes::column().inner_margin(egui::Margin::symmetric(8, 7)))
                    .default_size(layout.inspector as f32)
                    .size_range(168.0..=max_width)
                    .show(ui, |ui| self.inspector(ui))
                    .response
                    .rect
                    .width()
            });
            egui::CentralPanel::default()
                .frame(panes::canvas().inner_margin(egui::Margin::symmetric(8, 5)))
                .show(ui, |ui| self.editor(ui));
            self.quick_open(ui.ctx());
            self.record_layout(ui.ctx(), functions, inspector);
        } else {
            egui::CentralPanel::default()
                .frame(panes::canvas())
                .show(ui, |ui| self.welcome(ui));
        }
        self.checkpoint(false);
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        self.checkpoint(true);
    }
}
