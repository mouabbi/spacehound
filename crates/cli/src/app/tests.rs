//! Actions and their words, on the demo PC and temporary folders.

use super::*;
use spacehound_core::apps::InstalledApp;
use spacehound_core::format::size;

const GB: u64 = 1_000_000_000;

/// The demo PC, measured; with `real`, its lists but a real run's words.
fn measured(real: bool) -> App {
    let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
    let start = Instant::now();
    while (app.scan.phase != Phase::Done || app.system_facts.is_none()) && start.elapsed() < Duration::from_secs(10) {
        app.tick();
        std::thread::sleep(Duration::from_millis(20));
    }
    app.opts.demo = !real;
    app
}

#[test]
fn a_settled_screen_asks_for_no_redraws() {
    let mut app = measured(false);
    // Dates are read a moment after the scan; let that happen.
    let start = Instant::now();
    while app.lively() && start.elapsed() < Duration::from_secs(5) {
        app.tick();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!app.lively(), "nothing moves once the demo is measured");
    app.tick();
    assert!(!app.tick(), "an idle tick changes nothing");
    // A press that arms a confirmation counts down: the screen moves again.
    app.arm(Confirm::Admin);
    assert!(app.lively());
    app.confirm_at = Instant::now() - CONFIRM_FOR - Duration::from_millis(1);
    assert!(app.tick(), "the confirmation running out is a change");
    assert!(!app.lively());
}

fn item(app: &App, category: CategoryId, wanted: &str) -> Item {
    app.scan.items(category).iter().find(|i| name(&i.path) == wanted).cloned().unwrap_or_else(|| panic!("no {wanted}"))
}

fn mark(app: &App, item: &Item, category: CategoryId) -> Mark {
    let for_good = browse::deletes_for_good(category);
    Mark { item: item.clone(), name: app.folder_name(&item.path), category, for_good }
}

#[test]
fn a_move_to_the_recycle_bin_says_it_frees_nothing_yet() {
    let mut app = measured(true);
    app.select(CategoryId::Documents, Pane::List);
    let thesis = item(&app, CategoryId::Documents, "thesis");
    let in_bin = PathBuf::from(r"C:\$Recycle.Bin\S-1-5-21-demo\$RA1B2C3");
    let change = FreeChange { before: 81 * GB, after: 81 * GB };
    let result = Ok(Landed::InBin(in_bin.clone()));
    let job = Job::Removed { item: thesis, category: CategoryId::Documents, for_good: false, result, space: None, change: Some(change) };
    app.finish(job);
    assert_eq!(
        app.note.as_deref(),
        Some("Moved thesis (1.2 GB) to the Recycle Bin · 8.3 GB is in the recycle bin · c in Recycle Bin to empty it.")
    );
    assert!(app.scan.items(CategoryId::Trash).iter().any(|i| i.path == in_bin));
}

#[test]
fn a_deletion_says_what_the_drive_gained() {
    let mut app = measured(true);
    app.select(CategoryId::Caches, Pane::List);
    let npm = item(&app, CategoryId::Caches, "npm-cache");
    let change = FreeChange { before: 81 * GB, after: 82_600_000_000 };
    let job = Job::Removed {
        item: npm,
        category: CategoryId::Caches,
        for_good: true,
        result: Ok(Landed::Gone),
        space: None,
        change: Some(change),
    };
    app.finish(job);
    assert_eq!(app.note.as_deref(), Some("Deleted npm cache (1.6 GB) · 1.6 GB more free space · 82.6 GB free now."));
}

#[test]
fn a_cache_opened_from_apps_is_removed_as_a_cache() {
    let mut app = measured(false);
    let cache = item(&app, CategoryId::Caches, "Cache");
    assert_eq!(app.folder_name(&cache.path), "CapCut cache");
    app.select(CategoryId::Apps, Pane::List);
    // Deleted for good: in the Recycle Bin it would free nothing.
    assert_eq!(app.removal_category(&cache.path), CategoryId::Caches);
    assert!(app.for_good(&cache.path));
    assert_eq!(app.removal_category(Path::new(r"C:\Users\you\AppData\Local\CapCut")), CategoryId::Apps);

    // Taken out of Caches, where the scan counted it, not out of Apps.
    let (apps, caches) = (app.scan.size(CategoryId::Apps), app.scan.size(CategoryId::Caches));
    let job = Job::Removed {
        item: cache.clone(),
        category: CategoryId::Caches,
        for_good: true,
        result: Ok(Landed::Gone),
        space: None,
        change: None,
    };
    app.finish(job);
    assert_eq!(app.scan.size(CategoryId::Apps), apps);
    assert_eq!(app.scan.size(CategoryId::Caches), caches - cache.size);
}

