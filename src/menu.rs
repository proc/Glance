//! The macOS menu bar.
//!
//! Menu items can't call into the viewer directly, so choosing one queues a
//! [`Command`] and wakes the UI, which runs it on its next frame.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use eframe::egui;
use muda::accelerator::Accelerator;
use muda::{IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};

use crate::command::Command;
use crate::settings::Sort;

/// Menu item ids and the commands they stand for.
const COMMANDS: &[(&str, Command)] = &[
    ("open", Command::Open),
    ("settings", Command::Settings),
    ("help", Command::Help),
    ("file-types", Command::FileTypes),
    ("next", Command::Next),
    ("previous", Command::Previous),
    ("first", Command::First),
    ("last", Command::Last),
    ("rotate-right", Command::RotateRight),
    ("rotate-left", Command::RotateLeft),
    ("flip-horizontal", Command::FlipHorizontal),
    ("flip-vertical", Command::FlipVertical),
    ("actual-size", Command::ActualSize),
    ("fit", Command::FitToWindow),
    ("zoom-in", Command::ZoomIn),
    ("zoom-out", Command::ZoomOut),
    ("spread", Command::ToggleSpread),
    ("direction", Command::ToggleDirection),
    ("slideshow", Command::ToggleSlideshow),
    ("info", Command::Info),
    ("copy", Command::Copy),
    ("save-copy", Command::SaveCopy),
    ("fit-width", Command::ToggleFitWidth),
    ("thumbnails", Command::ToggleThumbnails),
    ("sort-name", Command::SortBy(Sort::Name)),
    ("sort-date", Command::SortBy(Sort::Date)),
    ("sort-size", Command::SortBy(Sort::Size)),
    ("reveal", Command::Reveal),
    ("trash", Command::Trash),
];
const RECENT_PREFIX: &str = "recent:";

static PENDING: Mutex<Vec<Command>> = Mutex::new(Vec::new());
static WAKER: OnceLock<egui::Context> = OnceLock::new();

thread_local! {
    /// The File > Open Recent submenu, rebuilt whenever the list changes.
    static RECENT: RefCell<Option<Submenu>> = const { RefCell::new(None) };
}

