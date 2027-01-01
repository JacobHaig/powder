use crate::{HudState, OverlayState};
use powder::map;
use powder::terrain;
use powder::world::World;
use sdl3::pixels::Color;
use sdl3::render::{BlendMode, Canvas, FRect, RenderTarget, Texture};
use sdl3::video::Window;

const COLORS: usize = 4;

/// Render the `width`×`height` cells of the world whose bottom-left corner is
/// the camera into an RGBX pixel buffer (row-major, top row first). `width` and
/// `height` are the viewport in cells, which the caller derives from the current
/// zoom level — at 4 px/cell that is 500×250, at 8 px/cell it is 250×125, etc.
fn world_to_pixels(world: &World, width: i32, height: i32) -> Vec<u8> {
    let mut pixel = vec![0u8; (width as usize) * (height as usize) * COLORS];

    let cam_x = world.camera.x as i32;
    let cam_y = world.camera.y as i32;

    // Sandbox worlds give Air two looks: the sky gradient above ground and a
    // dark, slightly warm backdrop inside caves (see [`terrain::air_colour_at`]).
    // Generated Air cells already carry those colours, but Air the sim creates
    // (holes left by falling sand, erased cells) would stay near-white — so
    // recompute the colour from world position for every Air cell. The surface
    // height is cached per screen column, keeping the pass cheap. Campaign
    // levels never enable terrain, so they rasterise exactly as before.
    let surface_by_col: Vec<i32> = if world.terrain_enabled() {
        (0..width)
            .map(|i| terrain::height_at(cam_x + i, world.seed).floor() as i32)
            .collect()
    } else {
        Vec::new()
    };

    for screen_y in 0..height {
        for screen_x in 0..width {
            // screen_y=0 is top; world y increases upward, so flip.
            let wx = cam_x + screen_x;
            let wy = cam_y + (height - 1 - screen_y);

            let color = match world.get_at(wx, wy) {
                Some(p)
                    if !surface_by_col.is_empty() && p.partical_type == map::ParticalType::Air =>
                {
                    terrain::air_colour_at(wx, wy, surface_by_col[screen_x as usize], world.seed)
                }
                Some(p) => p.color,
                None => [0, 0, 0],
            };

            let idx = ((screen_x + screen_y * width) as usize) * COLORS;
            pixel[idx] = color[0];
            pixel[idx + 1] = color[1];
            pixel[idx + 2] = color[2];
        }
    }

    pixel
}

/// Upload the world at the current zoom into `texture` (sized `view_w`×`view_h`
/// cells) and blit it onto the window. The texture was created with nearest
/// filtering, so the `view_w`×`view_h` → window upscale keeps every cell a crisp
/// square block instead of interpolating.
///
/// `dest` is an optional destination rect `(x, y, w, h)` in window pixels: the
/// whole texture is scaled into it. `None` blits over the full window (the
/// sandbox path). The campaign passes the viewport region *above* the bottom
/// palette bar (see `HUD_BOTTOM_H`), so no world cell ever renders under the
/// bar — the reserved-space mechanism behind the "nothing important under the
/// bar" rule.
pub fn draw_texture(
    canvas: &mut Canvas<Window>,
    texture: &mut Texture<'_>,
    world: &World,
    view_w: i32,
    view_h: i32,
    dest: Option<(i32, i32, i32, i32)>,
) {
    let pixels = world_to_pixels(world, view_w, view_h);
    texture
        .update(None, &pixels, (view_w as usize) * COLORS)
        .expect("Error updating texture");
    let dst = dest.map(|(x, y, w, h)| FRect::new(x as f32, y as f32, w as f32, h as f32));
    canvas
        .copy(texture, None, dst)
        .expect("Error copying texture");
}

// ---------------------------------------------------------------------------
// B1: bitmap font + text rendering
// ---------------------------------------------------------------------------

