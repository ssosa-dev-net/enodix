//! Where a session window opens, in physical pixels: a new one (#90), and
//! one a kept layout brings back (#233).
//!
//! A logical position does not name one monitor when monitors have
//! different display scaling: the windowing library resolves it by trying
//! each monitor's scale in turn. So the position is worked out in pixels,
//! from the calling window's outer position and its monitor's work area.
//! The size stays logical (the shell applies it at the scale of the
//! monitor the window opens on), so the terminal keeps its columns and
//! rows.

use serde::{Deserialize, Serialize};

/// How far a new session window opens from the calling window's corner,
/// right and down, in logical pixels.
const OPEN_OFFSET: f64 = 40.0;

/// How far right of and below its inner corner a window opened for a dropped
/// tab (#209) has the pointer, in logical pixels: on its first tab.
const DROP_OFFSET: (f64, f64) = (60.0, 19.0);

/// The smallest inner size of a session window, in logical pixels.
pub const SESSION_WINDOW_MIN_SIZE: (f64, f64) = (420.0, 320.0);

/// A rectangle in physical pixels, such as a monitor's work area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// How far a window's inner area lies right of and below its outer
/// position, in physical pixels: its frame, visible or not. What it is
/// depends on the platform, so the shell measures it (on Windows a window
/// with a shadow and no title bar has an invisible border left, right and
/// below). The inner area is what is seen, so it is what must fit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub left: u32,
    pub top: u32,
}

/// Where a new session window opens: its outer position in physical
/// pixels and its inner size in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: f64,
    pub height: f64,
}

/// Places a session window `size` (logical, at least
/// [`SESSION_WINDOW_MIN_SIZE`]) 40 logical pixels right and down
/// of `from` (the calling window's outer position, physical), on a monitor
/// at `scale`. With the monitor's `work_area` known, the window is shrunk
/// so that its inner area fits it and moved so that its inner area is
/// inside it, its `frame` left out; without `from`, it opens near the work
/// area's corner.
pub fn place_session_window(
    from: Option<(i32, i32)>,
    scale: f64,
    work_area: Option<PhysicalRect>,
    size: (f64, f64),
    frame: Frame,
) -> Placement {
    let offset = (OPEN_OFFSET * scale).round() as i64;
    let (from_x, from_y) = from
        .or_else(|| work_area.map(|area| (area.x, area.y)))
        .unwrap_or((0, 0));
    let corner = (i64::from(from_x) + offset, i64::from(from_y) + offset);
    fitted(corner, scale, work_area, size, frame)
}

/// Places a session window for a tab dropped outside every window (#209):
/// its first tab under `pointer` (physical), which is on a monitor at
/// `scale` with `work_area`, fitted there as [`place_session_window`] does.
pub fn place_dropped_window(
    pointer: (i32, i32),
    scale: f64,
    work_area: Option<PhysicalRect>,
    size: (f64, f64),
    frame: Frame,
) -> Placement {
    let right = (DROP_OFFSET.0 * scale).round() as i64;
    let down = (DROP_OFFSET.1 * scale).round() as i64;
    let corner = (
        i64::from(pointer.0) - right - i64::from(frame.left),
        i64::from(pointer.1) - down - i64::from(frame.top),
    );
    fitted(corner, scale, work_area, size, frame)
}

/// A session window `size` whose outer corner is at `x`, `y`, shrunk and
/// moved so that its inner area is inside `work_area`.
fn fitted(
    (mut x, mut y): (i64, i64),
    scale: f64,
    work_area: Option<PhysicalRect>,
    (mut width, mut height): (f64, f64),
    frame: Frame,
) -> Placement {
    width = width.max(SESSION_WINDOW_MIN_SIZE.0);
    height = height.max(SESSION_WINDOW_MIN_SIZE.1);
    if let Some(area) = work_area {
        width = width.min(f64::from(area.width) / scale);
        height = height.min(f64::from(area.height) / scale);
        let across = (width * scale).round() as i64;
        let down = (height * scale).round() as i64;
        x = fit(x + i64::from(frame.left), across, area.x, area.width) - i64::from(frame.left);
        y = fit(y + i64::from(frame.top), down, area.y, area.height) - i64::from(frame.top);
    }
    Placement {
        x: clamp_i32(x),
        y: clamp_i32(y),
        width,
        height,
    }
}