/// Build the menu bar and make it the application's. Call once on the main
/// thread after the event loop exists; keep the returned menu alive.
pub fn install() -> muda::Result<Menu> {
    // An item that runs one of our commands, with an optional shortcut.
    // Single-key shortcuts (R, H, …) are handled by the viewer itself and are
    // not repeated here, since a menu shortcut needs a modifier.
    let item = |id: &str, text: &str, keys: &str| {
        let shortcut = keys.parse::<Accelerator>().ok();
        MenuItem::with_id(id, text, true, shortcut)
    };
    let separator = PredefinedMenuItem::separator;

    // On macOS the first submenu becomes the application menu.
    let app = Submenu::with_items(
        "Glance",
        true,
        &[
            &PredefinedMenuItem::about(Some("About Glance"), None),
            &separator(),
            &PredefinedMenuItem::services(None),
            &separator(),
            &PredefinedMenuItem::hide(Some("Hide Glance")),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &separator(),
            &PredefinedMenuItem::quit(Some("Quit Glance")),
        ],
    )?;

    let recent = Submenu::new("Open Recent", true);
    let file = Submenu::with_items(
        "File",
        true,
        &[
            &item("open", "Open…", "Cmd+O"),
            &recent,
            &separator(),
            &item("save-copy", "Save a Copy…", "Cmd+Shift+S"),
            &item("reveal", "Show in Finder", "Cmd+Shift+R"),
            &item("trash", "Move to Trash…", "Cmd+Backspace"),
            &separator(),
            &item("settings", "Settings…", "Cmd+,"),
            &item("file-types", "Default File Types…", ""),
            &separator(),
            &PredefinedMenuItem::close_window(None),
        ],
    )?;
    let edit = Submenu::with_items("Edit", true, &[&item("copy", "Copy Image", "Cmd+C")])?;
    let view = Submenu::with_items(
        "View",
        true,
        &[
            &item("actual-size", "Actual Size", "Cmd+1"),
            &item("fit", "Fit to Window", "Cmd+0"),
            &item("zoom-in", "Zoom In", "Cmd+="),
            &item("zoom-out", "Zoom Out", "Cmd+-"),
            &item("fit-width", "Fit to Width", ""),
            &separator(),
            &item("rotate-right", "Rotate Right", "Cmd+R"),
            &item("rotate-left", "Rotate Left", "Cmd+L"),
            &item("flip-horizontal", "Flip Horizontal", ""),
            &item("flip-vertical", "Flip Vertical", ""),
            &separator(),
            &item("spread", "Two-Page Comics", ""),
            &item("direction", "Right-to-Left Comics", ""),
            &separator(),
            &item("thumbnails", "Thumbnails", "Cmd+T"),
            &item("slideshow", "Slideshow", ""),
            &item("info", "Image Information", "Cmd+I"),
            &separator(),
            &item("sort-name", "Sort by Name", ""),
            &item("sort-date", "Sort by Date", ""),
            &item("sort-size", "Sort by Size", ""),
        ],
    )?;
    let go = Submenu::with_items(
        "Go",
        true,
        &[
            &item("next", "Next", ""),
            &item("previous", "Previous", ""),
            &separator(),
            &item("first", "First", ""),
            &item("last", "Last", ""),
        ],
    )?;
    let window = Submenu::with_items(
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::maximize(None),
            // macOS adds its own full-screen item.
            &separator(),
            &PredefinedMenuItem::bring_all_to_front(None),
        ],
    )?;
    let help = Submenu::with_items("Help", true, &[&item("help", "Keyboard Shortcuts", "")])?;

    let menu = Menu::with_items(&[&app, &file, &edit, &view, &go, &window, &help])?;
    menu.init_for_nsapp();
    window.set_as_windows_menu_for_nsapp();
    help.set_as_help_menu_for_nsapp();
    RECENT.with(|slot| *slot.borrow_mut() = Some(recent));

    MenuEvent::set_event_handler(Some(|event: MenuEvent| {
        let id: &str = event.id.as_ref();
        let command = match id.strip_prefix(RECENT_PREFIX) {
            Some(index) => index.parse().ok().map(Command::OpenRecent),
            None => COMMANDS
                .iter()
                .find(|(name, _)| *name == id)
                .map(|(_, command)| *command),
        };
        let Some(command) = command else {
            return;
        };
        if let Ok(mut pending) = PENDING.lock() {
            pending.push(command);
        }
        if let Some(ctx) = WAKER.get() {
            ctx.request_repaint();
        }
    }));

    Ok(menu)
}

/// Replace the contents of File > Open Recent. Main thread only.
pub fn set_recents(paths: &[PathBuf]) {
    RECENT.with(|slot| {
        let slot = slot.borrow();
        let Some(recent) = slot.as_ref() else {
            return;
        };
        while recent.remove_at(0).is_some() {}
        for (index, path) in paths.iter().enumerate() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            // A lone "&" would mark a mnemonic.
            let item = MenuItem::with_id(
                format!("{RECENT_PREFIX}{index}"),
                name.replace('&', "&&"),
                true,
                None,
            );
            let _ = recent.append(&item as &dyn IsMenuItem);
        }
        recent.set_enabled(!paths.is_empty());
    });
}

/// Repaint this context whenever a menu item is chosen.
pub fn set_waker(ctx: egui::Context) {
    let _ = WAKER.set(ctx);
}

/// The commands chosen from the menu bar since the last call.
pub fn take() -> Vec<Command> {
    PENDING
        .lock()
        .map(|mut p| std::mem::take(&mut *p))
        .unwrap_or_default()
}
