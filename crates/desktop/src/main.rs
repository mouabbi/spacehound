// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! spacehound in a window: see what is filling your Windows disk, find the
//! culprit, and clear what is safe to clear.
//!
//! The page in `ui/` only draws and asks. Everything it may ask is a command
//! below; each one runs off the window's thread, checks its input against
//! what this side listed, and leaves slow work to background threads.

mod engine;

use std::sync::{Mutex, MutexGuard};

use tauri::State;

use engine::{Confirmation, Engine, Options, View, parse_category};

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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let demo = has("--demo") || std::env::var("SPACEHOUND_DEMO").is_ok_and(|v| v == "1");
    let engine = Engine::new(Options { demo, dry_run: has("--dry-run") });

    let result = tauri::Builder::default()
        .manage(Mutex::new(engine))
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
            set_dry_run
        ])
        .run(tauri::generate_context!());
    if let Err(error) = result {
        eprintln!("spacehound: {error}");
        std::process::exit(1);
    }
}
