//! powder-capture — headless screenshot capture for powder.
//!
//! Renders a powder world (campaign level, sandbox, or a painted/steadied
//! state) to a BMP image file **without opening any window**. This binary
//! never touches SDL: it drives only the `powder` lib crate's public
//! simulation API ([`powder::world`], [`powder::sim`], [`powder::terrain`],
//! [`powder::game::levels`]) and rasterises the result itself, so there is
//! strictly nothing that could pop a window on the desktop.
//!
//! # Why a separate binary
//!
//! The game shell (`src/main.rs`) owns the SDL window and the HUD draw code
//! lives in its private `render` module. Rather than entangle either, this
//! tool re-implements the thin bits it needs against the lib's stable
//! contract: the world→pixels walk mirrors `render::world_to_pixels`, the
//! 8×8 bitmap font is a verbatim snapshot of `render::FONT8X8` (kept
//! self-contained so edits to the game's render module can never break the
//! capture tool), and the HUD overlay is a compact verification rendering of
//! the same information the game HUD shows (title, objective, live goal
//! progress, tick/par, palette chips with quotas). It is deliberately not
//! pixel-identical to the in-game HUD — it exists so agents can verify level
//! boards, terrain, zones, effects and HUD *content* headlessly.
//!
//! # Hermetic world state
//!
//! Chunks are built in memory only (levels via [`apply_level`], sandbox via
//! [`terrain::generate_chunk`]); the tool never calls
//! [`powder::world::World::update_active_chunks`], so it neither reads nor
//! writes the game's persisted `world/chunks/` directory. Captures are
//! reproducible: same level/seed + same ticks ⇒ identical image.
//!
//! # Campaign framing: the game's world rows, at the game's positions
//!
//! Campaign captures use the game's campaign viewport — the world rows above
//! the reserved palette-bar band ([`powder::game::layout`], the same contract
//! `src/main.rs` / `src/render.rs` draw with): the same world rows visible,
//! at the same positions, with the capture's palette bar drawn inside the
//! same reserved band below the world image — never over a world row (the
//! game shows those rows; a capture must not hide them). The drift test
//! `capture_matches_game_world_layout` fails if the capture and the game
//! diverge; `campaign_levels_fit_visible_viewport` fails if a campaign level
//! needs rows the viewport reservation or the top HUD band would hide.
//!
//! # Usage
//!
//! ```text
//! powder-capture --level <n>      [--ticks N] [--out shot.bmp] [--scale S]
//! powder-capture --level <n> --paused-start --out shot.bmp [--scale S]
//! powder-capture --level-file <path> [--ticks N] --out shot.bmp
//! powder-capture --level <n>|--level-file <path> --win-run --out PREFIX.bmp
//! powder-capture --sandbox [--seed S] [--ticks N] --out shot.bmp
//! powder-capture --list-levels
//! ```
//!
//! Options: `--ticks N` step the sim N ticks before capturing (default 0);
//! `--out PATH` output BMP path (required); `--camera X,Y` viewport
//! bottom-left in world cells (default 0,0); `--view W,H` viewport in cells
//! (default: the game's campaign viewport — 500×236 — for levels, 500×250
//! for sandbox); `--scale N` nearest-neighbour upscale of the final image,
//! 1..=8 (default 1); `--no-hud` suppress the HUD overlay; `--levels-dir
//! DIR` campaign level directory (default `levels`); `--seed N` sandbox
//! seed (default 12345); `--paint X,Y,W,H,ELEMENT` (repeatable) spawn a
//! rectangle of an element before stepping. Output is always 24-bit BMP
//! regardless of file extension.
//!
//! `--win-run` is the enforced progression-capture path: it runs the level's
//! scripted winning run (`powder::game::runs` — the same script
//! `levelgen playtest` uses) to the win and writes the start (tick 0),
//! middle (player material on the board) and end (winning tick) pictures as
//! `PREFIX.bmp`, `PREFIX_mid.bmp`, `PREFIX_end.bmp` plus their no-HUD
//! variants under `<PREFIX dir>/nohud/`. It FAILS (exit 1, nothing written)
//! unless the run ends on `GoalOutcome::Won` — a progression shot that does
//! not end on a win is a bug, not a deliverable.
//!
//! `--paused-start` renders the level's opening pause — the paused-start UX
//! the game shell gives every campaign level: the pristine tick-0 board with
//! the PAUSED indicator and the campaign placement hint
//! (`powder::game::campaign::PAUSE_HINT` — the same constant the shell
//! draws, so the picture cannot drift from the game) centred under the top
//! bar. Requires `--level`/`--level-file`; combine with neither `--win-run`,
//! `--ticks`, `--paint` nor `--sandbox`.
//!
//! Exit codes: 0 success, 1 runtime error, 2 usage error.

use std::path::{Path, PathBuf};

use powder::chunk::{Chunk, CHUNK_SIZE};
use powder::game::campaign::PAUSE_HINT;
use powder::game::goals::{GoalEvaluator, GoalOutcome};
use powder::game::layout;
use powder::game::levels::{apply_level, load_level, Level};
use powder::game::runs;
use powder::map::{self, ParticalType};
use powder::{sim, terrain, world::World};

/// Campaign palette hotkeys, in selection order (matches the game's 1–9/0/-/=
/// binding scheme; the capture HUD only needs the first N).
const HOTKEYS: [&str; 12] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "="];

/// Sandbox palette, mirroring the game shell's `SANDBOX_PALETTE`.
const SANDBOX_PALETTE: [ParticalType; 12] = [
    ParticalType::Sand,
    ParticalType::Rock,
    ParticalType::Water,
    ParticalType::Wood,
    ParticalType::Fire,
    ParticalType::Smoke,
    ParticalType::Oil,
    ParticalType::Gunpowder,
    ParticalType::Lava,
    ParticalType::Acid,
    ParticalType::Plant,
    ParticalType::Air,
];

/// Goal-zone tints, verbatim from the game shell's `render::ZONE_TINTS`.
const ZONE_TINTS: [[u8; 3]; 4] = [
    [80, 200, 255],  // cyan
    [255, 200, 80],  // amber
    [160, 255, 120], // green
    [255, 120, 200], // pink
];

/// Representative swatch colour for an element — snapshot of the game shell's
/// `swatch_for` (calmer than the per-particle jittered sim colours). Water
/// uses the terrain's calm blue so the chip matches the world's water.
fn swatch_for(t: &ParticalType) -> [u8; 3] {
    match t {
        ParticalType::Air => [225, 225, 225],
        ParticalType::Sand => [192, 178, 128],
        ParticalType::Rock => [135, 135, 135],
        ParticalType::Water => terrain::WATER_SWATCH,
        ParticalType::Wood => [54, 38, 27],
        ParticalType::Fire => [226, 88, 34],
        ParticalType::Smoke => [115, 130, 118],
        // Phase 2 combustion family — mirrors the game shell's swatch_for.
        ParticalType::Oil => [92, 70, 38],
        ParticalType::Gunpowder => [62, 60, 66],
        ParticalType::Lava => [196, 66, 22],
        // Phase 2 corrosive/living family — mirrors the game shell's swatch_for.
        ParticalType::Acid => [120, 200, 40],
        ParticalType::Plant => [40, 115, 55],
    }
}

// ---------------------------------------------------------------------------
// 8×8 bitmap font — verbatim snapshot of the game shell's `render::FONT8X8`
// (same hand-designed ASCII art, same glyph order: printable ASCII 32..=126,
// 8 row bytes top row first, bit 7 = leftmost pixel). Kept as a private copy
// so this tool compiles independently of the game's render module.
// ---------------------------------------------------------------------------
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

/// Glyph row bytes for `ch` (see the [`FONT8X8`] table above). Chars outside
/// printable ASCII render blank.
fn glyph_rows(ch: char) -> [u8; 8] {
    let c = ch as u32;
    if (32..=126).contains(&c) {
        FONT8X8[(c - 32) as usize]
    } else {
        [0; 8]
    }
}

/// Width in pixels of `text` at the given glyph scale (monospace: every char
/// occupies an 8-px cell, including its right bearing).
fn text_width(text: &str, scale: i32) -> i32 {
    text.chars().count() as i32 * 8 * scale.max(1)
}

// ---------------------------------------------------------------------------
// Software raster target
// ---------------------------------------------------------------------------

/// An RGB image buffer, row-major, top row first.
struct Image {
    w: i32,
    h: i32,
    /// `w * h` pixels, each `[r, g, b]`.
    px: Vec<[u8; 3]>,
}

impl Image {
    fn new(w: i32, h: i32) -> Image {
        Image {
            w,
            h,
            px: vec![[0, 0, 0]; (w as usize) * (h as usize)],
        }
    }

