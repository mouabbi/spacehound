//! Everything the window draws, worked out on this side so the page only
//! lays it out. Sizes and dates arrive as finished text.

use std::path::Path;
use std::time::Duration;

use serde::Serialize;
use spacehound_core::apps::installed_tag;
use spacehound_core::categories::{CategoryId, Tier};
use spacehound_core::classify::{Label, Usage, UsageKind, Verdict, after_tag, now_ms};
use spacehound_core::developer::DiskKind;
use spacehound_core::drives::{Drive, DriveKind, Space};
use spacehound_core::format::{capacity, gb, pct, size};
use spacehound_core::growth::{self, Growth};
use spacehound_core::history::{Estimate, progress_words};
use spacehound_core::paths::{name, relative};
use spacehound_core::recycle;
use spacehound_core::saved;
use spacehound_core::scan::{Item, Phase};
use spacehound_core::system_data::{PartKind, SystemPart, breakdown};
use spacehound_core::{i18n, t, tn};

use super::find::{Kind, Sort, id_of};
use super::{CulpritState, Engine, Fix, MAX_ROWS, Note, Target, Tool, capitalize};
use crate::settings::{Theme, languages};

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
    /// "12.4 GB more used than 23 days ago · Developer +8.1 GB".
    pub growth: Option<String>,
    pub scanning: bool,
    /// "Measuring · 38 GB of about 214 GB · 12s · about 40s left", after
    /// "Results from 2 hours ago · refreshing" while a kept scan is shown.
    pub progress: String,
    /// The scan on screen was kept from an earlier run: "Results from 2 hours
    /// ago · refreshing". Nothing can be removed or picked until it is fresh.
    pub kept: Option<String>,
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
    /// True when items may go in the basket.
    pub can_pick: bool,
    pub note: Option<Note>,
    /// "~3.2 GB cleared this session".
    pub freed: Option<String>,
    /// The unreadable line offers to restart as administrator.
    pub can_elevate: bool,
    /// Said after something went to the Recycle Bin, until it is emptied.
    pub bin: Option<BinView>,
    /// What is picked for removing together, when anything is.
    pub basket: Option<BasketView>,
    /// What the last basket did.
    pub result: Option<ResultView>,
    pub detail: Detail,
    pub settings: SettingsView,
}

#[derive(Serialize)]
pub struct SettingsView {
    pub theme: Theme,
    pub language: String,
    pub languages: Vec<Choice>,
    /// The first-run tour is due: it was never closed.
    pub tour: bool,
    /// What to always keep.
    pub kept: Vec<KeptView>,
}

/// Something on the list of what to always keep.
#[derive(Serialize)]
pub struct KeptView {
    /// The full path: what the window sends back to take it off.
    pub path: String,
    /// The path as shown, shortened.
    pub text: String,
}

/// One choice in a menu: what the window sends back, and what it shows.
#[derive(Serialize)]
pub struct Choice {
    pub id: String,
    pub label: &'static str,
}

/// The search, order and kinds above the item list.
#[derive(Serialize)]
pub struct FindView {
    pub query: String,
    pub sort: Sort,
    pub sorts: Vec<Choice>,
    pub kinds: Vec<KindView>,
    /// Some items may be left out.
    pub narrows: bool,
}

#[derive(Serialize)]
pub struct KindView {
    pub id: Kind,
    pub label: &'static str,
    pub on: bool,
}

#[derive(Serialize)]
pub struct BinView {
    /// "13.3 GB is in the Recycle Bin · empty it to get the space back".
    pub text: String,
    /// Emptying it may start now.
    pub can_empty: bool,
}

#[derive(Serialize)]
pub struct BasketView {
    /// "3 items · 18.4 GB".
    pub text: String,
    pub count: usize,
}

