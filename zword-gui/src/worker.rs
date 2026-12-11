use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

use anyhow::Result;
use eframe::egui;
use tokio::sync::{mpsc as queue, oneshot};

use crate::engine::{
    Binary, Decompilation, Engine, Function, Graph, Instruction, Line, Page, Reference, Source,
    StringRow,
};

pub(crate) enum Request {
    Open(PathBuf),
    Functions {
        id: String,
        query: String,
        from: usize,
    },
    FindAddress {
        id: String,
        address: String,
    },
    Strings {
        id: String,
        query: String,
        from: usize,
    },
    References {
        id: String,
        address: String,
        from: usize,
    },
    Decompile {
        id: String,
        address: String,
    },
    Graph {
        id: String,
        entry: String,
        pin: String,
    },
    MoreCode {
        id: String,
        entry: String,
        pin: String,
        from: usize,
    },
    Instruction {
        id: String,
        source: Source,
    },
}

pub(crate) enum Reply {
    Opened {
        binary: Binary,
        path: PathBuf,
    },
    Functions {
        query: String,
        append: bool,
        page: Page<Function>,
    },
    Located(Function),
    Strings {
        append: bool,
        page: Page<StringRow>,
    },
    References {
        append: bool,
        page: Page<Reference>,
    },
    Decompiled(Decompilation),
    Graph(Graph),
    MoreCode(Page<Line>),
    Instruction(Instruction),
}

pub(crate) struct Worker {
    pub requests: queue::UnboundedSender<Request>,
    pub replies: mpsc::Receiver<Result<Reply>>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Worker {
    pub fn start(ctx: egui::Context, data: PathBuf) -> Result<Self> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (requests, mut incoming) = queue::unbounded_channel();
        let (outgoing, replies) = mpsc::channel();
        let (stop, mut shutdown) = oneshot::channel();
        let thread = thread::Builder::new().name("zword-worker".into()).spawn(move || rt.block_on(async {
            let mut engine = None;
            loop {
                let request = tokio::select! {
                    _ = &mut shutdown => break,
                    request = incoming.recv() => match request { Some(request) => request, None => break },
                };
                let reply = tokio::select! {
                    _ = &mut shutdown => break,
                    reply = process(&mut engine, &data, request) => reply,
                };
                if outgoing.send(reply).is_err() { break; }
                ctx.request_repaint();
            }
            if let Some(engine) = engine { engine.close().await; }
        }))?;
        Ok(Self {
            requests,
            replies,
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

async fn process(engine: &mut Option<Engine>, data: &Path, request: Request) -> Result<Reply> {
    if engine.is_none() {
        *engine = Some(Engine::start(data).await?);
    }
    let engine = engine.as_ref().expect("initialized engine");
    Ok(match request {
        Request::Open(path) => Reply::Opened {
            binary: engine.open(&path).await?,
            path,
        },
        Request::Functions { id, query, from } => {
            let page = engine.functions(&id, &query, from).await?;
            Reply::Functions {
                query,
                append: from != 0,
                page,
            }
        }
        Request::FindAddress { id, address } => {
            Reply::Located(engine.function_at(&id, &address).await?)
        }
        Request::Strings { id, query, from } => Reply::Strings {
            append: from != 0,
            page: engine.strings(&id, &query, from).await?,
        },
        Request::References { id, address, from } => Reply::References {
            append: from != 0,
            page: engine.references(&id, &address, from).await?,
        },
        Request::Decompile { id, address } => {
            Reply::Decompiled(engine.decompile(&id, &address).await?)
        }
        Request::Graph { id, entry, pin } => Reply::Graph(engine.graph(&id, &entry, &pin).await?),
        Request::MoreCode {
            id,
            entry,
            pin,
            from,
        } => Reply::MoreCode(engine.more_code(&id, &entry, &pin, from).await?),
        Request::Instruction { id, source } => {
            Reply::Instruction(engine.instruction(&id, &source).await?)
        }
    })
}
