//! Procedural terrain generation — turns the sandbox's bare void into a
//! living world.
//!
//! The generator is a pure, seeded function of world coordinates: every
//! terrain feature (surface height, sand depth, rock outcrops, caves, the
//! water table, tree placement) is derived from integer-hash value noise
//! seeded by the [`World`] seed, so the same seed always yields the same
//! terrain no matter which chunks are generated in which order. That makes
//! two things possible:
//!
//! * **Per-chunk generation** — [`generate_chunk`] fills one 32×32 chunk from
//!   nothing. With [`World::set_terrain_enabled`] on, every freshly-loaded
//!   chunk goes through it, so panning the infinite canvas reveals generated
//!   world everywhere, not just at spawn.
//! * **A guaranteed starting region** — [`generate_starting_region`] primes
//!   the chunks around the camera when the sandbox starts, so the player
//!   always lands in interesting terrain even when stale pre-terrain chunk
//!   files exist on disk.
//!
//! Features, built only from the existing seven elements:
//!
//! * Rolling hills: multi-octave value noise forms a heightmap; sand (a few
//!   cells to ~17 deep) caps rock below it, with a thin grass/soil crust on
//!   dry land.
//! * Basins dipping below [`WATER_LEVEL`] fill with water — lakes and pools
//!   at least [`MIN_WATER_DEPTH`] deep, graded from a light surface line to
//!   a darker, less saturated blue with depth.
//! * Rock outcrops break the sand near the surface — above ground they must
//!   be supported from below, so no loose bits float in the sky — and the
//!   rock itself carries uneven, softly-bordered strata that lean with the
//!   hills in a few subtly different shades.
//! * Noise-threshold caves carve air pockets underground, ending on an
//!   uneven per-column floor instead of one flat plane.
//! * Air gets two looks: a soft sky gradient above ground and a dark, slightly
//!   warm backdrop inside caves (see [`air_colour_at`]).
//! * Wood trees (trunk + canopy — no leaves/Plant yet) scatter over dry land
//!   at noise-modulated density, with a local-minimum roll guaranteeing trunk
//!   spacing and chunk-boundary-consistent placement.
//!
//! Determinism: every cell colour is a pure function of (seed, wx, wy) plus
//! a small jitter drawn from a ChaCha8 stream seeded by (world seed, chunk
//! coord) — never the thread rng — so regeneration is bit-identical and
//! [`World::hash_deterministic`] stays reproducible.

use rand::rngs::ChaCha8Rng;
use rand::{RngExt, SeedableRng};

use crate::chunk::{cell_index, Chunk, CHUNK_SIZE};
use crate::map::{Partical, ParticalType, Velocity};
use crate::world::World;

// ---------------------------------------------------------------------------
// Deterministic hash noise
// ---------------------------------------------------------------------------

/// splitmix64 finalizer — the same mixer the sim uses to fold seeds, so
/// terrain streams stay independent of sim streams but well distributed.
fn mix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Domain separators: each terrain feature mixes its own constant into the
/// seed so height, sand, outcrops, caves, and trees draw independent noise.
const DOMAIN_HEIGHT: u64 = 0x91D1_3C9A_7E23_4F11;
const DOMAIN_DETAIL: u64 = 0xC2B2_9A71_3D0F_8855;
const DOMAIN_SAND: u64 = 0x5A17_6E42_9B8C_2D03;
const DOMAIN_OUTCROP: u64 = 0xE91F_04C6_77A2_5B81;
const DOMAIN_CAVE: u64 = 0x37B8_D2E5_19F4_6A20;
const DOMAIN_CAVE_FLOOR: u64 = 0x61C4_8B02_D95E_1F73;
const DOMAIN_CAVE_GRAIN: u64 = 0xB2E7_5A90_4C18_6D3F;
const DOMAIN_STRATA: u64 = 0x4F86_2D17_C05A_9B6E;
const DOMAIN_STRATA_THICK: u64 = 0x8A2F_61C4_D95E_1F73;
const DOMAIN_STRATA_ORDER: u64 = 0x3D77_B042_5A17_6E42;
const DOMAIN_TREE: u64 = 0x8D46_1F0B_A3C7_9E52;
const DOMAIN_FOREST: u64 = 0x246A_B813_5C90_DF77;
const DOMAIN_CLOUD: u64 = 0x5C90_DF77_246A_B813;

/// Hash a 2D lattice point to a value in [0, 1).
fn lattice2(x: i64, y: i64, seed: u64) -> f64 {
    let h = mix64(seed ^ mix64(x as u64) ^ mix64((y as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)));
    (h >> 11) as f64 / ((1u64 << 53) as f64)
}

/// 1D lattice value — a tagged 2D lattice so 1D and 2D streams never collide.
#[inline]
fn lattice1(x: i64, seed: u64) -> f64 {
    lattice2(x, 0x5169_5A11_9D3C_77E1, seed)
}

