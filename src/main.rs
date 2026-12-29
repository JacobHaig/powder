use map::{Partical, ParticalType};
use sdl2::pixels::Color;

use std::time::Duration;

use crate::event::Input;

mod chunk;
mod event;
mod map;
mod render;
mod sim;
mod world;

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

    let mut world = world::World::new();
    world.update_active_chunks();

    let mut selected_type: u32 = 1;

    'running: loop {
        event::get_mouse_event(&mut event_pump, &mut input);

        match input {
            Input { quit: true, .. } => break 'running,
            Input {
                cursur_pos: Some(pos),
                mouse_down: true,
                ..
            } => {
                let wx = world.camera.x as i32 + pos.x;
                let wy = world.camera.y as i32 + (map::GRID_HEIGHT as i32 - pos.y);
                circle_partical(&mut world, wx, wy, selected_type);
            }
            _ => {}
        }

        for key in &input.keys {
            match key.to_string().as_str() {
                "1" => {
                    selected_type += 1;
                    if num::FromPrimitive::from_u32(selected_type)
                        .map(|_: map::ParticalType| ())
                        .is_none()
                    {
                        selected_type = 0;
                    }
                }
                "Left" => world.camera.x -= 10.0,
                "Right" => world.camera.x += 10.0,
                "Up" => world.camera.y += 10.0,
                "Down" => world.camera.y -= 10.0,
                _ => {}
            }
        }
        input.keys.clear();

        world.update_active_chunks();
        sim::update(&mut world);
        render::draw_texture(&mut canvas, &mut texture, &world);

        canvas.present();

        std::thread::sleep(Duration::from_secs_f32(1.0 / 100.0));
    }
}

fn circle_partical(world: &mut world::World, wx: i32, wy: i32, selected_type: u32) {
    let radius = 10i32;
    for yy in -radius..radius {
        for xx in -radius..radius {
            if xx * xx + yy * yy < radius * radius {
                let tx = wx + xx;
                let ty = wy + yy;
                if world
                    .get_at(tx, ty)
                    .map(|p| p.partical_type == ParticalType::Air)
                    .unwrap_or(false)
                {
                    world.set_at(tx, ty, Partical::new(partical_from_u32(selected_type)));
                }
            }
        }
    }
}

fn partical_from_u32(value: u32) -> map::ParticalType {
    match num::FromPrimitive::from_u32(value) {
        Some(e) => e,
        None => map::ParticalType::Air,
    }
}