#[derive(Serialize)]
pub struct ResultView {
    /// Tells one result from the next, so a closed one stays closed.
    pub id: u64,
    /// "You freed 18.2 GB".
    pub title: String,
    /// "C: is now 86% full · 70.1 GB free".
    pub line: String,
    /// Each item, with what became of it.
    pub items: Vec<Target>,
    /// "7.6 GB is in the Recycle Bin · empty it to get the space back".
    pub bin: Option<String>,
    pub can_empty: bool,
    pub notice: Option<String>,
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
    /// The largest files of the drive, from every category.
    pub largest: bool,
    pub name: &'static str,
    pub color: String,
    /// "Review first"; empty for the largest files, which have no one tier.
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
    /// The same for the map's note: "not shown: 12 smaller".
    pub not_shown: Option<String>,
    pub empty: Option<String>,
    /// Path of the item shown open.
    pub focus: Option<String>,
    /// The All / Junk & unused filter, the search and the order apply to this list.
    pub filters: bool,
    pub find: FindView,
    /// What System data is made of, shown instead of its items.
    pub system: Option<Vec<PartView>>,
    /// Developer quick wins, above the developer tools.
    pub quick: Option<QuickView>,
}

/// One part of System data: what it is and the official way to shrink it.
#[derive(Serialize)]
pub struct PartView {
    pub name: &'static str,
    /// "12.8 GB", or why it is not known.
    pub size: String,
    pub known: bool,
    /// Share of System data, "12%", when known.
    pub pct: String,
    pub about: &'static str,
    pub shrink: Option<&'static str>,
    /// The Windows tools the shrink line names.
    pub tools: Vec<ToolView>,
}

#[derive(Serialize)]
pub struct ToolView {
    pub id: Tool,
    pub label: &'static str,
}

impl From<Tool> for ToolView {
    fn from(id: Tool) -> ToolView {
        ToolView { id, label: id.label() }
    }
}

#[derive(Serialize)]
pub struct QuickView {
    /// "Project folders that rebuild · 17.8 GB".
    pub title: String,
    pub folders: Vec<QuickFolder>,
    /// "WSL and Docker disks · they only shrink by hand · 36.4 GB".
    pub disks_title: Option<String>,
    pub disks: Vec<DiskView>,
}

/// A project folder that rebuilds (node_modules, target, .venv).
#[derive(Serialize)]
pub struct QuickFolder {
    /// The full path: what the window sends back to pick it.
    pub path: String,
    pub name: String,
    /// The project it belongs to, shortened.
    pub place: String,
    pub size: String,
    /// "rebuilds with npm install".
    pub reason: &'static str,
    /// "changed 1 year ago": the newest change inside.
    pub used: Option<String>,
    pub stale: bool,
    pub picked: bool,
    pub why_not: Option<String>,
}

/// A WSL or Docker disk, and how to shrink it by hand.
#[derive(Serialize)]
pub struct DiskView {
    pub name: String,
    pub path: String,
    pub size: String,
    /// "WSL disk", "Docker disk".
    pub kind: &'static str,
    pub steps: Vec<String>,
}

/// The button under a refusal.
#[derive(Serialize)]
pub struct FixView {
    /// "Uninstall", "Open Settings › Apps".
    pub label: &'static str,
    /// Opens the app's own uninstaller after a confirmation.
    pub uninstall: bool,
    /// Else the tool it opens.
    pub tool: Option<Tool>,
}

