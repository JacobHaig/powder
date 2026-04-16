use sdl2::pixels::Color;
use sdl2::rect::Point;
use sdl2::render::Canvas;
use sdl2::video::Window;
use std::usize;

use crate::map;
use crate::map::Map;

fn draw_pixel(canvas: &mut Canvas<Window>, x: i32, y: i32) {
    canvas.set_draw_color(Color::RGB(255, 255, 255));
    canvas
        .draw_point(Point::new(x, map::GRID_HEIGHT as i32 - y - 1))
        .unwrap();
}

const COLORS: usize = 4;
const SIZE: usize = map::GRID_WIDTH * map::GRID_HEIGHT * COLORS;

fn grid_to_pixels(grid: &Map) -> Vec<u8> {
    let mut pixel = vec![0; SIZE];

    for (index, colors) in grid
        .grid
        .iter()
        .rev()
        .flatten()
        .map(|b_partical| &b_partical.color)
        .enumerate()
    {
        let step = index * COLORS;

        pixel[step + 0] = colors[0]; // RED
        pixel[step + 1] = colors[1]; // GREEN
        pixel[step + 2] = colors[2]; // BLUE
    }

    pixel
}

pub fn draw_texture(canvas: &mut Canvas<Window>, texture: &mut sdl2::render::Texture, grid: &Map) {
    let pixels = grid_to_pixels(grid);

    texture
        .update(None, &pixels, map::GRID_WIDTH * COLORS)
        .expect("Error Updating texture");

    canvas
        .copy(texture, None, None)
        .expect("Error Copying texture");
}
