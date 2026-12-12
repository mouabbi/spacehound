//! spacehound: see what is filling your Windows disk, find the culprit, and
//! clear what is safe to clear, from the terminal.

mod app;
mod console;
mod input;
mod meter;
mod plain;
mod ui;

use std::io::{IsTerminal, stdout};
use std::time::{Duration, Instant};

/// Time between frames while something on screen moves.
const FRAME: Duration = Duration::from_millis(33);
/// How long to wait for a key when nothing moves.
const IDLE_WAIT: Duration = Duration::from_millis(250);
/// The longest the screen goes without being drawn again.
const HEARTBEAT: Duration = Duration::from_secs(1);

use ratatui::crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::SetTitle;

use app::{App, Options};

use spacehound_core::i18n::{self, Lang};
use spacehound_core::t;

/// The help, in the language chosen: each option and what it does, the
/// words lined up in one column.
fn help() -> String {
    let options = [
        (t!("help.no_options"), t!("help.interactive")),
        ("--dry-run", t!("help.dry_run")),
        ("--demo", t!("help.demo")),
        ("--light", t!("help.light")),
        ("--plain", t!("help.plain")),
        ("--json", t!("help.json")),
        ("--drives", t!("help.drives")),
        ("--drive <d>", t!("help.drive")),
        ("--lang <en|fr>", t!("help.lang")),
        ("-h, --help", t!("help.help")),
        ("-V, --version", t!("help.version")),
    ];
    let width = options.iter().map(|(flag, _)| flag.chars().count()).max().unwrap_or(0);
    let mut text = format!("{}\n\n{}\n\n", t!("help.about"), t!("help.usage"));
    for (flag, words) in options {
        let mut lines = words.lines();
        text += &format!("  {flag:<width$}  {}\n", lines.next().unwrap_or(""));
        for more in lines {
            text += &format!("  {:width$}  {more}\n", "");
        }
    }
    text
}

/// The value given with an option, as `--name x` or `--name=x`.
fn value_of(args: &[String], name: &str) -> Option<String> {
    let joined = format!("{name}=");
    args.iter()
        .enumerate()
        .find_map(|(i, a)| if a == name { args.get(i + 1).cloned() } else { a.strip_prefix(&joined).map(str::to_string) })
}

/// The language to speak: --lang when given, else the one Windows uses.
fn language(args: &[String]) -> Result<Lang, String> {
    match value_of(args, "--lang") {
        Some(id) => Lang::parse(&id).ok_or_else(|| t!("cli.unknown_lang", lang = id)),
        None => Ok(Lang::system()),
    }
}

/// The value given with --drive, as `--drive x` or `--drive=x`.
fn drive_arg(args: &[String]) -> Option<String> {
    value_of(args, "--drive")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Something was printed, or went wrong: keep a console opened by a double-click on screen.
    if let Some(code) = run(&args) {
        console::hold();
        if code != 0 {
            std::process::exit(code);
        }
    }
}

/// Does what the arguments ask. None once the interactive view is closed,
/// else the exit code after printing something.
fn run(args: &[String]) -> Option<i32> {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    match language(args) {
        Ok(lang) => i18n::set(lang),
        Err(error) => {
            eprintln!("spacehound: {error}");
            return Some(2);
        }
    }

    if has("-h") || has("--help") {
        print!("{}", help());
        return Some(0);
    }
    if has("-V") || has("--version") {
        println!("spacehound {}", env!("CARGO_PKG_VERSION"));
        return Some(0);
    }
    let known = ["--dry-run", "--demo", "--light", "--plain", "--json", "--drives", "--drive", "--lang"];
    let mut skip_next = false;
    for arg in args {
        if std::mem::take(&mut skip_next) {
            continue;
        }
        if arg == "--drive" || arg == "--lang" {
            skip_next = true;
        } else if !known.contains(&arg.as_str()) && !arg.starts_with("--drive=") && !arg.starts_with("--lang=") {
            eprintln!("spacehound: {}\n\n{}", t!("cli.unknown_option", arg = arg), help());
            return Some(2);
        }
    }

    let opts = Options { demo: has("--demo"), dry_run: has("--dry-run"), drive: drive_arg(args) };

    if has("--plain") || has("--json") || has("--drives") {
        if let Err(error) = plain::run(&opts, has("--json"), has("--drives")) {
            eprintln!("spacehound: {error}");
            return Some(1);
        }
        return Some(0);
    }

    if !stdout().is_terminal() {
        eprintln!("spacehound: {}", t!("cli.needs_terminal"));
        return Some(1);
    }
    let light = has("--light") || console::light_background();
    if let Err(error) = interactive(opts, light) {
        eprintln!("spacehound: {error}");
        return Some(1);
    }
    None
}

