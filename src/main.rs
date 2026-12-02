#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::{
    self, Align2, Color32, ColorImage, CursorIcon, FontId, Key, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextureFilter, TextureHandle, TextureOptions, Vec2, ViewportCommand, pos2, vec2,
};

mod archive;
mod assoc;
mod command;
#[cfg(target_os = "macos")]
mod finder;
mod history;
#[cfg(target_os = "macos")]
mod imageio;
#[cfg(target_os = "macos")]
mod menu;
mod settings;
mod thumbs;

use command::Command;
use settings::Sort;

/// File extensions offered in the file dialog and picked up when browsing a folder.
const EXTENSIONS: &[&str] = &[
    "png",
    "jpg",
    "jpeg",
    "gif",
    "bmp",
    "webp",
    "tif",
    "tiff",
    "ico",
    "tga",
    "qoi",
    "hdr",
    "exr",
    "pnm",
    "pbm",
    "pgm",
    "ppm",
    "dds",
    "ff",
    // Decoded by the operating system (see `imageio`).
    #[cfg(target_os = "macos")]
    "heic",
    #[cfg(target_os = "macos")]
    "heif",
    #[cfg(target_os = "macos")]
    "avif",
];

const BG: Color32 = Color32::from_rgb(14, 14, 16);
/// Frosted-glass backgrounds need the OS to blur what is behind the window.
const GLASS_SUPPORTED: bool = cfg!(target_os = "macos");
const MAX_ZOOM: f32 = 64.0;
const HUD_VISIBLE_SECS: f64 = 2.0;
const HUD_FADE_SECS: f64 = 0.35;
const EDGE_ZONE: f32 = 72.0;
/// The thumbnail strip: square cells in a floating bar along the bottom.
const THUMB_CELL: f32 = 52.0;
const THUMB_GAP: f32 = 6.0;
const THUMB_PAD: f32 = 8.0;
const THUMB_MARGIN: f32 = 12.0;
/// Height the strip takes from the image area when it is showing.
const THUMB_RESERVED: f32 = THUMB_CELL + 2.0 * THUMB_PAD + 2.0 * THUMB_MARGIN;

fn main() -> eframe::Result {
    let initial = std::env::args_os().nth(1).map(PathBuf::from);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Glance")
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([360.0, 260.0])
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            // Lets the glass background show the (blurred) desktop through.
            .with_transparent(GLASS_SUPPORTED)
            .with_drag_and_drop(true),
        ..Default::default()
    };

    let creator: eframe::AppCreator<'_> =
        Box::new(move |cc| Ok(Box::new(Viewer::new(cc, initial))));
    run(options, creator)
}

#[cfg(not(target_os = "macos"))]
fn run(options: eframe::NativeOptions, creator: eframe::AppCreator<'_>) -> eframe::Result {
    eframe::run_native("Glance", options, creator)
}

/// On macOS we create the event loop ourselves so the Finder hook can be
/// installed before the app starts receiving events.
#[cfg(target_os = "macos")]
fn run(options: eframe::NativeOptions, creator: eframe::AppCreator<'_>) -> eframe::Result {
    use winit::platform::macos::EventLoopBuilderExtMacOS as _;

    let event_loop = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event()
        .with_default_menu(false) // we install our own, with a File menu
        .build()?;
    finder::install();
    // Without a menu bar the app still works, so a failure here isn't fatal.
    let _menu = menu::install().ok();
    let mut app = eframe::create_native("Glance", options, creator, &event_loop);
    event_loop.run_app(&mut app)?;
    Ok(())
}

/// A decoded image, ready to be uploaded to the GPU.
struct Decoded {
    /// One frame for a still image, several for an animation.
    frames: Vec<Frame>,
    /// Size of the file's image in pixels (the texture may be smaller).
    size: [u32; 2],
    /// The image format, e.g. `JPEG`.
    format: String,
    /// Size of the encoded image in bytes.
    file_size: u64,
    /// Photo metadata worth showing, as label and value.
    details: Vec<(String, String)>,
}

struct Frame {
    pixels: ColorImage,
    /// How long the frame stays up, in seconds.
    delay: f32,
}

/// Something the viewer can show: an image file, or a page of a comic archive.
#[derive(Clone, Debug, PartialEq)]
enum Item {
    File(PathBuf),
    Page {
        archive: Arc<PathBuf>,
        entry: archive::Entry,
    },
}

impl Item {
    /// The name shown in the HUD and window title. Pages go by their comic's
    /// name, since `017.jpg` says less than the position counter already does.
    fn label(&self) -> String {
        match self {
            Self::File(path) => file_name(path),
            Self::Page { archive, .. } => file_name(archive),
        }
    }

    /// The image's own file name (for a page, its name inside the comic).
    fn title(&self) -> String {
        match self {
            Self::File(path) => file_name(path),
            Self::Page { entry, .. } => file_name(Path::new(&entry.name)),
        }
    }

    /// Where the image lives: its folder, or the comic it is a page of.
    fn location(&self) -> String {
        match self {
            Self::File(path) => path
                .parent()
                .map(|dir| dir.display().to_string())
                .unwrap_or_default(),
            Self::Page { archive, .. } => file_name(archive),
        }
    }

    /// The file on disk: the image itself, or the comic containing it.
    fn path(&self) -> &Path {
        match self {
            Self::File(path) => path,
            Self::Page { archive, .. } => archive,
        }
    }

    /// A file name whose extension hints at the image format.
    fn format_hint(&self) -> &Path {
        match self {
            Self::File(path) => path,
            Self::Page { entry, .. } => Path::new(&entry.name),
        }
    }

    fn read(&self) -> Result<Vec<u8>, String> {
        match self {
            Self::File(path) => std::fs::read(path).map_err(|e| e.to_string()),
            Self::Page { archive, entry } => archive::read(archive, entry),
        }
    }
}

/// Identifies one load: the list it came from, the first item, how many
/// items, and which to keep if a pair is split.
type LoadKey = (u64, usize, usize, bool);

/// An image decoded ahead of time, so that turning to it is instant.
struct Preload {
    key: LoadKey,
    result: Result<(usize, Vec<Decoded>), String>,
}

struct LoadResult {
    id: u64,
    /// Index of the first item that was requested.
    first: usize,
    label: String,
    /// The pages to show, and how far the first of them is from `first`.
    result: Result<(usize, Vec<Decoded>), String>,
}

struct Page {
    /// Each frame's texture and how long it stays up, in seconds.
    frames: Vec<(TextureHandle, f32)>,
    /// Size of the image in pixels.
    size: Vec2,
    info: PageInfo,
}

/// What the information panel shows about an image.
struct PageInfo {
    name: String,
    location: String,
    format: String,
    file_size: u64,
    frames: usize,
    details: Vec<(String, String)>,
}

impl Page {
    /// The frame to show `elapsed` seconds into the animation, and how long
    /// until the next one is due (`None` for a still image).
    fn frame_at(&self, elapsed: f64) -> (&TextureHandle, Option<f32>) {
        let total: f32 = self.frames.iter().map(|(_, delay)| delay).sum();
        if self.frames.len() > 1 && total > 0.0 {
            let mut t = (elapsed % total as f64) as f32;
            for (texture, delay) in &self.frames {
                if t < *delay {
                    return (texture, Some(delay - t));
                }
                t -= delay;
            }
        }
        (&self.frames[0].0, None)
    }
}

/// A card that floats over the image until dismissed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Panel {
    Settings,
    Info,
    Help,
    ConfirmTrash,
    FileTypes,
}

/// What is on screen: one image, or two comic pages side by side.
struct Shown {
    pages: Vec<Page>,
    name: String,
}

impl Shown {
    /// Size in pixels of the whole spread, with every page scaled to the
    /// height of the tallest so that facing pages line up.
    fn size(&self) -> Vec2 {
        let height = self.pages.iter().map(|p| p.size.y).fold(0.0, f32::max);
        let width = self
            .pages
            .iter()
            .map(|p| p.size.x * height / p.size.y)
            .sum();
        vec2(width, height)
    }
}

struct Viewer {
    items: Vec<Item>,
    index: usize,
    shown: Option<Shown>,
    error: Option<String>,

    tx: Sender<LoadResult>,
    rx: Receiver<LoadResult>,
    load_id: u64,
    loading: bool,
    /// Bumped whenever `items` changes, so stale background work is ignored.
    list_id: u64,

    pre_tx: Sender<Preload>,
    pre_rx: Receiver<Preload>,
    /// The next image, already decoded.
    ready: Option<Preload>,
    /// The preload being decoded right now.
    pre_pending: Option<LoadKey>,
    /// Set when the user turned to the image that is still being preloaded.
    awaited: Option<LoadKey>,
    /// The direction of the last page turn; preloading follows it.
    last_delta: isize,

    /// Thumbnail decoding, started the first time the strip is shown.
    thumbs: Option<thumbs::Thumbnailer>,
    /// Thumbnails by item index (`None` for an image that couldn't be read).
    thumb_cache: std::collections::HashMap<usize, Option<TextureHandle>>,
    thumb_requested: std::collections::HashSet<usize>,
    /// The `list_id` the thumbnails belong to.
    thumb_list: u64,
    /// Where the strip is scrolled to, as a (fractional) item index.
    strip_pos: f32,

    settings: settings::Settings,
    /// The settings as last written to disk.
    saved: settings::Settings,
    panel: Option<Panel>,
    /// How each group in the File Types panel stands, re-read while it is open.
    file_types: Vec<assoc::Status>,
    file_types_read_at: f64,
    /// Changes asked for that macOS has not applied yet (it asks the user to
    /// confirm each one): the group, the state asked for, and when to stop
    /// waiting.
    file_types_pending: Vec<(usize, bool, f64)>,
    history: history::History,
    /// Whether `history` has changes that are not on disk yet.
    history_dirty: bool,
    /// The recent list as last given to the menu bar.
    menu_recents: Vec<PathBuf>,
    /// Advancing automatically, and when the next advance is due.
    slideshow: bool,
    slide_due: f64,
    /// A short confirmation shown in the HUD, and when it appeared.
    toast: Option<(String, f64)>,
    /// When the image on screen appeared (animations run from here).
    shown_at: f64,
    /// This frame's time, viewport and scale, for code that runs commands.
    now: f64,
    view: Rect,
    ppp: f32,
    /// Whether the window's background blur currently matches the glass setting.
    blur_applied: Option<bool>,

    /// A page turn requested while the previous one was still loading.
    pending_step: Option<isize>,

    /// Image pixels per physical pixel. `None` means "fit to window".
    zoom: Option<f32>,
    /// Offset of the image center from the view center, in points.
    offset: Vec2,
    /// Clockwise quarter turns.
    rotation: u8,
    /// Mirrored left-to-right / top-to-bottom, as seen on screen.
    flip: [bool; 2],

    last_activity: f64,
}

