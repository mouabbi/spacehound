//! The list on screen: what is in it, and moving through folders.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use spacehound_core::browse;
use spacehound_core::categories::CategoryId;
use spacehound_core::classify::{Label, Usage, Verdict, classify, now_ms};
use spacehound_core::i18n;
use spacehound_core::kept::label_kept;
use spacehound_core::scan::{Item, LargeFile};
use spacehound_core::{demo, t};

use super::find::{self, Find};
use super::{CulpritState, Engine, Level, MAX_ROWS, NOT_LISTED, UNCLEAR};

impl Engine {
    // ---- moving around ------------------------------------------------------------

    /// Shows a category in the detail panel, at its top level.
    pub fn select(&mut self, id: CategoryId) {
        if id == self.selected && self.stack.is_empty() && !self.largest {
            return;
        }
        self.stop_listing();
        self.drop_culprit_work();
        self.selected = id;
        self.largest = false;
        self.reset_view();
        self.dirty = true;
    }

    /// Shows the largest files of the whole drive in the detail panel.
    pub fn select_largest(&mut self) {
        if self.largest {
            return;
        }
        self.stop_listing();
        self.drop_culprit_work();
        self.largest = true;
        self.reset_view();
        self.dirty = true;
    }

    /// The category a listed item belongs to: the list on screen, or among
    /// the largest files the one the scan counted that file in. What may be
    /// done with an item, and what is said about it, goes by this. A file no
    /// longer among them counts as System data, which nothing removes.
    pub(super) fn shown_in(&self, path: &Path) -> CategoryId {
        if !self.largest {
            return self.selected;
        }
        self.scan.largest.iter().find(|f| f.path == path).map_or(CategoryId::System, |f| f.category)
    }

