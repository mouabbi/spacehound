//! What the interactive view draws, on the demo PC.

use super::bottom::keys;
use super::*;
use crate::app::Options;
use crate::app::{Confirm, CulpritState, ItemType, Pane, Tool};
use crate::console;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};
use spacehound_core::classify::now_ms;
use spacehound_core::drives::{Drive, DriveKind};
use spacehound_core::paths::name;
use spacehound_core::scan::Item;
use std::path::Path;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn settle(app: &mut App, wait: Duration) {
    let start = Instant::now();
    while start.elapsed() < wait {
        app.tick();
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The demo PC, measured.
fn demo() -> (App, Ui) {
    let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
    let start = Instant::now();
    while app.scan.phase != Phase::Done && start.elapsed() < Duration::from_secs(10) {
        settle(&mut app, Duration::from_millis(50));
    }
    settle(&mut app, Duration::from_millis(300));
    (app, Ui::default())
}

fn render(app: &mut App, ui: &mut Ui, w: u16, h: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    for _ in 0..60 {
        ui.meter.step(app);
    }
    terminal.draw(|f| draw(f, app, ui)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let mut out = String::new();
    for y in 0..h {
        let line: String = (0..w).map(|x| buffer[(x, y)].symbol().to_string()).collect();
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// The rows of the detail pane, from its left edge: past the margin, the categories and the gap.
fn detail(screen: &str, w: u16) -> Vec<String> {
    let skip = 2 + if w < WIDE { LEFT_COMPACT } else { LEFT } as usize + GAP as usize;
    screen.lines().map(|line| line.chars().skip(skip).collect()).collect()
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn press(app: &mut App, code: KeyCode) {
    crate::input::key(app, KeyEvent::new(code, KeyModifiers::NONE));
}

/// Draws the demo PC at a few moments; run with --nocapture to look at it.
#[test]
fn demo_screens() {
    let (mut app, mut ui) = demo();
    let home = render(&mut app, &mut ui, 130, 36);
    println!("{home}");
    assert!(home.contains("spacehound"));
    assert!(home.contains("431.0 GB used of 512 GB"));
    assert!(home.contains("safe to clear"));
    assert!(home.contains("about 21% of the disk"));

    app.select(CategoryId::Documents, Pane::List);
    settle(&mut app, Duration::from_millis(900));
    let list = render(&mut app, &mut ui, 130, 36);
    println!("{list}");
    assert!(list.contains("code\\"));
    assert!(list.contains("Win11_24H2_English_x64.iso"));

    let window = render(&mut app, &mut ui, 108, 34);
    println!("{window}");
    let small = render(&mut app, &mut ui, 80, 24);
    println!("{small}");

    crate::input::run(&mut app, Cmd::Open);
    settle(&mut app, Duration::from_millis(900));
    let inside = render(&mut app, &mut ui, 130, 36);
    println!("{inside}");
    assert!(inside.contains("Documents \\ code"));
    // The breadcrumb keeps its room at the usual window size.
    assert!(render(&mut app, &mut ui, 108, 34).contains("Documents \\ code"));

    let tiny = render(&mut app, &mut ui, 60, 15);
    assert!(tiny.contains("make this window bigger"));
}

/// The demo PC in French at the usual window size: the words fit their
/// places, the columns keep their room, and the list of keys is whole.
#[test]
fn french_fits_the_usual_window() {
    use spacehound_core::i18n::{Lang, scoped};
    scoped(Lang::Fr, || {
        let (mut app, mut ui) = demo();
        let home = render(&mut app, &mut ui, 118, 34);
        println!("{home}");
        for words in ["431,0 Go utilisés sur 512 Go", "81,0 Go libres", "84 % rempli", "catégories", "à vider sans risque", " % du disque"]
        {
            assert!(home.contains(words), "{words}:\n{home}");
        }
        // Every category name keeps a space before its size.
        for id in CategoryId::ALL {
            let row = home.lines().find(|l| l.contains(id.name())).unwrap_or_else(|| panic!("{:?}:\n{home}", id));
            assert!(row.contains(&format!("{} ", id.name())), "{row}");
        }

        app.select(CategoryId::Documents, Pane::List);
        settle(&mut app, Duration::from_millis(900));
        let list = render(&mut app, &mut ui, 118, 34);
        println!("{list}");
        assert!(list.contains("dernier usage") && list.contains("par taille"), "{list}");
        // The tag column is as wide as its longest word: the size never runs into it.
        let iso = list.lines().find(|l| l.contains("Win11_24H2")).unwrap_or_else(|| panic!("{list}"));
        assert!(iso.contains(" jetable  "), "{iso}");
        let old = list.lines().find(|l| l.contains("xampp")).unwrap_or_else(|| panic!("{list}"));
        assert!(old.contains(" oublié  ") && old.ends_with(" 2 ans"), "{old}");
        // The quick wins keep a space between what a button does and its size.
        assert!(list.contains("■ vider corbeille ") && list.contains("■ vider les caches "), "{list}");
        assert!(list.contains("? touches"), "{list}");

        app.select(CategoryId::Caches, Pane::List);
        settle(&mut app, Duration::from_millis(300));
        let caches = render(&mut app, &mut ui, 118, 34);
        assert!(caches.contains("Cache de CapCut"), "{caches}");

        for (w, h) in [(118, 34), (80, 24)] {
            press(&mut app, KeyCode::Char('?'));
            let screen = render(&mut app, &mut ui, w, h);
            println!("{screen}");
            for (group, keys) in keys() {
                assert!(screen.contains(group), "{group} at {w}x{h}:\n{screen}");
                for (key, what) in keys {
                    assert!(screen.lines().any(|l| l.contains(key) && l.contains(what)), "{key} {what} at {w}x{h}:\n{screen}");
                }
            }
            press(&mut app, KeyCode::Char('?'));
        }
    });
}

#[test]
fn descriptions_wrap_instead_of_being_cut() {
    let (mut app, mut ui) = demo();
    for (w, h) in [(108, 34), (80, 24)] {
        for id in CategoryId::ALL {
            app.select(id, Pane::Sidebar);
            let screen = render(&mut app, &mut ui, w, h);
            let rows = detail(&screen, w)[9..14].join(" ");
            let text = squash(&rows.replace("c clear caches", "").replace("c empty recycle bin", ""));
            assert!(text.contains(id.info().blurb()), "{id:?} at {w}x{h}:\n{screen}");
        }
    }
}

#[test]
fn spread_out_folders_keep_names_whole() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::Documents, Pane::List);
    settle(&mut app, Duration::from_millis(900));
    let code = app.entries()[app.row].clone();
    let Some(CulpritState::Done(culprit)) = app.culprits.get(&code.path).cloned() else { panic!("no culprit for {code:?}") };
    let names: Vec<String> = culprit.top.iter().map(|t| name(&t.path)).collect();
    let entries: Vec<String> = culprit.top.iter().map(|t| format!("{} {}", name(&t.path), size(t.size))).collect();
    assert!(entries.len() > 1);

    for (w, h) in [(108, 34), (130, 36), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        let line = screen.lines().find(|l| l.contains("spread out:")).unwrap_or_else(|| panic!("no spread line:\n{screen}"));
        let shown = line.split("spread out: ").nth(1).unwrap();
        assert!(!shown.contains('…'), "{line}");
        for piece in shown.split("  ·  ") {
            let more = piece.strip_prefix('+').is_some_and(|p| p.ends_with(" more"));
            let whole = entries.contains(&piece.to_string()) || names.contains(&piece.to_string());
            assert!(more || whole, "{piece:?} in {line}");
        }
    }
}

#[test]
fn spread_text_fits_whole_entries() {
    let entries: Vec<(String, String)> =
        [("node_modules", "7.6 GB"), ("renders", "5.4 GB"), ("data", "1.2 GB")].map(|(n, s)| (n.into(), s.into())).to_vec();
    assert_eq!(spread_text(&entries, 80), "node_modules 7.6 GB  ·  renders 5.4 GB  ·  data 1.2 GB");
    assert_eq!(spread_text(&entries, 50), "node_modules 7.6 GB  ·  renders 5.4 GB  ·  +1 more");
    assert_eq!(spread_text(&entries, 31), "node_modules 7.6 GB  ·  +2 more");
    assert_eq!(spread_text(&entries, 30), "node_modules 7.6 GB");
    assert_eq!(spread_text(&entries, 15), "node_modules");
    assert_eq!(spread_text(&entries, 10), "node_modu…");
}

#[test]
fn wrap_breaks_between_words() {
    let plain = |lines: Vec<Vec<Span>>| -> Vec<String> { lines.into_iter().map(|l| l.into_iter().map(|(t, _)| t).collect()).collect() };
    let s = Style::default();
    assert_eq!(plain(wrap(&[("one two three four", s)], 9, 3)), ["one two", "three", "four"]);
    assert_eq!(plain(wrap(&[("one two three four", s)], 9, 2)), ["one two", "three…"]);
    assert_eq!(plain(wrap(&[("one twothree", s)], 8, 1)), ["one…"]);
    assert_eq!(plain(wrap(&[("onetwothree", s)], 8, 1)), ["onetwot…"]);
    assert_eq!(plain(wrap(&[("abcdefghij", s)], 4, 3)), ["abcd", "efgh", "ij"]);
    assert_eq!(plain(wrap(&[("unused", s), (" · not touched", s)], 20, 2)), ["unused · not touched"]);
    assert!(wrap(&[("text", s)], 0, 2).is_empty());
}

#[test]
fn progress_says_how_much_and_how_long_without_a_percent() {
    let gb = 1_000_000_000;
    let left = |secs: f64| Estimate { remaining: Duration::from_secs_f64(secs), fraction: 0.5 };
    let text =
        |measured, used, secs, estimate: Option<Estimate>| progress_text(measured, used, Duration::from_secs(secs), estimate.as_ref());
    // The words are core's, the same as the desktop's; tested there.
    assert_eq!(text(118 * gb, 214 * gb, 8, Some(left(44.0))), "measuring · 118 GB of about 214 GB · 8s · about 45s left");
    assert_eq!(text(230 * gb, 214 * gb, 62, None), "measuring · 230 GB · 1m 2s");

    // Shorter and shorter, each one different, down to the bare word.
    let lines = progress_lines(38 * gb, 214 * gb, Duration::from_secs(12), Some(&left(40.0)));
    assert_eq!(
        lines,
        [
            "measuring · 38 GB of about 214 GB · 12s · about 40s left",
            "measuring · 38 GB of about 214 GB · about 40s left",
            "measuring · 38 GB · about 40s left",
            "measuring · about 40s left",
            "measuring · 38 GB",
            "measuring",
        ]
    );
    let lines = progress_lines(38 * gb, 214 * gb, Duration::from_secs(12), None);
    assert_eq!(lines, ["measuring · 38 GB of about 214 GB · 12s", "measuring · 38 GB of about 214 GB", "measuring · 38 GB", "measuring"]);
    assert!(lines.iter().all(|l| !l.contains('%')));
}

#[test]
fn header_shows_progress_while_measuring() {
    let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
    let mut ui = Ui::default();
    settle(&mut app, Duration::from_millis(400));
    for (w, h) in [(118, 34), (80, 24)] {
        assert_eq!(app.scan.phase, Phase::Scanning);
        let screen = render(&mut app, &mut ui, w, h);
        let top = screen.lines().nth(1).unwrap();
        assert!(!top.contains('%'), "{top}");
        // The demo has a past scan to go by: the time left fits even at 80 columns.
        assert!(top.contains("measuring · ") && top.contains(" left"), "{w}x{h}: {top}");
        assert!(w < 118 || top.contains(" GB of about 431 GB · 0s · "), "{w}x{h}: {top}");
    }
}

#[test]
fn footer_offers_every_key() {
    let (mut app, mut ui) = demo();
    for (w, h) in [(130, 36), (108, 34), (80, 24)] {
        for pane in [Pane::Sidebar, Pane::List] {
            app.select(CategoryId::Documents, pane);
            let screen = render(&mut app, &mut ui, w, h);
            let footer = screen.lines().nth(h as usize - 2).unwrap();
            assert!(footer.contains("? keys"), "{w}x{h}: {footer}");
            assert!(footer.contains("q quit"), "{w}x{h}: {footer}");
        }
    }
    // A long note leaves room for "? keys".
    app.note = Some("x".repeat(200));
    let screen = render(&mut app, &mut ui, 80, 24);
    assert!(screen.lines().nth(22).unwrap().contains("? keys"));
}

#[test]
fn help_lists_every_key_and_closes() {
    let (mut app, mut ui) = demo();
    for (w, h) in [(108, 34), (80, 24), (80, 22)] {
        press(&mut app, KeyCode::Char('?'));
        assert!(app.help);
        let screen = render(&mut app, &mut ui, w, h);
        println!("{screen}");
        for (group, keys) in keys() {
            assert!(screen.contains(group), "{group}");
            for (key, what) in keys {
                let line = screen.lines().find(|l| l.contains(key) && l.contains(what));
                assert!(line.is_some(), "{key} {what} at {w}x{h}:\n{screen}");
            }
        }
        // A click anywhere closes it, through the one place left to click.
        assert_eq!(ui.hit(0, 0), Some(Hit::Cmd(Cmd::Help)));
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.help && !app.quit);
        assert!(!render(&mut app, &mut ui, w, h).contains("these keys"));
    }
}

#[test]
fn list_uses_the_height() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::Documents, Pane::List);
    settle(&mut app, Duration::from_millis(1500));

    // The safe-to-clear box sits right under the categories, not far below.
    let screen = render(&mut app, &mut ui, 108, 34);
    let row = |text: &str| screen.lines().position(|l| l.contains(text)).unwrap_or_else(|| panic!("no {text}:\n{screen}"));
    assert_eq!(row("safe to clear"), row("Recycle Bin") + 2, "{screen}");
    // With room to spare, folders other than the highlighted one show their culprits.
    let under: usize = screen.lines().filter(|l| l.contains("└ ")).count();
    assert!(under >= 2, "{screen}");

    // Too short for the whole list: it runs to the footer and says what is below.
    let screen = render(&mut app, &mut ui, 80, 24);
    let rows: Vec<&str> = screen.lines().collect();
    assert!(rows[21].contains("↓ ") && rows[21].contains(" more"), "{screen}");
    // Moving down keeps the highlighted item on screen.
    for _ in 0..6 {
        press(&mut app, KeyCode::Down);
    }
    let screen = render(&mut app, &mut ui, 80, 24);
    assert!(screen.lines().any(|l| l.contains("› ")), "{screen}");
}

#[test]
fn pretend_removals_say_so() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::Documents, Pane::List);
    app.remove_item();
    let screen = render(&mut app, &mut ui, 108, 34);
    assert!(screen.contains("del again to move 41.2 GB to the recycle bin (demo)"), "{screen}");
    assert!(!screen.to_lowercase().contains("pretend"));
    // Narrow, the words get shorter but the marker stays.
    let screen = render(&mut app, &mut ui, 80, 24);
    let line = screen.lines().find(|l| l.contains("del again")).unwrap_or_else(|| panic!("{screen}"));
    assert!(line.ends_with("(demo)") && !line.contains('…'), "{line}");

    app.select(CategoryId::Caches, Pane::Sidebar);
    crate::input::run(&mut app, Cmd::Clear);
    let screen = render(&mut app, &mut ui, 108, 34);
    assert!(screen.contains("c again to delete all 8.7 GB (demo)"), "{screen}");
    assert!(screen.contains("delete 8.7 GB? press again (demo)"), "{screen}");
}