#[derive(Serialize)]
pub struct ItemView {
    /// The full path: what the window sends back to act on this item.
    pub path: String,
    pub name: String,
    /// The folder it is in, shortened; empty when obvious.
    pub place: String,
    pub size: String,
    /// The size in bytes, for the map.
    pub bytes: u64,
    /// Share of what is on screen.
    pub pct: String,
    pub dir: bool,
    pub verdict: Verdict,
    /// "junk", "unused", "system", "app", "kept" or empty: how the tag looks.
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
    /// "2.1 GB more than 23 days ago".
    pub grew: Option<String>,
    pub culprit: Option<CulpritView>,
    /// The culprit is worth showing even when the item is not open.
    pub telling: bool,
    pub removable: bool,
    pub why_not: Option<String>,
    pub remove_label: &'static str,
    pub for_good: bool,
    pub removing: bool,
    /// May go in the basket, and is in it.
    pub pickable: bool,
    pub picked: bool,
    /// The way out when it cannot be removed here.
    pub fix: Option<FixView>,
    /// On the list of what to always keep, or not; None when it cannot be.
    pub keep: Option<bool>,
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
        Tier::Safe => t!("tier.safe.about"),
        Tier::Review => t!("tier.review.about"),
        Tier::Keep => t!("tier.keep.about"),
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
    let dated = [u.text(now), u.kind.not_since(since)];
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
    let tag = if tag_text == installed_tag() {
        "app"
    } else if tag_text == t!("tag.kept") {
        "kept"
    } else {
        tag(label.verdict)
    };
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

/// "1 item", "3 items".
fn items(count: usize) -> String {
    tn!("basket.items", count)
}

/// The Windows tools a part's shrink line names, as buttons.
fn tools_for(shrink: Option<&str>) -> Vec<ToolView> {
    let shrink = shrink.unwrap_or_default();
    let mut tools = Vec::new();
    if shrink.contains(Tool::StorageSense.name()) {
        tools.push(Tool::StorageSense.into());
    }
    if shrink.contains(Tool::DiskCleanup.name()) {
        tools.push(Tool::DiskCleanup.into());
    }
    tools
}

fn part_view(part: SystemPart, whole: u64) -> PartView {
    let (size_text, known) = match part.size {
        Some(bytes) => (size(bytes), true),
        // Hard links make the component store look bigger than it is: it has a size, it is just not added up.
        None if part.kind == PartKind::ComponentStore => (t!("desk.not_added_up").to_string(), false),
        None => (t!("desk.size_needs_admin").to_string(), false),
    };
    PartView {
        name: part.name,
        size: size_text,
        known,
        pct: part.size.map(|b| pct(b, whole)).unwrap_or_default(),
        about: part.about,
        shrink: part.shrink,
        tools: tools_for(part.shrink),
    }
}

fn safe_label(ids: &[CategoryId]) -> &'static str {
    match ids {
        [CategoryId::Trash] => t!("desk.empty_bin"),
        [CategoryId::Caches] => t!("desk.clear_caches"),
        _ => t!("desk.clear_both"),
    }
}

fn drive_title(drive: &Drive) -> String {
    if drive.label.is_empty() { drive.name.clone() } else { format!("{} {}", drive.name, drive.label) }
}

fn drive_tag(drive: &Drive) -> String {
    let kind = match drive.kind {
        DriveKind::System => t!("tag.system"),
        DriveKind::Data => "",
        DriveKind::Removable => t!("drive.removable"),
    };
    if drive.read_only { format!("{kind} {}", t!("drive.read_only")).trim().to_string() } else { kind.to_string() }
}