impl Viewer {
    fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        style_menus(&cc.egui_ctx);
        #[cfg(target_os = "macos")]
        finder::set_waker(cc.egui_ctx.clone());
        #[cfg(target_os = "macos")]
        menu::set_waker(cc.egui_ctx.clone());
        let mut viewer = Self::empty();
        viewer.settings = settings::Settings::load();
        viewer.saved = viewer.settings.clone();
        viewer.history = history::History::load();
        if let Some(path) = initial {
            viewer.open(&cc.egui_ctx, &path);
        }
        viewer
    }

    fn empty() -> Self {
        let (tx, rx) = channel();
        let (pre_tx, pre_rx) = channel();
        Self {
            items: Vec::new(),
            index: 0,
            shown: None,
            error: None,
            tx,
            rx,
            load_id: 0,
            loading: false,
            list_id: 0,
            pre_tx,
            pre_rx,
            ready: None,
            pre_pending: None,
            awaited: None,
            last_delta: 1,
            thumbs: None,
            thumb_cache: Default::default(),
            thumb_requested: Default::default(),
            thumb_list: 0,
            strip_pos: 0.0,
            settings: settings::Settings::default(),
            saved: settings::Settings::default(),
            panel: None,
            file_types: Vec::new(),
            file_types_read_at: 0.0,
            file_types_pending: Vec::new(),
            history: history::History::default(),
            history_dirty: false,
            menu_recents: Vec::new(),
            slideshow: false,
            slide_due: 0.0,
            toast: None,
            shown_at: 0.0,
            now: 0.0,
            view: Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 720.0)),
            ppp: 1.0,
            blur_applied: None,
            pending_step: None,
            zoom: None,
            offset: Vec2::ZERO,
            rotation: 0,
            flip: [false; 2],
            last_activity: 0.0,
        }
    }

    // ---------------------------------------------------------------- files

    /// Open an image, a comic archive, or a folder (which shows its first image).
    /// The rest of the folder or comic becomes browsable with the arrow keys.
    fn open(&mut self, ctx: &egui::Context, path: &Path) {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        match gather_sorted(&path, self.settings.sort) {
            Ok((items, mut index)) => {
                self.history.touch(&path);
                self.history_dirty = true;
                // Comics reopen at the page they were left on.
                if let Some(Item::Page { archive, .. }) = items.first() {
                    index = self.history.page(archive);
                }
                self.items = items;
                self.list_id += 1;
                self.slideshow = false;
                self.jump(ctx, index);
            }
            Err(message) => self.clear(ctx, message),
        }
    }

    /// Show nothing but `message`.
    fn clear(&mut self, ctx: &egui::Context, message: String) {
        self.load_id += 1; // drop any load still in flight
        self.loading = false;
        self.pending_step = None;
        self.slideshow = false;
        self.items.clear();
        self.list_id += 1;
        self.shown = None;
        self.error = Some(message);
        ctx.send_viewport_cmd(ViewportCommand::Title("Glance".into()));
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        let extensions = [EXTENSIONS, archive::EXTENSIONS].concat();
        let dialog = rfd::FileDialog::new().add_filter("Images and comics", &extensions);
        // Only macOS has a native dialog that accepts both; elsewhere, folders
        // can still be dropped onto the window or passed on the command line.
        #[cfg(target_os = "macos")]
        let picked = dialog.pick_file_or_folder();
        #[cfg(not(target_os = "macos"))]
        let picked = dialog.pick_file();
        if let Some(path) = picked {
            self.open(ctx, &path);
        }
    }

    fn is_comic(&self) -> bool {
        matches!(self.items.first(), Some(Item::Page { .. }))
    }

    /// Whether pages are being shown two at a time.
    fn paired(&self) -> bool {
        self.settings.spread && self.is_comic()
    }

    /// Whether the comic on screen reads right to left.
    fn rtl(&self) -> bool {
        self.settings.rtl && self.is_comic()
    }

    /// Turn the page towards the right (`1`) or left (`-1`) side of the screen.
    /// In a right-to-left comic the next page is on the left.
    fn step_towards(&mut self, ctx: &egui::Context, side: isize) {
        self.step(ctx, if self.rtl() { -side } else { side });
    }

    fn rotate(&mut self, quarter_turns: u8) {
        self.rotation = (self.rotation + quarter_turns) % 4;
        self.reset_position();
    }

    /// Show the current file in Finder.
    #[cfg(target_os = "macos")]
    fn reveal(&self) {
        if let Some(item) = self.items.get(self.index) {
            let _ = std::process::Command::new("open")
                .arg("-R")
                .arg(item.path())
                .spawn();
        }
    }

    /// Carry out a command from a key, the right-click menu or the menu bar.
    fn run(&mut self, command: Command, ctx: &egui::Context) {
        let (view, ppp) = (self.view, self.ppp);
        match command {
            Command::Open => return self.open_dialog(ctx),
            Command::OpenRecent(index) => {
                if let Some(path) = self.history.recents.get(index).cloned() {
                    self.open(ctx, &path);
                }
                return;
            }
            Command::Settings => return self.panel = Some(Panel::Settings),
            Command::Help => return self.panel = Some(Panel::Help),
            Command::FileTypes => return self.open_file_types(),
            Command::ToggleDirection => return self.settings.rtl = !self.settings.rtl,
            Command::ToggleSpread => return self.toggle_spread(ctx),
            Command::ToggleThumbnails => {
                return self.settings.thumbnails = !self.settings.thumbnails;
            }
            Command::ToggleFitWidth => return self.set_fit_width(!self.settings.fit_width),
            Command::SortBy(sort) => return self.set_sort(sort),
            _ => {}
        }
        // Everything else acts on the image.
        if self.shown.is_none() {
            return;
        }
        match command {
            Command::Next => self.step(ctx, 1),
            Command::Previous => self.step(ctx, -1),
            Command::First => self.jump(ctx, 0),
            Command::Last => self.jump(ctx, usize::MAX),
            Command::RotateRight => self.rotate(1),
            Command::RotateLeft => self.rotate(3),
            Command::FlipHorizontal => self.flip[0] = !self.flip[0],
            Command::FlipVertical => self.flip[1] = !self.flip[1],
            Command::ActualSize => self.zoom_to(1.0, view.center(), view, ppp),
            Command::FitToWindow => {
                self.zoom = None;
                self.reset_position();
            }
            Command::ZoomIn | Command::ZoomOut => {
                let factor = if command == Command::ZoomIn {
                    1.25
                } else {
                    0.8
                };
                let zoom = self.current_zoom(view, ppp);
                self.zoom_to(zoom * factor, view.center(), view, ppp);
            }
            Command::ToggleSlideshow => {
                self.slideshow = !self.slideshow && self.items.len() > 1;
                self.slide_due = self.now + self.settings.slideshow_secs as f64;
            }
            Command::Info => self.panel = Some(Panel::Info),
            Command::Copy => self.copy_image(ctx),
            Command::SaveCopy => self.save_copy(),
            Command::Reveal => {
                #[cfg(target_os = "macos")]
                self.reveal();
            }
            Command::Trash if self.can_trash() => self.panel = Some(Panel::ConfirmTrash),
            _ => {}
        }
    }

    /// Fill the window's width (and scroll) or fit the whole image.
    fn set_fit_width(&mut self, on: bool) {
        self.settings.fit_width = on;
        self.zoom = None;
        self.reset_position();
    }

    /// Centre the image — or, when it is taller than the window in
    /// fit-to-width mode, start at its top like a page.
    fn reset_position(&mut self) {
        self.offset = Vec2::ZERO;
        if self.settings.fit_width {
            self.offset.y = f32::MAX / 4.0;
            self.clamp_offset(self.view, self.ppp);
        }
    }

    /// Re-order the folder being browsed, staying on the same image.
    fn set_sort(&mut self, sort: Sort) {
        self.settings.sort = sort;
        if self.is_comic() || self.items.is_empty() {
            return; // comic pages are always in reading order
        }
        let current = self.items.get(self.index).cloned();
        let mut files: Vec<PathBuf> = self.items.iter().map(|i| i.path().to_path_buf()).collect();
        sort_files(&mut files, sort);
        self.items = files.into_iter().map(Item::File).collect();
        self.list_id += 1;
        self.ready = None;
        if let Some(index) = self.items.iter().position(|i| Some(i) == current.as_ref()) {
            self.index = index;
        }
    }

    /// Ask where, then write the image as it appears on screen (rotated,
    /// flipped) in whatever format the chosen file name asks for.
    fn save_copy(&mut self) {
        let Some(item) = self.items.get(self.index).cloned() else {
            return;
        };
        let edited = self.rotation != 0 || self.flip != [false; 2];
        let picked = rfd::FileDialog::new()
            .set_file_name(copy_name(&item.title(), edited))
            .add_filter("PNG", &["png"])
            .add_filter("JPEG", &["jpg", "jpeg"])
            .add_filter("WebP", &["webp"])
            .add_filter("TIFF", &["tif", "tiff"])
            .add_filter("BMP", &["bmp"])
            .save_file();
        let Some(path) = picked else {
            return;
        };
        match export(&item, self.rotation, self.flip, &path) {
            Ok(()) => self.say("Saved"),
            Err(_) => self.say("Couldn’t save"),
        }
    }

    /// Go straight to the item at `index` (clamped to the last one).
    fn jump(&mut self, ctx: &egui::Context, index: usize) {
        let mut index = index.min(self.items.len().saturating_sub(1));
        // Spreads start on odd pages (the cover, page 0, stands alone).
        if self.paired() && index > 0 && index.is_multiple_of(2) {
            index -= 1;
        }
        self.pending_step = None;
        self.show(ctx, index);
    }

    /// Move `delta` items along without wrapping around.
    fn skip(&mut self, ctx: &egui::Context, delta: isize) {
        let last = self.items.len().saturating_sub(1) as isize;
        self.jump(ctx, (self.index as isize + delta).clamp(0, last) as usize);
    }

    fn say(&mut self, message: &str) {
        self.toast = Some((message.to_owned(), self.now));
    }

    /// Put the image on screen (the first page of a spread) on the clipboard.
    fn copy_image(&mut self, ctx: &egui::Context) {
        let Some(item) = self.items.get(self.index) else {
            return;
        };
        let decoded = item
            .read()
            .and_then(|bytes| decode(&bytes, item.format_hint(), 16384));
        match decoded {
            Ok(mut decoded) => {
                ctx.copy_image(decoded.frames.swap_remove(0).pixels);
                self.say("Copied");
            }
            Err(_) => self.say("Couldn’t copy"),
        }
    }

    /// Only image files can be trashed — not pages inside a comic.
    fn can_trash(&self) -> bool {
        self.shown.is_some() && matches!(self.items.get(self.index), Some(Item::File(_)))
    }

    /// Move the image on screen to the Trash and show its neighbour.
    fn trash_current(&mut self, ctx: &egui::Context) {
        self.panel = None;
        let Some(Item::File(path)) = self.items.get(self.index).cloned() else {
            return;
        };
        if move_to_trash(&path) {
            self.forget_current(ctx);
            self.say("Moved to Trash");
        } else {
            self.say("Couldn’t move to Trash");
        }
    }

    /// Drop the current item from the list (it no longer exists) and show
    /// the one that takes its place.
    fn forget_current(&mut self, ctx: &egui::Context) {
        if self.index >= self.items.len() {
            return;
        }
        let item = self.items.remove(self.index);
        self.list_id += 1;
        self.history.forget(item.path());
        self.history_dirty = true;
        if self.items.is_empty() {
            let folder = item.path().parent().map(file_name).unwrap_or_default();
            self.clear(ctx, format!("No images in {folder}"));
        } else {
            self.jump(ctx, self.index);
        }
    }

    fn step(&mut self, ctx: &egui::Context, delta: isize) {
        if self.items.len() <= 1 {
            return;
        }
        // In a spread, how far to turn depends on what the current load ends
        // up showing (one page or two), so wait for it rather than guess.
        if self.paired() && self.loading {
            self.pending_step = Some(delta);
            return;
        }
        self.last_delta = delta.signum();
        if let Some((first, count, keep_last)) = self.plan_step(delta) {
            self.load(ctx, first, count, keep_last);
        }
    }

    /// What a step forwards (`1`) or back (`-1`) from here would load.
    fn plan_step(&self, delta: isize) -> Option<(usize, usize, bool)> {
        let n = self.items.len();
        if n <= 1 {
            return None;
        }
        if !self.paired() {
            let index = (self.index as isize + delta).rem_euclid(n as isize) as usize;
            return Some(self.plan(index));
        }
        let count = self.shown.as_ref().map_or(1, |s| s.pages.len());
        Some(if delta > 0 {
            let next = self.index + count;
            self.plan(if next >= n { 0 } else { next })
        } else if self.index == 0 {
            // Wrapping back from the cover: land on the final spread as it
            // appears when reading forwards.
            let last = n - 1;
            if last % 2 == 1 {
                (last, 1, false)
            } else {
                self.plan_ending_at(last)
            }
        } else {
            self.plan_ending_at(self.index - 1)
        })
    }

    /// The item at `index` — together with the page after it when showing
    /// spreads. The cover always stands alone, as in a printed comic.
    fn plan(&self, index: usize) -> (usize, usize, bool) {
        let pair = self.paired() && index > 0 && index + 1 < self.items.len();
        (index, if pair { 2 } else { 1 }, false)
    }

    /// The spread whose last page is `last`, for turning backwards.
    fn plan_ending_at(&self, last: usize) -> (usize, usize, bool) {
        if self.paired() && last >= 2 {
            (last - 1, 2, true)
        } else {
            (last, 1, false)
        }
    }

    fn show(&mut self, ctx: &egui::Context, index: usize) {
        let (first, count, keep_last) = self.plan(index);
        self.load(ctx, first, count, keep_last);
    }

    /// Load `count` consecutive items starting at `first`. See [`fetch`] for
    /// what happens when two pages turn out not to belong side by side.
    fn load(&mut self, ctx: &egui::Context, first: usize, count: usize, keep_last: bool) {
        let Some(items) = self.items.get(first..first + count).map(<[Item]>::to_vec) else {
            return;
        };
        let key = (self.list_id, first, count, keep_last);
        self.index = first;
        self.load_id += 1;
        self.loading = true;
        self.awaited = None;
        let id = self.load_id;
        let label = items[0].label();

        // Decoded ahead of time? Then there is nothing to wait for.
        if self.ready.as_ref().is_some_and(|ready| ready.key == key) {
            let result = self.ready.take().map(|ready| ready.result);
            if let Some(result) = result {
                let loaded = LoadResult {
                    id,
                    first,
                    label,
                    result,
                };
                return self.finish(ctx, loaded);
            }
        }
        // Being decoded ahead of time right now? Wait for that rather than
        // decoding it twice.
        if self.pre_pending == Some(key) {
            self.awaited = Some(key);
            return;
        }

        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let max_side = max_texture_side(&ctx);
        std::thread::spawn(move || {
            let result = fetch(&items, keep_last, max_side);
            let _ = tx.send(LoadResult {
                id,
                first,
                label,
                result,
            });
            ctx.request_repaint();
        });
    }

    /// Start decoding whatever the next page turn would show.
    fn preload(&mut self, ctx: &egui::Context) {
        if self.loading || self.shown.is_none() {
            return;
        }
        let Some((first, count, keep_last)) = self.plan_step(self.last_delta) else {
            return;
        };
        let key = (self.list_id, first, count, keep_last);
        let have = self.ready.as_ref().is_some_and(|ready| ready.key == key);
        if have || self.pre_pending == Some(key) {
            return;
        }
        let Some(items) = self.items.get(first..first + count).map(<[Item]>::to_vec) else {
            return;
        };
        self.ready = None;
        self.pre_pending = Some(key);
        let tx = self.pre_tx.clone();
        let ctx = ctx.clone();
        let max_side = max_texture_side(&ctx);
        std::thread::spawn(move || {
            let result = fetch(&items, keep_last, max_side);
            let _ = tx.send(Preload { key, result });
            ctx.request_repaint();
        });
    }

    fn poll_loader(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            if msg.id == self.load_id {
                self.finish(ctx, msg);
            } // otherwise superseded by a newer request
        }
        while let Ok(preload) = self.pre_rx.try_recv() {
            let key = preload.key;
            if self.pre_pending == Some(key) {
                self.pre_pending = None;
            }
            if self.awaited == Some(key) {
                // The user is already waiting for this one.
                self.awaited = None;
                let label = self.items.get(key.1).map(Item::label).unwrap_or_default();
                let loaded = LoadResult {
                    id: self.load_id,
                    first: key.1,
                    label,
                    result: preload.result,
                };
                self.finish(ctx, loaded);
            } else if key.0 == self.list_id {
                self.ready = Some(preload);
            }
        }
    }

    /// Put a finished load on screen.
    fn finish(&mut self, ctx: &egui::Context, msg: LoadResult) {
        self.loading = false;
        let name = msg.label;
        match msg.result {
            Ok((offset, decoded)) => {
                let options = TextureOptions {
                    mipmap_mode: Some(TextureFilter::Linear),
                    ..TextureOptions::LINEAR
                };
                let first = msg.first + offset;
                let pages = decoded
                    .into_iter()
                    .enumerate()
                    .map(|(i, page)| {
                        let item = self.items.get(first + i);
                        Page {
                            size: vec2(page.size[0] as f32, page.size[1] as f32),
                            info: PageInfo {
                                name: item.map(Item::title).unwrap_or_default(),
                                location: item.map(Item::location).unwrap_or_default(),
                                format: page.format,
                                file_size: page.file_size,
                                frames: page.frames.len(),
                                details: page.details,
                            },
                            frames: page
                                .frames
                                .into_iter()
                                .map(|f| (ctx.load_texture(&name, f.pixels, options), f.delay))
                                .collect(),
                        }
                    })
                    .collect();
                if let Some(Item::Page { archive, .. }) = self.items.get(first)
                    && self.history.set_page(archive, first)
                {
                    self.history_dirty = true;
                }
                ctx.send_viewport_cmd(ViewportCommand::Title(name.clone()));
                self.index = first;
                self.shown = Some(Shown { pages, name });
                self.error = None;
            }
            Err(err) => {
                self.shown = None;
                self.error = Some(format!("Couldn’t open {name}\n{err}"));
            }
        }
        self.zoom = None;
        self.rotation = 0;
        self.flip = [false; 2];
        self.reset_position();
        let now = ctx.input(|i| i.time);
        self.last_activity = now;
        self.shown_at = now;
        self.slide_due = now + self.settings.slideshow_secs as f64;

        if let Some(delta) = self.pending_step.take() {
            self.step(ctx, delta);
        }
        self.preload(ctx);
    }

    /// Switch comics between one and two pages at a time.
    fn toggle_spread(&mut self, ctx: &egui::Context) {
        self.settings.spread = !self.settings.spread;
        if self.shown.is_some() && self.is_comic() {
            // Spreads start on odd pages (the cover, page 0, stands alone).
            let aligned = self.paired() && self.index > 0 && self.index.is_multiple_of(2);
            self.pending_step = None;
            self.show(ctx, self.index - usize::from(aligned));
        }
    }

    // ------------------------------------------------------------- geometry

    /// Image size in pixels, after rotation.
    fn image_size(&self) -> Option<Vec2> {
        let size = self.shown.as_ref()?.size();
        Some(if self.rotation % 2 == 1 {
            vec2(size.y, size.x)
        } else {
            size
        })
    }

    /// Largest zoom at which the whole image is visible (never upscales).
    fn fit_zoom(&self, view: Rect, ppp: f32) -> f32 {
        match self.image_size() {
            // Filling the width may enlarge a small image; fitting never does.
            Some(size) if self.settings.fit_width => view.width() * ppp / size.x,
            Some(size) => (view.width() * ppp / size.x)
                .min(view.height() * ppp / size.y)
                .min(1.0),
            None => 1.0,
        }
    }

    fn current_zoom(&self, view: Rect, ppp: f32) -> f32 {
        self.zoom.unwrap_or_else(|| self.fit_zoom(view, ppp))
    }

    /// Zoom to `target`, keeping the image point under `anchor` fixed.
    fn zoom_to(&mut self, target: f32, anchor: Pos2, view: Rect, ppp: f32) {
        let fit = self.fit_zoom(view, ppp);
        let old = self.current_zoom(view, ppp);
        let new = target.clamp(fit, MAX_ZOOM.max(fit));
        if new <= fit * 1.001 {
            self.zoom = None;
            self.offset = Vec2::ZERO;
            return;
        }
        let center = view.center() + self.offset;
        let new_center = anchor + (center - anchor) * (new / old);
        self.offset = new_center - view.center();
        self.zoom = Some(new);
    }

    /// Keep the image from being dragged out of view.
    fn clamp_offset(&mut self, view: Rect, ppp: f32) {
        let slack = self.slack(view, ppp);
        self.offset = self.offset.clamp(-slack, slack);
    }

    /// How far the image can be moved each way before its edge comes into
    /// view: half of whatever doesn't fit in the window.
    fn slack(&self, view: Rect, ppp: f32) -> Vec2 {
        let Some(size) = self.image_size() else {
            return Vec2::ZERO;
        };
        let shown = size * self.current_zoom(view, ppp) / ppp;
        ((shown - view.size()) / 2.0).max(Vec2::ZERO)
    }

    /// Whether the page is being read by scrolling: filling the width, and
    /// taller than the window.
    fn scrolls(&self) -> bool {
        self.settings.fit_width && self.zoom.is_none() && self.slack(self.view, self.ppp).y > 0.0
    }

    /// Scroll down by most of a screen. Returns false at the bottom.
    fn scroll_page(&mut self) -> bool {
        let bottom = -self.slack(self.view, self.ppp).y;
        if !self.scrolls() || self.offset.y <= bottom + 0.5 {
            return false;
        }
        self.offset.y = (self.offset.y - self.view.height() * 0.85).max(bottom);
        true
    }

    // ------------------------------------------------------------------ ui

    /// Whether the frosted-glass background is in effect.
    fn glass(&self) -> bool {
        GLASS_SUPPORTED && self.settings.glass
    }

    /// The colour behind the image: solid, or a tint over the blurred desktop.
    fn background(&self) -> Color32 {
        if !self.glass() {
            return BG;
        }
        let opacity = 1.0 - self.settings.transparency.clamp(0.0, 1.0);
        Color32::from_rgba_unmultiplied(BG.r(), BG.g(), BG.b(), (opacity * 255.0).round() as u8)
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let pressed = |key| ctx.input(|i| i.key_pressed(key));
        let (command, shift) = ctx.input(|i| (i.modifiers.command, i.modifiers.shift));
        let help_key =
            pressed(Key::Questionmark) || pressed(Key::F1) || (shift && pressed(Key::Slash));

        // While a panel is up, keys belong to it.
        if let Some(panel) = self.panel {
            let own_key = match panel {
                Panel::Settings => command && pressed(Key::Comma),
                Panel::Info => pressed(Key::I),
                Panel::Help => help_key,
                Panel::ConfirmTrash | Panel::FileTypes => false,
            };
            if pressed(Key::Escape) || own_key {
                self.panel = None;
            } else if panel == Panel::ConfirmTrash && pressed(Key::Enter) {
                self.trash_current(ctx);
            }
            return;
        }

        // Shortcuts with ⌘ are normally claimed by the macOS menu bar first;
        // these are for everywhere else.
        if command {
            let shortcuts = [
                (Key::Comma, Command::Settings),
                (Key::O, Command::Open),
                (Key::I, Command::Info),
                (Key::Backspace, Command::Trash),
                (Key::Num0, Command::FitToWindow),
                (Key::Num1, Command::ActualSize),
            ];
            for (key, shortcut) in shortcuts {
                if pressed(key) {
                    self.run(shortcut, ctx);
                }
            }
            if pressed(Key::W) {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            if pressed(Key::T) {
                self.run(Command::ToggleThumbnails, ctx);
            }
            if shift && pressed(Key::S) {
                self.run(Command::SaveCopy, ctx);
            }
            return;
        }
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            self.run(Command::Copy, ctx);
        }

        if pressed(Key::ArrowRight) || pressed(Key::ArrowLeft) {
            let side = if pressed(Key::ArrowRight) { 1 } else { -1 };
            if shift {
                self.skip(ctx, if self.rtl() { -10 * side } else { 10 * side });
            } else {
                self.step_towards(ctx, side);
            }
        }
        // Space reads on: down the page while there is more of it, then on
        // to the next one.
        if pressed(Key::Space) && !self.scroll_page() {
            self.run(Command::Next, ctx);
        }
        if self.scrolls() {
            let lines = i32::from(pressed(Key::ArrowUp)) - i32::from(pressed(Key::ArrowDown));
            self.offset.y += lines as f32 * 90.0;
        }
        if pressed(Key::F) {
            let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!full));
        }
        if pressed(Key::Escape) {
            self.slideshow = false;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        if pressed(Key::G) && GLASS_SUPPORTED {
            self.settings.glass = !self.settings.glass;
        }
        if pressed(Key::R) {
            self.run(
                if shift {
                    Command::RotateLeft
                } else {
                    Command::RotateRight
                },
                ctx,
            );
        }
        if help_key {
            self.run(Command::Help, ctx);
        }

        let keys = [
            (Key::O, Command::Open),
            (Key::PageDown, Command::Next),
            (Key::PageUp, Command::Previous),
            (Key::Home, Command::First),
            (Key::End, Command::Last),
            (Key::Num0, Command::FitToWindow),
            (Key::Num1, Command::ActualSize),
            (Key::Plus, Command::ZoomIn),
            (Key::Equals, Command::ZoomIn),
            (Key::Minus, Command::ZoomOut),
            (Key::H, Command::FlipHorizontal),
            (Key::V, Command::FlipVertical),
            (Key::D, Command::ToggleSpread),
            (Key::M, Command::ToggleDirection),
            (Key::S, Command::ToggleSlideshow),
            (Key::W, Command::ToggleFitWidth),
            (Key::T, Command::ToggleThumbnails),
            (Key::I, Command::Info),
            (Key::Delete, Command::Trash),
        ];
        for (key, shortcut) in keys {
            if pressed(key) {
                self.run(shortcut, ctx);
            }
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        // Files sent by Finder (double-click, Open With, Dock) arrive the same way.
        #[cfg(target_os = "macos")]
        let dropped = dropped.or_else(finder::take);
        if let Some(path) = dropped {
            self.open(ctx, &path);
        }
    }

    fn paint_image(&self, painter: &egui::Painter, view: Rect, ppp: f32) {
        let (Some(shown), Some(bounds)) = (&self.shown, self.image_size()) else {
            return;
        };
        let scale = self.current_zoom(view, ppp) / ppp;

        // Snap to physical pixels so 100% is truly pixel-exact.
        let snap = |p: Pos2| pos2((p.x * ppp).round() / ppp, (p.y * ppp).round() / ppp);
        let half = bounds * scale / 2.0;
        let center = snap(view.center() + self.offset - half) + half;

        // Pages are laid out left to right around the origin (right to left
        // for manga), then the whole spread is turned and mirrored as one.
        let mirror = |v: Vec2| {
            vec2(
                if self.flip[0] { -v.x } else { v.x },
                if self.flip[1] { -v.y } else { v.y },
            )
        };
        let mut pages: Vec<&Page> = shown.pages.iter().collect();
        if self.rtl() {
            pages.reverse();
        }
        let turn = |v: Vec2| match self.rotation % 4 {
            0 => v,
            1 => vec2(-v.y, v.x),
            2 => -v,
            _ => vec2(v.y, -v.x),
        };
        let uvs = [
            pos2(0.0, 0.0),
            pos2(1.0, 0.0),
            pos2(1.0, 1.0),
            pos2(0.0, 1.0),
        ];
        let size = shown.size();
        let mut left = -size.x / 2.0;
        for page in pages {
            let right = left + page.size.x * size.y / page.size.y;
            let (top, bottom) = (-size.y / 2.0, size.y / 2.0);
            let corners = [
                vec2(left, top),
                vec2(right, top),
                vec2(right, bottom),
                vec2(left, bottom),
            ];
            let (texture, next_frame) = page.frame_at(self.now - self.shown_at);
            if let Some(wait) = next_frame {
                painter.ctx().request_repaint_after_secs(wait);
            }
            let mut mesh = egui::Mesh::with_texture(texture.id());
            for (corner, uv) in corners.into_iter().zip(uvs) {
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: center + mirror(turn(corner * scale)),
                    uv,
                    color: Color32::WHITE,
                });
            }
            mesh.indices.extend([0, 1, 2, 0, 2, 3]);
            painter.add(egui::Shape::mesh(mesh));
            left = right;
        }
    }

    fn paint_empty(&self, painter: &egui::Painter, view: Rect) {
        let center = view.center();
        if let Some(error) = &self.error {
            let (title, detail) = error.split_once('\n').unwrap_or((error, ""));
            painter.text(
                center - vec2(0.0, 11.0),
                Align2::CENTER_CENTER,
                title,
                FontId::proportional(15.0),
                Color32::from_gray(170),
            );
            painter.text(
                center + vec2(0.0, 13.0),
                Align2::CENTER_CENTER,
                detail,
                FontId::proportional(13.0),
                Color32::from_gray(90),
            );
            return;
        }
        if self.loading {
            return;
        }
        painter.text(
            center - vec2(0.0, 12.0),
            Align2::CENTER_CENTER,
            "Drop an image or folder",
            FontId::proportional(20.0),
            Color32::from_gray(170),
        );
        painter.text(
            center + vec2(0.0, 16.0),
            Align2::CENTER_CENTER,
            "or click anywhere to browse",
            FontId::proportional(13.0),
            Color32::from_gray(90),
        );
    }

    /// The single piece of chrome: a pill with name, position, size and zoom.
    fn paint_hud(&self, painter: &egui::Painter, view: Rect, ppp: f32, alpha: f32) {
        let Some(shown) = &self.shown else {
            return;
        };
        if alpha <= 0.0 {
            return;
        }
        let fade = |c: Color32, a: f32| c.gamma_multiply(a * alpha);
        let font = FontId::proportional(12.5);
        let bright = fade(Color32::from_gray(235), 1.0);
        let dim = fade(Color32::from_gray(150), 1.0);

        let mut parts = vec![(elide(&shown.name, 48), bright)];
        let (first, total) = (self.index + 1, self.items.len());
        if let [page] = shown.pages.as_slice() {
            if total > 1 {
                parts.push((format!("{first} / {total}"), dim));
            }
            parts.push((format!("{} × {}", page.size.x, page.size.y), dim));
        } else {
            let last = self.index + shown.pages.len();
            parts.push((format!("{first}–{last} / {total}"), dim));
        }
        let percent = (self.current_zoom(view, ppp) * 100.0).round();
        parts.push((format!("{percent}%"), dim));
        if self.slideshow {
            parts.push(("Slideshow".to_owned(), dim));
        }
        if let Some((message, _)) = &self.toast {
            parts.push((message.clone(), bright));
        }
        if self.loading {
            parts.push(("…".to_owned(), dim));
        }

        let gap = 14.0;
        let galleys: Vec<_> = parts
            .into_iter()
            .map(|(text, color)| painter.layout_no_wrap(text, font.clone(), color))
            .collect();
        let width =
            galleys.iter().map(|g| g.size().x).sum::<f32>() + gap * (galleys.len() as f32 - 1.0);
        let height = galleys.iter().map(|g| g.size().y).fold(0.0, f32::max);

        let pill = Rect::from_center_size(
            pos2(view.center().x, view.bottom() - 34.0),
            vec2(width + 32.0, height + 16.0),
        );
        let radius = pill.height() / 2.0;
        painter.rect_filled(pill, radius, fade(Color32::from_rgb(22, 22, 25), 0.86));
        painter.rect_stroke(
            pill,
            radius,
            Stroke::new(1.0, fade(Color32::WHITE, 0.07)),
            StrokeKind::Inside,
        );

        let mut x = pill.left() + 16.0;
        for galley in galleys {
            let size = galley.size();
            painter.galley(pos2(x, pill.center().y - size.y / 2.0), galley, bright);
            x += size.x + gap;
        }
    }

    /// A small floating card with the app's few preferences.
    fn settings_panel(&mut self, ctx: &egui::Context) {
        let mut edited = self.settings.clone();
        let mut choose_file_types = false;
        let text = |s: &str| {
            egui::RichText::new(s)
                .size(13.0)
                .color(Color32::from_gray(225))
        };
        let row = |ui: &mut egui::Ui, label: &str, control: &mut dyn FnMut(&mut egui::Ui)| {
            ui.horizontal(|ui| {
                ui.set_height(26.0);
                ui.label(text(label));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
            });
        };

        egui::Area::new(egui::Id::unique("settings"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                card().show(ui, |ui| {
                    ui.set_width(300.0);
                    ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
                    ui.spacing_mut().slider_width = 120.0;
                    ui.visuals_mut().selection.bg_fill = ACCENT;

                    ui.label(
                        egui::RichText::new("Settings")
                            .size(15.0)
                            .strong()
                            .color(Color32::from_gray(240)),
                    );
                    ui.add_space(8.0);

                    if GLASS_SUPPORTED {
                        row(ui, "Glass background", &mut |ui| {
                            toggle(ui, &mut edited.glass);
                        });
                        let glass = edited.glass;
                        row(ui, "Transparency", &mut |ui| {
                            ui.add_enabled_ui(glass, |ui| {
                                let percent = (edited.transparency * 100.0).round();
                                ui.add_sized(
                                    [34.0, 18.0],
                                    egui::Label::new(
                                        egui::RichText::new(format!("{percent}%"))
                                            .size(12.0)
                                            .color(Color32::from_gray(150)),
                                    ),
                                );
                                ui.add(
                                    egui::Slider::new(&mut edited.transparency, 0.0..=1.0)
                                        .show_value(false)
                                        .trailing_fill(true),
                                );
                            });
                        });
                    }
                    row(ui, "Two-page comics", &mut |ui| {
                        toggle(ui, &mut edited.spread);
                    });
                    row(ui, "Right-to-left comics (manga)", &mut |ui| {
                        toggle(ui, &mut edited.rtl);
                    });
                    row(ui, "Fit to width", &mut |ui| {
                        toggle(ui, &mut edited.fit_width);
                    });
                    row(ui, "Thumbnail strip", &mut |ui| {
                        toggle(ui, &mut edited.thumbnails);
                    });
                    row(ui, "Sort folders by", &mut |ui| {
                        // Laid out right to left, so add them in reverse.
                        for sort in Sort::ALL.into_iter().rev() {
                            ui.selectable_value(&mut edited.sort, sort, sort.label());
                        }
                    });
                    if assoc::available() {
                        row(ui, "Open files with Glance", &mut |ui| {
                            let label = egui::RichText::new("Choose…").size(12.5);
                            if ui
                                .add(egui::Button::new(label).corner_radius(6.0))
                                .clicked()
                            {
                                choose_file_types = true;
                            }
                        });
                    }
                    row(ui, "Slideshow interval", &mut |ui| {
                        ui.add_sized(
                            [34.0, 18.0],
                            egui::Label::new(
                                egui::RichText::new(format!("{} s", edited.slideshow_secs))
                                    .size(12.0)
                                    .color(Color32::from_gray(150)),
                            ),
                        );
                        ui.add(
                            egui::Slider::new(&mut edited.slideshow_secs, 1.0..=30.0)
                                .step_by(1.0)
                                .show_value(false)
                                .trailing_fill(true),
                        );
                    });
                });
            });

        if choose_file_types {
            self.open_file_types();
        }
        // Changing the page layout has to reload what's on screen.
        if edited.spread != self.settings.spread {
            self.toggle_spread(ctx);
        }
        if edited.fit_width != self.settings.fit_width {
            self.set_fit_width(edited.fit_width);
        }
        if edited.sort != self.settings.sort {
            self.set_sort(edited.sort);
        }
        self.settings = edited;
    }

    /// The right-click menu.
    fn context_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.set_min_width(230.0);
        let chosen = std::cell::Cell::new(None);
        let item = |ui: &mut egui::Ui, label: &str, shortcut: &str, command: Command| {
            let button = egui::Button::new(label).shortcut_text(shortcut);
            if ui.add(button).clicked() {
                chosen.set(Some(command));
                ui.close();
            }
        };
        let cmd = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        };

        if self.shown.is_some() {
            item(ui, "Rotate Right", "R", Command::RotateRight);
            item(ui, "Rotate Left", "⇧R", Command::RotateLeft);
            item(ui, "Flip Horizontal", "H", Command::FlipHorizontal);
            item(ui, "Flip Vertical", "V", Command::FlipVertical);
            ui.separator();
            if self.zoom.is_some() {
                item(ui, "Reset Zoom", "0", Command::FitToWindow);
            } else {
                item(ui, "Actual Size", "1", Command::ActualSize);
            }
            let fit = if self.settings.fit_width {
                "Fit Whole Image"
            } else {
                "Fit to Width"
            };
            item(ui, fit, "W", Command::ToggleFitWidth);
            if self.is_comic() {
                ui.separator();
                // Named for what choosing them does, like the zoom item above.
                let pages = if self.settings.spread {
                    "Single-Page View"
                } else {
                    "Two-Page View"
                };
                item(ui, pages, "D", Command::ToggleSpread);
                let direction = if self.settings.rtl {
                    "Read Left to Right"
                } else {
                    "Read Right to Left"
                };
                item(ui, direction, "M", Command::ToggleDirection);
            }
            if self.items.len() > 1 {
                let slideshow = if self.slideshow {
                    "Stop Slideshow"
                } else {
                    "Start Slideshow"
                };
                item(ui, slideshow, "S", Command::ToggleSlideshow);
            }
            let thumbnails = if self.settings.thumbnails {
                "Hide Thumbnails"
            } else {
                "Show Thumbnails"
            };
            item(ui, thumbnails, "T", Command::ToggleThumbnails);
            if !self.is_comic() && self.items.len() > 1 {
                ui.menu_button("Sort By", |ui| {
                    ui.set_min_width(120.0);
                    for sort in Sort::ALL {
                        let current = if sort == self.settings.sort {
                            "✔"
                        } else {
                            ""
                        };
                        item(ui, sort.label(), current, Command::SortBy(sort));
                    }
                });
            }
            ui.separator();
            item(ui, "Copy Image", &format!("{cmd}C"), Command::Copy);
            item(ui, "Save a Copy…", &format!("{cmd}⇧S"), Command::SaveCopy);
            item(ui, "Image Information", "I", Command::Info);
            if cfg!(target_os = "macos") {
                item(ui, "Show in Finder", "", Command::Reveal);
            }
            if self.can_trash() {
                let keys = if cfg!(target_os = "macos") {
                    "⌘Delete"
                } else {
                    "Del"
                };
                item(ui, "Move to Trash…", keys, Command::Trash);
            }
            ui.separator();
        }
        item(ui, "Open…", "O", Command::Open);
        if !self.history.recents.is_empty() {
            ui.menu_button("Open Recent", |ui| {
                ui.set_min_width(200.0);
                for (index, path) in self.history.recents.iter().enumerate() {
                    item(
                        ui,
                        &elide(&file_name(path), 40),
                        "",
                        Command::OpenRecent(index),
                    );
                }
            });
        }
        item(ui, "Settings…", &format!("{cmd},"), Command::Settings);
        item(ui, "Keyboard Shortcuts", "?", Command::Help);

        if let Some(command) = chosen.get() {
            self.run(command, ctx);
        }
    }

    fn open_file_types(&mut self) {
        self.read_file_types();
        self.panel = Some(Panel::FileTypes);
    }

    /// Ask the system which app opens each group, and drop any pending change
    /// that has now happened (or been waiting too long).
    fn read_file_types(&mut self) {
        self.file_types = assoc::GROUPS.iter().map(assoc::status).collect();
        self.file_types_read_at = self.now;
        let (now, statuses) = (self.now, &self.file_types);
        self.file_types_pending.retain(|&(index, wanted, until)| {
            now < until && statuses.get(index).is_some_and(|s| s.ours != wanted)
        });
    }

    /// Choose which kinds of file open in Glance when double-clicked.
    fn file_types_panel(&mut self, ctx: &egui::Context) {
        // macOS applies a change only once the user has confirmed it in a
        // dialog of its own, so keep checking while the panel is up.
        if self.now - self.file_types_read_at > 1.0 {
            self.read_file_types();
        }
        ctx.request_repaint_after_secs(1.0);

        let mut change = None;
        egui::Area::new(egui::Id::unique("file-types"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                card().show(ui, |ui| {
                    ui.set_width(320.0);
                    ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
                    ui.label(
                        egui::RichText::new("Default File Types")
                            .size(15.0)
                            .strong()
                            .color(Color32::from_gray(240)),
                    );
                    let note = |s: &str| {
                        egui::RichText::new(s)
                            .size(12.5)
                            .color(Color32::from_gray(150))
                    };
                    if !assoc::available() {
                        ui.add_space(4.0);
                        ui.label(note(
                            "This needs the Glance app. Build Glance.app and open it from \
                             there to choose which files it opens.",
                        ));
                        return;
                    }
                    ui.label(note(
                        "Files of these types open in Glance when double-clicked. \
                         macOS asks you to confirm each change.",
                    ));
                    ui.add_space(8.0);

                    for (index, group) in assoc::GROUPS.iter().enumerate() {
                        let status = self.file_types.get(index).cloned().unwrap_or_default();
                        let waiting = self.file_types_pending.iter().any(|p| p.0 == index);
                        ui.horizontal(|ui| {
                            ui.set_height(26.0);
                            ui.label(
                                egui::RichText::new(group.label)
                                    .size(13.0)
                                    .color(Color32::from_gray(225)),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let mut on = status.ours;
                                    if toggle(ui, &mut on).changed() {
                                        change = Some((index, on));
                                    }
                                    if waiting {
                                        ui.label(note("Waiting for you to confirm…"));
                                    } else if let Some(app) =
                                        status.current.filter(|_| !status.ours)
                                    {
                                        // Say who has the job when it isn't us.
                                        ui.label(note(&elide(&app, 22)));
                                    }
                                },
                            );
                        });
                    }
                });
            });

        if let Some((index, on)) = change {
            let group = &assoc::GROUPS[index];
            self.file_types_pending.retain(|p| p.0 != index);
            if assoc::set(group, on) {
                self.file_types_pending.push((index, on, self.now + 120.0));
            } else {
                self.say(if on {
                    "Couldn’t change the default app"
                } else {
                    "No earlier app to hand these back to"
                });
            }
        }
    }

    /// Every shortcut, in one place.
    fn help_panel(&self, ctx: &egui::Context) {
        const SHORTCUTS: &[(&str, &str)] = &[
            ("← →", "Previous / next"),
            ("⇧← ⇧→", "Jump ten"),
            ("Home  End", "First / last"),
            ("Space", "Next"),
            ("Scroll  + −", "Zoom"),
            ("0  1", "Fit / actual size"),
            ("W", "Fit to width"),
            ("↑ ↓  Space", "Scroll a tall page"),
            ("T", "Thumbnails"),
            ("R  ⇧R", "Rotate"),
            ("H  V", "Flip"),
            ("D", "Two-page comics"),
            ("M", "Right-to-left comics"),
            ("S", "Slideshow"),
            ("I", "Image information"),
            ("⌘C", "Copy image"),
            ("⌘⇧S", "Save a copy"),
            ("⌘Delete", "Move to Trash"),
            ("G", "Glass background"),
            ("F", "Full screen"),
            ("O", "Open"),
            ("⌘,", "Settings"),
        ];
        egui::Area::new(egui::Id::unique("help"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                card().show(ui, |ui| {
                    ui.label(
                        egui::RichText::new("Keyboard Shortcuts")
                            .size(15.0)
                            .strong()
                            .color(Color32::from_gray(240)),
                    );
                    ui.add_space(8.0);
                    // Two columns of key and meaning, side by side.
                    let half = SHORTCUTS.len().div_ceil(2);
                    egui::Grid::new("shortcuts")
                        .num_columns(4)
                        .spacing([14.0, 7.0])
                        .show(ui, |ui| {
                            for row in 0..half {
                                for (keys, meaning) in
                                    [SHORTCUTS.get(row), SHORTCUTS.get(row + half)]
                                        .into_iter()
                                        .flatten()
                                {
                                    ui.label(
                                        egui::RichText::new(*keys)
                                            .size(12.5)
                                            .color(Color32::from_gray(235)),
                                    );
                                    ui.label(
                                        egui::RichText::new(format!("{meaning}      "))
                                            .size(12.5)
                                            .color(Color32::from_gray(140)),
                                    );
                                }
                                ui.end_row();
                            }
                        });
                });
            });
    }

    /// Ask before moving the image on screen to the Trash.
    fn confirm_trash_panel(&mut self, ctx: &egui::Context) {
        let name = self
            .items
            .get(self.index)
            .map(Item::title)
            .unwrap_or_default();
        let mut confirmed = false;
        let mut cancelled = false;
        egui::Area::new(egui::Id::unique("confirm-trash"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                card().show(ui, |ui| {
                    ui.set_width(300.0);
                    ui.label(
                        egui::RichText::new(format!("Move “{}” to the Trash?", elide(&name, 30)))
                            .size(14.0)
                            .strong()
                            .color(Color32::from_gray(240)),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new("You can put it back from the Trash.")
                            .size(12.5)
                            .color(Color32::from_gray(150)),
                    );
                    ui.add_space(14.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let text =
                            |s: &str| egui::RichText::new(s).size(13.0).color(Color32::WHITE);
                        let confirm = egui::Button::new(text("Move to Trash"))
                            .fill(ACCENT)
                            .corner_radius(7.0);
                        confirmed = ui.add(confirm).clicked();
                        let cancel = egui::Button::new(text("Cancel"))
                            .fill(Color32::from_gray(70))
                            .corner_radius(7.0);
                        cancelled = ui.add(cancel).clicked();
                    });
                });
            });
        if confirmed {
            self.trash_current(ctx);
        } else if cancelled {
            self.panel = None;
        }
    }

    /// Details of the image (or both pages) on screen.
    fn info_panel(&self, ctx: &egui::Context) {
        let Some(shown) = &self.shown else {
            return;
        };
        let label = |s: &str| {
            egui::RichText::new(s)
                .size(12.5)
                .color(Color32::from_gray(140))
        };
        let value = |s: String| {
            egui::RichText::new(s)
                .size(12.5)
                .color(Color32::from_gray(230))
        };

        egui::Area::new(egui::Id::unique("info"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                card().show(ui, |ui| {
                    ui.set_width(320.0);
                    ui.label(
                        egui::RichText::new("Image Information")
                            .size(15.0)
                            .strong()
                            .color(Color32::from_gray(240)),
                    );
                    for (i, page) in shown.pages.iter().enumerate() {
                        ui.add_space(if i == 0 { 8.0 } else { 14.0 });
                        let megapixels = page.size.x * page.size.y / 1e6;
                        let mut rows = vec![
                            ("Name", elide(&page.info.name, 40)),
                            (
                                if self.is_comic() { "Comic" } else { "Folder" },
                                elide(&page.info.location, 40),
                            ),
                            (
                                "Dimensions",
                                format!("{} × {}  ({megapixels:.1} MP)", page.size.x, page.size.y),
                            ),
                            ("File size", human_size(page.info.file_size)),
                            ("Format", page.info.format.clone()),
                        ];
                        if page.info.frames > 1 {
                            rows.push(("Frames", page.info.frames.to_string()));
                        }
                        for (name, text) in &page.info.details {
                            rows.push((name.as_str(), elide(text, 40)));
                        }
                        egui::Grid::new(("info", i))
                            .num_columns(2)
                            .spacing([18.0, 7.0])
                            .show(ui, |ui| {
                                for (name, text) in rows {
                                    ui.label(label(name));
                                    ui.label(value(text));
                                    ui.end_row();
                                }
                            });
                    }
                });
            });
    }

    /// Where the thumbnail strip goes, if it is showing.
    fn strip_rect(&self, full: Rect) -> Option<Rect> {
        let n = self.items.len();
        if !self.settings.thumbnails || n <= 1 {
            return None;
        }
        let content = n as f32 * (THUMB_CELL + THUMB_GAP) - THUMB_GAP + 2.0 * THUMB_PAD;
        let size = vec2(
            content.min(full.width() - 2.0 * THUMB_MARGIN),
            THUMB_CELL + 2.0 * THUMB_PAD,
        );
        let center = pos2(full.center().x, full.bottom() - THUMB_MARGIN - size.y / 2.0);
        Some(Rect::from_center_size(center, size))
    }

    /// The part of the window the image is laid out in.
    fn image_view(&self, full: Rect) -> Rect {
        if self.strip_rect(full).is_some() {
            Rect::from_min_max(full.min, pos2(full.right(), full.bottom() - THUMB_RESERVED))
        } else {
            full
        }
    }

    /// Draw the thumbnail strip in `bar` and handle clicks on it.
    fn thumbnail_strip(&mut self, ui: &egui::Ui, ctx: &egui::Context, bar: Rect, active: bool) {
        let n = self.items.len();
        let pitch = THUMB_CELL + THUMB_GAP;
        let inner = bar.shrink(THUMB_PAD);

        // A new list means none of the old thumbnails apply.
        let thumbs = self
            .thumbs
            .get_or_insert_with(|| thumbs::Thumbnailer::new(ctx));
        let fresh = self.thumb_list != self.list_id;
        if fresh {
            thumbs.clear();
            self.thumb_cache.clear();
            self.thumb_requested.clear();
            self.thumb_list = self.list_id;
        }
        for done in thumbs.finished() {
            if done.list_id == self.list_id {
                let texture = done
                    .image
                    .map(|image| ctx.load_texture("thumbnail", image, TextureOptions::LINEAR));
                self.thumb_cache.insert(done.index, texture);
            }
        }

        // Keep what is on screen centred, gliding there after a page turn.
        let shown = self.shown.as_ref().map_or(1, |s| s.pages.len());
        let target = self.index as f32 + (shown - 1) as f32 / 2.0;
        if fresh {
            self.strip_pos = target;
        } else if (target - self.strip_pos).abs() > 0.01 {
            let dt = ctx.input(|i| i.stable_dt).min(0.1);
            self.strip_pos += (target - self.strip_pos) * (1.0 - (-dt * 14.0).exp());
            ctx.request_repaint();
        } else {
            self.strip_pos = target;
        }
        let total = n as f32 * pitch - THUMB_GAP;
        let x0 = if total <= inner.width() {
            inner.center().x - total / 2.0
        } else {
            let centred = inner.center().x - (self.strip_pos * pitch + THUMB_CELL / 2.0);
            centred.clamp(inner.right() - total, inner.left())
        };
        let cell = |i: usize| {
            Rect::from_min_size(
                pos2(x0 + i as f32 * pitch, inner.top()),
                Vec2::splat(THUMB_CELL),
            )
        };
        let first = (((inner.left() - x0) / pitch).floor().max(0.0) as usize).min(n - 1);
        let last = (((inner.right() - x0) / pitch).ceil().max(0.0) as usize).min(n);

        let response = ui.interact(bar, egui::Id::unique("thumbnail-strip"), Sense::click());
        let hovered = response
            .hover_pos()
            .map(|p| ((p.x - x0) / pitch).floor())
            .filter(|i| *i >= 0.0 && (*i as usize) < n && active)
            .map(|i| i as usize);
        if hovered.is_some() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let clicked = hovered.filter(|_| response.clicked());

        let painter = ui.painter_at(bar);
        painter.rect_filled(
            bar,
            14.0,
            Color32::from_rgb(22, 22, 25).gamma_multiply(0.86),
        );
        painter.rect_stroke(
            bar,
            14.0,
            Stroke::new(1.0, Color32::from_white_alpha(18)),
            StrokeKind::Inside,
        );
        let clipped = painter.with_clip_rect(inner);
        for i in first..last {
            let rect = cell(i);
            let current = (self.index..self.index + shown).contains(&i);
            match self.thumb_cache.get(&i) {
                Some(Some(texture)) => {
                    // Crop to a square from the middle of the image.
                    let size = texture.size_vec2();
                    let crop = vec2(size.min_elem() / size.x, size.min_elem() / size.y);
                    let uv = Rect::from_center_size(pos2(0.5, 0.5), crop);
                    let dim = if current || hovered == Some(i) {
                        255
                    } else {
                        150
                    };
                    egui::Image::new(texture)
                        .uv(uv)
                        .corner_radius(6.0)
                        .tint(Color32::from_gray(dim))
                        .paint_at(ui, rect.intersect(inner));
                }
                _ => {
                    clipped.rect_filled(rect, 6.0, Color32::from_white_alpha(14));
                }
            }
            if current {
                clipped.rect_stroke(
                    rect,
                    6.0,
                    Stroke::new(1.5, Color32::from_gray(240)),
                    StrokeKind::Inside,
                );
            }
        }

        // Ask for the thumbnails in view (and a few either side) that we
        // don't have yet. The newest request is served first.
        let side = (THUMB_CELL * self.ppp * 2.0) as u32;
        for i in first.saturating_sub(6)..(last + 6).min(n) {
            if self.thumb_cache.contains_key(&i) || !self.thumb_requested.insert(i) {
                continue;
            }
            let item = self.items[i].clone();
            thumbs.request(self.list_id, i, Box::new(move || thumbnail(&item, side)));
        }
        // In a very large folder, let go of thumbnails far from here.
        if self.thumb_cache.len() > 800 {
            let near = |i: &usize| i.abs_diff(self.index) < 300;
            self.thumb_cache.retain(|i, _| near(i));
            self.thumb_requested.retain(near);
        }
        if let Some(index) = clicked {
            self.jump(ctx, index);
        }
    }

    /// Previous / next affordance, shown only while the pointer is near an edge.
    fn paint_chevron(&self, painter: &egui::Painter, view: Rect, left: bool) {
        let x = if left {
            view.left() + 32.0
        } else {
            view.right() - 32.0
        };
        let c = pos2(x, view.center().y);
        painter.circle_filled(c, 18.0, Color32::from_rgb(22, 22, 25).gamma_multiply(0.86));
        let d = if left { -1.0 } else { 1.0 };
        let stroke = Stroke::new(1.5, Color32::from_gray(225));
        let tip = c + vec2(3.0 * d, 0.0);
        painter.line_segment([tip + vec2(-6.0 * d, -6.0), tip], stroke);
        painter.line_segment([tip + vec2(-6.0 * d, 6.0), tip], stroke);
    }
}

