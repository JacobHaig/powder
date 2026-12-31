use std::collections::HashMap;

use rand::rngs::ChaCha8Rng;
use rand::{RngExt, SeedableRng};
use rayon::prelude::*;

use crate::chunk::{cell_index, Chunk, ACTIVE_WORDS, CHUNK_SIZE};
use crate::map::{Partical, ParticalType};
use crate::world::World;

const MAX_VELOCITY: f32 = 20.0;

// ---------------------------------------------------------------------------
// Deterministic RNG streams
// ---------------------------------------------------------------------------

/// splitmix64 finalizer — mixes a 64-bit input into a well-distributed output.
/// Used to fold world seed / chunk coords / tick into stream seeds.
fn mix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Seed for a chunk's RNG stream during `tick`:
/// `world_seed ⊕ hash(chunk_coord) ⊕ tick`, mixed.
///
/// Every (chunk, tick) pair gets an independent, reproducible ChaCha8 stream,
/// so rayon-parallel chunk simulation is deterministic regardless of worker
/// scheduling: a chunk's randomness depends only on the world seed, its own
/// coordinate, and the tick — never on which worker runs it or in what order.
fn chunk_stream_seed(world_seed: u64, coord: (i32, i32), tick: u64) -> u64 {
    let packed = (coord.0 as u32 as u64) | ((coord.1 as u32 as u64) << 32);
    mix64(world_seed ^ mix64(packed) ^ mix64(tick))
}

// ---------------------------------------------------------------------------
// Bresenham line — integer only, no floating point
// ---------------------------------------------------------------------------

/// Zero-allocation Bresenham line iterator.
///
/// Yields every cell on the integer line from `(x0, y0)` to `(x1, y1)` inclusive.
/// Used on the hot path so moving particles no longer allocate a `Vec` per tick.
struct LineIter {
    x: i32,
    y: i32,
    x1: i32,
    y1: i32,
    dx: i32,
    dy: i32,
    sx: i32,
    sy: i32,
    err: i32,
    done: bool,
}

fn line_iter(x0: i32, y0: i32, x1: i32, y1: i32) -> LineIter {
    let dx = (x1 - x0).abs();
    let dy = (y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };

    LineIter {
        x: x0,
        y: y0,
        x1,
        y1,
        dx,
        dy,
        sx,
        sy,
        err: dx - dy,
        done: false,
    }
}

impl Iterator for LineIter {
    type Item = (i32, i32);

    #[inline]
    fn next(&mut self) -> Option<(i32, i32)> {
        if self.done {
            return None;
        }
        let pt = (self.x, self.y);
        if self.x == self.x1 && self.y == self.y1 {
            self.done = true;
        } else {
            let e2 = 2 * self.err;
            if e2 > -self.dy {
                self.err -= self.dy;
                self.x += self.sx;
            }
            if e2 < self.dx {
                self.err += self.dx;
                self.y += self.sy;
            }
        }
        Some(pt)
    }
}

/// Collect the full integer line — kept for tests and any caller that wants a Vec.
#[allow(dead_code)]
fn line(x0: i32, y0: i32, x1: i32, y1: i32) -> Vec<(i32, i32)> {
    line_iter(x0, y0, x1, y1).collect()
}

// ---------------------------------------------------------------------------
// ChunkCtx — per-chunk simulation context for parallel passes
// ---------------------------------------------------------------------------

/// Simulation context for one chunk during a parallel pass.
///
/// Owns the chunk being processed; reads neighbors immutably from `others`.
/// Cross-chunk writes go into `outgoing` and are applied after the pass.
struct ChunkCtx<'a> {
    chunk: &'a mut Chunk,
    coord: (i32, i32),
    /// Idle chunks from other passes — safe to read concurrently.
    others: &'a HashMap<(i32, i32), Chunk>,
    /// Cross-chunk particle moves queued during simulation.
    outgoing: Vec<((i32, i32), u16, u16, Partical)>,
    /// Latest cross-chunk write per world cell this tick. Lets get_at observe
    /// pending outgoing writes so Bresenham steps across chunk boundaries see
    /// the moved particle rather than the stale Air in `others`.
    outgoing_view: HashMap<(i32, i32), Partical>,
    /// Per-(chunk, tick) deterministic RNG stream for this chunk's simulation
    /// this tick, seeded by [`chunk_stream_seed`]. All simulation randomness
    /// (velocity rolls, spread/explosion probabilities, colour jitter, particle
    /// lifetimes) draws from here — never from the global thread rng — so a
    /// seeded world replays identically no matter how rayon schedules chunks.
    rng: ChaCha8Rng,
}

impl<'a> ChunkCtx<'a> {
    fn chunk_of(wx: i32, wy: i32) -> ((i32, i32), u16, u16) {
        let cx = wx.div_euclid(CHUNK_SIZE as i32);
        let cy = wy.div_euclid(CHUNK_SIZE as i32);
        let lx = wx.rem_euclid(CHUNK_SIZE as i32) as u16;
        let ly = wy.rem_euclid(CHUNK_SIZE as i32) as u16;
        ((cx, cy), lx, ly)
    }

    fn get_at(&self, wx: i32, wy: i32) -> Option<&Partical> {
        if wy < 0 {
            return None; // world floor — treat as solid
        }
        let (coord, lx, ly) = Self::chunk_of(wx, wy);
        if coord == self.coord {
            self.chunk.get_at(lx, ly)
        } else {
            // Check pending cross-chunk writes first so Bresenham steps see
            // the particle's new position before outgoing is drained.
            if let Some(p) = self.outgoing_view.get(&(wx, wy)) {
                return Some(p);
            }
            self.others.get(&coord)?.get_at(lx, ly)
        }
    }

    fn get_mut_at(&mut self, wx: i32, wy: i32) -> Option<&mut Partical> {
        let (coord, lx, ly) = Self::chunk_of(wx, wy);
        if coord == self.coord {
            self.chunk.get_mut_at(lx, ly)
        } else {
            None // cross-chunk mutations go through set_at / outgoing
        }
    }

    fn is_available(&self, wx: i32, wy: i32) -> bool {
        self.get_at(wx, wy)
            .map(|p| p.partical_type == ParticalType::Air)
            .unwrap_or(false)
    }

    fn set_at(&mut self, wx: i32, wy: i32, p: Partical) {
        let (coord, lx, ly) = Self::chunk_of(wx, wy);
        if coord == self.coord {
            self.chunk.set_at(lx, ly, p);
        } else {
            self.outgoing_view.insert((wx, wy), p.clone());
            self.outgoing.push((coord, lx, ly, p));
        }
    }

    fn swap_checked(&mut self, wx1: i32, wy1: i32, wx2: i32, wy2: i32) -> Option<()> {
        let (c1, lx1, ly1) = Self::chunk_of(wx1, wy1);
        let (c2, lx2, ly2) = Self::chunk_of(wx2, wy2);

        // Fast path: both cells live in the chunk we own — swap in place with no
        // clones and no outgoing bookkeeping. This is the common case for
        // within-chunk moves on the hot path.
        if c1 == self.coord && c2 == self.coord {
            let i1 = cell_index(lx1 as usize, ly1 as usize);
            let i2 = cell_index(lx2 as usize, ly2 as usize);
            if i1 < self.chunk.cells.len() && i2 < self.chunk.cells.len() {
                // A swap exchanges contents, so each cell's active bit may flip.
                // Read both activities first, swap, then fix up the bits.
                let a1 = self.chunk.cells[i1].partical_type.is_active();
                let a2 = self.chunk.cells[i2].partical_type.is_active();
                self.chunk.cells.swap(i1, i2);
                if a1 != a2 {
                    self.chunk.set_active_bit(i1, a2);
                    self.chunk.set_active_bit(i2, a1);
                }
                return Some(());
            }
            return None;
        }

        // Cross-chunk: read both particles, queue the outgoing write, and mirror
        // the incoming particle into our own chunk.
        let p1 = self.get_at(wx1, wy1)?.clone();
        let p2 = self.get_at(wx2, wy2)?.clone();
        self.set_at(wx2, wy2, p1);
        self.set_at(wx1, wy1, p2);
        Some(())
    }
}

