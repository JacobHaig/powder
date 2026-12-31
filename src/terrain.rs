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
//!   cells to ~17 deep) caps rock below it.
//! * Basins dipping below [`WATER_LEVEL`] fill with water — lakes and pools.
//! * Rock outcrops and subtle strata banding break the sand near the surface;
//!   noise-threshold caves carve air pockets underground.
//! * Wood trees (trunk + canopy — no leaves/Plant yet) scatter over dry land
//!   at noise-modulated density, with a local-minimum roll guaranteeing trunk
//!   spacing and chunk-boundary-consistent placement.
//!
//! Determinism: generation draws colour jitter from a ChaCha8 stream seeded
//! by (world seed, chunk coord) — never the thread rng — and every feature is
//! a pure function of (seed, wx, wy), so regeneration is bit-identical and
//! [`World::hash_deterministic`] stays reproducible.

use rand::rngs::ChaCha8Rng;
use rand::SeedableRng;

use crate::chunk::{cell_index, Chunk, CHUNK_SIZE};
use crate::map::{Partical, ParticalType};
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
const DOMAIN_TREE: u64 = 0x8D46_1F0B_A3C7_9E52;
const DOMAIN_FOREST: u64 = 0x246A_B813_5C90_DF77;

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

/// Mean surface height and hill amplitude (world-y). The surface stays in
/// roughly [98, 178]; the default 250-cell viewport sees sky, hills, and
/// shallow ground at once.
const SURFACE_BASE: f64 = 138.0;
const HILL_AMP: f64 = 34.0;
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
const OUTCROP_ABOVE: i32 = 5;
const OUTCROP_WAVELENGTH: f64 = 23.0;
/// ~24 % of the near-surface band (measured) — rocky patches, not rock everywhere.
const OUTCROP_THRESHOLD: f64 = 0.66;

/// Caves: noise-threshold air pockets carved into the underground, kept
/// `CAVE_CEILING` below the surface and never below `CAVE_FLOOR`.
///
/// The ceiling must exceed the deepest sand layer (`SAND_BASE + SAND_AMP`
/// = 17): sand is active and falls into any air beneath it, so a cave carved
/// inside the sand layer would collapse the whole surface column above it on
/// the first sim tick. Carving only in the rock strata below keeps caves
/// stable (rock is inert) and makes them a discovery for digging.
const CAVE_CEILING: i32 = 20;
const CAVE_FLOOR: i32 = 24;
const CAVE_WAVELENGTH: f64 = 33.0;
/// ~21 % of the cave band (measured) — connected systems, not swiss cheese.
const CAVE_THRESHOLD: f64 = 0.66;

/// Trees: trunk height, canopy radius, and the column-roll rules. A tree
/// stands where its column roll is below the local forest density *and* is a
/// local minimum within ±`TREE_WINDOW` columns — which forces trunk spacing
/// of at least 3 cells without any global state, keeping placement identical
/// no matter which chunk generates a given column.
const TREE_WINDOW: i32 = 2;
const TREE_TRUNK_MIN: i32 = 4;
const TREE_TRUNK_MAX: i32 = 7;
const TREE_CANOPY_MIN: i32 = 2;
const TREE_CANOPY_MAX: i32 = 3;
/// Forest density = base + amp * noise: patchy groves from ~2 % to ~13 % of
/// columns, modulated on a ~97-cell wavelength.
const TREE_DENSITY_BASE: f64 = 0.02;
const TREE_DENSITY_AMP: f64 = 0.11;
const TREE_DENSITY_WAVELENGTH: f64 = 97.0;
/// Trees need dry land: surface at least this far above the water table.
const TREE_DRY_MARGIN: i32 = 2;
/// ...and gentle ground: |h(x+1) − h(x−1)| at most this many cells.
const TREE_SLOPE_MAX: i32 = 3;
/// Canopy margin: trunks/canopies reach this far beyond a chunk's columns.
const TREE_MARGIN: i32 = 4;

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
pub fn is_outcrop(wx: i32, wy: i32, h: i32, seed: u64) -> bool {
    if wy < h - OUTCROP_BELOW || wy > h + OUTCROP_ABOVE {
        return false;
    }
    fbm_2d(
        wx as f64 / OUTCROP_WAVELENGTH,
        wy as f64 / OUTCROP_WAVELENGTH,
        mix64(seed ^ DOMAIN_OUTCROP),
        2,
    ) > OUTCROP_THRESHOLD
}

