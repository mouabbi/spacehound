//! What the window may do and is told, on the demo PC and temporary folders.

use super::*;
use crate::settings::Theme;
use spacehound_core::drives::DriveKind;
use spacehound_core::layout::{LayoutParts, Root};
use std::fs;

/// Ticks until `done` holds, or fails after a few seconds.
fn wait(engine: &mut Engine, done: impl Fn(&Engine) -> bool) {
    let start = Instant::now();
    while !done(engine) {
        assert!(start.elapsed() < Duration::from_secs(20), "timed out");
        engine.tick();
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn demo() -> Engine {
    let mut engine = Engine::new(Options { demo: true, dry_run: false, elevated: false });
    wait(&mut engine, |e| e.scan.phase == Phase::Done);
    engine
}

fn first_path(engine: &Engine) -> String {
    engine.entries()[0].path.to_string_lossy().into_owned()
}

#[test]
fn reads_category_ids() {
    assert_eq!(parse_category("caches"), Ok(CategoryId::Caches));
    assert_eq!(parse_category("trash"), Ok(CategoryId::Trash));
    assert!(parse_category("Caches").is_err());
    assert!(parse_category("../etc").is_err());
}

#[test]
fn refuses_paths_it_did_not_list() {
    let mut engine = demo();
    engine.select(CategoryId::Documents);
    assert!(engine.ask_remove("C:\\Windows").is_err());
    assert!(engine.open("C:\\Windows").is_err());
    assert!(engine.reveal("C:\\Windows").is_err());
    assert!(engine.go_to_culprit("C:\\Windows").is_err());
    assert!(engine.set_focus("C:\\Windows").is_err());
    assert!(engine.open_drive("Z:").is_err());
    assert!(engine.crumb(Some(3)).is_err());
    // Listed in another category is not enough.
    engine.select(CategoryId::Caches);
    let cache = first_path(&engine);
    engine.select(CategoryId::Documents);
    assert!(engine.ask_remove(&cache).is_err());
}

#[test]
fn removes_only_with_the_matching_token() {
    let mut engine = demo();
    engine.select(CategoryId::Documents);
    let path = first_path(&engine);
    let ask = engine.ask_remove(&path).unwrap();
    assert!(!ask.for_good);
    assert!(ask.notice.as_deref().is_some_and(|n| n.contains("demo")), "{:?}", ask.notice);
    assert!(engine.confirm(ask.token + 1).is_err(), "a wrong token is refused");
    assert!(engine.confirm(ask.token).is_err(), "a refused answer uses the confirmation up");
    assert!(engine.removing.is_none());

    let ask = engine.ask_remove(&path).unwrap();
    engine.confirm(ask.token).unwrap();
    assert!(engine.confirm(ask.token).is_err(), "a token works once");
    wait(&mut engine, |e| e.removing.is_none());
    assert!(engine.entry(&path).is_err());
    assert!(engine.note.as_ref().unwrap().text.starts_with("Demo"));
    // In the Recycle Bin, the space is not back yet: the window says so.
    let bin = engine.view().bin.unwrap();
    assert!(bin.text.ends_with(" is in the Recycle Bin · empty it to get the space back") && bin.can_empty, "{}", bin.text);
}

#[test]
fn keeps_system_data_and_clears_only_caches_and_the_bin() {
    let mut engine = demo();
    engine.select(CategoryId::System);
    let path = first_path(&engine);
    assert!(engine.ask_remove(&path).is_err());
    assert!(engine.ask_clear(&[CategoryId::Apps]).is_err());
    assert!(engine.ask_clear(&[CategoryId::Caches, CategoryId::System]).is_err());
    assert!(engine.ask_clear(&[]).is_err());

    let ask = engine.ask_clear(&[CategoryId::Caches, CategoryId::Trash]).unwrap();
    assert!(ask.for_good);
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.clearing.is_none());
    assert!(engine.scan.size(CategoryId::Caches) < WORTH_CLEARING);
    assert!(engine.scan.size(CategoryId::Trash) < WORTH_CLEARING);
    assert!(engine.view().safe.is_none());
}

#[test]
fn dry_run_from_the_start_stays_on() {
    let mut engine = Engine::new(Options { demo: true, dry_run: true, elevated: false });
    assert!(engine.set_dry_run(false).is_err());
    assert!(engine.dry_run && engine.view().dry_run_forced);
    engine.set_dry_run(true).unwrap();

    let mut engine = demo();
    engine.set_dry_run(true).unwrap();
    engine.set_dry_run(false).unwrap();
    assert!(!engine.dry_run && !engine.view().dry_run_forced);
}

#[test]
fn confirmations_list_what_goes_apart_from_the_sentence() {
    let mut engine = demo();
    engine.select(CategoryId::Documents);
    let item = engine.entries()[0].clone();
    let ask = engine.ask_remove(&item.path.to_string_lossy()).unwrap();
    assert_eq!(ask.targets.len(), 1);
    assert!(ask.targets[0].path);
    assert_eq!(ask.targets[0].text, engine.short(&item.path));
    assert_eq!(ask.targets[0].size, size(item.size));
    assert!(!ask.body.contains(&ask.targets[0].text), "the path is not repeated in the sentence");
    assert_eq!(ask.button, "Move to Recycle Bin (demo)");

    let ask = engine.ask_clear(&[CategoryId::Caches, CategoryId::Trash]).unwrap();
    let texts: Vec<&str> = ask.targets.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(texts, ["All caches", "Everything in the Recycle Bin"]);
    assert!(ask.targets.iter().all(|t| !t.path && t.size.ends_with("GB")));
    assert_eq!(ask.button, "Delete for good (demo)");
    assert!(!ask.button.contains("Pretend"));
}

#[test]
fn says_how_much_of_the_disk_and_what_the_tier_means() {
    let mut engine = demo();
    engine.select(CategoryId::Documents);
    let detail = engine.view().detail;
    assert!(detail.share.starts_with("about ") && detail.share.ends_with("% of the disk"), "{}", detail.share);
    assert!(detail.tier_about.contains("look before you remove"), "{}", detail.tier_about);
}

#[test]
fn an_open_item_says_its_date_once() {
    let mut engine = demo();
    engine.select(CategoryId::Documents);
    engine.tick();
    let items = engine.view().detail.items;
    assert!(items.iter().any(|i| i.used.is_some()), "the demo dates its items");
    for item in items {
        assert!(!item.reason.contains(" ago") && !item.reason.contains(" in "), "{} · {:?}", item.reason, item.used);
    }
}

#[test]
fn a_dry_run_says_so_across_the_top() {
    let mut engine = demo();
    engine.set_dry_run(true).unwrap();
    assert!(engine.view().dry_run_text.is_none(), "the demo has its own note");
    engine.demo = false;
    let text = engine.view().dry_run_text.unwrap();
    assert!(text.starts_with("Dry run · nothing is deleted or moved.") && text.contains("sidebar"), "{text}");
    engine.dry_run_forced = true;
    assert!(engine.view().dry_run_text.unwrap().contains("restarted without --dry-run"));
    engine.dry_run_forced = false;
    engine.set_dry_run(false).unwrap();
    assert!(engine.view().dry_run_text.is_none());
}

#[test]
fn scan_progress_counts_from_when_the_scan_started() {
    let mut engine = Engine::new(Options { demo: true, dry_run: false, elevated: false });
    wait(&mut engine, |e| e.scan.past.is_some());
    let view = engine.view();
    assert!(view.scanning);
    assert!(view.progress.starts_with("Measuring · ") && view.progress.contains(" of about 431 GB · "), "{}", view.progress);
    // The demo's last scan took a known time, so it says how long is left.
    assert!(view.progress.ends_with(" left") || view.progress.ends_with("almost done"), "{}", view.progress);
    assert!(!view.progress.contains('%'), "{}", view.progress);
    let first = engine.scan_started;
    std::thread::sleep(Duration::from_millis(5));
    engine.rescan().unwrap();
    assert!(engine.scan_started > first, "a rescan starts the clock again");
    // Once measured, there is no clock.
    wait(&mut engine, |e| e.scan.phase == Phase::Done);
    assert!(engine.view().progress.is_empty());
}

#[test]
fn a_folder_s_own_date_is_asked_again_once_it_is_measured() {
    use spacehound_core::classify::UsageKind;
    let mut engine = Engine::idle(Options { demo: true, dry_run: false, elevated: false });
    let own = PathBuf::from(r"C:\Users\you\AppData\Local\CapCut");
    let measured = PathBuf::from(r"C:\Users\you\AppData\Local\Discord");
    for (path, kind) in [(&own, UsageKind::FolderOnly), (&measured, UsageKind::Changed)] {
        engine.usage.insert(path.clone(), Usage { at: 1, kind });
        engine.usage_asked.insert(path.clone());
    }
    engine.forget_folder_dates();
    assert!(!engine.usage.contains_key(&own) && !engine.usage_asked.contains(&own));
    assert!(engine.usage.contains_key(&measured) && engine.usage_asked.contains(&measured));
}

/// Puts items with these names first in Documents and returns the paths as the window gets them.
#[cfg(windows)]
fn add_odd_names(engine: &mut Engine, names: &[&[u16]]) -> Vec<String> {
    use std::os::windows::ffi::OsStringExt;
    let docs = &mut engine.scan.items[CategoryId::Documents.index()];
    let mut sent = Vec::new();
    for name in names {
        let path = PathBuf::from("C:\\Users\\demo\\Documents").join(std::ffi::OsString::from_wide(name));
        sent.push(path.to_string_lossy().into_owned());
        docs.insert(0, Item { path, size: 900_000_000, dir: true });
    }
    engine.select(CategoryId::Documents);
    sent
}

/// A name with half a UTF-16 pair cannot be sent as text unchanged.
#[cfg(windows)]
#[test]
fn acts_on_names_text_cannot_hold() {
    let mut engine = demo();
    let sent = add_odd_names(&mut engine, &[&[0x61, 0xD800]]);
    assert!(sent[0].ends_with('\u{FFFD}'));
    let ask = engine.ask_remove(&sent[0]).unwrap();
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.removing.is_none());
    assert!(engine.entry(&sent[0]).is_err());

    // Two such names read the same: neither is picked.
    let mut engine = demo();
    let sent = add_odd_names(&mut engine, &[&[0x62, 0xD800], &[0x62, 0xD801]]);
    assert_eq!(sent[0], sent[1]);
    assert_eq!(engine.entry(&sent[0]).unwrap_err(), UNCLEAR);
    assert!(engine.ask_remove(&sent[0]).is_err());
}