// ---------------------------------------------------------------------------
// apply_force — gravity + velocity clamp + Bresenham path
// ---------------------------------------------------------------------------

fn apply_force(ctx: &mut ChunkCtx, wx: i32, wy: i32) -> LineIter {
    const GRAVITY: f32 = 1.0;

    let p = ctx.get_mut_at(wx, wy).unwrap();
    p.velocity.vy -= GRAVITY;
    p.velocity.vy = p.velocity.vy.clamp(-MAX_VELOCITY, MAX_VELOCITY);
    p.velocity.vx = p.velocity.vx.clamp(-MAX_VELOCITY, MAX_VELOCITY);

    let dest_x = wx + p.velocity.vx as i32;
    let dest_y = wy + p.velocity.vy as i32;
    line_iter(wx, wy, dest_x, dest_y)
}

// ---------------------------------------------------------------------------
// Particle simulators
// ---------------------------------------------------------------------------

fn simulate_sand(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    let is_occupied_down = !ctx.is_available(wx, wy - 1);
    let is_occupied_down_left = !ctx.is_available(wx - 1, wy - 1);
    let is_occupied_down_right = !ctx.is_available(wx + 1, wy - 1);

    {
        // Direct cell access (the cell is always in the chunk we own): borrows
        // `ctx.chunk` only, so `ctx.rng` draws below stay disjoint borrows.
        let (coord, lx, ly) = ChunkCtx::chunk_of(wx, wy);
        debug_assert_eq!(coord, ctx.coord);
        let idx = lx as usize + ly as usize * CHUNK_SIZE;
        let p = &mut ctx.chunk.cells[idx];
        if is_occupied_down {
            p.velocity.vy = 0.0;
            match (is_occupied_down_left, is_occupied_down_right) {
                (true, false) => {
                    p.velocity.vx += 1.0 * ctx.rng.random_range(1..=3) as f32;
                }
                (false, true) => {
                    p.velocity.vx += -1.0 * ctx.rng.random_range(1..=3) as f32;
                }
                (false, false) => {
                    if ctx.rng.random_bool(0.5) {
                        p.velocity.vx += 1.0;
                    } else {
                        p.velocity.vx += -1.0;
                    }
                }
                (true, true) => {
                    p.velocity.vx = 0.0;
                    p.velocity.vy = 0.0;
                    return;
                }
            }
        }
    }

    let mut path = apply_force(ctx, wx, wy);
    let mut prev = match path.next() {
        Some(p) => p,
        None => return,
    };
    while let Some(cur) = path.next() {
        let (x1, y1) = prev;
        let (x2, y2) = cur;

        let p1_is_sand = ctx
            .get_at(x1, y1)
            .map(|p| p.partical_type == ParticalType::Sand)
            .unwrap_or(false);
        if !p1_is_sand {
            return;
        }

        let p2_is_air = ctx
            .get_at(x2, y2)
            .map(|p| p.partical_type == ParticalType::Air)
            .unwrap_or(false);
        if !p2_is_air {
            return;
        }

        if ctx.swap_checked(x1, y1, x2, y2).is_none() {
            return;
        }
        prev = cur;
    }
}

fn simulate_water(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    let is_occupied_down = !ctx.is_available(wx, wy - 1);
    let is_occupied_down_left = !ctx.is_available(wx - 1, wy - 1);
    let is_occupied_down_right = !ctx.is_available(wx + 1, wy - 1);
    let is_occupied_left = !ctx.is_available(wx - 1, wy);
    let is_occupied_right = !ctx.is_available(wx + 1, wy);

    {
        // Direct cell access (the cell is always in the chunk we own): borrows
        // `ctx.chunk` only, so `ctx.rng` draws below stay disjoint borrows.
        let (coord, lx, ly) = ChunkCtx::chunk_of(wx, wy);
        debug_assert_eq!(coord, ctx.coord);
        let idx = lx as usize + ly as usize * CHUNK_SIZE;
        let p = &mut ctx.chunk.cells[idx];
        if is_occupied_down {
            p.velocity.vy = 0.0;
            match (
                is_occupied_left,
                is_occupied_down_left,
                is_occupied_down_right,
                is_occupied_right,
            ) {
                (false, true, true, false) => {
                    if p.velocity.vx == 0.0 {
                        if ctx.rng.random_bool(0.5) {
                            p.velocity.vx += 1.0;
                        } else {
                            p.velocity.vx += -1.0;
                        }
                    }
                }
                (false, true, true, true) => {
                    p.velocity.vx += -1.0 * ctx.rng.random_range(1..=2) as f32;
                }
                (true, true, true, false) => {
                    p.velocity.vx += 1.0 * ctx.rng.random_range(1..=2) as f32;
                }
                (_, false, false, _) => {
                    if ctx.rng.random_bool(0.5) {
                        p.velocity.vx += 1.0;
                    } else {
                        p.velocity.vx += -1.0;
                    }
                }
                (_, true, false, _) => {
                    p.velocity.vx = 1.0 * ctx.rng.random_range(1..=2) as f32;
                }
                (_, false, true, _) => {
                    p.velocity.vx = -1.0 * ctx.rng.random_range(1..=2) as f32;
                }
                (true, true, true, true) => {
                    p.velocity.vx = 0.0;
                    p.velocity.vy = 0.0;
                    return;
                }
            }
        }
    }

    let mut path = apply_force(ctx, wx, wy);
    let mut prev = match path.next() {
        Some(p) => p,
        None => return,
    };
    while let Some(cur) = path.next() {
        let (x1, y1) = prev;
        let (x2, y2) = cur;

        let p1_is_water = ctx
            .get_at(x1, y1)
            .map(|p| p.partical_type == ParticalType::Water)
            .unwrap_or(false);
        if !p1_is_water {
            return;
        }

        let p2_is_air = ctx
            .get_at(x2, y2)
            .map(|p| p.partical_type == ParticalType::Air)
            .unwrap_or(false);
        if !p2_is_air {
            return;
        }

        if ctx.swap_checked(x1, y1, x2, y2).is_none() {
            return;
        }
        prev = cur;
    }
}

/// Decay a Fire/Smoke particle's lifetime by one. Returns `true` if the
/// particle expired this tick (its cell was turned into Air).
///
/// The particle is always in the chunk we own (the simulators only run on
/// own-chunk cells), so expiry clears that cell's bit in the chunk's active
/// bitmap — this is what lets a chunk whose last fire/smoke died become
/// skip-able.
fn decay_lifetime(ctx: &mut ChunkCtx, wx: i32, wy: i32) -> bool {
    let (coord, lx, ly) = ChunkCtx::chunk_of(wx, wy);
    debug_assert_eq!(coord, ctx.coord);
    let idx = lx as usize + ly as usize * CHUNK_SIZE;
    let died = {
        let p = &mut ctx.chunk.cells[idx];
        if p.lifetime == 0 {
            true
        } else {
            p.lifetime -= 1;
            p.lifetime == 0
        }
    };
    if died {
        // set_cell keeps the active bitmap in sync (Fire/Smoke -> Air clears the bit).
        let air = Partical::new_with_rng(ParticalType::Air, &mut ctx.rng);
        ctx.chunk.set_cell(idx, air);
    }
    died
}

