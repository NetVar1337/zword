use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    engine::Source,
    gui_mcp::{InspectorTab, Tab},
    navigation::Trail,
};

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 160 * 1024;
const RESIZE_DELAY: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct WindowLayout {
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
    pub position_px: Option<[i32; 2]>,
    pub functions: u32,
    pub inspector: u32,
}

impl Default for WindowLayout {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 790,
            maximized: false,
            position_px: None,
            functions: 244,
            inspector: 326,
        }
    }
}

impl WindowLayout {
    pub fn size(self) -> [f32; 2] {
        [
            self.width.clamp(820, 3840) as f32,
            self.height.clamp(480, 2400) as f32,
        ]
    }

    pub fn restore_position(self, window: &winit::window::Window) {
        let Some([x, y]) = self.position_px else {
            return;
        };
        // Check a point in the title bar rather than the outer frame, which may sit just
        // outside the screen. If its display was unplugged, keep the centered placement.
        let title_x = i64::from(x) + 32;
        let title_y = i64::from(y) + 16;
        if window.available_monitors().any(|monitor| {
            let origin = monitor.position();
            let size = monitor.size();
            let left = i64::from(origin.x);
            let top = i64::from(origin.y);
            (left..left + i64::from(size.width)).contains(&title_x)
                && (top..top + i64::from(size.height)).contains(&title_y)
        }) {
            window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
        }
        // Moving a maximized window can restore it on Windows.
        if self.maximized {
            window.set_maximized(true);
        }
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Document {
    pub sample: PathBuf,
    pub binary_id: String,
    pub trail: Trail,
    pub tab: Tab,
    pub inspector: InspectorTab,
    pub inspector_visible: bool,
    pub reference_subject: Option<String>,
    pub function_query: String,
    pub string_query: String,
    pub graph_zoom: Option<u32>,
    pub citation: Option<Source>,
}

#[derive(Deserialize, Serialize)]
struct Snapshot {
    version: u32,
    window: WindowLayout,
    document: Option<Document>,
}

pub(crate) struct Session {
    pub samples: Option<PathBuf>,
    pub layout: WindowLayout,
    pub saved: Option<Document>,
    pub warning: Option<String>,
    path: PathBuf,
    changed: bool,
    resize_at: Option<Instant>,
}

impl Session {
    pub fn load(data: &Path, samples: Option<&Path>) -> Result<Self> {
        let (samples, path) = if let Some(samples) = samples {
            let samples = samples
                .canonicalize()
                .context("Could not resolve the MCP samples directory")?;
            let key: [u8; 32] = Sha256::digest(samples.as_os_str().as_encoded_bytes()).into();
            let mut name = String::with_capacity(69);
            for byte in key {
                use std::fmt::Write as _;
                write!(name, "{byte:02x}").expect("writing to a string");
            }
            name.push_str(".json");
            (Some(samples), data.join("workspaces").join(name))
        } else {
            (None, data.join("standalone.json"))
        };
        let mut session = Self {
            samples,
            layout: WindowLayout::default(),
            saved: None,
            warning: None,
            path,
            changed: false,
            resize_at: None,
        };
        match session.read() {
            Ok(Some(snapshot)) => {
                session.layout = snapshot.window;
                if session.samples.is_some() {
                    session.saved = snapshot.document;
                }
            }
            Ok(None) => {}
            Err(error) => {
                session.warning = Some(format!("Previous workspace was not restored: {error:#}"))
            }
        }
        Ok(session)
    }

    fn read(&self) -> Result<Option<Snapshot>> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("Could not read the workspace snapshot"),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_BYTES,
            "Workspace snapshot exceeds its size limit."
        );
        let snapshot: Snapshot =
            serde_json::from_slice(&bytes).context("Invalid workspace snapshot")?;
        ensure!(
            snapshot.version == VERSION,
            "Unsupported workspace snapshot version."
        );
        if let Some(document) = &snapshot.document {
            ensure!(
                document.binary_id.len() == 64
                    && document
                        .binary_id
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit()),
                "Invalid saved sample hash."
            );
            ensure!(
                document.trail.is_valid(),
                "Invalid saved navigation history."
            );
        }
        Ok(Some(snapshot))
    }

    pub fn remember(&mut self) {
        self.changed = true;
    }

    pub fn resize(&mut self, layout: WindowLayout) -> Option<Duration> {
        if self.layout == layout {
            return None;
        }
        self.layout = layout;
        self.resize_at = Some(Instant::now() + RESIZE_DELAY);
        Some(RESIZE_DELAY)
    }

    pub fn due(&self, force: bool) -> bool {
        self.changed
            || self
                .resize_at
                .is_some_and(|deadline| force || Instant::now() >= deadline)
    }

    pub fn save(&mut self, document: Option<Document>) -> Result<()> {
        self.changed = false;
        self.resize_at = None;
        let parent = self.path.parent().expect("workspace directory");
        fs::create_dir_all(parent)?;
        let snapshot = Snapshot {
            version: VERSION,
            window: self.layout,
            document,
        };
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut temporary, &snapshot)?;
        temporary.flush()?;
        temporary
            .persist(&self.path)
            .context("Could not replace the workspace snapshot")?;
        Ok(())
    }
}