#[test]
fn a_kept_scan_shows_at_once_and_nothing_goes_until_the_fresh_one_is_whole() {
    let base = temp_base("kept");
    let cache = base.join("cache");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("fresh.bin"), vec![0u8; 4096]).unwrap();
    let drive = Drive::new('C', "Windows", "NTFS", DriveKind::Data);
    let layout = Layout::new(LayoutParts {
        drive: drive.clone(),
        home: base.join("home"),
        roots: vec![Root::new(cache.clone(), CategoryId::Caches)],
        look_only: None,
        skip: vec![],
        protected: vec![],
        managed: vec![],
    });
    // What an earlier run kept: a file gone since, and where the space was in a folder.
    let gone = cache.join("gone.bin");
    let mut then = ScanSnapshot { phase: Phase::Done, ..ScanSnapshot::default() };
    then.sizes[CategoryId::Caches.index()] = 900_000_000;
    then.items[CategoryId::Caches.index()] = vec![Item { path: gone.clone(), size: 900_000_000, dir: false }];
    let mut kept = SavedScan::new(&then, 'C', saved::now_ms() - 2 * 3_600_000);
    let culprit = Culprit { chain: vec![Item { path: cache.join("old"), size: 800_000_000, dir: true }], top: vec![] };
    kept.culprits.push((cache.clone(), culprit));

    let mut engine = Engine::idle(Options { demo: false, dry_run: false, elevated: false });
    engine.drives = vec![drive];
    engine.layout = Some(layout.clone());
    engine.selected = CategoryId::Caches;
    engine.show_kept(kept);
    // At once, before the fresh scan says anything.
    let view = engine.view();
    assert_eq!(view.kept.as_deref(), Some("Results from 2 hours ago · refreshing"));
    assert!(view.progress.starts_with("Results from 2 hours ago · refreshing · measuring · "), "{}", view.progress);
    assert!(view.scanning && !view.can_act && !view.can_pick && view.safe.is_none() && view.detail.clear.is_none());
    assert_eq!(view.detail.items[0].name, "gone.bin");
    assert!(matches!(engine.culprits.get(&cache), Some(CulpritState::Done(_))), "the culprits found after it too");
    // It may be out of date: nothing is removed, cleared or picked from it.
    let path = gone.to_string_lossy().into_owned();
    assert_eq!(engine.ask_remove(&path).unwrap_err(), "Wait for the scan to finish.");
    assert_eq!(engine.pick(&path, true).unwrap_err(), "Wait for the scan to finish.");
    assert!(engine.ask_clear(&[CategoryId::Caches]).is_err());

    // The fresh scan takes its place once it is whole.
    engine.scan_handle = Some(scan::start_scan(&layout));
    wait(&mut engine, |e| e.scan_handle.is_none());
    let view = engine.view();
    assert!(view.kept.is_none() && !view.scanning && view.can_act && view.can_pick);
    let names: Vec<String> = engine.entries().iter().map(|i| name(&i.path)).collect();
    assert_eq!(names, ["fresh.bin"]);
    assert!(!engine.culprits.contains_key(&cache), "found after the old scan, so it goes with it");
    fs::remove_dir_all(&base).unwrap();
}

