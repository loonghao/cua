// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Where Windows draws the agent cursors of [`cursor_overlay::OVERLAY`].

#[cfg(target_os = "windows")]
mod layered;

#[cfg(target_os = "windows")]
pub use layered::CaptureExcluder;

#[cfg(target_os = "windows")]
static WINDOW_TITLE: std::sync::OnceLock<Option<Vec<u16>>> = std::sync::OnceLock::new();

#[cfg(target_os = "windows")]
fn renderer_title(id: &str) -> Option<Vec<u16>> {
    if id.is_empty() || id.len() > 200 || id.contains('\0') {
        return None;
    }
    Some(
        format!("Cua.AgentCursorOverlay.{id}\0")
            .encode_utf16()
            .collect(),
    )
}

/// Start the overlay with `config`. It opens nothing until a cursor shows.
pub fn init(config: cursor_overlay::CursorConfig) {
    #[cfg(target_os = "windows")]
    WINDOW_TITLE.get_or_init(|| renderer_title(&config.cursor_id));
    cursor_overlay::OVERLAY.init(config);
    cursor_overlay::OVERLAY.start(open);
}

#[cfg(all(test, target_os = "windows"))]
#[test]
fn renderer_title_is_opt_in_and_never_truncates_an_identity() {
    assert_eq!(renderer_title(""), None);
    assert_eq!(renderer_title("a\0b"), None);
    assert_eq!(renderer_title(&"x".repeat(201)), None);
    assert_eq!(
        String::from_utf16(&renderer_title("test-1").unwrap()).unwrap(),
        "Cua.AgentCursorOverlay.test-1\0"
    );
}

fn open() -> cursor_overlay::Opened {
    #[cfg(target_os = "windows")]
    {
        layered::LayeredSurface::open()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(cua_driver_core::agent_cursor::OverlayUnavailableReason::InitializationFailed)
    }
}