    fn get(&self, x: i32, y: i32) -> Option<[u8; 3]> {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return None;
        }
        Some(self.px[(y * self.w + x) as usize])
    }

    fn set(&mut self, x: i32, y: i32, c: [u8; 3]) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        self.px[(y * self.w + x) as usize] = c;
    }

    /// Alpha-blend `c` (alpha `a`/255) over the pixel at (`x`, `y`), clipped.
    fn blend(&mut self, x: i32, y: i32, c: [u8; 3], a: u8) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let i = (y * self.w + x) as usize;
        let inv = (255 - a) as u16;
        for ch in 0..3 {
            self.px[i][ch] =
                (self.px[i][ch] as u16 * inv / 255 + c[ch] as u16 * a as u16 / 255) as u8;
        }
    }

    /// Blend-filled rect, clipped to the image.
    fn blend_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: [u8; 3], a: u8) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.blend(xx, yy, c, a);
            }
        }
    }

    /// Opaque rect outline, clipped.
    fn outline_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: [u8; 3]) {
        if w <= 0 || h <= 0 {
            return;
        }
        for xx in x..x + w {
            self.set(xx, y, c);
            self.set(xx, y + h - 1, c);
        }
        for yy in y..y + h {
            self.set(x, yy, c);
            self.set(x + w - 1, yy, c);
        }
    }

    /// Draw `text` with the embedded font at (`x`, `y`), top-left, glyphs
    /// `scale`-fold. Pixels outside the image are clipped.
    fn draw_text(&mut self, text: &str, x: i32, y: i32, color: [u8; 3], scale: i32) {
        let scale = scale.max(1);
        let mut px = x;
        for ch in text.chars() {
            let rows = glyph_rows(ch);
            for (row_idx, bits) in rows.iter().enumerate() {
                for col in 0..8u32 {
                    if bits & (0x80u8 >> col) != 0 {
                        self.set(px + col as i32 * scale, y + row_idx as i32 * scale, color);
                    }
                }
            }
            px += 8 * scale;
        }
    }
}

