//! The pause menu's tool windows: where they may go, how they are moved and
//! resized, and what they line up with on the way.
//!
//! A window's rectangle is worked out before it is drawn, from where the
//! layout says it sits and the height its content took in the last frame.
//! Moving and resizing only change what the layout says, so a window drawn
//! after a drag is where the drag left it.

use egui::{
    CursorIcon, Id, LayerId, Order, Pos2, Rangef, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
    emath::GuiRounding as _, pos2, vec2,
};

use super::{RADIUS, WINDOW_ANIMATION, focus_ring, scroll_style, window_frame};
use crate::{
    i18n::Language,
    layout::{Anchor, Place, WindowLayout},
    ui::{Icon, SOFT, TEXT, paint_icon, text},
};

/// Space kept between a window and the edges of the screen.
pub const MARGIN: f32 = 8.0;
/// Space kept between two windows snapped side by side.
const SNAP_GAP: f32 = 8.0;
/// How close an edge must come to a line to snap to it.
const SNAP_DISTANCE: f32 = 12.0;
/// Space kept over the icon bar.
const TASKBAR_GAP: f32 = 12.0;
/// Space kept beside the icon bar, where the labels of its end tiles show.
const TASKBAR_REACH: f32 = 24.0;
const MIN_WIDTH: f32 = 260.0;
const MIN_HEIGHT: f32 = 140.0;
const TITLE_HEIGHT: f32 = 24.0;
const TITLE_GAP: f32 = 8.0;
/// The height of everything but the content, assumed before a window was
/// ever drawn.
const FIRST_CHROME: f32 = 58.0;
/// How far from a window's border the pointer still takes hold of it:
/// outside it, inside it along an edge, and inside it at a corner.
const GRIP_OUT: f32 = 6.0;
const GRIP_IN: f32 = 4.0;
const GRIP_CORNER: f32 = 8.0;
/// How close to a line an edge counts as being on it.
const TOUCH: f32 = 1.0;
/// Two presses on a border within this many seconds are a double click.
const DOUBLE_PRESS: f64 = 0.4;
/// The body height assumed before a window's content was ever measured.
const FIRST_BODY: f32 = 240.0;

/// Where tool windows may go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Space {
    /// The screen without its margins. No window leaves it.
    pub bounds: Rect,
    /// The bottom of the header. Windows open under it and stop there when
    /// they grow upward, but can be dragged over it.
    pub top: f32,
    /// The icon bar, which no window covers.
    pub taskbar: Option<Rect>,
}

impl Space {
    /// The whole screen, as when the menu is closed.
    pub fn whole(screen: Rect) -> Self {
        let bounds = screen.shrink(MARGIN);
        Self {
            bounds,
            top: bounds.top(),
            taskbar: None,
        }
    }

    /// The screen with the menu on it: `top` is the bottom of its header and
    /// `taskbar` its icon bar. A window too short to leave useful room
    /// between them lets the windows cover the header.
    pub fn menu(screen: Rect, top: f32, taskbar: Rect) -> Self {
        let mut space = Self {
            taskbar: Some(taskbar),
            ..Self::whole(screen)
        };
        let floor = space.floor(taskbar.x_range());
        if floor - top >= 220.0 {
            space.top = top.max(space.bounds.top());
        }
        space
    }

    /// The lowest a window spanning `x` reaches: the bottom of the screen,
    /// or the top of the icon bar where it is over it.
    pub fn floor(&self, x: Rangef) -> f32 {
        let bottom = self.bounds.bottom();
        match self.taskbar {
            Some(bar)
                if x.max > bar.left() - TASKBAR_REACH && x.min < bar.right() + TASKBAR_REACH =>
            {
                (bar.top() - TASKBAR_GAP).min(bottom)
            }
            _ => bottom,
        }
    }

    /// Where windows open: under the header and over the icon bar.
    pub fn comfort(&self) -> Rect {
        let floor = self
            .taskbar
            .map_or(self.bounds.bottom(), |bar| self.floor(bar.x_range()));
        Rect::from_min_max(
            pos2(self.bounds.left(), self.top),
            pos2(self.bounds.right(), floor.max(self.top)),
        )
    }

    /// Keeps the menu's space for the windows pinned over the preview, so
    /// they stay as they were when the menu closes.
    pub fn remember(&self, ctx: &egui::Context) {
        ctx.data_mut(|data| data.insert_temp(Id::unique("overlay space"), *self));
    }

    /// The space the menu last had on this screen, or the whole screen when
    /// it has not been open at this size.
    pub fn recall(ctx: &egui::Context) -> Self {
        let whole = Self::whole(ctx.content_rect());
        ctx.data(|data| data.get_temp::<Self>(Id::unique("overlay space")))
            .filter(|space| space.bounds == whole.bounds)
            .unwrap_or(whole)
    }
}

fn range(rect: Rect, axis: usize) -> Rangef {
    if axis == 0 {
        rect.x_range()
    } else {
        rect.y_range()
    }
}

/// The rectangle of a window at `place` that asks for `size`: inside the
/// screen, clear of the icon bar, and no taller than the room it has. A
/// window keeps its top edge and gives up height at the bottom. One docked
/// to the bottom keeps its bottom edge and stops under the header.
pub fn fit(place: Place, size: Vec2, space: &Space) -> Rect {
    let bounds = space.bounds;
    let width = size.x.min(bounds.width());
    let low = |axis: usize, length: f32| {
        let across = range(bounds, axis);
        let offset = place.offset[axis] * across.span();
        match place.anchor[axis] {
            Anchor::Start => across.min + offset,
            Anchor::Center => (across.min + across.max - length) / 2.0 + offset,
            Anchor::End => across.max - offset - length,
        }
    };
    let left = low(0, width).min(bounds.right() - width).max(bounds.left());
    let floor = space.floor(Rangef::new(left, left + width));
    let ceiling = bounds.top();
    let least = size.y.min(MIN_HEIGHT);
    let (top, bottom) = if place.anchor[1] == Anchor::End {
        let bottom = (low(1, size.y) + size.y).max(ceiling + least).min(floor);
        let highest = if bottom - space.top >= least {
            space.top.max(ceiling)
        } else {
            ceiling
        };
        ((bottom - size.y).max(highest), bottom)
    } else {
        let top = low(1, size.y).min(floor - least).max(ceiling);
        (top, (top + size.y).min(floor))
    };
    Rect::from_min_max(pos2(left, top), pos2(left + width, bottom))
}

