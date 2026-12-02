//! Everything the user can ask the viewer to do, whichever way they ask:
//! a key, the right-click menu, or the menu bar.

use crate::settings::Sort;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Open,
    /// Reopen the n-th entry of the recent list.
    OpenRecent(usize),
    Settings,
    /// Choose which file types open in Glance by default.
    FileTypes,
    Help,

    Next,
    Previous,
    First,
    Last,

    RotateRight,
    RotateLeft,
    FlipHorizontal,
    FlipVertical,
    ActualSize,
    FitToWindow,
    ZoomIn,
    ZoomOut,

    ToggleSpread,
    ToggleDirection,
    ToggleSlideshow,
    ToggleFitWidth,
    ToggleThumbnails,
    SortBy(Sort),

    Info,
    Copy,
    SaveCopy,
    Reveal,
    Trash,
}