/// Sets a folder's own modified time.
#[cfg(windows)]
fn date_folder(path: &Path, at: std::time::SystemTime) {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS to open a folder.
    let dir = fs::OpenOptions::new().access_mode(0x100).custom_flags(0x0200_0000).open(path).unwrap();
    dir.set_modified(at).unwrap();
}

#[cfg(windows)]
#[test]
fn dates_read_while_a_kept_scan_shows_are_read_again_once_the_drive_is_measured() {
    use spacehound_core::classify::UsageKind;
    let base = temp_base("kept-dates");
    let docs = base.join("docs");
    // More folders than culprits are looked for, which would date the first few.
    let old = std::time::SystemTime::now() - Duration::from_secs(800 * 86_400);
    let folders: Vec<PathBuf> = (0..12)
        .map(|i| {
            let folder = docs.join(format!("project{i:02}"));
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("new.bin"), vec![0u8; 100]).unwrap();
            // Made in 2024, holding a file written today.
            date_folder(&folder, old);
            folder
        })
        .collect();
    let drive = Drive::new('C', "Windows", "NTFS", DriveKind::Data);
    let layout = Layout::new(LayoutParts {
        drive: drive.clone(),
        home: base.join("home"),
        roots: vec![Root::new(docs.clone(), CategoryId::Documents)],
        look_only: None,
        skip: vec![],
        protected: vec![],
        managed: vec![],
    });
    let mut then = ScanSnapshot { phase: Phase::Done, ..ScanSnapshot::default() };
    then.sizes[CategoryId::Documents.index()] = 1200;
    then.items[CategoryId::Documents.index()] = folders.iter().map(|p| Item { path: p.clone(), size: 100, dir: true }).collect();
    let kept = SavedScan::new(&then, 'C', saved::now_ms() - 2 * 3_600_000);

    let mut engine = Engine::idle(Options { demo: false, dry_run: false, elevated: false });
    engine.drives = vec![drive];
    engine.layout = Some(layout.clone());
    engine.selected = CategoryId::Documents;
    engine.show_kept(kept);
    // Only the folders' own dates are known while the kept scan shows.
    wait(&mut engine, |e| folders.iter().all(|p| e.usage.contains_key(p)));
    let last = folders.last().unwrap();
    assert_eq!(engine.usage[last].kind, UsageKind::FolderOnly);

    engine.scan_handle = Some(scan::start_scan(&layout));
    wait(&mut engine, |e| e.scan_handle.is_none() && folders.iter().all(|p| e.usage.contains_key(p)));
    let today = saved::now_ms() - 86_400_000;
    for folder in &folders {
        let used = engine.usage[folder];
        assert!(used.kind == UsageKind::Changed && used.at > today, "{}: {used:?}", folder.display());
    }
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn dates_asked_before_they_were_forgotten_are_dropped_and_asked_again() {
    use spacehound_core::classify::UsageKind;
    let mut engine = Engine::idle(Options { demo: true, dry_run: false, elevated: false });
    let on_the_way = PathBuf::from(r"C:\Users\you\AppData\Local\CapCut");
    engine.usage_asked.insert(on_the_way.clone());
    let round = engine.usage_round;
    engine.forget_folder_dates();
    assert!(!engine.usage_asked.contains(&on_the_way), "asked again, as its answer will be dropped");
    // Read before the folder was measured: only its own date.
    let stale = Usage { at: 1, kind: UsageKind::FolderOnly };
    engine.finish(Job::Usage { round, found: vec![(on_the_way.clone(), stale)] });
    assert!(!engine.usage.contains_key(&on_the_way));
    let fresh = Usage { at: 2, kind: UsageKind::Changed };
    engine.finish(Job::Usage { round: engine.usage_round, found: vec![(on_the_way.clone(), fresh)] });
    assert_eq!(engine.usage.get(&on_the_way), Some(&fresh));
}

#[test]
fn a_rescan_reads_every_date_again() {
    let mut engine = demo();
    let known = PathBuf::from(r"C:\Users\you\Documents\thesis");
    engine.usage.insert(known.clone(), Usage { at: 1, kind: spacehound_core::classify::UsageKind::Changed });
    engine.usage_asked.insert(known.clone());
    engine.rescan().unwrap();
    assert!(!engine.usage.contains_key(&known) && !engine.usage_asked.contains(&known));
}

