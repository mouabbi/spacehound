//! Everything the window draws, worked out on this side so the page only
//! lays it out. Sizes and dates arrive as finished text.

use std::path::Path;
use std::time::Duration;

use serde::Serialize;
use spacehound_core::apps::INSTALLED_TAG;
use spacehound_core::browse::deletes_for_good;
use spacehound_core::categories::{CategoryId, Tier};
use spacehound_core::classify::{Label, Usage, Verdict, after_tag, age, classify, now_ms};
use spacehound_core::drives::{Drive, DriveKind, Space};
use spacehound_core::format::{capacity, gb, pct, size};
use spacehound_core::history::{Estimate, progress_words};
use spacehound_core::paths::{name, relative};
use spacehound_core::recycle;
use spacehound_core::scan::{Item, Phase};

use super::{CulpritState, Engine, MAX_ROWS, Note, capitalize};

#[derive(Serialize)]
pub struct View {
    pub demo: bool,
    pub dry_run: bool,
    /// Started with `--dry-run`: dry run cannot be turned off.
    pub dry_run_forced: bool,
    /// Said across the top while a dry run is on, so it is never forgotten.
    pub dry_run_text: Option<String>,
    pub version: &'static str,
    pub drives: Vec<DriveView>,
    /// Id of the drive on screen.
    pub drive: Option<String>,
    /// "C: is 84% full".
    pub title: String,
    /// "431.0 GB used of 512 GB · 81.0 GB free · NTFS · system drive".
    pub subtitle: String,
    pub scanning: bool,
    /// "Measuring · 38 GB of about 214 GB · 12s · about 40s left".
    pub progress: String,
    /// Path being measured right now.
    pub current: String,
    /// Folders this account may not read.
    pub unreadable: Option<String>,
    /// Why nothing on this drive may be removed.
    pub look_only: Option<String>,
    pub categories: Vec<CategoryView>,
    /// Share of the drive that is free, 0 to 1.
    pub free_share: f64,
    pub free_text: String,
    /// What is safe to clear right now, when anything is.
    pub safe: Option<SafeView>,
    /// Said instead when nothing is.
    pub safe_text: Option<String>,
    /// A removal or clearing in progress.
    pub busy: Option<String>,
    pub busy_path: String,
    /// True when removing and clearing may start.
    pub can_act: bool,
    pub note: Option<Note>,
    /// "~3.2 GB cleared this session".
    pub freed: Option<String>,
    pub detail: Detail,
}

#[derive(Serialize)]
pub struct DriveView {
    pub id: String,
    /// "C: Windows".
    pub title: String,
    /// "system", "removable", "read-only" or empty.
    pub tag: String,
    /// "431 of 512 GB · 81 GB free".
    pub usage: String,
    /// Share used, 0 to 1.
    pub share: f64,
    pub current: bool,
}

#[derive(Serialize)]
pub struct CategoryView {
    pub id: CategoryId,
    pub name: &'static str,
    pub color: String,
    pub size: String,
    /// Share of the drive, 0 to 1.
    pub share: f64,
    /// Caches and the Recycle Bin: safe to clear.
    pub safe: bool,
    pub selected: bool,
}

#[derive(Serialize)]
pub struct SafeView {
    pub total: String,
    pub label: &'static str,
    pub ids: Vec<CategoryId>,
}

#[derive(Serialize)]
pub struct Detail {
    pub category: CategoryId,
    pub name: &'static str,
    pub color: String,
    /// "Review first".
    pub tier: &'static str,
    pub tier_kind: Tier,
    /// What the tier means, for its tooltip.
    pub tier_about: &'static str,
    /// Names of the opened folders, outermost first.
    pub crumbs: Vec<String>,
    /// The category's blurb, or the opened folder's path.
    pub about: String,
    pub size: String,
    /// "about 11% of the disk".
    pub share: String,
    pub junk: Option<String>,
    pub unused: Option<String>,
    pub junk_only: bool,
    pub listing: bool,
    /// Label of the button that clears this whole category, when it can be cleared.
    pub clear: Option<&'static str>,
    /// "42 items · measuring".
    pub count: String,
    pub items: Vec<ItemView>,
    /// "… and 12 smaller".
    pub more: Option<String>,
    pub empty: Option<String>,
    /// Path of the item shown open.
    pub focus: Option<String>,
}

