use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use eframe::egui;
use serde_json::{Value, json};

use super::{Editor, Inspector, Workspace};
use crate::{
    engine::{Page, Source},
    gui_mcp::{Action, QUEUE_LIMIT, Query, ReadArgs, Rows},
    navigation::{Direction, hex_target},
    worker::Request,
};

impl Workspace {
    pub(super) fn poll_control(&mut self, ctx: &egui::Context) {
        if self.pending.is_none()
            && let Some(reply) = self
                .controller
                .as_mut()
                .and_then(|controller| controller.waiting.take())
        {
            if !reply.is_closed() {
                let _ = reply.send(self.action_result());
            }
        }
        for _ in 0..QUEUE_LIMIT {
            let Some(controller) = &mut self.controller else {
                return;
            };
            let Ok(message) = controller.incoming.try_recv() else {
                return;
            };
            if message.reply.is_closed() {
                continue;
            }
            let result = match message.query {
                Query::State => Ok(self.snapshot()),
                Query::Read(args) => self.read_view(args).map_err(|error| error.to_string()),
                Query::Action(action) => {
                    if let Some(task) = self.pending {
                        Err(format!(
                            "Zword is busy: {task}. Check gui_state before retrying."
                        ))
                    } else {
                        self.error = None;
                        match self.apply_control(action) {
                            Ok(()) if self.pending.is_some() => {
                                self.remember();
                                self.controller.as_mut().expect("MCP mode").waiting =
                                    Some(message.reply);
                                continue;
                            }
                            Ok(()) => {
                                self.remember();
                                self.checkpoint(false);
                                self.action_result()
                            }
                            Err(error) => Err(error.to_string()),
                        }
                    }
                }
            };
            let _ = message.reply.send(result);
        }
        ctx.request_repaint();
    }

    fn action_result(&self) -> Result<Value, String> {
        match &self.error {
            Some(error) => Err(bounded(error).to_owned()),
            None => Ok(self.snapshot()),
        }
    }

    fn snapshot(&self) -> Value {
        let binary = self.binary.as_ref().map(|binary| {
            json!({
                "name": bounded(&binary.name), "sha256": binary.id, "format": binary.observed.kind,
                "architecture": binary.observed.architecture, "entry": binary.observed.entry,
                "image_base": binary.observed.image_base, "segments": binary.observed.segments,
                "size": binary.size, "engine": binary.version,
            })
        });
        json!({
            "layout": self.layout(),
            "window": "Zword GUI", "binary": binary,
            "tab": self.editor, "inspector": {"visible": self.inspector_visible, "tab": self.inspector, "reference_subject": self.reference_subject},
            "function": self.trail.current().map(|location| json!({"name": bounded(&location.label), "address": location.address})),
            "history": {"can_back": self.trail.can_step(Direction::Back), "can_forward": self.trail.can_step(Direction::Forward)},
            "busy": self.pending, "error": self.error.as_deref().map(bounded),
            "selected_evidence": self.citation.as_ref().map(source_json),
            "functions": self.binary.as_ref().map(|binary| json!({"query": self.query, "page": page_status(&binary.functions)})),
            "pseudocode": self.code.as_ref().map(|code| json!({"loaded": code.lines.len(), "has_more": code.next_offset.is_some(),
                "status": code.decompilation.status, "ir_status": code.decompilation.ir_status})),
            "instructions": self.code.as_ref().map_or(0, |code| code.instruction_evidence.rows.len()),
            "strings": self.strings.as_ref().map(|page| json!({"query": self.string_query, "page": page_status(page)})),
            "references": self.references.as_ref().map(page_status),
            "graph": self.graph.as_ref().map(|view| json!({"loaded": view.data().blocks.len(), "total": view.data().total,
                "status": view.data().status, "zoom_percent": view.zoom_percent()})),
        })
    }