#[test]
fn the_list_is_searched_and_ordered_on_this_side() {
    let mut engine = demo();
    engine.select(CategoryId::Documents);
    let all = engine.entries();
    engine.set_find("a", "size", &[]).unwrap();
    let found = engine.entries();
    assert!(!found.is_empty() && found.len() < all.len());
    assert!(found.iter().all(|i| engine.display_name(&i.path).to_lowercase().contains('a')));
    let detail = engine.view().detail;
    assert_eq!(detail.count, format!("{} of {} items", found.len(), all.len()));
    assert!(detail.find.narrows);
    // What the search left out is not on screen, so it cannot be acted on.
    let left_out = all.iter().find(|i| !found.contains(i)).unwrap();
    assert_eq!(engine.ask_remove(&left_out.path.to_string_lossy()).unwrap_err(), i18n::text(NOT_LISTED));
    engine.set_find("no such name", "size", &[]).unwrap();
    assert_eq!(engine.view().detail.empty.as_deref(), Some("Nothing here matches."));

    engine.set_find("", "name", &[]).unwrap();
    let names: Vec<String> = engine.entries().iter().map(|i| engine.display_name(&i.path).to_lowercase()).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
    engine.set_find("", "size", &["folders".into()]).unwrap();
    assert!(!engine.entries().is_empty() && engine.entries().iter().all(|i| i.dir));
    assert!(engine.set_find("", "biggest", &[]).is_err());

    // Developer quick wins are not searched, so they stand aside while a search is on.
    engine.select(CategoryId::Developer);
    engine.tick();
    assert!(engine.view().detail.quick.is_some());
    engine.set_find("node", "name", &[]).unwrap();
    assert!(engine.view().detail.quick.is_none());
    // A new list starts whole, in the same order.
    engine.select(CategoryId::Apps);
    assert_eq!(engine.find, Find { sort: find::Sort::Name, ..Find::default() });
}

#[test]
fn settings_are_kept_and_the_tour_is_due_until_it_is_closed() {
    let base = temp_base("settings");
    let file = base.join("spacehound").join("settings.json");
    let fresh = || Engine::idle(Options { demo: true, dry_run: false, elevated: false }).with_settings(Some(file.clone()));
    let mut engine = fresh();
    let settings = engine.view().settings;
    assert!(settings.tour);
    assert_eq!((settings.theme, settings.language.as_str()), (Theme::System, "en"));
    let languages: Vec<_> = settings.languages.iter().map(|l| (l.id.as_str(), l.label)).collect();
    assert_eq!(languages, [("en", "English"), ("fr", "Français")]);
    assert_eq!(engine.language(), spacehound_core::i18n::Lang::system(), "Windows' own until one is chosen");
    engine.set_theme(Theme::Light).unwrap();
    engine.tour_seen().unwrap();
    assert!(engine.set_language("xx").is_err());
    engine.set_language("fr").unwrap();
    // The next start.
    let settings = fresh().view().settings;
    assert!(!settings.tour);
    assert_eq!(settings.theme, Theme::Light);
    assert_eq!(fresh().theme(), Theme::Light);
    assert_eq!(fresh().language(), spacehound_core::i18n::Lang::Fr);
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn the_window_speaks_french() {
    use spacehound_core::i18n::{Lang, scoped};
    let mut engine = demo();
    engine.select(CategoryId::Caches);
    let path = first_path(&engine);
    scoped(Lang::Fr, || {
        let view = engine.view();
        assert!(view.title.contains("est plein à") && view.title.contains(" %"), "{}", view.title);
        assert!(view.subtitle.contains(" Go") && view.subtitle.contains("libres"), "{}", view.subtitle);
        assert!(!view.subtitle.contains(" GB"), "{}", view.subtitle);
        assert_eq!(view.settings.language, "fr");
        let names: Vec<_> = view.categories.iter().map(|c| c.name).collect();
        assert!(names.contains(&"Système") && names.contains(&"Corbeille"), "{names:?}");
        assert_eq!(view.detail.tier, "Sans risque");
        let item = &view.detail.items[0];
        assert!(item.size.ends_with("o"), "{}", item.size);
        let ask = engine.ask_remove(&path).unwrap();
        assert!(ask.title.starts_with("Supprimer ") && ask.title.ends_with(" définitivement ?"), "{}", ask.title);
        assert_eq!(ask.button, "Supprimer définitivement (démo)");
        assert_eq!(engine.ask_remove(r"C:\Windows").unwrap_err(), "Cet élément n'est plus dans la liste à l'écran.");
    });
    // The rest of the process still speaks English.
    assert_eq!(engine.view().detail.tier, "Safe to clear");
}

/// An engine looking at one cache folder inside the temp folder.
fn on_temp_cache(base: &Path) -> Engine {
    on_temp(base, vec![Root::new(base.join("cache"), CategoryId::Caches)], CategoryId::Caches)
}

/// An engine measuring these folders inside the temp folder, showing a category.
fn on_temp(base: &Path, roots: Vec<Root>, shown: CategoryId) -> Engine {
    let drive = Drive::new('C', "Windows", "NTFS", DriveKind::Data);
    let layout = Layout::new(LayoutParts {
        drive: drive.clone(),
        home: base.join("home"),
        roots,
        look_only: None,
        skip: vec![],
        protected: vec![],
        managed: vec![],
    });
    let mut engine = Engine::idle(Options { demo: false, dry_run: false, elevated: false });
    engine.drives = vec![drive];
    engine.scan_handle = Some(scan::start_scan(&layout));
    engine.layout = Some(layout);
    wait(&mut engine, |e| e.scan.phase == Phase::Done);
    engine.select(shown);
    engine
}

fn temp_base(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("spacehound-desktop-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    base
}

fn path_of(engine: &Engine, name: &str) -> String {
    let item = engine.entries().into_iter().find(|i| spacehound_core::paths::name(&i.path) == name);
    item.unwrap_or_else(|| panic!("no {name}")).path.to_string_lossy().into_owned()
}

fn card<'a>(view: &'a View, name: &str) -> &'a view::ItemView {
    view.detail.items.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("no card {name}"))
}