#[derive(Serialize)]
pub struct ItemView {
    /// The full path: what the window sends back to act on this item.
    pub path: String,
    pub name: String,
    /// The folder it is in, shortened; empty when obvious.
    pub place: String,
    pub size: String,
    /// Share of what is on screen.
    pub pct: String,
    pub dir: bool,
    pub verdict: Verdict,
    /// "junk", "unused", "system", "app" or empty: how the tag looks.
    pub tag: &'static str,
    /// What the tag says: "junk", "installed app".
    pub tag_text: &'static str,
    /// Why it got its label, leaving out the date `used` already says;
    /// empty when the date alone decided.
    pub reason: String,
    /// "opened 2 days ago", "app opened 3 days ago". None while only the
    /// folder's own date is known, which says nothing about what is inside.
    pub used: Option<String>,
    /// Not used for half a year.
    pub stale: bool,
    pub culprit: Option<CulpritView>,
    /// The culprit is worth showing even when the item is not open.
    pub telling: bool,
    pub removable: bool,
    pub why_not: Option<String>,
    pub remove_label: &'static str,
    pub for_good: bool,
    pub removing: bool,
}

#[derive(Serialize, Default)]
pub struct CulpritView {
    pub pending: bool,
    /// Relative to the item, "app\node_modules\".
    pub path: String,
    pub size: String,
    pub pct: String,
    pub tag: &'static str,
    /// "name 1.2 GB", for when no single thing holds most of it.
    pub spread: Vec<String>,
}

fn hex((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn share(part: u64, whole: u64) -> f64 {
    if whole == 0 { 0.0 } else { (part as f64 / whole as f64).clamp(0.0, 1.0) }
}

/// Whole gigabytes without the unit: "431".
fn whole_gb(bytes: u64) -> u64 {
    (bytes as f64 / 1e9).round() as u64
}

fn tag(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Junk => "junk",
        Verdict::Unused => "unused",
        Verdict::System => "system",
        Verdict::Yours => "",
    }
}

/// What a tier means, for the tooltip on its tag.
fn tier_about(tier: Tier) -> &'static str {
    match tier {
        Tier::Safe => "Rebuilds itself or was already deleted · clearing it loses nothing",
        Tier::Review => "Some of it can go, some you still need · look before you remove anything here",
        Tier::Keep => "Usually worth keeping · remove something only when you are sure",
    }
}

/// "Measuring · 38 GB of about 214 GB · 12s · about 40s left": the terminal's
/// words (see [`progress_words`]), capitalised.
fn progress(measured: u64, used: u64, time: Duration, estimate: Option<Estimate>) -> String {
    capitalize(&progress_words(measured, used, time, estimate.as_ref()).line())
}

/// A label's reason without the date the usage line already gives: "not
/// touched in 1 year" next to "changed 1 year ago" says the same thing twice.
fn reason_beside(label: Label, bare: Label, usage: Option<&Usage>, now: i64) -> String {
    let Some(u) = usage else { return label.reason };
    // Named for what it is (node_modules, an installer): keep that, drop the date.
    if !bare.reason.is_empty() && bare.verdict == label.verdict {
        return bare.reason;
    }
    let since = now - u.at;
    let dated = [u.text(now), format!("{} in {}", u.kind.not_verb(), age(since))];
    // Only the date decided; anything else (a screen capture) still says something.
    if dated.contains(&label.reason) { String::new() } else { label.reason }
}

/// The reason, or nothing when the "Can't remove" line under it says the same
/// ("installed program · uninstall it in settings › apps").
fn unless_said(reason: String, why_not: Option<&str>) -> String {
    let plain = |text: &str| text.trim().trim_end_matches('.').to_lowercase();
    match why_not {
        Some(why) if plain(why) == plain(&reason) => String::new(),
        _ => reason,
    }
}

/// What a card says about an item, from its labels, its date and why it
/// cannot be removed.
struct Words {
    tag: &'static str,
    tag_text: &'static str,
    reason: String,
    used: Option<String>,
    stale: bool,
}

/// `label` is the item's label knowing its date, `bare` without it.
fn words(label: Label, bare: Label, usage: Option<&Usage>, why_not: Option<&str>, now: i64) -> Words {
    // An installed app is not "system": it is yours, and it goes with its uninstaller.
    let tag_text = label.tag();
    let tag = if tag_text == INSTALLED_TAG { "app" } else { tag(label.verdict) };
    // Only the folder's own date is known until it is measured: say nothing rather than something wrong.
    let usage = usage.filter(|u| u.kind.telling());
    let reason = unless_said(reason_beside(label, bare, usage, now), why_not);
    Words {
        tag,
        tag_text,
        reason: after_tag(&reason, tag_text).to_string(),
        used: usage.map(|u| u.text(now)),
        stale: usage.is_some_and(|u| now - u.at > 180 * 86_400_000),
    }
}