impl Engine {
    /// Everything the window shows right now.
    pub fn view(&self) -> View {
        let current = self.drives.get(self.drive);
        let space = self.space_now();
        let scanning = !self.fresh() && current.is_some();
        let kept = self.refresh.as_ref().map(|r| capitalize(&r.kept.refreshing_words(saved::now_ms())));
        let whole = if space.total > 0 { space.total } else { self.scan.sizes.iter().sum() };
        let look_only = self.layout.as_ref().and_then(|l| l.look_only.clone()).map(|why| super::capitalize(&why) + ".");
        let safe_ids = if self.busy() { Vec::new() } else { self.safe_ids() };

        View {
            demo: self.demo,
            dry_run: self.dry_run,
            dry_run_forced: self.dry_run_forced,
            dry_run_text: (self.dry_run && !self.demo).then(|| {
                let off = if self.dry_run_forced { t!("desk.dry_stays_on") } else { t!("desk.dry_turn_off") };
                format!("{} {off}", t!("desk.dry_banner"))
            }),
            version: env!("CARGO_PKG_VERSION"),
            drives: self.drives.iter().enumerate().map(|(i, d)| self.drive_view(d, i == self.drive)).collect(),
            drive: current.map(|d| d.id.clone()),
            title: match current {
                Some(d) if space.total > 0 => t!("desk.drive_full", drive = d.name, pct = pct(space.used, space.total)),
                Some(d) => t!("desk.looking_at", drive = d.name),
                None => t!("desk.no_drives").into(),
            },
            subtitle: match current {
                Some(d) if space.total > 0 => {
                    let bin = self.scan.size(CategoryId::Trash);
                    // Space that only comes back once the bin is emptied, beside the free space it is not part of.
                    let bin = if bin >= 1_000_000 { format!(" · {}", t!("desk.in_bin", size = size(bin))) } else { String::new() };
                    let used = t!("desk.used_of", used = gb(space.used), total = capacity(space.total), free = gb(space.available));
                    format!("{used}{bin} · {}", d.detail())
                }
                Some(d) => d.detail(),
                None => String::new(),
            },
            growth: Growth::of(&self.scan).map(|g| g.words(now_ms())),
            scanning,
            progress: if scanning {
                let time = self.scan_started.elapsed();
                // While a kept scan is shown, the fresh one's progress follows what it says.
                let live = self.refresh.as_ref().map_or(&self.scan, |r| &r.live);
                match &kept {
                    Some(kept) => {
                        format!("{kept} · {}", progress_words(live.measured, space.used, time, live.estimate(time).as_ref()).line())
                    }
                    None => progress(live.measured, space.used, time, live.estimate(time)),
                }
            } else {
                String::new()
            },
            current: match &self.refresh {
                Some(r) => self.short(Path::new(&r.live.current)),
                None if scanning => self.short(Path::new(&self.scan.current)),
                None => String::new(),
            },
            kept,
            unreadable: (!scanning && !self.scan.blocked.is_empty()).then(|| {
                let count = self.scan.blocked.len();
                if self.elevated { tn!("desk.unreadable_admin", count) } else { capitalize(&tn!("ui.unreadable_admin", count)) }
            }),
            look_only: look_only.clone(),
            categories: CategoryId::ALL
                .into_iter()
                .map(|id| {
                    let info = id.info();
                    CategoryView {
                        id,
                        name: info.name(),
                        color: hex(info.color),
                        size: gb(self.scan.size(id)),
                        share: share(self.scan.size(id), whole),
                        safe: info.tier == Tier::Safe,
                        selected: id == self.selected && !self.largest,
                    }
                })
                .collect(),
            free_share: share(space.available, whole),
            free_text: t!("desk.free", size = gb(space.available)),
            safe: (!safe_ids.is_empty()).then(|| SafeView {
                total: gb(safe_ids.iter().map(|id| self.clearable(*id)).sum()),
                label: safe_label(&safe_ids),
                ids: safe_ids.clone(),
            }),
            safe_text: if look_only.is_some() || !safe_ids.is_empty() || self.busy() {
                None
            } else if scanning {
                Some(capitalize(t!("ui.looking_for_space")))
            } else {
                Some(capitalize(t!("ui.nothing_safe")))
            },
            busy: self.busy_text(),
            busy_path: match (&self.clearing, &self.batch) {
                (Some(c), _) => self.short(Path::new(&c.current)),
                (None, Some(b)) => self.short(&b.current),
                _ => String::new(),
            },
            can_act: !scanning && !self.busy(),
            can_pick: !self.busy() && self.refresh.is_none(),
            note: self.note.clone(),
            freed: (self.freed > 0).then(|| t!("ui.cleared_session", size = gb(self.freed))),
            can_elevate: !self.elevated && !self.demo,
            bin: self.bin_view(),
            basket: (!self.basket.is_empty()).then(|| BasketView {
                text: format!("{} · {}", items(self.basket.len()), gb(self.basket_total())),
                count: self.basket.len(),
            }),
            result: self.result.as_ref().map(|r| ResultView {
                id: r.id,
                title: r.title.clone(),
                line: r.line.clone(),
                items: r.items.clone(),
                bin: (r.in_bin && self.scan.size(CategoryId::Trash) > 0).then(|| self.bin_words()),
                can_empty: r.in_bin && self.can_empty_bin(),
                notice: r.notice.clone(),
            }),
            detail: self.detail(),
            settings: SettingsView {
                theme: self.settings.theme,
                // The language spoken now, which is Windows' own until one is chosen.
                language: i18n::current().id().to_string(),
                languages: languages().map(|(id, name)| Choice { id: id.to_string(), label: name }).collect(),
                tour: !self.settings.toured,
                kept: self
                    .layout
                    .iter()
                    .flat_map(|l| l.kept().paths())
                    .map(|p| KeptView { path: p.to_string_lossy().into_owned(), text: self.short(p) })
                    .collect(),
            },
        }
    }