#[test]
fn the_basket_adds_up_and_removes_everything_after_one_confirmation() {
    let mut engine = demo();
    engine.select(CategoryId::Documents);
    let docs: Vec<Item> = engine.entries().into_iter().take(2).collect();
    for item in &docs {
        engine.pick(&item.path.to_string_lossy(), true).unwrap();
    }
    engine.select(CategoryId::Caches);
    let cache = engine.entries()[0].clone();
    engine.pick(&cache.path.to_string_lossy(), true).unwrap();
    // Picking twice keeps one.
    engine.pick(&cache.path.to_string_lossy(), true).unwrap();
    let total = docs[0].size + docs[1].size + cache.size;
    let view = engine.view();
    assert_eq!(view.basket.as_ref().unwrap().text, format!("3 items · {}", gb(total)));
    assert!(view.detail.items[0].picked && view.detail.items[0].pickable);

    let ask = engine.ask_basket().unwrap();
    assert_eq!(ask.title, format!("Remove 3 items · {}?", gb(total)));
    assert_eq!(ask.button, "Remove 3 items (demo)");
    assert!(ask.for_good, "the cache is deleted for good");
    let fates: Vec<&str> = ask.targets.iter().map(|t| t.fate.as_deref().unwrap()).collect();
    assert_eq!(fates, ["Recycle Bin", "Recycle Bin", "deleted for good"], "what can be restored first");
    assert_eq!(ask.targets[0].text, engine.short(&docs[0].path));
    assert_eq!(ask.targets[2].size, size(cache.size));
    assert!(ask.body.starts_with("2 items go to the Recycle Bin") && ask.body.contains("1 item is deleted for good"), "{}", ask.body);

    let bin_before = engine.scan.size(CategoryId::Trash);
    engine.confirm(ask.token).unwrap();
    assert!(engine.busy() && engine.view().busy.unwrap().starts_with("Removing 1 of 3 · "));
    wait(&mut engine, |e| e.batch.is_none());
    assert!(engine.basket.is_empty() && engine.view().basket.is_none());
    assert_eq!(engine.scan.size(CategoryId::Trash), bin_before + docs[0].size + docs[1].size);

    let view = engine.view();
    let result = view.result.as_ref().unwrap();
    // Only the cache freed space: the rest is in the Recycle Bin.
    assert_eq!(result.title, format!("You freed {}", size(cache.size)));
    assert!(result.line.starts_with("C: is now ") && result.line.contains("% full · "), "{}", result.line);
    assert_eq!(result.items.len(), 3);
    assert!(result.notice.as_deref().is_some_and(|n| n.contains("demo")));
    let bin = result.bin.as_deref().unwrap();
    assert_eq!(bin, format!("{} is in the Recycle Bin · empty it to get the space back", size(engine.scan.size(CategoryId::Trash))));
    assert!(result.can_empty);
    // The same line stays across the top until the bin is emptied.
    assert_eq!(view.bin.as_ref().unwrap().text, bin);
    assert!(
        view.subtitle.contains(&format!(" · {} in the Recycle Bin · ", size(engine.scan.size(CategoryId::Trash)))),
        "{}",
        view.subtitle
    );

    let ask = engine.ask_clear(&[CategoryId::Trash]).unwrap();
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.clearing.is_none());
    assert!(engine.view().bin.is_none());
}

#[test]
fn the_basket_takes_only_what_may_go_and_nothing_twice() {
    let mut engine = demo();
    engine.select(CategoryId::Documents);
    assert!(engine.pick("C:\\Windows", true).is_err());
    let code = path_of(&engine, "code");
    engine.open(&code).unwrap();
    let inner = engine.entries()[0].path.to_string_lossy().into_owned();
    engine.pick(&inner, true).unwrap();
    engine.crumb(None).unwrap();
    // The folder takes what was picked inside it along.
    engine.pick(&code, true).unwrap();
    assert_eq!(engine.basket.iter().map(|p| p.item.path.to_string_lossy().into_owned()).collect::<Vec<_>>(), std::slice::from_ref(&code));
    engine.open(&code).unwrap();
    assert_eq!(engine.pick(&inner, true).unwrap_err(), "Its folder is already in the basket.");
    engine.crumb(None).unwrap();
    engine.pick(&code, false).unwrap();
    assert!(engine.basket.is_empty());

    // Not System data, not an installed app.
    engine.select(CategoryId::System);
    assert!(engine.pick(&first_path(&engine), true).is_err());
    engine.select(CategoryId::Apps);
    assert!(engine.pick(&path_of(&engine, "Steam"), true).is_err());
    assert!(!card(&engine.view(), "Steam").pickable);
    assert!(engine.ask_basket().is_err(), "nothing to remove");
}

#[test]
fn a_basket_changed_after_asking_removes_nothing() {
    let mut engine = demo();
    engine.select(CategoryId::Documents);
    let items: Vec<String> = engine.entries().iter().take(2).map(|i| i.path.to_string_lossy().into_owned()).collect();
    engine.pick(&items[0], true).unwrap();
    let ask = engine.ask_basket().unwrap();
    engine.pick(&items[1], true).unwrap();
    assert!(engine.confirm(ask.token).unwrap_err().contains("basket changed"));
    assert!(engine.batch.is_none() && engine.basket.len() == 2);
}

#[test]
fn the_basket_empties_when_the_drive_changes_or_a_rescan_starts() {
    let mut engine = demo();
    engine.select(CategoryId::Documents);
    engine.pick(&first_path(&engine), true).unwrap();
    engine.open_drive("D:").unwrap();
    assert!(engine.basket.is_empty());
    wait(&mut engine, |e| e.scan.phase == Phase::Done);
    engine.select(CategoryId::Documents);
    engine.pick(&first_path(&engine), true).unwrap();
    engine.rescan().unwrap();
    assert!(engine.basket.is_empty());
}

#[test]
fn developer_quick_wins_go_in_the_basket_and_disks_say_how_to_shrink() {
    let mut engine = demo();
    engine.select(CategoryId::Developer);
    let quick = engine.view().detail.quick.unwrap();
    assert_eq!(quick.folders.len(), 5);
    let first = &quick.folders[0];
    assert_eq!((first.name.as_str(), first.reason), ("node_modules", "rebuilds with npm install"));
    assert_eq!(first.place, "~\\Documents\\code\\shop");
    assert!(first.used.as_deref().is_some_and(|u| u.starts_with("changed ")) && first.stale && first.why_not.is_none());
    assert_eq!(
        quick.disks.iter().map(|d| (d.name.as_str(), d.kind)).collect::<Vec<_>>(),
        [("Docker Desktop", "Docker disk"), ("Ubuntu", "WSL disk")]
    );
    assert!(quick.disks[1].steps.iter().any(|s| s.contains("wsl --shutdown")));
    assert!(quick.disks_title.as_deref().is_some_and(|t| t.contains("only shrink by hand")));

    engine.pick(&first.path, true).unwrap();
    assert!(engine.view().detail.quick.unwrap().folders[0].picked);
    // Your project's folder goes to the Recycle Bin, like your files.
    let ask = engine.ask_basket().unwrap();
    assert_eq!(ask.targets[0].fate.as_deref(), Some("Recycle Bin"));
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.batch.is_none());
    assert_eq!(engine.view().detail.quick.unwrap().folders.len(), 4, "gone from the quick wins");
    // Elsewhere, quick wins are not on screen and cannot be picked.
    let win = engine.extras().unwrap().wins[0].path.to_string_lossy().into_owned();
    engine.select(CategoryId::Caches);
    assert!(engine.pick(&win, true).is_err());
}

