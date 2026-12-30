//! Input handling: polls the SDL event pump once per frame and accumulates
//! edge-triggered key presses, held-key state, mouse buttons/position and
//! mouse-wheel ticks into an [`Input`] snapshot that the game loop consumes.
//!
//! Conventions (game plan §4.8):
//! - number keys select palette elements directly; `Tab` cycles;
//! - auto-repeat key events are filtered from [`Input::keys`] (edge-triggered
//!   actions) but tracked in [`Input::held`] (continuous actions like panning);
//! - the wheel accumulates into [`Input::wheel`] (positive = away from user);
//! - left/right mouse buttons are tracked separately: left paints, right erases.

use powder::map;
use sdl3::event::Event;
use sdl3::keyboard::Keycode;
use sdl3::mouse::{MouseButton, MouseWheelDirection};
use sdl3::rect::Point;

pub struct Input {
    /// Last known mouse position in grid coordinates (window pixels scaled by
    /// GRID/WINDOW), updated on button presses and any mouse motion.
    pub cursur_pos: Option<Point>,
    /// Left mouse button currently held (painting).
    pub mouse_left: bool,
    /// Right mouse button currently held (erasing).
    pub mouse_right: bool,
    pub quit: bool,
    /// Keycodes pressed since the last frame — edge-triggered, OS auto-repeat
    /// filtered out. The game loop clears this after processing each frame.
    pub keys: Vec<Keycode>,
    /// Keys currently held down (auto-repeat included), for continuous
    /// actions such as arrow-key panning.
    pub held: Vec<Keycode>,
    /// Accumulated vertical mouse-wheel ticks since the last frame
    /// (positive = scrolled away from the user). Cleared each frame.
    pub wheel: i32,
}

impl Input {
    pub fn new() -> Self {
        Input {
            cursur_pos: None,
            mouse_left: false,
            mouse_right: false,
            quit: false,
            keys: vec![],
            held: vec![],
            wheel: 0,
        }
    }

    /// True if any of `keys` is currently held down.
    pub fn is_held(&self, key: Keycode) -> bool {
        self.held.contains(&key)
    }
}

/// Map a window pixel x to grid coordinates.
fn to_grid_x(x: f32) -> i32 {
    (x * map::GRID_WIDTH as f32 / map::WINDOW_WIDTH as f32) as i32
}

/// Map a window pixel y to grid coordinates.
fn to_grid_y(y: f32) -> i32 {
    (y * map::GRID_HEIGHT as f32 / map::WINDOW_HEIGHT as f32) as i32
}

/// Poll all pending SDL events into `input`. Call once per frame.
pub fn get_mouse_event(event_pump: &mut sdl3::EventPump, input: &mut Input) {
    for event in event_pump.poll_iter() {
        match event {
            Event::Quit { .. } => input.quit = true,

            Event::MouseButtonDown { x, y, mouse_btn, .. } => {
                input.cursur_pos = Some(Point::new(to_grid_x(x), to_grid_y(y)));
                match mouse_btn {
                    MouseButton::Left => input.mouse_left = true,
                    MouseButton::Right => input.mouse_right = true,
                    _ => {}
                }
            }

            Event::MouseButtonUp { mouse_btn, .. } => match mouse_btn {
                MouseButton::Left => input.mouse_left = false,
                MouseButton::Right => input.mouse_right = false,
                _ => {}
            },

            Event::MouseMotion { x, y, .. } => {
                // Track position even without a button held, so a press paints
                // at the cursor immediately and HUD hover stays possible.
                input.cursur_pos = Some(Point::new(to_grid_x(x), to_grid_y(y)));
            }

            Event::MouseWheel {
                y, direction, ..
            } => {
                let sign = match direction {
                    MouseWheelDirection::Normal => 1,
                    MouseWheelDirection::Flipped => -1,
                    MouseWheelDirection::Unknown(_) => 1,
                };
                input.wheel += (y as i32) * sign;
            }

            Event::KeyDown {
                keycode: Some(keycode),
                repeat,
                ..
            } => {
                if !repeat {
                    input.keys.push(keycode);
                }
                if !input.held.contains(&keycode) {
                    input.held.push(keycode);
                }
            }

            Event::KeyUp {
                keycode: Some(keycode), ..
            } => {
                input.held.retain(|held| *held != keycode);
            }

            _ => {}
        }
    }
}