fn simulate_smoke(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    // 1. Lifetime decay
    if decay_lifetime(ctx, wx, wy) {
        return;
    }

    // 2. Colour fade toward white
    if let Some(p) = ctx.get_mut_at(wx, wy) {
        p.color = [
            p.color[0].saturating_add(1),
            p.color[1].saturating_add(1),
            p.color[2].saturating_add(1),
        ];
    }

    // 3. Rise: try above, then diagonals, then sideways
    let above = (wx, wy + 1);
    let diags = if ctx.rng.random_bool(0.5) {
        [(wx - 1, wy + 1), (wx + 1, wy + 1)]
    } else {
        [(wx + 1, wy + 1), (wx - 1, wy + 1)]
    };

    if ctx.is_available(above.0, above.1) {
        ctx.swap_checked(wx, wy, above.0, above.1);
        return;
    }
    for (dx, dy) in diags {
        if ctx.is_available(dx, dy) {
            ctx.swap_checked(wx, wy, dx, dy);
            return;
        }
    }
    if ctx.rng.random_bool(0.3) {
        let side = if ctx.rng.random_bool(0.5) {
            wx - 1
        } else {
            wx + 1
        };
        if ctx.is_available(side, wy) {
            ctx.swap_checked(wx, wy, side, wy);
        }
    }
}

fn simulate_fire(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    // 0. Water extinguishes fire: any 4-neighbour Water snuffs this cell into
    //    Air and leaves one smoke puff above it (if that cell is Air). Water
    //    itself is unaffected — this is the firefighting counter-play the
    //    KeepAlive/Contain goals build on.
    let water_adjacent = [(wx, wy + 1), (wx, wy - 1), (wx - 1, wy), (wx + 1, wy)]
        .into_iter()
        .any(|(nx, ny)| {
            ctx.get_at(nx, ny)
                .map(|n| n.partical_type == ParticalType::Water)
                .unwrap_or(false)
        });
    if water_adjacent {
        let air = Partical::new_with_rng(ParticalType::Air, &mut ctx.rng);
        ctx.set_at(wx, wy, air);
        let above_is_air = ctx
            .get_at(wx, wy + 1)
            .map(|a| a.partical_type == ParticalType::Air)
            .unwrap_or(false);
        if above_is_air {
            let mut smoke = Partical::new_with_rng(ParticalType::Smoke, &mut ctx.rng);
            smoke.is_updated = true; // prevent double-simulation on birth tick
            ctx.set_at(wx, wy + 1, smoke);
        }
        return;
    }

    // 1. Lifetime decay
    if decay_lifetime(ctx, wx, wy) {
        return;
    }

    // 2. Spread to adjacent wood — 2% chance per neighbour
    for (nx, ny) in [(wx, wy + 1), (wx, wy - 1), (wx - 1, wy), (wx + 1, wy)] {
        let is_wood = ctx
            .get_at(nx, ny)
            .map(|n| n.partical_type == ParticalType::Wood)
            .unwrap_or(false);
        if is_wood && ctx.rng.random_bool(0.02) {
            let fire = Partical::new_with_rng(ParticalType::Fire, &mut ctx.rng);
            ctx.set_at(nx, ny, fire);
        }
    }

    // 3. Produce smoke above — 15% chance
    let above_is_air = ctx
        .get_at(wx, wy + 1)
        .map(|a| a.partical_type == ParticalType::Air)
        .unwrap_or(false);
    if above_is_air && ctx.rng.random_bool(0.15) {
        let mut smoke = Partical::new_with_rng(ParticalType::Smoke, &mut ctx.rng);
        smoke.is_updated = true; // prevent double-simulation on birth tick
        ctx.set_at(wx, wy + 1, smoke);
    }

    // 4. Colour flicker (drawn before the mutable borrow of the cell)
    let flicker_r = ctx.rng.random_range(-20i8..20);
    let flicker_g = ctx.rng.random_range(-20i8..20);
    if let Some(p) = ctx.get_mut_at(wx, wy) {
        p.color = [
            (226u8).saturating_add_signed(flicker_r),
            (88u8).saturating_add_signed(flicker_g),
            34,
        ];
    }
}

// ---------------------------------------------------------------------------
// simulate_chunk — run one chunk's cells, return cross-chunk outgoing moves
// ---------------------------------------------------------------------------

fn simulate_chunk(
    chunk: &mut Chunk,
    coord: (i32, i32),
    others: &HashMap<(i32, i32), Chunk>,
    world_seed: u64,
    tick: u64,
) -> Vec<((i32, i32), u16, u16, Partical)> {
    // Dirty-chunk skip: a chunk with no Sand/Water/Fire/Smoke has nothing for
    // the simulators to act on (Air/Rock/Wood are inert), so we can return
    // without scanning its 1024 cells. This is what keeps empty world space
    // nearly free to simulate.
    if !chunk.has_active() {
        return Vec::new();
    }

    let mut ctx = ChunkCtx {
        chunk,
        coord,
        others,
        outgoing: Vec::new(),
        outgoing_view: HashMap::new(),
        rng: ChaCha8Rng::seed_from_u64(chunk_stream_seed(world_seed, coord, tick)),
    };

    // Visit only the active cells (the set bits of the bitmap) in index order,
    // instead of all CHUNK_SIZE*CHUNK_SIZE cells. `remaining` holds the bits of
    // the current word not yet processed. Simulation can set new bits (a particle
    // moving onto a formerly inert cell), so after each simulation we merge in the
    // newly-set bits *above* the current position; bits below it have already been
    // passed and are deliberately not revisited. That reproduces the old full-cell
    // sweep exactly: a particle that lands on an already-passed cell is not
    // re-simulated this tick, and one that lands on a not-yet-reached cell is.
    let base_x = coord.0 * CHUNK_SIZE as i32;
    let base_y = coord.1 * CHUNK_SIZE as i32;

    for word in 0..ACTIVE_WORDS {
        let mut remaining = ctx.chunk.active[word];
        while remaining != 0 {
            let bit = remaining.trailing_zeros() as usize;
            let idx = word * 64 + bit;
            remaining &= remaining - 1; // retire this bit

            if ctx.chunk.cells[idx].is_updated {
                continue;
            }
            ctx.chunk.cells[idx].is_updated = true;

            let wx = base_x + (idx % CHUNK_SIZE) as i32;
            let wy = base_y + (idx / CHUNK_SIZE) as i32;

            let ptype = ctx.chunk.cells[idx].partical_type.clone();
            match ptype {
                ParticalType::Air | ParticalType::Rock | ParticalType::Wood => {}
                ParticalType::Sand => simulate_sand(&mut ctx, wx, wy),
                ParticalType::Water => simulate_water(&mut ctx, wx, wy),
                ParticalType::Fire => simulate_fire(&mut ctx, wx, wy),
                ParticalType::Smoke => simulate_smoke(&mut ctx, wx, wy),
            }

            // Pick up bits set above the current position during the simulation.
            if bit < 63 {
                remaining |= ctx.chunk.active[word] & (!0u64 << (bit + 1));
            }
        }
    }

    ctx.outgoing
}