impl eframe::App for Viewer {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.glass() {
            [0.0; 4]
        } else {
            BG.to_normalized_gamma_f32()
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // The blur itself is done by the window server; we only switch it on
        // and off, and paint a translucent tint over it.
        if GLASS_SUPPORTED
            && self.blur_applied != Some(self.glass())
            && let Some(window) = frame.winit_window()
        {
            window.set_blur(self.glass());
            self.blur_applied = Some(self.glass());
        }

        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        let strip = self.strip_rect(full);
        let view = self.image_view(full);
        let ppp = ctx.pixels_per_point();
        let now = ctx.input(|i| i.time);
        (self.now, self.view, self.ppp) = (now, view, ppp);
        if self
            .toast
            .as_ref()
            .is_some_and(|(_, since)| now - since > 1.6)
        {
            self.toast = None;
        }

        self.poll_loader(&ctx);
        self.handle_drops(&ctx);
        #[cfg(target_os = "macos")]
        for command in menu::take() {
            self.run(command, &ctx);
        }
        #[cfg(target_os = "macos")]
        if self.menu_recents != self.history.recents {
            menu::set_recents(&self.history.recents);
            self.menu_recents = self.history.recents.clone();
        }
        if self.history_dirty && !self.loading {
            self.history.save();
            self.history_dirty = false;
        }
        if self.slideshow && self.panel.is_none() && !self.loading {
            if now >= self.slide_due {
                self.step(&ctx, 1);
            } else {
                ctx.request_repaint_after_secs((self.slide_due - now) as f32);
            }
        }
        self.handle_keys(&ctx);

        let response = ui.allocate_rect(full, Sense::click_and_drag());
        let pointer = response.hover_pos();
        let menu_open = response.context_menu_opened();
        response.context_menu(|ui| self.context_menu(ui, &ctx));

        let browsable = self.items.len() > 1 && self.panel.is_none() && !menu_open;
        let on_strip = |p: &Pos2| strip.is_some_and(|bar| bar.contains(*p));
        let edge = pointer.filter(|p| browsable && !on_strip(p)).and_then(|p| {
            if p.x < view.left() + EDGE_ZONE {
                Some(-1)
            } else if p.x > view.right() - EDGE_ZONE {
                Some(1)
            } else {
                None
            }
        });

        if self.panel.is_some() {
            // Panels are modal: a click outside one just dismisses it.
            if response.clicked() {
                self.panel = None;
            }
            self.clamp_offset(view, ppp);
        } else if menu_open {
            // Likewise, a click outside the right-click menu only closes it.
            self.clamp_offset(view, ppp);
        } else if self.shown.is_some() {
            // Scrolling reads down a tall page in fit-to-width mode; otherwise
            // it zooms around the pointer, as pinching always does.
            let scroll = ctx.input(|i| i.smooth_scroll_delta().y);
            let pans = self.scrolls();
            if pans {
                self.offset.y += scroll;
            }
            let wheel_zoom = if pans { 1.0 } else { (scroll * 0.006).exp() };
            let factor = ctx.input(|i| i.zoom_delta()) * wheel_zoom;
            if factor != 1.0 {
                let anchor = pointer.unwrap_or(view.center());
                let zoom = self.current_zoom(view, ppp);
                self.zoom_to(zoom * factor, anchor, view, ppp);
            }

            if response.dragged_by(egui::PointerButton::Primary) && (self.zoom.is_some() || pans) {
                self.offset += response.drag_delta();
                ctx.set_cursor_icon(CursorIcon::Grabbing);
            } else if let Some(delta) = edge {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
                if response.clicked() {
                    self.step_towards(&ctx, delta);
                }
            } else if response.double_clicked() {
                let anchor = pointer.unwrap_or(view.center());
                if self.zoom.is_some() {
                    self.zoom = None;
                    self.reset_position();
                } else {
                    self.zoom_to(1.0, anchor, view, ppp);
                }
            }
            self.clamp_offset(view, ppp);
        } else if response.clicked() {
            self.open_dialog(&ctx);
        }

        // Any input keeps the HUD awake.
        let active = ctx.input(|i| {
            i.pointer.delta() != Vec2::ZERO
                || i.pointer.any_down()
                || !i.keys_down.is_empty()
                || i.smooth_scroll_delta() != Vec2::ZERO
                || i.zoom_delta() != 1.0
        });
        if active || self.toast.is_some() {
            self.last_activity = now;
        }
        let idle = now - self.last_activity;
        let hud_alpha = (1.0 - (idle - HUD_VISIBLE_SECS) / HUD_FADE_SECS).clamp(0.0, 1.0) as f32;
        if idle < HUD_VISIBLE_SECS {
            ctx.request_repaint_after_secs((HUD_VISIBLE_SECS - idle) as f32);
        } else if hud_alpha > 0.0 {
            ctx.request_repaint();
        }

        let painter = ui.painter_at(full);
        painter.rect_filled(full, 0.0, self.background());
        if self.shown.is_some() {
            // Keep the image out from under the thumbnail strip.
            self.paint_image(&painter.with_clip_rect(view), view, ppp);
            self.paint_hud(&painter, view, ppp, hud_alpha);
            if let Some(delta) = edge {
                self.paint_chevron(&painter, view, delta < 0);
            }
        } else {
            self.paint_empty(&painter, view);
        }

        if let Some(bar) = strip {
            self.thumbnail_strip(ui, &ctx, bar, browsable);
        }

        // Drop target hint.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            painter.rect_stroke(
                full.shrink(10.0),
                14.0,
                Stroke::new(1.5, Color32::from_white_alpha(70)),
                StrokeKind::Inside,
            );
        }

        match self.panel {
            Some(Panel::Settings) => self.settings_panel(&ctx),
            Some(Panel::Info) if self.shown.is_some() => self.info_panel(&ctx),
            Some(Panel::Info) => self.panel = None,
            Some(Panel::Help) => self.help_panel(&ctx),
            Some(Panel::ConfirmTrash) => self.confirm_trash_panel(&ctx),
            Some(Panel::FileTypes) => self.file_types_panel(&ctx),
            None => {}
        }
        // Save once a change has settled (not on every frame of a slider drag).
        if self.settings != self.saved && !ctx.input(|i| i.pointer.any_down()) {
            self.settings.save();
            self.saved = self.settings.clone();
        }
    }
}