/// The place to remember for a window left at `rect`. Across, it keeps to
/// the nearer side of the screen, or to the middle when centered. Down, it
/// keeps to the top, or to the bottom when it rests on the floor under the
/// header and `whole`, showing all it has to show: a window cut short by
/// the floor rests on it too, but would rather grow down than up.
pub fn place_of(rect: Rect, whole: bool, space: &Space) -> Place {
    let bounds = space.bounds;
    let fraction = |distance: f32, axis: usize| {
        let value = distance.max(0.0) / range(bounds, axis).span().max(1.0);
        (value * 100_000.0).round() / 100_000.0
    };
    let before = rect.left() - bounds.left();
    let after = bounds.right() - rect.right();
    let across = if (before - after).abs() < TOUCH {
        (Anchor::Center, 0.0)
    } else if before <= after {
        (Anchor::Start, fraction(before, 0))
    } else {
        (Anchor::End, fraction(after, 0))
    };
    let docked = whole
        && rect.bottom() >= space.floor(rect.x_range()) - TOUCH
        && rect.top() >= space.top - TOUCH;
    let down = if docked {
        (Anchor::End, fraction(bounds.bottom() - rect.bottom(), 1))
    } else {
        (Anchor::Start, fraction(rect.top() - bounds.top(), 1))
    };
    Place {
        anchor: [across.0, down.0],
        offset: [across.1, down.1],
    }
}

/// A line a window lined up with, drawn while it is held.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guide {
    /// 0 for a vertical line at `at` across, 1 for a horizontal one down.
    pub axis: usize,
    pub at: f32,
    /// How far the line runs along the other axis.
    pub span: Rangef,
}

/// Where the low or high edge of `rect` along `axis` may come to rest, each
/// with the guide to draw: the edges of the screen, the header and the icon
/// bar, and the edges of the other windows, flush with them or a gap away
/// from the ones beside it.
fn lines(axis: usize, high: bool, rect: Rect, space: &Space, others: &[Rect]) -> Vec<(f32, Guide)> {
    let bounds = space.bounds;
    let own = range(rect, 1 - axis);
    let whole = range(bounds, 1 - axis);
    let edge = range(bounds, axis);
    let guide = |at: f32, span: Rangef| Guide { axis, at, span };
    let mut list = Vec::new();
    if high {
        list.push((edge.max, guide(edge.max, whole)));
    } else {
        list.push((edge.min, guide(edge.min, whole)));
    }
    if axis == 1 && high {
        let floor = space.floor(rect.x_range());
        if floor < edge.max {
            list.push((floor, guide(floor, whole)));
        }
    } else if axis == 1 && space.top > edge.min {
        list.push((space.top, guide(space.top, whole)));
    }
    for other in others {
        let theirs = range(*other, 1 - axis);
        let along = range(*other, axis);
        let span = Rangef::new(own.min.min(theirs.min), own.max.max(theirs.max));
        let beside = own.max > theirs.min - SNAP_DISTANCE && own.min < theirs.max + SNAP_DISTANCE;
        if high {
            list.push((along.max, guide(along.max, span)));
            if beside {
                let at = along.min - SNAP_GAP;
                list.push((at, guide(at + SNAP_GAP / 2.0, span)));
            }
        } else {
            list.push((along.min, guide(along.min, span)));
            if beside {
                let at = along.max + SNAP_GAP;
                list.push((at, guide(at - SNAP_GAP / 2.0, span)));
            }
        }
    }
    list
}

/// The smallest of `shifts` within reach that `allowed` accepts.
fn nearest(
    shifts: impl IntoIterator<Item = (f32, Guide)>,
    allowed: impl Fn(f32) -> bool,
) -> Option<(f32, Guide)> {
    shifts
        .into_iter()
        .filter(|(shift, _)| shift.abs() <= SNAP_DISTANCE && allowed(*shift))
        .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
}

/// Where a window dragged to `rect` goes: to the lines within reach when
/// `snapping`, and never out of the screen or over the icon bar. At least
/// `least` of its height stays above the floor; what is left under it is
/// cut off. The lines it took are added to `guides`.
pub fn moved(
    rect: Rect,
    least: f32,
    space: &Space,
    others: &[Rect],
    snapping: bool,
    guides: &mut Vec<Guide>,
) -> Rect {
    let bounds = space.bounds;
    let size = rect.size();
    let mut corner = rect.min;
    for axis in 0..2 {
        let now = Rect::from_min_size(corner, size);
        let lowest = range(bounds, axis).min;
        let highest = if axis == 0 {
            bounds.right() - size.x
        } else {
            space.floor(now.x_range()) - least
        }
        .max(lowest);
        if snapping {
            let own = range(now, axis);
            let mut shifts: Vec<_> = lines(axis, false, now, space, others)
                .into_iter()
                .map(|(at, guide)| (at - own.min, guide))
                .chain(
                    lines(axis, true, now, space, others)
                        .into_iter()
                        .map(|(at, guide)| (at - own.max, guide)),
                )
                .collect();
            if axis == 0 {
                let middle = bounds.center().x;
                shifts.push((
                    middle - own.center(),
                    Guide {
                        axis,
                        at: middle,
                        span: bounds.y_range(),
                    },
                ));
            }
            let at = corner[axis];
            if let Some((shift, guide)) = nearest(shifts, |shift| {
                (lowest - 0.5..=highest + 0.5).contains(&(at + shift))
            }) {
                corner[axis] += shift;
                guides.push(guide);
            }
        }
        corner[axis] = corner[axis].min(highest).max(lowest);
    }
    let floor = space.floor(Rangef::new(corner.x, corner.x + size.x));
    Rect::from_min_max(
        corner,
        pos2(corner.x + size.x, (corner.y + size.y).min(floor)),
    )
}

/// The sides of a window a part of its border moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sides {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

impl Sides {
    const fn new(left: bool, right: bool, top: bool, bottom: bool) -> Self {
        Self {
            left,
            right,
            top,
            bottom,
        }
    }

    fn across(self) -> bool {
        self.left || self.right
    }

    fn down(self) -> bool {
        self.top || self.bottom
    }
}