    fn apply_control(&mut self, action: Action) -> Result<()> {
        // Close a shared modal before driving the workspace beneath it.
        self.quick = None;
        match action {
            Action::Open { path } => {
                let sample = self
                    .controller
                    .as_ref()
                    .expect("MCP mode")
                    .open_sample(&path)?;
                self.send(Request::Open(sample), "Opening binary");
            }
            Action::Close => self.clear_document(),
            Action::SetInspector { visible, tab } => {
                self.inspector_visible = visible;
                self.set_inspector(tab.unwrap_or(self.inspector));
            }
            action => {
                ensure!(self.binary.is_some(), "Open a sample first.");
                match action {
                    Action::SearchFunctions { query } => {
                        self.search = query_text(query)?;
                        self.load_functions(self.search.clone(), 0);
                    }
                    Action::Jump { address } => self.jump_to(address_text(&address)?),
                    Action::Back => ensure!(
                        self.step_history(Direction::Back),
                        "No earlier function in history."
                    ),
                    Action::Forward => ensure!(
                        self.step_history(Direction::Forward),
                        "No later function in history."
                    ),
                    Action::SetTab { tab } => self.set_editor(tab),
                    Action::SearchStrings { query } => {
                        self.string_input = query_text(query)?;
                        self.editor = Editor::Strings;
                        self.load_strings(0);
                    }
                    Action::References { address } => {
                        let at = match address {
                            Some(address) => address_text(&address)?,
                            None => self
                                .trail
                                .current()
                                .context("Select a function first.")?
                                .address
                                .clone(),
                        };
                        self.show_references(at);
                    }
                    Action::ActivateRow { view, index } => self.activate_row(view, index)?,
                    Action::More { view } => self.more_rows(view)?,
                    Action::GraphZoom { zoom } => {
                        let graph = self
                            .graph
                            .as_mut()
                            .context("Open the graph tab to load the graph first.")?;
                        graph.change_zoom(zoom);
                        self.set_editor(Editor::Graph);
                    }
                    Action::Open { .. } | Action::Close | Action::SetInspector { .. } => {
                        unreachable!()
                    }
                }
            }
        }
        Ok(())
    }

    fn more_rows(&mut self, view: Rows) -> Result<()> {
        let next = match view {
            Rows::Functions => self
                .binary
                .as_ref()
                .and_then(|binary| binary.functions.next),
            Rows::Pseudocode => self.code.as_ref().and_then(|code| code.next_offset),
            Rows::Strings => self.strings.as_ref().and_then(|page| page.next),
            Rows::References => self.references.as_ref().and_then(|page| page.next),
            Rows::Instructions | Rows::Graph => bail!("This view has no More button."),
        }
        .context("No additional engine page is available for this view.")?;
        match view {
            Rows::Functions => self.load_functions(self.query.clone(), next),
            Rows::Pseudocode => {
                self.set_editor(Editor::Pseudocode);
                self.load_code_page(next);
            }
            Rows::Strings => {
                self.editor = Editor::Strings;
                self.load_strings(next);
            }
            Rows::References => {
                self.inspector_visible = true;
                self.inspector = Inspector::References;
                self.load_references(next);
            }
            Rows::Instructions | Rows::Graph => unreachable!(),
        }
        Ok(())
    }

    fn activate_row(&mut self, view: Rows, index: usize) -> Result<()> {
        const MISSING: &str = "No loaded row at that index. Read the view again.";
        match view {
            Rows::Functions => {
                let binary = self.binary.as_ref().context("Open a sample first.")?;
                ensure!(index < binary.functions.rows.len(), MISSING);
                self.select(index);
            }
            Rows::Pseudocode => {
                let source = self
                    .code
                    .as_ref()
                    .and_then(|code| code.lines.get(index))
                    .context(MISSING)?
                    .source
                    .clone()
                    .context("This pseudocode line has no instruction citation.")?;
                self.set_editor(Editor::Pseudocode);
                self.select_citation(source);
            }
            Rows::Instructions => {
                let source = self
                    .code
                    .as_ref()
                    .and_then(|code| code.instruction_evidence.rows.get(index))
                    .context(MISSING)?
                    .source
                    .clone();
                self.select_citation(source);
            }
            Rows::Graph => {
                let graph = self.graph.as_mut().context("Load the graph first.")?;
                let source = graph
                    .data()
                    .blocks
                    .get(index)
                    .context(MISSING)?
                    .instructions
                    .first()
                    .context("This block has no decoded instruction.")?
                    .source
                    .clone();
                graph.focus(index);
                self.set_editor(Editor::Graph);
                self.select_citation(source);
            }
            Rows::Strings => {
                let at = self
                    .strings
                    .as_ref()
                    .and_then(|page| page.rows.get(index))
                    .context(MISSING)?
                    .address
                    .clone()
                    .context(
                        "This string has a file offset but no virtual address for references.",
                    )?;
                self.editor = Editor::Strings;
                self.show_references(at);
            }
            Rows::References => {
                let at = self
                    .references
                    .as_ref()
                    .and_then(|page| page.rows.get(index))
                    .context(MISSING)?
                    .source
                    .clone();
                self.jump_to(at);
            }
        }
        Ok(())
    }

