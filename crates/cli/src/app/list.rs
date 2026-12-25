//! The list on screen: what is in it, searching and ordering it, and moving through folders.

use std::path::{Path, PathBuf};

use spacehound_core::browse;
use spacehound_core::categories::CategoryId;
use spacehound_core::classify::{Label, Usage, Verdict, classify_with, now_ms};
use spacehound_core::kept::label_kept;
use spacehound_core::paths::key;
use spacehound_core::scan::{Item, LargeFile};
use spacehound_core::system_data::{self, PartKind, SystemPart};
use spacehound_core::{demo, t};

use super::choices::Sort;
use super::{App, Confirm, CulpritState, Level, MAX_ROWS, Pane, capitalize, refreshing};

impl App {
    /// True while System data is shown part by part, instead of as items.
    pub fn system_view(&self) -> bool {
        self.in_system() && self.stack.is_empty()
    }

    /// True while System data, or a folder of it, is on screen.
    pub fn in_system(&self) -> bool {
        self.selected == CategoryId::System && !self.largest
    }

    /// The category a listed item belongs to: the list on screen, or among
    /// the largest files the one the scan counted that file in. What may be
    /// done with an item, and what is said about it, goes by this. A file no
    /// longer among them counts as System data, which nothing removes.
    pub fn shown_in(&self, path: &Path) -> CategoryId {
        if !self.largest {
            return self.selected;
        }
        self.scan.largest.iter().find(|f| f.path == path).map_or(CategoryId::System, |f| f.category)
    }

    /// True while Developer is shown with its quick wins first.
    pub fn developer_view(&self) -> bool {
        self.selected == CategoryId::Developer && !self.largest && self.stack.is_empty()
    }

    /// What System data is made of, biggest first, while it is on screen.
    /// Empty until the scan is done and the drive's facts are read.
    pub fn system_parts(&self) -> Vec<SystemPart> {
        match (&self.system_facts, &self.layout) {
            (Some(facts), Some(layout)) if self.system_view() => system_data::breakdown(&self.scan, &layout.drive.root, facts),
            _ => Vec::new(),
        }
    }

    /// The folder a part of System data can be opened as, when it is one
    /// this account may read.
    pub fn part_folder(&self, part: &SystemPart) -> Option<Item> {
        let (path, bytes) = (part.path.as_ref()?, part.size?);
        let listed = self.scan.items(CategoryId::System).iter().any(|i| i.path == *path && i.dir);
        // Measured, so this account may read it; the demo has no such folder.
        let readable = self.system_facts.as_ref().is_some_and(|f| f.update_cache.is_some());
        let update_cache = part.kind == PartKind::UpdateCache && !self.opts.demo && readable;
        (listed || update_cache).then(|| Item { path: path.clone(), size: bytes, dir: true })
    }

    /// True for a developer quick win.
    pub fn is_win(&self, path: &Path) -> bool {
        self.wins.iter().any(|w| w.path == path)
    }

    /// Rows the list on screen has.
    pub(super) fn row_count(&self) -> usize {
        if self.system_view() { self.system_parts().len() } else { self.entries().len() }
    }

    /// The list on screen before the junk filter: the opened folder's
    /// contents, or the category's items. Developer lists its quick wins
    /// first; System lists parts instead (see [`App::system_parts`]).
    fn listed(&self) -> Vec<Item> {
        if !self.stack.is_empty() {
            return self.children.clone();
        }
        if self.system_view() {
            return Vec::new();
        }
        if self.largest {
            return self.scan.largest.iter().map(LargeFile::item).collect();
        }
        let items = self.scan.items(self.selected);
        if !self.developer_view() {
            return items.to_vec();
        }
        let mut list: Vec<Item> = self.wins.iter().map(|w| Item { path: w.path.clone(), size: w.size, dir: true }).collect();
        list.extend(items.iter().filter(|i| !self.is_win(&i.path)).cloned());
        list
    }

    pub fn label(&self, item: &Item) -> Label {
        self.label_with(item, self.usage.get(&item.path))
    }