/// The parts of the border that resize a window: the four edges, then the
/// four corners, which go over the ends of the edges.
const GRIPS: [Sides; 8] = [
    Sides::new(true, false, false, false),
    Sides::new(false, true, false, false),
    Sides::new(false, false, true, false),
    Sides::new(false, false, false, true),
    Sides::new(true, false, true, false),
    Sides::new(false, true, true, false),
    Sides::new(true, false, false, true),
    Sides::new(false, true, false, true),
];

/// Where a window that was at `start` goes when `sides` of it are dragged by
/// `delta`: the sides follow the pointer, to the lines within reach when
/// `snapping`, between the `smallest` and `largest` size and inside the
/// screen. The opposite sides stay where they were.
#[allow(clippy::too_many_arguments)]
pub fn resized(
    start: Rect,
    delta: Vec2,
    sides: Sides,
    smallest: Vec2,
    largest: Vec2,
    space: &Space,
    others: &[Rect],
    snapping: bool,
    guides: &mut Vec<Guide>,
) -> Rect {
    let bounds = space.bounds;
    let mut rect = start;
    // One side: where the pointer takes it, the lines it may rest on, and
    // how far it may go.
    let mut side = |rect: Rect, axis: usize, high: bool, wanted: f32, low: f32, top: f32| {
        let top = top.max(low);
        let mut value = wanted;
        if snapping
            && let Some((shift, guide)) = nearest(
                lines(axis, high, rect, space, others)
                    .into_iter()
                    .map(|(at, guide)| (at - wanted, guide)),
                |shift| (low - 0.5..=top + 0.5).contains(&(wanted + shift)),
            )
        {
            value += shift;
            guides.push(guide);
        }
        value.min(top).max(low)
    };
    if sides.left {
        rect.min.x = side(
            rect,
            0,
            false,
            start.left() + delta.x,
            (start.right() - largest.x).max(bounds.left()),
            start.right() - smallest.x,
        );
    } else if sides.right {
        rect.max.x = side(
            rect,
            0,
            true,
            start.right() + delta.x,
            start.left() + smallest.x,
            (start.left() + largest.x).min(bounds.right()),
        );
    }
    // A window beside the icon bar stops at it instead of going over it.
    if let Some(bar) = space.taskbar
        && start.bottom() > space.floor(bar.x_range()) + 0.5
    {
        if sides.right && start.right() <= bar.left() - TASKBAR_REACH + 0.5 {
            rect.max.x = rect.max.x.min(bar.left() - TASKBAR_REACH);
        }
        if sides.left && start.left() >= bar.right() + TASKBAR_REACH - 0.5 {
            rect.min.x = rect.min.x.max(bar.right() + TASKBAR_REACH);
        }
    }
    let floor = space.floor(rect.x_range());
    if sides.top {
        rect.min.y = side(
            rect,
            1,
            false,
            start.top() + delta.y,
            (start.bottom() - largest.y).max(bounds.top()),
            start.bottom() - smallest.y,
        );
    } else if sides.bottom {
        rect.max.y = side(
            rect,
            1,
            true,
            start.bottom() + delta.y,
            start.top() + smallest.y,
            (start.top() + largest.y).min(floor),
        );
    }
    rect
}

/// The id of a tool window.
pub fn window_id(index: usize) -> Id {
    Id::unique(("overlay window", index))
}

/// A tool window to draw.
pub struct Window<'a> {
    pub id: Id,
    pub icon: Icon,
    pub title: &'a str,
    /// The corner it opens at the first time.
    pub default_pos: Pos2,
    /// The width it opens with, and the widest it gets.
    pub width: f32,
    pub max_width: f32,
    /// False for a window pinned over the running preview, which ignores
    /// the pointer.
    pub interactive: bool,
    pub lang: Language,
}

/// What the pointer holds of a window.
#[derive(Clone, Copy, PartialEq)]
enum Hold {
    Body,
    Grip(usize),
}

/// What a window remembers between frames, besides its layout.
#[derive(Clone, Copy, Default)]
struct Memory {
    /// The height its content took, in the menu and pinned.
    content: [Option<f32>; 2],
    /// The height the rest of it took: the border, the title and the space
    /// under it.
    chrome: Option<f32>,
    /// What the pointer holds, and where the window was when it took hold.
    held: Option<(Hold, Rect)>,
    /// The part of the border last pressed without dragging, and when.
    pressed: Option<(usize, f64)>,
}

fn grip_id(id: Id, index: usize) -> Id {
    id.with(("grip", index))
}

/// Where the pointer takes hold of the part of the border that moves `sides`.
fn grip_rect(rect: Rect, sides: Sides) -> Rect {
    // A corner reaches further in than an edge does.
    let inside = if sides.across() && sides.down() {
        GRIP_CORNER
    } else {
        GRIP_IN
    };
    let x = match (sides.left, sides.right) {
        (true, _) => Rangef::new(rect.left() - GRIP_OUT, rect.left() + inside),
        (_, true) => Rangef::new(rect.right() - inside, rect.right() + GRIP_OUT),
        _ => Rangef::new(rect.left() + GRIP_CORNER, rect.right() - GRIP_CORNER),
    };
    let y = match (sides.top, sides.bottom) {
        (true, _) => Rangef::new(rect.top() - GRIP_OUT, rect.top() + inside),
        (_, true) => Rangef::new(rect.bottom() - inside, rect.bottom() + GRIP_OUT),
        _ => Rangef::new(rect.top() + GRIP_CORNER, rect.bottom() - GRIP_CORNER),
    };
    Rect::from_x_y_ranges(x, y)
}

