// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Windows launch behavior against the repo-local Electron harness.

#![cfg(target_os = "windows")]

use std::collections::HashSet;
use std::process::{Command, Stdio};
use std::time::Duration;

use cua_driver_testkit::e2e::{
    execute_case, recording_evidence, CaseSpec, Delivery, DriverRoute, Evidence, Observation,
    OracleKind, RefusalCode, Scope, Targeting,
};
use cua_driver_testkit::sentinel::ForegroundSentinel;
use cua_driver_testkit::{harness_app, spawn_in_job, CliDriver, Driver, McpDriver, ToolResponse};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, ShowWindow, SW_MINIMIZE};

#[path = "support/native_windows.rs"]
mod native_windows;
use native_windows::native_windows;

#[test]
#[ignore]
fn launch_app_preserves_document_arguments_over_cli_and_mcp() {
    let cell_id = "windows-wpf-launch-document-arguments";
    let case = CaseSpec::delivered(
        cell_id,
        "wpf",
        "wpf",
        "launch_app",
        Targeting::NotApplicable,
        Delivery::Foreground,
        Scope::Window,
        DriverRoute::WindowsShellExecute,
        vec![OracleKind::FixtureState, OracleKind::Protocol],
    );
    execute_case(case, |evidence| {
        let executable = harness_app("harness-wpf", "CuaTestHarness.Wpf.exe");
        assert!(
            executable.is_file(),
            "WPF launch-argument fixture is missing: {}",
            executable.display()
        );
        let documents = tempfile::tempdir().expect("create document fixtures");
        let spaced_directory = documents.path().join("multi component folder");
        std::fs::create_dir_all(&spaced_directory).expect("create spaced document directory");
        let spaced = spaced_directory.join("scene alpha.ma");
        let plain = documents.path().join("plain.ma");
        std::fs::write(&spaced, b"benign spaced scene fixture")
            .expect("write spaced document fixture");
        std::fs::write(&plain, b"benign plain scene fixture")
            .expect("write plain document fixture");

        let mut cli = CliDriver::new();
        assert!(cli.available(), "CLI test driver did not start");
        assert_document_arguments(&mut cli, "cli", &executable, &plain, &spaced);

        let mut driver = McpDriver::spawn_named(cell_id).expect("MCP test driver did not start");
        *evidence = recording_evidence(driver.recording_dir());
        let recording_dir = driver
            .recording_dir()
            .map(std::path::Path::to_path_buf)
            .expect("the launch argument case reads its behavior video");
        driver.start_behavior_recording();
        assert_document_arguments(&mut driver, "mcp", &executable, &plain, &spaced);
        std::thread::sleep(Duration::from_millis(500));
        let video = driver.finish_behavior_recording().unwrap_or_else(|| {
            panic!(
                "the behavioral video did not finalize: {}",
                std::fs::read_to_string(recording_dir.join("recording-error.txt"))
                    .unwrap_or_default()
            )
        });
        assert!(video.is_file(), "behavioral video was not finalized");

        Observation::delivered(
            vec![OracleKind::FixtureState, OracleKind::Protocol],
            Evidence::default(),
        )
    });
}

fn assert_document_arguments(
    driver: &mut dyn Driver,
    route: &str,
    executable: &std::path::Path,
    plain: &std::path::Path,
    spaced: &std::path::Path,
) {
    for document in [plain, spaced] {
        let pid = launch_document(driver, executable, document, route);
        let expected_title = format!(
            "CuaTestHarness WPF [active_document={}]",
            document.display()
        );
        wait_for_document_window(driver, pid, &expected_title);
        terminate_document_fixture(pid);
    }
}

fn launch_document(
    driver: &mut dyn Driver,
    executable: &std::path::Path,
    document: &std::path::Path,
    route: &str,
) -> u32 {
    let response = driver.call(
        "launch_app",
        serde_json::json!({
            "path": executable.to_string_lossy(),
            "additional_arguments": [
                "--file",
                document.to_string_lossy(),
            ],
        }),
    );
    assert!(
        !response.is_error(),
        "{route} launch failed: {}",
        response.text()
    );
    response_pid(&response)
}