#[test]
fn system_data_shows_what_it_is_made_of_and_the_tools_that_shrink_it() {
    let mut engine = demo();
    engine.select(CategoryId::System);
    let detail = engine.view().detail;
    assert!(detail.items.is_empty() && detail.empty.is_none() && !detail.filters);
    let parts = detail.system.unwrap();
    assert_eq!(detail.count, format!("{} parts", parts.len()));
    let part = |name: &str| parts.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no {name}"));
    let old = part("Previous Windows");
    assert_eq!(old.tools.iter().map(|t| t.id).collect::<Vec<_>>(), [Tool::StorageSense, Tool::DiskCleanup]);
    assert_eq!(old.tools[0].label, "Open Storage Sense");
    assert!(old.known && old.size.ends_with("GB") && old.pct.ends_with('%'));
    assert!(part("Hibernation file").tools.is_empty(), "powercfg is said, not run");
    assert_eq!(part("Restore points").size, "size needs administrator");
    assert_eq!(part("Component store").size, "not added up");
    assert_eq!(part("Component store").tools.iter().map(|t| t.id).collect::<Vec<_>>(), [Tool::DiskCleanup]);

    engine.open_tool(Tool::StorageSense).unwrap();
    assert_eq!(engine.note.as_ref().unwrap().text, "Demo: would open Storage Sense.");
    assert_eq!(Tool::parse("disk_cleanup"), Ok(Tool::DiskCleanup));
    assert!(Tool::parse("cmd").is_err());
}

/// What the stand-in launcher was asked to open.
static LAUNCHED: std::sync::Mutex<Vec<Launch>> = std::sync::Mutex::new(Vec::new());

fn record(what: &Launch) -> Result<(), String> {
    LAUNCHED.lock().unwrap().push(what.clone());
    Ok(())
}

#[test]
fn installed_apps_come_with_their_uninstaller() {
    let mut engine = demo();
    engine.select(CategoryId::Apps);
    let discord = engine.entries().into_iter().find(|i| i.path.ends_with("Local\\Discord")).unwrap();
    let discord = discord.path.to_string_lossy().into_owned();
    let view = engine.view();
    let card = view.detail.items.iter().find(|i| i.path == discord).unwrap();
    assert_eq!(card.tag_text, "installed app");
    let fix = card.fix.as_ref().unwrap();
    assert!(fix.uninstall && fix.label == "Uninstall");
    // A program folder with no one app known: Settings › Apps.
    let steam = card_fix(&engine.view(), "Steam");
    assert_eq!((steam.label, steam.tool), ("Open Settings › Apps", Some(Tool::Apps)));
    assert!(engine.ask_uninstall(&path_of(&engine, "Steam")).is_err());

    let ask = engine.ask_uninstall(&discord).unwrap();
    assert_eq!(ask.title, "Uninstall Discord?");
    assert_eq!(ask.button, "Uninstall (demo)");
    // Discord's uninstaller (Squirrel's Update.exe) asks nothing: the dialog says so.
    assert!(!ask.for_good);
    assert_eq!(
        ask.body,
        "Discord's own uninstaller removes it right away, without asking again. Rescan once it is done to see the space you got back."
    );
    engine.confirm(ask.token).unwrap();
    assert_eq!(engine.note.as_ref().unwrap().text, "Demo: would open the uninstaller of Discord. Nothing was uninstalled.");

    // On a real PC, the app's own uninstaller is opened, as Windows lists it.
    engine.demo = false;
    engine.launcher = record;
    engine.set_dry_run(true).unwrap();
    let ask = engine.ask_uninstall(&discord).unwrap();
    engine.confirm(ask.token).unwrap();
    assert!(engine.note.as_ref().unwrap().text.starts_with("Dry run: would open the uninstaller of Discord."));
    engine.set_dry_run(false).unwrap();
    let ask = engine.ask_uninstall(&discord).unwrap();
    assert_eq!(ask.button, "Uninstall");
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.note.as_ref().is_some_and(|n| n.text.starts_with("Opened")));
    assert_eq!(engine.note.as_ref().unwrap().text, "Opened the uninstaller of Discord · rescan once Discord is uninstalled.");
    let command = format!("\"{discord}\\Update.exe\" --uninstall");
    assert_eq!(*LAUNCHED.lock().unwrap(), [Launch::Command(command)]);
}

fn card_fix(view: &View, name: &str) -> view::FixView {
    let fix = card(view, name).fix.as_ref().unwrap_or_else(|| panic!("no fix for {name}"));
    view::FixView { label: fix.label, uninstall: fix.uninstall, tool: fix.tool }
}

#[test]
fn restarting_as_administrator_is_offered_only_when_it_helps() {
    let mut engine = demo();
    assert!(!engine.view().can_elevate, "the demo has nothing more to read");
    assert_eq!(engine.may_restart(), Ok(false));
    engine.demo = false;
    assert!(engine.view().can_elevate);
    assert_eq!(engine.may_restart(), Ok(true));
    engine.elevated = true;
    assert!(!engine.view().can_elevate);
    assert!(engine.may_restart().is_err());
    engine.scan.blocked = vec![PathBuf::from("C:\\System Volume Information")];
    assert!(engine.view().unreadable.unwrap().contains("even as administrator"));
    assert!(engine.restart_failed("the prompt was turned down").starts_with("Still running without administrator rights"));
}

#[test]
fn a_cache_opened_from_an_app_s_folder_is_emptied_for_good() {
    let base = temp_base("app-cache");
    let apps = base.join("apps");
    let cache = apps.join("Tool").join("Cache");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("data_1"), vec![0u8; 4096]).unwrap();
    fs::write(apps.join("Tool").join("tool.exe"), b"exe").unwrap();
    let roots = vec![Root::new(apps.clone(), CategoryId::Apps), Root::named(cache.clone(), CategoryId::Caches, "Tool cache")];
    let mut engine = on_temp(&base, roots, CategoryId::Apps);
    engine.open(&path_of(&engine, "Tool")).unwrap();
    wait(&mut engine, |e| !e.listing);
    let view = engine.view();
    let item = card(&view, "Tool cache");
    assert!(item.for_good && item.remove_label == "Delete for good", "the Recycle Bin would free nothing");
    let ask = engine.ask_remove(&item.path).unwrap();
    assert_eq!(ask.title, "Delete Tool cache for good?");
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.removing.is_none());
    assert!(cache.is_dir() && fs::read_dir(&cache).unwrap().next().is_none(), "emptied, the folder kept");
    assert!(apps.join("Tool").join("tool.exe").exists());
    let note = &engine.note.as_ref().unwrap().text;
    assert!(note.starts_with("Deleted Tool cache (") && note.contains(" free"), "{note}");
    fs::remove_dir_all(&base).unwrap();
}

