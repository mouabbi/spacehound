// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! spacehound in a window: see what is filling your Windows disk, find the
//! culprit, and clear what is safe to clear.
//!
//! The page in `ui/` only draws and asks. Everything it may ask is a command
//! below; each one runs off the window's thread, checks its input against
//! what this side listed, and leaves slow work to background threads.

mod engine;
mod settings;

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use tauri::{AppHandle, Manager, PhysicalSize, State, WebviewWindow};

use engine::{Confirmation, Engine, Options, Tool, View, parse_category};
use settings::{Settings, Theme};
use spacehound_core::i18n;

type Shared<'a> = State<'a, Mutex<Engine>>;

/// The engine, even if an earlier call panicked while holding it.
fn engine<'a>(state: &'a Shared) -> MutexGuard<'a, Engine> {
    state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What the window gets from [`poll`]: the view, only when it differs from
/// the one the window has, and a stamp to send back next time.
#[derive(serde::Serialize)]
struct Polled {
    /// Changes whenever the view does. Fits a JavaScript number exactly.
    stamp: u64,
    view: Option<View>,
}

/// Everything the window shows; called a few times a second while something
/// moves, about once a second when nothing does. `since` is the stamp of the
/// view the window has: when nothing changed, no view is sent and the window
/// draws nothing.
#[tauri::command(async)]
fn poll(state: Shared<'_>, since: Option<u64>) -> Result<Polled, String> {
    let view = {
        let mut engine = engine(&state);
        engine.tick();
        engine.view()
    };
    Ok(polled(view, since))
}

fn polled(view: View, since: Option<u64>) -> Polled {
    let stamp = stamp_of(&view);
    Polled { stamp, view: (since != Some(stamp)).then_some(view) }
}

/// A hash of the view as the window would receive it, cut to 53 bits so
/// JavaScript reads it back unchanged.
fn stamp_of(view: &View) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_vec(view).unwrap_or_default().hash(&mut hasher);
    hasher.finish() & ((1 << 53) - 1)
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

