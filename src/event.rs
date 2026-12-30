use powder::map;
use sdl3::event::Event;
use sdl3::keyboard::Keycode;
use sdl3::rect::Point;

pub struct Input {
    pub cursur_pos: Option<Point>,
    pub mouse_down: bool,
    pub quit: bool,
    pub keys: Vec<Keycode>,
}

pub fn get_mouse_event(event_pump: &mut sdl3::EventPump, input: &mut Input) {
    for event in event_pump.poll_iter() {
        match event {
            Event::Quit { .. } => input.quit = true,

            Event::MouseButtonDown { x, y, .. } => {
                input.mouse_down = true;

                // SDL3 reports mouse positions as f32 window pixels.
                let x = (x * map::GRID_WIDTH as f32 / map::WINDOW_WIDTH as f32) as i32;
                let y = (y * map::GRID_HEIGHT as f32 / map::WINDOW_HEIGHT as f32) as i32;

                input.cursur_pos = Some(Point::new(x, y));
            }

            Event::KeyDown {
                keycode: Some(keycode), ..
            } => {
                input.keys = vec![keycode]; // Todo: change push keys
            }

            Event::KeyUp { .. } => {
                input.keys = vec![]; // Todo: change push keys
            }

            Event::MouseButtonUp { .. } => input.mouse_down = false,

            Event::MouseMotion {
                x,
                y,
                mousestate,
                ..
            } => {
                if mousestate.left() {
                    let x = (x * map::GRID_WIDTH as f32 / map::WINDOW_WIDTH as f32) as i32;
                    let y = (y * map::GRID_HEIGHT as f32 / map::WINDOW_HEIGHT as f32) as i32;
                    input.cursur_pos = Some(Point::new(x, y));
                }
            }
            _ => {}
        }
    }
}