    fn read_view(&self, args: ReadArgs) -> Result<Value> {
        let limit = args.limit.unwrap_or(12);
        ensure!((1..=24).contains(&limit), "limit must be from 1 to 24.");
        let offset = args.offset;
        let loaded = self.facets(args.view);
        let Some((length, more)) = loaded else {
            return Ok(json!({"view": args.view, "loaded": false, "rows": [], "has_more": false}));
        };
        let end = offset.saturating_add(limit).min(length);
        let mut rows = Vec::with_capacity(end.saturating_sub(offset));
        for index in offset..end {
            let row = match args.view {
                Rows::Functions => {
                    let item = &self
                        .binary
                        .as_ref()
                        .expect("loaded functions")
                        .functions
                        .rows[index];
                    json!({"index": index, "address": item.address, "name": bounded(item.label().as_ref())})
                }
                Rows::Pseudocode => {
                    let item = &self.code.as_ref().expect("loaded code").lines[index];
                    json!({"index": index, "line": index + 1, "text": bounded(&item.text), "source": item.source.as_ref().map(source_json)})
                }
                Rows::Instructions => {
                    let item = &self
                        .code
                        .as_ref()
                        .expect("loaded instructions")
                        .instruction_evidence
                        .rows[index];
                    json!({"index": index, "source": source_json(&item.source), "text": bounded(&item.instruction), "file_offset": item.file_offset})
                }
                Rows::Graph => {
                    let item = &self.graph.as_ref().expect("loaded graph").data().blocks[index];
                    json!({"index": index, "address": item.start, "instruction_count": item.instructions.len(),
                        "first_instruction": item.instructions.first().map(|instruction| source_json(&instruction.source)),
                        "successors": item.successors.iter().take(12).collect::<Vec<_>>(), "successor_count": item.successors.len()})
                }
                Rows::Strings => {
                    let item = &self.strings.as_ref().expect("loaded strings").rows[index];
                    json!({"index": index, "address": item.address, "file_offset": item.file_offset,
                        "encoding": item.encoding, "section": item.section.as_deref().map(bounded), "text": bounded(&item.text),
                        "truncated": item.text_truncated || bounded(&item.text).len() != item.text.len()})
                }
                Rows::References => {
                    let item = &self.references.as_ref().expect("loaded references").rows[index];
                    json!({"index": index, "source": item.source, "kind": item.kind})
                }
            };
            rows.push(row);
        }
        Ok(
            json!({"view": args.view, "loaded": true, "loaded_count": length, "offset": offset,
            "next_offset": (end < length).then_some(end), "has_more": more, "rows": rows}),
        )
    }

    fn facets(&self, view: Rows) -> Option<(usize, bool)> {
        let page = |length, next: Option<usize>| (length, next.is_some());
        Some(match view {
            Rows::Functions => {
                let table = &self.binary.as_ref()?.functions;
                page(table.rows.len(), table.next)
            }
            Rows::Pseudocode => {
                let code = self.code.as_ref()?;
                page(code.lines.len(), code.next_offset)
            }
            Rows::Instructions => (self.code.as_ref()?.instruction_evidence.rows.len(), false),
            Rows::Graph => (self.graph.as_ref()?.data().blocks.len(), false),
            Rows::Strings => {
                let table = self.strings.as_ref()?;
                page(table.rows.len(), table.next)
            }
            Rows::References => {
                let table = self.references.as_ref()?;
                page(table.rows.len(), table.next)
            }
        })
    }

    pub(super) fn picker(&mut self) {
        let mut dialog = rfd::FileDialog::new().set_title("Open binary");
        if let Some(controller) = &self.controller {
            dialog = dialog.set_directory(controller.root());
        }
        let Some(path) = dialog.pick_file() else {
            return;
        };
        let file = match &self.controller {
            Some(controller) => controller.allow_picker_path(&path),
            None => Ok::<PathBuf, anyhow::Error>(path),
        };
        match file {
            Ok(path) => self.send(Request::Open(path), "Opening binary"),
            Err(error) => self.error = Some(error.to_string()),
        }
    }
}

fn query_text(mut query: String) -> Result<String> {
    ensure!(
        query.len() <= 4096 && query.chars().take(257).count() <= 256,
        "Enter at most 256 characters."
    );
    let from = query.len() - query.trim_start().len();
    query.truncate(query.trim_end().len());
    if from != 0 {
        query.drain(..from.min(query.len()));
    }
    Ok(query)
}

fn address_text(address: &str) -> Result<String> {
    ensure!(
        address.len() <= 18,
        "Enter a 64-bit hexadecimal address beginning with 0x."
    );
    hex_target(address).context("Enter a 64-bit hexadecimal address beginning with 0x.")
}

fn bounded(text: &str) -> &str {
    &text[..text.floor_char_boundary(512)]
}
fn source_json(source: &Source) -> Value {
    json!({"address": source.address, "bytes": source.bytes})
}
fn page_status<T>(page: &Page<T>) -> Value {
    json!({"loaded": page.rows.len(), "total": page.total, "status": page.status, "has_more": page.next.is_some()})
}