#[test]
fn narrow_confirm_still_says_for_good() {
    let (mut app, mut ui) = demo();
    // The demo's files, but a real run: emptying the bin is permanent.
    app.opts.demo = false;
    app.select(CategoryId::Documents, Pane::Sidebar);
    app.confirm = Some(Confirm::Category(CategoryId::Trash));
    let screen = render(&mut app, &mut ui, 90, 30);
    let line = screen.lines().find(|l| l.contains("again")).unwrap_or_else(|| panic!("{screen}"));
    assert!(line.contains("for good"), "{screen}");
}

#[test]
fn highlighted_item_stays_on_screen() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::Documents, Pane::List);
    settle(&mut app, Duration::from_millis(1500));
    // The longest details: every item also says why it cannot be removed.
    app.layout.as_mut().unwrap().look_only = Some("another windows install · clean it up from that windows".into());
    for (w, h) in [(80, 22), (80, 24)] {
        for r in 0..app.entries().len() {
            app.row = r;
            let screen = render(&mut app, &mut ui, w, h);
            // Long names are cut at this width: their start is enough.
            let item: String = name(&app.entries()[r].path).chars().take(12).collect();
            assert!(screen.contains(&item), "{item} at {w}x{h}:\n{screen}");
            assert!(screen.lines().any(|l| l.contains("› ")), "{item} at {w}x{h}:\n{screen}");
            // And what can be done with it; with a few more rows, why it can't be removed.
            assert!(screen.contains("o show"), "{item} at {w}x{h}:\n{screen}");
            assert!(h < 24 || screen.contains("can't remove"), "{item} at {w}x{h}:\n{screen}");
        }
    }
}

