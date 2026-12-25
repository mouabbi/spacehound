//! The Windows tools the window can open.

use serde::Serialize;
use spacehound_core::shell::{self, Launch};
use spacehound_core::t;

/// The Windows tools a System data card or a refusal can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    StorageSense,
    DiskCleanup,
    /// Settings › Apps, to uninstall what spacehound has no uninstaller for.
    Apps,
}

impl Tool {
    /// The button's words.
    pub fn label(self) -> &'static str {
        match self {
            Tool::StorageSense => t!("tool.open_storage_sense"),
            Tool::DiskCleanup => t!("tool.open_disk_cleanup"),
            Tool::Apps => t!("tool.open_apps"),
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Tool::StorageSense => t!("tool.storage_sense"),
            Tool::DiskCleanup => t!("tool.disk_cleanup"),
            Tool::Apps => t!("uninstall.settings"),
        }
    }

    /// What opening it does.
    pub(super) fn launch(self, drive: &str) -> Launch {
        match self {
            Tool::StorageSense => Launch::Page(shell::STORAGE_SENSE),
            // Started from System32 by its full path: see spacehound_core::shell.
            Tool::DiskCleanup => Launch::disk_cleanup(drive),
            Tool::Apps => Launch::Page(shell::APPS_SETTINGS),
        }
    }

    /// Reads a tool id the window sent ("storage_sense").
    pub fn parse(text: &str) -> Result<Tool, String> {
        [Tool::StorageSense, Tool::DiskCleanup, Tool::Apps]
            .into_iter()
            .find(|t| serde_json::to_value(t).ok().and_then(|v| v.as_str().map(|s| s == text)).unwrap_or(false))
            .ok_or_else(|| t!("refuse.unknown_tool", tool = text))
    }
}
