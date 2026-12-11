#![cfg(windows)]

use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use rmcp::{
    ServiceExt,
    model::CallToolRequestParams,
    service::{RoleClient, RunningService},
    transport::TokioChildProcess,
};
use serde_json::{Value, json};
use tokio::{
    process::Command,
    time::{sleep, timeout},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
        WindowsAndMessaging::{
            EnumWindows, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
            IsZoomed, PostMessageW, SW_MAXIMIZE, SW_RESTORE, SWP_NOACTIVATE, SWP_NOSIZE,
            SWP_NOZORDER, SetWindowPos, ShowWindow, WM_CLOSE,
        },
    },
};

async fn call(
    client: &RunningService<RoleClient, ()>,
    tool: &str,
    args: Value,
    failure: bool,
) -> Result<Value> {
    let request = CallToolRequestParams::new(tool.to_owned())
        .with_arguments(args.as_object().context("arguments object")?.clone());
    let response = timeout(Duration::from_secs(10), client.call_tool(request)).await??;
    ensure!(
        response.is_error.unwrap_or(false) == failure,
        "Unexpected MCP result: {response:?}"
    );
    response
        .structured_content
        .context("Expected structured GUI tool result")
}

async fn action(client: &RunningService<RoleClient, ()>, command: Value) -> Result<Value> {
    call(client, "gui_action", json!({"command": command}), false).await
}

async fn read(client: &RunningService<RoleClient, ()>, view: &str) -> Result<Value> {
    call(
        client,
        "gui_read",
        json!({"view": view, "limit": 24}),
        false,
    )
    .await
}

async fn launch(samples: &Path, data: &Path) -> Result<RunningService<RoleClient, ()>> {
    Ok(launch_with_pid(samples, data).await?.0)
}

async fn launch_with_pid(
    samples: &Path,
    data: &Path,
) -> Result<(RunningService<RoleClient, ()>, u32)> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_zword-gui"));
    command
        .arg("--mcp")
        .arg(samples)
        .env("ZWORD_GUI_DATA_DIR", data)
        .kill_on_drop(true)
        .creation_flags(0x0800_0000);
    let transport = TokioChildProcess::new(command)?;
    let pid = transport.id().context("desktop child process exited")?;
    let client = timeout(Duration::from_secs(10), ().serve(transport)).await??;
    Ok((client, pid))
}

async fn stop(mut client: RunningService<RoleClient, ()>) -> Result<()> {
    client
        .close_with_timeout(Duration::from_secs(3))
        .await?
        .context("desktop MCP did not close")?;
    Ok(())
}

