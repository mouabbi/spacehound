//! spacehound: see what is filling your Windows disk, find the culprit, and
//! clear what is safe to clear, from the terminal.

mod app;
mod console;
mod input;
mod launch;
mod meter;
mod plain;
mod ui;

use std::io::{IsTerminal, stdout};
use std::time::Duration;

use ratatui::crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::SetTitle;

use app::{App, Options};

const HELP: &str = "spacehound: see what is filling your disk, find the culprit, and clear what is safe to clear.

Usage: spacehound [options]

  (no options)   Open the interactive view; ? there lists every key.
  --dry-run      Interactive view, but clearing only pretends: nothing is deleted.
  --demo         Interactive view on a made-up PC. Reads and deletes nothing.
  --plain        Print a text summary and exit. Deletes nothing.
  --json         Print the summary as JSON and exit. Deletes nothing.
  --drives       List the drives and exit.
  --drive <d>    Start on drive <d>: its number from --drives, its letter
                 (D or D:), its label, or any path on it.
  -h, --help     Show this help.
  -V, --version  Show the version.
";

/// The value given with --drive, as `--drive x` or `--drive=x`.
fn drive_arg(args: &[String]) -> Option<String> {
    args.iter().enumerate().find_map(
        |(i, a)| {
            if a == "--drive" { args.get(i + 1).cloned() } else { a.strip_prefix("--drive=").map(str::to_string) }
        },
    )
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

    if has("-h") || has("--help") {
        print!("{HELP}");
        return Some(0);
    }
    if has("-V") || has("--version") {
        println!("spacehound {}", env!("CARGO_PKG_VERSION"));
        return Some(0);
    }
    let known = ["--dry-run", "--demo", "--plain", "--json", "--drives", "--drive"];
    let mut skip_next = false;
    for arg in args {
        if std::mem::take(&mut skip_next) {
            continue;
        }
        if arg == "--drive" {
            skip_next = true;
        } else if !known.contains(&arg.as_str()) && !arg.starts_with("--drive=") {
            eprintln!("spacehound: unknown option {arg}\n\n{HELP}");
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
        eprintln!("spacehound: the interactive view needs a terminal; use --plain or --json for scripts");
        return Some(1);
    }
    if let Err(error) = interactive(opts) {
        eprintln!("spacehound: {error}");
        return Some(1);
    }
    None
}

fn interactive(opts: Options) -> std::io::Result<()> {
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
    let mut ui = ui::Ui::default();

    let result = (|| -> std::io::Result<()> {
        loop {
            app.tick();
            ui.meter.step(&app);
            terminal.draw(|frame| ui::draw(frame, &mut app, &mut ui))?;
            if app.quit {
                return Ok(());
            }
            if event::poll(Duration::from_millis(33))? {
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