// -------------------------------------------------------------------- helpers

/// macOS's system blue, in its dark-mode shade.
const ACCENT: Color32 = Color32::from_rgb(10, 132, 255);

/// The frame shared by the floating panels.
fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(34, 34, 38, 242))
        .stroke(Stroke::new(1.0, Color32::from_white_alpha(20)))
        .corner_radius(14.0)
        .inner_margin(20.0)
        .shadow(egui::Shadow {
            offset: [0, 14],
            blur: 44,
            spread: 0,
            color: Color32::from_black_alpha(120),
        })
}

/// Make egui's pop-up menus match the rest of the app: dark, rounded, with
/// the row under the pointer highlighted in the accent colour.
fn style_menus(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        style.spacing.menu_margin = egui::Margin::same(6);
        style.spacing.button_padding = vec2(10.0, 5.0);
        let visuals = &mut style.visuals;
        visuals.menu_corner_radius = 10.0.into();
        visuals.window_fill = Color32::from_rgb(38, 38, 42);
        visuals.window_stroke = Stroke::new(1.0, Color32::from_white_alpha(22));
        visuals.popup_shadow = egui::Shadow {
            offset: [0, 10],
            blur: 30,
            spread: 0,
            color: Color32::from_black_alpha(110),
        };
        for state in [&mut visuals.widgets.hovered, &mut visuals.widgets.active] {
            state.weak_bg_fill = ACCENT;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0, Color32::WHITE);
            state.corner_radius = 6.0.into();
            state.expansion = 0.0;
        }
    });
}