#[test]
fn progress_never_covers_the_drives() {
    let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
    let mut ui = Ui::default();
    settle(&mut app, Duration::from_millis(400));
    assert_eq!(app.scan.phase, Phase::Scanning);
    app.drives = ('C'..='J').map(|letter| Drive::new(letter, "", "NTFS", DriveKind::Data)).collect();
    app.layout.as_mut().unwrap().look_only = Some("read-only drive".into());
    let screen = render(&mut app, &mut ui, 80, 22);
    let top = screen.lines().nth(1).unwrap();
    assert!(top.contains("J:") && top.contains("demo disk"), "{top}");
    // Everything before the markers' end is plain ASCII: bytes are columns.
    let end = top.find("look only").unwrap_or_else(|| panic!("{top}")) + "look only".len();
    let status = &top[end..];
    assert!(status.starts_with("  ") && status.trim_start().starts_with("measur"), "{top}");
}

/// The detail pane's rows as one line of words, for text that wraps.
fn detail_words(screen: &str, w: u16) -> String {
    squash(&detail(screen, w).join(" "))
}

/// Highlights the listed item with this name.
fn highlight(app: &mut App, wanted: &str) -> Item {
    let row = app.entries().iter().position(|i| name(&i.path) == wanted).unwrap_or_else(|| panic!("no {wanted}"));
    app.row = row;
    app.entries()[row].clone()
}