/// Nearest-neighbour upscale by an integer factor (clipped at the borders).
fn upscale(img: &Image, factor: i32) -> Image {
    if factor <= 1 {
        return Image {
            w: img.w,
            h: img.h,
            px: img.px.clone(),
        };
    }
    let mut out = Image::new(img.w * factor, img.h * factor);
    for y in 0..img.h {
        for x in 0..img.w {
            if let Some(c) = img.get(x, y) {
                for dy in 0..factor {
                    for dx in 0..factor {
                        out.set(x * factor + dx, y * factor + dy, c);
                    }
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// World → pixels (mirrors the game shell's render::world_to_pixels)
// ---------------------------------------------------------------------------

/// Rasterise the `view_w`×`view_h` cells of the world whose bottom-left
/// corner is (`cam_x`, `cam_y`) into an image (screen row 0 = top = the
/// highest world y; world y increases upward, so rows flip). Cells with no
/// loaded chunk rasterise black.
fn world_to_image(world: &World, cam_x: i32, cam_y: i32, view_w: i32, view_h: i32) -> Image {
    let mut img = Image::new(view_w, view_h);
    for screen_y in 0..view_h {
        let wy = cam_y + (view_h - 1 - screen_y);
        for screen_x in 0..view_w {
            let wx = cam_x + screen_x;
            if let Some(p) = world.get_at(wx, wy) {
                img.set(screen_x, screen_y, p.color);
            }
        }
    }
    img
}

/// Tinted translucent rects + opaque outlines over goal zones (y-up world
/// rects), mirroring the game shell's `render::draw_zones`. Drawn on the
/// cell-resolution image before any HUD overlay.
fn draw_zones(img: &mut Image, cam_x: i32, cam_y: i32, zones: &[powder::game::goals::Zone]) {
    for (i, z) in zones.iter().enumerate() {
        let tint = ZONE_TINTS[i % ZONE_TINTS.len()];
        // Zone world rect [z.x, z.x + z.w) × [z.y, z.y + z.h); the top edge
        // sits at world y + h, which is the *smallest* screen y of the rect.
        let left = z.x - cam_x;
        let top = cam_y + img.h - (z.y + z.h);
        // Clip to the image.
        let cx0 = left.max(0);
        let cy0 = top.max(0);
        let cx1 = (left + z.w).min(img.w);
        let cy1 = (top + z.h).min(img.h);
        if cx1 <= cx0 || cy1 <= cy0 {
            continue;
        }
        // ~22 % translucent fill (game plan §4.6).
        img.blend_rect(cx0, cy0, cx1 - cx0, cy1 - cy0, tint, 56);
        // Opaque outline so the objective area reads at a glance.
        img.outline_rect(cx0, cy0, cx1 - cx0, cy1 - cy0, tint);
    }
}

/// Draw the goal zones' display labels over the final (post-upscale) image —
/// board content, so it runs for every level capture including `--no-hud`
/// ones. Mirrors the game shell's `render::draw_zones` label pass: the label
/// sits inside the zone's top-left corner, 4 cells in, in the zone's tint
/// colour (opaque, over the translucent fill). Glyph scale `fs = scale/2`
/// keeps the game's proportions: at scale 2 an 8 px glyph is 4 world cells —
/// the same ratio as the game's 16 px glyph at 4 px/cell. The label text is
/// the zone's `display_label()` (authored label, else the id title-cased),
/// so a label is visible wherever a zone exists.
fn draw_zone_labels(img: &mut Image, lvl: &Level, cam: (i32, i32), scale: i32) {
    let fs = (scale / 2).max(1);
    let view_h = img.h / scale; // viewport height in cells
    for (i, z) in lvl.zones.iter().enumerate() {
        let tint = ZONE_TINTS[i % ZONE_TINTS.len()];
        let label = z.display_label();
        // The zone's top edge is world y + h (y-up rects); map to the image.
        let left = (z.x - cam.0) * scale;
        let top = (cam.1 + view_h - (z.y + z.h)) * scale;
        img.draw_text(&label, left + 4 * scale, top + 4 * scale, tint, fs);
    }
}

// ---------------------------------------------------------------------------
// HUD overlay (compact verification rendering — see module docs)
// ---------------------------------------------------------------------------

/// One palette chip in the bottom bar.
struct Chip {
    hotkey: &'static str,
    color: [u8; 3],
    /// Quota label ("60") in campaign, element name in sandbox.
    label: String,
}

/// Everything the HUD overlay shows.
struct HudInfo {
    title: String,
    /// Static objective statement; empty = no objective line (sandbox).
    objective: String,
    /// Live goal progress / settled outcome; empty = no second line.
    progress: String,
    tick: u64,
    par_ticks: Option<u32>,
    chips: Vec<Chip>,
    selected: usize,
    /// The level sits in its opening pause (the `--paused-start` capture):
    /// draw the PAUSED indicator under the top bar, as the game does while a
    /// campaign level is paused before its first tick.
    paused: bool,
    /// The placement hint shown under PAUSED (the game's campaign opening-
    /// pause hint, `PAUSE_HINT`); empty = no hint line.
    hint: String,
}

/// Draw the HUD overlay onto the final (post-upscale) image. Layout is
/// proportional to the image: glyph scale `fs` = max(1, scale/2) so a 4×
/// capture matches the game's 16 px HUD text; bars are translucent black.
///
/// `world_h` is the world image's pixel height — everything below it is the
/// reserved palette-bar band. The bottom bar occupies exactly that band
/// (`[world_h, img.h)`), never a world row: campaign captures reserve the
/// game's palette-bar band there ([`layout::palette_band_cells`] cell rows),
/// sandbox captures reserve none (`world_h == img.h`) and the bar overlays
/// the world's bottom rows, exactly like the game's sandbox.
fn draw_hud(img: &mut Image, hud: &HudInfo, fs: i32, world_h: i32) {
    let iw = img.w;
    let ih = img.h;
    let pad = 2 * fs;

    // --- top bar: title (left), objective (centre), tick/par (right),
    //     progress line (centre, second row) ---
    let top_h = 22 * fs;
    img.blend_rect(0, 0, iw, top_h, [0, 0, 0], 200);

    let title_w = text_width(&hud.title, fs);
    img.draw_text(&hud.title, pad, 2 * fs, [255, 255, 255], fs);

    let mut right = format!("TICK {}", hud.tick);
    if let Some(par) = hud.par_ticks {
        right.push_str(&format!(" / PAR {}", par));
    }
    let right_w = text_width(&right, fs);
    img.draw_text(&right, iw - pad - right_w, 2 * fs, [200, 200, 200], fs);

    // Objective line: centre it in the gap *between* the title and the tick
    // block (not the whole image) so a long plain sentence still fits without
    // colliding with either. Only skipped when it genuinely cannot fit.
    if !hud.objective.is_empty() {
        let ow = text_width(&hud.objective, fs);
        let left = pad + title_w + 2 * fs;
        let right = iw - pad - right_w - 2 * fs;
        if right > left && right - left >= ow {
            let ox = left + (right - left - ow) / 2;
            img.draw_text(&hud.objective, ox, 2 * fs, [255, 220, 120], fs);
        }
    }

    if !hud.progress.is_empty() {
        let gw = text_width(&hud.progress, fs);
        img.draw_text(&hud.progress, (iw - gw) / 2, 12 * fs, [190, 190, 190], fs);
    }

    // Opening-pause overlay (the --paused-start capture): the PAUSED
    // indicator and the campaign placement hint, centred under the top bar
    // where the game shell draws them while a campaign level sits paused
    // before its first tick (render::draw_hud_top). Colours mirror the game
    // verbatim: PAUSED in pale yellow, the hint in the objective amber. The
    // hint text is the library's PAUSE_HINT — the same constant the game
    // draws, so the picture cannot drift from the game.
    if hud.paused {
        const P: &str = "PAUSED";
        let pw = text_width(P, fs);
        let py = top_h + 4 * fs;
        img.draw_text(P, (iw - pw) / 2, py, [255, 255, 120], fs);
        if !hud.hint.is_empty() {
            let hw = text_width(&hud.hint, fs);
            img.draw_text(&hud.hint, (iw - hw) / 2, py + 12 * fs, [255, 220, 120], fs);
        }
    }

    // --- bottom bar: palette chips in the reserved band ---
    // The bar occupies the reserved band [world_h, ih) below the world image,
    // never a world row — the capture mirror of the game's reserved band
    // under the campaign viewport (the game's palette bar covers no world
    // row either; see `layout::HUD_BOTTOM_H`).
    let bar_y = world_h;
    let band_h = ih - bar_y;
    img.blend_rect(0, bar_y, iw, band_h, [0, 0, 0], 200);

    // Chip row: centred inside the band when it fits; on a band thinner than
    // the chip layout (scale-1 previews) it anchors to the band top and
    // clips at the image edge rather than spilling over world rows.
    let chip_row_h = 16 * fs; // glyph rows + the selection outline's span
    let top_pad = ((band_h - chip_row_h) / 2).max(0);
    let chip_y = bar_y + top_pad + 2 * fs;
    let swatch = 12 * fs;
    // One chip lays out as [hotkey][gap][swatch][gap][label]. The gap between
    // chips (`chip_gap`) is deliberately much wider than the gap binding a
    // hotkey to its own swatch, so each number reads as belonging to the
    // swatch+name that follows it instead of standing midway between the word
    // before it and its own colour. The gap is capped at `CHIP_GAP_MAX` but
    // shrinks to whatever the image width allows, so a narrow (scale 1)
    // capture never runs the last chip off the edge.
    let hotkey_swatch_gap = 4 * fs;
    let swatch_label_gap = 6 * fs;
    const CHIP_GAP_MAX: i32 = 18;
    // Everything a chip occupies except the gap that separates it from the next
    // one: hotkey glyph, the two inner gaps, and the swatch.
    let within_chip = 8 * fs + hotkey_swatch_gap + swatch + swatch_label_gap;
    let sum_labels: i32 = hud.chips.iter().map(|c| text_width(&c.label, fs)).sum();
    let n = hud.chips.len() as i32;
    let chip_gap = if n > 1 {
        // Solve `pad + n*within_chip + sum_labels + (n-1)*chip_gap <= iw - pad`
        // for the largest chip_gap that still leaves the last label on-image.
        let avail = iw - 2 * pad - n * within_chip - sum_labels;
        (avail / (n - 1)).clamp(2 * fs, CHIP_GAP_MAX * fs)
    } else {
        CHIP_GAP_MAX * fs
    };
    let mut x = pad;
    for (i, chip) in hud.chips.iter().enumerate() {
        let chip_x = x;
        // Hotkey glyph.
        img.draw_text(chip.hotkey, chip_x, chip_y, [255, 255, 255], fs);
        x += 8 * fs + hotkey_swatch_gap;
        // Swatch with a dark border.
        img.blend_rect(x, chip_y, swatch, swatch, chip.color, 255);
        img.outline_rect(x, chip_y, swatch, swatch, [20, 20, 20]);
        x += swatch + swatch_label_gap;
        // Label.
        img.draw_text(&chip.label, x, chip_y, [255, 255, 255], fs);
        x += text_width(&chip.label, fs);
        if i == hud.selected {
            // Highlight the whole chip (hotkey through label) with a little
            // padding, stopping well short of the next chip's number.
            img.outline_rect(
                chip_x - 2 * fs,
                chip_y - 2 * fs,
                (x - chip_x) + 4 * fs,
                swatch + 4 * fs,
                [255, 255, 255],
            );
        }
        x += chip_gap;
    }
}

// ---------------------------------------------------------------------------
// BMP output (24-bit, bottom-up rows, 4-byte row padding — zero dependencies)
// ---------------------------------------------------------------------------

/// Write `img` as a 24-bit Windows BMP. Returns the file size in bytes.
fn write_bmp(path: &Path, img: &Image) -> std::io::Result<u64> {
    let w = img.w as usize;
    let h = img.h as usize;
    let row_bytes = w * 3;
    let pad = (4 - row_bytes % 4) % 4;
    let data_size = (row_bytes + pad) * h;
    let file_size = 14 + 40 + data_size;

    let mut out: Vec<u8> = Vec::with_capacity(file_size);
    // BITMAPFILEHEADER (14 bytes).
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved1
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved2
    out.extend_from_slice(&54u32.to_le_bytes()); // pixel data offset
                                                 // BITMAPINFOHEADER (40 bytes), BI_RGB, 24 bpp.
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes()); // positive = bottom-up
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&24u16.to_le_bytes()); // bits per pixel
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(data_size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // x pixels per metre
    out.extend_from_slice(&0u32.to_le_bytes()); // y pixels per metre
    out.extend_from_slice(&0u32.to_le_bytes()); // colours used
    out.extend_from_slice(&0u32.to_le_bytes()); // important colours
                                                // Pixel data: bottom row first, BGR order, rows padded to 4 bytes.
    for y in (0..h).rev() {
        for x in 0..w {
            let p = img.px[y * w + x];
            out.push(p[2]);
            out.push(p[1]);
            out.push(p[0]);
        }
        out.extend(std::iter::repeat(0u8).take(pad));
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).ok();
        }
    }
    std::fs::write(path, &out)?;
    Ok(file_size as u64)
}

// ---------------------------------------------------------------------------
// Campaign level loading (order mirrors the game shell's load_campaign)
// ---------------------------------------------------------------------------

/// Load every valid `levels/*.json`, ordered by chapter then filename (the
/// zero-padded numeric prefix is the designed play order — same rule as the
/// game shell, commit a208b7d). Invalid levels are reported and skipped.
fn load_campaign(levels_dir: &Path) -> Vec<(String, Level)> {
    let mut loaded: Vec<(u32, String, String, Level)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(levels_dir) {
        let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match load_level(&path) {
                Ok(level) => {
                    let order = path
                        .file_name()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_string();
                    loaded.push((level.chapter, order, path.display().to_string(), level));
                }
                Err(e) => eprintln!("powder-capture: skipping level {:?}: {}", path, e),
            }
        }
    }
    loaded.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    loaded
        .into_iter()
        .map(|(_, _, path, level)| (path, level))
        .collect()
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

struct Args {
    level: Option<usize>,
    level_file: Option<PathBuf>,
    sandbox: bool,
    list_levels: bool,
    levels_dir: PathBuf,
    seed: u64,
    ticks: u64,
    out: Option<PathBuf>,
    camera: (i32, i32),
    view: Option<(i32, i32)>,
    scale: i32,
    hud: bool,
    win_run: bool,
    paused_start: bool,
    paints: Vec<PaintRect>,
}

struct PaintRect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    element: ParticalType,
}

fn parse_pair(s: &str) -> Option<(i32, i32)> {
    let mut it = s.split(',');
    let x = it.next()?.trim().parse().ok()?;
    let y = it.next()?.trim().parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some((x, y))
}

fn parse_element(s: &str) -> Option<ParticalType> {
    match s.trim().to_ascii_lowercase().as_str() {
        "air" => Some(ParticalType::Air),
        "sand" => Some(ParticalType::Sand),
        "rock" => Some(ParticalType::Rock),
        "water" => Some(ParticalType::Water),
        "wood" => Some(ParticalType::Wood),
        "fire" => Some(ParticalType::Fire),
        "smoke" => Some(ParticalType::Smoke),
        "oil" => Some(ParticalType::Oil),
        "gunpowder" => Some(ParticalType::Gunpowder),
        "lava" => Some(ParticalType::Lava),
        "acid" => Some(ParticalType::Acid),
        "plant" => Some(ParticalType::Plant),
        _ => None,
    }
}

fn usage() -> String {
    String::from("powder-capture — headless world/HUD capture (no window, no SDL)\n")
        + "\
usage:
  powder-capture --level <n> [--ticks N] --out <path.bmp> [options]
  powder-capture --level <n> --paused-start --out <path.bmp> [options]
  powder-capture --level-file <path> [--ticks N] --out <path.bmp> [options]
  powder-capture --sandbox [--seed N] [--ticks N] --out <path.bmp> [options]
  powder-capture --list-levels [--levels-dir DIR]

options:
  --ticks N          sim ticks to step before capturing (default 0)
  --out PATH         output BMP path (24-bit BMP regardless of extension)
  --camera X,Y       viewport bottom-left in world cells (default 0,0)
  --view W,H         viewport size in cells (default: the game's campaign
                     viewport 500x236 for levels, 500x250 for sandbox)
  --scale N          nearest-neighbour upscale 1..=8 (default 1)
  --no-hud           omit the HUD overlay
  --paused-start     capture the level's opening pause: the pristine tick-0
                     board with the PAUSED indicator and the campaign
                     placement hint (Place now. Space starts.) centred under
                     the top bar — the paused-start UX the game shows.
                     Requires --level/--level-file; combine with neither
                     --win-run, --ticks, --paint nor --sandbox.
  --win-run          the enforced progression capture: run the level's scripted
                     winning run (powder::game::runs — the same script
                     `levelgen playtest` uses) to the win and write the start
                     (tick 0), middle (player material on the board) and end
                     (winning tick) pictures as PREFIX.bmp, PREFIX_mid.bmp,
                     PREFIX_end.bmp + no-HUD variants under <dir>/nohud/.
                     FAILS (exit 1, nothing written) unless the run ends on
                     GoalOutcome::Won. Requires --level/--level-file; combine
                     with neither --ticks nor --paint nor --sandbox.
  --levels-dir DIR   campaign level directory (default levels)
  --seed N           sandbox world seed (default 12345)
  --paint X,Y,W,H,E  spawn a rectangle of ELEMENT before stepping (repeatable)
                     ELEMENT: air|sand|rock|water|wood|fire|smoke|oil|gunpowder|lava|acid|plant

exit codes: 0 ok, 1 runtime error, 2 usage error"
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        level: None,
        level_file: None,
        sandbox: false,
        list_levels: false,
        levels_dir: PathBuf::from("levels"),
        seed: 12345,
        ticks: 0,
        out: None,
        camera: (0, 0),
        view: None,
        scale: 1,
        hud: true,
        win_run: false,
        paused_start: false,
        paints: Vec::new(),
    };
    let mut argv = std::env::args().skip(1);
    while let Some(a) = argv.next() {
        let mut value = |name: &str| -> Result<String, String> {
            argv.next()
                .ok_or_else(|| format!("{} requires a value", name))
        };
        match a.as_str() {
            "--level" => {
                args.level = Some(
                    value("--level")?
                        .parse()
                        .map_err(|_| "--level needs a number")?,
                )
            }
            "--level-file" => args.level_file = Some(PathBuf::from(value("--level-file")?)),
            "--sandbox" => args.sandbox = true,
            "--list-levels" => args.list_levels = true,
            "--levels-dir" => args.levels_dir = PathBuf::from(value("--levels-dir")?),
            "--seed" => {
                args.seed = value("--seed")?
                    .parse()
                    .map_err(|_| "--seed needs a number")?
            }
            "--ticks" => {
                args.ticks = value("--ticks")?
                    .parse()
                    .map_err(|_| "--ticks needs a number")?
            }
            "--out" => args.out = Some(PathBuf::from(value("--out")?)),
            "--camera" => {
                let v = value("--camera")?;
                args.camera =
                    parse_pair(&v).ok_or_else(|| format!("--camera wants X,Y, got '{}'", v))?
            }
            "--view" => {
                let v = value("--view")?;
                args.view =
                    Some(parse_pair(&v).ok_or_else(|| format!("--view wants W,H, got '{}'", v))?)
            }
            "--scale" => {
                args.scale = value("--scale")?
                    .parse()
                    .map_err(|_| "--scale needs a number")?
            }
            "--no-hud" => args.hud = false,
            "--win-run" => args.win_run = true,
            "--paused-start" => args.paused_start = true,
            "--paint" => {
                let v = value("--paint")?;
                let mut it = v.split(',');
                let mut num = || -> Result<i32, String> {
                    it.next()
                        .and_then(|s| s.trim().parse().ok())
                        .ok_or_else(|| format!("--paint wants X,Y,W,H,ELEMENT, got '{}'", v))
                };
                let (x, y, w, h) = (num()?, num()?, num()?, num()?);
                let element = it
                    .next()
                    .and_then(parse_element)
                    .ok_or_else(|| format!("--paint: unknown ELEMENT in '{}'", v))?;
                if it.next().is_some() {
                    return Err(format!("--paint: too many fields in '{}'", v));
                }
                args.paints.push(PaintRect {
                    x,
                    y,
                    w,
                    h,
                    element,
                });
            }
            "-h" | "--help" => {
                println!("{}", usage());
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument '{}'\n\n{}", other, usage())),
        }
    }
    Ok(args)
}

// ---------------------------------------------------------------------------
// Capture
// ---------------------------------------------------------------------------

/// The default campaign framing: the game's campaign world viewport — the
/// same world rows the game shows, at the same positions (camera parked at
/// the level origin, as the game does) — with the reserved palette-bar band
/// (`layout::palette_band_cells` cell rows) below the world image. The
/// capture's palette bar draws inside that band only, covering no world row,
/// exactly like the game's reserved band under the campaign viewport.
/// `--view` / `--camera` override the viewport for custom framing.
fn campaign_framing() -> ((i32, i32), (i32, i32)) {
    ((0, 0), layout::campaign_view_cells())
}

/// Compose the final capture image: the world image on top, the reserved
/// palette-bar band below it (`band_cells` cell rows × `scale` px — the
/// game's [`layout::HUD_BOTTOM_H`] band at [`layout::CAMPAIGN_PPC`] px/cell).
/// No world cell is rasterised into the band, so the HUD's palette bar (drawn
/// inside the band) covers no world row — the capture mirror of the game's
/// reserved-space mechanism. `band_cells == 0` leaves the image unchanged
/// (sandbox: the game's sandbox palette bar overlays the world).
fn reserve_palette_band(img: &Image, band_cells: i32, scale: i32) -> Image {
    let band_h = band_cells * scale;
    let mut out = Image::new(img.w, img.h + band_h);
    for y in 0..img.h {
        for x in 0..img.w {
            if let Some(c) = img.get(x, y) {
                out.set(x, y, c);
            }
        }
    }
    out
}

/// The shared tail of every capture path (plain `--level`, `--win-run` and
/// `--paused-start`): reserve the palette-bar band under the upscaled world
/// image (zone labels already drawn on it — board content) and draw the HUD
/// overlay, its bottom bar confined to the reserved band. `level` is `None`
/// for sandbox (no band — the game's sandbox palette bar overlays the world);
/// `world` feeds the HUD's live goal evaluation; `sandbox_seed` only labels
/// sandbox HUD text; `paused_start` marks the level's opening pause (the HUD
/// then draws the PAUSED indicator + placement hint under the top bar).
/// The drift test `capture_matches_game_world_layout` runs this same tail,
/// so a change here that hides world rows under the bar fails the suite.
fn finish_capture(
    world_img: Image,
    level: &Option<Level>,
    world: &World,
    sandbox_seed: u64,
    scale: i32,
    hud: bool,
    paused_start: bool,
) -> Image {
    let world_h = world_img.h;
    let band_cells = if level.is_some() {
        layout::palette_band_cells()
    } else {
        0
    };
    let mut img = reserve_palette_band(&world_img, band_cells, scale);
    if hud {
        let fs = (scale / 2).max(1);
        let info = build_hud(level, world, sandbox_seed, paused_start);
        draw_hud(&mut img, &info, fs, world_h);
    }
    img
}

/// Rasterise `world` over the level's viewport and write the BMP at `path`.
/// Zone labels are board content and always drawn; the HUD overlay is drawn
/// only when `hud` is set. The palette bar draws inside the reserved band
/// under the world image (see [`finish_capture`]), covering no world row.
fn write_capture(
    world: &World,
    lvl: &Level,
    path: &Path,
    cam: (i32, i32),
    view: (i32, i32),
    scale: i32,
    hud: bool,
) {
    let img = world_to_image(world, cam.0, cam.1, view.0, view.1);
    let mut img = upscale(&img, scale);
    draw_zone_labels(&mut img, lvl, cam, scale);
    let img = finish_capture(img, &Some(lvl.clone()), world, 0, scale, hud, false);
    let size = write_bmp(path, &img).unwrap_or_else(|e| {
        eprintln!("powder-capture: writing {}: {}", path.display(), e);
        std::process::exit(1);
    });
    println!(
        "powder-capture: wrote {} ({}x{} px, {} bytes)",
        path.display(),
        img.w,
        img.h,
        size
    );
}

/// The enforced winning-run capture path: run the level's scripted winning
/// run (`powder::game::runs::win_run` — the same script `levelgen playtest`
/// drives) to the win, then capture three moments of that real run:
///
/// * **start** — the pristine tick-0 board;
/// * **mid** — the script's middle moment with the player's material on the
///   board (reproduced deterministically by re-running to that tick);
/// * **end** — the winning tick; the HUD progress line reads `GOAL: WON`.
///
/// Files: `--out` is a prefix — `PREFIX.bmp` / `PREFIX_mid.bmp` /
/// `PREFIX_end.bmp`, plus no-HUD variants under `<PREFIX dir>/nohud/`.
///
/// ENFORCEMENT: if the run does not settle `GoalOutcome::Won` (or the middle
/// moment is unusable), nothing is written and the process exits 1 — a
/// progression shot that does not end on a win is a bug, not a deliverable.
fn cmd_win_run(lvl: &Level, out: &Path, scale: i32) {
    // The game's campaign framing (see `campaign_framing`): the same world
    // rows the game shows, plus the reserved palette-bar band below them
    // (reserved by `finish_capture`).
    let (cam, view) = campaign_framing();

    // --- pass 1: run the winning script; the world ends at the win ----------
    let mut world = World::with_seed(0);
    apply_level(&mut world, lvl).unwrap_or_else(|e| {
        eprintln!("powder-capture: level '{}': {}", lvl.name, e);
        std::process::exit(1);
    });
    let report = match runs::win_run(lvl, &mut world, None) {
        Some(r) => r,
        None => {
            eprintln!(
                "powder-capture: WIN-RUN FAILED — level '{}' has no winning-run \n\
                 script in powder::game::runs yet; the enforced capture discipline \n\
                 has not landed for this level (later pieces)",
                lvl.name
            );
            std::process::exit(1);
        }
    };
    if report.won_at.is_none() {
        eprintln!(
            "powder-capture: WIN-RUN FAILED — level '{}' did not reach \n\
             GoalOutcome::Won within its tick budget; refusing to write \n\
             progression captures — a progression shot that does not end on a \n\
             win is a bug, not a deliverable. Run: [{}]",
            lvl.name, report.notes
        );
        std::process::exit(1);
    }
    // Double-check with a fresh evaluator against the settled world.
    let mut check = GoalEvaluator::new(&lvl.goal, &lvl.zones);
    let settled_tick = world.tick.min(u32::MAX as u64) as u32;
    if !matches!(check.evaluate(&world, settled_tick), GoalOutcome::Won) {
        eprintln!(
            "powder-capture: WIN-RUN FAILED — the run reported a win at tick {:?} \n\
             but a fresh GoalEvaluator on the settled world does not agree; \n\
             refusing to write captures",
            report.won_at
        );
        std::process::exit(1);
    }
    let mid_tick = match report.mid_tick {
        Some(m) if m < report.won_at.unwrap() => m,
        _ => {
            eprintln!(
                "powder-capture: WIN-RUN FAILED — level '{}' has no usable middle \n\
                 moment (mid_tick {:?} vs win {:?}); the script's capture policy \n\
                 is broken",
                lvl.name, report.mid_tick, report.won_at
            );
            std::process::exit(1);
        }
    };

    // --- output paths --------------------------------------------------------
    let stem = out.with_extension("");
    let parent = stem.parent().unwrap_or_else(|| Path::new("."));
    let base = stem
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let hud_path = |suffix: &str| -> PathBuf {
        PathBuf::from(format!("{}{}.bmp", stem.to_string_lossy(), suffix))
    };
    let nohud_path =
        |suffix: &str| -> PathBuf { parent.join("nohud").join(format!("{}{}.bmp", base, suffix)) };

    // --- end pictures: the settled (winning) world ---------------------------
    write_capture(&world, lvl, &hud_path("_end"), cam, view, scale, true);
    write_capture(&world, lvl, &nohud_path("_end"), cam, view, scale, false);

    // --- mid pictures: deterministic re-run to the middle moment -------------
    let mut mid_world = World::with_seed(0);
    apply_level(&mut mid_world, lvl).unwrap_or_else(|e| {
        eprintln!("powder-capture: level '{}': {}", lvl.name, e);
        std::process::exit(1);
    });
    let _ = runs::win_run(lvl, &mut mid_world, Some(mid_tick));
    write_capture(&mid_world, lvl, &hud_path("_mid"), cam, view, scale, true);
    write_capture(
        &mid_world,
        lvl,
        &nohud_path("_mid"),
        cam,
        view,
        scale,
        false,
    );

    // --- start pictures: the pristine tick-0 board ---------------------------
    let mut start_world = World::with_seed(0);
    apply_level(&mut start_world, lvl).unwrap_or_else(|e| {
        eprintln!("powder-capture: level '{}': {}", lvl.name, e);
        std::process::exit(1);
    });
    write_capture(&start_world, lvl, &hud_path(""), cam, view, scale, true);
    write_capture(&start_world, lvl, &nohud_path(""), cam, view, scale, false);
    // (the start picture is the bare `PREFIX.bmp` / `nohud/PREFIX.bmp` that
    //  verify_levels.py checks for terrain and zone labels)

    println!(
        "powder-capture: win-run '{}' — Won at tick {:?}, middle moment tick {}; \n\
         wrote 6 progression captures (start/mid/end × HUD/no-HUD) under {}",
        lvl.name,
        report.won_at,
        mid_tick,
        stem.to_string_lossy()
    );
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(2);
        }
    };

    if args.list_levels {
        let campaign = load_campaign(&args.levels_dir);
        if campaign.is_empty() {
            eprintln!("powder-capture: no levels found in {:?}", args.levels_dir);
            std::process::exit(1);
        }
        println!("campaign levels (capture order):");
        for (i, (path, level)) in campaign.iter().enumerate() {
            println!(
                "  [{}] ch{} '{}'  {}x{} cells  seed {}  ({})",
                i, level.chapter, level.name, level.size.0, level.size.1, level.seed, path
            );
        }
        return;
    }

    // Exactly one capture source.
    let mode = match (args.level, args.level_file.as_ref(), args.sandbox) {
        (Some(_), None, false) => "level",
        (None, Some(_), false) => "level-file",
        (None, None, true) => "sandbox",
        _ => {
            eprintln!("powder-capture: pass exactly one of --level, --level-file, --sandbox\n");
            std::process::exit(2);
        }
    };

    if args.out.is_none() {
        eprintln!("powder-capture: --out PATH is required\n");
        std::process::exit(2);
    }
    if !(1..=8).contains(&args.scale) {
        eprintln!("powder-capture: --scale must be 1..=8");
        std::process::exit(2);
    }
    let out = args.out.clone().unwrap();

    // --- paused-start captures: the level's opening pause -------------------
    // Validated up front: the mode captures the pristine tick-0 board with
    // the PAUSED indicator + placement hint, so it is a campaign capture
    // (--level/--level-file, already enforced by the source check above) and
    // takes no ticks, paints, sandbox or win-run.
    if args.paused_start {
        if args.win_run {
            eprintln!(
                "powder-capture: --paused-start and --win-run are different \n\
                 pictures — pass one or the other"
            );
            std::process::exit(2);
        }
        if args.sandbox {
            eprintln!(
                "powder-capture: --paused-start is a campaign capture — use it \n\
                 without --sandbox"
            );
            std::process::exit(2);
        }
        if args.ticks != 0 || !args.paints.is_empty() {
            eprintln!(
                "powder-capture: --paused-start captures the pristine tick-0 \n\
                 board — use it without --ticks and --paint"
            );
            std::process::exit(2);
        }
    }

    // --- winning-run captures: the enforced progression path ----------------
    if args.win_run {
        if args.sandbox || args.ticks != 0 || !args.paints.is_empty() {
            eprintln!(
                "powder-capture: --win-run drives its own ticks and paints — use it \n\
                 without --sandbox, --ticks and --paint"
            );
            std::process::exit(2);
        }
        let lvl: Level = if let Some(path) = &args.level_file {
            load_level(path).unwrap_or_else(|e| {
                eprintln!("powder-capture: {}: {}", path.display(), e);
                std::process::exit(1);
            })
        } else {
            let campaign = load_campaign(&args.levels_dir);
            let idx = args.level.unwrap_or(0);
            if idx >= campaign.len() {
                eprintln!(
                    "powder-capture: --level {} out of range ({} levels in {:?})",
                    idx,
                    campaign.len(),
                    args.levels_dir
                );
                std::process::exit(2);
            }
            campaign[idx].1.clone()
        };
        cmd_win_run(&lvl, &out, args.scale);
        return;
    }

    // --- build the world ---
    let mut world = World::with_seed(0);
    let level: Option<Level>;
    let (view_w, view_h);

    match mode {
        "level" | "level-file" => {
            let lvl = if let Some(path) = &args.level_file {
                load_level(path).unwrap_or_else(|e| {
                    eprintln!("powder-capture: {}: {}", path.display(), e);
                    std::process::exit(1);
                })
            } else {
                let campaign = load_campaign(&args.levels_dir);
                let idx = args.level.unwrap();
                if idx >= campaign.len() {
                    eprintln!(
                        "powder-capture: --level {} out of range ({} levels in {:?})",
                        idx,
                        campaign.len(),
                        args.levels_dir
                    );
                    std::process::exit(2);
                }
                campaign[idx].1.clone()
            };
            // apply_level resets + reseeds the world deterministically from
            // the level and pre-creates exactly the chunks covering it.
            apply_level(&mut world, &lvl).unwrap_or_else(|e| {
                eprintln!("powder-capture: level '{}': {}", lvl.name, e);
                std::process::exit(1);
            });
            println!(
                "powder-capture: level [{}] '{}' (chapter {})",
                args.level.unwrap_or(0),
                lvl.name,
                lvl.chapter
            );
            level = Some(lvl);
            // Default framing: the game's campaign viewport — the same world
            // rows the game shows, at the same positions (see
            // `campaign_framing`); `--view` overrides for custom framing.
            let (_def_cam, def_view) = campaign_framing();
            view_w = match args.view {
                Some(v) => v.0,
                None => def_view.0,
            };
            view_h = match args.view {
                Some(v) => v.1,
                None => def_view.1,
            };
        }
        _ => {
            // Sandbox: generate terrain chunks in memory covering the viewport
            // plus one chunk of margin (same footprint as the game's
            // update_active_chunks at margin_chunks = 1), never touching the
            // persisted world/chunks/ directory.
            world.set_terrain_enabled(true);
            world.reseed(args.seed);
            let cs = CHUNK_SIZE as i32;
            let x0 = args.camera.0 - cs;
            let y0 = args.camera.1 - cs;
            let (vw, vh) = args
                .view
                .unwrap_or((map::GRID_WIDTH as i32, map::GRID_HEIGHT as i32));
            let w = vw + 2 * cs;
            let h = vh + 2 * cs;
            let min_cx = x0.div_euclid(cs);
            let max_cx = (x0 + w - 1).div_euclid(cs);
            let min_cy = y0.div_euclid(cs);
            let max_cy = (y0 + h - 1).div_euclid(cs);
            let seed = args.seed;
            for cy in min_cy..=max_cy {
                for cx in min_cx..=max_cx {
                    let mut chunk = Chunk::new_empty();
                    terrain::generate_chunk(&mut chunk, cx, cy, seed);
                    world.chunks.insert((cx, cy), chunk);
                }
            }
            println!("powder-capture: sandbox (seed {})", seed);
            level = None;
            view_w = vw;
            view_h = vh;
        }
    }

    if view_w <= 0 || view_h <= 0 {
        eprintln!(
            "powder-capture: view must be positive, got {}x{}",
            view_w, view_h
        );
        std::process::exit(2);
    }
    if (view_w as i64) * (view_h as i64) * (args.scale as i64) > 40_000_000 {
        eprintln!(
            "powder-capture: view x scale too large ({}x{} @ {}x)",
            view_w, view_h, args.scale
        );
        std::process::exit(2);
    }

    world.camera.x = args.camera.0 as f32;
    world.camera.y = args.camera.1 as f32;

    // --- scripted paints (deterministic world-level spawn stream) ---
    for r in &args.paints {
        if r.w <= 0 || r.h <= 0 {
            eprintln!(
                "powder-capture: --paint needs positive W,H, got {}x{}",
                r.w, r.h
            );
            std::process::exit(2);
        }
        for yy in r.y..r.y + r.h {
            for xx in r.x..r.x + r.w {
                world.spawn_at(xx, yy, r.element.clone());
            }
        }
    }

    // --- step the sim ---
    for _ in 0..args.ticks {
        sim::update(&mut world);
    }
    println!(
        "powder-capture: {} ticks, view {}x{} cells at camera ({},{}), scale {}",
        world.tick, view_w, view_h, args.camera.0, args.camera.1, args.scale
    );

    // --- rasterise ---
    let mut img = world_to_image(&world, args.camera.0, args.camera.1, view_w, view_h);
    if let Some(lvl) = &level {
        draw_zones(&mut img, args.camera.0, args.camera.1, &lvl.zones);
    }
    let mut img = upscale(&img, args.scale);

    // --- zone labels (board content — drawn even with --no-hud) ---
    if let Some(lvl) = &level {
        draw_zone_labels(&mut img, lvl, args.camera, args.scale);
    }

    // --- reserved palette band + HUD overlay ---
    // Campaign captures reserve the palette bar's game band under the world
    // image (the game draws its bar there, over no world row); sandbox
    // captures reserve none — the game's sandbox bar overlays the world.
    let img = finish_capture(
        img,
        &level,
        &world,
        args.seed,
        args.scale,
        args.hud,
        args.paused_start,
    );

    // --- save + verify ---
    let size = write_bmp(&out, &img).unwrap_or_else(|e| {
        eprintln!("powder-capture: writing {}: {}", out.display(), e);
        std::process::exit(1);
    });
    let non_black = img.px.iter().filter(|p| **p != [0, 0, 0]).count();
    println!(
        "powder-capture: wrote {} ({}x{} px, {} bytes, {}/{} non-black pixels)",
        out.display(),
        img.w,
        img.h,
        size,
        non_black,
        img.px.len()
    );
    if non_black == 0 {
        eprintln!("powder-capture: WARNING — image is entirely black (empty world?)");
    }
}