/// A byte count the way Finder shows it: `340 KB`, `1.2 MB`.
fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if value < 10.0 && unit > 0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// An on/off switch in the style of the system's.
fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let off = Color32::from_gray(78);
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    let track = Color32::from_rgb(
        mix(off.r(), ACCENT.r()),
        mix(off.g(), ACCENT.g()),
        mix(off.b(), ACCENT.b()),
    );
    let radius = rect.height() / 2.0;
    ui.painter().rect_filled(rect, radius, track);
    let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
    ui.painter()
        .circle_filled(pos2(x, rect.center().y), radius - 2.0, Color32::WHITE);
    response
}

/// Read and decode one item, or two that are candidates for a spread.
///
/// Two pages are only shown together when both are upright: a landscape page
/// is already a double-page scan, so it gets the screen to itself. When a pair
/// is split, `keep_last` says which page to show — the first when turning
/// forwards, the last when turning back. Returns the pages to show and the
/// offset of the first of them within `items`.
fn fetch(items: &[Item], keep_last: bool, max_side: u32) -> Result<(usize, Vec<Decoded>), String> {
    let mut pages: Vec<_> = items
        .iter()
        .map(|item| {
            let bytes = item.read()?;
            decode(&bytes, item.format_hint(), max_side)
        })
        .collect();

    let upright = |page: &Result<Decoded, String>| matches!(page, Ok(d) if d.size[0] <= d.size[1]);
    if pages.len() > 1 && !pages.iter().all(upright) {
        let keep = if keep_last { pages.len() - 1 } else { 0 };
        return pages.swap_remove(keep).map(|page| (keep, vec![page]));
    }
    let pages: Result<Vec<_>, _> = pages.into_iter().collect();
    pages.map(|pages| (0, pages))
}