    /// "13.3 GB is in the Recycle Bin · empty it to get the space back".
    fn bin_words(&self) -> String {
        t!("desk.bin_words", size = size(self.scan.size(CategoryId::Trash)))
    }

    fn can_empty_bin(&self) -> bool {
        !self.busy() && self.fresh() && self.can_clear(CategoryId::Trash)
    }

    /// Said once something went to the Recycle Bin and until it is emptied:
    /// moving there frees nothing yet.
    fn bin_view(&self) -> Option<BinView> {
        (self.binned && self.scan.size(CategoryId::Trash) > 0 && self.batch.is_none())
            .then(|| BinView { text: self.bin_words(), can_empty: self.can_empty_bin() })
    }

    /// The drive's space as the scan last saw it, else as the drive list read
    /// it. A scan kept from an earlier run saw it as it was then: the drive
    /// list's is newer.
    pub(super) fn space_now(&self) -> Space {
        let listed = self.drives.get(self.drive).and_then(|d| self.spaces.get(&d.id)).copied().filter(|s| s.total > 0);
        if self.scan.space.total > 0 && !(self.refresh.is_some() && listed.is_some()) {
            return self.scan.space;
        }
        listed.unwrap_or(self.scan.space)
    }

    fn drive_view(&self, drive: &Drive, current: bool) -> DriveView {
        let space = if current { self.space_now() } else { self.spaces.get(&drive.id).copied().unwrap_or_default() };
        DriveView {
            id: drive.id.clone(),
            title: drive_title(drive),
            tag: drive_tag(drive),
            usage: if space.total > 0 {
                t!("desk.drive_usage", used = whole_gb(space.used), total = capacity(space.total), free = capacity(space.available))
            } else {
                t!("desk.size_unknown").into()
            },
            share: share(space.used, space.total),
            current,
        }
    }

    fn busy_text(&self) -> Option<String> {
        let pretend = if self.dry_run && !self.demo { format!(" {}", t!("mode.dry_marker")) } else { String::new() };
        if let Some(path) = &self.removing {
            let name = self.display_name(path);
            let doing = if self.removing_for_good { t!("desk.deleting", name = name) } else { t!("desk.moving_to_bin", name = name) };
            return Some(format!("{doing}{pretend}"));
        }
        if let Some(batch) = &self.batch {
            let at = (batch.done + 1).min(batch.total);
            return Some(t!("desk.removing_n", at = at, total = batch.total, name = name(&batch.current)) + &pretend);
        }
        let clearing = self.clearing.as_ref()?;
        let doing = match clearing.left.first() {
            Some(CategoryId::Trash) => t!("desk.emptying_bin"),
            _ => t!("desk.clearing_caches"),
        };
        Some(format!("{doing}{pretend}"))
    }

    fn crumb_name(&self, level: usize, path: &Path) -> String {
        if let Some(named) = self.layout.as_ref().and_then(|l| l.root_name(path)) {
            return named.to_string();
        }
        if level == 0 && self.selected == CategoryId::Trash && !self.demo { recycle::display_name(path) } else { name(path) }
    }

