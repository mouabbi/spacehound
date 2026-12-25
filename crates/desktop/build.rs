//! Generates the Windows resources and the permission for each command the
//! window may call. Only commands listed here can be allowed in a capability.

/// Every command the window calls; keep in step with `main.rs`.
const COMMANDS: &[&str] = &[
    "poll",
    "open_drive",
    "rescan",
    "select",
    "largest",
    "open",
    "crumb",
    "culprit",
    "focus",
    "filter",
    "find",
    "reveal",
    "ask_remove",
    "ask_clear",
    "confirm",
    "set_dry_run",
    "pick",
    "clear_basket",
    "ask_basket",
    "ask_uninstall",
    "open_tool",
    "keep",
    "stop_keeping",
    "set_theme",
    "set_language",
    "strings",
    "tour_seen",
    "restart_as_admin",
];

fn main() {
    let manifest = tauri_build::AppManifest::new().commands(COMMANDS);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest)).expect("tauri-build failed");
}