/// A floating tool window. `state` says where it sits and how large it is,
/// and is updated when the user moves, resizes, pins or closes it. `others`
/// are the other open windows, to line up with.
pub fn window(
    ctx: &egui::Context,
    window: &Window<'_>,
    space: &Space,
    others: &[Rect],
    state: &mut WindowLayout,
    content: impl FnOnce(&mut Ui),
) -> Option<Rect> {
    let id = window.id;
    // Opening and closing: the window fades and grows from 96%.
    let shown = ctx.animate_bool_with_time_and_easing(
        id.with("shown"),
        state.open,
        WINDOW_ANIMATION,
        egui::emath::easing::cubic_out,
    );
    if !state.open && shown <= 0.0 {
        return None;
    }
    let layer = LayerId::new(Order::Middle, id);
    let scale = 0.96 + 0.04 * shown;
    match ctx.memory(|memory| memory.area_rect(id)) {
        Some(last) if scale < 1.0 => {
            let center = last.center().to_vec2();
            ctx.set_transform_layer(
                layer,
                egui::emath::TSTransform::from_translation(center * (1.0 - scale))
                    * egui::emath::TSTransform::from_scaling(scale),
            );
        }
        _ => ctx.set_transform_layer(layer, egui::emath::TSTransform::IDENTITY),
    }

    // A window fading out, or pinned over the preview, ignores the pointer.
    let interactive = window.interactive && state.open;
    let frame = window_frame(if window.interactive { 250 } else { 225 });
    let border = frame.total_margin().sum();
    let memory_id = id.with("window");
    let mut memory: Memory = ctx
        .data(|data| data.get_temp(memory_id))
        .unwrap_or_default();
    let mode = usize::from(!window.interactive);
    let measured = memory.content[mode];
    // The height that shows all of the content, up to the next whole pixel:
    // a fraction short would be enough for the content to scroll.
    let scale = ctx.pixels_per_point();
    let natural = memory.chrome.unwrap_or(FIRST_CHROME) + measured.unwrap_or(FIRST_BODY);
    let natural = (natural * scale - 0.01).ceil() / scale;
    let widest = window.max_width.min(space.bounds.width());
    let narrowest = MIN_WIDTH.min(widest);
    let width = |state: &WindowLayout| {
        state
            .width
            .unwrap_or(window.width)
            .min(widest)
            .max(narrowest)
    };
    // The height the window takes: its content's, up to the most the user
    // gave it.
    let height = |state: &WindowLayout| {
        state
            .height
            .map_or(natural, |most| most.max(MIN_HEIGHT).min(natural))
    };

    let mut place = state.place.unwrap_or_else(|| {
        let screen = ctx.content_rect();
        let corner = state.position.map_or(window.default_pos, |[x, y]| {
            screen.min + vec2(x * screen.width(), y * screen.height())
        });
        let rect = Rect::from_min_size(corner, vec2(width(state), height(state)));
        place_of(rect, true, space)
    });
    if state.place.is_none() && measured.is_some() {
        // Placed for the first time, now that its size is known.
        state.place = Some(place);
        state.position = None;
    }

    // Moving and resizing. The pointer's travel since it took hold is
    // applied to where the window was then, so nothing drifts.
    let mut guides = Vec::new();
    let hold = ctx
        .dragged_id()
        .filter(|_| interactive)
        .and_then(|dragged| {
            if dragged == id.with("move") {
                return Some(Hold::Body);
            }
            (0..GRIPS.len())
                .find(|index| dragged == grip_id(id, *index))
                .map(Hold::Grip)
        });
    match hold {
        Some(hold) => {
            let start = memory.held.filter(|(held, _)| *held == hold).map_or_else(
                || fit(place, vec2(width(state), height(state)), space),
                |held| held.1,
            );
            memory.held = Some((hold, start));
            let (delta, snapping) = ctx.input(|input| {
                (
                    input.pointer.total_drag_delta().unwrap_or_default(),
                    !input.modifiers.ctrl,
                )
            });
            if delta.length() > 4.0 {
                memory.pressed = None;
            }
            let target = match hold {
                Hold::Body => {
                    // A window already cut short by the floor may go lower
                    // still, and one that shows whole stops on it.
                    let least = if start.height() + TOUCH < height(state) {
                        start.height().min(MIN_HEIGHT)
                    } else {
                        start.height()
                    };
                    moved(
                        start.translate(delta),
                        least,
                        space,
                        others,
                        snapping,
                        &mut guides,
                    )
                }
                Hold::Grip(index) => {
                    let sides = GRIPS[index];
                    let target = resized(
                        start,
                        delta,
                        sides,
                        vec2(narrowest, MIN_HEIGHT.min(natural)),
                        vec2(widest, natural),
                        space,
                        others,
                        snapping,
                        &mut guides,
                    );
                    if sides.across() {
                        state.width = Some(target.width());
                    }
                    if sides.down() {
                        // A height is kept only when it is less than the
                        // content asks for.
                        state.height = (target.height() + TOUCH < natural).then(|| target.height());
                    }
                    target
                }
            };
            place = place_of(target, target.height() + TOUCH >= height(state), space);
            state.place = Some(place);
            ctx.move_to_top(layer);
            ctx.set_cursor_icon(match hold {
                Hold::Body => CursorIcon::Grabbing,
                Hold::Grip(index) => grip_cursor(GRIPS[index]),
            });
        }
        None => memory.held = None,
    }

    // On whole pixels, from the corner, so the height is not rounded away.
    let rect = fit(place, vec2(width(state), height(state)), space);
    let rect = Rect::from_min_size(rect.min.round_to_pixels(scale), rect.size());
    // The tallest this window gets where it is, for content as tall as it
    // likes: the height the user gave it, or the room on the screen.
    let tallest = fit(
        place,
        vec2(
            width(state),
            state.height.map_or(1.0e5, |most| most.max(MIN_HEIGHT)),
        ),
        space,
    )
    .height();
    let mut open = state.open;
    let mut pinned = state.pinned;
    let mut reset = None;
    let shown_rect = egui::Area::new(id)
        .order(Order::Middle)
        .fixed_pos(rect.min)
        .default_size(rect.size())
        .constrain(false)
        .fade_in(false)
        .interactable(interactive)
        .sense(if interactive {
            Sense::drag()
        } else {
            Sense::hover()
        })
        .show(ctx, |ui| {
            ui.multiply_opacity(shown);
            frame.show(ui, |ui| {
                let inner = (rect.size() - border).max(Vec2::ZERO);
                ui.set_width(inner.x);
                ui.set_height(inner.y);
                ui.spacing_mut().item_spacing.y = 0.0;
                title_row(ui, window, &mut open, &mut pinned);
                ui.add_space(TITLE_GAP);
                // The title is measured, not assumed: its row is as tall as
                // what is in it.
                let head = ui.cursor().top() - ui.max_rect().top();
                memory.chrome = Some(border.y + head);
                // Whole pixels down and one more, so content of exactly
                // this height never scrolls by the fraction the window's
                // own height rounds up by.
                let room = (((tallest - border.y - head) * scale).floor() - 1.0) / scale;
                let body = vec2(ui.available_width(), room.max(0.0));
                ui.data_mut(|data| data.insert_temp(body_room_id(), body));
                ui.spacing_mut().scroll = scroll_style();
                let body = egui::ScrollArea::vertical()
                    .id_salt(id.with("body"))
                    .auto_shrink([false, false])
                    .max_height((inner.y - head).max(0.0))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        content(ui);
                    });
                memory.content[mode] = Some(body.content_size.y);
            });
            if interactive {
                reset = grips(ui, id, rect, hold, &mut memory);
            }
        })
        .response
        .rect;
    if let Some(sides) = reset {
        // A double click on the border: back to the default width, and to
        // the height of the content.
        if sides.across() {
            state.width = None;
        }
        if sides.down() {
            state.height = None;
        }
        memory.held = None;
        ctx.stop_dragging();
    }
    ctx.data_mut(|data| data.insert_temp(memory_id, memory));
    if state.open {
        state.open = open;
        state.pinned = pinned;
    }

    if !guides.is_empty() {
        let painter = ctx.layer_painter(LayerId::new(
            Order::Foreground,
            Id::unique("overlay snap guides"),
        ));
        let stroke = Stroke::new(1.0, crate::theme::accent().gamma_multiply(0.7));
        for guide in guides {
            if guide.axis == 0 {
                painter.vline(guide.at, guide.span, stroke);
            } else {
                painter.hline(guide.span, guide.at, stroke);
            }
        }
    }
    Some(shown_rect)
}