fn safe_label(ids: &[CategoryId]) -> &'static str {
    match ids {
        [CategoryId::Trash] => "Empty the Recycle Bin",
        [CategoryId::Caches] => "Clear caches",
        _ => "Clear caches & Recycle Bin",
    }
}

fn drive_title(drive: &Drive) -> String {
    if drive.label.is_empty() { drive.name.clone() } else { format!("{} {}", drive.name, drive.label) }
}

fn drive_tag(drive: &Drive) -> String {
    let kind = match drive.kind {
        DriveKind::System => "system",
        DriveKind::Data => "",
        DriveKind::Removable => "removable",
    };
    if drive.read_only { format!("{kind} read-only").trim().to_string() } else { kind.to_string() }
}

impl Engine {
    /// Everything the window shows right now.
    pub fn view(&self) -> View {
        let current = self.drives.get(self.drive);
        let space = self.space_now();
        let scanning = self.scan.phase != Phase::Done && current.is_some();
        let whole = if space.total > 0 { space.total } else { self.scan.sizes.iter().sum() };
        let look_only = self.layout.as_ref().and_then(|l| l.look_only.clone()).map(|why| super::capitalize(&why) + ".");
        let safe_ids = if self.busy() { Vec::new() } else { self.safe_ids() };

        View {
            demo: self.demo,
            dry_run: self.dry_run,
            dry_run_forced: self.dry_run_forced,
            dry_run_text: (self.dry_run && !self.demo).then(|| {
                let off = if self.dry_run_forced {
                    "It stays on until spacehound is restarted without --dry-run."
                } else {
                    "Turn it off in the sidebar to clean for real."
                };
                format!("Dry run · nothing is deleted or moved. {off}")
            }),
            version: env!("CARGO_PKG_VERSION"),
            drives: self.drives.iter().enumerate().map(|(i, d)| self.drive_view(d, i == self.drive)).collect(),
            drive: current.map(|d| d.id.clone()),
            title: match current {
                Some(d) if space.total > 0 => format!("{} is {} full", d.name, pct(space.used, space.total)),
                Some(d) => format!("Looking at {}…", d.name),
                None => "No drives found".into(),
            },
            subtitle: match current {
                Some(d) if space.total > 0 => {
                    format!("{} used of {} · {} free · {}", gb(space.used), capacity(space.total), gb(space.available), d.detail())
                }
                Some(d) => d.detail(),
                None => String::new(),
            },
            scanning,
            progress: if scanning {
                let time = self.scan_started.elapsed();
                progress(self.scan.measured, space.used, time, self.scan.estimate(time))
            } else {
                String::new()
            },
            current: if scanning { self.short(Path::new(&self.scan.current)) } else { String::new() },
            unreadable: (!scanning && !self.scan.blocked.is_empty())
                .then(|| format!("{} folders unreadable · run as administrator to include them", self.scan.blocked.len())),
            look_only: look_only.clone(),
            categories: CategoryId::ALL
                .into_iter()
                .map(|id| {
                    let info = id.info();
                    CategoryView {
                        id,
                        name: info.name,
                        color: hex(info.color),
                        size: gb(self.scan.size(id)),
                        share: share(self.scan.size(id), whole),
                        safe: info.tier == Tier::Safe,
                        selected: id == self.selected,
                    }
                })
                .collect(),
            free_share: share(space.available, whole),
            free_text: format!("Free {}", gb(space.available)),
            safe: (!safe_ids.is_empty()).then(|| SafeView {
                total: gb(safe_ids.iter().map(|id| self.scan.size(*id)).sum()),
                label: safe_label(&safe_ids),
                ids: safe_ids.clone(),
            }),
            safe_text: if look_only.is_some() || !safe_ids.is_empty() || self.busy() {
                None
            } else if scanning {
                Some("Looking for space you can get back…".into())
            } else {
                Some("Nothing left that is safe to clear".into())
            },
            busy: self.busy_text(),
            busy_path: self.clearing.as_ref().map(|c| self.short(Path::new(&c.current))).unwrap_or_default(),
            can_act: !scanning && !self.busy(),
            note: self.note.clone(),
            freed: (self.freed > 0).then(|| format!("~{} cleared this session", gb(self.freed))),
            detail: self.detail(),
        }
    }