/// Smoothstep interpolation weight (perlin's fade curve).
#[inline]
fn smoothstep(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

/// 1D value noise in [0, 1): smooth interpolation of lattice hashes.
fn value_noise_1d(x: f64, seed: u64) -> f64 {
    let x0 = x.floor();
    let t = smoothstep(x - x0);
    let a = lattice1(x0 as i64, seed);
    let b = lattice1(x0 as i64 + 1, seed);
    a + (b - a) * t
}

/// 2D value noise in [0, 1): bilinear interpolation of lattice hashes.
fn value_noise_2d(x: f64, y: f64, seed: u64) -> f64 {
    let x0 = x.floor();
    let y0 = y.floor();
    let tx = smoothstep(x - x0);
    let ty = smoothstep(y - y0);
    let xi = x0 as i64;
    let yi = y0 as i64;
    let v00 = lattice2(xi, yi, seed);
    let v10 = lattice2(xi + 1, yi, seed);
    let v01 = lattice2(xi, yi + 1, seed);
    let v11 = lattice2(xi + 1, yi + 1, seed);
    let a = v00 + (v10 - v00) * tx;
    let b = v01 + (v11 - v01) * tx;
    a + (b - a) * ty
}

/// Fractal Brownian motion over [`value_noise_1d`]: `octaves` doubling
/// frequencies, halving amplitudes, normalised back to [0, 1).
fn fbm_1d(x: f64, seed: u64, octaves: u32) -> f64 {
    const GAIN: f64 = 0.5;
    let mut sum = 0.0;
    let mut amp = 1.0;
    let mut norm = 0.0;
    let mut freq = 1.0;
    for o in 0..octaves {
        let os = mix64(seed ^ (o as u64).wrapping_mul(0x2545_F491_4F6C_DD1D));
        sum += amp * value_noise_1d(x * freq, os);
        norm += amp;
        amp *= GAIN;
        freq *= 2.0;
    }
    sum / norm
}

/// Fractal Brownian motion over [`value_noise_2d`], normalised to [0, 1).
fn fbm_2d(x: f64, y: f64, seed: u64, octaves: u32) -> f64 {
    const GAIN: f64 = 0.5;
    let mut sum = 0.0;
    let mut amp = 1.0;
    let mut norm = 0.0;
    let mut freq = 1.0;
    for o in 0..octaves {
        let os = mix64(seed ^ (o as u64).wrapping_mul(0x2545_F491_4F6C_DD1D));
        sum += amp * value_noise_2d(x * freq, y * freq, os);
        norm += amp;
        amp *= GAIN;
        freq *= 2.0;
    }
    sum / norm
}

// ---------------------------------------------------------------------------
// Terrain shape constants
// ---------------------------------------------------------------------------

/// World-y of the water table: air columns below this height fill with water,
/// so basins become lakes and pools. Tuned against the height distribution
/// (measured: min ≈ 106, p5 ≈ 120, median ≈ 137): 128 submerges ~22 % of
/// columns — 80 % of seeds show a lake (median ~100 columns wide) inside the
/// default starting window, while ~78 % of the landscape stays dry hill.
pub const WATER_LEVEL: i32 = 128;

/// Minimum lake depth (cells): a column only holds water when its surface
/// dips at least this far below [`WATER_LEVEL`]. Thin one-to-two-cell films
/// lying over flat sand read as generation leftovers, not water.
const MIN_WATER_DEPTH: i32 = 3;

/// Mean surface height and hill amplitude (world-y). The surface stays in
/// roughly [96, 180]; the default 250-cell viewport sees sky, hills, and
/// shallow ground at once. The amplitude is deliberately generous so the land
/// has real height difference instead of a flat plain.
const SURFACE_BASE: f64 = 138.0;
const HILL_AMP: f64 = 44.0;
/// Wavelength of the broad hill component (cells) — long enough for rolling
/// hills rather than jagged peaks.
const HILL_WAVELENGTH: f64 = 210.0;
/// Finer surface undulation on top of the hills.
const DETAIL_AMP: f64 = 6.0;
const DETAIL_WAVELENGTH: f64 = 43.0;

/// Sand layer under the surface: `SAND_BASE + SAND_AMP * noise` cells deep,
/// grading into rock below.
const SAND_BASE: f64 = 9.0;
const SAND_AMP: f64 = 8.0;
const SAND_WAVELENGTH: f64 = 61.0;

/// Rock outcrops: noise patches that replace sand — and poke a few cells
/// above the surface — within this band around it.
const OUTCROP_BELOW: i32 = 16;
const OUTCROP_ABOVE: i32 = 7;
const OUTCROP_WAVELENGTH: f64 = 23.0;
/// ~24 % of the near-surface band (measured) — rocky patches, not rock everywhere.
const OUTCROP_THRESHOLD: f64 = 0.66;
/// How much the outcrop threshold climbs across the crown of the above-surface
/// band. The lower half of the band keeps the base threshold, so a patch holds
/// its height; across the top half the threshold climbs, so rocky caps dome
/// and taper into the sky instead of ending on a flat cut at OUTCROP_ABOVE
/// (the old block-with-a-flat-top look).
const OUTCROP_TAPER: f64 = 0.30;

/// Caves: noise-threshold air pockets carved into the underground, kept
/// `CAVE_CEILING` below the surface and never below `CAVE_FLOOR`.
///
/// The ceiling must exceed the deepest sand layer (`SAND_BASE + SAND_AMP`
/// = 17): sand is active and falls into any air beneath it, so a cave carved
/// inside the sand layer would collapse the whole surface column above it on
/// the first sim tick. Carving only in the rock strata below keeps caves
/// stable (rock is inert) and makes them a discovery for digging.
///
/// The floor is not one flat plane: [`cave_floor_at`] raises it by a per-column
/// noise amount (`CAVE_FLOOR`..`CAVE_FLOOR + CAVE_FLOOR_RISE`), so cave
/// bottoms end at uneven depths instead of ending on a cut plane.
const CAVE_CEILING: i32 = 20;
const CAVE_FLOOR: i32 = 24;
const CAVE_WAVELENGTH: f64 = 33.0;
/// ~21 % of the cave band (measured) — connected systems, not swiss cheese.
const CAVE_THRESHOLD: f64 = 0.66;
/// Wavelength and rise of the uneven cave floor (per-column noise). The
/// wavelength is short enough that the floor varies across a cave's width,
/// so neighbouring columns do not end on the same height.
const CAVE_FLOOR_WAVELENGTH: f64 = 19.0;
const CAVE_FLOOR_RISE: i32 = 16;
/// Height (cells) of the fade-out zone above the floor: over this band the
/// cave's noise threshold climbs towards 1, so a cave tapers out into a ragged
/// shallow bottom instead of ending on the flat floor cut.
const CAVE_FLOOR_FADE: i32 = 16;
/// How much the threshold rises across the fade zone (reaches the floor).
const CAVE_FADE_STRENGTH: f64 = 0.24;

/// Trees: trunk height, canopy radius, and the column-roll rules. A tree
/// stands where its column roll is below the local forest density *and* is a
/// local minimum within ±`TREE_WINDOW` columns — which forces trunk spacing
/// of at least 3 cells without any global state, keeping placement identical
/// no matter which chunk generates a given column.
const TREE_WINDOW: i32 = 2;
const TREE_TRUNK_MIN: i32 = 5;
const TREE_TRUNK_MAX: i32 = 9;
const TREE_CANOPY_MIN: i32 = 3;
const TREE_CANOPY_MAX: i32 = 4;
/// Forest density = base + amp * noise: patchy groves from ~3 % to ~17 % of
/// columns, modulated on a ~97-cell wavelength. (The local-minimum rule keeps
/// roughly a fifth of those columns, so a 500-cell view shows a dozen or so
/// trees — visible without becoming a forest everywhere.)
const TREE_DENSITY_BASE: f64 = 0.03;
const TREE_DENSITY_AMP: f64 = 0.14;
const TREE_DENSITY_WAVELENGTH: f64 = 97.0;
/// Trees need dry land: surface at least this far above the water table.
const TREE_DRY_MARGIN: i32 = 2;
/// ...and gentle ground: |h(x+1) − h(x−1)| at most this many cells.
const TREE_SLOPE_MAX: i32 = 3;
/// Canopy margin: trunks/canopies reach this far beyond a chunk's columns.
/// Must be >= [`TREE_CANOPY_MAX`] so canopies crossing a seam agree.
const TREE_MARGIN: i32 = 4;

// ---------------------------------------------------------------------------
// Surface looks — the palette the world is painted with
// ---------------------------------------------------------------------------
//
// Every generated cell colour is a pure function of (seed, wx, wy) plus a
// small jitter, so chunks stitch seamlessly and regenerated worlds are
// bit-identical. The renderer can recompute air colours the same way (see
// [`air_colour_at`]), which is what keeps the game and headless captures
// showing the same picture.

/// Sky gradient: pale, slightly warm haze at the horizon easing into a soft
/// blue overhead. `SKY_GRAD_LO`/`SKY_GRAD_HI` are the world-y where the
/// gradient starts and ends; outside that range the ends clamp, so panning
/// up or down keeps a stable look.
const SKY_HORIZON: [u8; 3] = [204, 220, 224];
const SKY_TOP: [u8; 3] = [116, 164, 206];
const SKY_GRAD_LO: f64 = 96.0;
const SKY_GRAD_HI: f64 = 268.0;

/// Soft clouds drifting through the upper sky so the top of the view is not
/// empty. A 2D noise picks cloud shapes; `CLOUD_BASE` is the world-y where
/// they fade in and stay clear of the horizon. `CLOUD_MAX` caps how opaque a
/// cloud gets, so they read as soft haze rather than white blocks.
const CLOUD_COLOR: [u8; 3] = [233, 239, 244];
const CLOUD_BASE: f64 = 168.0;
const CLOUD_FADE: f64 = 46.0;
const CLOUD_WAVELENGTH: f64 = 96.0;
const CLOUD_V_WAVELENGTH: f64 = 44.0;
const CLOUD_THRESHOLD: f64 = 0.58;
const CLOUD_MAX: f64 = 0.66;

/// Cave backdrop: dark and slightly warm, darkening gently with depth below
/// the surface. Keeps dug caves reading as enclosed space instead of holes
/// punched in bright rock.
const CAVE_SHALLOW: [u8; 3] = [42, 33, 27];
const CAVE_DEEP: [u8; 3] = [22, 17, 14];
/// Depth (cells) over which the cave backdrop reaches its darkest.
const CAVE_DEPTH_NORM: f64 = 56.0;

/// Rock strata: four subtly different shades (warm grey, mid grey, cool grey,
/// umber-grey) banded into uneven layers with soft borders. The band
/// coordinate is warped by noise (uneven layer thickness) and shifted with the
/// local surface height (strata lean with the hills).
const ROCK_SHADES: [[u8; 3]; 4] = [
    [129, 122, 111],
    [117, 112, 107],
    [104, 106, 112],
    [121, 111, 95],
];
/// Band thickness range (cells): a slow noise across x picks each region's
/// thickness, so layers run from thin splitters to fat beds instead of all
/// repeating at one height. Depends on wx only, keeping the band coordinate
/// monotone in wy (no inverted or merged layers).
const STRATA_THICK_MIN: f64 = 8.0;
const STRATA_THICK_MAX: f64 = 40.0;
const STRATA_THICK_WAVELENGTH: f64 = 110.0;
/// Wavelength and amplitude of the layer-border warp (soft, uneven edges).
const STRATA_WARP_WAVELENGTH: f64 = 31.0;
const STRATA_WARP: f64 = 10.0;
/// How strongly strata follow the hills: fraction of the local surface's
/// deviation from [`SURFACE_BASE`] added to the band coordinate.
const STRATA_FOLLOW: f64 = 0.5;

/// Water: a darker, less saturated blue than the old flat (0, 50, 255),
/// deepening with depth below the water table, plus a light line on the
/// surface cell.
const WATER_SHALLOW: [u8; 3] = [74, 116, 154];
const WATER_DEEP: [u8; 3] = [28, 52, 90];
const WATER_SURFACE: [u8; 3] = [138, 184, 204];
/// Depth (cells) over which water reaches its darkest.
const WATER_DEPTH_NORM: f64 = 24.0;

/// Representative water colour for UI swatches (the material bar's Water
/// chip). Matches the calm blue the world's water actually renders in, so the
/// chip no longer shows the old strong (0, 50, 255) that the terrain left
/// behind.
pub const WATER_SWATCH: [u8; 3] = [74, 116, 154];

/// Thin grass/soil crust on top of dry sand: one grass cell, one soil cell.
const GRASS: [u8; 3] = [92, 124, 62];
const SOIL: [u8; 3] = [98, 76, 52];

/// Tree woods: trunks stay dark brown; canopies are a clear living green in
/// the grass family (a touch deeper than the grass crust) so crowns read as
/// alive against both sky and trunks instead of dark brown-olive.
const WOOD_TRUNK: [u8; 3] = [56, 39, 25];
const WOOD_CANOPY: [u8; 3] = [70, 118, 52];

/// Sand base colour — the same band [`crate::map::color_lookup_with_rng`]
/// jitters around, so generated sand matches painted sand.
const SAND_TINT: [u8; 3] = [192, 178, 128];

/// Linear blend between two RGB colours; `t` clamps to [0, 1].
fn lerp3(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let mix = |i: usize| (a[i] as f64 + (b[i] as f64 - a[i] as f64) * t).round() as i32;
    [mix(0) as u8, mix(1) as u8, mix(2) as u8]
}

/// Add a signed delta to every channel, clamped.
fn shade(c: [u8; 3], d: i32) -> [u8; 3] {
    [0, 1, 2].map(|i| (c[i] as i32 + d).clamp(0, 255) as u8)
}

/// Build a particle of `p_type` with base colour `base` plus per-channel
/// jitter of ±`amt` from the chunk's seeded stream. Lifetime stays 0 — only
/// Fire/Smoke carry one, and terrain never spawns them.
fn jittered_particle(
    p_type: ParticalType,
    base: [u8; 3],
    amt: i8,
    rng: &mut ChaCha8Rng,
) -> Partical {
    Partical {
        partical_type: p_type,
        velocity: Velocity::default(),
        is_updated: false,
        color: [
            base[0].saturating_add_signed(rng.random_range(-amt..=amt)),
            base[1].saturating_add_signed(rng.random_range(-amt..=amt)),
            base[2].saturating_add_signed(rng.random_range(-amt..=amt)),
        ],
        lifetime: 0,
        // Procedural sandbox terrain is not level material — the campaign
        // erase rule keys on `level_owned`, which only `apply_level` sets.
        level_owned: false,
    }
}

// ---------------------------------------------------------------------------
// Public terrain queries (pure functions of seed + coordinates)
// ---------------------------------------------------------------------------

/// Deterministic surface height (world-y) of column `wx`. Hills are
/// multi-octave noise around [`SURFACE_BASE`]; the result stays bounded.
pub fn height_at(wx: i32, seed: u64) -> f64 {
    let x = wx as f64;
    let hills = fbm_1d(x / HILL_WAVELENGTH, mix64(seed ^ DOMAIN_HEIGHT), 3) * 2.0 - 1.0;
    let detail = fbm_1d(x / DETAIL_WAVELENGTH, mix64(seed ^ DOMAIN_DETAIL), 2) * 2.0 - 1.0;
    SURFACE_BASE + HILL_AMP * hills + DETAIL_AMP * detail
}

/// Deterministic sand-layer thickness (cells) of column `wx`: sand from the
/// surface down to `h − sand_depth`, rock below.
pub fn sand_depth_at(wx: i32, seed: u64) -> i32 {
    let n = fbm_1d(wx as f64 / SAND_WAVELENGTH, mix64(seed ^ DOMAIN_SAND), 2);
    (SAND_BASE + SAND_AMP * n) as i32
}

/// Whether (`wx`, `wy`) is a rock outcrop: noise patches near the surface
/// that replace sand and poke a few cells above it, breaking up the hillsides.
/// Above the surface the threshold climbs with height ([`OUTCROP_TAPER`]), so
/// a patch rounds off into a dome instead of ending on a flat cap.
pub fn is_outcrop(wx: i32, wy: i32, h: i32, seed: u64) -> bool {
    if wy < h - OUTCROP_BELOW || wy > h + OUTCROP_ABOVE {
        return false;
    }
    let mut threshold = OUTCROP_THRESHOLD;
    if wy > h {
        let t = ((wy - h) as f64 / OUTCROP_ABOVE as f64).clamp(0.0, 1.0);
        // Round only the crown: base threshold through the lower half, then a
        // smooth climb across the top half into a dome.
        let crown = ((t - 0.5) * 2.0).clamp(0.0, 1.0);
        threshold += smoothstep(crown) * OUTCROP_TAPER;
    }
    fbm_2d(
        wx as f64 / OUTCROP_WAVELENGTH,
        wy as f64 / OUTCROP_WAVELENGTH,
        mix64(seed ^ DOMAIN_OUTCROP),
        2,
    ) > threshold
}

/// Lowest world-y a cave may occupy in column `wx`: `CAVE_FLOOR` raised by a
/// per-column noise amount, so cave bottoms end at uneven depths instead of
/// ending on one flat cut plane.
fn cave_floor_at(wx: i32, seed: u64) -> i32 {
    let n = fbm_1d(
        wx as f64 / CAVE_FLOOR_WAVELENGTH,
        mix64(seed ^ DOMAIN_CAVE_FLOOR),
        2,
    );
    CAVE_FLOOR + (n * CAVE_FLOOR_RISE as f64) as i32
}

/// Whether (`wx`, `wy`) is carved cave: a noise-threshold air pocket that
/// stays `CAVE_CEILING` below the surface and above the uneven [`cave_floor_at`].
///
/// Near the floor the threshold climbs across [`CAVE_FLOOR_FADE`] cells, so a
/// cave thins out into a ragged, gradually shallowing bottom instead of being
/// sliced off on one flat plane (the old floor cut read as a horizontal cut
/// line across every cave in the region).
pub fn is_cave(wx: i32, wy: i32, h: i32, seed: u64) -> bool {
    let floor = cave_floor_at(wx, seed);
    if wy > h - CAVE_CEILING || wy < floor {
        return false;
    }
    // Fade-out zone: raise the threshold as `wy` approaches the floor so the
    // cave tapers out over a taller zone rather than ending on the cut.
    let fade_top = floor + CAVE_FLOOR_FADE;
    let mut threshold = CAVE_THRESHOLD;
    if wy < fade_top {
        let prox = (fade_top - wy) as f64 / CAVE_FLOOR_FADE as f64;
        threshold += prox * CAVE_FADE_STRENGTH;
    }
    fbm_2d(
        wx as f64 / CAVE_WAVELENGTH,
        wy as f64 / CAVE_WAVELENGTH,
        mix64(seed ^ DOMAIN_CAVE),
        2,
    ) > threshold
}

/// A tree standing on column `tx` whose surface is at world-y `h`.
#[derive(Debug, Clone, Copy)]
pub struct Tree {
    /// Trunk column (world-x).
    pub x: i32,
    /// World-y of the first trunk cell (one above the surface).
    pub base: i32,
    /// Trunk height in cells (`TREE_TRUNK_MIN..=TREE_TRUNK_MAX`).
    pub trunk_h: i32,
    /// Canopy disc radius (`TREE_CANOPY_MIN..=TREE_CANOPY_MAX`).
    pub canopy_r: i32,
}

/// Whether a tree stands on column `tx` (surface at world-y `h`), and its
/// shape. Pure function of (tx, h, seed): the density roll, the local-minimum
/// spacing rule, and the dry-land/slope checks all consult global state, so
/// neighbouring chunks agree on every tree that overlaps them.
pub fn tree_at(tx: i32, h: i32, seed: u64) -> Option<Tree> {
    let tree_seed = mix64(seed ^ DOMAIN_TREE);
    let roll = lattice1(tx as i64, tree_seed);
    let density = TREE_DENSITY_BASE
        + TREE_DENSITY_AMP
            * fbm_1d(
                tx as f64 / TREE_DENSITY_WAVELENGTH,
                mix64(seed ^ DOMAIN_FOREST),
                2,
            );
    if roll >= density {
        return None;
    }
    // Local-minimum roll within the window ⇒ trunk spacing ≥ TREE_WINDOW+1.
    for dx in -TREE_WINDOW..=TREE_WINDOW {
        if dx != 0 && lattice1((tx + dx) as i64, tree_seed) < roll {
            return None;
        }
    }
    // Dry, gently-sloped ground only — no trees in lakes or on cliffs.
    if h <= WATER_LEVEL + TREE_DRY_MARGIN {
        return None;
    }
    let hl = height_at(tx - 1, seed).floor() as i32;
    let hr = height_at(tx + 1, seed).floor() as i32;
    if (hl - hr).abs() > TREE_SLOPE_MAX {
        return None;
    }
    // No trees on rock: if the surface or the trunk's first cells are an
    // outcrop, the trunk is buried in stone and the crown ends up sitting
    // directly on the rock with no visible trunk — skip the column.
    for wy in h..=h + 2 {
        if is_outcrop(tx, wy, h, seed) {
            return None;
        }
    }
    // Shape rolls: tagged lattice draws independent of the density roll.
    let th = lattice1(tx as i64 * 3 + 11, tree_seed);
    let trunk_h = TREE_TRUNK_MIN + (th * (TREE_TRUNK_MAX - TREE_TRUNK_MIN + 1) as f64) as i32;
    let cr = lattice1(tx as i64 * 5 + 29, tree_seed);
    let canopy_r = TREE_CANOPY_MIN + (cr * (TREE_CANOPY_MAX - TREE_CANOPY_MIN + 1) as f64) as i32;
    Some(Tree {
        x: tx,
        base: h + 1,
        trunk_h,
        canopy_r,
    })
}

/// Seed for a chunk's terrain colour-jitter stream: (world seed, chunk coord)
/// only — never the tick, so regenerating a chunk is bit-identical.
fn chunk_color_seed(seed: u64, cx: i32, cy: i32) -> u64 {
    let packed = (cx as u32 as u64) | ((cy as u32 as u64) << 32);
    mix64(seed ^ mix64(packed) ^ 0x7E33_ED5E_2A61_9C47)
}

// ---------------------------------------------------------------------------
// Cell colours — pure functions of (seed, wx, wy)
// ---------------------------------------------------------------------------

/// Sky colour at world-y `wy`: a soft vertical gradient, pale haze at the
/// horizon easing into blue overhead. Pure function of `wy`, seamless across
/// chunks and views — and cheap enough for the renderer to recompute per
/// frame, so Air the sim creates matches generated Air exactly.
pub fn sky_colour(wy: i32) -> [u8; 3] {
    let t = (wy as f64 - SKY_GRAD_LO) / (SKY_GRAD_HI - SKY_GRAD_LO);
    lerp3(SKY_HORIZON, SKY_TOP, smoothstep(t.clamp(0.0, 1.0)))
}

/// Cave backdrop colour: dark and slightly warm, darkening with depth below
/// the surface, plus a faint per-cell grain so large cave faces aren't flat.
fn cave_colour(wx: i32, wy: i32, h: i32, seed: u64) -> [u8; 3] {
    let depth = (h - wy).clamp(0, CAVE_DEPTH_NORM as i32) as f64 / CAVE_DEPTH_NORM;
    let base = lerp3(CAVE_SHALLOW, CAVE_DEEP, depth);
    let grain = (lattice2(wx as i64, wy as i64, mix64(seed ^ DOMAIN_CAVE_GRAIN)) * 7.0) as i32 - 3;
    shade(base, grain)
}

/// Cloud opacity at (`wx`, `wy`) in [0, 1]: a soft 2D-noise field that fades
/// in above [`CLOUD_BASE`] and stays zero at the horizon, so clouds drift
/// through the upper sky without touching the hills. Pure function of
/// (seed, wx, wy) — deterministic and seamless across chunks.
fn cloud_amount(wx: i32, wy: i32, seed: u64) -> f64 {
    let wyf = wy as f64;
    if wyf <= CLOUD_BASE {
        return 0.0;
    }
    let fade = ((wyf - CLOUD_BASE) / CLOUD_FADE).clamp(0.0, 1.0);
    let n = fbm_2d(
        wx as f64 / CLOUD_WAVELENGTH,
        wyf / CLOUD_V_WAVELENGTH,
        mix64(seed ^ DOMAIN_CLOUD),
        2,
    );
    let shape = ((n - CLOUD_THRESHOLD) / (1.0 - CLOUD_THRESHOLD)).clamp(0.0, 1.0);
    shape * fade * CLOUD_MAX
}

/// Colour of an Air cell at (`wx`, `wy`) given the column's surface height
/// `h`: the sky gradient above ground (with soft clouds overhead), the dark
/// warm cave backdrop at or below it. This is the "two looks for air" — the
/// generator bakes it into fresh Air cells (what headless captures read) and
/// the renderer applies it on top (what the game window shows), so both agree
/// and simulated Air (holes left by falling sand, erased cells) matches
/// generated Air.
pub fn air_colour_at(wx: i32, wy: i32, h: i32, seed: u64) -> [u8; 3] {
    if wy > h {
        let sky = sky_colour(wy);
        let cloud = cloud_amount(wx, wy, seed);
        if cloud > 0.0 {
            lerp3(sky, CLOUD_COLOR, cloud)
        } else {
            sky
        }
    } else {
        cave_colour(wx, wy, h, seed)
    }
}

/// Shade index for strata band `band`: a hash of the band index (and seed),
/// so the old fixed 0,1,2,3,0,1,2,3… cycle is broken and neighbouring layers
/// come out in a different order. Pure function of (band, seed).
fn strata_shade(band: f64, seed: u64) -> usize {
    let b = band.floor() as i64;
    let h = mix64(seed ^ DOMAIN_STRATA_ORDER ^ (b as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    (h % ROCK_SHADES.len() as u64) as usize
}

/// Rock strata colour at (`wx`, `wy`): uneven layers of subtly different
/// shades with soft borders. Three things keep the layers from reading as a
/// repeating diagram:
///
/// * band **thickness varies clearly** (8–40 cells) — a slow noise across x
///   picks each region's thickness, and because it depends on wx only the
///   band coordinate stays monotone in wy (no inverted or merged layers);
/// * the shade **order is broken** — each band's shade is a hash of its
///   index, not a fixed cycle ([`strata_shade`]);
/// * the band coordinate is warped by noise (soft, uneven borders) and
///   shifted with the local surface height, so the strata lean with the
///   hills instead of cutting across them level.
///
/// Pure function — deterministic and stable across regeneration.
fn rock_strata_colour(wx: i32, wy: i32, h: i32, seed: u64) -> [u8; 3] {
    let thickness = STRATA_THICK_MIN
        + (STRATA_THICK_MAX - STRATA_THICK_MIN)
            * fbm_1d(
                wx as f64 / STRATA_THICK_WAVELENGTH,
                mix64(seed ^ DOMAIN_STRATA_THICK),
                2,
            );
    let warp = (fbm_1d(
        wx as f64 / STRATA_WARP_WAVELENGTH,
        mix64(seed ^ DOMAIN_STRATA),
        2,
    ) - 0.5)
        * STRATA_WARP;
    let follow = (h as f64 - SURFACE_BASE) * STRATA_FOLLOW;
    let v = (wy as f64 + warp + follow) / thickness;
    let band = v.floor();
    let frac = v - band;
    let i0 = strata_shade(band, seed);
    let i1 = strata_shade(band + 1.0, seed);
    // Soft border: blend across the top 30 % of each band into the next.
    let t = smoothstep(((frac - 0.7) / 0.3).clamp(0.0, 1.0));
    lerp3(ROCK_SHADES[i0], ROCK_SHADES[i1], t)
}

/// Water colour at (`wx`, `wy`): a darker, less saturated blue than the old
/// flat (0, 50, 255), deepening with depth below the water table, plus a
/// light line on the surface cell.
fn water_colour(wy: i32) -> [u8; 3] {
    let depth = (WATER_LEVEL - wy).clamp(0, (WATER_DEPTH_NORM * 2.0) as i32) as f64;
    let mut c = lerp3(
        WATER_SHALLOW,
        WATER_DEEP,
        smoothstep(depth / WATER_DEPTH_NORM),
    );
    if wy == WATER_LEVEL {
        // Light line at the surface.
        c = lerp3(c, WATER_SURFACE, 0.65);
    }
    c
}

/// What a cell's sand carries on top: none, a grass crust, or the soil band
/// under it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Coat {
    None,
    Grass,
    Soil,
}

/// Whether an above-surface outcrop patch at `wy` stands on solid ground:
/// every cell from the surface up to `wy - 1` must itself be outcrop rock,
/// so rocky caps grow out of the ground instead of floating in the sky.
fn supported_outcrop(wx: i32, wy: i32, h: i32, seed: u64) -> bool {
    (h..wy).all(|k| is_outcrop(wx, k, h, seed))
}

/// Scan context (cells) for [`lake_water_mask`]: generous enough that every
/// submerged run touching the requested range is classified by its full
/// extent, even when the run reaches well past the chunk being generated.
const LAKE_SCAN_CONTEXT: i32 = 600;

/// For each column in `[x0, x1]` (inclusive), whether it holds water.
///
/// A column holds water when it is submerged (`h < WATER_LEVEL`) **and** its
/// maximal submerged run contains at least one column deep enough to hold
/// water (`h <= WATER_LEVEL - MIN_WATER_DEPTH`). Shallow shore columns joined
/// to a lake hold water too, so a lake runs out against rising ground — a
/// natural shallow shore — instead of ending on a vertical water wall that the
/// sim spills over the grass. Isolated one-to-two-cell dips with no deep core
/// stay dry, so they never read as leftover films.
///
/// Pure function of (`seed`, `x0`, `x1`): the run containing a column is a
/// property of the heightmap alone, so every chunk classifies a shared column
/// identically and regeneration is bit-identical.
fn lake_water_mask(x0: i32, x1: i32, seed: u64) -> Vec<bool> {
    let width = (x1 - x0 + 1) as usize;
    let mut mask = vec![false; width];
    let cx0 = x0 - LAKE_SCAN_CONTEXT;
    let cx1 = x1 + LAKE_SCAN_CONTEXT;
    let mut wx = cx0;
    while wx <= cx1 {
        let h = height_at(wx, seed).floor() as i32;
        if h < WATER_LEVEL {
            // Start of a submerged run: walk to its end (where h reaches the
            // water table) and note whether it holds a deep core.
            let run_start = wx;
            let mut deep = h <= WATER_LEVEL - MIN_WATER_DEPTH;
            wx += 1;
            while wx <= cx1 {
                let hn = height_at(wx, seed).floor() as i32;
                if hn >= WATER_LEVEL {
                    break;
                }
                if hn <= WATER_LEVEL - MIN_WATER_DEPTH {
                    deep = true;
                }
                wx += 1;
            }
            if deep {
                // The whole run floods, shallow shore included.
                let mut k = run_start;
                while k < wx {
                    if k >= x0 && k <= x1 {
                        mask[(k - x0) as usize] = true;
                    }
                    k += 1;
                }
            }
        } else {
            wx += 1;
        }
    }
    mask
}

/// Element type and surface coat of the cell at (`wx`, `wy`) for surface
/// height `h`, sand thickness `sand_d`, and whether the column holds water
/// (see [`lake_water_mask`]), before trees are overlaid.
fn cell_type_coat(
    wx: i32,
    wy: i32,
    h: i32,
    sand_d: i32,
    seed: u64,
    holds_water: bool,
) -> (ParticalType, Coat) {
    // Outcrops first: rock patches at/above the surface win over everything.
    // Above the surface a patch must be supported from below — loose bits
    // floating in the sky read as glitches, not geology — and lake columns
    // stay clear of above-bed rock, which would displace the water and leave
    // one-to-two-cell films standing on the rock instead.
    if is_outcrop(wx, wy, h, seed)
        && (wy <= h || (!holds_water && supported_outcrop(wx, wy, h, seed)))
    {
        return (ParticalType::Rock, Coat::None);
    }
    if wy <= h {
        // Caves carve air pockets into the underground.
        if is_cave(wx, wy, h, seed) {
            return (ParticalType::Air, Coat::None);
        }
        let depth = h - wy;
        if depth >= sand_d {
            return (ParticalType::Rock, Coat::None);
        }
        // Thin grass/soil crust on the top two sand cells of dry land —
        // lake columns (shore included) stay bare sand.
        if !holds_water {
            if depth == 0 {
                return (ParticalType::Sand, Coat::Grass);
            }
            if depth == 1 {
                return (ParticalType::Sand, Coat::Soil);
            }
        }
        (ParticalType::Sand, Coat::None)
    } else if wy <= WATER_LEVEL && holds_water {
        // Lake columns flood up to the water table. The shallow shore columns
        // are part of the lake run, so the water meets the rising ground at
        // the water table instead of standing over dry grass.
        (ParticalType::Water, Coat::None)
    } else {
        (ParticalType::Air, Coat::None)
    }
}

/// Write Wood at (`wx`, `wy`) if the cell lies inside the chunk and is
/// currently Air (or already Wood). Solid terrain and water are left alone,
/// so trees never displace ground and overlapping canopies agree. `base`
/// picks the wood shade — trunks stay dark brown, canopies shift lighter and
/// olive so crowns read against sky and trunks alike.
fn set_tree_cell(
    chunk: &mut Chunk,
    base_x: i32,
    base_y: i32,
    wx: i32,
    wy: i32,
    base: [u8; 3],
    rng: &mut ChaCha8Rng,
) {
    let lx = wx - base_x;
    let ly = wy - base_y;
    if lx < 0 || ly < 0 || lx >= CHUNK_SIZE as i32 || ly >= CHUNK_SIZE as i32 {
        return;
    }
    let idx = cell_index(lx as usize, ly as usize);
    let open = matches!(
        chunk.cells[idx].partical_type,
        ParticalType::Air | ParticalType::Wood
    );
    if open {
        chunk.set_cell(idx, jittered_particle(ParticalType::Wood, base, 6, rng));
    }
}

// ---------------------------------------------------------------------------
// Chunk + region generation
// ---------------------------------------------------------------------------

/// Fill a freshly-created (all-Air) `chunk` with procedural terrain for chunk
/// coordinates `(cx, cy)`.
///
/// Pure function of (`seed`, `cx`, `cy`): regenerating the same chunk yields
/// bit-identical cells — every colour is a pure function of (seed, wx, wy)
/// plus jitter drawn from a ChaCha8 stream seeded by the chunk coordinate,
/// never the thread rng. Trees whose trunks stand outside the chunk but whose
/// canopies reach into it are drawn clipped, so chunk seams are invisible.
pub fn generate_chunk(chunk: &mut Chunk, cx: i32, cy: i32, seed: u64) {
    let mut rng = ChaCha8Rng::seed_from_u64(chunk_color_seed(seed, cx, cy));
    let base_x = cx * CHUNK_SIZE as i32;
    let base_y = cy * CHUNK_SIZE as i32;

    // Per-column caches over the chunk's columns plus a tree margin on each
    // side: surface height and sand thickness.
    let n = (CHUNK_SIZE as i32 + 2 * TREE_MARGIN) as usize;
    let mut surf = vec![0i32; n];
    let mut sand = vec![0i32; n];
    for i in 0..n {
        let wx = base_x - TREE_MARGIN + i as i32;
        surf[i] = height_at(wx, seed).floor() as i32;
        sand[i] = sand_depth_at(wx, seed);
    }
    let col = |wx: i32| (wx - (base_x - TREE_MARGIN)) as usize;

    // Which columns hold water: a column floods when it is submerged and part
    // of a lake run (see [`lake_water_mask`]), so shallow shore columns join
    // the lake and the water meets the rising ground instead of standing over
    // dry grass as a vertical wall.
    let lake = lake_water_mask(base_x, base_x + CHUNK_SIZE as i32 - 1, seed);

    // 1. Terrain fill: sand over rock, air above the surface, water in lakes,
    //    outcrops and caves overriding. Every cell gets a colour — Air carries
    //    the sky gradient or the cave backdrop, rock the strata shades, water
    //    the depth grade, dry sand the grass/soil crust — so the world reads
    //    as a place, not a cross-section diagram.
    for ly in 0..CHUNK_SIZE {
        let wy = base_y + ly as i32;
        for lx in 0..CHUNK_SIZE {
            let wx = base_x + lx as i32;
            let h = surf[col(wx)];
            let holds_water = lake[(wx - base_x) as usize];
            let (p_type, coat) = cell_type_coat(wx, wy, h, sand[col(wx)], seed, holds_water);
            let idx = cell_index(lx as usize, ly as usize);
            let p = match p_type {
                ParticalType::Air => Partical {
                    partical_type: ParticalType::Air,
                    velocity: Velocity::default(),
                    is_updated: false,
                    color: air_colour_at(wx, wy, h, seed),
                    lifetime: 0,
                    level_owned: false,
                },
                ParticalType::Rock => jittered_particle(
                    ParticalType::Rock,
                    rock_strata_colour(wx, wy, h, seed),
                    5,
                    &mut rng,
                ),
                ParticalType::Water => {
                    jittered_particle(ParticalType::Water, water_colour(wy), 5, &mut rng)
                }
                ParticalType::Sand => {
                    let (base, amt) = match coat {
                        Coat::Grass => (GRASS, 6),
                        Coat::Soil => (SOIL, 6),
                        Coat::None => (SAND_TINT, 10),
                    };
                    jittered_particle(ParticalType::Sand, base, amt, &mut rng)
                }
                // Trees are overlaid in step 2; nothing else spawns here.
                _ => continue,
            };
            chunk.set_cell(idx, p);
        }
    }

    // 2. Trees: trunks and wood canopies, clipped to the chunk. Candidates
    //    come from the margin-extended columns so canopies crossing a seam
    //    are drawn identically by every chunk they touch.
    for i in 0..n {
        let wx = base_x - TREE_MARGIN + i as i32;
        if let Some(tree) = tree_at(wx, surf[i], seed) {
            let top = tree.base + tree.trunk_h - 1;
            for ty in tree.base..=top {
                set_tree_cell(chunk, base_x, base_y, tree.x, ty, WOOD_TRUNK, &mut rng);
            }
            let r = tree.canopy_r;
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx * dx + dy * dy <= r * r + 1 {
                        set_tree_cell(
                            chunk,
                            base_x,
                            base_y,
                            tree.x + dx,
                            top + dy,
                            WOOD_CANOPY,
                            &mut rng,
                        );
                    }
                }
            }
        }
    }
}