#[cfg(windows)]
#[test]
fn a_cache_emptied_but_for_a_file_in_use_counts_as_done() {
    use std::os::windows::fs::OpenOptionsExt;
    let base = temp_base("partly");
    let cache = base.join("apps").join("Tool").join("Cache");
    fs::create_dir_all(cache.join("Cache_Data")).unwrap();
    fs::write(cache.join("Cache_Data").join("data_1"), vec![0u8; 8192]).unwrap();
    fs::write(cache.join("index"), vec![0u8; 512]).unwrap();
    let roots = vec![Root::new(base.join("apps"), CategoryId::Apps), Root::named(cache.clone(), CategoryId::Caches, "Tool cache")];
    let mut engine = on_temp(&base, roots, CategoryId::Caches);
    assert_eq!(engine.scan.size(CategoryId::Caches), 8704);
    // The running app holds its index open.
    let held = fs::OpenOptions::new().read(true).share_mode(0).open(cache.join("index")).unwrap();
    let ask = engine.ask_remove(&cache.to_string_lossy()).unwrap();
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.removing.is_none());
    drop(held);
    let note = engine.note.clone().unwrap();
    let said = format!("Deleted {} of Tool cache · 1 item in use stays.", size(8192));
    assert!(!note.error && note.text.starts_with(&said), "{}", note.text);
    // Still listed, with what is left.
    let left: Vec<(PathBuf, u64)> = engine.scan.items(CategoryId::Caches).iter().map(|i| (i.path.clone(), i.size)).collect();
    assert_eq!(left, [(cache.clone(), 512)]);
    assert_eq!(engine.scan.size(CategoryId::Caches), 512);
    assert_eq!(engine.freed, 8192);
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn a_leftover_app_folder_takes_its_cache_along() {
    let mut engine = demo();
    engine.select(CategoryId::Apps);
    // Roaming\discord: Discord itself is installed in Local, this is what it left.
    let roaming = path_of(&engine, "discord");
    let cache = PathBuf::from(&roaming).join("Cache");
    let sized = |engine: &Engine, category: CategoryId, path: &Path| {
        engine.scan.items(category).iter().find(|i| i.path == path).map(|i| i.size).unwrap()
    };
    let (own, cached) = (sized(&engine, CategoryId::Apps, Path::new(&roaming)), sized(&engine, CategoryId::Caches, &cache));
    let (apps, caches, trash) =
        (engine.scan.size(CategoryId::Apps), engine.scan.size(CategoryId::Caches), engine.scan.size(CategoryId::Trash));
    let ask = engine.ask_remove(&roaming).unwrap();
    assert_eq!(ask.targets[0].size, size(own + cached), "what goes, its cache included");
    assert!(ask.body.ends_with("The caches inside it go with it."), "{}", ask.body);
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.removing.is_none());
    assert!(!engine.scan.items(CategoryId::Caches).iter().any(|i| i.path == cache), "its cache went with it");
    assert_eq!(engine.scan.size(CategoryId::Caches), caches - cached);
    assert_eq!(engine.scan.size(CategoryId::Apps), apps - own);
    assert_eq!(engine.scan.size(CategoryId::Trash), trash + own + cached);
    assert_eq!(
        engine.note.as_ref().unwrap().text,
        format!("Demo, nothing changed. Would have moved to the Recycle Bin discord ({}).", size(own + cached))
    );
}

