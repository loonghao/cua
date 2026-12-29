// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Narrow entry points for an embedded host that already owns the foreground.
//! Keep the native input implementation and its checks in the driver.

use crate::{focus::Fronted, input};
use anyhow::{ensure, Result};
use cua_driver_core::{drag_path::DragPath, os::Drag};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

pub use crate::virtualdesk::to_virtualdesk_absolute;

pub fn integrity_block(window: u64) -> Option<String> {
    input::refuse_uipi(window).err().map(|e| e.to_string())
}

fn require_foreground(window: u64) -> Result<()> {
    ensure!(
        window != 0 && unsafe { GetForegroundWindow() }.0 as u64 == window,
        "the exact window must already be in front"
    );
    input::refuse_uipi(window)?;
    Ok(())
}

pub fn press_key(window: u64, key: &str, modifiers: &[&str]) -> Result<()> {
    require_foreground(window)?;
    let modifiers: Vec<_> = modifiers.iter().map(|s| (*s).to_owned()).collect();
    let front = Fronted::keep(window)?;
    input::keyboard::send_key(&front, key, &modifiers, || Ok(()))?;
    Ok(())
}

pub fn drag_screen(
    window: u64,
    from: (i32, i32),
    to: (i32, i32),
    steps: usize,
    button: &str,
) -> Result<()> {
    require_foreground(window)?;
    let point = |(x, y): (i32, i32)| (f64::from(x), f64::from(y));
    let drag = Drag {
        path: DragPath::new(point(from), point(to), steps),
        button: button.into(),
        modifiers: Vec::new(),
        duration_ms: 0,
    };
    input::inject::inject_drag(window, &drag.path, &drag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_target_is_rejected_before_any_native_input() {
        assert!(press_key(0, "a", &[]).is_err());
        assert!(drag_screen(0, (0, 0), (1, 1), 2, "left").is_err());
    }
}
