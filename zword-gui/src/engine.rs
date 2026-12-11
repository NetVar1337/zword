use std::{
    env,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use rmcp::{
    model::CallToolRequestParams,
    service::{RoleClient, RunningService, ServiceExt},
    transport::TokioChildProcess,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tempfile::{Builder, TempDir};
use tokio::{
    process::Command,
    time::{Instant, sleep_until, timeout, timeout_at},
};

const MAX_INPUT_BYTES: u64 = 512 * 1024 * 1024;
const FUNCTION_PAGE: usize = 96;
const TOOLS: &str = "import_artifact,list_functions,find_function,function_at,decompile,read_decompilation,read_pinned_function,instructions_at,search_strings,xrefs";

#[derive(Debug, Deserialize)]
pub(crate) struct Function {
    pub address: String,
    pub name: Option<String>,
    decompilable: Option<bool>,
}

impl Function {
    pub fn label(&self) -> std::borrow::Cow<'_, str> {
        match &self.name {
            Some(name) => std::borrow::Cow::Borrowed(name),
            None => format!("sub_{}", self.address.trim_start_matches("0x")).into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Source {
    pub address: String,
    pub bytes: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Line {
    pub text: String,
    pub source: Option<Source>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Instruction {
    #[serde(flatten)]
    pub source: Source,
    pub instruction: String,
    pub file_offset: Option<u64>,
}

pub(crate) struct Page<T> {
    pub rows: Vec<T>,
    pub next: Option<usize>,
    pub status: String,
    pub total: Option<usize>,
}

pub(crate) struct Binary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub functions: Page<Function>,
    pub size: u64,
    pub observed: ImageInfo,
}

#[derive(Deserialize)]
pub(crate) struct ImageInfo {
    pub kind: String,
    pub architecture: Option<String>,
    pub entry: Option<String>,
    pub image_base: Option<String>,
    pub segments: Option<usize>,
}

#[derive(Deserialize)]
struct Import {
    binary_id: String,
    size: u64,
    observed: ImageInfo,
}

#[derive(Deserialize)]
pub(crate) struct StringRow {
    pub address: Option<String>,
    pub file_offset: u64,
    pub encoding: String,
    pub section: Option<String>,
    pub text: String,
    pub text_truncated: bool,
}

#[derive(Deserialize)]
pub(crate) struct Reference {
    pub source: String,
    pub kind: String,
}

#[derive(Deserialize)]
pub(crate) struct Decompilation {
    pub address: String,
    pub lines: Vec<Line>,
    pub next_offset: Option<usize>,
    pub decompilation: Coverage,
    #[serde(default)]
    pub instruction_evidence: InstructionRows,
}

#[derive(Deserialize)]
pub(crate) struct Coverage {
    pub artifact_id: String,
    pub graph_artifact_id: Option<String>,
    pub status: String,
    pub ir_status: Option<String>,
}

#[derive(Default, Deserialize)]
pub(crate) struct InstructionRows {
    pub rows: Vec<Instruction>,
}

#[derive(Deserialize)]
pub(crate) struct GraphInstruction {
    #[serde(flatten)]
    pub source: Source,
    pub text: String,
}

#[derive(Deserialize)]
pub(crate) struct Block {
    pub start: String,
    pub successors: Vec<String>,
    pub instructions: Vec<GraphInstruction>,
}

#[derive(Deserialize)]
struct GraphPage {
    status: String,
    block_count: usize,
    next_offset: Option<usize>,
    blocks: Vec<Block>,
}

pub(crate) struct Graph {
    pub blocks: Vec<Block>,
    pub total: usize,
    pub status: String,
}

#[derive(Deserialize)]
struct Inventory {
    status: String,
    total: Option<usize>,
    functions: Vec<Function>,
    next_offset: Option<usize>,
}

pub(crate) struct Engine {
    client: RunningService<RoleClient, ()>,
    imports: TempDir,
}

fn executable() -> Result<PathBuf> {
    if let Some(path) = env::var_os("ZWORD_MCP_PATH") {
        let path = PathBuf::from(path);
        ensure!(
            path.is_absolute() && path.is_file(),
            "ZWORD_MCP_PATH must name an absolute executable file."
        );
        return Ok(path);
    }
    let command = if cfg!(windows) {
        "zword-mcp.exe"
    } else {
        "zword-mcp"
    };
    let cwd = env::current_dir()?;
    env::var_os("PATH")
        .as_deref()
        .into_iter()
        .flat_map(env::split_paths)
        .filter(|dir| dir.is_absolute() && *dir != cwd)
        .map(|dir| dir.join(command))
        .find(|path| path.is_file())
        .context("Zword MCP is not on PATH. Install Zword or set ZWORD_MCP_PATH to its absolute executable path.")
}

fn take<T: DeserializeOwned>(value: &mut Value, field: &str) -> Result<T> {
    serde_json::from_value(value[field].take())
        .with_context(|| format!("Invalid Zword response field: {field}"))
}

fn page<T: DeserializeOwned>(mut value: Value, field: &str) -> Result<Page<T>> {
    let status: String = take(&mut value, "status")?;
    let rows = if status == "not_found" && value[field].is_null() {
        Vec::new()
    } else {
        take(&mut value, field)?
    };
    Ok(Page {
        total: take(&mut value, "total")?,
        rows,
        next: take(&mut value, "next_offset")?,
        status,
    })
}

impl Engine {
    pub async fn start(data: &Path) -> Result<Self> {
        let program = executable()?;
        tokio::fs::create_dir_all(data).await?;
        let imports = Builder::new().prefix("imports-").tempdir_in(data)?;
        let mut command = Command::new(program);
        command
            .arg("--store")
            .arg(data.join("store"))
            .arg("--import-root")
            .arg(imports.path())
            .args([
                "--tools",
                TOOLS,
                "--max-input-bytes",
                &MAX_INPUT_BYTES.to_string(),
            ])
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let transport = TokioChildProcess::new(command).context("Could not launch Zword MCP")?;
        let client = timeout(Duration::from_secs(10), ().serve(transport))
            .await
            .context("Zword MCP did not initialize in time")??;
        Ok(Self { client, imports })
    }

    pub async fn close(self) {
        let _ = timeout(Duration::from_secs(3), self.client.cancel()).await;
    }

    async fn call(&self, name: &'static str, args: Value) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let request = CallToolRequestParams::new(name)
                .with_arguments(args.as_object().expect("MCP argument object").clone());
            let response = timeout_at(deadline, self.client.call_tool(request))
                .await
                .with_context(|| format!("Zword timed out: {name}"))??;
            let text = response
                .content
                .iter()
                .find_map(|item| item.as_text())
                .map(|item| item.text.as_str());
            if response.is_error == Some(true) {
                bail!("{}", text.unwrap_or("Zword rejected the request."));
            }
            let value = match response.structured_content {
                Some(value) => value,
                None => {
                    serde_json::from_str::<Value>(text.context("Zword returned no analysis data")?)
                        .context("Zword returned invalid analysis data")?
                }
            };
            match value["status"].as_str() {
                Some("ok" | "complete" | "partial" | "not_found") => return Ok(value),
                Some("busy" | "preparing") => {
                    let wait_ms = value["retry_after_ms"]
                        .as_u64()
                        .unwrap_or(200)
                        .clamp(100, 30_000);
                    let wake = Instant::now() + Duration::from_millis(wait_ms);
                    ensure!(
                        wake < deadline,
                        "Zword is still preparing results. Try again."
                    );
                    sleep_until(wake).await;
                }
                Some(status) => bail!(
                    "{}",
                    value["message"]
                        .as_str()
                        .or_else(|| value["note"].as_str())
                        .unwrap_or(status)
                ),
                None => bail!("Zword returned no analysis status for {name}."),
            }
        }
    }

    pub async fn open(&self, path: &Path) -> Result<Binary> {
        let meta = tokio::fs::metadata(path)
            .await
            .with_context(|| format!("Could not read {}", path.display()))?;
        ensure!(
            meta.is_file() && meta.len() <= MAX_INPUT_BYTES,
            "Choose a regular file no larger than 512 MiB."
        );
        let name = path.file_name().context("Choose a binary file")?;
        let stage = Builder::new()
            .prefix("input-")
            .tempdir_in(self.imports.path())?;
        tokio::fs::copy(path, stage.path().join(name))
            .await
            .context("Could not stage the selected binary")?;
        let relative = Path::new(stage.path().file_name().expect("named staging dir")).join(name);
        let imported: Import = serde_json::from_value(self.call("import_artifact", json!({
            "path": relative.to_str().context("The selected filename is not valid Unicode")?,
        })).await?)?;
        let inventory: Inventory = serde_json::from_value(
            self.call(
                "list_functions",
                json!({
                    "binary_id": imported.binary_id, "limit": FUNCTION_PAGE,
                }),
            )
            .await?,
        )?;
        let version = self
            .client
            .peer_info()
            .and_then(|info| {
                info.server_info
                    .as_ref()
                    .map(|server| server.version.clone())
            })
            .unwrap_or_else(|| "unknown".into());
        Ok(Binary {
            id: imported.binary_id,
            version,
            name: name.to_string_lossy().into_owned(),
            size: imported.size,
            observed: imported.observed,
            functions: Page {
                rows: inventory.functions,
                next: inventory.next_offset,
                status: inventory.status,
                total: inventory.total,
            },
        })
    }

    pub async fn functions(&self, id: &str, query: &str, from: usize) -> Result<Page<Function>> {
        if query.is_empty() {
            let value = self
                .call(
                    "list_functions",
                    json!({"binary_id": id, "offset": from, "limit": FUNCTION_PAGE}),
                )
                .await?;
            return page(value, "functions");
        }
        let value = self
            .call(
                "find_function",
                json!({"binary_id": id, "name": query, "contains": true,
            "ignore_case": true, "offset": from, "limit": FUNCTION_PAGE}),
            )
            .await?;
        let mut result: Page<Function> = page(value, "matches")?;
        result.rows.retain(|row| row.decompilable == Some(true));
        Ok(result)
    }

    pub async fn function_at(&self, id: &str, at: &str) -> Result<Function> {
        let mut value = self
            .call("function_at", json!({"binary_id": id, "address": at}))
            .await?;
        take::<Option<Function>>(&mut value, "function")?
            .with_context(|| format!("No indexed function contains {at}."))
    }

    pub async fn strings(&self, id: &str, query: &str, from: usize) -> Result<Page<StringRow>> {
        let mut args = json!({"binary_id": id, "limit": 80, "offset": from});
        if !query.is_empty() {
            args["query"] = json!(query);
            args["ignore_case"] = json!(true);
        }
        page(self.call("search_strings", args).await?, "strings")
    }

    pub async fn references(&self, id: &str, at: &str, from: usize) -> Result<Page<Reference>> {
        let value = self
            .call(
                "xrefs",
                json!({"binary_id": id, "address": at, "limit": 48, "offset": from}),
            )
            .await?;
        page(value, "references")
    }

    pub async fn decompile(&self, id: &str, address: &str) -> Result<Decompilation> {
        let value = self.call("decompile", json!({"binary_id": id, "address": address,
            "compact_evidence": true, "instruction_limit": 32, "max_bytes": 3000, "debug_info": false})).await?;
        serde_json::from_value(value).context("Pseudocode is unavailable for this address")
    }

    pub async fn graph(&self, id: &str, entry: &str, artifact: &str) -> Result<Graph> {
        const LIMIT: usize = 64;
        timeout(Duration::from_secs(20), async {
            let mut offset = 0;
            let mut blocks = Vec::new();
            let (total, status) = loop {
                let page: GraphPage = serde_json::from_value(
                    self.call(
                        "read_pinned_function",
                        json!({
                            "binary_id": id, "address": entry, "artifact_id": artifact,
                            "offset": offset, "limit": (LIMIT - blocks.len()).min(16),
                            "max_reply_bytes": 384 * 1024,
                        }),
                    )
                    .await?,
                )
                .context("Zword did not return saved control-flow blocks")?;
                let count = page.blocks.len();
                blocks.extend(page.blocks);
                match page.next_offset {
                    Some(next) if blocks.len() < LIMIT => {
                        ensure!(
                            next > offset && count != 0,
                            "Zword did not advance the graph cursor."
                        );
                        offset = next;
                    }
                    _ => break (page.block_count, page.status),
                }
            };
            Ok(Graph {
                blocks,
                total,
                status,
            })
        })
        .await
        .context("Zword timed out while loading the control-flow graph")?
    }

    pub async fn more_code(
        &self,
        id: &str,
        entry: &str,
        pin: &str,
        from: usize,
    ) -> Result<Page<Line>> {
        let value = self
            .call(
                "read_decompilation",
                json!({"binary_id": id, "address": entry,
            "artifact_id": pin, "offset": from, "limit": 48, "control_evidence": true}),
            )
            .await?;
        page(value, "lines")
    }

    pub async fn instruction(&self, id: &str, source: &Source) -> Result<Instruction> {
        let mut value = self
            .call(
                "instructions_at",
                json!({"binary_id": id, "address": source.address, "count": 1}),
            )
            .await?;
        let rows: Vec<Instruction> = take(&mut value, "instructions")?;
        rows.into_iter()
            .find(|row| same_source(&row.source, source))
            .with_context(|| {
                format!(
                    "Could not confirm the exact file bytes at {}",
                    source.address
                )
            })
    }
}

pub(crate) fn same_source(first: &Source, second: &Source) -> bool {
    first.address.eq_ignore_ascii_case(&second.address)
        && first.bytes.eq_ignore_ascii_case(&second.bytes)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn pages_real_zword_and_confirms_out_of_preview_evidence() -> Result<()> {
        let fixtures =
            PathBuf::from(env::var_os("WINDIR").context("WINDIR")?).join("System32/where.exe");
        let data = tempfile::tempdir_in(env::var_os("LOCALAPPDATA").context("LOCALAPPDATA")?)?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let engine = Engine::start(data.path()).await?;
                let result = async {
                    let image = engine.open(&fixtures).await?;
                    let first = image
                        .functions
                        .rows
                        .first()
                        .context("Fixture has no functions")?;
                    if let Some(next) = image.functions.next {
                        let more = engine.functions(&image.id, "", next).await?;
                        assert!(more.rows.iter().all(|row| {
                            image
                                .functions
                                .rows
                                .iter()
                                .all(|seen| row.address != seen.address)
                        }));
                    }
                    let absent = engine
                        .functions(&image.id, "no_such_zword_gui_function_1927", 0)
                        .await?;
                    assert!(absent.rows.is_empty());
                    assert_eq!(image.observed.kind, "pe");
                    assert_eq!(image.size, tokio::fs::metadata(&fixtures).await?.len());
                    let interior = format!(
                        "0x{:x}",
                        u64::from_str_radix(first.address.trim_start_matches("0x"), 16)? + 1
                    );
                    assert_eq!(
                        engine.function_at(&image.id, &interior).await?.address,
                        first.address
                    );
                    assert!(engine.function_at(&image.id, "0x1").await.is_err());

                    let strings = engine.strings(&image.id, "", 0).await?;
                    let more_strings = engine
                        .strings(
                            &image.id,
                            "",
                            strings.next.context("Expected another string page")?,
                        )
                        .await?;
                    assert!(!more_strings.rows.is_empty());
                    assert!(more_strings.rows.iter().all(|next| {
                        strings.rows.iter().all(|first| {
                            (first.file_offset, first.encoding.as_str())
                                != (next.file_offset, next.encoding.as_str())
                        })
                    }));
                    let found = engine
                        .strings(&image.id, "not be run in DOS mode", 0)
                        .await?;
                    assert!(
                        found
                            .rows
                            .iter()
                            .any(|row| row.text.contains("not be run in DOS mode")
                                && row.address.is_none())
                    );

                    let referenced = &image.functions.rows[1].address;
                    let refs = engine.references(&image.id, referenced, 0).await?;
                    assert!(
                        refs.rows
                            .iter()
                            .any(|row| row.kind == "data_pointer" && row.source.starts_with("0x"))
                    );
                    let code = engine.decompile(&image.id, &first.address).await?;
                    let graph = engine
                        .graph(
                            &image.id,
                            &code.address,
                            code.decompilation
                                .graph_artifact_id
                                .as_deref()
                                .context("Fixture has no saved graph")?,
                        )
                        .await?;
                    let entry = graph
                        .blocks
                        .iter()
                        .find(|block| block.start == code.address)
                        .context("Graph must contain its entry block")?;
                    assert!(entry.successors.len() >= 2);
                    assert!(
                        entry
                            .successors
                            .iter()
                            .all(|target| graph.blocks.iter().any(|block| block.start == *target))
                    );
                    let first_instruction = &entry
                        .instructions
                        .first()
                        .context("Entry has no decoded instruction")?
                        .source;
                    assert_eq!(
                        engine
                            .instruction(&image.id, first_instruction)
                            .await?
                            .source
                            .bytes,
                        first_instruction.bytes
                    );
                    let next = code.next_offset.context("Fixture must span a saved page")?;
                    let more = engine
                        .more_code(
                            &image.id,
                            &code.address,
                            &code.decompilation.artifact_id,
                            next,
                        )
                        .await?;
                    assert!(!more.rows.is_empty());
                    let source = code
                        .lines
                        .iter()
                        .chain(&more.rows)
                        .filter_map(|line| line.source.as_ref())
                        .find(|source| {
                            code.instruction_evidence
                                .rows
                                .iter()
                                .all(|row| row.source.address != source.address)
                        })
                        .context("Fixture needs a citation beyond the instruction prefix")?;
                    let row = engine.instruction(&image.id, source).await?;
                    let bytes = tokio::fs::read(&fixtures).await?;
                    let offset = row
                        .file_offset
                        .context("PE instruction needs a file offset")?
                        as usize;
                    let actual: String = bytes[offset..offset + source.bytes.len() / 2]
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect();
                    assert_eq!(row.source.bytes, actual);
                    Ok(())
                }
                .await;
                engine.close().await;
                result
            })
    }
}
