use std::time::{Duration, Instant};

use winit::{
    dpi::LogicalPosition,
    event::{ElementState, MouseButton, WindowEvent},
    keyboard::{Key, NamedKey},
};

const CURSOR_IDLE: Duration = Duration::from_secs(2);
const DOUBLE_CLICK: Duration = Duration::from_millis(450);
const CLICK_DISTANCE: f64 = 6.0;

type Position = LogicalPosition<f64>;

pub fn menu_toggle(event: &WindowEvent) -> Option<bool> {
    match event {
        WindowEvent::KeyboardInput { event, .. }
            if event.logical_key == Key::Named(NamedKey::Escape) =>
        {
            Some(event.state == ElementState::Pressed && !event.repeat)
        }
        WindowEvent::MouseInput {
            button: MouseButton::Right,
            state,
            ..
        } => Some(*state == ElementState::Released),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Click {
    position: Position,
    at: Instant,
}

impl Click {
    fn near(self, position: Position) -> bool {
        (self.position.x - position.x).hypot(self.position.y - position.y) <= CLICK_DISTANCE
    }
}

#[derive(Default)]
pub struct Pointer {
    position: Option<Position>,
    last_motion: Option<Instant>,
    pressed: Option<Click>,
    previous: Option<Click>,
}

impl Pointer {
    pub fn moved(&mut self, position: Position, now: Instant) {
        if self.position != Some(position) {
            self.last_motion = Some(now);
            self.position = Some(position);
        }
        if self.pressed.is_some_and(|press| !press.near(position)) {
            self.pressed = None;
            self.previous = None;
        }
    }

    pub fn reset(&mut self, now: Instant) {
        self.last_motion = self.position.map(|_| now);
        self.pressed = None;
        self.previous = None;
    }

    /// Where the pointer is, in logical pixels from the window's corner.
    pub fn position(&self) -> Option<Position> {
        self.position
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.last_motion.map(|at| at + CURSOR_IDLE)
    }

    pub fn button(&mut self, state: ElementState, now: Instant) -> bool {
        let Some(position) = self.position else {
            return false;
        };
        let click = Click { position, at: now };
        if state == ElementState::Pressed {
            self.pressed = Some(click);
            return false;
        }
        if !self
            .pressed
            .take()
            .is_some_and(|press| press.near(position) && now - press.at <= DOUBLE_CLICK)
        {
            self.previous = None;
            return false;
        }
        if self
            .previous
            .take()
            .is_some_and(|previous| previous.near(position) && now - previous.at <= DOUBLE_CLICK)
        {
            true
        } else {
            self.previous = Some(click);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::event::DeviceId;

    fn click(pointer: &mut Pointer, at: Instant) -> bool {
        assert!(!pointer.button(ElementState::Pressed, at));
        pointer.button(ElementState::Released, at)
    }

    #[test]
    fn clicks_group_into_pairs_without_reusing_the_second_click() {
        let now = Instant::now();
        let mut pointer = Pointer::default();
        pointer.moved(Position::new(10.0, 10.0), now);
        for (elapsed, toggles) in [(0, false), (100, true), (200, false), (300, true)] {
            assert_eq!(
                click(&mut pointer, now + Duration::from_millis(elapsed)),
                toggles
            );
        }
        assert!(!click(&mut pointer, now + Duration::from_secs(1)));
        assert!(!click(&mut pointer, now + Duration::from_secs(2)));
    }

    #[test]
    fn cursor_motion_restarts_idle_time_and_drag_breaks_click_sequence() {
        let now = Instant::now();
        let mut pointer = Pointer::default();
        let origin = Position::new(10.0, 10.0);
        pointer.moved(origin, now);
        assert!(!click(&mut pointer, now));
        let next = now + Duration::from_millis(100);
        pointer.moved(origin, next);
        assert_eq!(pointer.deadline(), Some(now + CURSOR_IDLE));
        pointer.button(ElementState::Pressed, next);
        pointer.moved(Position::new(30.0, 10.0), next);
        pointer.moved(origin, next);
        assert_eq!(pointer.deadline(), Some(next + CURSOR_IDLE));
        assert!(!pointer.button(ElementState::Released, next));
        assert!(!click(&mut pointer, next));
        pointer.reset(next);
        assert!(!click(&mut pointer, next));
    }

    #[test]
    fn successive_right_clicks_open_and_close_the_menu_on_release() {
        let mouse = |button, state| WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state,
            button,
        };
        let right_press = mouse(MouseButton::Right, ElementState::Pressed);
        let right_release = mouse(MouseButton::Right, ElementState::Released);
        let left_release = mouse(MouseButton::Left, ElementState::Released);
        let mut open = false;
        for expected in [true, false] {
            assert_eq!(menu_toggle(&right_press), Some(false));
            open ^= menu_toggle(&right_release).unwrap();
            assert_eq!(open, expected);
        }
        assert_eq!(menu_toggle(&left_release), None);
    }
}