#[test]
fn a_cache_emptied_but_for_a_file_in_use_counts_as_done() {
    let mut app = measured(true);
    app.select(CategoryId::Caches, Pane::List);
    let npm = item(&app, CategoryId::Caches, "npm-cache");
    let caches = app.scan.size(CategoryId::Caches);
    let change = FreeChange { before: 81 * GB, after: 82 * GB };
    let result = Ok(Landed::Partly { freed: GB, left: "1 item in use stays".into() });
    app.finish(Job::Removed { item: npm.clone(), category: CategoryId::Caches, for_good: true, result, space: None, change: Some(change) });
    assert_eq!(
        app.note.as_deref(),
        Some(format!("Deleted {} of npm cache · 1 item in use stays · 1.0 GB more free space · 82.0 GB free now.", size(GB)).as_str())
    );
    // Still listed, with what is left.
    assert_eq!(item(&app, CategoryId::Caches, "npm-cache").size, npm.size - GB);
    assert_eq!(app.scan.size(CategoryId::Caches), caches - GB);
    assert_eq!(app.freed, GB);
}

#[test]
fn a_leftover_app_folder_takes_its_cache_along() {
    let mut app = measured(false);
    app.select(CategoryId::Apps, Pane::List);
    // Roaming\discord: Discord itself is installed in Local, this is what it left.
    let roaming = item(&app, CategoryId::Apps, "discord");
    let cache = app.scan.items(CategoryId::Caches).iter().find(|i| i.path == roaming.path.join("Cache")).cloned().unwrap();
    assert_eq!(app.blocked(Some(&roaming)), None);
    assert_eq!(app.whole_size(&roaming), roaming.size + cache.size);
    let (apps, caches, trash) = (app.scan.size(CategoryId::Apps), app.scan.size(CategoryId::Caches), app.scan.size(CategoryId::Trash));
    let job = Job::Removed {
        item: roaming.clone(),
        category: CategoryId::Apps,
        for_good: false,
        result: Ok(Landed::Gone),
        space: None,
        change: None,
    };
    app.finish(job);
    assert!(app.scan.items(CategoryId::Caches).iter().all(|i| i.path != cache.path), "its cache went with it");
    assert_eq!(app.scan.size(CategoryId::Caches), caches - cache.size);
    assert_eq!(app.scan.size(CategoryId::Apps), apps - roaming.size);
    assert_eq!(app.scan.size(CategoryId::Trash), trash + roaming.size + cache.size);
    let went = size(roaming.size + cache.size);
    assert_eq!(app.note, Some(format!("Demo, nothing changed. Would have moved to the Recycle Bin discord ({went}).")));
}

#[test]
fn the_demo_refuses_its_installed_app_as_the_desktop_does() {
    let mut app = measured(false);
    app.select(CategoryId::Apps, Pane::List);
    let discord = item(&app, CategoryId::Apps, "Discord");
    assert_eq!(app.label(&discord).tag(), installed_tag());
    let why = app.blocked(Some(&discord)).unwrap();
    assert!(why.starts_with("Installed app · uninstall it"), "{why}");
    // Its own uninstaller, which removes it at once: the armed line says so.
    let how = app.uninstall_for(&discord).unwrap();
    assert_eq!(how.words(), "uninstall Discord right away");
    app.row = app.entries().iter().position(|i| i.path == discord.path).unwrap();
    app.remove_item();
    assert_eq!(app.note.as_deref(), Some(why.as_str()));
    assert!(app.marks.is_empty());
    app.toggle_mark();
    assert!(app.marks.is_empty(), "an installed app cannot be marked either");
}