/// Whether (`wx`, `wy`) is carved cave: a noise-threshold air pocket that
/// stays `CAVE_CEILING` below the surface and above `CAVE_FLOOR`.
pub fn is_cave(wx: i32, wy: i32, h: i32, seed: u64) -> bool {
    if wy > h - CAVE_CEILING || wy < CAVE_FLOOR {
        return false;
    }
    fbm_2d(
        wx as f64 / CAVE_WAVELENGTH,
        wy as f64 / CAVE_WAVELENGTH,
        mix64(seed ^ DOMAIN_CAVE),
        2,
    ) > CAVE_THRESHOLD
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

/// Subtle horizontal strata banding on rock, so dug cliffs show layers.
/// Pure function of world-y — deterministic and stable across regeneration.
fn apply_strata(p: &mut Partical, wy: i32) {
    const BAND_FACTORS: [f32; 3] = [0.86, 1.0, 1.14];
    // rem_euclid: `%` keeps the dividend's sign, which would index out of
    // bounds for negative world-y.
    let f = BAND_FACTORS[wy.div_euclid(9).rem_euclid(3) as usize];
    for c in p.color.iter_mut() {
        *c = (*c as f32 * f).round().clamp(0.0, 255.0) as u8;
    }
}

/// Element type of the cell at (`wx`, `wy`) for surface height `h` and sand
/// thickness `sand_d`, before trees are overlaid.
fn cell_type(wx: i32, wy: i32, h: i32, sand_d: i32, seed: u64) -> ParticalType {
    // Outcrops first: rock patches at/above the surface win over everything.
    if is_outcrop(wx, wy, h, seed) {
        return ParticalType::Rock;
    }
    if wy <= h {
        // Caves carve air pockets into the underground.
        if is_cave(wx, wy, h, seed) {
            return ParticalType::Air;
        }
        if h - wy < sand_d {
            ParticalType::Sand
        } else {
            ParticalType::Rock
        }
    } else if wy <= WATER_LEVEL {
        // Basin air below the water table floods — lakes and pools.
        ParticalType::Water
    } else {
        ParticalType::Air
    }
}

/// Write Wood at (`wx`, `wy`) if the cell lies inside the chunk and is
/// currently Air (or already Wood). Solid terrain and water are left alone,
/// so trees never displace ground and overlapping canopies agree.
fn set_tree_cell(
    chunk: &mut Chunk,
    base_x: i32,
    base_y: i32,
    wx: i32,
    wy: i32,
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
        chunk.set_cell(idx, Partical::new_with_rng(ParticalType::Wood, rng));
    }
}

// ---------------------------------------------------------------------------
// Chunk + region generation
// ---------------------------------------------------------------------------

/// Fill a freshly-created (all-Air) `chunk` with procedural terrain for chunk
/// coordinates `(cx, cy)`.
///
/// Pure function of (`seed`, `cx`, `cy`): regenerating the same chunk yields
/// bit-identical cells (colour jitter draws from a ChaCha8 stream seeded by
/// the chunk coordinate, never the thread rng). Trees whose trunks stand
/// outside the chunk but whose canopies reach into it are drawn clipped, so
/// chunk seams are invisible.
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

    // 1. Terrain fill: sand over rock, air above the surface, water in basins
    //    below the water table, outcrops and caves overriding.
    for ly in 0..CHUNK_SIZE {
        let wy = base_y + ly as i32;
        for lx in 0..CHUNK_SIZE {
            let wx = base_x + lx as i32;
            let p_type = cell_type(wx, wy, surf[col(wx)], sand[col(wx)], seed);
            if p_type != ParticalType::Air {
                let mut p = Partical::new_with_rng(p_type, &mut rng);
                if p.partical_type == ParticalType::Rock {
                    apply_strata(&mut p, wy);
                }
                chunk.set_cell(cell_index(lx as usize, ly as usize), p);
            }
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
                set_tree_cell(chunk, base_x, base_y, tree.x, ty, &mut rng);
            }
            let r = tree.canopy_r;
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx * dx + dy * dy <= r * r + 1 {
                        set_tree_cell(chunk, base_x, base_y, tree.x + dx, top + dy, &mut rng);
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
                    // cell_type), so only count cave cells that stay carved.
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