async fn settled(client: &RunningService<RoleClient, ()>) -> Result<Value> {
    timeout(Duration::from_secs(10), async {
        loop {
            let state = call(client, "gui_state", json!({}), false).await?;
            if state["busy"].is_null() {
                return Ok(state);
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await?
}

#[tokio::test]
#[ignore = "requires a Windows desktop session and zword-mcp on PATH"]
async fn stdio_controls_a_live_window_and_rejects_escaped_samples() -> Result<()> {
    let temp = tempfile::tempdir_in(env::var_os("LOCALAPPDATA").context("LOCALAPPDATA")?)?;
    let samples = temp.path().join("samples");
    fs::create_dir(&samples)?;
    let fixture =
        PathBuf::from(env::var_os("WINDIR").context("WINDIR")?).join("System32/where.exe");
    fs::copy(&fixture, samples.join("where.exe"))?;
    fs::copy(&fixture, temp.path().join("outside.exe"))?;
    let client = launch(&samples, &temp.path().join("gui-data")).await?;
    let result = async {
        let initial = call(&client, "gui_state", json!({}), false).await?;
        assert!(initial["binary"].is_null());
        let denied = call(
            &client,
            "gui_action",
            json!({"command": {"action":"open","path":"../outside.exe"}}),
            true,
        )
        .await?;
        assert!(
            denied["error"]
                .as_str()
                .context("expected path diagnostic")?
                .contains("relative")
        );
        let opened = action(&client, json!({"action":"open","path":"where.exe"})).await?;
        assert_eq!(opened["binary"]["name"], "where.exe");
        assert!(opened["busy"].is_null());
        let first = opened["function"]["address"].clone();
        let code = read(&client, "pseudocode").await?;
        let line = code["rows"]
            .as_array()
            .context("expected pseudocode rows")?
            .iter()
            .find(|row| row["source"].is_object())
            .context("fixture should cite bytes")?;
        let selected = action(
            &client,
            json!({"action":"activate_row","view":"pseudocode","index":line["index"]}),
        )
        .await?;
        assert_eq!(selected["selected_evidence"], line["source"]);
        let paged = action(&client, json!({"action":"more","view":"pseudocode"})).await?;
        assert!(paged["pseudocode"]["loaded"].as_u64() > opened["pseudocode"]["loaded"].as_u64());

        let graph = action(&client, json!({"action":"set_tab","tab":"graph"})).await?;
        assert_eq!(graph["tab"], "graph");
        let blocks = read(&client, "graph").await?;
        let entry = blocks["rows"]
            .as_array()
            .context("expected block rows")?
            .iter()
            .find(|row| row["address"] == first)
            .context("expected entry block")?;
        let block = action(
            &client,
            json!({"action":"activate_row","view":"graph","index":entry["index"]}),
        )
        .await?;
        assert_eq!(block["selected_evidence"], entry["first_instruction"]);
        let zoomed = action(&client, json!({"action":"graph_zoom","zoom":"in"})).await?;
        assert_eq!(zoomed["graph"]["zoom_percent"], 125);

        let functions = read(&client, "functions").await?;
        let second = &functions["rows"][1]["address"];
        let jumped = action(&client, json!({"action":"jump","address":second})).await?;
        assert_eq!(&jumped["function"]["address"], second);
        let back = action(&client, json!({"action":"back"})).await?;
        assert_eq!(back["function"]["address"], first);
        let forward = action(&client, json!({"action":"forward"})).await?;
        assert_eq!(&forward["function"]["address"], second);

        let strings = action(
            &client,
            json!({"action":"search_strings","query":"where.pdb"}),
        )
        .await?;
        assert_eq!(strings["tab"], "strings");
        let strings = read(&client, "strings").await?;
        let sample = strings["rows"]
            .as_array()
            .context("expected strings")?
            .iter()
            .find(|row| row["text"] == "where.pdb")
            .context("expected a mapped fixture string")?;
        let refs = action(
            &client,
            json!({"action":"activate_row","view":"strings","index":sample["index"]}),
        )
        .await?;
        assert_eq!(refs["inspector"]["reference_subject"], sample["address"]);
        assert_eq!(refs["inspector"]["tab"], "references");
        let hidden = action(&client, json!({"action":"set_inspector","visible":false})).await?;
        assert_eq!(hidden["inspector"]["visible"], false);
        let closed = action(&client, json!({"action":"close"})).await?;
        assert!(
            closed["binary"].is_null()
                && closed["function"].is_null()
                && closed["strings"].is_null()
        );
        Ok::<(), anyhow::Error>(())
    }
    .await;
    stop(client).await?;
    result
}

#[tokio::test]
#[ignore = "requires a Windows desktop session and zword-mcp on PATH"]
async fn restores_only_the_previous_workspace_for_the_same_sample() -> Result<()> {
    let temp = tempfile::tempdir_in(env::var_os("LOCALAPPDATA").context("LOCALAPPDATA")?)?;
    let samples = temp.path().join("samples");
    let other = temp.path().join("other");
    fs::create_dir(&samples)?;
    fs::create_dir(&other)?;
    let fixture =
        PathBuf::from(env::var_os("WINDIR").context("WINDIR")?).join("System32/where.exe");
    let sample = samples.join("where.exe");
    fs::copy(fixture, &sample)?;
    let data = temp.path().join("gui-data");

    let client = launch(&samples, &data).await?;
    let opened = action(&client, json!({"action":"open","path":"where.exe"})).await?;
    let functions = read(&client, "functions").await?;
    let second = functions["rows"][1]["address"]
        .as_str()
        .context("second function")?;
    action(&client, json!({"action":"jump","address":second})).await?;
    action(&client, json!({"action":"back"})).await?;
    action(&client, json!({"action":"search_functions","query":"sub"})).await?;
    action(
        &client,
        json!({"action":"search_strings","query":"where.pdb"}),
    )
    .await?;
    action(&client, json!({"action":"set_tab","tab":"graph"})).await?;
    let graph = read(&client, "graph").await?;
    let entry = graph["rows"]
        .as_array()
        .context("graph blocks")?
        .iter()
        .find(|row| row["address"] == opened["function"]["address"])
        .context("entry block")?;
    action(
        &client,
        json!({"action":"activate_row","view":"graph","index":entry["index"]}),
    )
    .await?;
    action(&client, json!({"action":"graph_zoom","zoom":"in"})).await?;
    action(&client, json!({"action":"references","address":second})).await?;
    let saved = action(&client, json!({"action":"set_inspector","visible":false})).await?;
    stop(client).await?;

    let isolated = launch(&other, &data).await?;
    assert!(settled(&isolated).await?["binary"].is_null());
    stop(isolated).await?;

    let resumed = launch(&samples, &data).await?;
    let restored = settled(&resumed).await?;
    for key in [
        "function",
        "history",
        "tab",
        "graph",
        "selected_evidence",
        "inspector",
        "layout",
    ] {
        assert_eq!(restored[key], saved[key], "{key}");
    }
    assert_eq!(restored["binary"]["sha256"], saved["binary"]["sha256"]);
    assert_eq!(restored["functions"]["query"], "sub");
    assert_eq!(restored["strings"]["query"], "where.pdb");
    assert_eq!(
        action(&resumed, json!({"action":"forward"})).await?["function"]["address"],
        second
    );
    stop(resumed).await?;

    fs::OpenOptions::new()
        .append(true)
        .open(&sample)?
        .write_all(&[0])?;
    let changed = launch(&samples, &data).await?;
    let refused = settled(&changed).await?;
    assert!(refused["binary"].is_null());
    assert!(refused["function"].is_null());
    assert!(
        refused["error"]
            .as_str()
            .context("changed sample warning")?
            .contains("SHA-256 changed")
    );
    action(&changed, json!({"action":"open","path":"where.exe"})).await?;
    action(&changed, json!({"action":"close"})).await?;
    stop(changed).await?;

    let cleared = launch(&samples, &data).await?;
    let state = settled(&cleared).await?;
    assert!(state["binary"].is_null() && state["error"].is_null());
    stop(cleared).await
}

async fn visible_window(pid: u32) -> Result<HWND> {
    unsafe extern "system" fn find(window: HWND, parameter: LPARAM) -> i32 {
        // EnumWindows calls back synchronously while the search argument is alive.
        let (pid, result) = unsafe { &mut *(parameter as *mut (u32, HWND)) };
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(window, &mut owner) };
        if owner == *pid && unsafe { IsWindowVisible(window) } != 0 {
            let mut text = [0; 32];
            let len = unsafe { GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32) };
            if text[..len as usize]
                .iter()
                .copied()
                .eq("Zword GUI".encode_utf16())
            {
                *result = window;
                return 0;
            }
        }
        1
    }
    timeout(Duration::from_secs(3), async {
        loop {
            let mut search: (u32, HWND) = (pid, std::ptr::null_mut());
            unsafe { EnumWindows(Some(find), (&mut search as *mut _) as LPARAM) };
            if !search.1.is_null() {
                return search.1;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("desktop window was not shown")
}

fn position(window: HWND) -> Result<[i32; 2]> {
    let mut rect = RECT::default();
    let previous =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let ok = unsafe { GetWindowRect(window, &mut rect) };
    unsafe { SetThreadDpiAwarenessContext(previous) };
    ensure!(ok != 0, "Could not read window position");
    Ok([rect.left, rect.top])
}

fn move_window(window: HWND, [x, y]: [i32; 2]) -> Result<()> {
    let previous =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let ok = unsafe {
        SetWindowPos(
            window,
            std::ptr::null_mut(),
            x,
            y,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
        )
    };
    unsafe { SetThreadDpiAwarenessContext(previous) };
    ensure!(ok != 0, "Could not move desktop window");
    Ok(())
}

async fn saved_snapshot(data: &Path, matches: impl Fn(&Value) -> bool) -> Result<(PathBuf, Value)> {
    let mut latest = Value::Null;
    timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(entries) = fs::read_dir(data.join("workspaces")) {
                for entry in entries {
                    let path = entry?.path();
                    if path.extension().is_some_and(|ext| ext == "json") {
                        let snapshot = serde_json::from_slice(&fs::read(&path)?)?;
                        if matches(&snapshot) {
                            return Ok((path, snapshot));
                        }
                        latest = snapshot["window"].clone();
                    }
                }
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .with_context(|| format!("window placement was not saved; last layout: {latest}"))?
}

#[tokio::test]
#[ignore = "requires a Windows desktop session"]
async fn moved_window_restarts_at_its_previous_position() -> Result<()> {
    let temp = tempfile::tempdir_in(env::var_os("LOCALAPPDATA").context("LOCALAPPDATA")?)?;
    let samples = temp.path().join("samples");
    fs::create_dir(&samples)?;
    let data = temp.path().join("gui-data");

    let (client, pid) = launch_with_pid(&samples, &data).await?;
    let window = visible_window(pid).await?;
    let [x, y] = position(window)?;
    let moved = [x + 45, y + 35];
    move_window(window, moved)?;
    assert_eq!(position(window)?, moved);
    saved_snapshot(&data, |snapshot| {
        snapshot["window"]["position_px"] == json!(moved)
    })
    .await
    .with_context(|| format!("moving from [{x},{y}] to {moved:?}"))?;
    stop(client).await?;

    let (client, pid) = launch_with_pid(&samples, &data).await?;
    let window = visible_window(pid).await?;
    assert_eq!(position(window)?, moved);
    unsafe { ShowWindow(window, SW_MAXIMIZE) };
    let (snapshot_path, mut snapshot) =
        saved_snapshot(&data, |snapshot| snapshot["window"]["maximized"] == true)
            .await
            .context("maximizing window")?;
    assert_eq!(snapshot["window"]["position_px"], json!(moved));
    stop(client).await?;

    let (client, pid) = launch_with_pid(&samples, &data).await?;
    let window = visible_window(pid).await?;
    assert_ne!(unsafe { IsZoomed(window) }, 0);
    unsafe { ShowWindow(window, SW_RESTORE) };
    assert_eq!(position(window)?, moved);
    stop(client).await?;

    snapshot["window"]["maximized"] = json!(false);
    snapshot["window"]["position_px"] = json!([1_000_000, 1_000_000]);
    fs::write(&snapshot_path, serde_json::to_vec(&snapshot)?)?;
    let (client, pid) = launch_with_pid(&samples, &data).await?;
    assert_eq!(position(visible_window(pid).await?)?, [x, y]);
    stop(client).await?;

    snapshot["window"]
        .as_object_mut()
        .context("saved window layout")?
        .remove("position_px");
    fs::write(snapshot_path, serde_json::to_vec(&snapshot)?)?;
    let (client, pid) = launch_with_pid(&samples, &data).await?;
    assert_eq!(position(visible_window(pid).await?)?, [x, y]);
    assert!(settled(&client).await?["error"].is_null());
    stop(client).await
}

#[tokio::test]
#[ignore = "requires a Windows desktop session"]
async fn standalone_placement_is_restored_without_using_the_mcp_workspace() -> Result<()> {
    let temp = tempfile::tempdir_in(env::var_os("LOCALAPPDATA").context("LOCALAPPDATA")?)?;
    let data = temp.path().join("gui-data");
    let samples = temp.path().join("samples");
    fs::create_dir(&samples)?;
    let launch_standalone = || {
        Command::new(env!("CARGO_BIN_EXE_zword-gui"))
            .env("ZWORD_GUI_DATA_DIR", &data)
            .kill_on_drop(true)
            .creation_flags(0x0800_0000)
            .spawn()
    };
    let stop_standalone = |window: HWND| {
        ensure!(
            unsafe { PostMessageW(window, WM_CLOSE, 0, 0) } != 0,
            "could not close standalone GUI"
        );
        Ok::<(), anyhow::Error>(())
    };
    let mut first = launch_standalone()?;
    let window = visible_window(first.id().context("standalone child did not start")?).await?;
    let [x, y] = position(window)?;
    let moved = [x + 75, y + 55];
    move_window(window, moved)?;
    stop_standalone(window)?;
    assert!(
        timeout(Duration::from_secs(3), first.wait())
            .await??
            .success()
    );

    let (mcp, pid) = launch_with_pid(&samples, &data).await?;
    assert_eq!(position(visible_window(pid).await?)?, [x, y]);
    stop(mcp).await?;

    let mut reopened = launch_standalone()?;
    let window = visible_window(reopened.id().context("standalone child did not start")?).await?;
    assert_eq!(position(window)?, moved);
    stop_standalone(window)?;
    assert!(
        timeout(Duration::from_secs(3), reopened.wait())
            .await??
            .success()
    );
    Ok(())
}
