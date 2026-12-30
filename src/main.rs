use powder::map::{self, Partical, ParticalType};
use powder::{sim, world};
use sdl3::keyboard::Keycode;
use sdl3::pixels::{Color, PixelFormat};
use sdl3::render::TextureAccess;

use std::time::Instant;

use crate::event::Input;

mod event;
mod render;

/// Simulation runs on a fixed 100 Hz timestep, independent of frame rate.
const TICK_SECS: f32 = 1.0 / 100.0;
/// Cap catch-up ticks per frame so a slow frame cannot trigger a death spiral.
const MAX_TICKS_PER_FRAME: usize = 5;

pub fn main() {
    let sdl_context = sdl3::init().unwrap();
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

    let mut canvas = window.into_canvas();

    canvas.set_draw_color(Color::RGB(0, 0, 0));
    canvas.clear();
    canvas.present();

    let texture_creator = canvas.texture_creator();
    // XBGR8888: explicit 32-bit format, memory order R,G,B,X on little-endian —
    // the same layout as SDL2's misleadingly-named "BGR888" (which was XBGR8888).
    let mut texture = texture_creator
        .create_texture(
            PixelFormat::XBGR8888,
            TextureAccess::Streaming,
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

    // Fixed-timestep pacing: real elapsed time accumulates into sim ticks.
    let mut last = Instant::now();
    let mut accumulator = 0.0f32;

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
            match key {
                Keycode::_1 => {
                    selected_type += 1;
                    if num_traits::FromPrimitive::from_u32(selected_type)
                        .map(|_: map::ParticalType| ())
                        .is_none()
                    {
                        selected_type = 0;
                    }
                }
                Keycode::Left => world.camera.x -= 10.0,
                Keycode::Right => world.camera.x += 10.0,
                Keycode::Up => world.camera.y += 10.0,
                Keycode::Down => world.camera.y -= 10.0,
                _ => {}
            }
        }
        input.keys.clear();

        // Accumulate real time since the last frame, capped so that a long
        // stall cannot make us simulate a huge backlog in one go.
        let now = Instant::now();
        accumulator += now.duration_since(last).as_secs_f32();
        last = now;

        let mut behind = false;
        if accumulator > MAX_TICKS_PER_FRAME as f32 * TICK_SECS {
            accumulator = MAX_TICKS_PER_FRAME as f32 * TICK_SECS;
            behind = true;
        }

        // One sim tick per fixed 1/100 s of elapsed time; render every frame.
        let mut ticks = 0;
        while accumulator >= TICK_SECS && ticks < MAX_TICKS_PER_FRAME {
            world.update_active_chunks();
            sim::update(&mut world);
            accumulator -= TICK_SECS;
            ticks += 1;
        }

        render::draw_texture(&mut canvas, &mut texture, &world);

        canvas.present();

        // If we were behind, loop immediately to catch up; otherwise sleep
        // out the remainder of the tick so the loop runs at ~100 Hz.
        if !behind {
            std::thread::sleep(std::time::Duration::from_secs_f32(
                (TICK_SECS - accumulator).max(0.0),
            ));
        }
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
    match num_traits::FromPrimitive::from_u32(value) {
        Some(e) => e,
        None => map::ParticalType::Air,
    }
}