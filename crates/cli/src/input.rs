//! Keys and mouse. Both turn into the same commands, so every key has a
//! clickable twin on screen.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use spacehound_core::categories::CategoryId;

use crate::app::{App, Pane, Tool};
use crate::ui::{Hit, Ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Open,
    Back,
    Tab,
    Culprit,
    Filter,
    /// The largest files of the drive, or back to the category.
    Largest,
    Reveal,
    Remove,
    Mark,
    RemoveMarked,
    /// Always keep the highlighted item, or stop keeping it.
    Keep,
    Uninstall,
    /// Opens Storage Sense or Disk Cleanup for the highlighted part of System data.
    Tool(Tool),
    Admin,
    Clear,
    Press(CategoryId),
    NextDrive,
    PrevDrive,
    Drive(usize),
    Rescan,
    /// Opens the search line.
    Search,
    /// Closes the search line, keeping its filter.
    CloseSearch,
    /// Empties the search: the whole list again.
    ClearSearch,
    /// The next order of the list.
    Sort,
    /// The next type of item to show.
    Type,
    Help,
    Quit,
}

pub fn run(app: &mut App, cmd: Cmd) {
    match cmd {
        Cmd::Quit => app.quit = true,
        Cmd::Help => app.help = !app.help,
        Cmd::Rescan => app.rescan(),
        Cmd::Filter => app.toggle_junk_only(),
        Cmd::Largest => app.toggle_largest(),
        Cmd::Search => app.open_search(),
        Cmd::CloseSearch => app.close_search(),
        Cmd::ClearSearch => app.clear_search(),
        Cmd::Sort => app.cycle_sort(),
        Cmd::Type => app.cycle_type(),
        Cmd::NextDrive => app.next_drive(1),
        Cmd::PrevDrive => app.next_drive(-1),
        Cmd::Drive(index) => {
            if index < app.drives.len() {
                app.set_drive(index);
            }
        }
        Cmd::Press(id) => app.press(id),
        Cmd::RemoveMarked => app.remove_marked(),
        Cmd::Admin => app.run_as_admin(),
        _ if app.pane == Pane::Sidebar => sidebar(app, cmd),
        _ => list(app, cmd),
    }
}

/// Keys while the category list on the left has focus.
fn sidebar(app: &mut App, cmd: Cmd) {
    match cmd {
        Cmd::Up => app.move_category(-1),
        Cmd::Down => app.move_category(1),
        Cmd::Open | Cmd::Tab => app.set_pane(Pane::List),
        Cmd::Clear => {
            // While refreshing, press says why it waits.
            if !app.largest && app.worth_clearing(app.selected) {
                app.press(app.selected);
            } else if let Some(id) = app.suggestion() {
                app.press(id);
            }
        }
        _ => {}
    }
}

/// Keys while the list on the right has focus.
fn list(app: &mut App, cmd: Cmd) {
    match cmd {
        Cmd::Up => app.move_row(-1),
        Cmd::Down => app.move_row(1),
        Cmd::PageUp => app.move_row(-10),
        Cmd::PageDown => app.move_row(10),
        Cmd::Home => app.move_row(-100_000),
        Cmd::End => app.move_row(100_000),
        Cmd::Open => app.open(),
        Cmd::Back => app.back(),
        Cmd::Tab => app.set_pane(Pane::Sidebar),
        Cmd::Culprit => app.go_to_culprit(),
        Cmd::Reveal => app.reveal(),
        Cmd::Remove => app.remove_item(),
        Cmd::Mark => app.toggle_mark(),
        Cmd::Keep => app.toggle_keep(),
        Cmd::Uninstall => app.uninstall(),
        Cmd::Tool(tool) => app.open_tool(tool),
        Cmd::Clear if app.stack.is_empty() && !app.largest && app.worth_clearing(app.selected) => app.press(app.selected),
        _ => {}
    }
}

pub fn key(app: &mut App, event: KeyEvent) {
    let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
    let alt = event.modifiers.contains(KeyModifiers::ALT);
    if ctrl && !alt && matches!(event.code, KeyCode::Char('c') | KeyCode::Char('C')) {
        return run(app, Cmd::Quit);
    }
    // AltGr arrives as Ctrl+Alt: on a French or German keyboard it types \ @ and others into a search.
    if app.searching && !app.help && (ctrl == alt) {
        return search_key(app, event.code);
    }
    if ctrl || alt {
        return;
    }
    // The list of keys covers the view: ?, q and Esc close it, nothing else acts.
    if app.help {
        if matches!(event.code, KeyCode::Char('?') | KeyCode::Char('q') | KeyCode::Esc) {
            app.help = false;
        }
        return;
    }
    let cmd = match event.code {
        KeyCode::Char('q') => Cmd::Quit,
        KeyCode::Char('r') => Cmd::Rescan,
        KeyCode::Char('f') => Cmd::Filter,
        KeyCode::Char('b') => Cmd::Largest,
        KeyCode::Char('/') => Cmd::Search,
        // In System data's parts, s opens Storage Sense, which shrinks some of them; they have no order to change.
        KeyCode::Char('s') if app.system_view() => Cmd::Tool(Tool::StorageSense),
        KeyCode::Char('s') => Cmd::Sort,
        KeyCode::Char('t') => Cmd::Type,
        // Esc empties a search before it goes back.
        KeyCode::Esc if !app.search.is_empty() => Cmd::ClearSearch,
        KeyCode::Char('v') => Cmd::NextDrive,
        KeyCode::Char('V') => Cmd::PrevDrive,
        KeyCode::Char(d @ '1'..='9') => Cmd::Drive(d as usize - '1' as usize),
        KeyCode::Up | KeyCode::Char('k') => Cmd::Up,
        KeyCode::Down | KeyCode::Char('j') => Cmd::Down,
        KeyCode::Right | KeyCode::Char('l') | KeyCode::Enter => Cmd::Open,
        KeyCode::Left | KeyCode::Char('h') | KeyCode::Esc => Cmd::Back,
        KeyCode::Tab | KeyCode::BackTab => Cmd::Tab,
        KeyCode::PageUp => Cmd::PageUp,
        KeyCode::PageDown => Cmd::PageDown,
        KeyCode::Home => Cmd::Home,
        KeyCode::End => Cmd::End,
        KeyCode::Char('g') => Cmd::Culprit,
        KeyCode::Char('o') | KeyCode::Char(' ') => Cmd::Reveal,
        KeyCode::Backspace | KeyCode::Delete | KeyCode::Char('d') => Cmd::Remove,
        KeyCode::Char('c') => Cmd::Clear,
        KeyCode::Char('m') => Cmd::Mark,
        KeyCode::Char('p') => Cmd::Keep,
        KeyCode::Char('x') => Cmd::RemoveMarked,
        KeyCode::Char('u') => Cmd::Uninstall,
        KeyCode::Char('n') => Cmd::Tool(Tool::DiskCleanup),
        KeyCode::Char('a') => Cmd::Admin,
        KeyCode::Char('?') => Cmd::Help,
        _ => return,
    };
    run(app, cmd);
}