/// Decode an image held in memory. `hint` is a file name whose extension is
/// used when the format can't be recognised from the bytes alone.
fn decode(bytes: &[u8], hint: &Path, max_side: u32) -> Result<Decoded, String> {
    let mut decoded = decode_pixels(bytes, hint, max_side)?;
    decoded.file_size = bytes.len() as u64;
    decoded.format = image::guess_format(bytes)
        .map(|format| format!("{format:?}").to_uppercase())
        .ok()
        .or_else(|| Some(hint.extension()?.to_str()?.to_uppercase()))
        .unwrap_or_else(|| "Unknown".into());
    decoded.details = photo_details(bytes);
    Ok(decoded)
}

fn decode_pixels(bytes: &[u8], hint: &Path, max_side: u32) -> Result<Decoded, String> {
    let result = decode_with_image(bytes, hint, max_side);

    // Whatever the `image` crate can't read (HEIC and AVIF in particular), the OS might.
    #[cfg(target_os = "macos")]
    if result.is_err()
        && let Some(px) = imageio::decode(bytes, max_side)
    {
        return Ok(Decoded {
            frames: vec![Frame {
                pixels: ColorImage::from_rgba_premultiplied([px.width, px.height], &px.rgba),
                delay: 0.0,
            }],
            size: px.full_size,
            format: String::new(),
            file_size: 0,
            details: Vec::new(),
        });
    }

    result
}