#[test]
fn removing_marked_items_says_what_happened_to_each() {
    let mut app = measured(true);
    let thesis = item(&app, CategoryId::Documents, "thesis");
    let npm = item(&app, CategoryId::Caches, "npm-cache");
    let zip = item(&app, CategoryId::Documents, "Archive.zip");
    let in_bin = PathBuf::from(r"C:\$Recycle.Bin\S-1-5-21-demo\$RA1B2C3");
    let outcomes = vec![
        (mark(&app, &thesis, CategoryId::Documents), Ok(Landed::InBin(in_bin))),
        (mark(&app, &npm, CategoryId::Caches), Ok(Landed::Gone)),
        (mark(&app, &zip, CategoryId::Documents), Err("Some of it is in use.".to_string())),
    ];
    app.marks = outcomes.iter().map(|(m, _)| m.clone()).collect();
    app.batch = Some((2, 3));
    let change = FreeChange { before: 81 * GB, after: 82_600_000_000 };
    app.finish(Job::MarkedDone { outcomes, space: None, change: Some(change) });
    assert_eq!(
        app.note.as_deref(),
        Some(
            "Removed 2 of 3 (2.8 GB) · 1.6 GB more free space · 82.6 GB free now · 8.3 GB is in the recycle bin · \
             c in Recycle Bin to empty it · Archive.zip not removed: some of it is in use."
        )
    );
    assert!(app.marks.is_empty() && app.batch.is_none() && app.removing.is_none());
    assert!(app.scan.items(CategoryId::Documents).iter().all(|i| i.path != thesis.path));
    assert!(app.scan.items(CategoryId::Documents).iter().any(|i| i.path == zip.path), "the one left alone stays listed");

    // Nothing went: no free space to talk about.
    let outcomes = vec![(mark(&app, &zip, CategoryId::Documents), Err("It is not there any more.".to_string()))];
    app.finish(Job::MarkedDone { outcomes, space: None, change: Some(FreeChange { before: GB, after: GB }) });
    assert_eq!(app.note.as_deref(), Some("Could not remove the 1 marked · Archive.zip not removed: it is not there any more."));
}

#[test]
fn removing_a_folder_drops_the_marks_and_quick_wins_inside_it() {
    let mut app = measured(false);
    app.select(CategoryId::Documents, Pane::List);
    let code = item(&app, CategoryId::Documents, "code");
    let inside_code = code.path.join("shop\\node_modules");
    assert!(app.wins.iter().any(|w| w.path == inside_code));
    app.marks.push(mark(&app, &Item { path: inside_code.clone(), size: GB, dir: true }, CategoryId::Developer));
    let job =
        Job::Removed { item: code, category: CategoryId::Documents, for_good: false, result: Ok(Landed::Gone), space: None, change: None };
    app.finish(job);
    assert!(app.marks.is_empty());
    assert!(app.wins.iter().all(|w| w.path != inside_code) && app.scan.developer.iter().all(|w| w.path != inside_code));
}