fn interactive(opts: Options, light: bool) -> std::io::Result<()> {
    console::pick_glyphs();
    // A crash prints its message once the terminal is restored; keep it readable.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report(info);
        if std::thread::current().name() == Some("main") {
            console::hold();
        }
    }));
    let mut terminal = match ratatui::try_init() {
        Ok(terminal) => terminal,
        Err(error) => {
            ratatui::restore();
            return Err(error);
        }
    };
    let _ = execute!(stdout(), EnableMouseCapture, SetTitle("spacehound"));
    let mut app = App::new(opts);
    let mut ui = ui::Ui { light, ..ui::Ui::default() };

    let result = (|| -> std::io::Result<()> {
        // Drawn ~30 times a second while something moves; when nothing does,
        // only after a key, a click, a resize or a change, and once a second
        // for times on screen ("12s", "a moment ago"). Idle, it costs nothing.
        let mut dirty = true;
        let mut drawn = Instant::now();
        loop {
            dirty |= app.tick();
            let moving = app.lively() || !ui.meter.settled(&app);
            if moving {
                ui.meter.step(&app);
            }
            if dirty || moving || drawn.elapsed() >= HEARTBEAT {
                terminal.draw(|frame| ui::draw(frame, &mut app, &mut ui))?;
                drawn = Instant::now();
                dirty = false;
            }
            if app.quit {
                return Ok(());
            }
            if event::poll(if moving { FRAME } else { IDLE_WAIT })? {
                dirty = true;
                loop {
                    match event::read()? {
                        // Windows reports key releases too; act on presses only.
                        Event::Key(key) if key.kind != KeyEventKind::Release => input::key(&mut app, key),
                        Event::Mouse(mouse) => input::mouse(&mut app, &ui, mouse),
                        _ => {}
                    }
                    if app.quit || !event::poll(Duration::ZERO)? {
                        break;
                    }
                }
            }
        }
    })();

    app.stop();
    let _ = execute!(stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn picks_the_language_from_the_command_line() {
        assert_eq!(language(&args(&["--lang", "fr"])), Ok(Lang::Fr));
        assert_eq!(language(&args(&["--demo", "--lang=en"])), Ok(Lang::En));
        assert_eq!(language(&args(&["--lang", "FR-ca"])), Ok(Lang::Fr));
        assert!(language(&args(&["--lang", "de"])).is_err());
        assert_eq!(language(&args(&["--demo"])), Ok(Lang::system()));
        assert_eq!(drive_arg(&args(&["--lang", "fr", "--drive", "D"])).as_deref(), Some("D"));
    }

    #[test]
    fn the_help_lines_up_in_both_languages() {
        for lang in Lang::ALL {
            let text = i18n::scoped(lang, help);
            // Every description starts in the same column, continuation lines too.
            // "--lang <en|fr>" is the longest option: descriptions start two spaces after it.
            let column = 2 + "--lang <en|fr>".len() + 2;
            let rows: Vec<Vec<char>> = text.lines().filter(|l| l.starts_with("  ")).map(|l| l.chars().collect()).collect();
            assert!(rows.len() > 11, "{text}");
            for row in rows {
                assert!(row[column - 2..column] == [' ', ' '] && row[column] != ' ', "{lang:?}: {}", row.iter().collect::<String>());
            }
            assert!(text.contains("--lang <en|fr>") && text.lines().all(|l| l.chars().count() <= 100), "{text}");
        }
        assert!(i18n::scoped(Lang::Fr, help).contains("Affiche cette aide."));
    }
}