    fn detail(&self) -> Detail {
        let id = self.selected;
        let info = if self.largest { CategoryId::System.info() } else { id.info() };
        let scope = self.scope_size();
        let system = self.system_view();
        // System data is shown by what it is made of, not file by file.
        let all = if system.is_some() { Vec::new() } else { self.all_entries() };
        let entries: Vec<Item> = all.iter().take(MAX_ROWS).cloned().collect();
        let (junk, unused) = self.reclaimable();
        let total = self.space_now().total;
        let count = all.len();
        let narrows = self.find.narrows();
        Detail {
            category: id,
            largest: self.largest,
            name: if self.largest { t!("largest.name") } else { info.name() },
            color: hex(info.color),
            tier: if self.largest { "" } else { info.tier.label() },
            tier_kind: info.tier,
            tier_about: tier_about(info.tier),
            crumbs: self.stack.iter().enumerate().map(|(i, l)| self.crumb_name(i, &l.path)).collect(),
            about: self
                .stack
                .last()
                .map(|l| self.short(&l.path))
                .unwrap_or_else(|| if self.largest { t!("largest.about") } else { info.blurb() }.to_string()),
            size: gb(scope),
            share: if total > 0 { t!("ui.share", pct = pct(scope, total)) } else { capitalize(t!("ui.share_unknown")) },
            junk: (junk >= 1_000_000).then(|| size(junk)),
            unused: (unused >= 1_000_000).then(|| size(unused)),
            junk_only: self.junk_only,
            listing: self.listing,
            clear: (self.stack.is_empty() && !self.largest && self.fresh() && self.can_clear(id) && !self.busy())
                .then_some(safe_label(&[id])),
            count: match &system {
                Some(parts) => t!("desk.parts", n = parts.len()),
                None => {
                    // "3 of 42 items": what the search left of the list.
                    let whole = if narrows { self.found(false).len() } else { count };
                    let items = match (narrows, self.junk_only) {
                        (true, true) => tn!("desk.shown_of_junk", whole, shown = count),
                        (true, false) => tn!("ui.shown_of", whole, shown = count),
                        (false, true) => tn!("ui.items_junk", whole),
                        (false, false) => tn!("ui.items", whole),
                    };
                    if self.listing { format!("{items} · {}", t!("scan.measuring")) } else { items }
                }
            },
            // Past the limit come the smallest, unless the list is in another order.
            more: (count > MAX_ROWS).then(|| {
                let more = count - MAX_ROWS;
                if self.find.sort == Sort::Size { tn!("desk.and_smaller", more) } else { tn!("desk.and_more", more) }
            }),
            not_shown: (count > MAX_ROWS).then(|| {
                let more = count - MAX_ROWS;
                if self.find.sort == Sort::Size { tn!("desk.not_shown_smaller", more) } else { tn!("desk.not_shown_more", more) }
            }),
            empty: (entries.is_empty() && system.is_none()).then(|| self.empty_text()),
            focus: self.focus_path(&entries).map(|p| p.to_string_lossy().into_owned()),
            items: entries.iter().map(|item| self.item_view(item, scope)).collect(),
            filters: system.is_none(),
            find: FindView {
                query: self.find.query.clone(),
                sort: self.find.sort,
                sorts: Sort::ALL.into_iter().map(|s| Choice { id: id_of(&s), label: s.label() }).collect(),
                kinds: Kind::ALL.into_iter().map(|k| KindView { id: k, label: k.label(), on: self.find.kinds.contains(&k) }).collect(),
                narrows,
            },
            system,
            // Quick wins are not found by a search: they would be left out of it.
            quick: if narrows { None } else { self.quick_view() },
        }
    }