#[test]
fn installed_apps_say_why_once() {
    use spacehound_core::apps::{InstalledApp, InstalledApps, installed_refusal};
    use std::sync::Arc;
    let (mut app, mut ui) = demo();
    // The demo's files, but a real run: CapCut is installed in AppData.
    app.opts.demo = false;
    let local = Path::new(r"C:\Users\you\AppData\Local");
    let installed =
        Arc::new(InstalledApps::new(vec![InstalledApp { name: "CapCut".into(), folder: local.join(r"CapCut\Apps"), uninstall: None }]));
    app.apps = installed.clone();
    let without_apps = app.layout.clone();
    app.layout = app.layout.take().map(|l| l.with_apps(installed));
    let apps = &mut app.scan.items[CategoryId::Apps.index()];
    apps.push(Item { path: local.join("CapCut"), size: 6_500_000_000, dir: true });
    apps.sort_by_key(|i| std::cmp::Reverse(i.size));
    app.select(CategoryId::Apps, Pane::List);
    highlight(&mut app, "CapCut");
    // Its row is tagged as an app, not as Windows'.
    let row = |screen: &str| screen.lines().find(|l| l.contains("CapCut\\")).unwrap_or_default().to_string();

    let refusal = format!("can't remove: {}", installed_refusal().to_lowercase());
    for (w, h) in [(118, 34), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        assert!(detail_words(&screen, w).contains(&refusal), "{w}x{h}:\n{screen}");
        assert_eq!(screen.matches("installed app").count(), 1, "{w}x{h}:\n{screen}");
        assert!(!screen.contains("move to recycle bin"), "{w}x{h}:\n{screen}");
        assert!(row(&screen).contains(" app ") && !row(&screen).contains("system"), "{w}x{h}:\n{screen}");
    }

    // Refused for another reason, or not at all: the words under it say
    // what it is, once, the way the desktop's card does.
    app.layout = without_apps;
    for (w, h) in [(118, 34), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        let words = detail_words(&screen, w);
        assert!(words.contains("installed app · uninstall it in settings › apps or with its own uninstaller"), "{w}x{h}:\n{screen}");
        assert_eq!(screen.matches("installed app").count(), 1, "{w}x{h}:\n{screen}");
        assert!(row(&screen).contains(" app "), "{w}x{h}:\n{screen}");
    }
}

#[test]
fn program_folders_on_the_demo_pc_say_why_once() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::Apps, Pane::List);
    highlight(&mut app, "Steam");
    for (w, h) in [(118, 34), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        assert!(detail_words(&screen, w).contains("can't remove: installed program · uninstall it in settings › apps."), "{screen}");
        assert_eq!(screen.matches("installed program").count(), 1, "{w}x{h}:\n{screen}");
        assert!(!screen.contains("move to recycle bin"), "{w}x{h}:\n{screen}");
    }
    // The demo still offers what is yours.
    app.select(CategoryId::Documents, Pane::List);
    assert!(render(&mut app, &mut ui, 118, 34).contains("del move to recycle bin"));
}

#[test]
fn dates_say_what_they_are() {
    use spacehound_core::classify::{Usage, UsageKind};
    const DAY: i64 = 86_400_000;
    let (mut app, mut ui) = demo();
    app.select(CategoryId::Documents, Pane::List);
    let thesis = highlight(&mut app, "thesis");
    let row = |screen: &str| screen.lines().find(|l| l.contains("thesis\\")).unwrap_or_default().to_string();

    // A program inside was started three days ago: the label says so.
    app.usage.insert(thesis.path.clone(), Usage { at: now_ms() - 3 * DAY, kind: UsageKind::AppOpened });
    for (w, h) in [(118, 34), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        assert!(screen.contains("yours · app opened 3 days ago"), "{w}x{h}:\n{screen}");
        assert!(row(&screen).ends_with("3d"), "{w}x{h}:\n{screen}");
    }

    // Only the folder's own date, from 2 years ago: no date, and not unused.
    app.usage.insert(thesis.path.clone(), Usage { at: now_ms() - 800 * DAY, kind: UsageKind::FolderOnly });
    for (w, h) in [(118, 34), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        assert!(!row(&screen).ends_with("2y"), "{w}x{h}:\n{screen}");
        assert!(!screen.contains("unused ·") && !screen.contains("not touched"), "{w}x{h}:\n{screen}");
    }

    // The newest change inside was 2 years ago: that is telling.
    app.usage.insert(thesis.path, Usage { at: now_ms() - 800 * DAY, kind: UsageKind::Changed });
    let screen = render(&mut app, &mut ui, 118, 34);
    assert!(row(&screen).ends_with("2y"), "{screen}");
    assert!(screen.contains("probably unused · not touched in 2 years"), "{screen}");
}

/// The footer: the line above the last.
fn footer(screen: &str, h: u16) -> String {
    screen.lines().nth(h as usize - 2).unwrap_or_default().to_string()
}

#[test]
fn system_data_lists_its_parts_and_how_to_shrink_them() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::System, Pane::List);
    assert_eq!(app.pane, Pane::List, "the parts can be moved through");
    let parts = app.system_parts();
    let names: Vec<&str> = parts.iter().map(|p| p.name).collect();
    assert_eq!(names[..3], ["Not measured", "Previous Windows", "Hibernation file"]);
    assert_eq!(parts.last().unwrap().size, None);

    for (w, h) in [(118, 34), (80, 24)] {
        app.row = 0;
        app.scroll = 0;
        let screen = render(&mut app, &mut ui, w, h);
        println!("{screen}");
        let words = detail_words(&screen, w);
        assert!(words.contains("8 parts · and how to shrink each"), "{w}x{h}:\n{screen}");
        // Each part, with its size and the one-line way to shrink it.
        let row = screen.lines().find(|l| l.contains("Previous Windows")).unwrap_or_else(|| panic!("{screen}"));
        assert!(row.trim_end().ends_with("18.4 GB"), "{row}");
        assert!(w < 118 || words.contains("└ Storage Sense or Disk Cleanup › Previous Windows"), "{w}x{h}:\n{screen}");
        assert!(!footer(&screen, h).contains("del") && !footer(&screen, h).contains("m mark"), "{w}x{h}:\n{screen}");

        // The highlighted part says what it is, and how to shrink it, in full.
        app.row = 2;
        let screen = render(&mut app, &mut ui, w, h);
        let words = detail_words(&screen, w);
        // Short of room, how to shrink it comes first.
        assert!(
            words.contains(if w < 118 { "A copy of memory" } else { "A copy of memory, so the PC can hibernate and start fast." }),
            "{w}x{h}:\n{screen}"
        );
        assert!(
            words.contains("to shrink: If you never hibernate, turn it off with powercfg /h off in an administrator terminal."),
            "{w}x{h}:\n{screen}"
        );
        assert!(w < 118 || words.contains("o show in explorer"), "{w}x{h}:\n{screen}");

        // Sizes only administrators can read say so; the list scrolls to them.
        press(&mut app, KeyCode::End);
        let screen = render(&mut app, &mut ui, w, h);
        let row = screen.lines().find(|l| l.contains("Component store")).unwrap_or_else(|| panic!("{screen}"));
        assert!(row.trim_end().ends_with("unknown") && row.contains('›'), "{row}");
    }

    // Windows.old opens like a folder, and back lands on it again.
    app.row = 1;
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.stack.len(), 1);
    assert!(render(&mut app, &mut ui, 118, 34).contains("System data \\ Windows.old"));
    press(&mut app, KeyCode::Left);
    assert_eq!((app.stack.len(), app.row), (0, 1));
    // Nothing to remove here.
    press(&mut app, KeyCode::Delete);
    assert_eq!(app.note.as_deref(), Some("Windows manages System data · the label says how to shrink it."));
}