    /// The list on screen, before anything narrows it.
    fn on_screen(&self) -> Cow<'_, [Item]> {
        if !self.stack.is_empty() {
            Cow::Borrowed(&self.children)
        } else if self.largest {
            Cow::Owned(self.scan.largest.iter().map(LargeFile::item).collect())
        } else {
            Cow::Borrowed(self.scan.items(self.selected))
        }
    }

    pub(super) fn label(&self, item: &Item) -> Label {
        self.label_in(item, self.shown_in(&item.path))
    }

    pub(super) fn label_in(&self, item: &Item, category: CategoryId) -> Label {
        self.label_dated(item, category, self.usage.get(&item.path))
    }

    /// The label for an item, with the given date.
    pub(super) fn label_dated(&self, item: &Item, category: CategoryId, usage: Option<&Usage>) -> Label {
        let label = classify(item, category, usage, now_ms());
        match &self.layout {
            Some(layout) => label_kept(label, &item.path, layout.kept()),
            None => label,
        }
    }

    /// Every entry of the list on screen the Junk & unused filter keeps, and
    /// the search and kinds too when `searched`, in the order measured.
    pub(super) fn found(&self, searched: bool) -> Vec<Item> {
        let list = self.on_screen();
        let search = searched && self.find.narrows();
        list.iter()
            .filter(|i| !self.junk_only || matches!(self.label(i).verdict, Verdict::Junk | Verdict::Unused))
            .filter(|i| !search || self.find.keeps(i, &self.display_name(&i.path)))
            .cloned()
            .collect()
    }

    /// Every entry of the list on screen, including those past the limit, in
    /// the order asked for.
    pub(super) fn all_entries(&self) -> Vec<Item> {
        let mut list = self.found(true);
        if self.find.sort != find::Sort::Size {
            find::sort(&mut list, self.find.sort, &self.usage, |i| self.display_name(&i.path));
        }
        list
    }

    /// Narrows the list on screen to names holding `query` and items of these
    /// kinds, and puts it in this order. Sent whole on every change.
    pub fn set_find(&mut self, query: &str, sort: &str, kinds: &[String]) -> Result<(), String> {
        let find = Find::parse(query, sort, kinds).or_else(|why| self.refuse(why))?;
        if find != self.find {
            self.find = find;
            self.dirty = true;
        }
        Ok(())
    }

    /// What the detail panel shows, and so the only items the window may act on.
    pub(super) fn entries(&self) -> Vec<Item> {
        let mut list = self.all_entries();
        list.truncate(MAX_ROWS);
        list
    }

    /// The one entry on screen whose path reads exactly like this, as the
    /// window was sent it. Names Windows allows but text cannot hold read
    /// the same once sent; if two such entries match, neither is picked.
    pub(super) fn entry(&self, path: &str) -> Result<Item, &'static str> {
        let mut found = self.entries().into_iter().filter(|i| i.path.to_string_lossy() == path);
        match (found.next(), found.next()) {
            (Some(item), None) => Ok(item),
            (Some(_), Some(_)) => Err(UNCLEAR),
            _ => Err(NOT_LISTED),
        }
    }

    /// The entry on screen for a path from the window, or a refusal.
    pub(super) fn listed(&mut self, path: &str) -> Result<Item, String> {
        self.entry(path).or_else(|why| self.refuse(i18n::text(why)))
    }

    /// The open item: the one asked for, else the first on screen.
    pub(super) fn focus_path(&self, entries: &[Item]) -> Option<PathBuf> {
        self.focus.clone().filter(|f| entries.iter().any(|i| i.path == *f)).or_else(|| entries.first().map(|i| i.path.clone()))
    }

    /// Bytes in the list on screen labelled junk, and labelled unused.
    pub(super) fn reclaimable(&self) -> (u64, u64) {
        let list = self.on_screen();
        let (mut junk, mut unused) = (0, 0);
        for item in list.iter() {
            match self.label(item).verdict {
                Verdict::Junk => junk += item.size,
                Verdict::Unused => unused += item.size,
                _ => {}
            }
        }
        (junk, unused)
    }

    /// Size of whatever the detail panel is looking at.
    pub(super) fn scope_size(&self) -> u64 {
        match self.stack.last() {
            Some(level) => level.size,
            None if self.largest => self.scan.largest.iter().map(|f| f.size).sum(),
            None => self.scan.size(self.selected),
        }
    }

    pub fn set_junk_only(&mut self, on: bool) {
        self.junk_only = on;
        self.dirty = true;
    }

    /// Shows an item open, with its actions, and finds its culprit first.
    pub fn set_focus(&mut self, path: &str) -> Result<(), String> {
        let item = self.listed(path)?;
        self.focus = Some(item.path);
        self.dirty = true;
        Ok(())
    }

    /// Opens a folder from the list and measures what is inside.
    pub fn open(&mut self, path: &str) -> Result<(), String> {
        let item = self.listed(path)?;
        if !item.dir {
            return self.refuse(t!("refuse.only_folders"));
        }
        self.note = None;
        self.open_item(&item, None);
        Ok(())
    }

    /// Opens a folder that is not necessarily in the current list.
    fn open_item(&mut self, item: &Item, highlight: Option<PathBuf>) {
        self.stop_listing();
        self.drop_culprit_work();
        self.stack.push(Level { path: item.path.clone(), size: item.size });
        self.focus = highlight;
        self.find.reset();
        if self.demo {
            self.children = demo::demo_children(self.selected, &item.path, item.size, self.stack.len());
            self.listing = false;
        } else {
            self.children.clear();
            self.listing = true;
            self.list_version = 0;
            self.list_handle = Some(browse::list_folder(&item.path));
        }
        self.dirty = true;
    }

    /// Jumps to a level of the breadcrumb: None is the category itself.
    pub fn crumb(&mut self, level: Option<usize>) -> Result<(), String> {
        match level {
            None => {
                if !self.stack.is_empty() {
                    let left = self.stack.first().map(|l| l.path.clone());
                    self.stop_listing();
                    self.drop_culprit_work();
                    self.reset_view();
                    self.focus = left;
                    self.dirty = true;
                }
                Ok(())
            }
            Some(level) if level + 1 < self.stack.len() => {
                let target = self.stack[level].clone();
                let left = self.stack[level + 1].path.clone();
                self.stack.truncate(level);
                self.open_item(&Item { path: target.path, size: target.size, dir: true }, Some(left));
                Ok(())
            }
            Some(level) if level < self.stack.len() => Ok(()),
            Some(_) => self.refuse(t!("refuse.not_in_crumb")),
        }
    }

    /// Opens every folder on the way to a listed folder's culprit and lands on it.
    pub fn go_to_culprit(&mut self, path: &str) -> Result<(), String> {
        let item = self.listed(path)?;
        let Some(CulpritState::Done(culprit)) = self.culprits.get(&item.path).cloned() else {
            return self.refuse(t!("refuse.culprit_pending"));
        };
        if culprit.chain.is_empty() {
            return self.refuse(t!("refuse.spread_out"));
        }
        let mut path = vec![item];
        path.extend(culprit.chain);
        let last = path.pop().expect("chain is not empty");
        // Land in the folder that holds the culprit, with the culprit open.
        let target = path.pop().expect("path has the item");
        for level in path {
            self.stack.push(Level { path: level.path, size: level.size });
        }
        self.open_item(&target, Some(last.path));
        Ok(())
    }
}
