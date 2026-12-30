use powder::map;
use powder::world::World;
use sdl3::render::{Canvas, Texture};
use sdl3::video::Window;

const COLORS: usize = 4;

fn world_to_pixels(world: &World) -> Vec<u8> {
    let width = map::GRID_WIDTH;
    let height = map::GRID_HEIGHT;
    let mut pixel = vec![0u8; width * height * COLORS];

    let cam_x = world.camera.x as i32;
    let cam_y = world.camera.y as i32;

    for screen_y in 0..height {
        for screen_x in 0..width {
            // screen_y=0 is top; world y increases upward, so flip.
            let wx = cam_x + screen_x as i32;
            let wy = cam_y + (height - 1 - screen_y) as i32;

            let color = world.get_at(wx, wy).map(|p| p.color).unwrap_or([0, 0, 0]);

            let idx = (screen_x + screen_y * width) * COLORS;
            pixel[idx] = color[0];
            pixel[idx + 1] = color[1];
            pixel[idx + 2] = color[2];
        }
    }

    pixel
}

pub fn draw_texture(
    canvas: &mut Canvas<Window>,
    texture: &mut Texture<'_>,
    world: &World,
) {
    let pixels = world_to_pixels(world);
    texture
        .update(None, &pixels, map::GRID_WIDTH * COLORS)
        .expect("Error updating texture");
    canvas.copy(texture, None, None).expect("Error copying texture");
}