#[test]
fn a_real_basket_deletes_only_what_was_picked_and_says_what_the_drive_says() {
    let base = temp_base("basket");
    fs::create_dir_all(base.join("cache")).unwrap();
    for name in ["a.tmp", "b.tmp", "c.tmp"] {
        fs::write(base.join("cache").join(name), b"junk").unwrap();
    }
    let mut engine = on_temp_cache(&base);
    for name in ["a.tmp", "b.tmp"] {
        engine.pick(&path_of(&engine, name), true).unwrap();
    }
    let ask = engine.ask_basket().unwrap();
    assert!(ask.notice.is_none() && ask.button == "Remove 2 items");
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.batch.is_none());
    assert!(!base.join("cache").join("a.tmp").exists() && !base.join("cache").join("b.tmp").exists());
    assert!(base.join("cache").join("c.tmp").exists());
    let result = engine.view().result.unwrap();
    assert!(result.items.iter().all(|t| t.fate.as_deref() == Some("deleted for good") && !t.failed));
    // A few bytes are not something the drive notices.
    assert!(result.title.starts_with("You freed") || result.title == "Free space did not change", "{}", result.title);
    assert!(result.bin.is_none() && result.notice.is_none());
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn dry_run_deletes_nothing_and_real_runs_delete_only_what_was_listed() {
    let base = std::env::temp_dir().join(format!("spacehound-desktop-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("cache")).unwrap();
    fs::write(base.join("cache").join("old.tmp"), b"junk").unwrap();
    fs::write(base.join("keep.txt"), b"keep").unwrap();
    let mut engine = on_temp_cache(&base);
    engine.set_dry_run(true).unwrap();
    let old = base.join("cache").join("old.tmp").to_string_lossy().into_owned();

    assert!(engine.ask_remove(&base.join("keep.txt").to_string_lossy()).is_err());

    let ask = engine.ask_remove(&old).unwrap();
    assert!(ask.for_good && ask.notice.as_deref().is_some_and(|n| n.contains("Dry run")), "{:?}", ask.notice);
    assert_eq!(ask.button, "Delete for good (dry run)");
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.removing.is_none());
    assert!(base.join("cache").join("old.tmp").exists(), "a dry run deletes nothing");

    engine.set_dry_run(false).unwrap();
    let ask = engine.ask_remove(&old).unwrap();
    assert_eq!(ask.button, "Delete for good");
    assert!(ask.notice.is_none());
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.removing.is_none());
    assert!(!base.join("cache").join("old.tmp").exists());
    assert!(base.join("keep.txt").exists());
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn what_is_kept_cannot_be_removed_picked_or_cleared() {
    let mut engine = demo();
    engine.select(CategoryId::Documents);
    let path = first_path(&engine);
    engine.pick(&path, true).unwrap();
    let ask = engine.ask_remove(&path).unwrap();
    assert!(engine.keep("C:\\Windows").is_err(), "only what is on screen");
    engine.keep(&path).unwrap();
    assert!(engine.basket.is_empty(), "taken out of the basket");
    assert!(engine.confirm(ask.token).is_err(), "asked before it was kept");
    assert!(engine.ask_remove(&path).is_err());
    assert!(engine.pick(&path, true).is_err());
    let view = engine.view();
    let item = view.detail.items.iter().find(|i| i.path == path).unwrap();
    assert_eq!((item.keep, item.tag, item.removable), (Some(true), "kept", false));
    assert_eq!(view.settings.kept.iter().map(|k| k.path.as_str()).collect::<Vec<_>>(), [path.as_str()]);
    // It lasts through a rescan, until it is taken off.
    engine.rescan().unwrap();
    wait(&mut engine, |e| e.scan.phase == Phase::Done);
    assert!(engine.ask_remove(&path).is_err());
    assert!(engine.stop_keeping("C:\\Windows").is_err());
    engine.stop_keeping(&path).unwrap();
    assert!(engine.view().settings.kept.is_empty());
    assert!(engine.ask_remove(&path).is_ok());
}

#[test]
fn clearing_caches_leaves_and_does_not_count_what_is_kept() {
    let mut engine = demo();
    engine.select(CategoryId::Caches);
    let kept = engine.entries()[0].clone();
    let path = kept.path.to_string_lossy().into_owned();
    let before = engine.clearable(CategoryId::Caches);
    engine.keep(&path).unwrap();
    assert_eq!(engine.clearable(CategoryId::Caches), before - kept.size);
    let ask = engine.ask_clear(&[CategoryId::Caches]).unwrap();
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.clearing.is_none());
    assert_eq!(engine.scan.items(CategoryId::Caches), std::slice::from_ref(&kept), "still there, still listed");
    assert_eq!(engine.scan.size(CategoryId::Caches), kept.size);
    assert!(!engine.can_clear(CategoryId::Caches), "nothing more to offer");
    // Nothing in the Recycle Bin can be kept: Windows may use its name again.
    engine.select(CategoryId::Trash);
    let binned = first_path(&engine);
    assert!(engine.keep(&binned).is_err());
    assert!(engine.view().detail.items.iter().all(|i| i.keep.is_none()));
}

#[test]
fn each_of_the_largest_files_follows_its_own_category() {
    let mut engine = demo();
    engine.select(CategoryId::Caches);
    engine.select_largest();
    let of = |e: &Engine, c: CategoryId| e.scan.largest.iter().find(|f| f.category == c).unwrap().path.to_string_lossy().into_owned();
    let view = engine.view();
    assert!(view.detail.largest && view.detail.clear.is_none() && view.categories.iter().all(|c| !c.selected));
    assert_eq!(view.detail.items.len(), engine.scan.largest.len());
    assert!(view.detail.items.windows(2).all(|w| w[0].bytes >= w[1].bytes), "largest first");
    // Windows' own files, and an installed program's, are refused as in their lists.
    for refused in [of(&engine, CategoryId::System), of(&engine, CategoryId::Apps)] {
        assert!(engine.ask_remove(&refused).is_err(), "{refused}");
        assert!(engine.pick(&refused, true).is_err(), "{refused}");
        assert!(!engine.view().detail.items.iter().find(|i| i.path == refused).unwrap().removable, "{refused}");
    }
    // A path that is not among them is refused, though Caches was shown before.
    assert!(engine.ask_remove("C:\\Windows\\explorer.exe").is_err());
    assert_eq!(engine.shown_in(Path::new("C:\\Windows\\explorer.exe")), CategoryId::System);
    // A cache file is deleted for good, a document goes to the Recycle Bin.
    let (cache, document) = (of(&engine, CategoryId::Caches), of(&engine, CategoryId::Documents));
    assert!(engine.ask_remove(&cache).unwrap().for_good);
    let ask = engine.ask_remove(&document).unwrap();
    assert!(!ask.for_good);
    let before = engine.scan.size(CategoryId::Documents);
    let bytes = engine.entry(&document).unwrap().size;
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.removing.is_none());
    assert!(engine.entry(&document).is_err(), "gone from the largest files");
    assert_eq!(engine.scan.size(CategoryId::Documents), before - bytes, "and from its category");
    assert!(engine.scan.items(CategoryId::Documents).iter().all(|i| i.path.to_string_lossy() != document));
    // Clearing caches takes theirs out too.
    let ask = engine.ask_clear(&[CategoryId::Caches]).unwrap();
    engine.confirm(ask.token).unwrap();
    wait(&mut engine, |e| e.clearing.is_none());
    assert!(engine.scan.largest.iter().all(|f| f.category != CategoryId::Caches));
}

#[test]
fn a_kept_file_is_refused_among_the_largest_too() {
    let mut engine = demo();
    engine.select_largest();
    let path = engine.scan.largest.iter().find(|f| f.category == CategoryId::Documents).unwrap().path.to_string_lossy().into_owned();
    engine.keep(&path).unwrap();
    assert!(engine.ask_remove(&path).is_err());
    engine.select(CategoryId::Documents);
    assert!(engine.ask_remove(&path).is_err());
}

#[test]
fn says_what_grew_since_an_earlier_scan() {
    let mut engine = demo();
    let growth = engine.view().growth.unwrap();
    assert_eq!(growth, "12.4 GB more used than 23 days ago · Developer +8.1 GB, Videos +4.3 GB");
    engine.select(CategoryId::Videos);
    let view = engine.view();
    let grew = |path: &str| view.detail.items.iter().find(|i| i.path == path).unwrap().grew.clone();
    assert_eq!(grew("C:\\Users\\you\\Videos\\Captures").as_deref(), Some("4.3 GB more than 23 days ago"));
    assert_eq!(view.detail.items.iter().filter(|i| i.grew.is_some()).count(), 1, "the others did not change");
    // Nothing to compare with, nothing said.
    engine.scan.before = None;
    assert!(engine.view().growth.is_none());
}
