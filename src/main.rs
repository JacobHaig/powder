use map::{Partical, ParticalType};
use sdl2::pixels::Color;

use std::time::Duration;

use crate::event::Input;

mod event;
mod map;
mod render;
mod sim;

#[macro_use]
extern crate num_derive;

pub fn main() {
    let sdl_context = sdl2::init().unwrap();
    let video_subsystem = sdl_context.video().unwrap();

    let window = video_subsystem
        .window(
            "sander",
            map::WINDOW_WIDTH as u32,
            map::WINDOW_HEIGHT as u32,
        )
        .position_centered()
        .build()
        .unwrap();

    let mut canvas = window.into_canvas().build().unwrap();

    canvas.set_draw_color(Color::RGB(0, 0, 0));
    canvas.clear();
    canvas.present();

    let texture_creator = canvas.texture_creator();
    let mut texture = texture_creator
        .create_texture(
            sdl2::pixels::PixelFormatEnum::BGR888,
            sdl2::render::TextureAccess::Streaming,
            map::GRID_WIDTH as u32,
            map::GRID_HEIGHT as u32,
        )
        .unwrap();

    let mut input = Input {
        cursur_pos: None,
        mouse_down: false,
        quit: false,
        keys: vec![],
    };

    let mut event_pump = sdl_context.event_pump().unwrap();

    // const INIT: Box<Partical> = None;

    let mut map = map::Map {
        grid: vec![vec![Partical::new(ParticalType::Air); map::GRID_WIDTH]; map::GRID_HEIGHT],
    };

    let mut selected_type: u32 = 1;

    'running: loop {
        event::get_mouse_event(&mut event_pump, &mut input);

        match input {
            Input { quit: true, .. } => break 'running,
            Input {
                cursur_pos: Some(pos),
                mouse_down: true,
                ..
            } => circle_partical(&mut map, pos.x, map::GRID_HEIGHT as i32 - pos.y, selected_type),
            _ => {}
        }

        for key in &input.keys {
            if key.to_string() == "1" {
                selected_type += 1;
                // cycle back to 0 (Air) if past the last valid variant
                if num::FromPrimitive::from_u32(selected_type).map(|_: map::ParticalType| ()).is_none() {
                    selected_type = 0;
                }
            }
        }
        input.keys.clear();

        sim::update(&mut map);

        // let now = std::time::Instant::now();
        // println!("Elapsed: {:.8?}", now.elapsed().as_secs_f32());
        render::draw_texture(&mut canvas, &mut texture, &map);

        canvas.present();

        std::thread::sleep(Duration::from_secs_f32(1.0 / 100.0));
    }
}

fn circle_partical(grid: &mut map::Map, x: i32, y: i32, selected_type: u32) {
    let radius = 10;

    for yy in -radius..radius {
        for xx in -radius..radius {
            if xx * xx + yy * yy < radius * radius {
                if let Some(p) = grid.get_at((x + xx) as isize, (y + yy) as isize) {
                    let partical_type = partical_from_u32(selected_type);
                    let partical = Partical::new(partical_type);

                    if p.partical_type == ParticalType::Air {
                        grid.set_at((x + xx) as isize, (y + yy) as isize, partical);
                    }
                }
            }
        }
    }
}

fn partical_from_u32(value: u32) -> map::ParticalType {
    let element = num::FromPrimitive::from_u32(value);
    match element {
        Some(e) => e,
        None => map::ParticalType::Air,
    }
}