#[test]
fn system_data_opens_the_windows_tool_that_shrinks_a_part() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::System, Pane::List);
    let at = |app: &App, name: &str| app.system_parts().iter().position(|p| p.name == name).unwrap();
    // Previous Windows: Storage Sense or Disk Cleanup, as the desktop's card offers.
    app.row = at(&app, "Previous Windows");
    assert_eq!(app.tools(), [Tool::StorageSense, Tool::DiskCleanup]);
    let screen = render(&mut app, &mut ui, 118, 34);
    let words = detail_words(&screen, 118);
    assert!(words.contains("s open storage sense") && words.contains("n open disk cleanup"), "{screen}");
    assert!(footer(&screen, 34).contains("s storage sense"), "{screen}");
    press(&mut app, KeyCode::Char('s'));
    assert_eq!(app.note.as_deref(), Some("Demo: would open Storage Sense."));
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(app.note.as_deref(), Some("Demo: would open Disk Cleanup."));
    // The component store: Disk Cleanup only.
    app.row = at(&app, "Component store");
    assert_eq!(app.tools(), [Tool::DiskCleanup]);
    app.note = None;
    press(&mut app, KeyCode::Char('s'));
    assert_eq!(app.note, None, "Storage Sense does not shrink it");
    // A part no tool shrinks, and any other list: the keys do nothing.
    app.row = at(&app, "Hibernation file");
    assert!(app.tools().is_empty());
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(app.note, None);
    app.select(CategoryId::Apps, Pane::List);
    assert!(app.tools().is_empty());
}

#[test]
fn developer_lists_quick_wins_first() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::Developer, Pane::List);
    for (w, h) in [(118, 34), (80, 24)] {
        app.row = 0;
        app.scroll = 0;
        let screen = render(&mut app, &mut ui, w, h);
        println!("{screen}");
        let rows = detail(&screen, w);
        let header = rows.iter().find(|l| l.contains("quick wins")).unwrap_or_else(|| panic!("{screen}"));
        assert!(header.contains("quick wins · 17.8 GB in 5 project folders that rebuild") || w < 118, "{header}");
        // Biggest first, where each one is, and why it is safe.
        let first = screen.lines().find(|l| l.contains("› ")).unwrap_or_else(|| panic!("{screen}"));
        assert!(first.contains("node_modules\\") && first.contains("7.6 GB"), "{first}");
        assert!(w < 118 || first.contains("~\\Documents"), "{first}");
        assert!(detail_words(&screen, w).contains("rebuilds with npm install"), "{w}x{h}:\n{screen}");
    }

    // Then the virtual disks, which cannot be removed, then the other items.
    let screen = render(&mut app, &mut ui, 118, 40);
    let words = detail_words(&screen, 118);
    let at = |text: &str| words.find(text).unwrap_or_else(|| panic!("no {text}:\n{screen}"));
    assert!(at("quick wins") < at("wsl and docker disks"));
    assert!(at("wsl and docker disks") < at("Docker Desktop docker_dat"));
    assert!(at("Docker Desktop") < at("system 24.6 GB"));
    assert!(at("system 24.6 GB") < at("└ shrink: see README · it never shrinks on its own"));
    assert!(at("shrink: see README") < at("7 items"), "{screen}");
    // Moving down goes from the quick wins straight to the items, past the disks.
    for _ in 0..5 {
        press(&mut app, KeyCode::Down);
    }
    assert_eq!(name(&app.entries()[app.row].path), "Docker");
    for (w, h) in [(118, 34), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        let row = screen.lines().find(|l| l.contains("› ")).unwrap_or_else(|| panic!("{screen}"));
        assert!(row.contains("Docker\\"), "{w}x{h}:\n{screen}");
    }
}

#[test]
fn caches_go_by_their_names() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::Caches, Pane::List);
    for (w, h) in [(118, 34), (80, 24)] {
        app.row = 0;
        let screen = render(&mut app, &mut ui, w, h);
        let first = screen.lines().find(|l| l.contains("› ")).unwrap_or_else(|| panic!("{screen}"));
        assert!(first.contains("CapCut cache\\"), "{first}");
        assert!(!screen.contains("Cache\\  "), "a bare folder name:\n{screen}");
        assert!(detail_words(&screen, w).contains("del delete"), "{w}x{h}:\n{screen}");
    }
    // The breadcrumb too.
    press(&mut app, KeyCode::Enter);
    assert!(render(&mut app, &mut ui, 118, 34).contains("Caches \\ CapCut cache"));
}

#[test]
fn marked_items_go_together() {
    let (mut app, mut ui) = demo();
    let bin_before = app.scan.size(CategoryId::Trash);
    app.select(CategoryId::Documents, Pane::List);
    let iso = highlight(&mut app, "Win11_24H2_English_x64.iso");
    press(&mut app, KeyCode::Char('m'));
    assert!(app.is_marked(&iso.path));
    highlight(&mut app, "Archive.zip");
    press(&mut app, KeyCode::Char('m'));
    app.select(CategoryId::Caches, Pane::List);
    press(&mut app, KeyCode::Char('m'));
    assert_eq!(app.marked_total(), (3, 6_100_000_000 + 3_200_000_000 + 3_600_000_000));

    for (w, h) in [(118, 34), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        println!("{screen}");
        assert!(footer(&screen, h).starts_with("  3 marked · 12.9 GB · x remove marked"), "{w}x{h}:\n{screen}");
        let row = screen.lines().find(|l| l.contains("CapCut cache")).unwrap_or_else(|| panic!("{screen}"));
        assert!(row.contains("› ■ CapCut cache\\"), "{row}");
        // Narrow, the actions under it are cut before "m unmark"; ? lists the key.
        assert!(w < 118 || detail_words(&screen, w).contains("m unmark"), "{w}x{h}:\n{screen}");
    }

    // One press asks, saying how many go where; the marker survives narrow windows.
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(app.confirm, Some(Confirm::Marked));
    let screen = render(&mut app, &mut ui, 118, 34);
    assert!(footer(&screen, 34).contains("x again to remove 3 · 12.9 GB · 2 to the recycle bin, 1 deleted for good (demo)"), "{screen}");
    let screen = render(&mut app, &mut ui, 80, 24);
    let line = footer(&screen, 24);
    assert!(line.contains("x again") && line.contains("1 for good") && line.contains("(demo)") && !line.contains('…'), "{line}");

    // The second press removes them, one after another.
    press(&mut app, KeyCode::Char('x'));
    settle(&mut app, Duration::from_millis(100));
    assert!(footer(&render(&mut app, &mut ui, 118, 34), 34).contains("removing "), "says how far it got");
    let start = Instant::now();
    while app.batch.is_some() && start.elapsed() < Duration::from_secs(5) {
        settle(&mut app, Duration::from_millis(50));
    }
    assert!(app.marks.is_empty());
    assert_eq!(
        app.note.as_deref(),
        Some("Demo, nothing changed. Would have removed 3 (12.9 GB): 2 to the recycle bin, 1 deleted for good.")
    );
    assert!(
        app.scan
            .items(CategoryId::Caches)
            .iter()
            .all(|i| name(&i.path) != "Cache" || !i.path.starts_with(r"C:\Users\you\AppData\Local\CapCut"))
    );
    assert!(app.scan.items(CategoryId::Documents).iter().all(|i| i.path != iso.path));
    // The two moved are in the Recycle Bin, and the usage line says so.
    assert_eq!(app.scan.size(CategoryId::Trash), bin_before + 6_100_000_000 + 3_200_000_000);
    for (w, h) in [(118, 34), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        let usage = screen.lines().nth(3).unwrap();
        assert!(usage.contains("16.4 GB in the "), "{w}x{h}: {usage}");
        assert!(!footer(&screen, h).contains("marked"), "{w}x{h}:\n{screen}");
    }
}