/// Shows the largest files of the whole drive.
#[tauri::command(async)]
fn largest(state: Shared<'_>) -> Result<(), String> {
    engine(&state).select_largest();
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

/// Narrows the item list to names holding `query` and items of these kinds,
/// in this order ("size", "used", "name").
#[tauri::command(async)]
fn find(state: Shared<'_>, query: String, sort: String, kinds: Vec<String>) -> Result<(), String> {
    engine(&state).set_find(&query, &sort, &kinds)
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

/// Puts a listed item on the list of what to always keep.
#[tauri::command(async)]
fn keep(state: Shared<'_>, path: String) -> Result<(), String> {
    engine(&state).keep(&path)
}

/// Takes something off that list.
#[tauri::command(async)]
fn stop_keeping(state: Shared<'_>, path: String) -> Result<(), String> {
    engine(&state).stop_keeping(&path)
}

/// Light, dark, or as Windows is ("system"): for the page, which follows it,
/// and for the window's frame.
#[tauri::command(async)]
fn set_theme(window: WebviewWindow, state: Shared<'_>, theme: String) -> Result<(), String> {
    let theme = Theme::parse(&theme)?;
    engine(&state).set_theme(theme)?;
    window.set_theme(theme.window()).map_err(|e| e.to_string())
}

/// Switches the language both sides speak. The page then asks for its
/// [`strings`] again; names worked out during the scan follow at the next one.
#[tauri::command(async)]
fn set_language(state: Shared<'_>, language: String) -> Result<(), String> {
    let mut engine = engine(&state);
    engine.set_language(&language)?;
    i18n::set(engine.language());
    Ok(())
}

/// Every text the page shows itself, in the language spoken now: one
/// catalog for both apps.
#[tauri::command(async)]
fn strings() -> HashMap<&'static str, &'static str> {
    i18n::catalog(i18n::current())
}

/// The first-run tour was closed, skipped or finished.
#[tauri::command(async)]
fn tour_seen(state: Shared<'_>) -> Result<(), String> {
    engine(&state).tour_seen()
}

/// Starts spacehound again as administrator, so it can read every folder,
/// and closes this one. Windows asks first. The engine is not held while it
/// asks, so the window keeps drawing.
#[tauri::command(async)]
fn restart_as_admin(app: AppHandle, state: Shared<'_>) -> Result<(), String> {
    if !engine(&state).may_restart()? {
        return Ok(());
    }
    match spacehound_core::shell::restart_as_admin() {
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

/// The language `--lang fr` or `--lang=fr` asks for; an unknown one is ignored
/// rather than keeping the window from opening.
fn lang_arg(args: &[String]) -> Option<i18n::Lang> {
    let value = args.iter().position(|a| a == "--lang").and_then(|i| args.get(i + 1)).map(String::as_str);
    let value = value.or_else(|| args.iter().find_map(|a| a.strip_prefix("--lang=")));
    value.and_then(i18n::Lang::parse)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let demo = has("--demo") || std::env::var("SPACEHOUND_DEMO").is_ok_and(|v| v == "1");
    // Before anything is put in words, the scan's names included: --lang for
    // this run, else the chosen language, else Windows' own. --lang is not
    // saved, as in the terminal app.
    let file = Settings::file();
    let chosen = file.as_deref().map(Settings::load_from).unwrap_or_default();
    i18n::set(lang_arg(&args).unwrap_or_else(|| chosen.lang()));
    let engine =
        Engine::new(Options { demo, dry_run: has("--dry-run"), elevated: spacehound_core::shell::is_elevated() }).with_settings(file);
    let theme = engine.theme();

    let result = tauri::Builder::default()
        .manage(Mutex::new(engine))
        .setup(move |app| {
            if let Some(window) = app.get_webview_window("main") {
                fit_to_screen(&window);
                if theme != Theme::System {
                    let _ = window.set_theme(theme.window());
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            poll,
            open_drive,
            rescan,
            select,
            largest,
            open,
            crumb,
            culprit,
            focus,
            filter,
            find,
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
            keep,
            stop_keeping,
            set_theme,
            set_language,
            strings,
            tour_seen,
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
    fn reads_the_language_from_the_command_line() {
        let args = |list: &[&str]| list.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_eq!(lang_arg(&args(&["--demo", "--lang", "fr"])), Some(i18n::Lang::Fr));
        assert_eq!(lang_arg(&args(&["--lang=en"])), Some(i18n::Lang::En));
        assert_eq!(lang_arg(&args(&["--lang", "xx"])), None);
        assert_eq!(lang_arg(&args(&["--demo"])), None);
    }

    #[test]
    fn an_unchanged_view_is_not_sent_again() {
        let mut engine = Engine::new(Options { demo: true, dry_run: false, elevated: false });
        // Let the demo settle: wait for two polls in a row with the same view.
        let mut last = None;
        for _ in 0..500 {
            engine.tick();
            let stamp = stamp_of(&engine.view());
            if last == Some(stamp) {
                break;
            }
            last = Some(stamp);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let first = polled(engine.view(), None);
        assert!(first.view.is_some(), "the first poll always gets the view");
        assert!(first.stamp < (1 << 53), "the stamp survives a JavaScript number");
        engine.tick();
        let again = polled(engine.view(), Some(first.stamp));
        assert_eq!(again.stamp, first.stamp);
        assert!(again.view.is_none(), "nothing changed: nothing sent");
        // A change makes a new stamp and sends the view.
        engine.select(spacehound_core::CategoryId::Caches);
        let changed = polled(engine.view(), Some(first.stamp));
        assert_ne!(changed.stamp, first.stamp);
        assert!(changed.view.is_some());
        // A window that lost its view (reloaded) gets it whatever the stamp.
        assert!(polled(engine.view(), Some(first.stamp ^ 1)).view.is_some());
    }

    #[test]
    fn the_cache_finder_knows_this_apps_own_data_folder() {
        // WebView2 keeps the window's data in AppData\Local\<identifier>: never offered as a cache.
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let identifier = conf["identifier"].as_str().unwrap();
        assert!(spacehound_core::appcaches::OWN_FOLDERS.contains(&identifier), "{identifier}");
    }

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