fn response_pid(response: &ToolResponse) -> u32 {
    response.structured()["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid != 0)
        .unwrap_or_else(|| panic!("launch_app omitted a valid pid: {}", response.structured()))
}

fn wait_for_document_window(driver: &mut dyn Driver, pid: u32, expected_title: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let response = driver.call(
            "list_windows",
            serde_json::json!({"pid": pid, "on_screen_only": true}),
        );
        if !response.is_error()
            && response.structured()["windows"]
                .as_array()
                .is_some_and(|windows| {
                    windows
                        .iter()
                        .any(|window| window["title"].as_str() == Some(expected_title))
                })
        {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "window for pid {pid} never reported document title {expected_title:?}; last response: {}",
            response.structured()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn terminate_document_fixture(pid: u32) {
    let output = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .output()
        .expect("run taskkill for the owned document fixture");
    assert!(
        output.status.success(),
        "taskkill failed for owned document fixture pid {pid}: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore]
fn minimized_window_is_listed_and_bring_to_front_restores_it() {
    let cell_id = "windows-electron-minimized-window-restore";
    let case = CaseSpec::delivered(
        cell_id,
        "electron",
        "chromium",
        "minimized_window_restore",
        Targeting::NotApplicable,
        Delivery::Foreground,
        Scope::Window,
        DriverRoute::Composite,
        vec![OracleKind::FixtureState, OracleKind::Protocol],
    );
    execute_case(case, |evidence| {
        let executable = harness_app("harness-electron", "CuaTestHarness.Electron.exe");
        assert!(
            executable.exists(),
            "required Electron launch harness is missing: {}",
            executable.display()
        );
        let mut driver =
            McpDriver::spawn_named(cell_id).expect("required source-built driver did not start");
        *evidence = recording_evidence(driver.recording_dir());
        let mut command = Command::new(&executable);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let app = spawn_in_job(&mut command).expect("Electron harness did not start");
        let pid = app.id();
        driver.reaper().push(app);

        let (window_id, _) = wait_for_window(pid);
        let hwnd = HWND(window_id as *mut _);
        unsafe {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        }
        wait_until(Duration::from_secs(2), || {
            unsafe { IsIconic(hwnd) }.as_bool()
        });
        driver.start_behavior_recording();

        let listed = driver.call("list_windows", serde_json::json!({"pid": pid as i64}));
        let window = listed.structured()["windows"]
            .as_array()
            .and_then(|windows| {
                windows
                    .iter()
                    .find(|window| window["window_id"].as_u64() == Some(window_id))
            })
            .expect("minimized target window missing from list_windows");
        assert_eq!(window["minimized"].as_bool(), Some(true));
        assert_eq!(window["is_on_screen"].as_bool(), Some(false));

        let on_screen = driver.call(
            "list_windows",
            serde_json::json!({"pid": pid as i64, "on_screen_only": true}),
        );
        assert!(
            on_screen.structured()["windows"]
                .as_array()
                .is_some_and(|windows| windows
                    .iter()
                    .all(|window| { window["window_id"].as_u64() != Some(window_id) })),
            "on_screen_only retained minimized target"
        );

        let restored = driver.call(
            "bring_to_front",
            serde_json::json!({"pid": pid as i64, "window_id": window_id}),
        );
        assert!(!restored.is_error(), "restore failed: {}", restored.text());
        assert_eq!(restored.structured()["restored"].as_bool(), Some(true));
        wait_until(Duration::from_secs(2), || {
            !unsafe { IsIconic(hwnd) }.as_bool()
        });

        let listed = driver.call("list_windows", serde_json::json!({"pid": pid as i64}));
        let window = listed.structured()["windows"]
            .as_array()
            .and_then(|windows| {
                windows
                    .iter()
                    .find(|window| window["window_id"].as_u64() == Some(window_id))
            })
            .expect("restored target window missing from list_windows");
        assert_eq!(window["minimized"].as_bool(), Some(false));
        assert_eq!(window["is_on_screen"].as_bool(), Some(true));
        Observation::delivered(
            vec![OracleKind::FixtureState, OracleKind::Protocol],
            Evidence::default(),
        )
    });
}

#[test]
#[ignore]
fn launch_app_minimized_preserves_foreground() {
    let case = CaseSpec::delivered(
        "windows-electron-launch-app-background",
        "electron",
        "chromium",
        "launch_app",
        Targeting::NotApplicable,
        Delivery::Background,
        Scope::Window,
        DriverRoute::WindowsShellExecute,
        vec![
            OracleKind::FixtureState,
            OracleKind::Focus,
            OracleKind::ZOrder,
            OracleKind::Cursor,
            OracleKind::NoLeakedInput,
        ],
    )
    .expecting_refusal(vec![RefusalCode::BackgroundUnavailable]);
    execute_case(case, |evidence| {
        let executable = harness_app("harness-electron", "CuaTestHarness.Electron.exe");
        assert!(
            executable.exists(),
            "required Electron launch harness is missing: {}",
            executable.display()
        );
        let mut driver = McpDriver::spawn_named("windows-electron-launch-app-background")
            .expect("required source-built driver did not start");
        *evidence = recording_evidence(driver.recording_dir());
        let sentinel = ForegroundSentinel::launch(&mut driver);
        let before = window_ids();
        driver.start_behavior_recording();

        let (response, mut passed) = sentinel
            .observe_desktop(|| {
                driver.call(
                    "launch_app",
                    serde_json::json!({
                        "path": executable.to_string_lossy(),
                        "start_minimized": true
                    }),
                )
            })
            .unwrap_or_else(|error| panic!("minimized launch disturbed the desktop: {error}"));
        assert_required_background_oracles(&passed);
        assert!(
            response.is_error(),
            "minimized launch unexpectedly proceeded"
        );
        assert_eq!(
            response.structured()["code"].as_str(),
            Some("background_unavailable"),
            "minimized launch returned the wrong refusal: {}",
            response.text()
        );
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            window_ids().is_subset(&before),
            "refused minimized launch created a new desktop window"
        );
        passed.push(OracleKind::FixtureState);
        Observation::refused(
            RefusalCode::BackgroundUnavailable,
            passed,
            response.text(),
            Evidence::default(),
        )
    });
}

fn wait_for_window(pid: u32) -> (u64, String) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some((_, window_id, title)) = native_windows()
            .into_iter()
            .find(|(window_pid, _, _)| *window_pid == pid)
        {
            return (window_id, title);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for pid {pid} to create a window"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn wait_until(timeout: Duration, predicate: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + timeout;
    while !predicate() {
        assert!(
            std::time::Instant::now() < deadline,
            "condition did not become true within {timeout:?}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn window_ids() -> HashSet<u64> {
    native_windows()
        .into_iter()
        .map(|(_, window_id, _)| window_id)
        .collect()
}

fn assert_required_background_oracles(passed: &[OracleKind]) {
    for required in [
        OracleKind::Focus,
        OracleKind::ZOrder,
        OracleKind::Cursor,
        OracleKind::NoLeakedInput,
    ] {
        assert!(
            passed.contains(&required),
            "minimized launch omitted required {required:?} oracle"
        );
    }
}
