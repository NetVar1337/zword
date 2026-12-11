# Zword desktop GUI plan

Upstream proposal: [sai2fast/zword#61](https://github.com/sai2fast/zword/issues/61). This is a local companion project, not an official Zword release. Confirm ownership, naming, API policy and publication with the maintainer before publishing.

## Framework decision

| Option | Fit | Cost | Decision |
| --- | --- | --- | --- |
| [egui + eframe](https://github.com/emilk/egui) | Rust-defined UI, native windows, virtualized row rendering, custom evidence highlighting, AccessKit | Immediate-mode state and keyboard navigation need deliberate design; widgets are drawn by egui rather than the OS | **Start here.** eframe hosts egui; rfd opens the native file picker. No browser runtime or second language. |
| [Iced](https://github.com/iced-rs/iced) | Pure Rust, Elm-style messages, async tasks, native GPU and software rendering | More architecture for the first three panes; benchmark a long synchronized code view before a switch | Reconsider if the app grows into many rich, message-driven views or needs its software renderer. |
| [Slint](https://slint.dev/) | Rust backend, declarative UI, tooling for designers, native compiled UI | Its usual UI is written in a separate Slint language | Not selected: keep the UI itself in Rust. |

Use egui's focusable widgets and bounded `ScrollArea::show_rows` lists as the starter design system. Use consistent pane headers, status text, monospace text and distinct selection/evidence colors. Add syntax highlighting, copyable selections and custom table widgets only after reviewing the native prototype on large functions. Electron and webview-based stacks are out of scope.

## Product and interaction

- Audience: analysts who prefer a window and keyboard shortcuts over an agent or command line. First target Windows x64 with the user's installed Zword v0.2.1. Target macOS and Linux after the baseline UX is reviewed.
- First workflow: **Open binary → choose a function → read inferred pseudocode → click a citation → see the exact original bytes at that address**. Keep file identity, function address, name, engine version and completeness visible.
- Layout follows [Recurse’s desktop workspace](https://github.com/Recurse-Labs/recurse): compact File, Go and View menus; an activity rail; a filterable function explorer; grouped Linear, Graph and Decompile views; Strings and Recon; and a collapsible Evidence / References inspector. The graph supports drag-to-pan, wheel zoom and Fit. Pseudocode and control flow remain inferred; instruction bytes remain observed.
- States: no binary, opening/indexing, no matches, loading function, partial result, missing source, unsupported input, engine unavailable, and retryable engine activity. Empty results are not evidence of complete coverage. Keep the old workspace when opening a new file fails.
- Navigation: Ctrl+P or Cmd+P opens Quick Open. Pick a loaded function, search all indexed names, or jump to the containing function at a hex address. Back and Forward revisit functions in this binary. A mapped string can open its incoming references; an unmapped string is shown by file offset only.
- The graph uses Zword’s saved basic blocks and successors. It shows up to 64 blocks, reports omitted links, supports zoom, and opens the exact instruction bytes for a selected block.
- Accessibility: native file dialog, Ctrl+O or Cmd+O, labeled search, keyboard-reachable citations, visible focus, and screen-reader status messages. Check zoom and contrast before release.
- First release excludes execution, debugging, patching, active network analysis, automated vulnerability discovery, and remote MCP. Source binaries stay unchanged. Zword writes its own catalog and analysis cache.

## Architecture and trust

- Rust egui views send typed commands to a background Rust worker. A Tokio current-thread runtime and the official Rust `rmcp` client own a private stdio `zword-mcp` process. Allow only import, function inventory and lookup, decompilation, observed instruction evidence, string search and incoming references. Keep the upstream worker isolation enabled. Spawn an absolute executable found on PATH or set by the operator. Analysis must not block the UI thread.
- Main owns the native file picker. Copy only the selected regular file into an app-specific staging root, import it, then operate on the returned content-addressed `binary_id`. Never expose the home directory or the chosen file's entire parent as an import root. Use a separate app data store; do not modify the user's agent config or store. Zword retains analysis inputs in that store; explain storage and clearing in settings before release.
- No webview, scripting runtime, network listener or raw tool console. Names and pseudocode are untrusted plain text. Do not log binary contents or upload data. Use a single active request in the starter so responses cannot update the wrong image or view; keep waits bounded and make failures recoverable.
- Preserve hex addresses as strings. Normalize response shapes once in the engine adapter. Keep `binary_id`, function start and saved decompilation pin for paging. Use the engine's `next_offset` with the appropriate inventory, search or saved-decompilation tool. Match evidence by exact address; fall back to `instructions_at` for a citation beyond the instruction prefix. Avoid republishing a missing or nearest row as exact evidence. Respect bounded requests, stale results and partial coverage.
- Before packaging, agree with upstream on a stable response/compatibility policy, whether to bundle an attested engine, and which changes should be shared upstream. No dependency on internal engine storage tables.
- The optional desktop MCP server is local stdio only. It starts a visible GUI marked **MCP**, queues typed commands on that window’s UI thread, and returns the resulting state after work settles. It does not attach to existing windows. A dedicated samples directory is mandatory; in this mode, both automated opens and the native file picker are confined to it.
- Restarting the desktop MCP restores the previous workspace for that samples directory: window position, size and panel widths, the open sample, navigation history, tabs, searches, graph zoom, and selected evidence. If the previous position is off-screen, the window opens centered. A sample that moved or changed is not reopened automatically. Closing the sample clears it from the next session.
- The standalone window saves its own position, size and panel widths. It never reopens the MCP workspace or loads a previous binary on startup.

## Delivery gates

1. **Local vertical slice:** one binary, paged list and name search, paged pseudocode with source markers, instruction preview, and exact citation jump. Launch and smoke-test on Windows with real MCP and an innocuous PE. Keep dependencies locked; no installer or repository publication yet.
2. **Usable reviewer preview:** docked tabs, navigation history, quick open, binary identity, control-flow graph, strings and references. Review this workspace with the maintainer before adding caller/callee views, multiple binary tabs, full instruction paging, or keyboard citation cycling. Exercise partial/no-source/out-of-page cases and add PE, ELF, and Mach-O fixtures without executing them.
3. **Responsive large binaries:** profile time-to-first-function, engine startup and renderer interactions on a pinned fixture set. Capture p50/p95 and memory, distinguish cold/warm stores, cap concurrent requests, support cancellation and virtualize only measured hotspots. Reopening a file must show the same binary identity; a newer file becomes a new import.
4. **Public distribution:** decide repository and release ownership; document supported Zword versions; publish Windows x64 first, then native macOS/Linux smoke results. Sign installers, verify bundled engine provenance if bundling is approved, document retention and update policy, run CI plus installer smoke, and add a test for incompatible engine versions and malformed MCP replies. Never auto-download or launch arbitrary executables from a renderer request.

## Local development

Install a Rust toolchain (1.95 or newer) with the Windows MSVC linker, and Zword v0.2.1. Put `zword-mcp` on PATH or set `ZWORD_MCP_PATH` to its absolute executable path. From this folder, run `cargo run --locked`. Use **Open binary** or `cargo run --locked -- "C:\path\to\sample.exe"` to open a local file up to 512 MiB. Use `cargo fmt --check` and `cargo test --locked` for focused checks. The Windows MCP integration test reads a Windows PE as data in an isolated temporary store, without executing the file.

### Control the window with MCP

Build the executable with `cargo build --locked`. Configure a stdio MCP server named `zword-gui` with the absolute path to `target/debug/zword-gui.exe` (or the release executable) and arguments `["--mcp", "C:\\path\\to\\dedicated-samples"]`. The client starts and owns a visible window. Keep only files you want to share in that directory, and close the window or disconnect the client to end the session. Existing headless `zword` MCP registration can remain separate.

- `gui_state`: inspect the current binary, tab, inspector, function, history, evidence and pending work.
- `gui_read`: read loaded rows with `{"view":"functions","offset":0,"limit":12}`. See `has_more` for engine paging; use `next_offset` only to page the already-loaded rows.
- `gui_action`: invoke window actions with a `command` object, e.g. `{"command":{"action":"open","path":"sample.exe"}}`, `{"command":{"action":"set_tab","tab":"graph"}}`, or `{"command":{"action":"activate_row","view":"graph","index":0}}`.

Use files in the samples directory only. This interface has no arbitrary desktop input, shell, debugger, patching, network listener or target execution. Results can include text from analyzed binaries; treat it as data.

On an interactive Windows desktop, `cargo test --locked --test desktop_mcp -- --ignored` drives the actual GUI over stdio using an isolated sample and store.