// ---------------------------------------------------------------------------
// update — 4-pass checkerboard rayon parallelism
// ---------------------------------------------------------------------------

/// Advance the world by exactly one simulation tick.
///
/// # Tick semantics
///
/// One call to `update` is one tick. The tick is a 4-pass checkerboard: chunks
/// are split into four parity classes and each class is simulated in its own
/// pass with rayon, so same-pass chunks (never king's-adjacent, and therefore
/// never able to interact within `MAX_VELOCITY < CHUNK_SIZE` cells) run in
/// parallel while the other three classes sit idle and serve as read-only
/// neighbours. Cross-chunk moves are queued during a pass and applied
/// deterministically after it. The `is_updated` flag guarantees a particle is
/// simulated at most once per tick, so there are no double-updates. Callers
/// (e.g. a fixed-timestep accumulator) should call `update` once per tick.
///
/// # Determinism bounds
///
/// * **Cross-chunk move application is deterministic.** The per-pass chunk list
///   is sorted by coord before the parallel sweep and `par_iter_mut` collects in
///   input order, so outgoing moves are applied in a stable order given the same
///   move set — independent of HashMap iteration order or rayon scheduling.
/// * **Particle behaviour is seeded and reproducible.** Every chunk draws its
///   simulation randomness from a per-(chunk, tick) `ChaCha8Rng` stream seeded
///   by `world_seed ⊕ hash(chunk_coord) ⊕ tick` (see [`chunk_stream_seed`]),
///   and cell iteration order within a chunk is fixed by the active bitmap.
///   So a world created with [`World::with_seed`] and given the same spawn
///   script replays identically, regardless of rayon scheduling. Verify with
///   [`World::hash_deterministic`]; the replay test in this module's tests
///   guards it.
///
/// Each call increments [`World::tick`], which is mixed into every chunk's
/// stream seed — the same (chunk, tick) pair always gets the same stream.
///
/// # Performance notes
///
/// Chunks with no active particle (see [`ParticalType::is_active`]) are skipped
/// entirely (dirty-chunk skip), and simulation visits only the active cells of a
/// chunk via its bitmap rather than all `CHUNK_SIZE²` cells. The end-of-tick
/// `is_updated` reset only visits chunks marked `touched` this tick.
pub fn update(world: &mut World) {
    // Advance the tick counter *before* the passes: it is mixed into every
    // chunk's per-tick RNG stream seed, so each tick gets a fresh stream.
    world.tick = world.tick.wrapping_add(1);
    let world_seed = world.seed;
    let tick = world.tick;

    // Chunks whose `is_updated` flags may have been set this tick set their
    // `touched` flag: those that actually simulated, plus those that received a
    // cross-chunk incoming particle carrying `is_updated = true`. Only touched
    // chunks are visited by the end-of-tick reset, so empty regions never pay for
    // a reset sweep. Marking is a single bool store per chunk, so the bookkeeping
    // stays O(1) even when thousands of particles cross chunk boundaries.

    for pass in 0..4u8 {
        let pass_col = (pass & 1) as i32;
        let pass_row = (pass >> 1) as i32;

        // Take ownership of all chunks so we can split without borrow issues.
        let all_chunks = std::mem::take(&mut world.chunks);

        // Partition into current-pass chunks and idle chunks.
        let mut others: HashMap<(i32, i32), Chunk> = HashMap::new();
        let mut pass_vec: Vec<((i32, i32), Chunk)> = Vec::new();

        for (coord, chunk) in all_chunks {
            if coord.0.rem_euclid(2) == pass_col && coord.1.rem_euclid(2) == pass_row {
                pass_vec.push((coord, chunk));
            } else {
                others.insert(coord, chunk);
            }
        }

        // Deterministic drain order: `par_iter_mut` collects results in input
        // order, and the outgoing moves are applied in that order below. Sorting
        // the pass list by chunk coord makes that application order depend only on
        // the move set, not on HashMap iteration order. (Chunk simulation itself is
        // order-independent — same-pass chunks are never king's-adjacent — so this
        // only firms up cross-chunk move application, it does not change physics.)
        pass_vec.sort_by_key(|(coord, _)| *coord);

        // Parallel: each pass chunk simulates independently, reads idle chunks.
        // Inert chunks are skipped inside simulate_chunk; chunks that really
        // simulate set their `touched` flag so the reset below visits them.
        let results: Vec<((i32, i32), Vec<((i32, i32), u16, u16, Partical)>)> = pass_vec
            .par_iter_mut()
            .map(|(coord, chunk)| {
                let outgoing = if chunk.has_active() {
                    chunk.touched = true;
                    simulate_chunk(chunk, *coord, &others, world_seed, tick)
                } else {
                    Vec::new()
                };
                (*coord, outgoing)
            })
            .collect();

        // Merge pass chunks back into others.
        for (coord, chunk) in pass_vec {
            others.insert(coord, chunk);
        }

        // Apply cross-chunk moves. Only write to Air cells to avoid particle duplication.
        for (target, lx, ly, p) in results.into_iter().flat_map(|(_, outgoing)| outgoing) {
            if let Some(chunk) = others.get_mut(&target) {
                let is_air = chunk
                    .get_at(lx, ly)
                    .map(|c| c.partical_type == ParticalType::Air)
                    .unwrap_or(false);
                if is_air {
                    // An incoming particle that was already simulated carries
                    // is_updated = true; its new cell must be reset at end of tick,
                    // so mark the target chunk even if it did not simulate itself.
                    if p.is_updated {
                        chunk.touched = true;
                    }
                    chunk.incoming.push((lx, ly, p));
                }
            }
        }

        for chunk in others.values_mut() {
            for (lx, ly, p) in chunk.incoming.drain(..) {
                // Keep the active bitmap in sync for arriving particles. We touch
                // `cells` and `active` directly (disjoint from the `incoming` borrow
                // held by `drain`) instead of calling `set_cell`.
                let idx = cell_index(lx as usize, ly as usize);
                let was_active = chunk.cells[idx].partical_type.is_active();
                let now_active = p.partical_type.is_active();
                chunk.cells[idx] = p;
                if now_active != was_active {
                    let (word, bit) = (idx / 64, idx % 64);
                    if now_active {
                        chunk.active[word] |= 1u64 << bit;
                    } else {
                        chunk.active[word] &= !(1u64 << bit);
                    }
                }
            }
        }

        world.chunks = others;
    }

    // Reset is_updated flags for the next tick — only for chunks we touched.
    for chunk in world.chunks.values_mut() {
        if chunk.touched {
            for p in chunk.cells.iter_mut() {
                p.is_updated = false;
            }
            chunk.touched = false;
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn fire_with_lifetime_1_becomes_air_after_update() {
    use crate::chunk::{Chunk, CHUNK_SIZE};
    use crate::map::{Partical, ParticalType};
    use crate::world::World;

    let mut world = World::new();
    // Clean in-memory chunks: a unit test must never pull world/chunks/ from
    // disk, or particles a prior game run left there leak in and break it.
    world.chunks.insert((0, 0), Chunk::new_empty());
    world.chunks.insert((0, 1), Chunk::new_empty()); // fire may try to spawn smoke above

    let wx = (CHUNK_SIZE / 2) as i32;
    let wy = (CHUNK_SIZE / 2) as i32;

    let mut fire = Partical::new(ParticalType::Fire);
    fire.lifetime = 1;
    world.set_at(wx, wy, fire);

    update(&mut world);

    let result = world.get_at(wx, wy).unwrap();
    assert_eq!(result.partical_type, ParticalType::Air);
}

#[test]
fn smoke_with_lifetime_1_becomes_air_after_update() {
    use crate::chunk::{Chunk, CHUNK_SIZE};
    use crate::map::{Partical, ParticalType};
    use crate::world::World;

    let mut world = World::new();
    // Clean in-memory chunks: a unit test must never pull world/chunks/ from
    // disk, or particles a prior game run left there leak in and break it.
    world.chunks.insert((0, 0), Chunk::new_empty());
    world.chunks.insert((0, 1), Chunk::new_empty()); // smoke may try to rise into this chunk

    let wx = (CHUNK_SIZE / 2) as i32;
    let wy = (CHUNK_SIZE / 2) as i32;

    let mut smoke = Partical::new(ParticalType::Smoke);
    smoke.lifetime = 1;
    world.set_at(wx, wy, smoke);

    update(&mut world);

    let result = world.get_at(wx, wy).unwrap();
    assert_eq!(result.partical_type, ParticalType::Air);
}

#[test]
fn velocity_is_clamped_by_apply_force() {
    use crate::chunk::{Chunk, CHUNK_SIZE};
    use crate::map::{Partical, ParticalType};
    use std::collections::HashMap;

    let mut chunk = Chunk::new_empty();
    let others: HashMap<(i32, i32), Chunk> = HashMap::new();

    let lx = (CHUNK_SIZE / 2) as u16;
    let ly = (CHUNK_SIZE / 2) as u16;
    let wx = lx as i32;
    let wy = ly as i32;

    let mut p = Partical::new(ParticalType::Sand);
    p.velocity.vx = 9999.0;
    p.velocity.vy = 9999.0;
    chunk.set_at(lx, ly, p);

    let mut ctx = ChunkCtx {
        chunk: &mut chunk,
        coord: (0, 0),
        others: &others,
        outgoing: Vec::new(),
        outgoing_view: HashMap::new(),
        rng: ChaCha8Rng::seed_from_u64(0xBEEF),
    };

    let path = apply_force(&mut ctx, wx, wy);

    let last = path.last().unwrap();
    let dx = (last.0 - wx).abs();
    let dy = (last.1 - wy).abs();
    assert!(dx <= MAX_VELOCITY as i32, "vx not clamped: dx={}", dx);
    assert!(dy <= MAX_VELOCITY as i32, "vy not clamped: dy={}", dy);
}

#[test]
fn line_test_vertical_down() {
    let test = line(0, 1, 0, -5);
    let exp = vec![(0, 1), (0, 0), (0, -1), (0, -2), (0, -3), (0, -4), (0, -5)];
    assert_eq!(test, exp);
}

#[test]
fn line_test_vertical_up() {
    let test = line(0, -1, 0, 3);
    let exp = vec![(0, -1), (0, 0), (0, 1), (0, 2), (0, 3)];
    assert_eq!(test, exp);
}

#[test]
fn line_test_right_up() {
    let test = line(0, -1, 2, 3);
    let exp = vec![(0, -1), (0, 0), (1, 1), (1, 2), (2, 3)];
    assert_eq!(test, exp);
}

#[test]
fn line_test_left_down() {
    let test = line(0, -1, -5, -3);
    let exp = vec![(0, -1), (-1, -1), (-2, -2), (-3, -2), (-4, -3), (-5, -3)];
    assert_eq!(test, exp);
}

// ---------------------------------------------------------------------------
// Correctness tests for the dirty-chunk / active-count machinery
// ---------------------------------------------------------------------------

/// Total count of `Sand` + `Water` cells anywhere in the world. These types never
/// expire, so the count is a conservation invariant under simulation.
#[cfg(test)]
fn count_sand_water(world: &World) -> usize {
    world
        .chunks
        .values()
        .flat_map(|c| c.cells.iter())
        .filter(|p| p.partical_type == ParticalType::Sand || p.partical_type == ParticalType::Water)
        .count()
}

/// The incremental active bitmap must always match a full recount of the grid.
/// Catches any write site that forgets to update the bitmap (which would make
/// the dirty-chunk skip freeze particles or strand active cells).
#[test]
fn active_bitmap_stays_in_sync_with_grid() {
    let mut world = World::new();
    let mut rng = BenchRng::new(0xC0FFEE);

    for cx in 0..6i32 {
        for cy in 0..6i32 {
            world.chunks.insert((cx, cy), Chunk::new_empty());
            let bx = cx * CHUNK_SIZE as i32;
            let by = cy * CHUNK_SIZE as i32;
            for ly in 0..8u16 {
                for lx in 0..CHUNK_SIZE as u16 {
                    let t = if ly < 4 {
                        ParticalType::Sand
                    } else {
                        ParticalType::Water
                    };
                    world.set_at(bx + lx as i32, by + ly as i32, Partical::new(t));
                }
            }
            for _ in 0..20 {
                let lx = rng.range(0, 31) as i32;
                let ly = rng.range(8, 31) as i32;
                let t = if rng.bool() {
                    ParticalType::Fire
                } else {
                    ParticalType::Smoke
                };
                let mut p = Partical::new(t);
                p.lifetime = 50;
                world.set_at(bx + lx, by + ly, p);
            }
        }
    }

    for tick in 0..30 {
        update(&mut world);
        for (coord, chunk) in &world.chunks {
            let mut expected = [0u64; ACTIVE_WORDS];
            for (idx, p) in chunk.cells.iter().enumerate() {
                if p.partical_type.is_active() {
                    expected[idx / 64] |= 1u64 << (idx % 64);
                }
            }
            assert_eq!(
                chunk.active, expected,
                "chunk {:?} active bitmap out of sync at tick {}",
                coord, tick
            );
        }
    }
}

/// Sand and water never expire, so churning them across chunk boundaries for many
/// ticks must not duplicate or lose them.
#[test]
fn sand_and_water_conserved_across_chunk_boundaries() {
    let mut world = World::new();

    for cx in 0..5i32 {
        for cy in 0..5i32 {
            world.chunks.insert((cx, cy), Chunk::new_empty());
            let bx = cx * CHUNK_SIZE as i32;
            let by = cy * CHUNK_SIZE as i32;
            // Sand pillars straddling the chunk's vertical middle.
            for lx in 14..18u16 {
                for ly in 0..CHUNK_SIZE as u16 {
                    world.set_at(
                        bx + lx as i32,
                        by + ly as i32,
                        Partical::new(ParticalType::Sand),
                    );
                }
            }
            // Water pools near the top of each chunk.
            for lx in 0..CHUNK_SIZE as u16 {
                for ly in 24..30u16 {
                    world.set_at(
                        bx + lx as i32,
                        by + ly as i32,
                        Partical::new(ParticalType::Water),
                    );
                }
            }
        }
    }

    let initial = count_sand_water(&world);
    assert!(initial > 1000, "expected a busy world, got {}", initial);

    for _ in 0..40 {
        update(&mut world);
    }

    let final_count = count_sand_water(&world);
    assert_eq!(
        initial, final_count,
        "sand+water count changed across boundary churn: {} -> {}",
        initial, final_count
    );
}

/// Positions of every Sand cell in the world.
#[cfg(test)]
fn sand_positions(world: &World) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    for (coord, chunk) in &world.chunks {
        for ly in 0..CHUNK_SIZE {
            for lx in 0..CHUNK_SIZE {
                if chunk.cells[lx + ly * CHUNK_SIZE].partical_type == ParticalType::Sand {
                    out.push((
                        coord.0 * CHUNK_SIZE as i32 + lx as i32,
                        coord.1 * CHUNK_SIZE as i32 + ly as i32,
                    ));
                }
            }
        }
    }
    out
}

/// A particle that crosses into an all-Air chunk (empty active bitmap, skipped by the
/// dirty-chunk optimisation) must register as active on arrival and be simulated
/// on subsequent ticks — it must not be stranded by the skip.
#[test]
fn particle_entering_empty_chunk_is_still_simulated() {
    let mut world = World::new();
    world.chunks.insert((0, 0), Chunk::new_empty());
    world.chunks.insert((1, 0), Chunk::new_empty());

    // Sand hugging the right edge of chunk (0,0) with rightward velocity so it
    // crosses into the all-Air chunk (1,0).
    let wx = CHUNK_SIZE as i32 - 1;
    let wy = 20;
    let mut sand = Partical::new(ParticalType::Sand);
    sand.velocity.vx = 8.0;
    world.set_at(wx, wy, sand);

    assert!(!world.chunks[&(1, 0)].has_active());

    // Tick 1: the sand crosses into (1,0), making that chunk active.
    update(&mut world);
    assert!(
        world.chunks[&(1, 0)].has_active(),
        "particle crossing into an empty chunk must mark it active"
    );

    let before = sand_positions(&world);
    assert_eq!(before.len(), 1, "exactly one sand after the crossing");

    // Further ticks: the sand now living in the formerly-empty chunk must keep
    // being simulated (fall under gravity), proving the dirty-skip did not
    // strand it.
    for _ in 0..8 {
        update(&mut world);
    }

    let after = sand_positions(&world);
    assert_eq!(
        after.len(),
        1,
        "exactly one sand survives (no loss/duplication)"
    );
    assert_ne!(
        before[0], after[0],
        "sand that entered an empty chunk must continue to be simulated (move), stuck at {:?}",
        after[0]
    );
}

// ---------------------------------------------------------------------------
// Water extinguishes fire (A2)
// ---------------------------------------------------------------------------

/// Fire with an adjacent Water cell is snuffed on the next tick: the fire
/// becomes Air and leaves one smoke puff above (that cell being Air).
#[test]
fn water_extinguishes_adjacent_fire() {
    use crate::chunk::CHUNK_SIZE;
    use crate::map::{Partical, ParticalType};
    use crate::world::World;

    let mut world = World::with_seed(7);
    world
        .chunks
        .insert((0, 0), crate::chunk::Chunk::new_empty());

    let wx = (CHUNK_SIZE / 2) as i32;
    let wy = (CHUNK_SIZE / 2) as i32;

    // Water at (wx-1, wy) ringed by Rock so it cannot flow away before the
    // fire (higher cell index, simulated after the water) checks its neighbours.
    world.set_at(wx - 1, wy, Partical::new(ParticalType::Water));
    for (rx, ry) in [
        (wx - 2, wy - 1),
        (wx - 2, wy),
        (wx - 1, wy - 1),
        (wx, wy - 1),
    ] {
        world.set_at(rx, ry, Partical::new(ParticalType::Rock));
    }
    world.set_at(wx, wy, Partical::new(ParticalType::Fire));

    update(&mut world);

    assert_eq!(
        world.get_at(wx, wy).unwrap().partical_type,
        ParticalType::Air,
        "fire adjacent to water must be extinguished"
    );
    assert_eq!(
        world.get_at(wx, wy + 1).unwrap().partical_type,
        ParticalType::Smoke,
        "extinguishing fire should leave one smoke puff above"
    );
    assert_eq!(
        world.get_at(wx - 1, wy).unwrap().partical_type,
        ParticalType::Water,
        "water itself must be unaffected"
    );
}

/// Same extinguish rule, but the cell above the fire is not Air (Rock): the
/// fire still becomes Air, and no smoke spawns.
#[test]
fn water_extinguishes_fire_with_blocked_above() {
    use crate::chunk::CHUNK_SIZE;
    use crate::map::{Partical, ParticalType};
    use crate::world::World;

    let mut world = World::with_seed(7);
    world
        .chunks
        .insert((0, 0), crate::chunk::Chunk::new_empty());

    let wx = (CHUNK_SIZE / 2) as i32;
    let wy = (CHUNK_SIZE / 2) as i32;

    world.set_at(wx - 1, wy, Partical::new(ParticalType::Water));
    for (rx, ry) in [
        (wx - 2, wy - 1),
        (wx - 2, wy),
        (wx - 1, wy - 1),
        (wx, wy - 1),
    ] {
        world.set_at(rx, ry, Partical::new(ParticalType::Rock));
    }
    world.set_at(wx, wy, Partical::new(ParticalType::Fire));
    world.set_at(wx, wy + 1, Partical::new(ParticalType::Rock)); // block the smoke puff

    update(&mut world);

    assert_eq!(
        world.get_at(wx, wy).unwrap().partical_type,
        ParticalType::Air
    );
    assert_eq!(
        world.get_at(wx, wy + 1).unwrap().partical_type,
        ParticalType::Rock,
        "blocked above: no smoke should spawn"
    );
}

// ---------------------------------------------------------------------------
// Determinism: seeded replay test
// ---------------------------------------------------------------------------

/// Paint a filled disc of `t` centred on (cx, cy) with radius r, via the
/// world's deterministic spawn stream. Fixed iteration order, fixed coords —
/// no input timing involved.
#[cfg(test)]
fn paint_disc(world: &mut World, cx: i32, cy: i32, r: i32, t: ParticalType) {
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r * r {
                world.spawn_at(cx + dx, cy + dy, t.clone());
            }
        }
    }
}