    /// The label for an item, with the given date.
    pub fn label_with(&self, item: &Item, usage: Option<&Usage>) -> Label {
        let label = classify_with(item, self.shown_in(&item.path), usage, now_ms(), &self.apps);
        match &self.layout {
            Some(layout) => label_kept(label, &item.path, layout.kept()),
            None => label,
        }
    }

    /// Every entry of the list on screen, including those past the drawing
    /// limit: only those of the type asked for, whose names contain the
    /// words searched for, and junk or unused ones with the junk filter on;
    /// in the order asked for.
    pub fn all_entries(&self) -> Vec<Item> {
        let mut list = self.listed();
        let words = self.search.to_lowercase();
        list.retain(|i| self.item_type.matches(i) && (words.is_empty() || self.display_name(&i.path).to_lowercase().contains(&words)));
        if self.junk_only {
            list.retain(|i| matches!(self.label(i).verdict, Verdict::Junk | Verdict::Unused));
        }
        self.sort_entries(&mut list);
        list
    }

    /// Puts the list in the order asked for. Sorting is stable, so equals
    /// stay biggest first; Developer's quick wins stay above its other items.
    fn sort_entries(&self, list: &mut [Item]) {
        let win_first = |item: &Item| self.developer_view() && self.is_win(&item.path);
        match self.sort {
            Sort::Size => {}
            Sort::LastUsed => {
                // Undated after dated: i64::MAX sorts last.
                let used = |item: &Item| self.usage.get(&item.path).filter(|u| u.kind.telling()).map_or(i64::MAX, |u| u.at);
                list.sort_by_cached_key(|item| (!win_first(item), used(item)));
            }
            Sort::Name => list.sort_by_cached_key(|item| (!win_first(item), self.display_name(&item.path).to_lowercase())),
        }
    }

    /// The length of the list before the search, the type and the junk filter.
    pub fn unfiltered_count(&self) -> usize {
        self.listed().len()
    }

    /// True when the list can be searched, sorted and filtered by type:
    /// every list but System data's parts.
    pub fn sortable(&self) -> bool {
        !self.system_view()
    }

    /// Opens the search line: the keys type into it from now on.
    pub fn open_search(&mut self) {
        if !self.sortable() {
            return;
        }
        self.confirm = None;
        self.searching = true;
        self.pane = Pane::List;
    }

    pub fn type_search(&mut self, c: char) {
        self.search.push(c);
        self.list_changed();
    }

    /// Takes the last character off the search; on an empty one, closes the line.
    pub fn erase_search(&mut self) {
        if self.search.pop().is_some() {
            self.list_changed();
        } else {
            self.searching = false;
        }
    }

    /// Closes the search line, keeping the list filtered by it.
    pub fn close_search(&mut self) {
        self.searching = false;
    }

    /// Empties the search and closes its line: the whole list again.
    pub fn clear_search(&mut self) {
        self.searching = false;
        if !self.search.is_empty() {
            self.search.clear();
            self.list_changed();
        }
    }

    /// Another list is on screen: the search was for the one before.
    pub(super) fn forget_search(&mut self) {
        self.searching = false;
        self.search.clear();
    }

    /// The next order, with the highlighted item still highlighted.
    pub fn cycle_sort(&mut self) {
        if !self.sortable() {
            return;
        }
        let current = self.entries().get(self.row).map(|i| i.path.clone());
        self.sort = self.sort.next();
        self.confirm = None;
        self.row = current.and_then(|path| self.entries().iter().position(|i| i.path == path)).unwrap_or(0);
        self.scroll = 0;
        self.touch();
    }

    /// The next type of item to show.
    pub fn cycle_type(&mut self) {
        if !self.sortable() {
            return;
        }
        self.item_type = self.item_type.next();
        self.list_changed();
    }

    /// The list now holds other rows: back to its top.
    fn list_changed(&mut self) {
        self.confirm = None;
        self.row = 0;
        self.scroll = 0;
        self.touch();
    }

    /// What the detail pane draws.
    pub fn entries(&self) -> Vec<Item> {
        let mut list = self.all_entries();
        list.truncate(MAX_ROWS);
        list
    }