    /// The drive's space as the scan last saw it, else as the drive list read it.
    fn space_now(&self) -> Space {
        if self.scan.space.total > 0 {
            return self.scan.space;
        }
        self.drives.get(self.drive).and_then(|d| self.spaces.get(&d.id)).copied().unwrap_or_default()
    }

    fn drive_view(&self, drive: &Drive, current: bool) -> DriveView {
        let space = if current { self.space_now() } else { self.spaces.get(&drive.id).copied().unwrap_or_default() };
        DriveView {
            id: drive.id.clone(),
            title: drive_title(drive),
            tag: drive_tag(drive),
            usage: if space.total > 0 {
                format!("{} of {} · {} free", whole_gb(space.used), capacity(space.total), capacity(space.available))
            } else {
                "size unknown".into()
            },
            share: share(space.used, space.total),
            current,
        }
    }

    fn busy_text(&self) -> Option<String> {
        let pretend = if self.dry_run && !self.demo { " (dry run)" } else { "" };
        if let Some(path) = &self.removing {
            let verb = if deletes_for_good(self.selected) { "Deleting" } else { "Moving to the Recycle Bin:" };
            return Some(format!("{verb} {}…{pretend}", self.display_name(path)));
        }
        let clearing = self.clearing.as_ref()?;
        let doing = match clearing.left.first() {
            Some(CategoryId::Trash) => "Emptying the Recycle Bin…",
            _ => "Clearing caches…",
        };
        Some(format!("{doing}{pretend}"))
    }

    fn crumb_name(&self, level: usize, path: &Path) -> String {
        if level == 0 && self.selected == CategoryId::Trash && !self.demo { recycle::display_name(path) } else { name(path) }
    }

    fn detail(&self) -> Detail {
        let id = self.selected;
        let info = id.info();
        let scope = self.scope_size();
        let all = self.all_entries();
        let entries: Vec<Item> = all.iter().take(MAX_ROWS).cloned().collect();
        let (junk, unused) = self.reclaimable();
        let total = self.space_now().total;
        let count = all.len();
        Detail {
            category: id,
            name: info.name,
            color: hex(info.color),
            tier: info.tier.label(),
            tier_kind: info.tier,
            tier_about: tier_about(info.tier),
            crumbs: self.stack.iter().enumerate().map(|(i, l)| self.crumb_name(i, &l.path)).collect(),
            about: self.stack.last().map(|l| self.short(&l.path)).unwrap_or_else(|| info.blurb.to_string()),
            size: gb(scope),
            share: if total > 0 { format!("about {} of the disk", pct(scope, total)) } else { "size of the disk unknown".into() },
            junk: (junk >= 1_000_000).then(|| size(junk)),
            unused: (unused >= 1_000_000).then(|| size(unused)),
            junk_only: self.junk_only,
            listing: self.listing,
            clear: (self.stack.is_empty() && self.scan.phase == Phase::Done && self.can_clear(id) && !self.busy())
                .then_some(safe_label(&[id])),
            count: format!(
                "{count} {}{}{}",
                if count == 1 { "item" } else { "items" },
                if self.junk_only { " labelled junk or unused" } else { "" },
                if self.listing { " · measuring" } else { "" }
            ),
            more: (count > MAX_ROWS).then(|| format!("… and {} smaller", count - MAX_ROWS)),
            empty: entries.is_empty().then(|| self.empty_text()),
            focus: self.focus_path(&entries).map(|p| p.to_string_lossy().into_owned()),
            items: entries.iter().map(|item| self.item_view(item, scope)).collect(),
        }
    }

    fn item_view(&self, item: &Item, scope: u64) -> ItemView {
        let now = now_ms();
        let used = self.usage.get(&item.path);
        let label = classify(item, self.selected, used, now);
        let bare = classify(item, self.selected, None, now);
        let why_not = self.blocked(item);
        let verdict = label.verdict;
        let words = words(label, bare, used, why_not.as_deref(), now);
        let for_good = deletes_for_good(self.selected);
        let culprit = self.culprit_view(item);
        let place = if self.stack.is_empty() && self.selected != CategoryId::Trash {
            item.path.parent().map(|p| self.short(p)).unwrap_or_default()
        } else {
            String::new()
        };
        ItemView {
            path: item.path.to_string_lossy().into_owned(),
            name: self.display_name(&item.path),
            place,
            size: size(item.size),
            pct: pct(item.size, scope),
            dir: item.dir,
            verdict,
            tag: words.tag,
            tag_text: words.tag_text,
            reason: words.reason,
            used: words.used,
            stale: words.stale,
            telling: self.telling(item),
            culprit,
            removable: why_not.is_none(),
            why_not,
            remove_label: if for_good { "Delete for good" } else { "Move to Recycle Bin" },
            for_good,
            removing: self.removing.as_ref() == Some(&item.path),
        }
    }