/// Guarantee a generated starting region around spawn.
///
/// Primes every chunk overlapping the rect `[x0, x0 + w) × [y0, y0 + h)`:
/// missing chunks are loaded (and, with [`World::set_terrain_enabled`] on,
/// generated), and chunks that are pure Air — leftovers of the pre-terrain
/// "bare void", in memory or on disk — are refilled with terrain. Chunks that
/// already hold content (player builds from an earlier session) are left
/// untouched. No-op when terrain generation is disabled, so campaign paths
/// that call it never see generated world.
pub fn generate_starting_region(world: &mut World, x0: i32, y0: i32, w: i32, h: i32) {
    if !world.terrain_enabled() || w <= 0 || h <= 0 {
        return;
    }
    let cs = CHUNK_SIZE as i32;
    let min_cx = x0.div_euclid(cs);
    let max_cx = (x0 + w - 1).div_euclid(cs);
    let min_cy = y0.div_euclid(cs);
    let max_cy = (y0 + h - 1).div_euclid(cs);
    for cy in min_cy..=max_cy {
        for cx in min_cx..=max_cx {
            match world.chunks.get_mut(&(cx, cy)) {
                Some(chunk) if chunk.is_all_air() => {
                    generate_chunk(chunk, cx, cy, world.seed);
                }
                Some(_) => {} // existing content: player state, keep it
                None => world.ensure_chunk((cx, cy)),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::World;

    fn generated(cx: i32, cy: i32, seed: u64) -> Chunk {
        let mut chunk = Chunk::new_empty();
        generate_chunk(&mut chunk, cx, cy, seed);
        chunk
    }

    fn count_type(chunk: &Chunk, t: &ParticalType) -> usize {
        chunk.cells.iter().filter(|p| &p.partical_type == t).count()
    }

    /// Field-wise cell comparison — `Partical` doesn't derive `PartialEq`
    /// (Velocity doesn't either), and generation determinism must check every
    /// field the way [`World::hash_deterministic`] does.
    fn cells_equal(a: &[Partical], b: &[Partical]) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|(x, y)| {
                x.partical_type == y.partical_type
                    && x.color == y.color
                    && x.lifetime == y.lifetime
                    && x.velocity.vx.to_bits() == y.velocity.vx.to_bits()
                    && x.velocity.vy.to_bits() == y.velocity.vy.to_bits()
            })
    }

    #[test]
    fn generate_chunk_is_deterministic_and_seed_sensitive() {
        let a = generated(3, -2, 0xABCD_1234_5678_9EFF);
        let b = generated(3, -2, 0xABCD_1234_5678_9EFF);
        assert!(
            cells_equal(&a.cells, &b.cells),
            "same seed + coord must regenerate identically"
        );

        let c = generated(3, -2, 0x0123_4567_89AB_CDEF);
        assert!(
            !cells_equal(&a.cells, &c.cells),
            "different seeds must diverge"
        );
    }

    #[test]
    fn surface_separates_sky_from_ground() {
        for seed in [1u64, 77, 12345] {
            // Chunk straddling the typical surface band (y 96..128).
            let chunk = generated(0, 3, seed);
            for lx in 0..CHUNK_SIZE {
                let wx = lx as i32;
                let h = height_at(wx, seed).floor() as i32;
                for ly in 0..CHUNK_SIZE {
                    let wy = 3 * CHUNK_SIZE as i32 + ly as i32;
                    let t = &chunk.cells[cell_index(lx, ly)].partical_type;
                    if wy > h + OUTCROP_ABOVE {
                        assert!(
                            matches!(t, ParticalType::Air | ParticalType::Water),
                            "seed {seed} ({wx},{wy}) above surface must be sky/water, got {t:?}"
                        );
                    }
                    if wy <= h - OUTCROP_BELOW - 1 {
                        assert!(
                            matches!(t, ParticalType::Sand | ParticalType::Rock | ParticalType::Air),
                            "seed {seed} ({wx},{wy}) deep underground must be solid/cave, got {t:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn lakes_form_below_the_water_table() {
        // Find a seed with a basin in a broad window around spawn.
        let mut found = None;
        for seed in 1..=200u64 {
            for wx in -300..300 {
                if (height_at(wx, seed).floor() as i32) < WATER_LEVEL - 3 {
                    found = Some((seed, wx));
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        let (seed, wx) = found.expect("some seed in 1..=200 must have a basin near spawn");
        // The chunk holding the water column must contain Water.
        let wy = WATER_LEVEL - 1;
        let chunk = generated(
            wx.div_euclid(CHUNK_SIZE as i32),
            wy.div_euclid(CHUNK_SIZE as i32),
            seed,
        );
        assert!(
            count_type(&chunk, &ParticalType::Water) > 0,
            "basin at seed {seed} x={wx} must hold water"
        );
    }

    #[test]
    fn trees_grow_on_dry_land() {
        let mut found = None;
        for seed in 1..=50u64 {
            for wx in -400..400 {
                let h = height_at(wx, seed).floor() as i32;
                if tree_at(wx, h, seed).is_some() {
                    found = Some((seed, wx, h));
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        let (seed, wx, h) = found.expect("some seed in 1..=50 must grow trees");
        // Trunk/canopy wood must appear in the chunks around the tree.
        let cx = wx.div_euclid(CHUNK_SIZE as i32);
        let cy = (h + 2).div_euclid(CHUNK_SIZE as i32);
        let mut wood = 0;
        for dcy in -1..=1 {
            for dcx in -1..=1 {
                wood += count_type(&generated(cx + dcx, cy + dcy, seed), &ParticalType::Wood);
            }
        }
        assert!(wood > 0, "tree at seed {seed} x={wx} must leave wood cells");
    }

    #[test]
    fn caves_carve_air_underground() {
        let mut found = None;
        for seed in 1..=50u64 {
            for wx in -200..200 {
                let h = height_at(wx, seed).floor() as i32;
                for wy in (CAVE_FLOOR..h - CAVE_CEILING).rev() {
                    // Outcrop rock wins over caves in the overlap band (see
                    // cell_type_coat), so only count cave cells that stay carved.
                    if is_cave(wx, wy, h, seed) && !is_outcrop(wx, wy, h, seed) {
                        found = Some((seed, wx, wy));
                        break;
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        let (seed, wx, wy) = found.expect("some seed in 1..=50 must have caves");
        let chunk = generated(
            wx.div_euclid(CHUNK_SIZE as i32),
            wy.div_euclid(CHUNK_SIZE as i32),
            seed,
        );
        let lx = wx.rem_euclid(CHUNK_SIZE as i32) as usize;
        let ly = wy.rem_euclid(CHUNK_SIZE as i32) as usize;
        assert_eq!(
            chunk.cells[cell_index(lx, ly)].partical_type,
            ParticalType::Air,
            "cave cell ({wx},{wy}) at seed {seed} must be carved Air"
        );
    }

    #[test]
    fn no_loose_rock_floats_above_surface() {
        // Every rock cell above the surface must have rock directly beneath
        // it — the support chain runs down to the ground, so no loose bits
        // stand or float in the sky.
        for seed in [1u64, 77, 12345] {
            let lake = lake_water_mask(-300, 300, seed);
            let holds = |wx: i32| lake[(wx + 300) as usize];
            for wx in -300..300 {
                let h = height_at(wx, seed).floor() as i32;
                let sand_d = sand_depth_at(wx, seed);
                let hw = holds(wx);
                for wy in h + 1..=h + OUTCROP_ABOVE {
                    let (t, _) = cell_type_coat(wx, wy, h, sand_d, seed, hw);
                    if t == ParticalType::Rock {
                        let below = cell_type_coat(wx, wy - 1, h, sand_d, seed, hw).0;
                        assert_eq!(
                            below,
                            ParticalType::Rock,
                            "rock at ({wx},{wy}) seed {seed} must be supported from below"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn lakes_run_out_against_rising_ground() {
        // The old minimum-depth cut left shallow shore columns dry while the
        // lake beside them stood at the water table — a vertical water face the
        // sim spills over the grass. A column now floods exactly when it is
        // part of a lake run, so:
        //   * a water column's dry neighbours sit at or above the water table
        //     (the water meets rising ground, never stands over dry grass), and
        //   * isolated shallow dips with no deep core stay dry — no leftover
        //     one-to-two-cell films over flat sand.
        for seed in [1u64, 77, 4242, 12345] {
            let lake = lake_water_mask(-300, 300, seed);
            let holds = |wx: i32| lake[(wx + 300) as usize];
            for wx in -300..300 {
                let h = height_at(wx, seed).floor() as i32;
                let sand_d = sand_depth_at(wx, seed);
                if holds(wx) {
                    // Water column: dry neighbours must be at/above the table.
                    for nb in [wx - 1, wx + 1] {
                        if !holds(nb) {
                            let nb_h = height_at(nb, seed).floor() as i32;
                            assert!(
                                nb_h >= WATER_LEVEL,
                                "seed {seed}: water at {wx} stands beside dry ground h={nb_h} at {nb} (vertical water wall)"
                            );
                        }
                    }
                    // And the column itself holds water up to the surface.
                    let (t, _) = cell_type_coat(wx, WATER_LEVEL, h, sand_d, seed, true);
                    assert_eq!(
                        t,
                        ParticalType::Water,
                        "lake column {wx} seed {seed} must hold water at the water table"
                    );
                } else if h < WATER_LEVEL {
                    // Submerged but not a lake: an isolated shallow dip — it
                    // must hold no water at any height.
                    for wy in (h + 1)..=WATER_LEVEL {
                        let (t, _) = cell_type_coat(wx, wy, h, sand_d, seed, false);
                        assert_ne!(
                            t,
                            ParticalType::Water,
                            "isolated dip {wx} seed {seed} holds a leftover water film"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn dry_surfaces_carry_a_grass_cap() {
        // Dry land tops out with a grass crust (green-dominant); lake beds
        // (shore included) stay bare sand (red-dominant).
        let seed = 12345u64;
        let mut grass = 0;
        let mut bare = 0;
        // Lake mask over the test window (cx -4..4 => wx -128..128).
        let lake = lake_water_mask(-128, 128, seed);
        let holds = |wx: i32| lake[(wx + 128) as usize];
        // Chunks straddling the surface band (y 96..128).
        for cy in 3..5 {
            for cx in -4..4 {
                let chunk = generated(cx, cy, seed);
                let base_y = cy * CHUNK_SIZE as i32;
                for lx in 0..CHUNK_SIZE {
                    let wx = cx * CHUNK_SIZE as i32 + lx as i32;
                    let h = height_at(wx, seed).floor() as i32;
                    let ly = h - base_y;
                    if ly < 0 || ly >= CHUNK_SIZE as i32 {
                        continue; // surface outside this chunk's rows
                    }
                    let p = &chunk.cells[cell_index(lx, ly as usize)];
                    if p.partical_type != ParticalType::Sand {
                        continue; // outcrop rock at the surface — no crust
                    }
                    let dry = !holds(wx);
                    if dry {
                        // Grass crust: green-dominant even after jitter.
                        assert!(
                            p.color[1] > p.color[0],
                            "dry surface ({wx},{h}) seed {seed} must be grassy, got {:?}",
                            p.color
                        );
                        grass += 1;
                    } else {
                        // Bare sand: bright band, well clear of the grass/soil
                        // colours (the r-vs-g comparison is not safe — sand
                        // jitter can tie them).
                        assert!(
                            p.color[0] > 150,
                            "submerged surface ({wx},{h}) seed {seed} must stay sandy, got {:?}",
                            p.color
                        );
                        bare += 1;
                    }
                }
            }
        }
        assert!(grass > 0, "the test window must contain dry land");
        assert!(bare > 0, "the test window must contain a lake bed");
    }

    #[test]
    fn rock_carries_varied_strata_colours() {
        // Deep rock must show more than the old three fixed greys: both
        // warm- and cool-tinted shades appear across a chunk.
        let seed = 7u64;
        let mut warm = 0;
        let mut cool = 0;
        let mut distinct = std::collections::HashSet::new();
        for cy in -2..2 {
            let chunk = generated(0, cy, seed);
            for p in chunk.cells.iter() {
                if p.partical_type != ParticalType::Rock {
                    continue;
                }
                distinct.insert(p.color);
                if p.color[0] as i16 > p.color[2] as i16 {
                    warm += 1;
                } else if p.color[2] as i16 > p.color[0] as i16 {
                    cool += 1;
                }
            }
        }
        assert!(warm > 0 && cool > 0, "strata need warm AND cool shades");
        assert!(
            distinct.len() > 12,
            "strata colours must vary, only {} distinct",
            distinct.len()
        );
    }

    #[test]
    fn air_has_two_looks_sky_and_cave() {
        let seed = 12345u64;
        // Above ground: the sky gradient — blue-dominant overhead, paler at
        // the horizon, and monotone-ish in between.
        let top = sky_colour(260);
        let horizon = sky_colour(100);
        assert!(
            top[2] > top[0],
            "overhead sky must be blue-dominant: {top:?}"
        );
        let brightness = |c: [u8; 3]| c[0] as u32 + c[1] as u32 + c[2] as u32;
        assert!(
            brightness(horizon) > brightness(top),
            "horizon sky must be paler than overhead: {horizon:?} vs {top:?}"
        );
        // Inside caves: dark and slightly warm, everywhere.
        for wy in [40, 80, 120] {
            let h = 160;
            let c = air_colour_at(10, wy, h, seed);
            assert!(
                c.iter().all(|&v| v < 64),
                "cave backdrop must stay dark at ({},{}): {c:?}",
                10,
                wy
            );
            assert!(c[0] > c[2], "cave backdrop must be warm: {c:?}");
        }
        // The two looks meet at the surface: air_colour_at flips at wy == h+1.
        let h = 140;
        assert_eq!(air_colour_at(5, h + 1, h, seed), sky_colour(h + 1));
        assert_ne!(air_colour_at(5, h, h, seed), sky_colour(h));
    }

    #[test]
    fn cave_floors_are_uneven() {
        // The cave floor must not be one flat plane: across a window of
        // columns it takes several distinct heights.
        let seed = 99u64;
        let mut floors = std::collections::HashSet::new();
        for wx in -400..400 {
            floors.insert(cave_floor_at(wx, seed));
        }
        assert!(
            floors.len() >= 4,
            "cave floor must vary per column, got {floors:?}"
        );
        assert!(
            floors.iter().all(|&f| f >= CAVE_FLOOR),
            "cave floor must never drop below CAVE_FLOOR"
        );
    }

    #[test]
    fn heightmap_is_deterministic_and_bounded() {
        for wx in [-1000, -7, 0, 42, 9999] {
            assert_eq!(height_at(wx, 7), height_at(wx, 7));
            let h = height_at(wx, 7);
            assert!(
                h > SURFACE_BASE - HILL_AMP - DETAIL_AMP - 1.0
                    && h < SURFACE_BASE + HILL_AMP + DETAIL_AMP + 1.0,
                "height at {wx} out of bounds: {h}"
            );
        }
    }

    /// One-off statistics for tuning water level + outcrop threshold.
    #[test]
    #[ignore]
    fn terrain_tuning_stats() {
        // Height distribution over many seeds/columns.
        let mut hs: Vec<f64> = Vec::new();
        for seed in 1..=64u64 {
            for wx in -500..500 {
                hs.push(height_at(wx, seed));
            }
        }
        hs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let q = |p: f64| hs[(p * (hs.len() - 1) as f64) as usize];
        println!(
            "height: min={:.1} p5={:.1} p10={:.1} p25={:.1} p50={:.1} p75={:.1} p90={:.1} p95={:.1} max={:.1}",
            hs[0], q(0.05), q(0.10), q(0.25), q(0.5), q(0.75), q(0.90), q(0.95), hs[hs.len() - 1]
        );
        // Below-water fraction for candidate water levels.
        for wl in [118i32, 122, 126, 128, 130, 132, 134] {
            let below = hs.iter().filter(|h| **h < wl as f64).count() as f64 / hs.len() as f64;
            println!("water_level {wl}: {:.1}% of columns below", below * 100.0);
        }
        // Longest contiguous submerged run inside a 564-column starting
        // window (the sandbox's default-viewport starting region), per seed.
        for wl in [126i32, 128, 130] {
            let mut runs: Vec<usize> = Vec::new();
            for seed in 1..=64u64 {
                let mut best = 0usize;
                let mut cur = 0usize;
                for wx in -282..282 {
                    if (height_at(wx, seed).floor() as i32) < wl {
                        cur += 1;
                        best = best.max(cur);
                    } else {
                        cur = 0;
                    }
                }
                runs.push(best);
            }
            runs.sort();
            let zero = runs.iter().filter(|r| **r == 0).count();
            println!(
                "water_level {wl}: longest basin run per seed — min {} median {} p90 {} max {} (seeds with no basin: {}/64)",
                runs[0], runs[runs.len() / 2], runs[(runs.len() as f64 * 0.9) as usize], runs[runs.len() - 1], zero
            );
        }
        // fbm coverage in the outcrop band at candidate thresholds.
        let seed = 7u64;
        let mut band = 0u32;
        let mut hits = [0u32; 5];
        for wx in -300..300 {
            let h = height_at(wx, seed).floor() as i32;
            for wy in h - OUTCROP_BELOW..=h + OUTCROP_ABOVE {
                band += 1;
                let n = fbm_2d(
                    wx as f64 / OUTCROP_WAVELENGTH,
                    wy as f64 / OUTCROP_WAVELENGTH,
                    mix64(seed ^ DOMAIN_OUTCROP),
                    2,
                );
                for (i, t) in [0.58f64, 0.62, 0.66, 0.70, 0.74].iter().enumerate() {
                    if n > *t {
                        hits[i] += 1;
                    }
                }
            }
        }
        println!(
            "outcrop band {band} cells: >0.58 {:.1}  >0.62 {:.1}  >0.66 {:.1}  >0.70 {:.1}  >0.74 {:.1} (percent)",
            hits[0] as f64 * 100.0 / band as f64,
            hits[1] as f64 * 100.0 / band as f64,
            hits[2] as f64 * 100.0 / band as f64,
            hits[3] as f64 * 100.0 / band as f64,
            hits[4] as f64 * 100.0 / band as f64,
        );
        // Cave coverage at candidate thresholds.
        let mut cb = 0u32;
        let mut chits = [0u32; 4];
        for wx in -300..300 {
            let h = height_at(wx, seed).floor() as i32;
            for wy in CAVE_FLOOR..h - CAVE_CEILING {
                cb += 1;
                let n = fbm_2d(
                    wx as f64 / CAVE_WAVELENGTH,
                    wy as f64 / CAVE_WAVELENGTH,
                    mix64(seed ^ DOMAIN_CAVE),
                    2,
                );
                for (i, t) in [0.60f64, 0.64, 0.68, 0.72].iter().enumerate() {
                    if n > *t {
                        chits[i] += 1;
                    }
                }
            }
        }
        println!(
            "cave band {cb} cells: >0.60 {:.1}  >0.64 {:.1}  >0.68 {:.1}  >0.72 {:.1} (percent)",
            chits[0] as f64 * 100.0 / cb as f64,
            chits[1] as f64 * 100.0 / cb as f64,
            chits[2] as f64 * 100.0 / cb as f64,
            chits[3] as f64 * 100.0 / cb as f64,
        );
    }

    /// ASCII cross-section dump for eyeballing/tuning the generator:
    /// `cargo test --release --lib terrain_dump_ascii -- --ignored --nocapture`.
    /// Symbols: `#` rock, `.` sand, `~` water, `T` wood (tree), space = air.
    #[test]
    #[ignore]
    fn terrain_dump_ascii() {
        // Auto-centre the window on the first basin found, so lakes/shores
        // are visible without hunting for a lucky seed by hand.
        let mut seed = 0x5EED_C0FF_E00D_F00D;
        let mut x0: i32 = -64;
        'find: for s in 1..=32u64 {
            for wx in -400..400 {
                if (height_at(wx, s).floor() as i32) < WATER_LEVEL - 4 {
                    seed = s;
                    x0 = wx - 128;
                    break 'find;
                }
            }
        }
        println!("dumping seed {seed} centred on basin near x={}", x0 + 128);
        // Rows y 210 (top) down to 40.
        let y_top: i32 = 210;
        let width: i32 = 256;
        let height: i32 = 170;
        // Generate the chunks covering the window, timing it.
        let cs = CHUNK_SIZE as i32;
        let mut chunks = std::collections::HashMap::new();
        let t = std::time::Instant::now();
        for cy in (y_top - height).div_euclid(cs)..=(y_top - 1).div_euclid(cs) {
            for cx in x0.div_euclid(cs)..=(x0 + width - 1).div_euclid(cs) {
                let mut c = Chunk::new_empty();
                generate_chunk(&mut c, cx, cy, seed);
                chunks.insert((cx, cy), c);
            }
        }
        println!("generated {} chunks in {:?}", chunks.len(), t.elapsed());
        let at = |wx: i32, wy: i32| -> char {
            let ((cx, cy), lx, ly) = World::chunk_coord(wx, wy);
            match chunks.get(&(cx, cy)) {
                Some(c) => match &c.cells[cell_index(lx as usize, ly as usize)].partical_type {
                    ParticalType::Rock => '#',
                    ParticalType::Sand => '.',
                    ParticalType::Water => '~',
                    ParticalType::Wood => 'T',
                    _ => ' ',
                },
                None => '?',
            }
        };
        for wy in (y_top - height..y_top).rev() {
            let mut line = String::with_capacity(width as usize);
            for wx in x0..x0 + width {
                line.push(at(wx, wy));
            }
            println!("{wy:>4} {line}");
        }
        // Feature census over the window.
        let mut counts = std::collections::HashMap::new();
        for wy in y_top - height..y_top {
            for wx in x0..x0 + width {
                *counts.entry(at(wx, wy)).or_insert(0u32) += 1;
            }
        }
        println!("census: {counts:?}");
    }

    #[test]
    fn streaming_generates_terrain_when_enabled() {
        // Far-away coords: no persisted chunk files, and ensure_chunk never
        // writes to disk, so these tests leave no world/ state behind.
        let mut world = World::with_seed(99);
        world.set_terrain_enabled(true);
        world.ensure_chunk((9999, -7777));
        let chunk = world.chunks.get(&(9999, -7777)).unwrap();
        assert!(
            !chunk.is_all_air(),
            "terrain-enabled worlds must generate chunks on load"
        );
        // Deep underground: solid rock strata, no void.
        assert!(
            chunk
                .cells
                .iter()
                .all(|p| matches!(p.partical_type, ParticalType::Rock | ParticalType::Air)),
            "deep chunks must be solid rock (caves aside)"
        );

        // Disabled (campaign default): exactly the old empty-chunk behaviour.
        let mut plain = World::with_seed(99);
        plain.ensure_chunk((9998, -7777));
        assert!(plain.chunks.get(&(9998, -7777)).unwrap().is_all_air());
    }

    #[test]
    fn starting_region_refills_void_chunks_and_keeps_built_ones() {
        let mut world = World::with_seed(5);
        world.set_terrain_enabled(true);
        // A void chunk in memory (as startup streaming would leave it) and a
        // chunk with player content.
        world.chunks.insert((0, 0), Chunk::new_empty());
        let mut built = Chunk::new_empty();
        built.set_at(1, 1, Partical::new(ParticalType::Rock));
        world.chunks.insert((1, 0), built);

        generate_starting_region(&mut world, -16, -16, 64, 32);

        assert!(
            !world.chunks.get(&(0, 0)).unwrap().is_all_air(),
            "void chunks in the starting region must be refilled"
        );
        assert_eq!(
            world
                .chunks
                .get(&(1, 0))
                .unwrap()
                .get_at(1, 1)
                .unwrap()
                .partical_type,
            ParticalType::Rock,
            "player-built chunks must survive the starting-region pass"
        );
    }
}