    /// Bytes in the list on screen labelled junk, and labelled unused.
    pub fn reclaimable(&self) -> (u64, u64) {
        let (mut junk, mut unused) = (0, 0);
        for item in &self.listed() {
            match self.label(item).verdict {
                Verdict::Junk => junk += item.size,
                Verdict::Unused => unused += item.size,
                _ => {}
            }
        }
        (junk, unused)
    }

    /// Size of whatever the detail pane is looking at.
    pub fn scope_size(&self) -> u64 {
        match self.stack.last() {
            Some(level) => level.size,
            None if self.largest => self.scan.largest.iter().map(|f| f.size).sum(),
            None => self.scan.size(self.selected),
        }
    }

    pub fn toggle_junk_only(&mut self) {
        self.confirm = None;
        self.junk_only = !self.junk_only;
        self.row = 0;
        self.scroll = 0;
        self.touch();
    }

    pub(super) fn clamp_row(&mut self) {
        let count = self.row_count();
        self.row = self.row.min(count.saturating_sub(1));
    }

    pub fn move_row(&mut self, delta: isize) {
        let count = self.row_count();
        if count == 0 {
            return;
        }
        let row = (self.row as isize + delta).clamp(0, count as isize - 1) as usize;
        if row != self.row {
            self.confirm = None;
            self.row = row;
            self.touch();
        }
    }

    pub fn set_row(&mut self, row: usize) {
        if row != self.row {
            self.confirm = None;
        }
        self.row = row;
        self.pane = Pane::List;
        self.touch();
    }

    /// Opens the highlighted folder and measures what is inside.
    pub fn open(&mut self) {
        let item = if self.system_view() {
            self.system_parts().get(self.row).and_then(|part| self.part_folder(part))
        } else {
            self.entries().get(self.row).cloned()
        };
        let Some(item) = item else { return };
        if !item.dir || self.removing.is_some() {
            return;
        }
        self.note = None;
        self.open_item(&item, None);
    }

    /// The row of the category's top level that shows this path.
    fn top_row(&self, path: &Path) -> usize {
        if self.system_view() {
            self.system_parts().iter().position(|p| p.path.as_deref() == Some(path)).unwrap_or(0)
        } else {
            self.all_entries().iter().position(|i| i.path == path).unwrap_or(0)
        }
    }

    /// Opens a folder that is not necessarily in the current list.
    fn open_item(&mut self, item: &Item, highlight: Option<PathBuf>) {
        self.stop_listing();
        self.drop_culprit_work();
        self.confirm = None;
        self.forget_search();
        self.stack.push(Level { path: item.path.clone(), size: item.size });
        self.pane = Pane::List;
        self.row = 0;
        self.scroll = 0;
        if self.opts.demo {
            self.children = demo::demo_children(self.selected, &item.path, item.size, self.stack.len());
            self.listing = false;
            if let Some(target) = highlight {
                self.row = self.children.iter().position(|c| c.path == target).unwrap_or(0);
            }
        } else {
            self.children.clear();
            self.listing = true;
            self.list_highlight = highlight;
            self.list_version = 0;
            self.list_handle = Some(browse::list_folder(&item.path));
        }
        self.touch();
    }

    /// Goes up one folder; from the category's top level, back to the category list.
    pub fn back(&mut self) {
        self.confirm = None;
        if self.stack.is_empty() {
            self.pane = Pane::Sidebar;
            return;
        }
        self.stop_listing();
        self.drop_culprit_work();
        let left = self.stack.pop().expect("stack is not empty");
        match self.stack.pop() {
            None => {
                self.children.clear();
                self.listing = false;
                self.row = self.top_row(&left.path);
                self.scroll = 0;
                self.touch();
            }
            Some(parent) => {
                // Measure the parent again and land on the folder just left.
                self.open_item(&Item { path: parent.path, size: parent.size, dir: true }, Some(left.path));
            }
        }
    }