/// The Phase 1 determinism gate: two worlds with the same seed and the same
/// scripted paint must converge to identical state after N ticks.
///
/// The script is pure `set_at`/`spawn_at` at fixed coords (no input timing):
/// sand and water discs that fall and churn across chunk boundaries, a wood
/// column with fire on top (spread + expiry + smoke), and a water disc beside
/// the column (the extinguish interaction). Everything the sim draws from RNG
/// — velocities, spread rolls, lifetimes, colour jitter — comes from the seeded
/// per-(chunk, tick) streams, so the final [`World::hash_deterministic`] must
/// match exactly.
#[test]
fn seeded_replay_produces_identical_world_hash() {
    fn run(seed: u64) -> u64 {
        let mut world = World::with_seed(seed);
        // Fresh in-memory chunks only — never touch the on-disk world state.
        for cx in 0..3i32 {
            for cy in 0..3i32 {
                world
                    .chunks
                    .insert((cx, cy), crate::chunk::Chunk::new_empty());
            }
        }

        // Scripted paint (fixed coords, fixed order).
        paint_disc(&mut world, 20, 60, 6, ParticalType::Sand);
        paint_disc(&mut world, 70, 50, 8, ParticalType::Water);
        for y in 10..30 {
            world.spawn_at(50, y, ParticalType::Wood);
        }
        world.spawn_at(50, 31, ParticalType::Fire);
        world.spawn_at(51, 31, ParticalType::Fire);
        paint_disc(&mut world, 45, 20, 4, ParticalType::Water);

        for _ in 0..150 {
            update(&mut world);
        }
        world.hash_deterministic()
    }

    let a = run(0x5EED_C0FF_E00D_F00D);
    let b = run(0x5EED_C0FF_E00D_F00D);
    assert_eq!(
        a, b,
        "same seed + same paint script must produce an identical world hash"
    );

    // A different seed must diverge — catches a seed that silently fails to
    // reach the sim streams (e.g. a stream wired to a constant).
    let c = run(0x1234_5678_9ABC_DEF0);
    assert_ne!(
        a, c,
        "different seeds should diverge; a stream may not be seeded from the world"
    );
}