/// 8×8 bitmap font, one entry per printable ASCII char (32..=126), indexed by
/// `ch as usize - 32`. Each entry is 8 row bytes, top row first; bit 7 of a
/// row byte is the leftmost pixel. Glyphs are hand-designed ASCII art
/// (original work — public domain); caps/digits sit in rows 1–6, lowercase
/// x-height bodies in rows 2–6, descenders reach row 7. Characters outside
/// the printable-ASCII range render as blank.
const FONT8X8: [[u8; 8]; 95] = [
    // ' '
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '!'
    [0x00, 0x20, 0x20, 0x20, 0x20, 0x00, 0x20, 0x00],
    // '\"'
    [0x00, 0x50, 0x50, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '#'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '$'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '%'
    [0x00, 0xC8, 0xD0, 0x20, 0x40, 0x98, 0x18, 0x00],
    // '&'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '\''
    [0x00, 0x20, 0x20, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '('
    [0x00, 0x18, 0x20, 0x40, 0x40, 0x20, 0x18, 0x00],
    // ')'
    [0x00, 0x60, 0x10, 0x08, 0x08, 0x10, 0x60, 0x00],
    // '*'
    [0x00, 0x88, 0x50, 0x20, 0x50, 0x88, 0x00, 0x00],
    // '+'
    [0x00, 0x00, 0x20, 0x20, 0xFC, 0x20, 0x20, 0x00],
    // ','
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x60, 0x20, 0x40],
    // '-'
    [0x00, 0x00, 0x00, 0x78, 0x00, 0x00, 0x00, 0x00],
    // '.'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x60, 0x60, 0x00],
    // '/'
    [0x00, 0x08, 0x08, 0x10, 0x20, 0x40, 0x80, 0x00],
    // '0'
    [0x00, 0x78, 0x84, 0x9C, 0xC4, 0x84, 0x78, 0x00],
    // '1'
    [0x00, 0x10, 0x30, 0x10, 0x10, 0x10, 0x78, 0x00],
    // '2'
    [0x00, 0x78, 0x84, 0x08, 0x30, 0x40, 0xFC, 0x00],
    // '3'
    [0x00, 0xF0, 0x08, 0x70, 0x08, 0x88, 0x70, 0x00],
    // '4'
    [0x00, 0x10, 0x30, 0x50, 0xFC, 0x10, 0x10, 0x00],
    // '5'
    [0x00, 0xFC, 0x80, 0xF0, 0x08, 0x88, 0x70, 0x00],
    // '6'
    [0x00, 0x78, 0x80, 0xF0, 0x88, 0x88, 0x70, 0x00],
    // '7'
    [0x00, 0xFC, 0x08, 0x10, 0x20, 0x20, 0x20, 0x00],
    // '8'
    [0x00, 0x78, 0x84, 0x78, 0x84, 0x84, 0x78, 0x00],
    // '9'
    [0x00, 0x78, 0x84, 0x84, 0x78, 0x08, 0x70, 0x00],
    // ':'
    [0x00, 0x00, 0x20, 0x20, 0x00, 0x20, 0x20, 0x00],
    // ';'
    [0x00, 0x00, 0x20, 0x20, 0x00, 0x20, 0x10, 0x20],
    // '<'
    [0x00, 0x00, 0x10, 0x20, 0x40, 0x20, 0x10, 0x00],
    // '='
    [0x00, 0x00, 0x78, 0x00, 0x78, 0x00, 0x00, 0x00],
    // '>'
    [0x00, 0x00, 0x40, 0x20, 0x10, 0x20, 0x40, 0x00],
    // '?'
    [0x00, 0x78, 0x84, 0x08, 0x10, 0x20, 0x00, 0x20],
    // '@'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // 'A'
    [0x00, 0x78, 0x84, 0x84, 0xFC, 0x84, 0x84, 0x00],
    // 'B'
    [0x00, 0xF0, 0x88, 0xF0, 0x88, 0x88, 0xF0, 0x00],
    // 'C'
    [0x00, 0x78, 0x80, 0x80, 0x80, 0x80, 0x78, 0x00],
    // 'D'
    [0x00, 0xF0, 0x88, 0x88, 0x88, 0x88, 0xF0, 0x00],
    // 'E'
    [0x00, 0xFC, 0x80, 0xF0, 0x80, 0x80, 0xFC, 0x00],
    // 'F'
    [0x00, 0xFC, 0x80, 0xF0, 0x80, 0x80, 0x80, 0x00],
    // 'G'
    [0x00, 0x78, 0x80, 0x9C, 0x84, 0x84, 0x78, 0x00],
    // 'H'
    [0x00, 0x88, 0x88, 0xFC, 0x88, 0x88, 0x88, 0x00],
    // 'I'
    [0x00, 0xFC, 0x10, 0x10, 0x10, 0x10, 0xFC, 0x00],
    // 'J'
    [0x00, 0x3C, 0x08, 0x08, 0x08, 0x88, 0x70, 0x00],
    // 'K'
    [0x00, 0x88, 0x90, 0xE0, 0xC0, 0x90, 0x88, 0x00],
    // 'L'
    [0x00, 0x80, 0x80, 0x80, 0x80, 0x80, 0xFC, 0x00],
    // 'M'
    [0x00, 0x88, 0xD8, 0xA8, 0x88, 0x88, 0x88, 0x00],
    // 'N'
    [0x00, 0x88, 0xC8, 0xA8, 0x98, 0x88, 0x88, 0x00],
    // 'O'
    [0x00, 0x78, 0x84, 0x84, 0x84, 0x84, 0x78, 0x00],
    // 'P'
    [0x00, 0xF0, 0x88, 0x88, 0xF0, 0x80, 0x80, 0x00],
    // 'Q'
    [0x00, 0x78, 0x84, 0x84, 0x94, 0x88, 0x74, 0x00],
    // 'R'
    [0x00, 0xF0, 0x88, 0x88, 0xF0, 0x90, 0x88, 0x00],
    // 'S'
    [0x00, 0x78, 0x80, 0x70, 0x08, 0x08, 0xF0, 0x00],
    // 'T'
    [0x00, 0xFC, 0x10, 0x10, 0x10, 0x10, 0x10, 0x00],
    // 'U'
    [0x00, 0x88, 0x88, 0x88, 0x88, 0x88, 0x78, 0x00],
    // 'V'
    [0x00, 0x88, 0x88, 0x88, 0x88, 0x50, 0x20, 0x00],
    // 'W'
    [0x00, 0x88, 0x88, 0xA8, 0xA8, 0xD8, 0x88, 0x00],
    // 'X'
    [0x00, 0x88, 0x88, 0x50, 0x20, 0x50, 0x88, 0x00],
    // 'Y'
    [0x00, 0x88, 0x88, 0x50, 0x20, 0x20, 0x20, 0x00],
    // 'Z'
    [0x00, 0xFC, 0x08, 0x10, 0x20, 0x40, 0xFC, 0x00],
    // '['
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '\\'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // ']'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '^'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '_'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '`'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // 'a'
    [0x00, 0x00, 0x70, 0x08, 0x78, 0x88, 0x78, 0x00],
    // 'b'
    [0x00, 0x80, 0x80, 0xB0, 0x88, 0x88, 0xB0, 0x00],
    // 'c'
    [0x00, 0x00, 0x70, 0x80, 0x80, 0x80, 0x70, 0x00],
    // 'd'
    [0x00, 0x08, 0x08, 0x68, 0x88, 0x88, 0x68, 0x00],
    // 'e'
    [0x00, 0x00, 0x70, 0x88, 0xFC, 0x80, 0x70, 0x00],
    // 'f'
    [0x00, 0x30, 0x48, 0x40, 0xE0, 0x40, 0x40, 0x00],
    // 'g'
    [0x00, 0x00, 0x78, 0x88, 0x88, 0x78, 0x08, 0xE0],
    // 'h'
    [0x00, 0x80, 0x80, 0xB0, 0x88, 0x88, 0x88, 0x00],
    // 'i'
    [0x00, 0x20, 0x00, 0x20, 0x20, 0x20, 0x20, 0x00],
    // 'j'
    [0x00, 0x08, 0x00, 0x08, 0x08, 0x08, 0x88, 0x70],
    // 'k'
    [0x00, 0x80, 0x80, 0x90, 0xE0, 0x90, 0x88, 0x00],
    // 'l'
    [0x00, 0x60, 0x20, 0x20, 0x20, 0x20, 0x70, 0x00],
    // 'm'
    [0x00, 0x00, 0xD0, 0xA8, 0xA8, 0xA8, 0xA8, 0x00],
    // 'n'
    [0x00, 0x00, 0xB0, 0x88, 0x88, 0x88, 0x88, 0x00],
    // 'o'
    [0x00, 0x00, 0x70, 0x88, 0x88, 0x88, 0x70, 0x00],
    // 'p'
    [0x00, 0x00, 0xB0, 0x88, 0x88, 0xB0, 0x80, 0x80],
    // 'q'
    [0x00, 0x00, 0x68, 0x88, 0x88, 0x68, 0x08, 0x08],
    // 'r'
    [0x00, 0x00, 0xB0, 0xC0, 0x80, 0x80, 0x80, 0x00],
    // 's'
    [0x00, 0x00, 0x78, 0x80, 0x70, 0x08, 0xF0, 0x00],
    // 't'
    [0x00, 0x40, 0x40, 0xE0, 0x40, 0x40, 0x30, 0x00],
    // 'u'
    [0x00, 0x00, 0x88, 0x88, 0x88, 0x88, 0x78, 0x00],
    // 'v'
    [0x00, 0x00, 0x88, 0x88, 0x88, 0x50, 0x20, 0x00],
    // 'w'
    [0x00, 0x00, 0x88, 0x88, 0xA8, 0xA8, 0x50, 0x00],
    // 'x'
    [0x00, 0x00, 0x88, 0x50, 0x20, 0x50, 0x88, 0x00],
    // 'y'
    [0x00, 0x00, 0x88, 0x88, 0x50, 0x20, 0x40, 0x80],
    // 'z'
    [0x00, 0x00, 0xFC, 0x10, 0x20, 0x40, 0xFC, 0x00],
    // '{'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '|'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '}'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // '~'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
];

/// 16×16 five-pointed star mask (rows as `u16`, bit 15 = leftmost pixel),
/// generated from exact pentagram geometry (outer radius 7.8, inner radius
/// 7.8 × cos 72°/cos 36° ≈ 0.382). Used by [`draw_star`] for the win-overlay
/// star rating — a shape, not a font glyph.
const STAR16: [u16; 16] = [
    0x0000, 0x0000, 0x0180, 0x0180, 0x0180, 0x03C0, 0x3FFC, 0x1FF8, 0x07E0, 0x07E0, 0x07E0, 0x0E70,
    0x0C30, 0x0810, 0x0000, 0x0000,
];

/// Row bytes for `ch` (bit 7 = leftmost pixel, top row first). Characters
/// outside printable ASCII return an all-zero (blank) glyph.
pub fn glyph_rows(ch: char) -> [u8; 8] {
    let c = ch as u32;
    if (32..=126).contains(&c) {
        FONT8X8[(c - 32) as usize]
    } else {
        [0; 8]
    }
}

/// Width in pixels of `text` drawn with [`draw_text`] at the given scale
/// (monospace: every char occupies an 8-px cell, including its right bearing).
pub fn text_width(text: &str, scale: i32) -> i32 {
    text.chars().count() as i32 * 8 * scale.max(1)
}

/// Draw `text` with the embedded 8×8 bitmap font. Each glyph cell is 8×8
/// pixels scaled by `scale`; lit pixels are drawn as horizontal run rectangles
/// in a single batched `fill_rects` call. Top-left of the text is (`x`, `y`).
///
/// Generic over the render target so the same code path serves the game window
/// and the offscreen surface used by the pixel tests below.
pub fn draw_text<T: RenderTarget>(
    canvas: &mut Canvas<T>,
    text: &str,
    x: i32,
    y: i32,
    color: Color,
    scale: i32,
) {
    let scale = scale.max(1);
    canvas.set_draw_color(color);
    let mut rects: Vec<FRect> = Vec::new();
    let mut px = x;
    for ch in text.chars() {
        let rows = glyph_rows(ch);
        for (row_idx, bits) in rows.iter().enumerate() {
            let mut col = 0u32;
            while col < 8 {
                if bits & (0x80u8 >> col) != 0 {
                    let start = col;
                    while col < 8 && bits & (0x80u8 >> col) != 0 {
                        col += 1;
                    }
                    rects.push(FRect::new(
                        (px + start as i32 * scale) as f32,
                        (y + row_idx as i32 * scale) as f32,
                        ((col - start) as i32 * scale) as f32,
                        scale as f32,
                    ));
                } else {
                    col += 1;
                }
            }
        }
        px += 8 * scale;
    }
    if !rects.is_empty() {
        let _ = canvas.fill_rects(&rects);
    }
}

/// True if the star-mask pixel at (`row`, `col`) touches a non-lit pixel (or
/// the mask border), i.e. belongs to the star's outline.
fn star_is_edge(row: usize, col: usize) -> bool {
    for dy in 0i32..=2 {
        for dx in 0i32..=2 {
            let y = row as i32 + dy - 1;
            let x = col as i32 + dx - 1;
            let lit = (0..16).contains(&y)
                && (0..16).contains(&x)
                && STAR16[y as usize] & (1 << (15 - x as u16)) != 0;
            if !lit {
                return true;
            }
        }
    }
    false
}

/// Draw the 16×16 star shape centred on (`cx`, `cy`), one mask pixel per
/// `scale`×`scale` block. `filled` draws the whole star; otherwise only the
/// outline pixels are drawn (used for un-earned stars).
pub fn draw_star<T: RenderTarget>(
    canvas: &mut Canvas<T>,
    cx: i32,
    cy: i32,
    scale: i32,
    filled: bool,
    color: Color,
) {
    let scale = scale.max(1);
    canvas.set_draw_color(color);
    let mut rects: Vec<FRect> = Vec::new();
    for (row, bits) in STAR16.iter().enumerate() {
        for col in 0..16u16 {
            if bits & (1u16 << (15 - col)) == 0 {
                continue;
            }
            if !filled && !star_is_edge(row, col as usize) {
                continue;
            }
            rects.push(FRect::new(
                (cx + (col as i32 - 8) * scale) as f32,
                (cy + (row as i32 - 8) * scale) as f32,
                scale as f32,
                scale as f32,
            ));
        }
    }
    if !rects.is_empty() {
        let _ = canvas.fill_rects(&rects);
    }
}

// ---------------------------------------------------------------------------
// B2: HUD rendering (view state structs live in main.rs)
// ---------------------------------------------------------------------------

// The HUD band heights live in the shared layout contract (`powder::game::
// layout`) — the single source of truth the capture tool mirrors (see the
// module docs there). Re-exported here so `render::HUD_BOTTOM_H` keeps
// resolving for the shell: the campaign world viewport is drawn above the
// bottom band, so no world cell ever renders under the palette bar.
pub use powder::game::layout::{HUD_BOTTOM_H, HUD_TOP_H};
/// HUD text scale (glyphs are 8 px tall at scale 1 → 16 px here).
const HUD_SCALE: i32 = 2;
/// The campaign opening-pause hint, drawn under the PAUSED indicator while a
/// campaign level sits paused before its first tick (the shell supplies it
/// through [`HudState::hint`]). FONT8X8-only text — gated by
/// `pause_hint_uses_only_font_covered_chars` below (the font has no em dash
/// or arrow glyphs; an uncovered char would show as a gap).
pub const PAUSE_HINT: &str = "Place now. Space starts.";
/// Tints cycled across goal zones so multiple zones stay distinguishable.
const ZONE_TINTS: [[u8; 3]; 4] = [
    [80, 200, 255],  // cyan
    [255, 200, 80],  // amber
    [160, 255, 120], // green
    [255, 120, 200], // pink
];

/// Window pixels per world cell. The window is the grid × 4 on both axes
/// (2000×1000 window, 500×250 grid), so one scale serves both axes.
fn view_scale() -> f32 {
    map::WINDOW_WIDTH as f32 / map::GRID_WIDTH as f32
}

/// Tinted translucent rects over goal zones (world→screen via the camera),
/// each with its player-facing label drawn inside the zone's top-left corner.
///
/// Zones are y-up world rects; screen y grows downward, so a zone's top edge
/// sits at world `y + h`. The flip runs through the *viewport* height
/// (`hud.view_h`), never the full grid height: in campaign the viewport is
/// the region above the reserved palette-bar band, and zones must map
/// through the same height the world texture uses or they drift off the
/// world content they describe (the capture tool's `draw_zones` mirrors this
/// with the world image's height — see the drift test
/// `capture_matches_game_world_layout`). Drawn after the world texture and
/// before the HUD bars. Zones partly or wholly outside the viewport clip
/// naturally (SDL clips draws to the render target). A zone whose `label` is
/// empty gets no text (the pre-label behaviour — levels without labels keep
/// working).
pub fn draw_zones<T: RenderTarget>(canvas: &mut Canvas<T>, hud: &HudState) {
    if hud.zones.is_empty() {
        return;
    }
    let s = view_scale();
    let (cam_x, cam_y) = hud.camera;
    canvas.set_blend_mode(BlendMode::Blend);
    for (i, z) in hud.zones.iter().enumerate() {
        let tint = ZONE_TINTS[i % ZONE_TINTS.len()];
        let left = (z.x as f32 - cam_x as f32) * s;
        let top = (cam_y as f32 + hud.view_h as f32 - (z.y + z.h) as f32) * s;
        let w = z.w as f32 * s;
        let h = z.h as f32 * s;
        // ~22 % translucent fill (game plan §4.6: "tinted at ~30 % alpha").
        canvas.set_draw_color(Color::RGBA(tint[0], tint[1], tint[2], 56));
        let _ = canvas.fill_rect(FRect::new(left, top, w, h));
        // Opaque outline so the objective area reads at a glance.
        canvas.set_draw_color(Color::RGB(tint[0], tint[1], tint[2]));
        let _ = canvas.draw_rect(FRect::new(left, top, w, h));
        // The zone's display label, inside its top-left corner — the board
        // itself hints at what the zone is for, so the goal text never has to
        // quote an internal id.
        if !z.label.is_empty() {
            draw_text(
                canvas,
                z.label,
                (left + 4.0 * s) as i32,
                (top + 4.0 * s) as i32,
                Color::RGB(tint[0], tint[1], tint[2]),
                2,
            );
        }
    }
    canvas.set_blend_mode(BlendMode::None);
}

/// Top bar: level name (left), goal sentence (center, empty = no goal line,
/// i.e. sandbox), tick counter + par (right), plus a PAUSED indicator — and,
/// when the shell supplies one ([`HudState::hint`]: the campaign
/// opening-pause placement hint), the hint line centred under it.
pub fn draw_hud_top<T: RenderTarget>(canvas: &mut Canvas<T>, hud: &HudState) {
    let w = map::WINDOW_WIDTH as i32;
    canvas.set_blend_mode(BlendMode::Blend);
    canvas.set_draw_color(Color::RGBA(0, 0, 0, 200));
    let _ = canvas.fill_rect(FRect::new(0.0, 0.0, w as f32, HUD_TOP_H as f32));
    canvas.set_blend_mode(BlendMode::None);

    // Two-line goal area: line 1 = level name + objective + tick/par,
    // line 2 = live progress. HUD_TOP_H (48px) fits two 16px lines.
    let y1 = 6;
    let y2 = 26;
    draw_text(
        canvas,
        hud.level_name,
        12,
        y1,
        Color::RGB(255, 255, 255),
        HUD_SCALE,
    );

    if !hud.goal_objective.is_empty() {
        let ow = text_width(hud.goal_objective, HUD_SCALE);
        draw_text(
            canvas,
            hud.goal_objective,
            (w - ow) / 2,
            y1,
            Color::RGB(255, 220, 120),
            HUD_SCALE,
        );
    }

    let mut right = format!("TICK {}", hud.tick);
    if let Some(par) = hud.par_ticks {
        right.push_str(&format!(" / PAR {}", par));
    }
    let rw = text_width(&right, HUD_SCALE);
    draw_text(
        canvas,
        &right,
        w - 12 - rw,
        y1,
        Color::RGB(200, 200, 200),
        HUD_SCALE,
    );

    if !hud.goal_text.is_empty() {
        let gw = text_width(hud.goal_text, HUD_SCALE);
        draw_text(
            canvas,
            hud.goal_text,
            (w - gw) / 2,
            y2,
            Color::RGB(190, 190, 190),
            HUD_SCALE,
        );
    }

    if hud.paused {
        const P: &str = "PAUSED";
        let pw = text_width(P, HUD_SCALE);
        draw_text(
            canvas,
            P,
            (w - pw) / 2,
            HUD_TOP_H + 8,
            Color::RGB(255, 255, 120),
            HUD_SCALE,
        );
        // The campaign opening-pause hint (the shell supplies it only while
        // a campaign level sits paused before its first tick — see
        // [`HudState::hint`]): "place material now, Space starts the clock",
        // centred under the PAUSED indicator.
        if !hud.hint.is_empty() {
            let hw = text_width(hud.hint, HUD_SCALE);
            draw_text(
                canvas,
                hud.hint,
                (w - hw) / 2,
                HUD_TOP_H + 8 + 24,
                Color::RGB(255, 220, 120),
                HUD_SCALE,
            );
        }
    }
}

/// Bottom bar: element chips `[hotkey][swatch][count|name]` from the palette.
/// The selected chip is highlighted; quota-0 chips are dimmed. A brush-size
/// hint sits at the right edge.
pub fn draw_hud_bottom<T: RenderTarget>(canvas: &mut Canvas<T>, hud: &HudState) {
    let w = map::WINDOW_WIDTH as i32;
    let h = map::WINDOW_HEIGHT as i32;
    let bar_y = h - HUD_BOTTOM_H;
    canvas.set_blend_mode(BlendMode::Blend);
    canvas.set_draw_color(Color::RGBA(0, 0, 0, 200));
    let _ = canvas.fill_rect(FRect::new(0.0, bar_y as f32, w as f32, HUD_BOTTOM_H as f32));
    canvas.set_blend_mode(BlendMode::None);

    let chip_y = bar_y + (HUD_BOTTOM_H - 24) / 2;
    // Clear space between chips: the selection highlight around one chip must
    // never touch the next chip's hotkey glyph (the "1 Sand" frame used to
    // run into the "2" of Rock).
    const CHIP_GAP: i32 = 14;
    let mut x = 16;
    for (i, chip) in hud.chips.iter().enumerate() {
        let label = match chip.quota {
            Some(q) => q.to_string(),
            None => chip.name.to_string(),
        };
        let dimmed = chip.quota == Some(0);
        let text_color = if dimmed {
            Color::RGB(90, 90, 90)
        } else {
            Color::RGB(255, 255, 255)
        };

        // Chip geometry: [hotkey 16][gap 6][swatch 24][gap 8][label][pad 16]
        let label_w = text_width(&label, HUD_SCALE);
        let chip_w = 16 + 6 + 24 + 8 + label_w + 16;

        if i == hud.selected {
            // Highlight behind the selected chip.
            canvas.set_blend_mode(BlendMode::Blend);
            canvas.set_draw_color(Color::RGBA(255, 255, 255, 46));
            let _ = canvas.fill_rect(FRect::new(
                (x - 8) as f32,
                (chip_y - 8) as f32,
                (chip_w + 8) as f32,
                40.0,
            ));
            canvas.set_blend_mode(BlendMode::None);
            canvas.set_draw_color(Color::RGB(255, 255, 255));
            let _ = canvas.draw_rect(FRect::new(
                (x - 8) as f32,
                (chip_y - 8) as f32,
                (chip_w + 8) as f32,
                40.0,
            ));
        }

        draw_text(canvas, chip.hotkey, x, chip_y + 4, text_color, HUD_SCALE);
        x += 16 + 6;

        // Swatch (dimmed 65 % when the quota is exhausted).
        let (sr, sg, sb) = if dimmed {
            (
                (chip.color[0] as u16 * 35 / 100) as u8,
                (chip.color[1] as u16 * 35 / 100) as u8,
                (chip.color[2] as u16 * 35 / 100) as u8,
            )
        } else {
            (chip.color[0], chip.color[1], chip.color[2])
        };
        canvas.set_draw_color(Color::RGB(sr, sg, sb));
        let _ = canvas.fill_rect(FRect::new(x as f32, chip_y as f32, 24.0, 24.0));
        canvas.set_draw_color(Color::RGB(20, 20, 20));
        let _ = canvas.draw_rect(FRect::new(x as f32, chip_y as f32, 24.0, 24.0));
        x += 24 + 8;

        draw_text(canvas, &label, x, chip_y + 4, text_color, HUD_SCALE);
        x += label_w + 16 + CHIP_GAP;
    }

    // Brush-size hint, right edge.
    let brush = format!("BRUSH {}", hud.brush_radius);
    let bw = text_width(&brush, HUD_SCALE);
    draw_text(
        canvas,
        &brush,
        w - 16 - bw,
        chip_y + 4,
        Color::RGB(160, 160, 160),
        HUD_SCALE,
    );
}

/// Centered win/lose panel: result line, star rating (★★☆ via [`draw_star`]),
/// ticks vs par (+ best), the lose reason when applicable, and the prompt
/// line. Drawn over a dimmed screen.
pub fn draw_overlay<T: RenderTarget>(canvas: &mut Canvas<T>, ov: &OverlayState) {
    let w = map::WINDOW_WIDTH as i32;
    let h = map::WINDOW_HEIGHT as i32;

    // Dim the whole screen.
    canvas.set_blend_mode(BlendMode::Blend);
    canvas.set_draw_color(Color::RGBA(0, 0, 0, 140));
    let _ = canvas.fill_rect(FRect::new(0.0, 0.0, w as f32, h as f32));

    // Panel.
    let pw = 900;
    let ph = 480;
    let px = (w - pw) / 2;
    let py = (h - ph) / 2;
    canvas.set_draw_color(Color::RGBA(12, 12, 18, 235));
    let _ = canvas.fill_rect(FRect::new(px as f32, py as f32, pw as f32, ph as f32));
    canvas.set_blend_mode(BlendMode::None);
    let accent = if ov.won {
        Color::RGB(255, 215, 0)
    } else {
        Color::RGB(220, 80, 80)
    };
    canvas.set_draw_color(accent);
    let _ = canvas.draw_rect(FRect::new(px as f32, py as f32, pw as f32, ph as f32));

    // Result line.
    let result = if ov.won {
        "LEVEL COMPLETE!"
    } else {
        "LEVEL FAILED"
    };
    let rw = text_width(result, 4);
    draw_text(canvas, result, px + (pw - rw) / 2, py + 44, accent, 4);

    // Level name, small and grey.
    let lw = text_width(ov.level_name, HUD_SCALE);
    draw_text(
        canvas,
        ov.level_name,
        px + (pw - lw) / 2,
        py + 104,
        Color::RGB(150, 150, 150),
        HUD_SCALE,
    );

    // Stars: three, centered; filled up to `ov.stars`.
    let star_y = py + 200;
    for i in 0..3i32 {
        let filled = (i as u8) < ov.stars;
        draw_star(
            canvas,
            px + pw / 2 + (i - 1) * 140,
            star_y,
            3,
            filled,
            if filled {
                Color::RGB(255, 215, 0)
            } else {
                Color::RGB(80, 80, 80)
            },
        );
    }

    // Ticks vs par (+ best).
    let mut line = format!("TICKS {}", ov.ticks);
    if let Some(par) = ov.par_ticks {
        line.push_str(&format!(" / PAR {}", par));
    }
    let lw = text_width(&line, HUD_SCALE);
    draw_text(
        canvas,
        &line,
        px + (pw - lw) / 2,
        py + 272,
        Color::RGB(220, 220, 220),
        HUD_SCALE,
    );
    if let Some(best) = ov.best_ticks {
        let bline = format!("BEST {}", best);
        let bw = text_width(&bline, HUD_SCALE);
        draw_text(
            canvas,
            &bline,
            px + (pw - bw) / 2,
            py + 304,
            Color::RGB(150, 150, 150),
            HUD_SCALE,
        );
    }

    // Lose reason (goal-engine message), when present.
    if !ov.reason.is_empty() {
        let rw = text_width(ov.reason, HUD_SCALE);
        draw_text(
            canvas,
            ov.reason,
            px + (pw - rw) / 2,
            py + 344,
            Color::RGB(220, 130, 130),
            HUD_SCALE,
        );
    }

    // Prompt line.
    let prompt = if ov.won {
        "R RETRY    ENTER NEXT    ESC MENU"
    } else {
        "R RETRY    ESC MENU"
    };
    let pwid = text_width(prompt, HUD_SCALE);
    draw_text(
        canvas,
        prompt,
        px + (pw - pwid) / 2,
        py + ph - 64,
        Color::RGB(255, 255, 255),
        HUD_SCALE,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdl3::pixels::PixelFormat;
    use sdl3::surface::Surface;

    /// Read one pixel's RGB from a surface (little-endian host assumption;
    /// these tests only run on the dev machines, which are x86-64 Windows).
    fn surface_pixel_rgb(surface: &Surface, x: u32, y: u32) -> (u8, u8, u8) {
        let fmt = surface.pixel_format_enum();
        let masks = fmt.into_masks().expect("masks");
        let bpp = fmt.bytes_per_pixel();
        surface.with_lock(|bytes| {
            let pitch = surface.pitch() as usize;
            let off = y as usize * pitch + x as usize * bpp;
            let mut val: u32 = 0;
            for i in 0..bpp.min(4) {
                val |= (bytes[off + i] as u32) << (8 * i);
            }
            let chan = |mask: u32| -> u8 { ((val & mask) >> mask.trailing_zeros()) as u8 };
            (chan(masks.rmask), chan(masks.gmask), chan(masks.bmask))
        })
    }

    /// Render `text` onto a fresh black software-renderer surface and return
    /// the surface so pixels can be inspected. Assumes SDL is already init'd.
    fn render_to_surface(text: &str, scale: i32) -> Surface<'static> {
        let surface = Surface::new(128, 64, PixelFormat::ARGB8888).unwrap();
        let mut canvas = surface.into_canvas().unwrap();
        canvas.set_draw_color(Color::RGB(0, 0, 0));
        canvas.clear();
        draw_text(&mut canvas, text, 8, 8, Color::RGB(255, 255, 255), scale);
        canvas.into_surface()
    }

    #[test]
    fn glyph_rows_known_chars() {
        // 'A' row 1 is ".####..." => 0x78
        assert_eq!(glyph_rows('A')[1], 0x78);
        // '0' row 1 is ".####..." => 0x78, row 2 "#....#" => 0x84
        assert_eq!(glyph_rows('0')[1], 0x78);
        assert_eq!(glyph_rows('0')[2], 0x84);
        // 'z' row 6 (last body row) is "######.." => 0xFC
        assert_eq!(glyph_rows('z')[6], 0xFC);
        // space and unknown chars are blank
        assert_eq!(glyph_rows(' '), [0u8; 8]);
        assert_eq!(glyph_rows('\u{1F600}'), [0u8; 8]);
        assert_eq!(glyph_rows('\u{00E9}'), [0u8; 8]); // 'é' outside ASCII
    }

    #[test]
    fn text_width_is_monospace() {
        assert_eq!(text_width("", 1), 0);
        assert_eq!(text_width("abc", 1), 24);
        assert_eq!(text_width("abc", 2), 48);
        assert_eq!(text_width("héllo", 3), 5 * 8 * 3); // 'é' still one cell
    }

    /// True when FONT8X8 can actually draw `ch`: printable ASCII *and* a
    /// non-blank glyph (space excepted). Characters outside the table (an
    /// em dash — U+2014) or mapped to an all-zero glyph ('#', '&', …) render
    /// as a gap — the bug class this test exists to prevent.
    fn glyph_renders(ch: char) -> bool {
        if !(32..=126).contains(&(ch as u32)) {
            return false;
        }
        ch == ' ' || glyph_rows(ch).iter().any(|&r| r != 0)
    }

    /// The manager's finding #3 regression gate: every character of every
    /// level's goal text — the authored `goal_sentence` AND the generated
    /// `GoalSpec::objective()` fallback — plus every zone display label must
    /// be a character FONT8X8 can draw. An em dash (or any unmapped/blank
    /// glyph) in goal text shows on screen as a gap; this test fails the
    /// build so it can never regress.
    #[test]
    fn goal_texts_use_only_font_covered_chars() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("levels");
        let mut paths: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("cannot read {}: {}", dir.display(), e))
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
            .collect();
        paths.sort();
        assert!(
            !paths.is_empty(),
            "no level files found in {}",
            dir.display()
        );

        for path in &paths {
            let level = powder::game::levels::load_level(path)
                .unwrap_or_else(|e| panic!("{}: {}", path.display(), e));
            let mut texts: Vec<(String, String)> = vec![
                (
                    "objective (sentence or generated)".into(),
                    level.objective(),
                ),
                ("GoalSpec::objective".into(), level.goal.objective()),
            ];
            for z in &level.zones {
                texts.push((format!("zone label '{}'", z.id), z.display_label()));
            }
            for (what, text) in &texts {
                for ch in text.chars() {
                    assert!(
                        glyph_renders(ch),
                        "{}: {} contains {:?} (U+{:04X}), which FONT8X8 cannot \n\
                         render — replace it with a supported character (an \n                         em dash shows as a gap)",
                        path.display(),
                        what,
                        ch,
                        ch as u32
                    );
                }
            }
        }
    }

    /// The campaign opening-pause hint (PAUSE_HINT) must use only characters
    /// FONT8X8 can draw — the same gate as the goal texts: an unmapped or
    /// blank glyph (an em dash, say) would show as a gap inside the hint
    /// itself, exactly the bug class `goal_texts_use_only_font_covered_chars`
    /// exists to prevent.
    #[test]
    fn pause_hint_uses_only_font_covered_chars() {
        for ch in PAUSE_HINT.chars() {
            assert!(
                glyph_renders(ch),
                "PAUSE_HINT contains {:?} (U+{:04X}), which FONT8X8 cannot \n\
                 render — replace it with a supported character (an \n                         em dash shows as a gap)",
                ch,
                ch as u32
            );
        }
    }

    /// Drift gate (game side): the shell's campaign frame layout must be the
    /// shared layout contract powder-capture mirrors — the capture side's
    /// gate is powder-capture's `capture_matches_game_world_layout`. The
    /// frame loop's viewport and blit destination go through
    /// [`crate::frame_viewport`] / [`crate::frame_world_dest`], pinned to the
    /// contract here: if the reservation moves without the contract (or the
    /// contract moves without the shell), this fails.
    #[test]
    fn campaign_frame_layout_matches_shared_contract() {
        use powder::game::layout;
        // The frame loop's campaign layout IS the contract …
        let (vw, vh) = crate::frame_viewport(true, layout::CAMPAIGN_PPC);
        assert_eq!((vw, vh), layout::campaign_view_cells());
        assert_eq!(
            crate::frame_world_dest(true),
            Some(layout::campaign_world_dest_px())
        );
        // … and the contract still pins the numbers the campaign pictures
        // are drawn against: 2000x1000 window, 4 px/cell, 56 px palette bar
        // -> 500x236 viewport (world rows 0..235), 944 px world band, a
        // 14-cell reserved palette band, and a 12-cell translucent top HUD
        // band. The world band and the palette band tile the window.
        assert_eq!((vw, vh), (500, 236));
        assert_eq!(layout::campaign_world_dest_px(), (0, 0, 2000, 944));
        assert_eq!(layout::palette_band_cells(), 14);
        assert_eq!(layout::top_hud_band_cells(), 12);
        assert_eq!(
            vh * layout::CAMPAIGN_PPC + layout::HUD_BOTTOM_H,
            map::WINDOW_HEIGHT as i32
        );
        // Zone placement mirrors the world texture's row flip through the
        // viewport height: a zone with top edge world y + h = 20 (camera 0)
        // maps to screen row (236 - 20) * 4 = 864 px — the same rows the
        // world texture shows there (world rows 0..19 at px 864..944), and
        // the same formula the capture's draw_zones runs on its world image.
        assert_eq!((vh - 20) * layout::CAMPAIGN_PPC, 864);
    }

    // NOTE: all SDL-touching assertions live in ONE test: the first
    // `sdl3::init()` call declares its thread as SDL's main thread, and
    // parallel test threads would otherwise fail the check.
    #[test]
    fn sdl_surface_pixels() {
        sdl3::init().expect("SDL init for render pixel tests");

        // --- draw_text ---
        let surface = render_to_surface("A", 1);
        // 'A' occupies 8×8 at (8, 8); row 0 blank, row 1 cols 1–4 lit.
        assert_eq!(surface_pixel_rgb(&surface, 8, 8), (0, 0, 0));
        assert_eq!(surface_pixel_rgb(&surface, 9, 9), (255, 255, 255));
        assert_eq!(surface_pixel_rgb(&surface, 12, 9), (255, 255, 255));
        assert_eq!(surface_pixel_rgb(&surface, 13, 9), (0, 0, 0)); // col 5 blank
        drop(surface);

        // scale 2: the same lit cell covers a 2×2 block — row 1 col 1 of 'A'
        // now spans x∈[10,12), y∈[10,12).
        let surface = render_to_surface("A", 2);
        assert_eq!(surface_pixel_rgb(&surface, 10, 10), (255, 255, 255));
        assert_eq!(surface_pixel_rgb(&surface, 11, 11), (255, 255, 255));
        assert_eq!(surface_pixel_rgb(&surface, 9, 10), (0, 0, 0)); // col 0 blank
        assert_eq!(surface_pixel_rgb(&surface, 8, 8), (0, 0, 0)); // row 0 blank
        drop(surface);

        // Two chars advance by 8*scale; the second glyph's pixels appear there.
        let surface = render_to_surface("AA", 1);
        assert_eq!(surface_pixel_rgb(&surface, 8 + 8 + 1, 9), (255, 255, 255));
        drop(surface);

        // --- draw_star ---
        let surface = Surface::new(64, 64, PixelFormat::ARGB8888).unwrap();
        let mut canvas = surface.into_canvas().unwrap();
        canvas.set_draw_color(Color::RGB(0, 0, 0));
        canvas.clear();
        draw_star(&mut canvas, 32, 32, 1, true, Color::RGB(255, 215, 0));
        draw_star(&mut canvas, 32 - 24, 32, 1, false, Color::RGB(255, 215, 0));
        let surface = canvas.into_surface();
        // Centre of the mask (row 8, cols 5–10 lit) is inside a filled star…
        assert_eq!(surface_pixel_rgb(&surface, 32, 32), (255, 215, 0));
        // …but dark in the outline-only star (interior is not drawn).
        assert_eq!(surface_pixel_rgb(&surface, 32 - 24, 32), (0, 0, 0));
        // Top vertex (mask row 2, cols 7–8) is lit in both.
        assert_eq!(surface_pixel_rgb(&surface, 31, 32 - 6), (255, 215, 0));
        assert_eq!(surface_pixel_rgb(&surface, 31 - 24, 32 - 6), (255, 215, 0));

        // --- HUD (B2): zones, top bar, bottom bar over a white backdrop ---
        // Only opaque draws are asserted (chip swatches, glyphs, star shapes,
        // zone outline): the software renderer's blend support varies, so
        // translucent fills are not pixel-asserted here — the coordinator's
        // screenshot pass covers them visually.
        use crate::{ChipInfo, HudState, ZoneRect};
        let surface = Surface::new(2000, 1000, PixelFormat::ARGB8888).unwrap();
        let mut canvas = surface.into_canvas().unwrap();
        canvas.set_draw_color(Color::RGB(255, 255, 255));
        let _ = canvas.fill_rect(FRect::new(0.0, 0.0, 2000.0, 1000.0));

        let chips = vec![
            ChipInfo {
                hotkey: "1",
                name: "Water",
                color: [0, 50, 255],
                quota: Some(60),
            },
            ChipInfo {
                hotkey: "2",
                name: "Sand",
                color: [192, 178, 128],
                quota: Some(0), // exhausted → dimmed swatch
            },
        ];
        let zones = vec![ZoneRect {
            x: 100,
            y: 20,
            w: 40,
            h: 20,
            label: "Cistern",
        }];
        let hud = HudState {
            level_name: "Test Level",
            goal_objective: "Fill 'outlet' with 40 Water",
            goal_text: "23/40 Water in 'outlet'",
            tick: 123,
            par_ticks: Some(300),
            chips: &chips,
            selected: 0,
            zones: &zones,
            camera: (0, 0),
            // The campaign viewport height (the zone flip runs through the
            // viewport height, not the full grid — see draw_zones): the zone
            // assertions below are pinned to the campaign mapping the world
            // texture uses, so a flip that drifts back to GRID_HEIGHT fails.
            view_h: 236,
            // Paused with the campaign hint supplied: draw_hud_top then shows
            // both the PAUSED indicator and the hint line (asserted below).
            paused: true,
            brush_radius: 8,
            hint: PAUSE_HINT,
        };
        draw_zones(&mut canvas, &hud);
        draw_hud_top(&mut canvas, &hud);
        draw_hud_bottom(&mut canvas, &hud);
        let surface = canvas.into_surface();

        // Top bar: 'T' of "Test Level" at (12, 6) scale 2 — row 1 of 'T' is
        // "######.." (cols 0–5) → pixels around (14, 8) are white glyphs.
        assert_eq!(surface_pixel_rgb(&surface, 14, 8), (255, 255, 255));

        // Bottom bar: chip 0 swatch (x 38..62, y 960..984) is opaque Water
        // blue; chip 1 (quota 0) swatch is the dimmed Sand. Chip 1 starts at
        // x = 16 + 22 + 32 + 32 + 16 + CHIP_GAP = 132 (hotkey 132..148,
        // gap, swatch 154..178).
        assert_eq!(surface_pixel_rgb(&surface, 50, 970), (0, 50, 255));
        let dim = [
            (192u16 * 35 / 100) as u8,
            (178u16 * 35 / 100) as u8,
            (128u16 * 35 / 100) as u8,
        ];
        assert_eq!(
            surface_pixel_rgb(&surface, 160, 970),
            (dim[0], dim[1], dim[2])
        );
        // The selection highlight around chip 0 must not reach chip 1's
        // hotkey: the highlight's right edge (x = 16 - 8 + chip_w + 8 =
        // 118) stays CHIP_GAP clear of chip 1's hotkey (x = 132).
        assert_eq!(surface_pixel_rgb(&surface, 120, 970), (55, 55, 55));

        // Zone outline: world rect (100, 20, 40, 20) at camera (0, 0) maps
        // through the campaign viewport height (236): top edge world y + h =
        // 40 -> screen row (236 - 40) * 4 = 784, so the rect is
        // (400, 784, 160, 80) — the same rows the world texture shows there.
        // The cyan outline must appear on one of the pixels along its left
        // edge (border rasterisation tolerance) at y = 824, mid-rect.
        let cyan = (80, 200, 255);
        let on_outline = [400u32, 399, 401]
            .iter()
            .any(|&x| surface_pixel_rgb(&surface, x, 824) == cyan);
        assert!(on_outline, "zone outline not found at left edge");
        // Drift guard: the outline must NOT sit at the pre-reservation
        // (GRID_HEIGHT = 250) mapping — rect top (250 - 40) * 4 = 840, which
        // would put the left edge at y = 880, 56 px (the palette band) below
        // where the world texture shows the zone.
        let off_grid_flip = [400u32, 399, 401]
            .iter()
            .any(|&x| surface_pixel_rgb(&surface, x, 880) == cyan);
        assert!(
            !off_grid_flip,
            "zone outline drifted to the GRID_HEIGHT mapping — draw_zones must \n\
             flip through the viewport height (the capture's draw_zones mirrors \n\
             this; see capture_matches_game_world_layout)"
        );
        // Zone label: "Cistern" drawn inside the zone's top-left corner —
        // glyph pixels appear in cyan near the rect's top edge (label origin
        // (400 + 16, 784 + 16), scale 2; 'C' body spans x ≈ 418–425,
        // y ≈ 802–814).
        let label_px = cyan;
        let has_label = (414..442u32)
            .any(|x| (796..820u32).any(|y| surface_pixel_rgb(&surface, x, y) == label_px));
        assert!(has_label, "zone label not found inside the zone rect");

        // Pause state (opaque glyphs, assertable on the white backdrop): the
        // PAUSED indicator centred under the top bar — "PAUSED" is 6 chars *
        // 16 px = 96 wide, so x starts at (2000 - 96) / 2 = 952, y =
        // HUD_TOP_H + 8 = 56, scale 2. Its 'P' row 1 (0xF0 = cols 0-3) lights
        // pixel (954, 58).
        assert_eq!(surface_pixel_rgb(&surface, 954, 58), (255, 255, 120));
        // The campaign placement hint (PAUSE_HINT: 24 chars * 16 px = 384
        // wide, x from (2000 - 384) / 2 = 808; y = 56 + 24 = 80, scale 2,
        // amber): its 'P' row 1 (0xF0 = cols 0-3) lights (810, 82).
        assert_eq!(surface_pixel_rgb(&surface, 810, 82), (255, 220, 120));

        // --- win/lose overlay (B2): panel stars ---
        use crate::OverlayState;
        let surface = Surface::new(2000, 1000, PixelFormat::ARGB8888).unwrap();
        let mut canvas = surface.into_canvas().unwrap();
        canvas.set_draw_color(Color::RGB(255, 255, 255));
        let _ = canvas.fill_rect(FRect::new(0.0, 0.0, 2000.0, 1000.0));
        let ov = OverlayState {
            won: true,
            level_name: "Test Level",
            ticks: 234,
            par_ticks: Some(300),
            stars: 2,
            best_ticks: Some(190),
            reason: "",
        };
        draw_overlay(&mut canvas, &ov);
        let surface = canvas.into_surface();
        // Panel is (550, 260, 900, 480); stars centred at y = 260 + 200 = 460,
        // x = 550 + 450 + (i - 1) * 140 → 860, 1000, 1140. With stars = 2 the
        // first two are filled gold; the third shows the (dark) panel through.
        let gold = (255, 215, 0);
        assert_eq!(surface_pixel_rgb(&surface, 860, 460), gold);
        assert_eq!(surface_pixel_rgb(&surface, 1000, 460), gold);
        let (r, g, b) = surface_pixel_rgb(&surface, 1140, 460);
        assert!(
            r < 100 && g < 100 && b < 100,
            "empty star should show dark panel"
        );
    }
}