    fn culprit_view(&self, item: &Item) -> Option<CulpritView> {
        match self.culprits.get(&item.path)? {
            CulpritState::Pending => Some(CulpritView { pending: true, ..CulpritView::default() }),
            CulpritState::Done(c) => {
                if let Some(last) = c.chain.last() {
                    let verdict = classify(last, self.selected, None, now_ms()).verdict;
                    Some(CulpritView {
                        path: relative(&item.path, &last.path) + if last.dir { "\\" } else { "" },
                        size: size(last.size),
                        pct: pct(last.size, item.size),
                        tag: tag(verdict),
                        ..CulpritView::default()
                    })
                } else if c.top.len() > 1 {
                    Some(CulpritView {
                        spread: c.top.iter().map(|t| format!("{} {}", name(&t.path), size(t.size))).collect(),
                        ..CulpritView::default()
                    })
                } else {
                    None
                }
            }
        }
    }

    /// Is a culprit worth showing under its folder without being asked?
    fn telling(&self, item: &Item) -> bool {
        match self.culprits.get(&item.path) {
            Some(CulpritState::Done(c)) => {
                c.chain.last().is_some_and(|last| last.size >= 1_000_000_000 || last.size as f64 >= item.size as f64 * 0.6)
            }
            _ => false,
        }
    }