    /// Jumps to a level of the breadcrumb: None is the category itself.
    pub fn jump(&mut self, level: Option<usize>) {
        match level {
            None => {
                if self.stack.is_empty() {
                    return;
                }
                self.stop_listing();
                self.drop_culprit_work();
                self.confirm = None;
                self.reset_view();
                self.touch();
            }
            Some(level) if level + 1 < self.stack.len() => {
                let target = self.stack[level].clone();
                self.stack.truncate(level);
                self.open_item(&Item { path: target.path, size: target.size, dir: true }, None);
            }
            Some(_) => {}
        }
    }

    /// Opens every folder on the way to the highlighted folder's culprit and lands on it.
    pub fn go_to_culprit(&mut self) {
        let Some(item) = self.entries().get(self.row).cloned() else { return };
        let Some(CulpritState::Done(culprit)) = self.culprits.get(&item.path).cloned() else { return };
        if culprit.chain.is_empty() || self.removing.is_some() {
            return;
        }
        let mut path = vec![item];
        path.extend(culprit.chain);
        let last = path.pop().expect("chain is not empty");
        // Land in the folder that holds the culprit, with the culprit highlighted.
        let target = path.pop().expect("path has the item");
        for level in path {
            self.stack.push(Level { path: level.path, size: level.size });
        }
        self.open_item(&target, Some(last.path));
    }

    // ---- acting on one item -------------------------------------------------------

    /// True when this very item is on the list of what to always keep.
    pub fn is_kept(&self, item: &Item) -> bool {
        self.layout.as_ref().is_some_and(|l| l.kept().lists(&item.path))
    }

    /// True when the item can go on that list: what could be removed, except
    /// in the Recycle Bin, where Windows may use the same name again.
    pub fn can_keep(&self, item: &Item) -> bool {
        self.removal_category(&item.path) != CategoryId::Trash && self.blocked(Some(item)).is_none()
    }

    /// Puts the highlighted item on the list of what to always keep. Taking
    /// it off lowers its protection, so that needs a second press.
    pub fn toggle_keep(&mut self) {
        if self.action.is_some() || self.removing.is_some() {
            return;
        }
        let Some(item) = self.entries().get(self.row).cloned() else { return };
        let name = self.display_name(&item.path);
        let kept = self.is_kept(&item);
        if kept && self.confirm != Some(Confirm::Unkeep(item.path.clone())) {
            self.arm(Confirm::Unkeep(item.path));
            return;
        }
        self.confirm = None;
        if !kept && !self.can_keep(&item) {
            self.note = Some(self.blocked(Some(&item)).unwrap_or_else(|| t!("refuse.cannot_keep").into()));
            return;
        }
        let Some(layout) = &mut self.layout else { return };
        let done = if kept { layout.kept_mut().take_off(&item.path) } else { layout.kept_mut().add(&item.path) };
        self.note = Some(match done {
            Ok(()) if kept => t!("note.unkept", name = name),
            Ok(()) => t!("note.kept", name = name),
            Err(why) => why,
        });
        // Marked before it was kept: it, what is in it, and what holds it.
        if let Some(layout) = &self.layout {
            self.marks.retain(|m| !layout.kept().touches(&m.item.path));
        }
        self.clamp_row();
        self.touch();
    }

    /// Why an item cannot be removed, or None.
    pub fn blocked(&self, item: Option<&Item>) -> Option<String> {
        if self.in_system() || item.is_some_and(|i| self.shown_in(&i.path) == CategoryId::System) {
            return Some(t!("refuse.system_data").into());
        }
        let Some(item) = item else { return Some(t!("note.nothing_selected").into()) };
        let Some(layout) = &self.layout else { return Some(t!("note.still_working").into()) };
        if let Some(why) = &layout.look_only {
            return Some(capitalize(why) + ".");
        }
        let why = if self.opts.demo {
            // The made-up PC has no installers to ask; go by the label
            // instead, as the desktop app does.
            let label = self.label(item);
            let system = (label.verdict == Verdict::System).then(|| capitalize(&label.reason) + ".");
            system.or_else(|| layout.kept().refusal(&key(&item.path)).map(str::to_string))
        } else {
            browse::cannot_remove(&item.path, layout)
        };
        // What always stops it first; then the saved results, which may be out of date.
        why.or_else(|| self.saved.is_some().then(|| refreshing().to_string()))
    }
}