/// Keys while the search line is open: characters type into it, the arrows
/// still move through the list. Enter keeps the search, Esc empties it.
fn search_key(app: &mut App, code: KeyCode) {
    match code {
        KeyCode::Char(c) => app.type_search(c),
        KeyCode::Backspace => app.erase_search(),
        KeyCode::Enter => app.close_search(),
        KeyCode::Esc => app.clear_search(),
        KeyCode::Up => app.move_row(-1),
        KeyCode::Down => app.move_row(1),
        KeyCode::PageUp => app.move_row(-10),
        KeyCode::PageDown => app.move_row(10),
        _ => {}
    }
}

pub fn mouse(app: &mut App, ui: &Ui, event: MouseEvent) {
    if app.help {
        if matches!(event.kind, MouseEventKind::Down(_)) {
            app.help = false;
        }
        return;
    }
    let hit = ui.hit(event.column, event.row);
    match event.kind {
        MouseEventKind::Down(MouseButton::Left) => match hit {
            Some(Hit::Drive(index)) => app.set_drive(index),
            Some(Hit::Category(id)) | Some(Hit::Segment(id)) => app.select(id, Pane::List),
            Some(Hit::Row(index)) => {
                if app.row == index && app.pane == Pane::List {
                    app.open();
                } else {
                    app.set_row(index);
                }
            }
            Some(Hit::Crumb(level)) => app.jump(level),
            Some(Hit::Cmd(cmd)) => run(app, cmd),
            None => {}
        },
        MouseEventKind::Moved => app.set_hover(match hit {
            Some(Hit::Category(id)) | Some(Hit::Segment(id)) => Some(id),
            _ => None,
        }),
        MouseEventKind::ScrollDown => {
            if app.pane == Pane::List {
                app.move_row(3);
            } else {
                app.move_category(1);
            }
        }
        MouseEventKind::ScrollUp => {
            if app.pane == Pane::List {
                app.move_row(-3);
            } else {
                app.move_category(-1);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Options;

    fn press(app: &mut App, code: KeyCode) {
        key(app, KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn q_closes_the_keys_before_it_quits() {
        let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
        press(&mut app, KeyCode::Char('?'));
        assert!(app.help);
        // Keys under the overlay do nothing.
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char('f'));
        assert!(!app.junk_only);
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.help && !app.quit);
        press(&mut app, KeyCode::Char('?'));
        press(&mut app, KeyCode::Esc);
        assert!(!app.help && !app.quit);
        press(&mut app, KeyCode::Char('?'));
        press(&mut app, KeyCode::Char('?'));
        assert!(!app.help);
        press(&mut app, KeyCode::Char('q'));
        assert!(app.quit);
    }

    #[test]
    fn the_search_line_takes_altgr_but_ctrl_c_still_quits() {
        let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
        app.select(CategoryId::Documents, Pane::List);
        press(&mut app, KeyCode::Char('/'));
        // AltGr+è types \ on a French keyboard: Windows sends it as Ctrl+Alt.
        key(&mut app, KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::CONTROL | KeyModifiers::ALT));
        // Alt alone is not typing.
        key(&mut app, KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT));
        press(&mut app, KeyCode::Char('d'));
        assert_eq!(app.search, "\\d");
        assert!(app.searching && !app.quit && app.confirm.is_none(), "d typed, not remove");
        key(&mut app, KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(app.quit);
    }

    #[test]
    fn backspace_on_an_empty_search_closes_it() {
        let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
        app.select(CategoryId::Documents, Pane::List);
        press(&mut app, KeyCode::Char('/'));
        press(&mut app, KeyCode::Char('a'));
        press(&mut app, KeyCode::Backspace);
        assert!(app.searching);
        press(&mut app, KeyCode::Backspace);
        assert!(!app.searching);
        // The keys act again.
        press(&mut app, KeyCode::Char('f'));
        assert!(app.junk_only);
    }
}