    fn empty_text(&self) -> String {
        let text = if self.listing {
            "Measuring what is inside…"
        } else if self.layout.is_none() {
            "Looking at this drive…"
        } else if self.junk_only {
            "Nothing here looks like junk."
        } else if self.scan.phase == Phase::Scanning && self.stack.is_empty() {
            "Still measuring…"
        } else if self.selected == CategoryId::System {
            "Windows itself, restore points and anything this scan could not read. Windows manages it."
        } else if !self.stack.is_empty() {
            "Empty, or could not be read."
        } else if self.scan.size(self.selected) < 1_000_000 {
            "Nothing here."
        } else {
            "Nothing large enough to list."
        };
        text.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacehound_core::apps::{INSTALLED_REASON, INSTALLED_REFUSAL, InstalledApp, InstalledApps};
    use spacehound_core::classify::{UsageKind, classify_with};
    use spacehound_core::history::{self, PastScan};
    use std::path::PathBuf;

    const GB: u64 = 1_000_000_000;
    const DAY: i64 = 86_400_000;

    /// The words themselves are tested in core, once for both apps.
    #[test]
    fn progress_is_the_shared_words_capitalised() {
        let past = PastScan { seconds: 52.0, bytes: 214 * GB };
        // 55% of the bytes after 8 seconds is not 55% of the way.
        let early = history::estimate(&past, 118 * GB, Duration::from_secs(8));
        let words = progress_words(118 * GB, 214 * GB, Duration::from_secs(8), Some(&early)).line();
        assert_eq!(words, "measuring · 118 GB of about 214 GB · 8s · about 45s left");
        assert_eq!(
            progress(118 * GB, 214 * GB, Duration::from_secs(8), Some(early)),
            "Measuring · 118 GB of about 214 GB · 8s · about 45s left"
        );
        assert_eq!(progress(12_300_000_000, 0, Duration::from_secs(5), None), "Measuring · 12 GB · 5s");
    }

    #[test]
    fn reasons_leave_the_date_to_the_usage_line() {
        let now = now_ms();
        let reason = |path: &str, dir: bool, days: Option<i64>, kind: UsageKind| {
            let item = Item { path: PathBuf::from(path), size: 1, dir };
            let usage = days.map(|d| Usage { at: now - d * DAY, kind });
            let label = classify(&item, CategoryId::Documents, usage.as_ref(), now);
            let bare = classify(&item, CategoryId::Documents, None, now);
            reason_beside(label, bare, usage.as_ref(), now)
        };
        let modules = r"C:\Users\mo\code\app\node_modules";
        assert_eq!(reason(modules, true, Some(400), UsageKind::Changed), "rebuilds with npm install");
        assert_eq!(reason(modules, true, None, UsageKind::Changed), "rebuilds with npm install");
        let thesis = r"C:\Users\mo\Documents\thesis";
        assert_eq!(reason(thesis, true, Some(400), UsageKind::Changed), "", "not touched in 1 year");
        assert_eq!(reason(thesis, true, Some(400), UsageKind::Opened), "", "not opened in 1 year");
        assert_eq!(reason(thesis, true, Some(2), UsageKind::Opened), "", "opened 2 days ago");
        assert_eq!(reason(thesis, true, Some(400), UsageKind::AppOpened), "", "app not opened in 1 year");
        assert_eq!(reason(thesis, true, Some(3), UsageKind::AppOpened), "", "app opened 3 days ago");
        let shot = r"C:\Users\mo\Pictures\Screenshot 2024.png";
        assert!(reason(shot, false, Some(90), UsageKind::Changed).starts_with("screen capture"));
    }

    /// What the card says for an item in Apps, with these installed apps.
    fn card_words(path: &str, usage: Option<Usage>, apps: &InstalledApps, why_not: Option<&str>) -> Words {
        let now = now_ms();
        let item = Item { path: PathBuf::from(path), size: 6_500_000_000, dir: true };
        let label = classify_with(&item, CategoryId::Apps, usage.as_ref(), now, apps);
        let bare = classify_with(&item, CategoryId::Apps, None, now, apps);
        words(label, bare, usage.as_ref(), why_not, now)
    }

    #[test]
    fn a_folder_only_dated_by_itself_shows_no_date() {
        let now = now_ms();
        let none = InstalledApps::default();
        // CapCut's folder is from 2024; the files inside changed this year.
        let own = Some(Usage { at: now - 800 * DAY, kind: UsageKind::FolderOnly });
        let w = card_words(r"C:\Users\mo\AppData\Local\Tool", own, &none, None);
        assert_eq!(w.used, None);
        assert!(!w.stale);
        assert_eq!(w.tag, "", "not unused on the folder's own date");
        // Measured: the newest change inside decides.
        let inside = Some(Usage { at: now - 800 * DAY, kind: UsageKind::Changed });
        let w = card_words(r"C:\Users\mo\AppData\Local\Tool", inside, &none, None);
        assert_eq!(w.used.as_deref(), Some("changed 2 years ago"));
        assert!(w.stale);
        assert_eq!(w.tag, "unused");
    }

    #[test]
    fn an_app_started_lately_says_so() {
        let now = now_ms();
        let ran = Some(Usage { at: now - 3 * DAY, kind: UsageKind::AppOpened });
        let w = card_words(r"C:\Users\mo\AppData\Local\Tool", ran, &InstalledApps::default(), None);
        assert_eq!(w.used.as_deref(), Some("app opened 3 days ago"));
        assert!(!w.stale);
        assert_eq!(w.reason, "", "the date line already says it");
    }

    #[test]
    fn an_installed_app_says_so_once() {
        let now = now_ms();
        let folder = r"C:\Users\mo\AppData\Local\CapCut";
        let apps = InstalledApps::new(vec![InstalledApp { name: "CapCut".into(), folder: PathBuf::from(folder), uninstall: None }]);
        let old = Some(Usage { at: now - 800 * DAY, kind: UsageKind::Changed });
        let w = card_words(folder, old, &apps, Some(INSTALLED_REFUSAL));
        assert_eq!((w.tag, w.tag_text), ("app", "installed app"));
        assert_eq!(w.reason, "", "the Can't remove line says it");
        assert_eq!(w.used.as_deref(), Some("changed 2 years ago"));
        // Without the refusal under it, the reason says it, after the tag.
        let w = card_words(folder, old, &apps, None);
        assert_eq!(format!("{} · {}", w.tag_text, w.reason), INSTALLED_REASON);
        // Its cache inside is labelled as usual.
        let w = card_words(&format!(r"{folder}\User Data\Cache"), old, &apps, None);
        assert_ne!(w.tag_text, "installed app");
    }

    #[test]
    fn a_reason_is_not_repeated_by_the_refusal() {
        let reason = "installed program · uninstall it in settings › apps".to_string();
        assert_eq!(unless_said(reason.clone(), Some("Installed program · uninstall it in settings › apps.")), "");
        assert_eq!(unless_said(reason.clone(), Some("Windows manages this.")), reason);
        assert_eq!(unless_said(reason.clone(), None), reason);
    }
}