/// Where a window is and how large, as a kept layout holds it (#233), in
/// the units of a [`Placement`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPlace {
    pub x: i32,
    pub y: i32,
    pub width: f64,
    pub height: f64,
    /// Whether it fills its monitor. The rest then says where and how
    /// large it is once it no longer does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub maximized: bool,
}

impl WindowPlace {
    /// The place to keep of a window that is maximized now: `self` is
    /// where it is on a monitor at `scale`, `normal` where it was last. It
    /// keeps the size it goes back to, and its corner too unless that is on
    /// another monitor than the one it fills now.
    pub fn maximized_from(self, scale: f64, normal: Option<WindowPlace>) -> WindowPlace {
        let normal = normal.unwrap_or(self);
        let across = f64::from(self.x)..f64::from(self.x) + self.width * scale;
        let down = f64::from(self.y)..f64::from(self.y) + self.height * scale;
        let here = across.contains(&f64::from(normal.x)) && down.contains(&f64::from(normal.y));
        let corner = if here { normal } else { self };
        WindowPlace {
            x: corner.x,
            y: corner.y,
            width: normal.width,
            height: normal.height,
            maximized: true,
        }
    }
}

/// A monitor there is now: its work area, and its display scaling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub area: PhysicalRect,
    pub scale: f64,
}

/// Places a session window that was at `place` (#233): there, on the one of
/// `screens` that shows most of it, shrunk and moved as
/// [`place_session_window`] does so that all of it is in the work area.
/// `None` when no screen shows any of it (its monitor is gone): the caller
/// opens it as a new one, near a window that is on a screen.
pub fn place_restored_window(
    place: WindowPlace,
    screens: &[Screen],
    frame: Frame,
) -> Option<Placement> {
    let (left, top) = (i64::from(frame.left), i64::from(frame.top));
    let mut best: Option<(i64, Placement)> = None;
    for &Screen { area, scale } in screens {
        // The file is input like any other: whatever size it says, the
        // window fits the screen.
        let width = sized(place.width, SESSION_WINDOW_MIN_SIZE.0, area.width, scale);
        let height = sized(place.height, SESSION_WINDOW_MIN_SIZE.1, area.height, scale);
        let across = (width * scale).round() as i64;
        let down = (height * scale).round() as i64;
        let (x, y) = (i64::from(place.x) + left, i64::from(place.y) + top);
        let shown = overlap(x, across, area.x, area.width) * overlap(y, down, area.y, area.height);
        if shown > best.map_or(0, |(most, _)| most) {
            let placement = Placement {
                x: clamp_i32(fit(x, across, area.x, area.width) - left),
                y: clamp_i32(fit(y, down, area.y, area.height) - top),
                width,
                height,
            };
            best = Some((shown, placement));
        }
    }
    best.map(|(_, placement)| placement)
}

/// `length` (logical), at least `least` and at most a screen's `span`.
fn sized(length: f64, least: f64, span: u32, scale: f64) -> f64 {
    length.max(least).min(f64::from(span) / scale)
}

/// How much of `length` from `at` lies in the span from `start`.
fn overlap(at: i64, length: i64, start: i32, span: u32) -> i64 {
    let start = i64::from(start);
    ((at + length).min(start + i64::from(span)) - at.max(start)).max(0)
}

/// `at`, moved so that `length` from it lies inside the span from `start`.
fn fit(at: i64, length: i64, start: i32, span: u32) -> i64 {
    let start = i64::from(start);
    at.min(start + i64::from(span) - length).max(start)
}

fn clamp_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}