fn body_room_id() -> Id {
    Id::unique("overlay window body room")
}

/// The body of the window being drawn: its whole width, scroll bar lane
/// included, and the tallest it can be without scrolling. Content whose
/// height follows its width, such as a picture, takes its height from
/// this width and keeps to this height. From the width left beside a
/// scroll bar, the bar would shorten it, go away and lengthen it again,
/// over and over.
pub fn body_room(ui: &Ui) -> Vec2 {
    ui.data(|data| data.get_temp(body_room_id()))
        .unwrap_or(vec2(ui.available_width(), f32::INFINITY))
}

/// The icon, the title and the pin and close buttons of a window.
fn title_row(ui: &mut Ui, window: &Window<'_>, open: &mut bool, pinned: &mut bool) {
    let (interactive, lang) = (window.interactive, window.lang);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), TITLE_HEIGHT),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.add_space(2.0);
            let size = if interactive { 18.0 } else { 15.0 };
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
            paint_icon(ui.painter(), window.icon, rect, SOFT);
            ui.add_space(8.0);
            ui.label(text(window.title, if interactive { 16.0 } else { 14.0 }, 650.0).color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !interactive {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    paint_icon(ui.painter(), Icon::Pin, rect, crate::theme::accent());
                    return;
                }
                let close = lang.text("Close", "Fechar");
                if chrome_button(ui, (window.title, 0), Icon::Close, close, false).clicked() {
                    *open = false;
                    *pinned = false;
                }
                ui.add_space(2.0);
                let pin = lang.text("Pin", "Fixar");
                let hint = if *pinned {
                    lang.text("Unpin", "Desafixar")
                } else {
                    lang.text("Pin over the preview", "Fixar sobre a prévia")
                };
                if chrome_button(ui, (window.title, 1), Icon::Pin, pin, *pinned)
                    .on_hover_text(hint)
                    .clicked()
                {
                    *pinned = !*pinned;
                }
            });
        },
    );
}

fn grip_cursor(sides: Sides) -> CursorIcon {
    match (sides.across(), sides.down()) {
        (true, true) if sides.left == sides.top => CursorIcon::ResizeNwSe,
        (true, true) => CursorIcon::ResizeNeSw,
        (true, false) => CursorIcon::ResizeHorizontal,
        _ => CursorIcon::ResizeVertical,
    }
}

/// The border of a window, which resizes it: takes the pointer over the
/// content, lights the part under it and marks the bottom right corner.
/// Returns the sides to restore when a part was double clicked.
fn grips(ui: &Ui, id: Id, rect: Rect, hold: Option<Hold>, memory: &mut Memory) -> Option<Sides> {
    let now = ui.input(|input| input.time);
    let mut lit = None;
    let mut reset = None;
    for (index, sides) in GRIPS.iter().enumerate() {
        let response = ui.interact(grip_rect(rect, *sides), grip_id(id, index), Sense::drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Splitter, true, "Resize"));
        if response.drag_started() {
            match memory.pressed {
                Some((last, at)) if last == index && now - at <= DOUBLE_PRESS => {
                    memory.pressed = None;
                    reset = Some(*sides);
                }
                _ => memory.pressed = Some((index, now)),
            }
        }
        if hold == Some(Hold::Grip(index)) || (hold.is_none() && response.hovered()) {
            lit = Some(*sides);
        }
    }
    let painter = ui.painter();
    let idle = Stroke::new(1.0, egui::Color32::from_rgb(86, 94, 110));
    let accent = Stroke::new(1.5, crate::theme::accent());
    let lit = lit.unwrap_or_default();
    if lit != Sides::default() {
        if hold.is_none() {
            ui.ctx().set_cursor_icon(grip_cursor(lit));
        }
        // Each lit side is the window's outline seen through a strip along
        // it, which takes in the rounded ends.
        let strip = f32::from(RADIUS) + 1.0;
        let outline = rect.shrink(0.5);
        for (on, clip) in [
            (lit.left, rect.with_max_x(rect.left() + strip)),
            (lit.right, rect.with_min_x(rect.right() - strip)),
            (lit.top, rect.with_max_y(rect.top() + strip)),
            (lit.bottom, rect.with_min_y(rect.bottom() - strip)),
        ] {
            if on {
                painter.with_clip_rect(clip.expand(1.0)).rect_stroke(
                    outline,
                    RADIUS,
                    accent,
                    StrokeKind::Middle,
                );
            }
        }
    }
    // Two short strokes across the bottom right corner.
    let stroke = if lit.right && lit.bottom {
        accent
    } else {
        idle
    };
    let corner = rect.right_bottom() - Vec2::splat(4.5);
    for reach in [4.0, 8.0] {
        painter.line_segment(
            [corner - vec2(reach, 0.0), corner - vec2(0.0, reach)],
            Stroke::new(1.0, stroke.color),
        );
    }
    reset
}