    /// The parts of System data, once the scan is done and the drive was read.
    fn system_view(&self) -> Option<Vec<PartView>> {
        if self.largest || self.selected != CategoryId::System || !self.stack.is_empty() || self.scan.phase != Phase::Done {
            return None;
        }
        let facts = &self.extras()?.facts;
        let drive = self.drives.get(self.drive)?;
        let whole = self.scan.size(CategoryId::System);
        Some(breakdown(&self.scan, &drive.root, facts).into_iter().map(|p| part_view(p, whole)).collect())
    }

    /// Developer quick wins: project folders that rebuild, and WSL and Docker disks.
    fn quick_view(&self) -> Option<QuickView> {
        if self.largest || self.selected != CategoryId::Developer || !self.stack.is_empty() || self.scan.phase != Phase::Done {
            return None;
        }
        let extras = self.extras()?;
        if extras.wins.is_empty() && extras.disks.is_empty() {
            return None;
        }
        let now = now_ms();
        let folders: Vec<QuickFolder> = extras
            .wins
            .iter()
            .map(|w| {
                let item = Item { path: w.path.clone(), size: w.size, dir: true };
                let used = w.newest.map(|at| Usage { at, kind: UsageKind::Changed });
                QuickFolder {
                    path: w.path.to_string_lossy().into_owned(),
                    name: name(&w.path),
                    place: w.path.parent().map(|p| self.short(p)).unwrap_or_default(),
                    size: size(w.size),
                    reason: w.kind.reason(),
                    used: used.map(|u| u.text(now)),
                    stale: used.is_some_and(|u| now - u.at > 180 * 86_400_000),
                    picked: self.in_basket(&w.path),
                    why_not: self.blocked_in(&item, CategoryId::Documents),
                }
            })
            .collect();
        let total: u64 = extras.wins.iter().map(|w| w.size).sum();
        let disk_bytes: u64 = extras.disks.iter().map(|d| d.size).sum();
        let disks_title = (!extras.disks.is_empty()).then(|| t!("desk.disks_title", size = gb(disk_bytes)));
        let disks = extras
            .disks
            .iter()
            .map(|d| DiskView {
                name: d.name.clone(),
                path: self.short(&d.path),
                size: size(d.size),
                kind: match d.kind {
                    DiskKind::Wsl => t!("desk.wsl_disk"),
                    DiskKind::Docker => t!("desk.docker_disk"),
                },
                steps: d.steps.clone(),
            })
            .collect();
        let title = if folders.is_empty() { String::new() } else { t!("desk.quick_title", size = gb(total)) };
        Some(QuickView { title, folders, disks_title, disks })
    }

    fn item_view(&self, item: &Item, scope: u64) -> ItemView {
        let now = now_ms();
        let used = self.usage.get(&item.path);
        let shown = self.shown_in(&item.path);
        let label = self.label_dated(item, shown, used);
        let bare = self.label_dated(item, shown, None);
        let why_not = self.blocked(item);
        let verdict = label.verdict;
        let words = words(label, bare, used, why_not.as_deref(), now);
        let for_good = self.deletes_for_good(&item.path, shown);
        let fix = why_not.as_deref().and_then(|why| self.fix_for(item, why)).map(|fix| match fix {
            Fix::Uninstall(_) => FixView { label: t!("button.uninstall"), uninstall: true, tool: None },
            Fix::Open(tool) => FixView { label: tool.label(), uninstall: false, tool: Some(tool) },
        });
        let culprit = self.culprit_view(item);
        let place = if self.stack.is_empty() && shown != CategoryId::Trash {
            item.path.parent().map(|p| self.short(p)).unwrap_or_default()
        } else {
            String::new()
        };
        ItemView {
            path: item.path.to_string_lossy().into_owned(),
            name: self.display_name(&item.path),
            place,
            size: size(item.size),
            bytes: item.size,
            pct: pct(item.size, scope),
            dir: item.dir,
            verdict,
            tag: words.tag,
            tag_text: words.tag_text,
            reason: words.reason,
            used: words.used,
            stale: words.stale,
            grew: if self.stack.is_empty() { growth::item_words(&self.scan, item, now) } else { None },
            telling: self.telling(item),
            culprit,
            keep: self.keep_state(item, why_not.is_none()),
            removable: why_not.is_none(),
            pickable: why_not.is_none(),
            picked: self.in_basket(&item.path),
            why_not,
            remove_label: if for_good { t!("button.delete_for_good") } else { t!("button.to_bin") },
            for_good,
            removing: self.removing.as_ref() == Some(&item.path),
            fix,
        }
    }