/// When the camera took the picture and how, if the file says.
fn photo_details(bytes: &[u8]) -> Vec<(String, String)> {
    use exif::{In, Tag};

    let Ok(data) = exif::Reader::new().read_from_container(&mut std::io::Cursor::new(bytes)) else {
        return Vec::new();
    };
    let field = |tag| {
        let field = data.get_field(tag, In::PRIMARY)?;
        let text = field.display_value().with_unit(&data).to_string();
        let text = text.trim_matches('"').trim().to_owned();
        (!text.is_empty()).then_some(text)
    };

    let mut details = Vec::new();
    let mut add = |label: &str, value: Option<String>| {
        if let Some(value) = value {
            details.push((label.to_owned(), value));
        }
    };
    add("Taken", field(Tag::DateTimeOriginal));
    let camera: Vec<String> = [field(Tag::Make), field(Tag::Model)]
        .into_iter()
        .flatten()
        .collect();
    add("Camera", (!camera.is_empty()).then(|| camera.join(" ")));
    add("Lens", field(Tag::LensModel));
    let exposure: Vec<String> = [
        field(Tag::ExposureTime),
        field(Tag::FNumber),
        field(Tag::PhotographicSensitivity).map(|iso| format!("ISO {iso}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    add(
        "Exposure",
        (!exposure.is_empty()).then(|| exposure.join("  ·  ")),
    );
    add("Focal length", field(Tag::FocalLength));
    details
}

/// The frames of an animated GIF, PNG or WebP — or `None` for anything that
/// should be shown as a still image.
fn decode_animation(bytes: &[u8], max_side: u32) -> Option<Vec<Frame>> {
    use image::AnimationDecoder as _;
    use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};

    /// Stop decoding frames past this much pixel data, so that a huge
    /// animation plays its opening seconds rather than exhausting memory.
    const BUDGET: usize = 384 << 20;

    let cursor = || std::io::Cursor::new(bytes);
    let frames = match image::guess_format(bytes).ok()? {
        image::ImageFormat::Gif => GifDecoder::new(cursor()).ok()?.into_frames(),
        image::ImageFormat::Png => {
            let decoder = PngDecoder::new(cursor()).ok()?;
            if !decoder.is_apng().ok()? {
                return None;
            }
            decoder.apng().ok()?.into_frames()
        }
        image::ImageFormat::WebP => {
            let decoder = WebPDecoder::new(cursor()).ok()?;
            if !decoder.has_animation() {
                return None;
            }
            decoder.into_frames()
        }
        _ => return None,
    };

    let mut out = Vec::new();
    let mut used = 0;
    for frame in frames {
        let Ok(frame) = frame else {
            break; // keep what decoded cleanly
        };
        let (numer, denom) = frame.delay().numer_denom_ms();
        let millis = if denom == 0 {
            0.0
        } else {
            numer as f32 / denom as f32
        };
        // Like browsers, treat "as fast as possible" as ten frames a second.
        let delay = if millis < 20.0 { 0.1 } else { millis / 1000.0 };
        let buffer = frame.into_buffer();
        if buffer.width().max(buffer.height()) > max_side {
            return None;
        }
        used += buffer.as_raw().len();
        if used > BUDGET {
            break;
        }
        let size = [buffer.width() as usize, buffer.height() as usize];
        out.push(Frame {
            pixels: ColorImage::from_rgba_unmultiplied(size, buffer.as_raw()),
            delay,
        });
    }
    (out.len() > 1).then_some(out)
}

/// The largest image side the GPU can hold as one texture.
fn max_texture_side(ctx: &egui::Context) -> u32 {
    ctx.input(|i| i.max_texture_side).clamp(1024, 16384) as u32
}

/// A small version of `item`, at least `side` pixels along its shorter edge
/// where the image allows.
fn thumbnail(item: &Item, side: u32) -> Option<ColorImage> {
    let bytes = item.read().ok()?;
    // The system decoder is much the quicker at this: it can decode straight
    // to a small size, and use a thumbnail embedded in the file.
    #[cfg(target_os = "macos")]
    if let Some(px) = imageio::decode(&bytes, side * 2) {
        return Some(ColorImage::from_rgba_premultiplied(
            [px.width, px.height],
            &px.rgba,
        ));
    }
    let image = load_with_image(&bytes, item.format_hint()).ok()?;
    let small = image.thumbnail(side * 2, side * 2).into_rgba8();
    Some(ColorImage::from_rgba_unmultiplied(
        [small.width() as usize, small.height() as usize],
        small.as_raw(),
    ))
}

/// Sort image files for browsing.
fn sort_files(files: &mut [PathBuf], sort: Sort) {
    let by_name = |a: &PathBuf, b: &PathBuf| natural_cmp(&file_name(a), &file_name(b));
    files.sort_by(by_name);
    // The remaining orders are stable sorts on top of that, so ties stay in
    // name order. Files whose details can't be read go last.
    match sort {
        Sort::Name => {}
        Sort::Date => files.sort_by_cached_key(|path| {
            let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
            std::cmp::Reverse(modified)
        }),
        Sort::Size => files.sort_by_cached_key(|path| {
            std::cmp::Reverse(std::fs::metadata(path).map(|m| m.len()).ok())
        }),
    }
}

/// A file name to suggest when saving a copy of `name`.
fn copy_name(name: &str, edited: bool) -> String {
    const WRITABLE: &[&str] = &["png", "jpg", "jpeg", "webp", "tif", "tiff", "bmp"];
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .filter(|e| WRITABLE.contains(&e.as_str()))
        .unwrap_or_else(|| "png".into());
    let suffix = if edited { "edited" } else { "copy" };
    format!("{stem} {suffix}.{extension}")
}

/// Write `item` to `dest` at full resolution, turned and mirrored the way it
/// is on screen. The format follows `dest`'s extension.
fn export(item: &Item, rotation: u8, flip: [bool; 2], dest: &Path) -> Result<(), String> {
    use image::DynamicImage;

    let bytes = item.read()?;
    let mut image = load_dynamic(&bytes, item.format_hint())?;
    image = match rotation % 4 {
        1 => image.rotate90(),
        2 => image.rotate180(),
        3 => image.rotate270(),
        _ => image,
    };
    if flip[0] {
        image = image.fliph();
    }
    if flip[1] {
        image = image.flipv();
    }
    let extension = dest
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .unwrap_or_default();
    // JPEG has no transparency; everything else is written as 8-bit RGBA.
    let image = if matches!(extension.as_str(), "jpg" | "jpeg") {
        DynamicImage::ImageRgb8(image.to_rgb8())
    } else {
        DynamicImage::ImageRgba8(image.to_rgba8())
    };
    image.save(dest).map_err(describe)
}

/// Decode a still image at full resolution, for saving rather than display.
fn load_dynamic(bytes: &[u8], hint: &Path) -> Result<image::DynamicImage, String> {
    let result = load_with_image(bytes, hint);

    #[cfg(target_os = "macos")]
    if result.is_err()
        && let Some(px) = imageio::decode(bytes, 16384)
    {
        // ImageIO hands back premultiplied pixels; files store them straight.
        let mut rgba = px.rgba;
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let alpha = pixel[3] as u32;
            if alpha > 0 && alpha < 255 {
                for channel in &mut pixel[..3] {
                    *channel = ((*channel as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
        if let Some(image) = image::RgbaImage::from_raw(px.width as u32, px.height as u32, rgba) {
            return Ok(image::DynamicImage::ImageRgba8(image));
        }
    }

    result
}

/// Move a file to the system Trash. Returns whether it worked.
fn move_to_trash(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        // Ask the system directly rather than scripting Finder, which would
        // need the user's permission to control another app.
        use trash::macos::{DeleteMethod, TrashContextExtMacos as _};
        let mut context = trash::TrashContext::default();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete(path).is_ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        trash::delete(path).is_ok()
    }
}

fn decode_with_image(bytes: &[u8], hint: &Path, max_side: u32) -> Result<Decoded, String> {
    if let Some(frames) = decode_animation(bytes, max_side) {
        let [width, height] = frames[0].pixels.size;
        return Ok(Decoded {
            frames,
            size: [width as u32, height as u32],
            format: String::new(),
            file_size: 0,
            details: Vec::new(),
        });
    }

    let mut img = load_with_image(bytes, hint)?;
    let size = [img.width(), img.height()];
    if size[0].max(size[1]) > max_side {
        img = img.resize(max_side, max_side, image::imageops::FilterType::Triangle);
    }
    let rgba = img.into_rgba8();
    let pixels = ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    );
    Ok(Decoded {
        frames: vec![Frame { pixels, delay: 0.0 }],
        size,
        format: String::new(),
        file_size: 0,
        details: Vec::new(),
    })
}

/// Decode a still image with the `image` crate, upright per its EXIF data.
fn load_with_image(bytes: &[u8], hint: &Path) -> Result<image::DynamicImage, String> {
    use image::ImageDecoder as _;

    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    if let Ok(format) = image::ImageFormat::from_path(hint) {
        reader.set_format(format);
    }
    // The contents win over the extension whenever they're recognisable.
    let reader = reader.with_guessed_format().map_err(|e| e.to_string())?;
    let mut decoder = reader.into_decoder().map_err(describe)?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(describe)?;
    image.apply_orientation(orientation);
    if image.width() == 0 || image.height() == 0 {
        return Err("Image is empty".into());
    }
    Ok(image)
}

fn describe(error: image::ImageError) -> String {
    match error {
        image::ImageError::Unsupported(_) => "Unsupported format".into(),
        image::ImageError::IoError(e) => e.to_string(),
        image::ImageError::Limits(_) => "Image is too large".into(),
        _ => "The file appears to be damaged".into(),
    }
}

/// Work out what opening `path` should show: the list to browse, and where in
/// it to start. Errors are messages for the empty state.
#[cfg(test)]
fn gather(path: &Path) -> Result<(Vec<Item>, usize), String> {
    gather_sorted(path, Sort::Name)
}

fn gather_sorted(path: &Path, sort: Sort) -> Result<(Vec<Item>, usize), String> {
    let name = file_name(path);

    if path.is_dir() {
        let images = list_images(path, sort);
        if !images.is_empty() {
            return Ok((images.into_iter().map(Item::File).collect(), 0));
        }
        // A folder of nothing but comics opens the first one.
        return match list_files(path, archive::is_archive).first() {
            Some(comic) => gather_sorted(comic, sort),
            None => Err(format!("No images in {name}")),
        };
    }

    if archive::is_archive(path) {
        let entries = archive::entries(path).map_err(|e| format!("Couldn’t open {name}\n{e}"))?;
        let mut pages: Vec<_> = entries.into_iter().filter(|e| is_page(&e.name)).collect();
        if pages.is_empty() {
            return Err(format!("No images in {name}"));
        }
        pages.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        let archive = Arc::new(path.to_path_buf());
        let items = pages
            .into_iter()
            .map(|entry| Item::Page {
                archive: archive.clone(),
                entry,
            })
            .collect();
        return Ok((items, 0));
    }

    let mut files = path
        .parent()
        .map(|dir| list_images(dir, sort))
        .unwrap_or_default();
    let index = match files.iter().position(|f| f == path) {
        Some(i) => i,
        None => {
            // Not a known extension (or unreadable folder): try it anyway.
            files.push(path.to_path_buf());
            files.len() - 1
        }
    };
    Ok((files.into_iter().map(Item::File).collect(), index))
}

/// Whether an archive entry is a page, rather than metadata or OS clutter
/// such as `__MACOSX/._001.jpg`.
fn is_page(name: &str) -> bool {
    is_image(Path::new(name))
        && !name
            .split('/')
            .any(|part| part.starts_with('.') || part == "__MACOSX")
}

fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

fn list_images(dir: &Path, sort: Sort) -> Vec<PathBuf> {
    let mut files = list_files(dir, is_image);
    sort_files(&mut files, sort);
    files
}

/// The visible files in `dir` that `wanted` accepts, in natural order.
fn list_files(dir: &Path, wanted: fn(&Path) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| wanted(p) && p.is_file() && !file_name(p).starts_with('.'))
        .collect();
    files.sort_by(|a, b| natural_cmp(&file_name(a), &file_name(b)));
    files
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Shorten long names in the middle: `a-very-long…name.png`.
fn elide(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_owned();
    }
    let keep = max - 1;
    let head = keep * 2 / 3;
    let tail = keep - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// Case-insensitive ordering that sorts `img2` before `img10`.
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut a = a.chars().peekable();
    let mut b = b.chars().peekable();
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                    let mut n: u128 = 0;
                    while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
                        n = n.saturating_mul(10).saturating_add(d as u128);
                        it.next();
                    }
                    n
                };
                let (nx, ny) = (number(&mut a), number(&mut b));
                if nx != ny {
                    return nx.cmp(&ny);
                }
            }
            (Some(x), Some(y)) => {
                let (lx, ly) = (x.to_lowercase().next(), y.to_lowercase().next());
                if lx != ly {
                    return lx.cmp(&ly);
                }
                a.next();
                b.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_a_folder_shows_its_first_image() {
        let dir = std::env::temp_dir().join(format!("glance-test-{}", std::process::id()));
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        for name in ["img10.png", "img2.png", "Zebra.png"] {
            image::RgbaImage::new(3, 2).save(dir.join(name)).unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "not an image").unwrap();

        let ctx = egui::Context::default();
        let mut viewer = Viewer::empty();
        viewer.open(&ctx, &dir);
        let names: Vec<_> = viewer.items.iter().map(Item::label).collect();
        assert_eq!(names, ["img2.png", "img10.png", "Zebra.png"]);
        assert_eq!(viewer.index, 0);

        let loaded = viewer
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(loaded.label, "img2.png");
        assert_eq!(loaded.result.unwrap().1[0].size, [3, 2]);

        viewer.open(&ctx, &empty);
        assert!(viewer.items.is_empty());
        assert_eq!(viewer.error.as_deref(), Some("No images in empty"));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    /// Page names of a comic, and the pixel size of each decoded page.
    fn pages(path: &Path) -> (Vec<String>, Vec<[u32; 2]>) {
        let (items, index) = gather(path).unwrap();
        assert_eq!(index, 0);
        let names = items
            .iter()
            .map(|item| match item {
                Item::Page { entry, .. } => entry.name.clone(),
                Item::File(_) => panic!("expected a page"),
            })
            .collect();
        let sizes = items
            .iter()
            .map(|item| {
                let bytes = item.read().unwrap();
                decode(&bytes, item.format_hint(), 4096).unwrap().size
            })
            .collect();
        (names, sizes)
    }

    #[test]
    fn cbz_pages_in_reading_order() {
        let (names, sizes) = pages(&fixture("pages.cbz"));
        assert_eq!(names, ["Issue 1/2.png", "Issue 1/3.png", "Issue 1/10.png"]);
        assert_eq!(sizes, [[2, 1], [3, 1], [10, 1]]);
    }

    #[test]
    fn cbr_pages_in_reading_order() {
        let (names, sizes) = pages(&fixture("pages.cbr"));
        assert_eq!(names, ["2.png", "3.png", "10.png"]);
        assert_eq!(sizes, [[2, 1], [3, 1], [10, 1]]);
    }

    #[test]
    fn archive_format_comes_from_contents_not_extension() {
        let dir = std::env::temp_dir().join(format!("glance-comic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A zip named .cbr, a RAR named .cbz, and something that is neither.
        std::fs::copy(fixture("pages.cbz"), dir.join("zip.cbr")).unwrap();
        std::fs::copy(fixture("pages.cbr"), dir.join("rar.cbz")).unwrap();
        std::fs::write(dir.join("bogus.cbz"), "hello").unwrap();

        assert_eq!(pages(&dir.join("zip.cbr")).1, [[2, 1], [3, 1], [10, 1]]);
        assert_eq!(pages(&dir.join("rar.cbz")).1, [[2, 1], [3, 1], [10, 1]]);
        assert_eq!(
            gather(&dir.join("bogus.cbz")).unwrap_err(),
            "Couldn’t open bogus.cbz\nNot a zip or RAR archive"
        );

        // A folder holding only comics opens the first one.
        std::fs::remove_file(dir.join("bogus.cbz")).unwrap();
        let (items, _) = gather(&dir).unwrap();
        assert_eq!(items[0].label(), "rar.cbz");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn opening_a_comic_loads_its_first_page() {
        let ctx = egui::Context::default();
        let mut viewer = Viewer::empty();
        viewer.open(&ctx, &fixture("pages.cbz"));
        assert_eq!(viewer.items.len(), 3);

        let loaded = viewer
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(loaded.label, "pages.cbz");
        assert_eq!(loaded.result.unwrap().1[0].size, [2, 1]);
    }

    /// Wait for the load in flight and return the page numbers on screen.
    fn settle(viewer: &mut Viewer, ctx: &egui::Context) -> Vec<usize> {
        for _ in 0..2000 {
            viewer.poll_loader(ctx);
            if !viewer.loading {
                let count = viewer
                    .shown
                    .as_ref()
                    .expect("page failed to load")
                    .pages
                    .len();
                return (viewer.index..viewer.index + count).collect();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("load never finished");
    }

    /// `spread.cbz` has eight pages, all upright except page 4.
    #[test]
    fn comics_turn_two_pages_at_a_time() {
        let ctx = egui::Context::default();
        let mut viewer = Viewer::empty();
        viewer.open(&ctx, &fixture("spread.cbz"));
        let turn = |viewer: &mut Viewer, delta| {
            viewer.step(&ctx, delta);
            settle(viewer, &ctx)
        };

        // Forwards: cover alone, then pairs, with the landscape page on its own.
        assert_eq!(settle(&mut viewer, &ctx), [0]);
        assert_eq!(turn(&mut viewer, 1), [1, 2]);
        assert_eq!(turn(&mut viewer, 1), [3]);
        assert_eq!(turn(&mut viewer, 1), [4]);
        assert_eq!(turn(&mut viewer, 1), [5, 6]);
        assert_eq!(turn(&mut viewer, 1), [7]);
        assert_eq!(turn(&mut viewer, 1), [0]);

        // Backwards, wrapping from the cover to the end.
        assert_eq!(turn(&mut viewer, -1), [7]);
        assert_eq!(turn(&mut viewer, -1), [5, 6]);
        assert_eq!(turn(&mut viewer, -1), [4]);

        // A second turn made while the first is still loading is not lost.
        viewer.step(&ctx, 1);
        viewer.step(&ctx, 1);
        assert_eq!(settle(&mut viewer, &ctx), [7]);

        // Single-page mode steps one at a time; switching back realigns.
        viewer.toggle_spread(&ctx);
        assert_eq!(settle(&mut viewer, &ctx), [7]);
        assert_eq!(turn(&mut viewer, -1), [6]);
        viewer.toggle_spread(&ctx);
        assert_eq!(settle(&mut viewer, &ctx), [5, 6]);
    }

    #[test]
    fn spread_size_matches_page_heights() {
        let ctx = egui::Context::default();
        let page = |w, h| Page {
            frames: vec![(
                ctx.load_texture("t", ColorImage::example(), TextureOptions::LINEAR),
                0.0,
            )],
            size: vec2(w, h),
            info: PageInfo {
                name: String::new(),
                location: String::new(),
                format: String::new(),
                file_size: 0,
                frames: 1,
                details: Vec::new(),
            },
        };
        let shown = Shown {
            pages: vec![page(100.0, 200.0), page(300.0, 400.0)],
            name: String::new(),
        };
        // The shorter page is scaled up to 400 tall, making it 200 wide.
        assert_eq!(shown.size(), vec2(500.0, 400.0));
    }

    #[test]
    fn corrupt_images_are_an_error_not_a_crash() {
        for bytes in [&b"garbage"[..], b"\x89PNG\r\n\x1a\nnot really", b""] {
            assert!(decode(bytes, Path::new("page.png"), 4096).is_err());
        }
    }

    #[test]
    fn sizes_read_like_finder() {
        assert_eq!(human_size(512), "512 bytes");
        assert_eq!(human_size(340_000), "340 KB");
        assert_eq!(human_size(1_234_567), "1.2 MB");
        assert_eq!(human_size(48_000_000), "48 MB");
    }

    #[test]
    fn pages_carry_their_details() {
        let ctx = egui::Context::default();
        let mut viewer = Viewer::empty();
        viewer.open(&ctx, &fixture("spread.cbz"));
        settle(&mut viewer, &ctx);
        let info = &viewer.shown.as_ref().unwrap().pages[0].info;
        assert_eq!(info.name, "000.png");
        assert_eq!(info.location, "spread.cbz");
        assert_eq!(info.format, "PNG");
        assert!(info.file_size > 0);
    }

    #[test]
    fn right_to_left_swaps_which_side_is_next() {
        let ctx = egui::Context::default();
        let mut viewer = Viewer::empty();
        viewer.settings.rtl = true;
        viewer.open(&ctx, &fixture("spread.cbz"));
        assert_eq!(settle(&mut viewer, &ctx), [0]);
        // Towards the left is forwards...
        viewer.step_towards(&ctx, -1);
        assert_eq!(settle(&mut viewer, &ctx), [1, 2]);
        // ...and towards the right goes back.
        viewer.step_towards(&ctx, 1);
        assert_eq!(settle(&mut viewer, &ctx), [0]);
    }

    #[test]
    fn animations_keep_their_frames_and_timing() {
        use image::codecs::gif::GifEncoder;
        use image::{Delay, Frame as GifFrame, Rgba, RgbaImage};

        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            for (shade, millis) in [(40, 100), (200, 250), (120, 0)] {
                let image = RgbaImage::from_pixel(4, 3, Rgba([shade, shade, shade, 255]));
                let delay = Delay::from_numer_denom_ms(millis, 1);
                encoder
                    .encode_frame(GifFrame::from_parts(image, 0, 0, delay))
                    .unwrap();
            }
        }
        let decoded = decode(&bytes, Path::new("clip.gif"), 4096).unwrap();
        assert_eq!(decoded.size, [4, 3]);
        assert_eq!(decoded.format, "GIF");
        let delays: Vec<f32> = decoded.frames.iter().map(|f| f.delay).collect();
        // A zero delay plays at ten frames a second, as browsers do.
        assert_eq!(delays, [0.1, 0.25, 0.1]);

        // Playback picks the right frame for the time and loops.
        let ctx = egui::Context::default();
        let page = Page {
            frames: decoded
                .frames
                .into_iter()
                .map(|f| {
                    (
                        ctx.load_texture("f", f.pixels, TextureOptions::LINEAR),
                        f.delay,
                    )
                })
                .collect(),
            size: vec2(4.0, 3.0),
            info: PageInfo {
                name: String::new(),
                location: String::new(),
                format: String::new(),
                file_size: 0,
                frames: 3,
                details: Vec::new(),
            },
        };
        let frame = |t: f64| {
            let (texture, _) = page.frame_at(t);
            page.frames
                .iter()
                .position(|(f, _)| f.id() == texture.id())
                .unwrap()
        };
        assert_eq!(
            [frame(0.0), frame(0.05), frame(0.2), frame(0.4)],
            [0, 0, 1, 2]
        );
        assert_eq!(frame(0.45 + 0.05), 0); // one full loop later
    }

    #[test]
    fn first_last_and_jumps() {
        let ctx = egui::Context::default();
        let mut viewer = Viewer::empty();
        viewer.open(&ctx, &fixture("spread.cbz"));
        settle(&mut viewer, &ctx);

        viewer.run(Command::Last, &ctx);
        assert_eq!(settle(&mut viewer, &ctx), [7]);
        viewer.run(Command::First, &ctx);
        assert_eq!(settle(&mut viewer, &ctx), [0]);
        viewer.skip(&ctx, 5); // page 5 starts the 5–6 spread
        assert_eq!(settle(&mut viewer, &ctx), [5, 6]);
        viewer.skip(&ctx, 100);
        assert_eq!(settle(&mut viewer, &ctx), [7]);
        viewer.skip(&ctx, -100);
        assert_eq!(settle(&mut viewer, &ctx), [0]);
    }

    #[test]
    fn comics_reopen_where_they_were_left() {
        let ctx = egui::Context::default();
        let mut viewer = Viewer::empty();
        viewer.open(&ctx, &fixture("spread.cbz"));
        settle(&mut viewer, &ctx);
        viewer.step(&ctx, 1);
        viewer.step(&ctx, 1);
        assert_eq!(settle(&mut viewer, &ctx), [3]);

        // Look at something else, then come back.
        viewer.open(&ctx, &fixture("pages.cbz"));
        settle(&mut viewer, &ctx);
        viewer.open(&ctx, &fixture("spread.cbz"));
        assert_eq!(settle(&mut viewer, &ctx), [3]);

        let recents: Vec<_> = viewer
            .history
            .recents
            .iter()
            .map(|p| file_name(p))
            .collect();
        assert_eq!(recents, ["spread.cbz", "pages.cbz"]);
    }

    #[test]
    fn removing_an_image_shows_its_neighbour() {
        let dir = std::env::temp_dir().join(format!("glance-remove-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.png", "b.png", "c.png"] {
            image::RgbaImage::new(2, 2).save(dir.join(name)).unwrap();
        }
        let ctx = egui::Context::default();
        let mut viewer = Viewer::empty();
        viewer.open(&ctx, &dir.join("c.png"));
        settle(&mut viewer, &ctx);
        assert!(viewer.can_trash());

        let name = |viewer: &Viewer| viewer.items[viewer.index].title();
        viewer.forget_current(&ctx); // last one: step back to b
        settle(&mut viewer, &ctx);
        assert_eq!(name(&viewer), "b.png");
        viewer.forget_current(&ctx);
        settle(&mut viewer, &ctx);
        assert_eq!(name(&viewer), "a.png");
        viewer.forget_current(&ctx); // nothing left
        assert!(viewer.items.is_empty() && viewer.shown.is_none());
        assert!(viewer.error.as_deref().unwrap().starts_with("No images in"));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_next_image_is_decoded_ahead_of_time() {
        let ctx = egui::Context::default();
        let mut viewer = Viewer::empty();
        viewer.open(&ctx, &fixture("spread.cbz"));
        assert_eq!(settle(&mut viewer, &ctx), [0]);

        // Showing the cover starts decoding the first spread in the background.
        let key = (viewer.list_id, 1, 2, false);
        assert_eq!(viewer.pre_pending, Some(key));
        for _ in 0..2000 {
            viewer.poll_loader(&ctx);
            if viewer.ready.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(viewer.ready.as_ref().map(|ready| ready.key), Some(key));

        // Turning the page then needs no waiting at all.
        viewer.step(&ctx, 1);
        assert!(!viewer.loading);
        assert_eq!(viewer.index, 1);
        assert_eq!(viewer.shown.as_ref().unwrap().pages.len(), 2);
    }

    #[test]
    fn folders_can_be_sorted_by_date_or_size() {
        let dir = std::env::temp_dir().join(format!("glance-sort-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Bigger images make bigger files; each is written a moment after the last.
        for (name, side) in [("b.png", 40), ("a.png", 10), ("c.png", 90)] {
            let image = image::RgbaImage::from_fn(side, side, |x, y| {
                image::Rgba([(x * 7) as u8, (y * 13) as u8, (x * y) as u8, 255])
            });
            image.save(dir.join(name)).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        let names = |sort| -> Vec<String> {
            list_images(&dir, sort)
                .iter()
                .map(|p| file_name(p))
                .collect()
        };
        assert_eq!(names(Sort::Name), ["a.png", "b.png", "c.png"]);
        assert_eq!(names(Sort::Date), ["c.png", "a.png", "b.png"]); // newest first
        assert_eq!(names(Sort::Size), ["c.png", "b.png", "a.png"]); // largest first

        // Re-sorting while browsing stays on the same image.
        let ctx = egui::Context::default();
        let mut viewer = Viewer::empty();
        viewer.open(&ctx, &dir.join("b.png"));
        settle(&mut viewer, &ctx);
        assert_eq!(viewer.index, 1);
        viewer.set_sort(Sort::Date);
        assert_eq!(viewer.items[viewer.index].title(), "b.png");
        assert_eq!(viewer.index, 2);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saved_copies_keep_rotation_and_flip() {
        let dir = std::env::temp_dir().join(format!("glance-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Two pixels side by side: red on the left, blue on the right.
        let (red, blue) = (image::Rgba([255, 0, 0, 255]), image::Rgba([0, 0, 255, 255]));
        let mut source = image::RgbaImage::new(2, 1);
        source.put_pixel(0, 0, red);
        source.put_pixel(1, 0, blue);
        source.save(dir.join("in.png")).unwrap();
        let item = Item::File(dir.join("in.png"));

        // A quarter turn clockwise stands it on end, red on top.
        export(&item, 1, [false; 2], &dir.join("turned.png")).unwrap();
        let turned = image::open(dir.join("turned.png")).unwrap().to_rgba8();
        assert_eq!(turned.dimensions(), (1, 2));
        assert_eq!(
            [*turned.get_pixel(0, 0), *turned.get_pixel(0, 1)],
            [red, blue]
        );

        // Mirrored and converted to another format.
        export(&item, 0, [true, false], &dir.join("mirrored.bmp")).unwrap();
        let mirrored = image::open(dir.join("mirrored.bmp")).unwrap().to_rgba8();
        assert_eq!(
            [*mirrored.get_pixel(0, 0), *mirrored.get_pixel(1, 0)],
            [blue, red]
        );

        assert_eq!(copy_name("holiday.JPG", false), "holiday copy.jpg");
        assert_eq!(copy_name("scan.heic", true), "scan edited.png");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fit_to_width_starts_at_the_top_and_scrolls() {
        let ctx = egui::Context::default();
        let mut viewer = Viewer::empty();
        viewer.settings.fit_width = true;
        // The stand-in window is 1100 × 720; page 7 of the fixture is 1 × 9,
        // so filling the width makes it 9900 tall.
        viewer.open(&ctx, &fixture("spread.cbz"));
        settle(&mut viewer, &ctx);
        viewer.settings.spread = false;
        viewer.run(Command::Last, &ctx);
        settle(&mut viewer, &ctx);

        let slack = viewer.slack(viewer.view, viewer.ppp).y;
        assert_eq!(slack, (9900.0 - 720.0) / 2.0);
        assert_eq!(viewer.offset.y, slack); // top of the page at the top of the window
        assert!(viewer.scrolls());
        assert!(viewer.scroll_page());
        assert_eq!(viewer.offset.y, slack - 720.0 * 0.85);
        // At the very bottom there is nothing left to scroll.
        viewer.offset.y = -slack;
        assert!(!viewer.scroll_page());
    }

    #[test]
    fn natural_order() {
        let mut names = vec!["img10.png", "IMG2.png", "img1.png", "a.png"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["a.png", "img1.png", "IMG2.png", "img10.png"]);
    }

    #[test]
    fn elide_keeps_short_and_trims_long() {
        assert_eq!(elide("short.png", 48), "short.png");
        let long = "x".repeat(100);
        assert_eq!(elide(&long, 48).chars().count(), 48);
    }
}