#[test]
fn marking_refuses_what_cannot_go_and_what_is_marked_already() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::Documents, Pane::List);
    let code = highlight(&mut app, "code");
    press(&mut app, KeyCode::Char('m'));
    press(&mut app, KeyCode::Enter);
    settle(&mut app, Duration::from_millis(100));
    press(&mut app, KeyCode::Char('m'));
    assert_eq!(app.marks.len(), 1);
    assert!(app.note.as_deref().is_some_and(|n| n.ends_with("is inside code, which is marked already.")), "{:?}", app.note);
    // Marking a folder takes the marks inside it along.
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Char('m'));
    assert!(app.marks.is_empty(), "m again unmarks");
    press(&mut app, KeyCode::Enter);
    settle(&mut app, Duration::from_millis(100));
    press(&mut app, KeyCode::Char('m'));
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Char('m'));
    assert!(app.marks.len() == 1 && app.marks[0].item.path == code.path, "{:?}", app.marks);

    // Installed programs are not marked: they are uninstalled.
    app.select(CategoryId::Apps, Pane::List);
    highlight(&mut app, "Steam");
    press(&mut app, KeyCode::Char('m'));
    assert_eq!(app.marks.len(), 1);
    assert!(app.note.as_deref().is_some_and(|n| n.starts_with("Installed program")), "{:?}", app.note);
    let screen = render(&mut app, &mut ui, 118, 34);
    assert!(!footer(&screen, 34).contains("m mark") && !detail_words(&screen, 118).contains("m mark"), "{screen}");

    // Marks belong to one scan of one drive.
    app.set_drive(1);
    assert!(app.marks.is_empty());
    app.set_drive(0);
    app.select(CategoryId::Documents, Pane::List);
    highlight(&mut app, "code");
    press(&mut app, KeyCode::Char('m'));
    assert_eq!(app.marks.len(), 1);
    app.rescan();
    assert!(app.marks.is_empty());
}

#[test]
fn installed_programs_open_their_uninstaller_after_a_second_press() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::Apps, Pane::List);
    highlight(&mut app, "Steam");
    for (w, h) in [(118, 34), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        assert!(detail_words(&screen, w).contains("u uninstall"), "{w}x{h}:\n{screen}");
        assert!(footer(&screen, h).contains("u uninstall") || w < 118, "{w}x{h}:\n{screen}");
    }
    press(&mut app, KeyCode::Char('u'));
    assert_eq!(app.confirm, Some(Confirm::Uninstall(app.entries()[app.row].path.clone())));
    for (w, h) in [(118, 34), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        assert!(screen.contains("u again to open Settings › Apps (demo)"), "{w}x{h}:\n{screen}");
    }
    press(&mut app, KeyCode::Char('u'));
    assert_eq!(app.note.as_deref(), Some("Demo: would open Settings › Apps."));
    assert!(app.confirm.is_none());

    // Your own files have no uninstaller.
    app.select(CategoryId::Documents, Pane::List);
    assert!(!render(&mut app, &mut ui, 118, 34).contains("u uninstall"));
    press(&mut app, KeyCode::Char('u'));
    assert!(app.confirm.is_none());
}

#[test]
fn unreadable_folders_offer_to_start_as_administrator() {
    let (mut app, mut ui) = demo();
    app.elevated = false;
    app.scan.blocked = vec![PathBuf::from(r"C:\Users\guest"), PathBuf::from(r"C:\Windows\CSC")];
    for (w, h) in [(118, 34), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        let top = screen.lines().nth(1).unwrap();
        assert!(top.contains("a to run as administrator"), "{w}x{h}: {top}");
        assert!(footer(&screen, h).contains("a admin") || w < 118, "{w}x{h}:\n{screen}");
    }
    press(&mut app, KeyCode::Char('a'));
    let top = render(&mut app, &mut ui, 118, 34).lines().nth(1).unwrap().to_string();
    assert!(top.contains("a again to start as administrator (demo)"), "{top}");
    press(&mut app, KeyCode::Char('a'));
    assert_eq!(app.note.as_deref(), Some("Demo: would start again as administrator."));
    assert!(!app.quit);

    // Already administrator: nothing to offer.
    app.elevated = true;
    let top = render(&mut app, &mut ui, 118, 34).lines().nth(1).unwrap().to_string();
    assert!(top.contains("2 folders unreadable · run as administrator to include them"), "{top}");
    press(&mut app, KeyCode::Char('a'));
    assert!(app.confirm.is_none());
}

#[test]
fn help_shows_the_new_keys() {
    let keys: Vec<&str> = keys().iter().flat_map(|(_, keys)| keys.iter().map(|(key, _)| *key)).collect();
    for key in ["m", "x", "u", "a", "/", "s", "t"] {
        assert!(keys.contains(&key), "{key}");
    }
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c));
    }
}

fn names(app: &App) -> Vec<String> {
    app.entries().iter().map(|i| app.display_name(&i.path)).collect()
}

/// The line above the list.
fn header(screen: &str, w: u16) -> String {
    detail(screen, w).into_iter().find(|l| l.contains(" items") || l.contains(" item ")).unwrap_or_default()
}

