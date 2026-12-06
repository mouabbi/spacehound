// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! spacehound in a window: see what is filling your Windows disk, find the
//! culprit, and clear what is safe to clear.
//!
//! The page in `ui/` only draws and asks. Everything it may ask is a command
//! below; each one runs off the window's thread, checks its input against
//! what this side listed, and leaves slow work to background threads.

mod engine;
mod shell;

use std::sync::{Mutex, MutexGuard};

use tauri::{AppHandle, Manager, PhysicalSize, State, WebviewWindow};

use engine::{Confirmation, Engine, Options, Tool, View, parse_category};

type Shared<'a> = State<'a, Mutex<Engine>>;

/// The engine, even if an earlier call panicked while holding it.
fn engine<'a>(state: &'a Shared) -> MutexGuard<'a, Engine> {
    state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Everything the window shows; called a few times a second.
#[tauri::command(async)]
fn poll(state: Shared<'_>) -> Result<View, String> {
    let mut engine = engine(&state);
    engine.tick();
    Ok(engine.view())
}

#[tauri::command(async)]
fn open_drive(state: Shared<'_>, id: String) -> Result<(), String> {
    engine(&state).open_drive(&id)
}

#[tauri::command(async)]
fn rescan(state: Shared<'_>) -> Result<(), String> {
    engine(&state).rescan()
}

#[tauri::command(async)]
fn select(state: Shared<'_>, category: String) -> Result<(), String> {
    let id = parse_category(&category)?;
    engine(&state).select(id);
    Ok(())
}

#[tauri::command(async)]
fn open(state: Shared<'_>, path: String) -> Result<(), String> {
    engine(&state).open(&path)
}

/// Jumps to a breadcrumb level; none is the category itself.
#[tauri::command(async)]
fn crumb(state: Shared<'_>, level: Option<usize>) -> Result<(), String> {
    engine(&state).crumb(level)
}

#[tauri::command(async)]
fn culprit(state: Shared<'_>, path: String) -> Result<(), String> {
    engine(&state).go_to_culprit(&path)
}

#[tauri::command(async)]
fn focus(state: Shared<'_>, path: String) -> Result<(), String> {
    engine(&state).set_focus(&path)
}

#[tauri::command(async)]
fn filter(state: Shared<'_>, junk: bool) -> Result<(), String> {
    engine(&state).set_junk_only(junk);
    Ok(())
}

#[tauri::command(async)]
fn reveal(state: Shared<'_>, path: String) -> Result<(), String> {
    engine(&state).reveal(&path)
}

#[tauri::command(async)]
fn ask_remove(state: Shared<'_>, path: String) -> Result<Confirmation, String> {
    engine(&state).ask_remove(&path)
}

#[tauri::command(async)]
fn ask_clear(state: Shared<'_>, categories: Vec<String>) -> Result<Confirmation, String> {
    let ids = categories.iter().map(|c| parse_category(c)).collect::<Result<Vec<_>, _>>()?;
    engine(&state).ask_clear(&ids)
}

#[tauri::command(async)]
fn confirm(state: Shared<'_>, token: u64) -> Result<(), String> {
    engine(&state).confirm(token)
}

#[tauri::command(async)]
fn set_dry_run(state: Shared<'_>, on: bool) -> Result<(), String> {
    engine(&state).set_dry_run(on)
}

/// Puts a listed item in the cleanup basket, or takes it out.
#[tauri::command(async)]
fn pick(state: Shared<'_>, path: String, on: bool) -> Result<(), String> {
    engine(&state).pick(&path, on)
}

#[tauri::command(async)]
fn clear_basket(state: Shared<'_>) -> Result<(), String> {
    engine(&state).clear_basket()
}

#[tauri::command(async)]
fn ask_basket(state: Shared<'_>) -> Result<Confirmation, String> {
    engine(&state).ask_basket()
}

#[tauri::command(async)]
fn ask_uninstall(state: Shared<'_>, path: String) -> Result<Confirmation, String> {
    engine(&state).ask_uninstall(&path)
}

/// Opens Storage Sense, Disk Cleanup or Settings › Apps.
#[tauri::command(async)]
fn open_tool(state: Shared<'_>, tool: String) -> Result<(), String> {
    let tool = Tool::parse(&tool)?;
    engine(&state).open_tool(tool)
}

/// Starts spacehound again as administrator, so it can read every folder,
/// and closes this one. Windows asks first. The engine is not held while it
/// asks, so the window keeps drawing.
#[tauri::command(async)]
fn restart_as_admin(app: AppHandle, state: Shared<'_>) -> Result<(), String> {
    if !engine(&state).may_restart()? {
        return Ok(());
    }
    match shell::restart_as_admin() {
        Ok(()) => {
            app.exit(0);
            Ok(())
        }
        Err(why) => Err(engine(&state).restart_failed(&why)),
    }
}

/// The window's inside size that fits a screen area, or None when it already
/// fits: the outside (frame and title bar included) is kept within `area`.
fn fitted(outer: PhysicalSize<u32>, inner: PhysicalSize<u32>, area: PhysicalSize<u32>) -> Option<PhysicalSize<u32>> {
    if outer.width <= area.width && outer.height <= area.height {
        return None;
    }
    let frame_w = outer.width.saturating_sub(inner.width);
    let frame_h = outer.height.saturating_sub(inner.height);
    Some(PhysicalSize::new(outer.width.min(area.width).saturating_sub(frame_w), outer.height.min(area.height).saturating_sub(frame_h)))
}

/// Keeps the window on the screen. Its usual size is taller than a laptop's
/// 1080p screen at 150% (1280x720 with the taskbar taking some): Windows
/// would leave its bottom, and most of the item list, below the edge. Such a
/// window opens maximized, and is restored to a size that fits.
fn fit_to_screen(window: &WebviewWindow) {
    let (Ok(Some(monitor)), Ok(outer), Ok(inner)) = (window.current_monitor(), window.outer_size(), window.inner_size()) else {
        return;
    };
    if let Some(size) = fitted(outer, inner, monitor.work_area().size) {
        let _ = window.set_size(size);
        let _ = window.center();
        let _ = window.maximize();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let demo = has("--demo") || std::env::var("SPACEHOUND_DEMO").is_ok_and(|v| v == "1");
    let engine = Engine::new(Options { demo, dry_run: has("--dry-run"), elevated: shell::is_elevated() });

    let result = tauri::Builder::default()
        .manage(Mutex::new(engine))
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                fit_to_screen(&window);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            poll,
            open_drive,
            rescan,
            select,
            open,
            crumb,
            culprit,
            focus,
            filter,
            reveal,
            ask_remove,
            ask_clear,
            confirm,
            set_dry_run,
            pick,
            clear_basket,
            ask_basket,
            ask_uninstall,
            open_tool,
            restart_as_admin
        ])
        .run(tauri::generate_context!());
    if let Err(error) = result {
        eprintln!("spacehound: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_too_big_for_the_screen_is_made_to_fit() {
        let size = PhysicalSize::new;
        // 1280x820 at 150% on a 1080p screen whose taskbar leaves 1920x1032.
        let outer = size(1932, 1271);
        let inner = size(1920, 1230);
        assert_eq!(fitted(outer, inner, size(1920, 1032)), Some(size(1908, 991)));
        // Room to spare: left alone.
        assert_eq!(fitted(size(1296, 860), size(1280, 820), size(2560, 1400)), None);
        assert_eq!(fitted(size(1296, 860), size(1280, 820), size(1296, 860)), None);
    }
}