/// Assemble the HUD information for the current capture: campaign title/
/// objective/live goal progress, or sandbox seed info. `paused_start` marks
/// the level's opening pause: the HUD draws the PAUSED indicator and the
/// campaign placement hint (the library's `PAUSE_HINT` — the same constant
/// the game shell draws) under the top bar.
fn build_hud(
    level: &Option<Level>,
    world: &World,
    sandbox_seed: u64,
    paused_start: bool,
) -> HudInfo {
    match level {
        Some(lvl) => {
            let mut evaluator = GoalEvaluator::new(&lvl.goal, &lvl.zones);
            let progress = match evaluator.evaluate(world, world.tick.min(u32::MAX as u64) as u32) {
                GoalOutcome::InProgress { progress } => progress,
                GoalOutcome::Won => "GOAL: WON".to_string(),
                GoalOutcome::Lost { reason } => format!("GOAL: LOST ({})", reason),
            };
            HudInfo {
                title: lvl.name.clone(),
                // Prefer the authored plain sentence over the raw goal string
                // (which can leak internal zone ids); falls back to the goal's
                // own objective() when no sentence is authored.
                objective: lvl.objective(),
                progress,
                tick: world.tick,
                par_ticks: if lvl.par_ticks > 0 {
                    Some(lvl.par_ticks)
                } else {
                    None
                },
                chips: lvl
                    .palette
                    .iter()
                    .enumerate()
                    .map(|(i, entry)| Chip {
                        hotkey: HOTKEYS[i.min(HOTKEYS.len() - 1)],
                        color: swatch_for(&entry.element),
                        label: entry.quota.to_string(),
                    })
                    .collect(),
                selected: 0,
                paused: paused_start,
                hint: if paused_start {
                    PAUSE_HINT.to_string()
                } else {
                    String::new()
                },
            }
        }
        None => HudInfo {
            title: "SANDBOX".to_string(),
            objective: format!("SEED {}", sandbox_seed),
            progress: String::new(),
            tick: world.tick,
            par_ticks: None,
            chips: SANDBOX_PALETTE
                .iter()
                .enumerate()
                .map(|(i, t)| Chip {
                    hotkey: HOTKEYS[i.min(HOTKEYS.len() - 1)],
                    color: swatch_for(t),
                    label: t.name().to_string(),
                })
                .collect(),
            selected: 0,
            // --paused-start is rejected for sandbox before the HUD is built;
            // a sandbox capture never shows the campaign pause overlay.
            paused: false,
            hint: String::new(),
        },
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use powder::game::goals::{StarThresholds, Zone};
    use powder::game::levels::Terrain;

    /// The font snapshot must match the game's glyph table (spot checks
    /// mirror the assertions in the game shell's render tests).
    #[test]
    fn glyph_rows_snapshot() {
        assert_eq!(glyph_rows('A')[1], 0x78);
        assert_eq!(glyph_rows('0')[1], 0x78);
        assert_eq!(glyph_rows('0')[2], 0x84);
        assert_eq!(glyph_rows('z')[6], 0xFC);
        assert_eq!(glyph_rows(' '), [0u8; 8]);
        assert_eq!(glyph_rows('\u{1F600}'), [0u8; 8]);
        assert_eq!(glyph_rows('\u{00E9}'), [0u8; 8]);
    }

    #[test]
    fn text_width_is_monospace() {
        assert_eq!(text_width("", 1), 0);
        assert_eq!(text_width("abc", 1), 24);
        assert_eq!(text_width("abc", 2), 48);
    }

    /// BMP round-trip: header fields, bottom-up row order, BGR channel order,
    /// and 4-byte row padding.
    #[test]
    fn bmp_roundtrip() {
        // 3x2 image: row 0 (top) red/red/green, row 1 blue/white/black.
        let mut img = Image::new(3, 2);
        img.set(0, 0, [255, 0, 0]);
        img.set(1, 0, [255, 0, 0]);
        img.set(2, 0, [0, 255, 0]);
        img.set(0, 1, [0, 0, 255]);
        img.set(1, 1, [255, 255, 255]);
        let path = std::env::temp_dir().join(format!(
            "powder_capture_bmp_test_{}.bmp",
            std::process::id()
        ));
        let size = write_bmp(&path, &img).expect("write bmp");

        let bytes = std::fs::read(&path).expect("read bmp");
        assert_eq!(bytes.len(), size as usize);
        // File header.
        assert_eq!(&bytes[0..2], b"BM");
        assert_eq!(
            u32::from_le_bytes(bytes[2..6].try_into().unwrap()) as usize,
            bytes.len()
        );
        assert_eq!(u32::from_le_bytes(bytes[10..14].try_into().unwrap()), 54);
        // Info header: 3x2, 24 bpp, BI_RGB.
        assert_eq!(u32::from_le_bytes(bytes[14..18].try_into().unwrap()), 40);
        assert_eq!(i32::from_le_bytes(bytes[18..22].try_into().unwrap()), 3);
        assert_eq!(i32::from_le_bytes(bytes[22..26].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(bytes[26..28].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(bytes[28..30].try_into().unwrap()), 24);
        assert_eq!(u32::from_le_bytes(bytes[30..34].try_into().unwrap()), 0); // BI_RGB
                                                                              // Row stride: 3*3 = 9 bytes + 3 pad = 12; bottom row first.
        let row1 = &bytes[54..66]; // image row 1 (bottom): blue, white, black
        assert_eq!(&row1[0..3], &[255, 0, 0]); // blue in BGR
        assert_eq!(&row1[3..6], &[255, 255, 255]);
        assert_eq!(&row1[6..9], &[0, 0, 0]);
        assert_eq!(&row1[9..12], &[0, 0, 0]); // padding
        let row0 = &bytes[66..78]; // image row 0 (top): red, red, green
        assert_eq!(&row0[0..3], &[0, 0, 255]); // red in BGR
        assert_eq!(&row0[3..6], &[0, 0, 255]);
        assert_eq!(&row0[6..9], &[0, 255, 0]); // green in BGR
        std::fs::remove_file(&path).ok();
    }

    /// A tiny in-code level, applied and rasterised: checks the y-flip
    /// (screen row 0 = highest world y) and that spawns are visible.
    #[test]
    fn world_to_image_orientation() {
        let lvl = Level {
            name: "Test".into(),
            chapter: 1,
            size: (4, 4),
            seed: 7,
            terrain: Terrain::Rle(vec![(ParticalType::Rock, 16)]),
            zones: vec![Zone {
                id: "z".into(),
                x: 1,
                y: 1,
                w: 2,
                h: 2,
                label: None,
            }],
            goal: powder::game::goals::GoalSpec::EraseAll {
                element: ParticalType::Water,
            },
            goal_sentence: None,
            palette: vec![],
            par_ticks: 0,
            stars: StarThresholds {
                one: 1,
                two: 2,
                three: 3,
            },
            survival_stars: None,
        };
        let mut world = World::with_seed(0);
        apply_level(&mut world, &lvl).expect("apply test level");
        // Water at world (1, 1): on a 4-tall viewport it must land on screen
        // row h-1-1 = 2, column 1.
        world.spawn_at(1, 1, ParticalType::Water);

        let img = world_to_image(&world, 0, 0, 4, 4);
        let rock = world.get_at(0, 0).unwrap().color;
        assert_eq!(img.get(0, 3).unwrap(), rock); // world (0,0) = bottom row
        let water = world.get_at(1, 1).unwrap().color;
        assert_eq!(img.get(1, 2).unwrap(), water); // world (1,1) = screen (1,2)
                                                   // world (1,2) is rock — compare against that cell's own colour
                                                   // (rock cells carry per-cell colour jitter, so (0,0)'s differs).
        assert_eq!(img.get(1, 1).unwrap(), world.get_at(1, 2).unwrap().color);

        // Zone tint: the zone rect [1,3)x[1,3) must tint screen cells
        // (1..3, 1..3) away from pure rock colour.
        let mut tinted = world_to_image(&world, 0, 0, 4, 4);
        draw_zones(&mut tinted, 0, 0, &lvl.zones);
        assert_ne!(tinted.get(1, 2).unwrap(), img.get(1, 2).unwrap());
        assert_eq!(tinted.get(0, 0).unwrap(), img.get(0, 0).unwrap()); // outside
    }

    /// Upscale must replicate pixels exactly (nearest neighbour).
    #[test]
    fn upscale_nearest() {
        let mut img = Image::new(2, 2);
        img.set(0, 0, [1, 2, 3]);
        img.set(1, 1, [9, 8, 7]);
        let up = upscale(&img, 3);
        assert_eq!((up.w, up.h), (6, 6));
        assert_eq!(up.get(0, 0).unwrap(), [1, 2, 3]);
        assert_eq!(up.get(2, 2).unwrap(), [1, 2, 3]);
        assert_eq!(up.get(3, 3).unwrap(), [9, 8, 7]);
        assert_eq!(up.get(5, 5).unwrap(), [9, 8, 7]);
        assert_eq!(up.get(3, 0).unwrap(), [0, 0, 0]);
    }

    // -----------------------------------------------------------------------
    // Campaign layout drift gates
    // -----------------------------------------------------------------------

    /// A synthetic full-grid level (Empty terrain) for probe rasterisation:
    /// every chunk covering the 500x250 grid exists, all cells Air.
    fn probe_level() -> Level {
        Level {
            name: "Probe".into(),
            chapter: 1,
            size: (map::GRID_WIDTH, map::GRID_HEIGHT),
            seed: 7,
            terrain: Terrain::Empty,
            zones: vec![],
            goal: powder::game::goals::GoalSpec::EraseAll {
                element: ParticalType::Water,
            },
            goal_sentence: None,
            palette: vec![],
            par_ticks: 0,
            stars: StarThresholds {
                one: 1,
                two: 2,
                three: 3,
            },
            survival_stars: None,
        }
    }

    /// One distinct colour per world row (0..250): row y -> [y, 17, 200].
    fn probe_colour(y: i32) -> [u8; 3] {
        [y as u8, 17, 200]
    }

    /// Paint `colour` into the cell at world (x, y) of an applied world.
    fn paint_cell(world: &mut World, x: i32, y: i32, colour: [u8; 3]) {
        let cs = CHUNK_SIZE as i32;
        let chunk = world
            .chunks
            .get_mut(&(x.div_euclid(cs), y.div_euclid(cs)))
            .expect("probe world covers the cell");
        let lx = x.rem_euclid(cs) as usize;
        let ly = y.rem_euclid(cs) as usize;
        chunk.cells[lx + ly * CHUNK_SIZE].color = colour;
    }

    /// Drift gate: powder-capture's campaign world→screen layout must match
    /// the game shell's — the same world rows visible, at the same positions,
    /// with the palette bar in the same reserved band below the world (never
    /// over it). The game draws campaign with the shared layout contract
    /// (`powder::game::layout`, consumed by `frame_viewport` /
    /// `frame_world_dest` in main.rs and `render::draw_zones`); the capture
    /// mirrors it with `campaign_framing` + `reserve_palette_band`, exercised
    /// here end to end. If either renderer changes its layout without the
    /// other, an assertion below fails — update BOTH renderers and these
    /// numeric pins together.
    #[test]
    fn capture_matches_game_world_layout() {
        // --- 1. The capture's default campaign framing IS the game's --------
        let (cam, view) = campaign_framing();
        assert_eq!(
            cam,
            (0, 0),
            "the game parks the campaign camera at the level origin"
        );
        assert_eq!(view, layout::campaign_view_cells());
        // Pins of the contract from the window geometry: a 2000x1000 window
        // at 4 px/cell with a 56 px palette bar shows world rows 0..235 —
        // world row y at cell row 235 - y from the top — and reserves the
        // bottom 14 cell rows for the palette bar.
        assert_eq!(layout::CAMPAIGN_PPC, 4);
        assert_eq!(layout::HUD_BOTTOM_H, 56);
        assert_eq!(view, (500, 236));
        assert_eq!(layout::palette_band_cells(), 14);
        let game_top_row =
            (map::WINDOW_HEIGHT as i32 - layout::HUD_BOTTOM_H) / layout::CAMPAIGN_PPC - 1;
        assert_eq!(game_top_row, 235);

        // --- 2. Probe rows land exactly where the game puts them -----------
        // A world with one distinct colour per world row (0..249 — including
        // the rows above the game viewport), rasterised through the capture's
        // framing: world row y must appear at the game's screen row
        // (view_h - 1 - y), and the rows the game clips (y >= view_h) must
        // appear nowhere in the capture.
        let lvl = probe_level();
        let mut world = World::with_seed(0);
        apply_level(&mut world, &lvl).expect("apply probe level");
        const PROBE_X: i32 = 7;
        for y in 0..map::GRID_HEIGHT as i32 {
            paint_cell(&mut world, PROBE_X, y, probe_colour(y));
        }
        let img = world_to_image(&world, cam.0, cam.1, view.0, view.1);
        for y in 0..view.1 {
            let screen_row = game_top_row - y;
            assert_eq!(
                img.get(PROBE_X, screen_row),
                Some(probe_colour(y)),
                "world row {} must sit at screen row {} — the game's row",
                y,
                screen_row
            );
        }
        for y in view.1..map::GRID_HEIGHT as i32 {
            for r in 0..img.h {
                assert_ne!(
                    img.get(PROBE_X, r),
                    Some(probe_colour(y)),
                    "clipped world row {} must not appear in the capture",
                    y
                );
            }
        }

        // --- 3. The palette bar lives in the reserved band, over no row ----
        // Compose the capture image the way the tool does — world image +
        // reserved band at the campaign convention scale 2 — and draw the
        // HUD: every world row below the translucent top HUD band must still
        // show its probe colour (the bottom bar covers no world row), and the
        // band rows must hold no world pixel.
        let scale = 2;
        let world_img = world_to_image(&world, cam.0, cam.1, view.0, view.1);
        let img = upscale(&world_img, scale);
        // The production tail: reserved band + HUD overlay — the same path
        // every --level, --win-run and --paused-start capture runs (this test
        // exercises the plain, non-paused tail; paused_start = false).
        let img = finish_capture(img, &Some(lvl), &world, 0, scale, true, false);
        // Campaign capture geometry: 500 x (236 world + 14 band) cells.
        assert_eq!((img.w, img.h), (1000, 500));
        let top_band = layout::top_hud_band_cells();
        for y in 0..view.1 - top_band {
            let sy = (game_top_row - y) * scale;
            assert_eq!(
                img.get(PROBE_X * scale, sy),
                Some(probe_colour(y)),
                "world row {} must stay visible — the palette bar covers world rows",
                y
            );
        }
        let probes: Vec<[u8; 3]> = (0..map::GRID_HEIGHT as i32).map(probe_colour).collect();
        for yy in view.1 * scale..img.h {
            for xx in 0..img.w {
                let px = img.get(xx, yy).expect("in-image");
                assert!(
                    !probes.contains(&px),
                    "band pixel ({}, {}) holds a world row — the bar escaped the reserved band",
                    xx,
                    yy
                );
            }
        }
    }

    /// The viewport reservation must leave every campaign level's needed rows
    /// visible: no level content (non-air terrain) or goal zone may sit in a
    /// row the game never draws (y >= the campaign viewport height — clipped)
    /// or under the game's translucent top HUD band. This is the rendering
    /// side's guarantee — level content is NOT changed to fit; if a level
    /// needs rows up here, the viewport reservation (layout.rs) must give
    /// them back.
    #[test]
    fn campaign_levels_fit_visible_viewport() {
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

        let (_vw, vh) = layout::campaign_view_cells();
        let top_band = layout::top_hud_band_cells();
        let cs = CHUNK_SIZE as i32;
        for path in &paths {
            let lvl = load_level(path).unwrap_or_else(|e| panic!("{}: {}", path.display(), e));
            let mut world = World::with_seed(0);
            apply_level(&mut world, &lvl).unwrap_or_else(|e| panic!("{}: {}", path.display(), e));
            // Highest world row carrying level content.
            let mut max_content_y = i32::MIN;
            for ((_cx, cy), chunk) in &world.chunks {
                for (i, p) in chunk.cells.iter().enumerate() {
                    if p.partical_type != ParticalType::Air {
                        let wy = cy * cs + (i / CHUNK_SIZE) as i32;
                        max_content_y = max_content_y.max(wy);
                    }
                }
            }
            assert!(
                max_content_y < vh,
                "{}: content at world row {} is CLIPPED — the campaign \n\
                 viewport shows rows 0..{}; the level needs rows the reservation \n\
                 hides (fix the viewport reservation in layout.rs, not the level)",
                path.display(),
                max_content_y,
                vh
            );
            assert!(
                max_content_y < vh - top_band,
                "{}: content at world row {} sits under the game's translucent \n\
                 top HUD band (rows {}..{}) — the HUD hides it (fix the viewport \n\
                 reservation in layout.rs, not the level)",
                path.display(),
                max_content_y,
                vh - top_band,
                vh
            );
            for z in &lvl.zones {
                assert!(
                    z.y >= 0 && (z.y + z.h) <= vh - top_band,
                    "{}: zone '{}' (world rows {}..{}) is not fully visible — \n\
                     the campaign viewport shows rows 0..{} and the top HUD band \n\
                     covers rows {}..{}",
                    path.display(),
                    z.id,
                    z.y,
                    z.y + z.h,
                    vh,
                    vh - top_band,
                    vh
                );
            }
        }
    }

    // -----------------------------------------------------------------------
    // Paused-start capture (the game's opening-pause UX)
    // -----------------------------------------------------------------------

    /// The capture side of the game's `pause_hint_uses_only_font_covered_chars`
    /// gate: the campaign placement hint (the library's `PAUSE_HINT` — the
    /// same constant the game shell draws) must use only characters the
    /// capture's FONT8X8 snapshot can draw, so the paused-start picture never
    /// shows a gap where the game shows a glyph.
    #[test]
    fn pause_hint_uses_only_font_covered_chars() {
        for ch in PAUSE_HINT.chars() {
            let rows = glyph_rows(ch);
            assert!(
                ch == ' ' || rows.iter().any(|&r| r != 0),
                "PAUSE_HINT contains {:?} (U+{:04X}), which the capture's \n\
                 FONT8X8 snapshot cannot render — the paused-start picture \n\
                 would show a gap (an em dash shows as a gap)",
                ch,
                ch as u32
            );
        }
    }

    /// The paused-start capture path end to end: `finish_capture` with
    /// `paused_start` draws the PAUSED indicator and the placement hint under
    /// the top bar (the game's paused-start UX) over the pristine tick-0
    /// board, and the overlay touches no board pixel below it. The plain
    /// tick-0 capture (same world, `paused_start = false`) shows neither line.
    ///
    /// Geometry pins (scale 2 ⇒ fs = 1, campaign image 1000x500): the top bar
    /// is 22 px; PAUSED (6 chars * 8 px = 48 wide) sits centred at x = (1000
    /// - 48) / 2 = 476, y = 22 + 4 = 26; the hint (24 chars * 8 px = 192 wide)
    /// sits centred at x = (1000 - 192) / 2 = 404, y = 26 + 12 = 38. Both 'P'
    /// glyphs light their row-1 column-1 pixel ('P' row 1 = 0xF0, cols 0-3 —
    /// the same row the game's HUD test pins): (477, 27) pale yellow and
    /// (405, 39) objective amber, the game's verbatim colours.
    #[test]
    fn paused_start_capture_overlays_hint_and_paused() {
        let lvl = probe_level();
        let mut world = World::with_seed(0);
        apply_level(&mut world, &lvl).expect("apply probe level");
        let (cam, view) = campaign_framing();
        let scale = 2;
        let world_img = world_to_image(&world, cam.0, cam.1, view.0, view.1);

        let plain = finish_capture(
            upscale(&world_img, scale),
            &Some(lvl.clone()),
            &world,
            0,
            scale,
            true,
            false,
        );
        let paused = finish_capture(
            upscale(&world_img, scale),
            &Some(lvl.clone()),
            &world,
            0,
            scale,
            true,
            true,
        );

        // Campaign geometry: 500 x (236 world + 14 band) cells at scale 2.
        assert_eq!((plain.w, plain.h), (1000, 500));
        assert_eq!((paused.w, paused.h), (1000, 500));

        const PAUSED_RGB: [u8; 3] = [255, 255, 120];
        const HINT_RGB: [u8; 3] = [255, 220, 120];

        // The exact glyph pixels: PAUSED's 'P' at (477, 27), the hint's 'P'
        // at (405, 39) — the game's verbatim colours.
        assert_eq!(
            paused.get(477, 27),
            Some(PAUSED_RGB),
            "the PAUSED indicator is not drawn where the game puts it"
        );
        assert_eq!(
            paused.get(405, 39),
            Some(HINT_RGB),
            "the placement hint is not drawn where the game puts it"
        );

        // The plain tick-0 capture shows neither line anywhere in the overlay
        // bands (the probe board is Air — the 245..255 white band — so these
        // colours can only come from the overlay).
        let top_h = 22; // 22 * fs, fs = 1 at scale 2
        let overlay = top_h..top_h + 24; // PAUSED band + hint band
        for (img, what) in [(&plain, "plain"), (&paused, "paused-start")] {
            for y in overlay.clone() {
                for x in 0..img.w {
                    let px = img.get(x, y).expect("in-image");
                    if px == PAUSED_RGB || px == HINT_RGB {
                        assert!(
                            what == "paused-start",
                            "the plain capture shows a pause-overlay pixel at ({}, {})",
                            x,
                            y
                        );
                    }
                }
            }
        }

        // The overlay adds no pixel below the hint band: the board is
        // untouched (the game draws PAUSED + hint over the world's top rows
        // only; everything else is the same picture).
        for y in top_h + 24..plain.h {
            for x in 0..plain.w {
                assert_eq!(
                    plain.get(x, y),
                    paused.get(x, y),
                    "the pause overlay touched a board pixel at ({}, {})",
                    x,
                    y
                );
            }
        }
    }
}