// ---------------------------------------------------------------------------
// Development benchmarks (not part of the normal test run)
//
//   cargo test --release --lib -- --ignored --nocapture
//
// These build synthetic worlds entirely in memory (ensure_chunk never writes
// to disk, and update_active_chunks is not called), so they leave no
// world/chunks/ artifacts behind.
// ---------------------------------------------------------------------------

/// Deterministic LCG for reproducible synthetic worlds.
#[cfg(test)]
struct BenchRng(u64);

#[cfg(test)]
impl BenchRng {
    fn new(seed: u64) -> Self {
        BenchRng(seed)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    fn range(&mut self, lo: u32, hi: u32) -> u32 {
        lo + ((self.next_u64() >> 33) % (hi - lo + 1) as u64) as u32
    }
    fn bool(&mut self) -> bool {
        self.next_u64() & 1 == 0
    }
}

/// Disable Windows power throttling for the current process so the benchmark is
/// not scheduled onto the PC's slow cores. Returns true if the OS accepted it.
///
/// With throttling on, this PC runs background programs on its slow cores and
/// skews benchmark numbers by 20-45%. `ProcessPowerThrottling` with
/// ControlMask=1 (control the ExecutionTime bit) and StateMask=0 (disable it)
/// turns throttling off for this process only. Each benchmark is launched as its
/// own `cargo test` process, so calling this at the start of a bench covers it.
#[cfg(windows)]
fn disable_power_throttling() -> bool {
    use std::ffi::c_void;

    #[repr(C)]
    struct ProcessPowerThrottlingState {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }

    // PROCESS_INFORMATION_CLASS::ProcessPowerThrottling
    const PROCESS_POWER_THROTTLING_STATE: u32 = 4;

    #[link(name = "kernel32")]
    extern "system" {
        fn SetProcessInformation(
            h_process: *mut c_void,
            process_information_class: u32,
            process_information: *mut c_void,
            process_information_size: u32,
        ) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
    }

    unsafe {
        let state = ProcessPowerThrottlingState {
            version: 1,
            control_mask: 1,
            state_mask: 0,
        };
        let ok = SetProcessInformation(
            GetCurrentProcess(),
            PROCESS_POWER_THROTTLING_STATE,
            std::ptr::addr_of!(state).cast::<c_void>().cast_mut(),
            std::mem::size_of::<ProcessPowerThrottlingState>() as u32,
        );
        ok != 0
    }
}

#[cfg(not(windows))]
fn disable_power_throttling() -> bool {
    true
}

/// Builds the synthetic busy-world benchmark world: a 16×13 grid of chunks
/// (208 total) carrying a sand floor, a water band, and scattered fire/smoke —
/// roughly 52k particles. Returns the world and the particle count. Chunks are
/// inserted directly (no disk access), so the world is fully deterministic.
#[cfg(test)]
fn build_busy_world() -> (World, usize) {
    const CHUNKS_X: i32 = 16;
    const CHUNKS_Y: i32 = 13;

    let mut world = World::new();
    let mut rng = BenchRng::new(0x5EED);
    let mut particle_count = 0usize;

    for cx in 0..CHUNKS_X {
        for cy in 0..CHUNKS_Y {
            world.chunks.insert((cx, cy), Chunk::new_empty());
            let base_x = cx * CHUNK_SIZE as i32;
            let base_y = cy * CHUNK_SIZE as i32;
            for ly in 0..4u16 {
                for lx in 0..CHUNK_SIZE as u16 {
                    world.set_at(
                        base_x + lx as i32,
                        base_y + ly as i32,
                        Partical::new(ParticalType::Sand),
                    );
                    particle_count += 1;
                }
            }
            for ly in 4..6u16 {
                for lx in 0..CHUNK_SIZE as u16 {
                    world.set_at(
                        base_x + lx as i32,
                        base_y + ly as i32,
                        Partical::new(ParticalType::Water),
                    );
                    particle_count += 1;
                }
            }
            for _ in 0..60 {
                let lx = rng.range(0, 31) as i32;
                let ly = rng.range(6, 31) as i32;
                let t = if rng.bool() {
                    ParticalType::Fire
                } else {
                    ParticalType::Smoke
                };
                let mut p = Partical::new(t);
                p.lifetime = 1000;
                world.set_at(base_x + lx, base_y + ly, p);
                particle_count += 1;
            }
        }
    }
    (world, particle_count)
}

/// Baseline replica of the pre-optimisation engine tick, used only by the
/// baseline benchmark for a same-machine, same-profile before/after figure.
///
/// It reproduces the original *structure*: a 4-pass checkerboard that scans
/// **all** cells of every chunk (no active-bitmap iteration), has **no**
/// dirty-chunk skip, and finishes with a **full** `is_updated` reset sweep over
/// every chunk. It deliberately reuses the current per-type simulators, so the
/// comparison isolates the structural changes (dirty skip, active-cell
/// iteration, touched-only reset) rather than the per-particle micro-optimisations.
#[cfg(test)]
fn baseline_simulate_chunk(
    chunk: &mut Chunk,
    coord: (i32, i32),
    others: &HashMap<(i32, i32), Chunk>,
) -> Vec<((i32, i32), u16, u16, Partical)> {
    let mut ctx = ChunkCtx {
        chunk,
        coord,
        others,
        outgoing: Vec::new(),
        outgoing_view: HashMap::new(),
        // Fixed seed: the baseline bench measures structure, not randomness;
        // a constant stream keeps its runs comparable.
        rng: ChaCha8Rng::seed_from_u64(0xBA5E11),
    };
    for ly in 0..CHUNK_SIZE {
        for lx in 0..CHUNK_SIZE {
            let wx = coord.0 * CHUNK_SIZE as i32 + lx as i32;
            let wy = coord.1 * CHUNK_SIZE as i32 + ly as i32;
            let idx = cell_index(lx, ly);
            let ptype = ctx.chunk.cells[idx].partical_type.clone();
            if ctx.chunk.cells[idx].is_updated {
                continue;
            }
            ctx.chunk.cells[idx].is_updated = true;
            match ptype {
                ParticalType::Air | ParticalType::Rock | ParticalType::Wood => {}
                ParticalType::Sand => simulate_sand(&mut ctx, wx, wy),
                ParticalType::Water => simulate_water(&mut ctx, wx, wy),
                ParticalType::Fire => simulate_fire(&mut ctx, wx, wy),
                ParticalType::Smoke => simulate_smoke(&mut ctx, wx, wy),
            }
        }
    }
    ctx.outgoing
}

/// See [`baseline_simulate_chunk`]. The full pre-optimisation tick structure.
#[cfg(test)]
fn baseline_update(world: &mut World) {
    for pass in 0..4u8 {
        let pass_col = (pass & 1) as i32;
        let pass_row = (pass >> 1) as i32;
        let all_chunks = std::mem::take(&mut world.chunks);
        let mut others: HashMap<(i32, i32), Chunk> = HashMap::new();
        let mut pass_vec: Vec<((i32, i32), Chunk)> = Vec::new();
        for (coord, chunk) in all_chunks {
            if coord.0.rem_euclid(2) == pass_col && coord.1.rem_euclid(2) == pass_row {
                pass_vec.push((coord, chunk));
            } else {
                others.insert(coord, chunk);
            }
        }
        let all_outgoing: Vec<Vec<((i32, i32), u16, u16, Partical)>> = pass_vec
            .par_iter_mut()
            .map(|(coord, chunk)| baseline_simulate_chunk(chunk, *coord, &others))
            .collect();
        for (coord, chunk) in pass_vec {
            others.insert(coord, chunk);
        }
        for (target, lx, ly, p) in all_outgoing.into_iter().flatten() {
            if let Some(chunk) = others.get_mut(&target) {
                let is_air = chunk
                    .get_at(lx, ly)
                    .map(|c| c.partical_type == ParticalType::Air)
                    .unwrap_or(false);
                if is_air {
                    chunk.incoming.push((lx, ly, p));
                }
            }
        }
        for chunk in others.values_mut() {
            for (lx, ly, p) in chunk.incoming.drain(..) {
                chunk.cells[cell_index(lx as usize, ly as usize)] = p;
            }
        }
        world.chunks = others;
    }
    for chunk in world.chunks.values_mut() {
        for p in chunk.cells.iter_mut() {
            p.is_updated = false;
        }
    }
}

/// Busy-world throughput: 208 chunks, ~52k particles (sand/water/fire/smoke).
#[test]
#[ignore]
fn perf_bench_busy_world() {
    eprintln!("power throttling disabled: {}", disable_power_throttling());
    use std::time::Instant;

    const CHUNKS_X: i32 = 16;
    const CHUNKS_Y: i32 = 13; // 208 chunks
    const TICKS: u32 = 5000;

    let (mut world, particle_count) = build_busy_world();

    eprintln!(
        "perf_bench_busy_world: {} chunks, {} particles",
        CHUNKS_X * CHUNKS_Y,
        particle_count
    );

    // Warm-up ticks: rayon pool spin-up, page faults, cache warming.
    for _ in 0..5 {
        update(&mut world);
    }

    let start = Instant::now();
    for _ in 0..TICKS {
        update(&mut world);
    }
    let elapsed = start.elapsed();

    let ms_per_tick = elapsed.as_secs_f64() * 1000.0 / TICKS as f64;
    eprintln!(
        "perf_bench_busy_world: {:.3} ms/tick over {} ticks ({:.2?} total)",
        ms_per_tick, TICKS, elapsed
    );
    eprintln!(
        "perf_bench_busy_world end-state: sand+water={} (initial {})",
        count_sand_water(&world),
        particle_count
    );

    // Coarse regression tripwire (this test is #[ignore], run manually). The bound
    // is deliberately loose — a quiet PC does ~0.7-0.9 ms/tick here — so it only
    // fires on a gross regression (e.g. re-introducing a full-cell scan without the
    // dirty-chunk skip), not on ordinary run-to-run or machine-load noise.
    assert!(
        ms_per_tick < 10.0,
        "busy-world tick regressed past the coarse guard: {:.3} ms/tick",
        ms_per_tick
    );
}

/// Empty-world overhead: 208 all-Air chunks. Measures the pure per-chunk
/// cost of a tick (scan + is_updated sweep + pass bookkeeping).
#[test]
#[ignore]
fn perf_bench_empty_world() {
    eprintln!("power throttling disabled: {}", disable_power_throttling());
    use std::time::Instant;

    const CHUNKS_X: i32 = 16;
    const CHUNKS_Y: i32 = 13;
    const TICKS: u32 = 5000;

    let mut world = World::new();
    for cx in 0..CHUNKS_X {
        for cy in 0..CHUNKS_Y {
            world.chunks.insert((cx, cy), Chunk::new_empty());
        }
    }

    eprintln!(
        "perf_bench_empty_world: {} chunks, 0 particles",
        CHUNKS_X * CHUNKS_Y
    );

    for _ in 0..5 {
        update(&mut world);
    }

    let start = Instant::now();
    for _ in 0..TICKS {
        update(&mut world);
    }
    let elapsed = start.elapsed();

    let ms_per_tick = elapsed.as_secs_f64() * 1000.0 / TICKS as f64;
    eprintln!(
        "perf_bench_empty_world: {:.3} ms/tick over {} ticks ({:.2?} total)",
        ms_per_tick, TICKS, elapsed
    );

    // Coarse regression tripwire (see the busy-world bench). A quiet PC does
    // ~0.15-0.2 ms/tick here thanks to the dirty-chunk skip; this bound only fires
    // on a gross regression.
    assert!(
        ms_per_tick < 2.0,
        "empty-world tick regressed past the coarse guard: {:.3} ms/tick",
        ms_per_tick
    );
}

/// Baseline busy-world throughput: the *same* world as `perf_bench_busy_world`,
/// but ticked with the pre-optimisation `baseline_update` (full-cell scan, no
/// dirty-chunk skip, full reset sweep). Run it alongside `perf_bench_busy_world`
/// for a clean same-machine, same-profile before/after figure that isolates the
/// structural optimisations.
#[test]
#[ignore]
fn perf_bench_busy_baseline() {
    eprintln!("power throttling disabled: {}", disable_power_throttling());
    use std::time::Instant;

    const TICKS: u32 = 5000;

    let (mut world, particle_count) = build_busy_world();
    eprintln!(
        "perf_bench_busy_baseline: {} particles (pre-optimisation structure)",
        particle_count
    );

    for _ in 0..5 {
        baseline_update(&mut world);
    }

    let start = Instant::now();
    for _ in 0..TICKS {
        baseline_update(&mut world);
    }
    let elapsed = start.elapsed();

    let ms_per_tick = elapsed.as_secs_f64() * 1000.0 / TICKS as f64;
    eprintln!(
        "perf_bench_busy_baseline: {:.3} ms/tick over {} ticks ({:.2?} total)",
        ms_per_tick, TICKS, elapsed
    );
    eprintln!(
        "perf_bench_busy_baseline end-state: sand+water={} (initial {})",
        count_sand_water(&world),
        particle_count
    );
}

/// Baseline empty-world overhead: the *same* all-Air world as
/// `perf_bench_empty_world`, but ticked with the pre-optimisation
/// `baseline_update` (full-cell scan, no dirty-chunk skip, full reset sweep).
/// Run it alongside `perf_bench_empty_world` for a clean same-profile
/// before/after figure of the dirty-chunk skip + touched-only reset — the change
/// that makes empty world space nearly free.
#[test]
#[ignore]
fn perf_bench_empty_baseline() {
    eprintln!("power throttling disabled: {}", disable_power_throttling());
    use std::time::Instant;

    const CHUNKS_X: i32 = 16;
    const CHUNKS_Y: i32 = 13;
    const TICKS: u32 = 5000;

    let mut world = World::new();
    for cx in 0..CHUNKS_X {
        for cy in 0..CHUNKS_Y {
            world.chunks.insert((cx, cy), Chunk::new_empty());
        }
    }

    eprintln!(
        "perf_bench_empty_baseline: {} chunks, 0 particles (pre-optimisation structure)",
        CHUNKS_X * CHUNKS_Y
    );

    for _ in 0..5 {
        baseline_update(&mut world);
    }

    let start = Instant::now();
    for _ in 0..TICKS {
        baseline_update(&mut world);
    }
    let elapsed = start.elapsed();

    let ms_per_tick = elapsed.as_secs_f64() * 1000.0 / TICKS as f64;
    eprintln!(
        "perf_bench_empty_baseline: {:.3} ms/tick over {} ticks ({:.2?} total)",
        ms_per_tick, TICKS, elapsed
    );
}