/// A small icon button in a window's title row. It takes little room in the
/// row but answers to clicks a few points around the icon.
fn chrome_button(
    ui: &mut Ui,
    salt: (&str, usize),
    icon: Icon,
    label: &str,
    active: bool,
) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
    let target = rect.expand2(vec2(3.0, 5.0));
    let response = ui.interact(target, Id::unique(("overlay chrome", salt)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, label));
    let fill = if response.hovered() {
        Some(super::TILE)
    } else if active {
        Some(crate::theme::palette().accent_tint)
    } else {
        None
    };
    if let Some(fill) = fill {
        ui.painter().rect_filled(target, RADIUS, fill);
    }
    focus_ring(ui, &response, target);
    paint_icon(
        ui.painter(),
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(15.0)),
        if active {
            crate::theme::accent()
        } else if response.hovered() {
            TEXT
        } else {
            SOFT
        },
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(width, height))
    }

    /// A 1000 × 600 screen with a header 100 high and an icon bar 400 wide
    /// in the middle of the bottom.
    fn space() -> Space {
        let screen = rect(0.0, 0.0, 1000.0, 600.0);
        Space::menu(screen, 100.0, rect(300.0, 540.0, 400.0, 40.0))
    }

    #[test]
    fn the_floor_is_the_icon_bar_only_over_it() {
        let space = space();
        assert_eq!(space.bounds, rect(8.0, 8.0, 984.0, 584.0));
        assert_eq!(space.floor(Rangef::new(400.0, 600.0)), 528.0);
        // Beside the bar, clear of its end labels, a window reaches the
        // bottom of the screen.
        assert_eq!(space.floor(Rangef::new(8.0, 270.0)), 592.0);
        assert_eq!(space.floor(Rangef::new(8.0, 280.0)), 528.0);
        assert_eq!(
            space.comfort(),
            Rect::from_min_max(pos2(8.0, 100.0), pos2(992.0, 528.0))
        );
        // A short screen lets the windows cover the header.
        let short = Space::menu(
            rect(0.0, 0.0, 1000.0, 300.0),
            100.0,
            rect(300.0, 240.0, 400.0, 40.0),
        );
        assert_eq!(short.top, 8.0);
    }

    #[test]
    fn a_window_stays_where_it_was_left() {
        let space = space();
        for left in [
            rect(8.0, 100.0, 300.0, 200.0),
            rect(692.0, 8.0, 300.0, 200.0),
            rect(350.0, 150.0, 300.0, 378.0),
            rect(120.0, 392.0, 150.0, 200.0),
            rect(433.3, 217.7, 280.0, 160.0),
        ] {
            let place = place_of(left, true, &space);
            let back = fit(place, left.size(), &space);
            assert!(
                (back.min - left.min).length() < 0.05 && (back.max - left.max).length() < 0.05,
                "{left:?} → {place:?} → {back:?}"
            );
        }
    }

    #[test]
    fn a_window_keeps_its_side_when_the_screen_changes_size() {
        let space = space();
        let wide = Space::menu(
            rect(0.0, 0.0, 1400.0, 800.0),
            100.0,
            rect(500.0, 740.0, 400.0, 40.0),
        );
        let size = vec2(300.0, 200.0);
        // Against the right edge, a little under the top.
        let place = place_of(rect(692.0, 20.0, 300.0, 200.0), true, &space);
        assert_eq!(place.anchor, [Anchor::End, Anchor::Start]);
        let moved = fit(place, size, &wide);
        assert_eq!(moved.right(), 1392.0);
        assert!((moved.top() - (8.0 + 12.0 / 584.0 * 784.0)).abs() < 0.1);
        // Centered.
        let place = place_of(rect(350.0, 100.0, 300.0, 200.0), true, &space);
        assert_eq!(place.anchor[0], Anchor::Center);
        assert_eq!(fit(place, size, &wide).center().x, 700.0);
        // In the bottom left corner, beside the icon bar.
        let place = place_of(rect(8.0, 392.0, 250.0, 200.0), true, &space);
        assert_eq!(place.anchor, [Anchor::Start, Anchor::End]);
        assert_eq!(
            fit(place, vec2(250.0, 200.0), &wide).left_bottom(),
            pos2(8.0, 792.0)
        );
        // A narrower screen never leaves a window outside it.
        let narrow = Space::whole(rect(0.0, 0.0, 280.0, 200.0));
        let squeezed = fit(
            place_of(rect(692.0, 300.0, 300.0, 200.0), true, &space),
            size,
            &narrow,
        );
        assert!(narrow.bounds.contains_rect(squeezed), "{squeezed:?}");
    }

    #[track_caller]
    fn assert_close(found: Rect, expected: Rect) {
        assert!(
            (found.min - expected.min).length() < 0.05
                && (found.max - expected.max).length() < 0.05,
            "{found:?} is not {expected:?}"
        );
    }

    #[test]
    fn a_window_grows_down_and_a_docked_one_grows_up() {
        let space = space();
        // From the top: the top edge stays and the floor cuts it short.
        let place = place_of(rect(400.0, 150.0, 200.0, 200.0), true, &space);
        assert_eq!(place.anchor[1], Anchor::Start);
        assert_close(
            fit(place, vec2(200.0, 300.0), &space),
            rect(400.0, 150.0, 200.0, 300.0),
        );
        assert_close(
            fit(place, vec2(200.0, 900.0), &space),
            rect(400.0, 150.0, 200.0, 378.0),
        );
        // Resting on the icon bar: the bottom edge stays and the header
        // stops it.
        let place = place_of(rect(400.0, 328.0, 200.0, 200.0), true, &space);
        assert_eq!(place.anchor[1], Anchor::End);
        assert_close(
            fit(place, vec2(200.0, 90.0), &space),
            rect(400.0, 438.0, 200.0, 90.0),
        );
        assert_close(
            fit(place, vec2(200.0, 900.0), &space),
            rect(400.0, 100.0, 200.0, 428.0),
        );
        // Cut short by the floor it rests on it too, but keeps to the top,
        // as does a window dragged over the header.
        let cut = place_of(rect(400.0, 300.0, 200.0, 228.0), false, &space);
        assert_eq!(cut.anchor[1], Anchor::Start);
        let over = place_of(rect(400.0, 20.0, 200.0, 508.0), true, &space);
        assert_eq!(over.anchor[1], Anchor::Start);
        assert_close(
            fit(over, vec2(200.0, 900.0), &space),
            rect(400.0, 20.0, 200.0, 508.0),
        );
    }

    #[test]
    fn a_dragged_window_snaps_and_stays_on_the_screen() {
        let space = space();
        let other = rect(100.0, 120.0, 300.0, 200.0);
        let size = vec2(200.0, 150.0);
        let drag = |x: f32, y: f32, others: &[Rect], snapping: bool| {
            let mut guides = Vec::new();
            let to = moved(
                Rect::from_min_size(pos2(x, y), size),
                size.y,
                &space,
                others,
                snapping,
                &mut guides,
            );
            (to.min, guides)
        };

        // Near the left edge of the screen.
        let (corner, guides) = drag(15.0, 380.0, &[other], true);
        assert_eq!(corner, pos2(8.0, 380.0));
        assert_eq!(guides.len(), 1);
        assert_eq!((guides[0].axis, guides[0].at), (0, 8.0));

        // Near the other window's right side: one gap away, tops lined up.
        // The guide runs in the gap, as long as the two windows.
        let (corner, guides) = drag(413.0, 127.0, &[other], true);
        assert_eq!(corner, pos2(400.0 + SNAP_GAP, 120.0));
        assert_eq!(guides.len(), 2);
        assert_eq!(guides[0].at, 400.0 + SNAP_GAP / 2.0);
        assert_eq!(guides[0].span, Rangef::new(120.0, 320.0));

        // Far to its side: the tops still line up, but its side is out of
        // reach.
        assert_eq!(drag(700.0, 127.0, &[other], true).0, pos2(700.0, 120.0));
        // Under it but far to its side: not a gap under it.
        assert_eq!(drag(700.0, 325.0, &[other], true).0, pos2(700.0, 325.0));

        // Centered on the screen, under the header.
        assert_eq!(drag(405.0, 108.0, &[], true).0, pos2(400.0, 100.0));

        // Far from everything, or with snapping off: where it was dragged.
        assert_eq!(
            drag(600.0, 260.0, &[other], true),
            (pos2(600.0, 260.0), vec![])
        );
        assert_eq!(
            drag(15.0, 127.0, &[other], false),
            (pos2(15.0, 127.0), vec![])
        );

        // Past the edges it stops at them: on the icon bar over it, and at
        // the bottom of the screen beside it.
        assert_eq!(drag(-50.0, -50.0, &[], false).0, pos2(8.0, 8.0));
        assert_eq!(drag(2000.0, 2000.0, &[], false).0, pos2(792.0, 442.0));
        assert_eq!(drag(450.0, 2000.0, &[], false).0, pos2(450.0, 378.0));
        assert_eq!(drag(30.0, 2000.0, &[], true).0, pos2(30.0, 442.0));
    }

    #[test]
    fn a_window_cut_short_slides_down_and_gives_up_height() {
        let space = space();
        let mut guides = Vec::new();
        let to = moved(
            rect(400.0, 300.0, 200.0, 400.0),
            MIN_HEIGHT,
            &space,
            &[],
            false,
            &mut guides,
        );
        assert_eq!(to, rect(400.0, 300.0, 200.0, 228.0));
        let lowest = moved(
            rect(400.0, 500.0, 200.0, 400.0),
            MIN_HEIGHT,
            &space,
            &[],
            false,
            &mut guides,
        );
        assert_eq!(lowest, rect(400.0, 388.0, 200.0, 140.0));
    }

    #[test]
    fn a_resized_window_keeps_its_other_sides_and_its_limits() {
        let space = space();
        let start = rect(400.0, 150.0, 300.0, 200.0);
        let other = rect(100.0, 120.0, 250.0, 300.0);
        let (smallest, largest) = (vec2(260.0, 140.0), vec2(450.0, 320.0));
        let drag = |sides: Sides, x: f32, y: f32, snapping: bool| {
            let mut guides = Vec::new();
            resized(
                start,
                vec2(x, y),
                sides,
                smallest,
                largest,
                &space,
                &[other],
                snapping,
                &mut guides,
            )
        };
        let right = GRIPS[1];
        assert_eq!(
            drag(right, 60.0, 40.0, false),
            rect(400.0, 150.0, 360.0, 200.0)
        );
        assert_eq!(drag(right, 600.0, 0.0, false).width(), 450.0);
        assert_eq!(drag(right, -600.0, 0.0, false).width(), 260.0);
        // The left edge moves and the right one stays.
        let left = GRIPS[0];
        assert_eq!(
            drag(left, -30.0, 0.0, false),
            rect(370.0, 150.0, 330.0, 200.0)
        );
        // Within reach of the other window, it stops a gap away from it.
        assert_eq!(drag(left, -37.0, 0.0, true).left(), 350.0 + SNAP_GAP);
        // A corner moves two sides, each to the line it reaches.
        let corner = GRIPS[4];
        assert_eq!(
            drag(corner, -37.0, -25.0, true),
            rect(358.0, 120.0, 342.0, 230.0)
        );
        // No taller than its content, and never under the floor.
        let bottom = GRIPS[3];
        assert_eq!(drag(bottom, 0.0, 500.0, false).height(), 320.0);
        let tall = resized(
            start,
            vec2(0.0, 500.0),
            bottom,
            smallest,
            vec2(450.0, 900.0),
            &space,
            &[],
            false,
            &mut Vec::new(),
        );
        assert_eq!(tall.bottom(), 528.0);
    }

    #[test]
    fn a_window_beside_the_icon_bar_does_not_widen_over_it() {
        let space = space();
        let start = rect(8.0, 392.0, 260.0, 200.0);
        let wide = resized(
            start,
            vec2(300.0, 0.0),
            GRIPS[1],
            vec2(260.0, 140.0),
            vec2(600.0, 200.0),
            &space,
            &[],
            false,
            &mut Vec::new(),
        );
        assert_eq!(wide.right(), 300.0 - TASKBAR_REACH);
        assert_eq!(space.floor(wide.x_range()), 592.0);
    }

    /// Draws frames of a window whose content is as tall as `aspect` times
    /// its width, kept within the window's room when `kept`, and returns the
    /// content width of each frame and whether the last one showed a
    /// scroll bar.
    fn picture_window(aspect: f32, kept: bool, zoom: f32) -> (Vec<f32>, bool) {
        let ctx = egui::Context::default();
        crate::ui::configure(&ctx);
        ctx.set_zoom_factor(zoom);
        let mut state = WindowLayout {
            open: true,
            ..Default::default()
        };
        let mut widths = Vec::new();
        let mut scrolled = false;
        for _ in 0..24 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect(0.0, 0.0, 1000.0, 600.0)),
                    ..Default::default()
                },
                |ui| {
                    let ctx = ui.ctx().clone();
                    let screen = ctx.content_rect();
                    let bar = Rect::from_center_size(
                        pos2(screen.center().x, screen.bottom() - 40.0),
                        vec2(400.0, 40.0),
                    );
                    let space = Space::menu(screen, 100.0, bar);
                    window(
                        &ctx,
                        &Window {
                            id: window_id(0),
                            icon: Icon::Display,
                            title: "Gallery",
                            default_pos: pos2(screen.center().x - 225.0, 100.0),
                            width: 450.0,
                            max_width: 450.0,
                            interactive: true,
                            lang: Language::English,
                        },
                        &space,
                        &[],
                        &mut state,
                        |ui| {
                            let width = ui.available_width();
                            let mut height = width * aspect;
                            if kept {
                                let room = body_room(ui);
                                height = (room.x * aspect).min(room.y);
                            }
                            ui.allocate_exact_size(vec2(width, height), Sense::hover());
                            widths.push(width);
                            // A scroll bar takes its lane out of the width.
                            scrolled = width < body_room(ui).x - 1.0;
                        },
                    );
                },
            );
            output.textures_delta.clear();
        }
        (widths, scrolled)
    }

    #[test]
    fn a_picture_kept_to_the_room_never_makes_the_window_scroll() {
        for zoom in [1.0, 0.82, 1.24] {
            // From a picture that fits to one far taller than the room,
            // through the heights just over it where a scroll bar would
            // narrow the picture enough to fit and then go away again.
            for step in 0..40 {
                let aspect = 0.6 + step as f32 * 0.01;
                let (widths, scrolled) = picture_window(aspect, true, zoom);
                let last = &widths[widths.len() - 8..];
                assert!(
                    last.iter().all(|width| width == &last[0]),
                    "zoom {zoom}, aspect {aspect}: {last:?}"
                );
                assert!(!scrolled, "zoom {zoom}, aspect {aspect}");
            }
        }
    }

    #[test]
    fn a_window_is_as_tall_as_its_content_and_scrolls_past_its_room() {
        // The menu is drawn at whatever zoom fits the app window, where a
        // point is seldom a whole number of pixels.
        for zoom in [1.0, 0.7, 0.82, 1.24] {
            let ctx = egui::Context::default();
            crate::ui::configure(&ctx);
            ctx.set_zoom_factor(zoom);
            let mut state = WindowLayout {
                open: true,
                ..Default::default()
            };
            // Draws a window with content `tall` and returns its rectangle,
            // the floor under it, how much of the content shows and how
            // tall the content came out.
            let mut draw = |tall: f32, interactive: bool| {
                let mut found = None;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(rect(0.0, 0.0, 1000.0, 600.0)),
                        ..Default::default()
                    },
                    |ui| {
                        let ctx = ui.ctx().clone();
                        let screen = ctx.content_rect();
                        let bar = Rect::from_center_size(
                            pos2(screen.center().x, screen.bottom() - 40.0),
                            vec2(400.0, 40.0),
                        );
                        let space = Space::menu(screen, 100.0, bar);
                        let (mut view, mut content) = (0.0, 0.0);
                        let drawn = window(
                            &ctx,
                            &Window {
                                id: window_id(0),
                                icon: Icon::Display,
                                title: "Performance",
                                default_pos: pos2(screen.center().x - 150.0, 100.0),
                                width: 300.0,
                                max_width: 450.0,
                                interactive,
                                lang: Language::English,
                            },
                            &space,
                            &[],
                            &mut state,
                            |ui| {
                                view = ui.clip_rect().height();
                                for _ in 0..5 {
                                    let row = vec2(ui.available_width(), tall / 5.0);
                                    ui.allocate_exact_size(row, Sense::hover());
                                }
                                content = ui.min_rect().height();
                            },
                        );
                        let floor = space.floor(bar.x_range());
                        found = drawn.map(|rect| (rect, floor, view, content));
                    },
                );
                output.textures_delta.clear();
                found.unwrap()
            };
            for interactive in [true, false] {
                for _ in 0..3 {
                    draw(123.0, interactive);
                }
                // All of the content shows, with no more than a pixel to
                // spare, so there is nothing to scroll.
                let (short, _, view, content) = draw(123.0, interactive);
                assert!((short.top() - 100.0).abs() < 1.0, "{zoom}: {short:?}");
                assert!((short.width() - 300.0).abs() < 2.0, "{zoom}: {short:?}");
                assert!(
                    view >= content && view - content < 2.0,
                    "{zoom}: {view} for {content}"
                );
                // It follows the content a frame later.
                draw(207.0, interactive);
                let (taller, _, view, content) = draw(207.0, interactive);
                assert!(
                    view >= content && view - content < 2.0,
                    "{zoom}: {view} for {content}"
                );
                assert!(taller.height() > short.height() + 80.0);
                // Past the floor it stops and the content scrolls.
                draw(900.0, interactive);
                let (cut, floor, view, content) = draw(900.0, interactive);
                assert!((cut.bottom() - floor).abs() < 1.0, "{zoom}: {cut:?}");
                assert!(view < content - 300.0, "{zoom}: {view} for {content}");
            }
        }
    }

    #[test]
    fn the_border_takes_the_pointer_all_around() {
        let window = rect(100.0, 100.0, 300.0, 200.0);
        let grips: Vec<_> = GRIPS
            .iter()
            .map(|sides| grip_rect(window, *sides))
            .collect();
        for at in [
            pos2(399.0, 200.0),
            pos2(405.0, 200.0),
            pos2(101.0, 200.0),
            pos2(250.0, 96.0),
            pos2(250.0, 303.0),
        ] {
            assert_eq!(
                grips[..4].iter().filter(|grip| grip.contains(at)).count(),
                1
            );
        }
        // Each corner takes its own.
        for (index, corner) in [
            window.left_top(),
            window.right_top(),
            window.left_bottom(),
            window.right_bottom(),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(grips[4 + index].contains(corner), "{index}");
            assert_eq!(grips[4 + index].size(), Vec2::splat(GRIP_OUT + GRIP_CORNER));
        }
        // The middle is left to the content.
        assert!(!grips.iter().any(|grip| grip.contains(window.center())));
    }
}