#[test]
fn slash_searches_the_list_by_name() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::Documents, Pane::Sidebar);
    let total = app.entries().len();
    press(&mut app, KeyCode::Char('/'));
    assert!(app.searching && app.pane == Pane::List);
    // Every letter goes into the search, q and ? included: none quits or opens the keys.
    type_text(&mut app, "q?");
    assert_eq!(app.search, "q?");
    assert!(!app.quit && !app.help);
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Backspace);
    type_text(&mut app, "ZIP");
    assert_eq!(names(&app), ["Archive.zip"], "any case");
    for (w, h) in [(118, 34), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        assert!(header(&screen, w).contains(&format!("/ ZIP_ · 1 of {total} items")), "{w}x{h}:\n{screen}");
        assert!(footer(&screen, h).contains("enter keep this search") && !footer(&screen, h).contains("q quit"), "{w}x{h}:\n{screen}");
    }

    // Enter keeps it and gives the keys back; Esc empties it.
    press(&mut app, KeyCode::Enter);
    assert!(!app.searching && app.search == "ZIP");
    let screen = render(&mut app, &mut ui, 118, 34);
    assert!(header(&screen, 118).contains(&format!("/ ZIP · 1 of {total} items · by size")), "{screen}");
    assert!(footer(&screen, 34).contains("q quit"), "{screen}");
    press(&mut app, KeyCode::Esc);
    assert!(app.search.is_empty() && app.pane == Pane::List, "esc clears before it goes back");
    assert_eq!(app.entries().len(), total);

    // Nothing matches: the list says so, and how to get it back.
    press(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "zzz");
    let screen = render(&mut app, &mut ui, 118, 34);
    assert!(screen.contains("no name here contains zzz · esc clears the search"), "{screen}");
    press(&mut app, KeyCode::Esc);
    assert!(!app.searching && app.search.is_empty());

    // A search is for the list it was typed in: opening a folder forgets it.
    press(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "code");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.stack.len(), 1);
    assert!(app.search.is_empty() && !app.searching);
}

#[test]
fn s_sorts_the_list_and_t_shows_one_type() {
    let (mut app, mut ui) = demo();
    app.select(CategoryId::Documents, Pane::List);
    settle(&mut app, Duration::from_millis(300));
    let by_size = names(&app);
    assert!(header(&render(&mut app, &mut ui, 118, 34), 118).contains(" items · by size"));

    // By last used: untouched longest first, undated last.
    press(&mut app, KeyCode::Char('s'));
    assert_eq!(app.sort, crate::app::Sort::LastUsed);
    let dates: Vec<i64> =
        app.entries().iter().map(|i| app.usage.get(&i.path).filter(|u| u.kind.telling()).map_or(i64::MAX, |u| u.at)).collect();
    assert!(dates.windows(2).all(|d| d[0] <= d[1]) && dates[0] < i64::MAX, "{dates:?}");
    assert!(header(&render(&mut app, &mut ui, 118, 34), 118).contains(" items · by last used"));

    // By name, A to Z, still on the item that was highlighted.
    app.row = 2;
    let highlighted = names(&app)[2].clone();
    press(&mut app, KeyCode::Char('s'));
    assert_eq!(app.sort, crate::app::Sort::Name);
    let mut sorted = by_size.clone();
    sorted.sort_by_key(|n| n.to_lowercase());
    assert_eq!(names(&app), sorted);
    assert_eq!(names(&app)[app.row], highlighted);
    assert!(header(&render(&mut app, &mut ui, 118, 34), 118).contains(" items · by name"));
    press(&mut app, KeyCode::Char('s'));
    assert_eq!(names(&app), by_size, "and back to biggest first");

    // One type at a time, said in the header.
    press(&mut app, KeyCode::Char('t'));
    assert!(app.entries().is_empty(), "no videos in Documents: {:?}", names(&app));
    let screen = render(&mut app, &mut ui, 118, 34);
    assert!(screen.contains("no videos here · t to show other types"), "{screen}");
    press(&mut app, KeyCode::Char('t'));
    assert_eq!(names(&app), ["Archive.zip"]);
    assert!(header(&render(&mut app, &mut ui, 118, 34), 118).contains("1 item · archives · by size"));
    press(&mut app, KeyCode::Char('t'));
    assert_eq!(names(&app), ["VSCodeUserSetup-x64-1.96.0.exe"]);
    press(&mut app, KeyCode::Char('t'));
    assert_eq!(names(&app), ["Win11_24H2_English_x64.iso"]);
    press(&mut app, KeyCode::Char('t'));
    assert!(!app.entries().is_empty() && app.entries().iter().all(|i| i.dir));
    press(&mut app, KeyCode::Char('t'));
    assert_eq!(names(&app), by_size);

    // System data's parts keep their order: there s opens Storage Sense.
    app.select(CategoryId::System, Pane::List);
    press(&mut app, KeyCode::Char('t'));
    assert_eq!(app.item_type, ItemType::All);
    assert!(!footer(&render(&mut app, &mut ui, 130, 34), 34).contains("s sort"));
}

#[test]
fn developer_keeps_its_quick_wins_first_in_any_order() {
    let (mut app, _) = demo();
    app.select(CategoryId::Developer, Pane::List);
    let wins = app.wins.len();
    assert!(wins > 1);
    for _ in 0..2 {
        press(&mut app, KeyCode::Char('s'));
        let entries = app.entries();
        assert!(entries[..wins].iter().all(|i| app.is_win(&i.path)), "{:?}", app.sort);
        assert!(entries[wins..].iter().all(|i| !app.is_win(&i.path)), "{:?}", app.sort);
    }
}