    fn culprit_view(&self, item: &Item) -> Option<CulpritView> {
        match self.culprits.get(&item.path)? {
            CulpritState::Pending => Some(CulpritView { pending: true, ..CulpritView::default() }),
            CulpritState::Done(c) => {
                if let Some(last) = c.chain.last() {
                    let verdict = self.label_dated(last, self.selected, None).verdict;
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
            t!("ui.measuring_inside")
        } else if self.layout.is_none() {
            t!("ui.looking_at_drive")
        } else if self.find.narrows() {
            t!("desk.nothing_matches")
        } else if self.junk_only {
            t!("desk.nothing_junk")
        } else if self.stack.is_empty() && (self.scan.phase == Phase::Scanning || (self.largest && self.refresh.is_some())) {
            // Results kept by an older version know no largest files.
            t!("ui.still_measuring")
        } else if self.largest {
            t!("desk.nothing_large")
        } else if self.selected == CategoryId::System {
            t!("desk.system_empty")
        } else if !self.stack.is_empty() {
            t!("desk.empty_folder")
        } else if self.scan.size(self.selected) < 1_000_000 {
            t!("desk.nothing_here")
        } else {
            t!("desk.nothing_large")
        };
        capitalize(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacehound_core::apps::{InstalledApp, InstalledApps, installed_reason, installed_refusal};
    use spacehound_core::classify::{UsageKind, classify, classify_with};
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
        let w = card_words(folder, old, &apps, Some(installed_refusal()));
        assert_eq!((w.tag, w.tag_text), ("app", "installed app"));
        assert_eq!(w.reason, "", "the Can't remove line says it");
        assert_eq!(w.used.as_deref(), Some("changed 2 years ago"));
        // Without the refusal under it, the reason says it, after the tag.
        let w = card_words(folder, old, &apps, None);
        assert_eq!(format!("{} · {}", w.tag_text, w.reason), installed_reason());
        // Its cache inside is labelled as usual.
        let w = card_words(&format!(r"{folder}\User Data\Cache"), old, &apps, None);
        assert_ne!(w.tag_text, "installed app");
    }

    #[test]
    fn system_parts_say_why_a_size_is_missing_and_which_tool_shrinks_them() {
        let part = |kind, size, shrink| SystemPart { kind, name: "x", size, about: "x.", shrink, path: None };
        let view = part_view(part(PartKind::WindowsOld, Some(20 * GB), Some("Storage Sense or Disk Cleanup › x removes it.")), 100 * GB);
        assert_eq!((view.size.as_str(), view.pct.as_str(), view.known), ("20.0 GB", "20%", true));
        assert_eq!(view.tools.iter().map(|t| t.id).collect::<Vec<_>>(), [Tool::StorageSense, Tool::DiskCleanup]);
        let view = part_view(part(PartKind::RestorePoints, None, Some("See them in System Protection settings.")), 100 * GB);
        assert_eq!((view.size.as_str(), view.pct.as_str(), view.known), ("size needs administrator", "", false));
        assert!(view.tools.is_empty());
        assert_eq!(part_view(part(PartKind::ComponentStore, None, None), GB).size, "not added up");
    }

    #[test]
    fn a_reason_is_not_repeated_by_the_refusal() {
        let reason = "installed program · uninstall it in settings › apps".to_string();
        assert_eq!(unless_said(reason.clone(), Some("Installed program · uninstall it in settings › apps.")), "");
        assert_eq!(unless_said(reason.clone(), Some("Windows manages this.")), reason);
        assert_eq!(unless_said(reason.clone(), None), reason);
    }
}