#[test]
fn an_app_with_its_own_uninstaller_opens_it() {
    let mut app = measured(true);
    app.opts.dry_run = true;
    let local = Path::new(r"C:\Users\you\AppData\Local");
    let command = format!(r#""{}\CapCut\Apps\uninst.exe""#, local.display());
    let capcut = InstalledApp { name: "CapCut".into(), folder: local.join(r"CapCut\Apps"), uninstall: Some(command.clone()) };
    let installed = Arc::new(InstalledApps::new(vec![capcut]));
    app.apps = installed.clone();
    app.layout = app.layout.take().map(|l| l.with_apps(installed));
    let folder = Item { path: local.join("CapCut"), size: 2 * GB, dir: true };
    app.scan.items[CategoryId::Apps.index()].insert(0, folder.clone());
    app.select(CategoryId::Apps, Pane::List);
    app.row = 0;
    assert_eq!(app.uninstall_for(&folder), Some(Uninstall::Own { name: "CapCut".into(), command }));
    // Inside the app: nothing to uninstall there.
    assert_eq!(app.uninstall_for(&Item { path: local.join(r"CapCut\Apps\resources"), size: 1, dir: true }), None);
    app.uninstall();
    assert_eq!(app.confirm, Some(Confirm::Uninstall(folder.path.clone())));
    app.uninstall();
    assert_eq!(app.note.as_deref(), Some("Dry run: would open the uninstaller of CapCut."));
}

#[test]
fn p_keeps_an_item_and_takes_two_presses_to_stop() {
    let mut app = measured(false);
    app.select(CategoryId::Documents, Pane::List);
    let item = app.entries()[0].clone();
    app.toggle_mark();
    assert!(app.is_marked(&item.path));
    app.toggle_keep();
    assert!(app.is_kept(&item) && !app.is_marked(&item.path), "kept, and no longer marked");
    assert_eq!(app.label(&item).tag(), t!("tag.kept"));
    app.remove_item();
    assert_eq!(app.note.as_deref(), Some(t!("refuse.kept")));
    assert!(app.confirm.is_none() && app.removing.is_none());
    app.toggle_mark();
    assert!(app.marks.is_empty());
    // One press only asks.
    app.toggle_keep();
    assert_eq!(app.confirm, Some(Confirm::Unkeep(item.path.clone())));
    assert!(app.is_kept(&item));
    app.toggle_keep();
    assert!(!app.is_kept(&item) && app.confirm.is_none());
    app.remove_item();
    assert_eq!(app.confirm, Some(Confirm::Item(item.path)));
}

#[test]
fn clearing_does_not_count_what_is_kept() {
    let mut app = measured(false);
    app.select(CategoryId::Caches, Pane::List);
    let item = app.entries()[0].clone();
    let before = app.clearable(CategoryId::Caches);
    app.toggle_keep();
    assert_eq!(app.clearable(CategoryId::Caches), before - item.size);
    app.press(CategoryId::Caches);
    app.press(CategoryId::Caches);
    let start = Instant::now();
    while app.action.is_some() && start.elapsed() < Duration::from_secs(20) {
        app.tick();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(app.scan.items(CategoryId::Caches), [item], "still there, still listed");
    app.select(CategoryId::Trash, Pane::List);
    app.toggle_keep();
    assert_eq!(app.note.as_deref(), Some(t!("refuse.cannot_keep")), "not in the Recycle Bin");
}

#[test]
fn each_of_the_largest_files_follows_its_own_category() {
    let mut app = measured(false);
    app.select(CategoryId::Caches, Pane::Sidebar);
    app.toggle_largest();
    assert_eq!(app.pane, Pane::List);
    let row = |app: &App, c: CategoryId| app.entries().iter().position(|i| app.shown_in(&i.path) == c).unwrap();
    for refused in [CategoryId::System, CategoryId::Apps] {
        app.set_row(row(&app, refused));
        app.remove_item();
        assert!(app.confirm.is_none() && app.note.take().is_some(), "{refused:?}");
        app.toggle_mark();
        assert!(app.marks.is_empty(), "{refused:?}");
    }
    assert_eq!(app.shown_in(Path::new(r"C:\Windows\explorer.exe")), CategoryId::System, "unknown: nothing removes it");
    // c would clear Caches, which is not what is on screen.
    crate::input::run(&mut app, crate::input::Cmd::Clear);
    assert!(app.confirm.is_none());
    app.set_row(row(&app, CategoryId::Caches));
    app.toggle_mark();
    app.set_row(row(&app, CategoryId::Documents));
    app.toggle_mark();
    assert_eq!(app.marks.iter().map(|m| (m.category, m.for_good)).collect::<Vec<_>>(), [
        (CategoryId::Caches, true),
        (CategoryId::Documents, false)
    ]);
    // Removed from here, a file leaves its own category's list too.
    app.marks.clear();
    let item = app.entries()[app.row].clone();
    let before = app.scan.size(CategoryId::Documents);
    let job = Job::Removed {
        item: item.clone(),
        category: CategoryId::Documents,
        for_good: false,
        result: Ok(Landed::Gone),
        space: None,
        change: None,
    };
    app.finish(job);
    assert!(app.scan.largest.iter().all(|f| f.path != item.path));
    assert_eq!(app.scan.size(CategoryId::Documents), before - item.size);
    app.toggle_largest();
    assert_eq!((app.largest, app.selected), (false, CategoryId::Caches), "back where it was");
}