#[test]
fn saved_results_show_at_once_and_nothing_goes_until_they_are_fresh() {
    use crate::app::refreshing;
    use spacehound_core::browse::Culprit;
    use spacehound_core::saved::SavedScan;
    const HOUR: i64 = 3_600_000;
    let (done, _) = demo();
    let mut last_time = done.scan.clone();
    // Last time, Documents held 1 GB more.
    last_time.sizes[CategoryId::Documents.index()] += 1_000_000_000;
    let mut saved = SavedScan::new(&last_time, 'C', now_ms() - 2 * HOUR - 60_000);
    let code = done.scan.items(CategoryId::Documents).iter().find(|i| name(&i.path) == "code").cloned().unwrap();
    let culprit = Culprit { chain: vec![Item { path: code.path.join("shop"), size: code.size / 2, dir: true }], top: vec![] };
    saved.culprits.push((code.path.clone(), culprit.clone()));

    // A start: the fresh scan has only begun, the saved one is drawn at once.
    let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
    let mut ui = Ui::default();
    app.show_saved(saved.clone());
    settle(&mut app, Duration::from_millis(200));
    assert!(app.saved.is_some(), "the demo scan takes longer than this");
    assert_eq!(app.scan.sizes, last_time.sizes, "the saved sizes stay until the fresh ones are complete");
    assert!(matches!(app.culprits.get(&code.path), Some(CulpritState::Done(c)) if *c == culprit));
    for (w, h) in [(130, 36), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        let top = screen.lines().nth(1).unwrap();
        assert!(top.contains("results from 2 hours ago · refreshing"), "{w}x{h}: {top}");
        assert!(w < 130 || screen.contains("15.8 GB safe to clear") && screen.contains("clear once refreshed"), "{w}x{h}:\n{screen}");
    }

    // Nothing is removed, marked or cleared by sizes that may be old.
    app.select(CategoryId::Documents, Pane::List);
    let row = app.entries().iter().position(|i| i.path == code.path).unwrap();
    app.row = row;
    press(&mut app, KeyCode::Delete);
    assert_eq!((app.confirm.clone(), app.note.as_deref()), (None, Some(refreshing())));
    press(&mut app, KeyCode::Char('m'));
    assert!(app.marks.is_empty());
    let screen = render(&mut app, &mut ui, 118, 34);
    assert!(detail_words(&screen, 118).contains("can't remove: still refreshing · these results are from an earlier scan."), "{screen}");
    assert!(!screen.contains("del move to recycle bin"), "{screen}");
    app.select(CategoryId::Caches, Pane::Sidebar);
    app.note = None;
    press(&mut app, KeyCode::Char('c'));
    assert_eq!((app.confirm.clone(), app.note.as_deref()), (None, Some(refreshing())));

    // The fresh scan is in: its sizes, and removing works again.
    let start = Instant::now();
    while app.saved.is_some() && start.elapsed() < Duration::from_secs(10) {
        settle(&mut app, Duration::from_millis(50));
    }
    assert!(app.saved.is_none() && app.settled());
    assert_eq!(app.scan.sizes, done.scan.sizes);
    assert!(!render(&mut app, &mut ui, 118, 34).contains("refreshing"));
    app.select(CategoryId::Documents, Pane::List);
    highlight(&mut app, "thesis");
    press(&mut app, KeyCode::Delete);
    assert!(matches!(app.confirm, Some(Confirm::Item(_))));
}

/// The colours of the view as drawn.
fn render_buffer(app: &mut App, ui: &mut Ui, w: u16, h: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    for _ in 0..60 {
        ui.meter.step(app);
    }
    terminal.draw(|f| draw(f, app, ui)).unwrap();
    terminal.backend().buffer().clone()
}

fn luma(color: Color) -> f64 {
    let Color::Rgb(r, g, b) = color else { panic!("{color:?}") };
    0.2126 * r as f64 + 0.7152 * g as f64 + 0.0722 * b as f64
}

#[test]
fn a_light_background_turns_the_colors_around() {
    assert_eq!(for_light(BG), Color::Rgb(255, 255, 255));
    assert_eq!(for_light(Color::Reset), Color::Reset);
    // Text stays in the same order of strength, now dark on white.
    let text = [FG, BRIGHT, MUTED, FAINT].map(|c| luma(for_light(c)));
    assert!(text.windows(2).all(|t| t[0] < t[1]) && text[0] < 30.0 && text[3] < 200.0, "{text:?}");
    // Colours keep their hue, darker: green stays green.
    let Color::Rgb(r, g, b) = for_light(GREEN) else { unreachable!() };
    assert!(g > r && g > b && luma(Color::Rgb(r, g, b)) < luma(GREEN), "{r} {g} {b}");
    // A dimmed shade is paler than the full colour, as it is darker on black.
    assert!(luma(for_light(meter::shade((59, 130, 246), 0.3))) > luma(for_light(Color::Rgb(59, 130, 246))));

    let (mut app, mut ui) = demo();
    let dark = render_buffer(&mut app, &mut ui, 118, 34);
    ui.light = true;
    let light = render_buffer(&mut app, &mut ui, 118, 34);
    assert_eq!(dark[(0, 0)].bg, BG);
    assert_eq!(light[(0, 0)].bg, Color::Rgb(255, 255, 255));
    // "spacehound", top left: dark on white, the same words.
    assert_eq!(light[(2, 1)].symbol(), "s");
    assert!(luma(light[(2, 1)].fg) < 30.0, "{:?}", light[(2, 1)].fg);
    for (a, b) in dark.content.iter().zip(&light.content) {
        assert_eq!(a.symbol(), b.symbol());
    }
    // The meter's white glints are left out rather than turned into dark specks.
    let dots: Vec<(u16, u16)> =
        (0..118).flat_map(|x| (5..8).map(move |y| (x, y))).filter(|at| light[*at].symbol() == console::dot()).collect();
    assert!(dots.len() > 100 && dots.iter().all(|at| dark[*at].symbol() == console::dot()));
    assert!(dots.iter().any(|at| dark[*at].fg == Color::Rgb(235, 235, 235)), "the dark meter has glints");
    let darkest = dots.iter().map(|at| luma(light[*at].fg)).fold(f64::MAX, f64::min);
    assert!(darkest > 25.0, "{darkest}");
}

#[test]
fn q_quits_when_the_window_is_too_small_for_the_keys() {
    let (mut app, mut ui) = demo();
    press(&mut app, KeyCode::Char('?'));
    assert!(app.help);
    assert!(render(&mut app, &mut ui, 60, 15).contains("make this window bigger"));
    assert!(!app.help);
    press(&mut app, KeyCode::Char('q'));
    assert!(app.quit);
}

#[test]
fn b_lists_the_largest_files_of_the_drive() {
    let (mut app, mut ui) = demo();
    crate::input::key(&mut app, KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
    for (w, h) in [(120, 36), (80, 24)] {
        let screen = render(&mut app, &mut ui, w, h);
        assert!(screen.contains("Largest files"), "{screen}");
        assert!(screen.contains("docker_data.vhdx"), "{screen}");
    }
}

#[test]
fn says_what_grew_as_far_as_it_fits() {
    let (mut app, mut ui) = demo();
    assert!(render(&mut app, &mut ui, 200, 40).contains("12.4 GB more used than 23 days ago · Developer +8.1 GB"));
    let screen = render(&mut app, &mut ui, 160, 40);
    assert!(screen.contains("12.4 GB more used than 23 days ago"), "{screen}");
    app.select(CategoryId::Videos, Pane::List);
    let row = app.entries().iter().position(|i| i.path.ends_with(r"C:\Users\you\Videos\Captures")).unwrap();
    app.set_row(row);
    let screen = render(&mut app, &mut ui, 160, 40);
    assert!(screen.contains("4.3 GB more than 23 days ago"), "{screen}");
}
