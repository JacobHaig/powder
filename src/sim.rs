use std::collections::HashMap;

use rand::rngs::ChaCha8Rng;
use rand::{RngExt, SeedableRng};
use rayon::prelude::*;

use crate::chunk::{cell_index, Chunk, ACTIVE_WORDS, CHUNK_SIZE};
use crate::map::{Partical, ParticalType};
use crate::world::World;

const MAX_VELOCITY: f32 = 20.0;

/// A queue of cross-chunk writes produced during one chunk's simulation:
/// `(target chunk coord, local x, local y, particle)`.
///
/// Two queues exist per chunk per tick: `outgoing` (particle moves, applied
/// air-only) and `overwrites` (Phase 2 interaction writes, applied
/// unconditionally — see [`ChunkCtx::write_at`]).
type ChunkWrites = Vec<((i32, i32), u16, u16, Partical)>;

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
    outgoing: ChunkWrites,
    /// Cross-chunk *overwrite* writes queued during simulation (Phase 2
    /// interactions: gunpowder blasts, lava cooling, ignition conversions).
    /// Unlike `outgoing` — which only lands on Air cells to avoid duplicating
    /// particles — overwrites replace whatever occupies the target cell and
    /// are applied unconditionally after the pass, so an explosion at a chunk
    /// boundary behaves identically to one in the middle of a chunk.
    overwrites: ChunkWrites,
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

    /// Write a particle at `(wx, wy)`, overwriting whatever occupies the cell.
    ///
    /// Same-chunk writes land immediately (keeping the active bitmap in sync
    /// via `Chunk::set_at`). Cross-chunk writes queue an unconditional
    /// overwrite that [`update`] applies after the pass. Phase 2 interactions
    /// (explosions, lava cooling into rock, fire igniting oil) must replace
    /// occupied cells — not just fill Air like [`ChunkCtx::set_at`] — so they
    /// all route writes through here.
    fn write_at(&mut self, wx: i32, wy: i32, p: Partical) {
        let (coord, lx, ly) = Self::chunk_of(wx, wy);
        if coord == self.coord {
            self.chunk.set_at(lx, ly, p);
        } else {
            self.outgoing_view.insert((wx, wy), p.clone());
            self.overwrites.push((coord, lx, ly, p));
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

/// Powder physics shared by Sand and Gunpowder: fall under gravity, shed
/// velocity onto the pile, and step along the Bresenham path — swapping only
/// with cells that hold the same powder `kind`.
fn simulate_powder(ctx: &mut ChunkCtx, wx: i32, wy: i32, kind: &ParticalType) {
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

        let p1_is_kind = ctx
            .get_at(x1, y1)
            .map(|p| &p.partical_type == kind)
            .unwrap_or(false);
        if !p1_is_kind {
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

fn simulate_sand(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    simulate_powder(ctx, wx, wy, &ParticalType::Sand);
}

/// Water-like liquid flow, shared by Water and Acid.
///
/// Falls under gravity and spreads sideways when its pile is supported:
/// velocity-based motion along the Bresenham path, swapping only with Air.
/// `kind` names the liquid this cell belongs to — the path walk refuses to
/// move through any other type, so a water stream never carries acid along
/// and vice versa.
fn simulate_liquid(ctx: &mut ChunkCtx, wx: i32, wy: i32, kind: &ParticalType) {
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

        let p1_is_kind = ctx
            .get_at(x1, y1)
            .map(|p| &p.partical_type == kind)
            .unwrap_or(false);
        if !p1_is_kind {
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
    simulate_liquid(ctx, wx, wy, &ParticalType::Water);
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

    // 2. Spread to adjacent flammables.
    //    - Wood: 2 %/tick — the classic slow burn.
    //    - Oil: 25 %/tick — oil catches easily and carries fire; the fire it
    //      leaves burns longer and steadier than wood fire (see
    //      OIL_FIRE_LIFETIME).
    //    All ignition writes go through `write_at` so they replace the fuel
    //    cell — including across a chunk boundary, where `set_at` would
    //    silently drop a write into an occupied cell.
    for (nx, ny) in [(wx, wy + 1), (wx, wy - 1), (wx - 1, wy), (wx + 1, wy)] {
        let kind = ctx.get_at(nx, ny).map(|n| n.partical_type.clone());
        match kind {
            Some(ParticalType::Wood) => {
                if ctx.rng.random_bool(0.02) {
                    let fire = Partical::new_with_rng(ParticalType::Fire, &mut ctx.rng);
                    ctx.write_at(nx, ny, fire);
                }
            }
            Some(ParticalType::Oil) => {
                if ctx.rng.random_bool(FIRE_IGNITES_OIL) {
                    let mut fire = Partical::new_with_rng(ParticalType::Fire, &mut ctx.rng);
                    fire.lifetime = ctx.rng.random_range(OIL_FIRE_LIFETIME);
                    ctx.write_at(nx, ny, fire);
                }
            }
            // Plant burns like wood — the same 2 %/tick spread rate. Writes go
            // through `write_at` so ignition works across chunk boundaries too.
            Some(ParticalType::Plant) => {
                if ctx.rng.random_bool(FIRE_IGNITES_PLANT) {
                    let fire = Partical::new_with_rng(ParticalType::Fire, &mut ctx.rng);
                    ctx.write_at(nx, ny, fire);
                }
            }
            _ => {}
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
// Phase 2 — the heat & combustibles family: Oil, Gunpowder, Lava
// ---------------------------------------------------------------------------

/// Fire lifetime left behind by burning oil. Wood fire runs 100..=300 (see
/// [`Partical::new_with_rng`]); oil burns longer and steadier than wood.
const OIL_FIRE_LIFETIME: std::ops::RangeInclusive<u32> = 300..=600;
/// Per-tick chance fire spreads to an adjacent oil cell (oil ignites easily).
const FIRE_IGNITES_OIL: f64 = 0.25;
/// Per-tick chance oil soaks into an adjacent sand cell (sand is porous; the
/// soaked sand cell becomes oil, and therefore flammable).
const OIL_SOAK_CHANCE: f64 = 0.05;
/// Per-tick chance lava ignites an adjacent wood cell.
const LAVA_IGNITES_WOOD: f64 = 0.05;
/// Per-tick chance lava ignites an adjacent oil cell (oil catches easily).
const LAVA_IGNITES_OIL: f64 = 0.25;
/// Chance per tick lava oozes one cell sideways when it cannot fall.
const LAVA_OOZE_CHANCE: f64 = 0.5;

/// Oil — a light, viscous liquid.
///
/// Readable rules, in order:
/// 1. **Soaks in**: oil touching sand is absorbed (5 %/tick per neighbour) —
///    this cell becomes Air and the sand cell becomes Oil. Porous ground
///    drunks the spill and turns flammable.
/// 2. **Floats**: oil is lighter than water. Submerged oil (water above)
///    bubbles up one cell per tick; oil never falls into water — it floats on
///    the surface and oozes sideways to level out.
/// 3. **Flammable**: fire and lava ignite it easily (see the fire/lava
///    simulators); burning oil leaves a long, steady fire.
fn simulate_oil(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    // 1. Soak into porous material (sand).
    for (nx, ny) in [(wx, wy + 1), (wx, wy - 1), (wx - 1, wy), (wx + 1, wy)] {
        let is_sand = ctx
            .get_at(nx, ny)
            .map(|n| n.partical_type == ParticalType::Sand)
            .unwrap_or(false);
        if is_sand && ctx.rng.random_bool(OIL_SOAK_CHANCE) {
            // This oil cell soaks away...
            let air = Partical::new_with_rng(ParticalType::Air, &mut ctx.rng);
            ctx.write_at(wx, wy, air);
            // ...and the sand cell becomes oily (flammable).
            let oil = Partical::new_with_rng(ParticalType::Oil, &mut ctx.rng);
            ctx.write_at(nx, ny, oil);
            return;
        }
    }

    // 2. Buoyancy: submerged oil (water directly above) bubbles up. The moved
    //    oil carries is_updated so it rises at most one cell per tick.
    let above_is_water = ctx
        .get_at(wx, wy + 1)
        .map(|a| a.partical_type == ParticalType::Water)
        .unwrap_or(false);
    if above_is_water {
        if let (Some(oil), Some(water)) =
            (ctx.get_at(wx, wy).cloned(), ctx.get_at(wx, wy + 1).cloned())
        {
            let mut oil = oil;
            oil.is_updated = true;
            ctx.write_at(wx, wy, water);
            ctx.write_at(wx, wy + 1, oil);
            return;
        }
    }

    // 3. Flow: viscous liquid. Fall one cell into air; when blocked (ground,
    //    or floating on water), surface cells ooze one cell sideways to level
    //    out; buried cells stay put (the pile holds).
    if ctx.is_available(wx, wy - 1) {
        ctx.swap_checked(wx, wy, wx, wy - 1);
        return;
    }
    let above_is_air = ctx
        .get_at(wx, wy + 1)
        .map(|a| a.partical_type == ParticalType::Air)
        .unwrap_or(false);
    if above_is_air && ctx.rng.random_bool(0.5) {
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

/// Gunpowder — an inert granular solid (powder physics) that detonates when
/// fire or lava touches it.
///
/// A detonating cell fuses any gunpowder caught in the blast (lifetime 1), so
/// a powder train explodes in sequence — the chain reaction. Fused powder
/// burns down its fuse on its next simulation and then explodes.
fn simulate_gunpowder(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    // 1. Fused (chained) powder: burn the fuse down; detonate when it runs out.
    let burned_out = {
        // The cell is always in the chunk we own: direct access keeps the
        // borrow of `ctx.chunk` disjoint from `ctx.rng` draws below.
        let (coord, lx, ly) = ChunkCtx::chunk_of(wx, wy);
        debug_assert_eq!(coord, ctx.coord);
        let idx = lx as usize + ly as usize * CHUNK_SIZE;
        let p = &mut ctx.chunk.cells[idx];
        if p.lifetime == 0 {
            false
        } else {
            p.lifetime -= 1;
            p.lifetime == 0
        }
    };
    if burned_out {
        explode_gunpowder(ctx, wx, wy);
        return;
    }

    // 2. Direct ignition: fire or lava in any cardinal neighbour detonates the
    //    powder this tick.
    let ignited = [(wx, wy + 1), (wx, wy - 1), (wx - 1, wy), (wx + 1, wy)]
        .into_iter()
        .any(|(nx, ny)| {
            ctx.get_at(nx, ny).is_some_and(|n| {
                n.partical_type == ParticalType::Fire || n.partical_type == ParticalType::Lava
            })
        });
    if ignited {
        explode_gunpowder(ctx, wx, wy);
        return;
    }

    // 3. Otherwise inert: fall and pile like sand.
    simulate_powder(ctx, wx, wy, &ParticalType::Gunpowder);
}

/// Blast geometry (squared Euclidean distance from the detonation centre):
///
/// * `d² <= 4` (radius 2) — fireball core: every cell becomes Fire.
/// * `d² <= 16` (radius 4) — cavity: destructible material is blown out to Air.
/// * beyond (radius 6) — push ring: loose material (sand/water/oil) is shoved
///   outward through air. Gunpowder anywhere inside radius 6 is fused instead,
///   so it detonates in sequence (the chain reaction).
const BLAST_RADIUS: i32 = 6;
const BLAST_FIREBALL_D2: i32 = 4;
const BLAST_CAVITY_D2: i32 = 16;
/// How far the push ring shoves a loose particle (cells, through air only).
const BLAST_PUSH_STEPS: i32 = 3;

/// Material the cavity ring blows out. Gunpowder is fused instead (it chains);
/// Air and Fire are untouched. Acid and plant join the menu: the blast clears
/// the corrosive liquid and the living solid like the other blastable
/// materials.
fn blast_destructible(t: &ParticalType) -> bool {
    matches!(
        t,
        ParticalType::Sand
            | ParticalType::Rock
            | ParticalType::Wood
            | ParticalType::Water
            | ParticalType::Oil
            | ParticalType::Lava
            | ParticalType::Acid
            | ParticalType::Plant
    )
}

/// Loose material the push ring shoves outward (movable powders and liquids;
/// wood/rock/plant are static solids and stay — acid, a liquid, is shoved
/// like water and oil).
fn blast_pushable(t: &ParticalType) -> bool {
    matches!(
        t,
        ParticalType::Sand | ParticalType::Water | ParticalType::Oil | ParticalType::Acid
    )
}

/// Shove a loose particle up to [`BLAST_PUSH_STEPS`] cells outward along
/// (dx, dy) (sign steps, so diagonals push diagonally), stopping at the first
/// non-air cell. The particle carries a small outward velocity so the debris
/// keeps moving after it lands. All writes go through `write_at`, so the push
/// works across chunk boundaries and only ever lands on air (no duplication).
fn push_outward(ctx: &mut ChunkCtx, x: i32, y: i32, dx: i32, dy: i32, p: &Partical) {
    let sx = dx.signum();
    let sy = dy.signum();
    let mut steps = 0;
    for _ in 0..BLAST_PUSH_STEPS {
        let nx = x + sx * (steps + 1);
        let ny = y + sy * (steps + 1);
        if ctx.is_available(nx, ny) {
            steps += 1;
        } else {
            break;
        }
    }
    if steps == 0 {
        return;
    }
    let mut carried = p.clone();
    carried.is_updated = true; // don't re-simulate on the birth tick
    carried.velocity.vx += sx as f32 * 3.0;
    carried.velocity.vy += sy as f32 * 3.0;
    let air = Partical::new_with_rng(ParticalType::Air, &mut ctx.rng);
    ctx.write_at(x, y, air);
    ctx.write_at(x + sx * steps, y + sy * steps, carried);
}

/// Detonate the gunpowder at (wx, wy): fireball core, cavity ring, push ring,
/// and chain-fuse any gunpowder caught in the blast.
///
/// Every write goes through [`ChunkCtx::write_at`] so the blast replaces
/// occupied cells across chunk boundaries, not just fills air. All randomness
/// draws from the chunk's seeded stream — the blast is fully deterministic.
fn explode_gunpowder(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    let r = BLAST_RADIUS;
    for dy in -r..=r {
        for dx in -r..=r {
            let d2 = dx * dx + dy * dy;
            if d2 > r * r {
                continue;
            }
            let (x, y) = (wx + dx, wy + dy);
            if dx == 0 && dy == 0 {
                // Detonation centre: the powder becomes fire.
                let fire = Partical::new_with_rng(ParticalType::Fire, &mut ctx.rng);
                ctx.write_at(x, y, fire);
                continue;
            }
            // Cells outside the loaded world (e.g. below the floor) are skipped.
            let Some(p) = ctx.get_at(x, y).cloned() else {
                continue;
            };
            if p.partical_type == ParticalType::Gunpowder {
                // Chain: fuse any powder caught in the blast (unless already
                // burning) so it detonates in sequence.
                if p.lifetime == 0 {
                    let mut fused = p;
                    fused.lifetime = 1;
                    ctx.write_at(x, y, fused);
                }
                continue;
            }
            if d2 <= BLAST_FIREBALL_D2 {
                // Fireball core.
                let fire = Partical::new_with_rng(ParticalType::Fire, &mut ctx.rng);
                ctx.write_at(x, y, fire);
            } else if d2 <= BLAST_CAVITY_D2 {
                // Cavity: destructible material is blown out.
                if blast_destructible(&p.partical_type) {
                    let air = Partical::new_with_rng(ParticalType::Air, &mut ctx.rng);
                    ctx.write_at(x, y, air);
                }
            } else if blast_pushable(&p.partical_type) {
                // Push ring: shove loose material outward.
                push_outward(ctx, x, y, dx, dy, &p);
            }
        }
    }
}

/// Lava — a heavy, slow liquid.
///
/// Readable rules, in order:
/// 1. **Cooling**: any cardinal water neighbour solidifies this lava cell into
///    Rock, boils the water cell away to Air, and leaves a smoke puff (steam)
///    rising from the interface.
/// 2. **Ignition**: wood catches at 5 %/tick, oil at 25 %/tick (the long,
///    steady oil fire). Gunpowder detonates on its own — its simulator sees
///    the lava neighbour.
/// 3. **Flow**: heavy and slow — fall one cell into air; when blocked, ooze
///    one cell sideways half the time. Lava never moves into water: contact
///    there cools it to rock (rule 1).
fn simulate_lava(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    // 1. Cool on contact with water -> rock + smoke/steam.
    for (nx, ny) in [(wx, wy + 1), (wx, wy - 1), (wx - 1, wy), (wx + 1, wy)] {
        let is_water = ctx
            .get_at(nx, ny)
            .map(|n| n.partical_type == ParticalType::Water)
            .unwrap_or(false);
        if is_water {
            // The lava cools to rock.
            let rock = Partical::new_with_rng(ParticalType::Rock, &mut ctx.rng);
            ctx.write_at(wx, wy, rock);
            // The water boils away.
            let air = Partical::new_with_rng(ParticalType::Air, &mut ctx.rng);
            ctx.write_at(nx, ny, air);
            // Steam/smoke rises from the interface (above the cooled cell).
            let above_is_air = ctx
                .get_at(wx, wy + 1)
                .map(|a| a.partical_type == ParticalType::Air)
                .unwrap_or(false);
            if above_is_air {
                let mut smoke = Partical::new_with_rng(ParticalType::Smoke, &mut ctx.rng);
                smoke.is_updated = true;
                ctx.write_at(wx, wy + 1, smoke);
            }
            return;
        }
    }

    // 2. Ignite what it touches.
    for (nx, ny) in [(wx, wy + 1), (wx, wy - 1), (wx - 1, wy), (wx + 1, wy)] {
        let kind = ctx.get_at(nx, ny).map(|n| n.partical_type.clone());
        match kind {
            Some(ParticalType::Wood) => {
                if ctx.rng.random_bool(LAVA_IGNITES_WOOD) {
                    let fire = Partical::new_with_rng(ParticalType::Fire, &mut ctx.rng);
                    ctx.write_at(nx, ny, fire);
                }
            }
            Some(ParticalType::Oil) => {
                if ctx.rng.random_bool(LAVA_IGNITES_OIL) {
                    let mut fire = Partical::new_with_rng(ParticalType::Fire, &mut ctx.rng);
                    fire.lifetime = ctx.rng.random_range(OIL_FIRE_LIFETIME);
                    ctx.write_at(nx, ny, fire);
                }
            }
            // Plant burns like wood — the same 5 %/tick ignition rate.
            Some(ParticalType::Plant) => {
                if ctx.rng.random_bool(LAVA_IGNITES_PLANT) {
                    let fire = Partical::new_with_rng(ParticalType::Fire, &mut ctx.rng);
                    ctx.write_at(nx, ny, fire);
                }
            }
            _ => {}
        }
    }

    // 3. Flow: heavy and slow.
    if ctx.is_available(wx, wy - 1) {
        ctx.swap_checked(wx, wy, wx, wy - 1);
        return;
    }
    if ctx.rng.random_bool(LAVA_OOZE_CHANCE) {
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

// ---------------------------------------------------------------------------
// Phase 2 — the corrosive & living family: Acid, Plant
// ---------------------------------------------------------------------------

/// Per-tick, per-soluble-neighbour chance acid dissolves a Rock/Sand/Wood/
/// Plant cell it touches. Dissolving is gradual, not instant: a pool eats
/// through material over many ticks, so cause -> effect stays readable.
const ACID_DISSOLVE_CHANCE: f64 = 0.10;
/// Chance a dissolving acid cell is consumed by the reaction. Acid that
/// survives a bite can feed again, so a pool eats a meaningful amount of
/// material before it is used up (rather than vanishing cell-for-cell).
const ACID_CONSUME_CHANCE: f64 = 0.25;
/// Per-tick chance a plant cell that touches both water and sand (soil)
/// grows into an adjacent Air cell — the §5 growth rule: the trigger is
/// Water+Sand contact, the target is Air.
const PLANT_GROW_AIR: f64 = 0.05;
/// Per-tick chance fire spreads to an adjacent plant cell — plant burns like
/// wood (the same rate as wood fire spread).
const FIRE_IGNITES_PLANT: f64 = 0.02;
/// Per-tick chance lava ignites an adjacent plant cell (same as wood).
const LAVA_IGNITES_PLANT: f64 = 0.05;

/// Materials acid dissolves on contact, per the §5 interaction matrix: the
/// solid building blocks — rock, sand, wood — plus plant, and the two
/// Phase 2 combustibles oil and gunpowder. Everything else is acid-resistant:
/// lava and fire do not destroy acid (it resists both), and water does not
/// dilute or neutralise it (v1: acid passes through water untouched — see
/// [`simulate_acid`]).
fn acid_dissolves(t: &ParticalType) -> bool {
    matches!(
        t,
        ParticalType::Rock
            | ParticalType::Sand
            | ParticalType::Wood
            | ParticalType::Plant
            | ParticalType::Oil
            | ParticalType::Gunpowder
    )
}

/// Acid — a corrosive liquid that flows exactly like water.
///
/// Readable rules, in order:
/// 1. **Dissolves**: rock, sand, wood, plant, oil and gunpowder on a cardinal
///    neighbour are eaten at [`ACID_DISSOLVE_CHANCE`]/tick. A dissolve empties
///    the target cell, puffs smoke where the material stood (gas feedback),
///    and consumes the acid cell with [`ACID_CONSUME_CHANCE`] probability — a
///    pool eats a meaningful amount of material before it is used up.
/// 2. **Unaffected by water**: water does not dilute or neutralise acid in v1
///    (the §5 matrix cell "diluted? (v1: no)") — acid passes through and sits
///    on water untouched.
/// 3. **Resists fire and lava**: acid is neither fuel nor dissolved by them —
///    the fire/lava simulators simply never act on it.
/// 4. **Flow**: identical to water (rule order above runs first, so acid eats
///    before it moves).
///
/// All interaction writes go through [`ChunkCtx::write_at`], so dissolving
/// works across chunk boundaries exactly like the combustibles family.
fn simulate_acid(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    // 1. Dissolve one soluble neighbour per tick at best: the target cell is
    //    eaten down to Air, a smoke puff marks where the material stood, and
    //    the acid may be consumed by the reaction.
    for (nx, ny) in [(wx, wy + 1), (wx, wy - 1), (wx - 1, wy), (wx + 1, wy)] {
        let is_soluble = ctx
            .get_at(nx, ny)
            .map(|n| acid_dissolves(&n.partical_type))
            .unwrap_or(false);
        if !is_soluble || !ctx.rng.random_bool(ACID_DISSOLVE_CHANCE) {
            continue;
        }
        // The target dissolves away...
        let air = Partical::new_with_rng(ParticalType::Air, &mut ctx.rng);
        ctx.write_at(nx, ny, air);
        // ...and gives off a puff of gas above the spot it stood (if free).
        let above_is_air = ctx
            .get_at(nx, ny + 1)
            .map(|a| a.partical_type == ParticalType::Air)
            .unwrap_or(false);
        if above_is_air {
            let mut smoke = Partical::new_with_rng(ParticalType::Smoke, &mut ctx.rng);
            smoke.is_updated = true; // prevent double-simulation on birth tick
            ctx.write_at(nx, ny + 1, smoke);
        }
        // Feeding on the material consumes the acid — probabilistically, so a
        // pool eats a meaningful amount before it is used up.
        if ctx.rng.random_bool(ACID_CONSUME_CHANCE) {
            let air = Partical::new_with_rng(ParticalType::Air, &mut ctx.rng);
            ctx.write_at(wx, wy, air);
        }
        return;
    }

    // 2. Flow: exactly like water. Water neither dilutes nor neutralises the
    //    acid (v1), so there is nothing to check before moving.
    simulate_liquid(ctx, wx, wy, &ParticalType::Acid);
}

/// Plant — a living, growing solid. It does not fall or flow; it claims air.
///
/// Readable rules (§5 of the game plan):
/// 1. **Grows into air over wet soil**: a plant cell that touches BOTH water
///    and sand (soil) grows into an adjacent Air cell at
///    [`PLANT_GROW_AIR`]/tick. The trigger is Water+Sand contact; the target
///    is Air — the plant cell itself is never consumed, and sand/water are
///    never replaced. The growth write goes through [`ChunkCtx::write_at`],
///    so growing works across chunk boundaries.
/// 2. **Burns like wood**: fire ignites it at [`FIRE_IGNITES_PLANT`]/tick and
///    lava at [`LAVA_IGNITES_PLANT`]/tick (see the fire/lava simulators).
/// 3. **Dissolved by acid**: plant is on acid's menu like rock, sand and wood.
fn simulate_plant(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    // One scan of the cardinal neighbours: does this plant cell touch both
    // water and sand (the growth trigger), and which Air cells could it
    // claim?
    let mut touches_water = false;
    let mut touches_sand = false;
    let mut air_targets: Vec<(i32, i32)> = Vec::new();
    for (nx, ny) in [(wx, wy + 1), (wx, wy - 1), (wx - 1, wy), (wx + 1, wy)] {
        match ctx.get_at(nx, ny).map(|n| n.partical_type.clone()) {
            Some(ParticalType::Water) => touches_water = true,
            Some(ParticalType::Sand) => touches_sand = true,
            Some(ParticalType::Air) => air_targets.push((nx, ny)),
            _ => {}
        }
    }

    // Only a plant cell touching BOTH water and sand grows, and only into
    // Air — at most one cell per tick, from the seeded per-(chunk, tick)
    // stream.
    if !touches_water || !touches_sand || air_targets.is_empty() {
        return;
    }
    if ctx.rng.random_bool(PLANT_GROW_AIR) {
        let (tx, ty) = air_targets[ctx.rng.random_range(0..air_targets.len())];
        let plant = Partical::new_with_rng(ParticalType::Plant, &mut ctx.rng);
        ctx.write_at(tx, ty, plant);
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
) -> (ChunkWrites, ChunkWrites) {
    // Dirty-chunk skip: a chunk with no active particles (Sand/Water/Fire/
    // Smoke/Oil/Gunpowder/Lava/Acid/Plant) has nothing for the simulators to
    // act on
    // (Air/Rock/Wood are inert), so we can return without scanning its 1024
    // cells. This is what keeps empty world space nearly free to simulate.
    if !chunk.has_active() {
        return (Vec::new(), Vec::new());
    }

    let mut ctx = ChunkCtx {
        chunk,
        coord,
        others,
        outgoing: Vec::new(),
        overwrites: Vec::new(),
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
                ParticalType::Oil => simulate_oil(&mut ctx, wx, wy),
                ParticalType::Gunpowder => simulate_gunpowder(&mut ctx, wx, wy),
                ParticalType::Lava => simulate_lava(&mut ctx, wx, wy),
                ParticalType::Acid => simulate_acid(&mut ctx, wx, wy),
                ParticalType::Plant => simulate_plant(&mut ctx, wx, wy),
            }

            // Pick up bits set above the current position during the simulation.
            if bit < 63 {
                remaining |= ctx.chunk.active[word] & (!0u64 << (bit + 1));
            }
        }
    }

    (ctx.outgoing, ctx.overwrites)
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
        // Each result carries two queues: `outgoing` (particle moves, applied
        // air-only below) and `overwrites` (Phase 2 interaction writes —
        // explosions, conversions — applied unconditionally first).
        let results: Vec<((i32, i32), ChunkWrites, ChunkWrites)> = pass_vec
            .par_iter_mut()
            .map(|(coord, chunk)| {
                let (outgoing, overwrites) = if chunk.has_active() {
                    chunk.touched = true;
                    simulate_chunk(chunk, *coord, &others, world_seed, tick)
                } else {
                    (Vec::new(), Vec::new())
                };
                (*coord, outgoing, overwrites)
            })
            .collect();

        // Merge pass chunks back into others.
        for (coord, chunk) in pass_vec {
            others.insert(coord, chunk);
        }

        // Apply cross-chunk overwrites first (explosions/conversions replace
        // whatever occupies the target cell), in the same deterministic order
        // as the outgoing moves below. An incoming particle that was already
        // simulated carries is_updated = true; its new cell must be reset at
        // end of tick, so mark the target chunk even if it did not simulate.
        for (target, lx, ly, p) in results
            .iter()
            .flat_map(|(_, _, overwrites)| overwrites.iter().cloned())
        {
            if let Some(chunk) = others.get_mut(&target) {
                if p.is_updated {
                    chunk.touched = true;
                }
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

        // Apply cross-chunk moves. Only write to Air cells to avoid particle duplication.
        for (target, lx, ly, p) in results.into_iter().flat_map(|(_, outgoing, _)| outgoing) {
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
        overwrites: Vec::new(),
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
                // Mix in the Phase 2 families too: oil soaks/flows, gunpowder
                // detonates (exercising the overwrite channel), lava
                // flows/cools, acid falls/dissolves and plant grows into air —
                // every write site must keep the bitmap in sync.
                let t = match rng.range(0, 7) {
                    0 => ParticalType::Fire,
                    1 => ParticalType::Smoke,
                    2 => ParticalType::Oil,
                    3 => ParticalType::Gunpowder,
                    4 => ParticalType::Lava,
                    5 => ParticalType::Acid,
                    _ => ParticalType::Plant,
                };
                let mut p = Partical::new(t.clone());
                if t == ParticalType::Fire || t == ParticalType::Smoke {
                    p.lifetime = 50;
                }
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

/// Fire sets wood alight — the §5 matrix cell (Fire row x Wood column,
/// "ignite (2 %)"): a fire next to a wood column rolls its 2 %/tick dice
/// every tick until the column catches and burns down.
#[test]
fn fire_ignites_adjacent_wood() {
    let mut world = test_world(40, &[(0, 0)]);

    // Rock floor; fire rests against the wood column (fire is a static
    // particle — it neither falls nor spreads itself, only ignites
    // neighbours).
    for x in 15..35 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    world.set_at(21, 11, Partical::new(ParticalType::Fire));
    for y in 11..22 {
        world.set_at(22, y, Partical::new(ParticalType::Wood));
    }
    let wood0 = count_type(&world, ParticalType::Wood);
    assert_eq!(wood0, 11);

    let mut saw_fire_on_column = false;
    for _ in 0..600 {
        update(&mut world);
        if count_type_in_rect(&world, 22, 11, 22, 21, ParticalType::Fire) > 0 {
            saw_fire_on_column = true;
        }
    }

    assert!(
        saw_fire_on_column,
        "fire must set the wood alight (2 %/tick spread)"
    );
    assert!(
        count_type(&world, ParticalType::Wood) < wood0,
        "the ignited wood must burn down"
    );
}

/// Fire crosses a chunk boundary to ignite wood: the fire->wood arm routes
/// through `write_at`, so a flame at the edge of chunk (0, 0) sets alight
/// wood standing in chunk (1, 0). With the old `set_at` the cross-boundary
/// write was silently dropped into the occupied wood cell (the piece-1 gap
/// this closes) and the far wood never caught.
#[test]
fn fire_ignites_wood_across_chunk_boundary() {
    let mut world = test_world(41, &[(0, 0), (1, 0)]);

    // Rock floor under both chunks; a wood column in chunk (1, 0) right at
    // the boundary; three fires in chunk (0, 0) pressed against it.
    for x in 15..45 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    for y in 11..22 {
        world.set_at(32, y, Partical::new(ParticalType::Wood));
        world.set_at(33, y, Partical::new(ParticalType::Wood));
    }
    for fy in [13, 15, 17] {
        world.set_at(31, fy, Partical::new(ParticalType::Fire));
    }

    let wood0 = count_type_in_rect(&world, 32, 11, 40, 21, ParticalType::Wood);
    assert_eq!(wood0, 22);

    let mut saw_fire_across = false;
    for _ in 0..800 {
        update(&mut world);
        if count_type_in_rect(&world, 32, 11, 40, 21, ParticalType::Fire) > 0 {
            saw_fire_across = true;
        }
    }

    assert!(
        saw_fire_across,
        "fire must cross the chunk boundary to ignite wood"
    );
    assert!(
        count_type_in_rect(&world, 32, 11, 40, 21, ParticalType::Wood) < wood0,
        "the wood across the boundary must burn"
    );
}

// ---------------------------------------------------------------------------
// Phase 2 — the heat & combustibles family: Oil, Gunpowder, Lava
// ---------------------------------------------------------------------------

/// Count cells of type `t` across every loaded chunk.
#[cfg(test)]
fn count_type(world: &World, t: ParticalType) -> usize {
    world
        .chunks
        .values()
        .flat_map(|c| c.cells.iter())
        .filter(|p| p.partical_type == t)
        .count()
}

/// Count cells of type `t` inside the inclusive world-space rect.
#[cfg(test)]
fn count_type_in_rect(world: &World, x0: i32, y0: i32, x1: i32, y1: i32, t: ParticalType) -> usize {
    let mut n = 0;
    for y in y0..=y1 {
        for x in x0..=x1 {
            if world
                .get_at(x, y)
                .map(|p| p.partical_type == t)
                .unwrap_or(false)
            {
                n += 1;
            }
        }
    }
    n
}

/// A fresh seeded world whose chunks are in-memory only (never disk).
#[cfg(test)]
fn test_world(seed: u64, coords: &[(i32, i32)]) -> World {
    let mut world = World::with_seed(seed);
    for c in coords {
        world.chunks.insert(*c, crate::chunk::Chunk::new_empty());
    }
    world
}

/// True if `world` holds at least one Fire cell with `lifetime >= min_life`.
#[cfg(test)]
fn has_fire_at_least(world: &World, min_life: u32) -> bool {
    world
        .chunks
        .values()
        .flat_map(|c| c.cells.iter())
        .any(|p| p.partical_type == ParticalType::Fire && p.lifetime >= min_life)
}

// ---------------------------------------------------------------------------
// Interaction matrix coverage (docs/game-plan.md §5, v1 target)
//
// Every non-"—" cell of the plan's matrix has a test. Mirror cells — the
// same interaction seen from the other side of the table — share one test
// that asserts the interaction in both directions' terms:
//
//   Fire   x Water      extinguish      water_extinguishes_adjacent_fire
//                                       (+ water_extinguishes_fire_with_blocked_above)
//   Water  x Fire       extinguish      (mirror of Fire x Water)
//   Fire   x Oil        ignite          fire_ignites_oil_with_a_long_steady_fire
//   Fire   x Wood       ignite (2 %)    fire_ignites_adjacent_wood
//   Fire   x Plant      ignite          plant_burns_like_wood
//   Fire   x Gunpowder  explode         gunpowder_detonates_on_fire_with_fireball_cavity_and_push
//   Water  x Lava       -> Rock+smoke   lava_plus_water_cools_to_rock_with_smoke
//   Lava   x Water      -> Rock+smoke   (mirror of Water x Lava)
//   Water  x Oil        floats          oil_floats_on_water (+ oil_bubbles_up_through_water)
//   Oil    x Water      floats          (mirror of Water x Oil)
//   Water  x Plant      grows           plant_grows_into_air_over_water_and_sand
//   Lava   x Oil        ignite          lava_ignites_adjacent_oil
//   Lava   x Wood       ignite          lava_ignites_adjacent_wood
//   Lava   x Plant      ignite          lava_ignites_adjacent_plant
//   Lava   x Gunpowder  explode         gunpowder_detonates_on_lava
//   Gunpowder x Fire    explode         (mirror of Fire x Gunpowder)
//   Gunpowder x Lava    explode         (mirror of Lava x Gunpowder)
//   Gunpowder x Gunpowder chain        gunpowder_chains_along_a_train
//   Oil    x Acid       dissolve        acid_dissolves_oil
//   Acid   x Oil        dissolve        (mirror of Oil x Acid)
//   Gunpowder x Acid    dissolve        acid_dissolves_gunpowder
//   Acid   x Gunpowder  dissolve        (mirror of Gunpowder x Acid)
//   Acid   x Water      diluted? v1: no acid_is_not_neutralised_by_water
//   Acid   x Wood       dissolve        acid_dissolves_wood
//   Acid   x Plant      dissolve        plant_is_dissolved_by_acid
//   Acid   x Rock       dissolve        acid_dissolves_rock_and_is_gradually_consumed
//
// Cross-boundary coverage of the same rules: fire_ignites_wood_across_chunk_boundary,
// acid_dissolves_across_chunk_boundary, plant_growth_crosses_chunk_boundary,
// gunpowder_blast_crosses_chunk_boundary.
// ---------------------------------------------------------------------------

// --- Oil ---------------------------------------------------------------------

/// Oil is lighter than water: poured over a water pool it floats — the oil
/// column sits entirely above the water column, and neither fluid leaks away.
#[test]
fn oil_floats_on_water() {
    let mut world = test_world(11, &[(0, 0)]);

    // Contained column: rock floor + walls, water below, oil above.
    for x in 18..27 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    for y in 11..23 {
        world.set_at(18, y, Partical::new(ParticalType::Rock));
        world.set_at(26, y, Partical::new(ParticalType::Rock));
    }
    for x in 19..26 {
        for y in 11..17 {
            world.set_at(x, y, Partical::new(ParticalType::Water));
        }
        for y in 17..20 {
            world.set_at(x, y, Partical::new(ParticalType::Oil));
        }
    }
    assert_eq!(count_type(&world, ParticalType::Oil), 21);
    assert_eq!(count_type(&world, ParticalType::Water), 42);

    for _ in 0..30 {
        update(&mut world);
    }

    // Neither fluid changed count...
    assert_eq!(count_type(&world, ParticalType::Oil), 21);
    assert_eq!(count_type(&world, ParticalType::Water), 42);
    // ...and in every column the oil sits entirely above the water.
    for x in 19..26 {
        let mut max_water = -1;
        let mut min_oil = i32::MAX;
        for y in 11..23 {
            match world.get_at(x, y).map(|p| p.partical_type.clone()) {
                Some(ParticalType::Water) => max_water = max_water.max(y),
                Some(ParticalType::Oil) => min_oil = min_oil.min(y),
                _ => {}
            }
        }
        assert!(
            min_oil > max_water,
            "column {}: oil must float above the water (oil min {} <= water max {})",
            x,
            min_oil,
            max_water
        );
    }
}

/// Submerged oil (painted under water) bubbles up until it floats: buoyancy
/// works in both directions, and the fluids are conserved.
#[test]
fn oil_bubbles_up_through_water() {
    let mut world = test_world(12, &[(0, 0)]);

    // Same container as the float test, but the oil starts submerged.
    for x in 18..27 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    for y in 11..23 {
        world.set_at(18, y, Partical::new(ParticalType::Rock));
        world.set_at(26, y, Partical::new(ParticalType::Rock));
    }
    for x in 19..26 {
        for y in 11..13 {
            world.set_at(x, y, Partical::new(ParticalType::Oil));
        }
        for y in 13..19 {
            world.set_at(x, y, Partical::new(ParticalType::Water));
        }
    }

    for _ in 0..80 {
        update(&mut world);
    }

    assert_eq!(count_type(&world, ParticalType::Oil), 14);
    assert_eq!(count_type(&world, ParticalType::Water), 42);
    for x in 19..26 {
        let mut max_water = -1;
        let mut min_oil = i32::MAX;
        for y in 11..23 {
            match world.get_at(x, y).map(|p| p.partical_type.clone()) {
                Some(ParticalType::Water) => max_water = max_water.max(y),
                Some(ParticalType::Oil) => min_oil = min_oil.min(y),
                _ => {}
            }
        }
        assert!(
            min_oil > max_water,
            "column {}: bubbled oil must end up above the water",
            x
        );
    }
}

/// Oil soaks into porous sand: each soak turns one oil cell into Air and one
/// sand cell into Oil — the sand count drops while the total oil count is
/// unchanged (the oil-ness moves into the ground).
#[test]
fn oil_soaks_into_sand() {
    let mut world = test_world(13, &[(0, 0)]);

    // Rock floor, sand block, oil pooled on top of it.
    for x in 17..28 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    for x in 19..26 {
        for y in 11..14 {
            world.set_at(x, y, Partical::new(ParticalType::Sand));
        }
        for y in 14..16 {
            world.set_at(x, y, Partical::new(ParticalType::Oil));
        }
    }
    assert_eq!(count_type(&world, ParticalType::Sand), 21);
    assert_eq!(count_type(&world, ParticalType::Oil), 14);

    for _ in 0..150 {
        update(&mut world);
    }

    assert!(
        count_type(&world, ParticalType::Sand) < 21,
        "oil must soak into the sand (sand cells become oil)"
    );
    assert_eq!(
        count_type(&world, ParticalType::Oil),
        14,
        "soaking transfers oil-ness: one oil cell out, one sand cell in"
    );
}

/// Fire ignites oil easily, and the fire oil leaves burns longer than wood
/// fire: freshly ignited oil fire reads a lifetime in OIL_FIRE_LIFETIME
/// (>= 300; wood fire tops out at 300), even allowing one decay tick.
#[test]
fn fire_ignites_oil_with_a_long_steady_fire() {
    let mut world = test_world(14, &[(0, 0)]);

    for x in 17..28 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    for x in 20..25 {
        for y in 11..13 {
            world.set_at(x, y, Partical::new(ParticalType::Oil));
        }
    }
    world.set_at(19, 11, Partical::new(ParticalType::Fire));

    let mut seen_long_fire = false;
    for _ in 0..80 {
        update(&mut world);
        if has_fire_at_least(&world, 299) {
            seen_long_fire = true;
            break;
        }
    }
    assert!(
        seen_long_fire,
        "oil ignited by fire must burn with a long (>= 300) fire lifetime"
    );

    // Const contract: the oil fire band starts at or above the wood fire cap
    // (map.rs gives wood fire 100..=300) and stays inside 300..=600.
    assert!(*OIL_FIRE_LIFETIME.start() >= 300);
    assert!(*OIL_FIRE_LIFETIME.end() <= 600);
}

/// Oil carries fire: a flame lit at one end of an oil train marches along it
/// to the far end (oil ignites at 25 %/tick and each burning oil cell keeps
/// the fire alive for 300+ ticks).
#[test]
fn oil_carries_fire_along_a_train() {
    // The train outlives chunk (0,0): load the neighbour too, or the far end
    // of the scene would never exist.
    let mut world = test_world(15, &[(0, 0), (1, 0)]);

    for x in 15..45 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    for x in 20..41 {
        world.set_at(x, 11, Partical::new(ParticalType::Oil));
    }
    world.set_at(19, 11, Partical::new(ParticalType::Fire));

    for _ in 0..250 {
        update(&mut world);
    }

    assert_ne!(
        world.get_at(40, 11).map(|p| p.partical_type.clone()),
        Some(ParticalType::Oil),
        "fire must carry along the oil train to the far end"
    );
    assert!(
        count_type(&world, ParticalType::Oil) < 21,
        "the train must have burned"
    );
}

// --- Gunpowder -----------------------------------------------------------------

/// Gunpowder behaves like sand (falls and piles) and is inert until fire or
/// lava touches it: an unlit charge never explodes.
#[test]
fn gunpowder_piles_like_sand_and_is_inert_until_ignited() {
    let mut world = test_world(16, &[(0, 0), (1, 0)]);

    for x in 15..35 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    for x in 20..26 {
        for y in 20..24 {
            world.set_at(x, y, Partical::new(ParticalType::Gunpowder));
        }
    }

    for _ in 0..40 {
        update(&mut world);
    }

    // No ignition source: nothing exploded, nothing burned.
    assert_eq!(count_type(&world, ParticalType::Gunpowder), 24);
    assert_eq!(count_type(&world, ParticalType::Fire), 0);
    // The powder fell: none still hangs at the drop height.
    for x in 15..35 {
        for y in 18..24 {
            assert_ne!(
                world.get_at(x, y).map(|p| p.partical_type.clone()),
                Some(ParticalType::Gunpowder),
                "unlit powder must fall (({}, {}) still holds powder)",
                x,
                y
            );
        }
    }
}

/// A powder charge detonates when fire touches it, with readable blast rings:
/// fireball core (d² <= 4 -> Fire), cavity (d² <= 16 -> destructibles blown
/// out), push ring (loose material shoved outward), and a hard radius limit
/// (d² > 36 untouched). The charge is walled in so it cannot slide before the
/// blast; the scene has no other powder, so exactly one detonation occurs.
#[test]
fn gunpowder_detonates_on_fire_with_fireball_cavity_and_push() {
    let mut world = test_world(17, &[(0, 0)]);

    // Pedestal keeping the charge put (powder slides like sand unless its
    // down-diagonals are occupied).
    for x in 19..22 {
        world.set_at(x, 12, Partical::new(ParticalType::Rock));
    }
    world.set_at(20, 13, Partical::new(ParticalType::Gunpowder)); // charge
    world.set_at(19, 13, Partical::new(ParticalType::Fire)); // ignition

    // Ring probes at distance 1..6 along +x (and one beyond the radius).
    world.set_at(23, 13, Partical::new(ParticalType::Rock)); // d²=9  cavity
                                                             // Push probe: sand walled by rock below and on both down-diagonals so it
                                                             // cannot slide, with air beyond it to be shoved into.
    world.set_at(24, 12, Partical::new(ParticalType::Rock));
    world.set_at(26, 12, Partical::new(ParticalType::Rock));
    world.set_at(25, 12, Partical::new(ParticalType::Rock));
    world.set_at(25, 13, Partical::new(ParticalType::Sand)); // d²=25 push
    world.set_at(14, 13, Partical::new(ParticalType::Rock)); // d²=36 edge: stays
    world.set_at(13, 13, Partical::new(ParticalType::Rock)); // d²=49: untouched

    update(&mut world);

    assert_eq!(
        world.get_at(20, 13).unwrap().partical_type,
        ParticalType::Fire,
        "the charge itself becomes fire"
    );
    assert_eq!(
        world.get_at(21, 13).unwrap().partical_type,
        ParticalType::Fire,
        "fireball core (d²=1)"
    );
    assert_eq!(
        world.get_at(22, 13).unwrap().partical_type,
        ParticalType::Fire,
        "fireball core (d²=4)"
    );
    assert_eq!(
        world.get_at(23, 13).unwrap().partical_type,
        ParticalType::Air,
        "cavity ring (d²=9) blows rock out"
    );
    assert_eq!(
        world.get_at(25, 13).unwrap().partical_type,
        ParticalType::Air,
        "push ring empties the shove origin"
    );
    assert_eq!(
        world.get_at(28, 13).unwrap().partical_type,
        ParticalType::Sand,
        "push ring shoves loose material up to 3 cells outward"
    );
    assert_eq!(
        world.get_at(14, 13).unwrap().partical_type,
        ParticalType::Rock,
        "rock at the radius edge is not pushable — it stays"
    );
    assert_eq!(
        world.get_at(13, 13).unwrap().partical_type,
        ParticalType::Rock,
        "beyond the radius: untouched"
    );
}

/// Lava touches powder -> detonation (the same blast rules as fire).
#[test]
fn gunpowder_detonates_on_lava() {
    let mut world = test_world(18, &[(0, 0)]);

    // Lava walled in on its pedestal beside the charge, so it cannot ooze away
    // before the powder's ignition check runs.
    world.set_at(19, 12, Partical::new(ParticalType::Rock));
    world.set_at(18, 13, Partical::new(ParticalType::Rock)); // wall
    world.set_at(19, 13, Partical::new(ParticalType::Lava));
    world.set_at(20, 12, Partical::new(ParticalType::Rock));
    world.set_at(21, 12, Partical::new(ParticalType::Rock));
    world.set_at(20, 13, Partical::new(ParticalType::Gunpowder));
    world.set_at(23, 13, Partical::new(ParticalType::Rock)); // cavity probe

    update(&mut world);

    assert_eq!(
        world.get_at(20, 13).unwrap().partical_type,
        ParticalType::Fire,
        "lava must detonate the powder charge"
    );
    assert_eq!(
        world.get_at(23, 13).unwrap().partical_type,
        ParticalType::Air,
        "the lava-triggered blast clears its cavity"
    );
}

/// A powder train chain-detonates: each blast fuses the powder within radius,
/// and fused powder burns its fuse and explodes in sequence.
#[test]
fn gunpowder_chains_along_a_train() {
    // The train straddles the chunk (0,0)/(1,0) boundary, so the chain also
    // exercises cross-chunk fusing.
    let mut world = test_world(19, &[(0, 0), (1, 0)]);

    // Rock shelf under a 16-cell powder train; fire touches the near end.
    for x in 17..40 {
        world.set_at(x, 12, Partical::new(ParticalType::Rock));
    }
    for x in 20..36 {
        world.set_at(x, 13, Partical::new(ParticalType::Gunpowder));
    }
    world.set_at(19, 13, Partical::new(ParticalType::Fire));
    assert_eq!(count_type(&world, ParticalType::Gunpowder), 16);

    for _ in 0..40 {
        update(&mut world);
    }

    assert_eq!(
        count_type(&world, ParticalType::Gunpowder),
        0,
        "the whole train must chain-detonate"
    );
    assert_ne!(
        world.get_at(28, 13).unwrap().partical_type,
        ParticalType::Gunpowder
    );
}

/// The blast works across chunk boundaries: a charge at the edge of chunk
/// (0, 0) blows a cavity in chunk (1, 0) (the overwrite channel).
#[test]
fn gunpowder_blast_crosses_chunk_boundary() {
    let mut world = test_world(20, &[(0, 0), (1, 0)]);

    // Charge at the edge of chunk (0, 0) on a walled pedestal.
    world.set_at(29, 15, Partical::new(ParticalType::Rock));
    world.set_at(30, 15, Partical::new(ParticalType::Rock));
    world.set_at(31, 15, Partical::new(ParticalType::Rock));
    world.set_at(30, 16, Partical::new(ParticalType::Gunpowder));
    world.set_at(29, 16, Partical::new(ParticalType::Fire));
    // Cavity probe in the far chunk: rock at distance 4 (d²=16).
    world.set_at(34, 16, Partical::new(ParticalType::Rock));

    update(&mut world);

    assert_eq!(
        world.get_at(30, 16).unwrap().partical_type,
        ParticalType::Fire
    );
    assert_eq!(
        world.get_at(34, 16).unwrap().partical_type,
        ParticalType::Air,
        "the cavity must blow out cells in the neighbouring chunk"
    );
}

/// The blast handles acid and plant: the cavity ring blows them out like the
/// other destructible materials, and the push ring shoves the loose acid
/// outward like water and oil (plant, a static solid, stays put like wood —
/// but is cleared in the cavity).
#[test]
fn gunpowder_blast_clears_acid_and_plant() {
    let mut world = test_world(46, &[(0, 0)]);

    // Pedestal keeping the charge put (and the probes from sliding/falling
    // before the blast).
    for x in 15..29 {
        world.set_at(x, 12, Partical::new(ParticalType::Rock));
    }
    world.set_at(20, 13, Partical::new(ParticalType::Gunpowder)); // charge
    world.set_at(19, 13, Partical::new(ParticalType::Fire)); // ignition

    // Cavity probes (d² <= 16): acid at d²=10, plant at d²=5.
    world.set_at(23, 14, Partical::new(ParticalType::Acid));
    world.set_at(21, 15, Partical::new(ParticalType::Plant));

    // Push probe: acid at d²=18 (push ring), notched in rock so it cannot
    // ooze away on its own, with open air up-right to be shoved into.
    for (rx, ry) in [(22, 16), (24, 16), (22, 15), (24, 15), (23, 15)] {
        world.set_at(rx, ry, Partical::new(ParticalType::Rock));
    }
    world.set_at(23, 16, Partical::new(ParticalType::Acid));

    update(&mut world);

    assert_eq!(
        world.get_at(23, 14).unwrap().partical_type,
        ParticalType::Air,
        "the cavity ring blows out acid"
    );
    assert_eq!(
        world.get_at(21, 15).unwrap().partical_type,
        ParticalType::Air,
        "the cavity ring blows out plant"
    );
    assert_eq!(
        world.get_at(23, 16).unwrap().partical_type,
        ParticalType::Air,
        "the push ring empties the acid's origin cell"
    );
    assert_eq!(
        world.get_at(26, 19).unwrap().partical_type,
        ParticalType::Acid,
        "the push ring shoves loose acid up to 3 cells outward"
    );
}

// --- Lava ----------------------------------------------------------------------

/// Lava + water -> rock + smoke/steam: the lava cell cools to Rock, the water
/// cell boils away to Air, and a smoke puff rises from the interface.
#[test]
fn lava_plus_water_cools_to_rock_with_smoke() {
    let mut world = test_world(21, &[(0, 0)]);

    // Lava on a rock pedestal; water held in a notch beside it by a wall.
    world.set_at(21, 11, Partical::new(ParticalType::Rock));
    world.set_at(21, 12, Partical::new(ParticalType::Lava));
    world.set_at(22, 11, Partical::new(ParticalType::Rock));
    world.set_at(23, 12, Partical::new(ParticalType::Rock));
    world.set_at(22, 12, Partical::new(ParticalType::Water));

    update(&mut world);

    assert_eq!(
        world.get_at(21, 12).unwrap().partical_type,
        ParticalType::Rock,
        "lava touching water must cool to rock"
    );
    assert_eq!(
        world.get_at(22, 12).unwrap().partical_type,
        ParticalType::Air,
        "the water must boil away"
    );
    assert_eq!(
        world.get_at(21, 13).unwrap().partical_type,
        ParticalType::Smoke,
        "smoke/steam must rise from the interface"
    );
}

/// Lava sets fire to wood: walled in so it cannot ooze away, lava rolls its
/// 5 %/tick ignition dice against the adjacent wood column.
#[test]
fn lava_ignites_adjacent_wood() {
    let mut world = test_world(22, &[(0, 0)]);

    world.set_at(21, 12, Partical::new(ParticalType::Rock)); // lava pedestal
    world.set_at(20, 13, Partical::new(ParticalType::Rock)); // wall (keep lava put)
    world.set_at(21, 13, Partical::new(ParticalType::Lava));
    for y in 11..16 {
        world.set_at(22, y, Partical::new(ParticalType::Wood));
    }

    for _ in 0..200 {
        update(&mut world);
    }

    assert!(
        count_type(&world, ParticalType::Wood) < 5,
        "lava must ignite the wood it touches"
    );
}

/// Lava sets fire to plant — the §5 matrix cell (Lava row x Plant column):
/// plant burns like wood, so lava ignites it at the same 5 %/tick rate. Lava
/// is walled in on its pedestal so it cannot ooze away before the roll.
#[test]
fn lava_ignites_adjacent_plant() {
    let mut world = test_world(42, &[(0, 0)]);

    world.set_at(21, 12, Partical::new(ParticalType::Rock)); // lava pedestal
    world.set_at(20, 13, Partical::new(ParticalType::Rock)); // wall (keep lava put)
    world.set_at(21, 13, Partical::new(ParticalType::Lava));
    for y in 11..16 {
        world.set_at(22, y, Partical::new(ParticalType::Plant));
    }

    for _ in 0..200 {
        update(&mut world);
    }

    assert!(
        count_type(&world, ParticalType::Plant) < 5,
        "lava must ignite the plant it touches"
    );
}

/// Lava ignites oil easily (25 %/tick) and the burning pool carries fire.
#[test]
fn lava_ignites_adjacent_oil() {
    let mut world = test_world(23, &[(0, 0)]);

    // Rock shelf with an oil pool; lava walled in at the pool's edge.
    for x in 18..28 {
        world.set_at(x, 12, Partical::new(ParticalType::Rock));
    }
    world.set_at(18, 13, Partical::new(ParticalType::Rock));
    world.set_at(19, 13, Partical::new(ParticalType::Lava));
    for x in 20..26 {
        world.set_at(x, 13, Partical::new(ParticalType::Oil));
    }

    for _ in 0..60 {
        update(&mut world);
    }

    assert!(
        count_type(&world, ParticalType::Oil) < 6,
        "lava must ignite the oil pool"
    );
}

/// Lava is heavy and slow: it falls one cell per tick, then oozes sideways
/// once it lands (much slower than water's flow).
#[test]
fn lava_falls_and_oozes_slowly() {
    let mut world = test_world(24, &[(0, 0)]);

    for x in 15..35 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    world.set_at(24, 20, Partical::new(ParticalType::Lava));

    // Falls one cell per tick: 20 -> 11 takes 9 ticks.
    for _ in 0..15 {
        update(&mut world);
    }
    assert_eq!(
        world.get_at(24, 11).unwrap().partical_type,
        ParticalType::Lava,
        "lava must fall under gravity"
    );

    // On the floor it oozes sideways (half the time per tick): it must leave
    // its landing column within 40 more ticks.
    for _ in 0..40 {
        update(&mut world);
    }
    let oozed = (15..35).any(|x| {
        x != 24
            && world
                .get_at(x, 11)
                .map(|p| p.partical_type == ParticalType::Lava)
                .unwrap_or(false)
    });
    assert!(oozed, "lava must ooze sideways once it lands");
}

// ---------------------------------------------------------------------------
// Phase 2 — the corrosive & living family: Acid, Plant
// ---------------------------------------------------------------------------

// --- Acid ----------------------------------------------------------------------

/// Acid dissolves the rock it touches: the pillar is eaten down over time,
/// the acid is consumed by feeding (probabilistically — not every bite costs
/// an acid cell, so a pool eats a meaningful amount before it is used up),
/// and dissolving gives off smoke as gas feedback.
#[test]
fn acid_dissolves_rock_and_is_gradually_consumed() {
    let mut world = test_world(30, &[(0, 0)]);

    // Rock floor and pillar; an acid pool hugging the pillar.
    for x in 15..35 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    for y in 11..16 {
        world.set_at(24, y, Partical::new(ParticalType::Rock));
    }
    for x in 18..24 {
        for y in 11..15 {
            world.set_at(x, y, Partical::new(ParticalType::Acid));
        }
    }
    let rock0 = count_type(&world, ParticalType::Rock);
    let acid0 = count_type(&world, ParticalType::Acid);
    assert_eq!(acid0, 24);

    let mut saw_smoke = false;
    for _ in 0..400 {
        update(&mut world);
        if count_type(&world, ParticalType::Smoke) > 0 {
            saw_smoke = true;
        }
    }

    assert!(
        count_type(&world, ParticalType::Rock) < rock0,
        "acid must dissolve the rock it touches"
    );
    assert!(
        count_type(&world, ParticalType::Acid) < acid0,
        "dissolving must consume some acid"
    );
    assert!(
        count_type(&world, ParticalType::Acid) > 0,
        "consumption is probabilistic: a pool eats a meaningful amount, not all at once"
    );
    assert!(saw_smoke, "dissolving must give off smoke/gas feedback");
}

/// Water does NOT dilute or neutralise acid — the §5 matrix cell "diluted?
/// (v1: no)": acid in contact with water stays acid. This replaces the old
/// `acid_is_neutralised_by_water` test, which described the v0 behaviour
/// (acid -> water on contact) the plan's matrix rules out for v1.
///
/// The scene is rock-free on purpose: rock is on acid's menu, so a rock
/// container would be dissolved by the acid and leak the pools (the old
/// walled-basin scene relied on neutralisation to keep the walls intact).
/// Two pools on the world floor (y < 0 is solid) ooze toward each other and
/// meet; the acid passes through the contact untouched.
#[test]
fn acid_is_not_neutralised_by_water() {
    let mut world = test_world(31, &[(0, 0)]);

    // Water pool left, acid pool right, one cell of air between them.
    for x in 15..21 {
        for y in 0..3 {
            world.set_at(x, y, Partical::new(ParticalType::Water));
        }
    }
    for x in 22..27 {
        for y in 0..3 {
            world.set_at(x, y, Partical::new(ParticalType::Acid));
        }
    }
    assert_eq!(
        (
            count_type(&world, ParticalType::Water),
            count_type(&world, ParticalType::Acid)
        ),
        (18, 15)
    );

    for _ in 0..200 {
        update(&mut world);
    }

    assert_eq!(
        count_type(&world, ParticalType::Acid),
        15,
        "water must not dilute or neutralise acid (v1: no)"
    );
    assert_eq!(
        count_type(&world, ParticalType::Water),
        18,
        "the water itself is untouched by the acid"
    );
    assert_eq!(
        count_type(&world, ParticalType::Smoke),
        0,
        "no reaction between acid and water: no dissolve smoke"
    );

    // The pools must have met — the cell under test is acid *in contact*
    // with water, so verify the contact actually happened.
    let mut touching = false;
    for y in 0..8i32 {
        for x in 0..32i32 {
            if world
                .get_at(x, y)
                .map(|p| p.partical_type == ParticalType::Acid)
                .unwrap_or(false)
            {
                for (nx, ny) in [(x, y + 1), (x, y - 1), (x - 1, y), (x + 1, y)] {
                    if world
                        .get_at(nx, ny)
                        .map(|p| p.partical_type == ParticalType::Water)
                        .unwrap_or(false)
                    {
                        touching = true;
                    }
                }
            }
        }
    }
    assert!(
        touching,
        "the acid and water pools must have met (the interaction under test)"
    );
}

/// Acid dissolves oil — the §5 matrix cell (Oil row x Acid column, and its
/// mirror): oil is on acid's menu. A contained oil pool beside a deep acid
/// mass is eaten down to nothing, with smoke as gas feedback; the acid is
/// consumed by feeding but survives the meal.
#[test]
fn acid_dissolves_oil() {
    let mut world = test_world(43, &[(0, 0)]);

    // World floor (y < 0 is solid). A walled oil pool on the left; a deep
    // acid mass on the right, pressed against the pool's face. No sand (oil
    // would soak), no water (oil would float away).
    for y in 0..9 {
        world.set_at(14, y, Partical::new(ParticalType::Rock)); // pool left wall
    }
    for x in 15..25 {
        for y in 0..4 {
            world.set_at(x, y, Partical::new(ParticalType::Oil));
        }
    }
    for x in 25..32 {
        for y in 0..7 {
            world.set_at(x, y, Partical::new(ParticalType::Acid));
        }
    }

    let oil0 = count_type(&world, ParticalType::Oil);
    let acid0 = count_type(&world, ParticalType::Acid);
    assert_eq!((oil0, acid0), (40, 49));

    let mut saw_smoke = false;
    for _ in 0..800 {
        update(&mut world);
        if count_type(&world, ParticalType::Smoke) > 0 {
            saw_smoke = true;
        }
    }

    assert_eq!(
        count_type(&world, ParticalType::Oil),
        0,
        "acid must dissolve the oil pool it touches"
    );
    assert!(
        count_type(&world, ParticalType::Acid) < acid0,
        "dissolving oil consumes acid like any other meal"
    );
    assert!(
        count_type(&world, ParticalType::Acid) > 0,
        "a deep mass eats the pool without being used up"
    );
    assert!(saw_smoke, "dissolving oil gives off smoke/gas feedback");
}

/// Acid dissolves gunpowder — the §5 matrix cell (Gunpowder row x Acid
/// column, and its mirror). Unlike fire and lava, acid does not detonate the
/// powder: it is eaten down quietly, no blast.
#[test]
fn acid_dissolves_gunpowder() {
    let mut world = test_world(44, &[(0, 0)]);

    // Rock floor; a gunpowder pile (powder physics — it falls and piles) and
    // a deep acid mass beside it.
    for x in 10..45 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    for x in 15..22 {
        for y in 11..16 {
            world.set_at(x, y, Partical::new(ParticalType::Gunpowder));
        }
    }
    for x in 23..31 {
        for y in 11..18 {
            world.set_at(x, y, Partical::new(ParticalType::Acid));
        }
    }

    let gp0 = count_type(&world, ParticalType::Gunpowder);
    assert_eq!(gp0, 35);

    for _ in 0..800 {
        update(&mut world);
    }

    assert!(
        count_type(&world, ParticalType::Gunpowder) < gp0,
        "acid must dissolve the gunpowder it touches"
    );
    assert_eq!(
        count_type(&world, ParticalType::Fire),
        0,
        "acid must not detonate the powder — it dissolves it quietly"
    );
}

/// Acid dissolves wood — the §5 matrix cell (Acid row x Wood column). A wood
/// column standing on the world floor is eaten down by an acid mass pressed
/// against it. Same pinned-edge geometry as `plant_is_dissolved_by_acid`: the
/// mass's edge cells are pinned against the column, so every wood cell is
/// guaranteed to be dissolved.
#[test]
fn acid_dissolves_wood() {
    let mut world = test_world(45, &[(0, 0)]);

    // Wood column on the world floor (y < 0 is solid — wood is a static
    // solid, it neither falls nor grows here); a deep acid mass beside it, so
    // the column is dissolved well before the mass could be used up.
    for y in 0..3 {
        world.set_at(25, y, Partical::new(ParticalType::Wood));
    }
    for x in 15..25 {
        for y in 0..5 {
            world.set_at(x, y, Partical::new(ParticalType::Acid));
        }
    }
    assert_eq!(count_type(&world, ParticalType::Wood), 3);

    for _ in 0..800 {
        update(&mut world);
    }

    assert_eq!(
        count_type(&world, ParticalType::Wood),
        0,
        "acid must dissolve the wood column"
    );
}

/// Acid resists fire and lava: neither destroys it, and acid does not dissolve
/// them. The acid block is embedded in a lava pool resting on the world floor
/// (y < 0 is solid, so the pool cannot collapse) with fire pressed against it
/// — no water, no soluble material anywhere — so the only thing the tick can
/// do is the (non-)interaction under test. Both counts must be unchanged.
#[test]
fn acid_resists_fire_and_lava() {
    let mut world = test_world(32, &[(0, 0)]);

    // Lava pool on the world floor; an acid block embedded in it; fire in the
    // pool touching the acid.
    for x in 10..26 {
        for y in 0..2 {
            world.set_at(x, y, Partical::new(ParticalType::Lava));
        }
    }
    for x in 15..19 {
        for y in 0..2 {
            world.set_at(x, y, Partical::new(ParticalType::Acid));
        }
    }
    world.set_at(14, 1, Partical::new(ParticalType::Fire));

    // Pool 32, less the 8 acid cells and the fire notch that overwrite it.
    let lava0 = count_type(&world, ParticalType::Lava);
    let acid0 = count_type(&world, ParticalType::Acid);
    assert_eq!((lava0, acid0), (23, 8));

    for _ in 0..150 {
        update(&mut world);
    }

    assert_eq!(
        count_type(&world, ParticalType::Acid),
        acid0,
        "fire and lava must not destroy acid, and acid must not eat lava"
    );
    assert_eq!(
        count_type(&world, ParticalType::Lava),
        lava0,
        "acid resists lava: the lava pool is untouched"
    );
}

/// Acid flows exactly like water: the same 2×2 blob dropped from the same
/// height onto the same world floor (y < 0 is treated as solid — the only
/// surface acid cannot dissolve, since every solid material is on its menu)
/// must spread to exactly the same extent. Both share one flow simulator, the
/// same seeded streams and the same conserved particle count.
#[test]
fn acid_flows_exactly_like_water() {
    fn drop_blob_and_measure(t: ParticalType) -> (i32, usize) {
        let mut world = test_world(33, &[(0, 0)]);
        for dx in 0..2i32 {
            for dy in 0..2i32 {
                world.set_at(23 + dx, 20 + dy, Partical::new(t.clone()));
            }
        }
        for _ in 0..60 {
            update(&mut world);
        }
        let mut extent = 0i32;
        let mut count = 0usize;
        for y in 0..10i32 {
            for x in 0..32i32 {
                if world
                    .get_at(x, y)
                    .map(|p| p.partical_type == t)
                    .unwrap_or(false)
                {
                    extent = extent.max((x - 23).abs());
                    count += 1;
                }
            }
        }
        (extent, count)
    }

    let (water_extent, water_count) = drop_blob_and_measure(ParticalType::Water);
    let (acid_extent, acid_count) = drop_blob_and_measure(ParticalType::Acid);

    assert_eq!(water_count, 4, "scene sanity: the water blob is conserved");
    assert_eq!(
        acid_count, 4,
        "acid, like water, is conserved while it flows"
    );
    assert!(
        water_extent > 0,
        "scene sanity: the water blob must spread at all"
    );
    assert_eq!(
        acid_extent, water_extent,
        "acid must flow exactly like water (extent {} vs {})",
        acid_extent, water_extent
    );
}

/// Acid dissolves across chunk boundaries: a deep acid mass at the edge of
/// chunk (0, 0) eats a rock wall standing in chunk (1, 0) (the write_at
/// channel), and the smoke feedback lands in the far chunk too. The mass rests
/// on the world floor (y < 0 is solid, so nothing collapses) and is five rows
/// deep, so its wall-facing column stays charged: every wall cell keeps a
/// bitier pressed against it until it dissolves.
#[test]
fn acid_dissolves_across_chunk_boundary() {
    let mut world = test_world(34, &[(0, 0), (1, 0)]);

    // Acid mass hugging the x=31/32 boundary; rock wall in chunk (1, 0).
    for x in 25..32 {
        for y in 0..5 {
            world.set_at(x, y, Partical::new(ParticalType::Acid));
        }
    }
    for y in 0..3 {
        world.set_at(32, y, Partical::new(ParticalType::Rock));
    }

    let mut saw_smoke = false;
    for _ in 0..500 {
        update(&mut world);
        if count_type_in_rect(&world, 32, 0, 40, 30, ParticalType::Smoke) > 0 {
            saw_smoke = true;
        }
    }

    assert_eq!(
        count_type(&world, ParticalType::Rock),
        0,
        "acid must dissolve the rock wall across the chunk boundary"
    );
    assert!(
        saw_smoke,
        "the dissolve smoke must also land across the boundary"
    );
}

// --- Plant ---------------------------------------------------------------------

/// Plant grows into Air over water + sand — the §5 rule and the Water row x
/// Plant column ("grows") matrix cell: a seed touching both the water film
/// and the sand bed beneath it grows into the Air cell above. The plant cell
/// itself is not consumed, and neither the sand nor the water is replaced —
/// only Air becomes Plant. This replaces the old `plant_creeps_into_soil`
/// test, which described the v0 replace-behaviour (plant converting sand
/// cells) the plan's rule rules out.
#[test]
fn plant_grows_into_air_over_water_and_sand() {
    // The bed reaches into chunk (1, 0) — load both chunks or the far cells
    // would be silently dropped by `set_at`.
    let mut world = test_world(35, &[(0, 0), (1, 0)]);

    // Rock floor; a contained sand bed with a one-cell-deep water film
    // resting on it (walls keep the film — and the bed's angle of repose —
    // from shedding their edges).
    for x in 10..45 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    for y in 11..19 {
        world.set_at(12, y, Partical::new(ParticalType::Rock));
        world.set_at(40, y, Partical::new(ParticalType::Rock));
    }
    for x in 13..40 {
        for y in 11..15 {
            world.set_at(x, y, Partical::new(ParticalType::Sand));
        }
        world.set_at(x, 15, Partical::new(ParticalType::Water));
    }
    // Seeds resting in the film, each touching the sand bed below and the
    // water beside it, with Air above the film.
    for x in [18, 24, 30, 36] {
        world.set_at(x, 15, Partical::new(ParticalType::Plant));
    }

    let sand0 = count_type(&world, ParticalType::Sand);
    let water0 = count_type(&world, ParticalType::Water);
    let plant0 = count_type(&world, ParticalType::Plant);
    assert_eq!((sand0, water0, plant0), (108, 23, 4));

    for _ in 0..400 {
        update(&mut world);
    }

    let plant1 = count_type(&world, ParticalType::Plant);
    assert!(
        plant1 > plant0,
        "plant must grow into the air above the wet bed ({plant0} -> {plant1})"
    );
    assert!(
        count_type_in_rect(&world, 13, 16, 39, 18, ParticalType::Plant) > 0,
        "the growth must land in the Air cells above the film"
    );
    assert_eq!(
        count_type(&world, ParticalType::Sand),
        sand0,
        "growth must not replace the sand bed"
    );
    assert_eq!(
        count_type(&world, ParticalType::Water),
        water0,
        "growth must not replace the water film"
    );
}

/// The growth trigger is Water+Sand contact: a seed touching only dry sand
/// never grows (no water), while an identical seed touching the water film
/// and the sand bed grows into the air above it. This replaces the old
/// `plant_grows_more_readily_near_water` test, which measured the v0
/// replace-into-water rate the plan's rule rules out.
#[test]
fn plant_growth_needs_both_water_and_sand() {
    // The wet plot reaches into chunk (1, 0) — load both chunks.
    let mut world = test_world(36, &[(0, 0), (1, 0)]);

    // Shared rock floor.
    for x in 5..50 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }

    // Dry plot: sand bed + seed resting on it — the seed touches only sand,
    // never water, so under the §5 rule it must never grow.
    for x in 8..17 {
        for y in 11..14 {
            world.set_at(x, y, Partical::new(ParticalType::Sand));
        }
    }
    world.set_at(12, 14, Partical::new(ParticalType::Plant));

    // Wet plot: the same bed under a one-cell water film (walls keep the
    // film contained); the seed rests in the film, touching the sand bed
    // below and the water beside it, with air above.
    for y in 11..19 {
        world.set_at(24, y, Partical::new(ParticalType::Rock));
        world.set_at(42, y, Partical::new(ParticalType::Rock));
    }
    for x in 25..42 {
        for y in 11..14 {
            world.set_at(x, y, Partical::new(ParticalType::Sand));
        }
        world.set_at(x, 14, Partical::new(ParticalType::Water));
    }
    world.set_at(32, 14, Partical::new(ParticalType::Plant));

    for _ in 0..400 {
        update(&mut world);
    }

    let dry = count_type_in_rect(&world, 6, 11, 20, 20, ParticalType::Plant);
    let wet = count_type_in_rect(&world, 23, 11, 44, 20, ParticalType::Plant);
    assert_eq!(dry, 1, "a seed touching only dry sand must never grow");
    assert!(wet > 1, "a seed touching water AND sand grows into the air");
    assert_eq!(
        count_type_in_rect(&world, 25, 11, 41, 13, ParticalType::Sand),
        17 * 3,
        "the wet bed is untouched by growth"
    );
    assert_eq!(
        count_type_in_rect(&world, 25, 14, 41, 14, ParticalType::Water),
        16,
        "the water film is untouched by growth (the seed replaced one film cell)"
    );
}

/// Plant burns like wood: fire ignites a plant column and the column burns
/// down (the same 2 %/tick spread rate as wood).
#[test]
fn plant_burns_like_wood() {
    let mut world = test_world(37, &[(0, 0)]);

    for x in 15..35 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    for y in 11..18 {
        world.set_at(24, y, Partical::new(ParticalType::Plant));
    }
    world.set_at(23, 11, Partical::new(ParticalType::Fire));

    for _ in 0..400 {
        update(&mut world);
    }

    assert!(
        count_type(&world, ParticalType::Plant) < 7,
        "fire must burn the plant column down (like wood)"
    );
}

/// Acid dissolves plant: a plant column standing on the world floor is eaten
/// by an acid mass pressed against it. The mass's edge cells are pinned
/// against the column (each one's only soluble neighbour is a plant cell), so
/// every plant cell is guaranteed to be dissolved.
#[test]
fn plant_is_dissolved_by_acid() {
    let mut world = test_world(38, &[(0, 0)]);

    // Plant column on the world floor (plant is a static solid — it neither
    // falls nor grows here); a deep acid mass beside it, so the column is
    // dissolved well before the mass could be used up.
    for y in 0..3 {
        world.set_at(25, y, Partical::new(ParticalType::Plant));
    }
    for x in 15..25 {
        for y in 0..5 {
            world.set_at(x, y, Partical::new(ParticalType::Acid));
        }
    }

    for _ in 0..800 {
        update(&mut world);
    }

    assert_eq!(
        count_type(&world, ParticalType::Plant),
        0,
        "acid must dissolve the plant column"
    );
}

/// Plant growth crosses chunk boundaries: a seed at the right edge of the
/// sand bed in chunk (0, 0) — held in the water film by the bed's end —
/// grows into the Air cell across the boundary in chunk (1, 0) (the
/// write_at channel), exactly like the combustibles family. This replaces the
/// old version of the test, which grew into bed cells (the v0
/// replace-behaviour) instead of Air.
#[test]
fn plant_growth_crosses_chunk_boundary() {
    let mut world = test_world(39, &[(0, 0), (1, 0)]);

    // Rock floor + a sand bed that ENDS at the x=31/32 chunk boundary, with
    // a one-cell water film on it (a wall on the left keeps the film
    // contained). The bed's right edge is walled at x=32 up to the film line
    // (y <= 13) so the bed cannot shed its angle of repose — but the film
    // line itself (32, 14) stays open Air across the boundary. The seed
    // replaces the film's last cell at the bed's edge: it touches the sand
    // below and the water beside it, and its air neighbours are the cell
    // above and the open air across the boundary.
    for x in 15..45 {
        world.set_at(x, 10, Partical::new(ParticalType::Rock));
    }
    for y in 11..18 {
        world.set_at(19, y, Partical::new(ParticalType::Rock));
    }
    for y in 11..14 {
        world.set_at(32, y, Partical::new(ParticalType::Rock));
    }
    for x in 20..32 {
        for y in 11..14 {
            world.set_at(x, y, Partical::new(ParticalType::Sand));
        }
        world.set_at(x, 14, Partical::new(ParticalType::Water));
    }
    world.set_at(31, 14, Partical::new(ParticalType::Plant));

    for _ in 0..400 {
        update(&mut world);
    }

    let near = count_type_in_rect(&world, 20, 11, 31, 18, ParticalType::Plant);
    let far = count_type_in_rect(&world, 32, 11, 44, 18, ParticalType::Plant);
    assert!(near > 1, "the home chunk must grow too");
    assert!(
        far > 0,
        "plant growth must cross the chunk boundary into chunk (1, 0)"
    );
    assert_eq!(
        count_type_in_rect(&world, 20, 11, 31, 13, ParticalType::Sand),
        12 * 3,
        "the bed is untouched by growth"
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
/// column with fire on top (spread + expiry + smoke), a water disc beside
/// the column (the extinguish interaction), the Phase 2 combustibles family
/// (oil soak/float, powder blast + chain, lava cooling) and the Phase 2
/// corrosive/living family (acid dissolving — water no longer neutralises it —
/// and plant growing into air over water + sand across a chunk boundary).
/// Everything the sim draws from RNG —
/// velocities, spread rolls, lifetimes, colour jitter — comes from the seeded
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
        // Phase 2 combustion family: an oil pool, a powder charge lit by a
        // fire spark (blast + chain), and lava meeting water (cooling).
        paint_disc(&mut world, 30, 40, 4, ParticalType::Oil);
        paint_disc(&mut world, 60, 40, 3, ParticalType::Gunpowder);
        world.spawn_at(63, 40, ParticalType::Fire);
        paint_disc(&mut world, 45, 60, 3, ParticalType::Lava);
        paint_disc(&mut world, 48, 63, 3, ParticalType::Water);
        // Phase 2 corrosive/living family: an acid disc falling through the
        // scene (dissolving whatever it lands on; water no longer neutralises
        // it) and a plant disc lapped by the water disc (growth into air over
        // water + sand, across the boundary).
        paint_disc(&mut world, 35, 30, 3, ParticalType::Acid);
        paint_disc(&mut world, 52, 20, 3, ParticalType::Plant);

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

/// Spawn one particle at chunk-local `(lx, ly)` of chunk `(cx, cy)`, through
/// the world's seeded spawn stream (deterministic lifetime/colour, like every
/// other scripted spawn). Used by [`build_all_elements_world`].
#[cfg(test)]
fn bench_spawn_chunk(world: &mut World, cx: i32, cy: i32, lx: i32, ly: i32, t: ParticalType) {
    world.spawn_at(cx * CHUNK_SIZE as i32 + lx, cy * CHUNK_SIZE as i32 + ly, t);
}

/// Spawn a particle with a preset `lifetime` — a lit fuse. Fused gunpowder
/// burns one tick at a time and detonates when its fuse hits zero, whether or
/// not any fire ever reaches it, so fuse lengths schedule detonations across
/// the whole run. (The busy-world bench sets lifetimes the same way; the
/// colour stays seeded via [`World::spawn_at`], only the lifetime is pinned.)
#[cfg(test)]
fn bench_spawn_fused(
    world: &mut World,
    cx: i32,
    cy: i32,
    lx: i32,
    ly: i32,
    t: ParticalType,
    fuse: u32,
) {
    bench_spawn_chunk(world, cx, cy, lx, ly, t);
    if let Some(p) = world.get_mut_at(cx * CHUNK_SIZE as i32 + lx, cy * CHUNK_SIZE as i32 + ly) {
        p.lifetime = fuse;
    }
}

/// Builds the synthetic all-elements benchmark world: the same 16×13 chunk
/// grid (~52k particles) as [`build_busy_world`], but every one of the 12
/// elements is present and arranged so the Phase 2 reactions keep running for
/// a good part of the tick budget instead of finishing in the first stretch.
///
/// Every chunk rests on a **rock keel** at row 0: static and inert, it stops
/// the sand floor above it from sifting through the open rows of the chunk
/// below (powders fall across chunk boundaries), so each chunk keeps its own
/// floor, water, and kit for the whole run. The grid splits into alternating
/// **wet** and **dry** chunks (`(cx+cy)` parity), and each chunk carries a
/// small reactive kit:
///
/// Consumption is deliberately staggered so the reactions carry well into the
/// run instead of finishing in the first stretch. Oil ignites at 25 %/tick —
/// that is its nature — so the poured pools and the connected slick burn fast
/// and early; the oil buried deep in the sand bed never sees a flame and
/// survives. The gunpowder piles are lit fuses (`lifetime` pinned at spawn):
/// fused powder burns down one tick at a time and detonates on schedule, so
/// the blasts are spread across the whole run (~400 and ~4000 ticks in the
/// dry chunks, ~1500 in the wet) instead of chaining all at once, and each
/// chunk also keeps an inert reserve pile (fuse 6000, longer than the run) so
/// gunpowder survives to the end. The wood
/// palisades are the slow-burn backbone (2 %/tick creep), catching from the
/// sparks, the pool fires and the blast fire balls at different times. Acid is
/// poured in three ways: onto a rock rack (active dissolving that consumes the
/// acid), onto open water columns (it persists on the surface, creeping to the
/// basin edges), and sealed inside the floor under water — acid only swaps with
/// Air, so a pocket walled in by water can never be consumed.
///
/// * **Wet chunks** — sand floor with a sealed acid pocket, a water basin with
///   sand shores, two sand pillars rising through the basin with plant seeds
///   lapping water against their sides (growth), a plant bed beside a wood tree
///   on the east shore (plant burns like wood, so the tree fire chews through
///   both slowly), a rock rack over the west shore under an acid pour
///   (dissolving), a second acid pour over open basin columns (persists), lava
///   drops above the basin (cooling to rock + steam over the first ~20 ticks),
///   two shore lava blobs that ooze into the water — and across the chunk
///   boundary into the next dry chunk's oil field — and two lit-fuse powder
///   piles (the east one lights the plant bed and tree mid-run).
/// * **Dry chunks** — deep sand floor with buried oil, a scattered oil slick
///   plus two poured pools lit by two fire sparks, three wood palisades spread
///   through the chunk (slow 2 %/tick burn), three buried powder piles — two
///   lit fuses on a detonation schedule and one inert reserve — a sealed rock
///   vault holding lava over a wood layer (the lava ignites and burns the
///   wood, then oozes inside the vault; the roof keeps the blast craters'
///   cross-boundary water from reaching it, so the vault lava survives), and a
///   wood tree by the west fire spark.
/// Placement is fully deterministic: fixed coordinates, fixed iteration order,
/// hash-based scatter (no thread rng), and every particle goes through
/// [`World::spawn_at`]'s seeded stream. Chunks are inserted directly (no disk
/// access), so the world is fully deterministic.
#[cfg(test)]
fn build_all_elements_world() -> World {
    const CHUNKS_X: i32 = 16;
    const CHUNKS_Y: i32 = 13;

    let mut world = World::with_seed(0x5EED_B10B);

    for cx in 0..CHUNKS_X {
        for cy in 0..CHUNKS_Y {
            world.chunks.insert((cx, cy), Chunk::new_empty());
            let wet = (cx + cy) % 2 == 0;

            if wet {
                // --- floor: a rock keel at row 0, then sand rows 1..3. The
                // keel is static and inert, so it stops the sand floor above
                // it from sifting through the open rows of the chunk below
                // (powders fall across chunk boundaries — without the keel the
                // whole floor, and everything resting on it, would drain into
                // the next chunk down). ---
                for lx in 0..CHUNK_SIZE as i32 {
                    bench_spawn_chunk(&mut world, cx, cy, lx, 0, ParticalType::Rock);
                }
                for ly in 1..4i32 {
                    for lx in 0..CHUNK_SIZE as i32 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Sand);
                    }
                }
                // --- sealed acid pocket (columns 11..13, row 2): a water
                // column (rows 1..3, columns 10..14) replaces the sand bed
                // here, and the acid sits in the middle of it. Acid only swaps
                // with Air and water is acid-proof, so an acid cell walled in
                // by water on every side can never reach a soluble neighbour —
                // it is never consumed and survives to the end of the run. ---
                for ly in 1..4i32 {
                    for lx in 10..15i32 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Water);
                    }
                }
                for ly in 2..4i32 {
                    for lx in 11..14i32 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Acid);
                    }
                }
                // --- water basin (columns 7..23, rows 4..5) with sand shores
                // on both sides (rows 4..5) ---
                for ly in 4..6i32 {
                    for lx in 0..CHUNK_SIZE as i32 {
                        let t = if (7..24).contains(&lx) {
                            ParticalType::Water
                        } else {
                            ParticalType::Sand
                        };
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, t);
                    }
                }
                // --- two sand pillars rising through the basin, each with a
                // pair of plant seeds lapping water against its sides: the
                // seeds touch water + sand, so they grow into the air above ---
                for pillar_x in [9i32, 15] {
                    for ly in 4..6i32 {
                        bench_spawn_chunk(&mut world, cx, cy, pillar_x, ly, ParticalType::Sand);
                        bench_spawn_chunk(&mut world, cx, cy, pillar_x + 1, ly, ParticalType::Sand);
                    }
                    bench_spawn_chunk(&mut world, cx, cy, pillar_x - 1, 5, ParticalType::Plant);
                    bench_spawn_chunk(&mut world, cx, cy, pillar_x + 2, 5, ParticalType::Plant);
                }
                // --- plant bed beside the tree: dry fuel for the slow fire ---
                for ly in 7..10i32 {
                    for lx in 26..29i32 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Plant);
                    }
                }
                // --- static plant posts high on the east shore: no water or
                // sand neighbour, so they never grow; far from the tree fire
                // and the acid pour, so they never burn or dissolve — a plant
                // reserve that survives to the end of the run. ---
                for ly in 10..13i32 {
                    for lx in 24..26i32 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Plant);
                    }
                }
                // --- rock rack (acid food) over the west shore: a sparse
                // static grid the rack pour seeps through, dissolving on
                // contact until the acid is consumed. ---
                for ly in 6..11i32 {
                    for lx in 2..8i32 {
                        if (lx * 3 + ly * 5 + cx * 7 + cy * 11) % 7 < 2 {
                            bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Rock);
                        }
                    }
                }
                // --- acid pour onto the rack: active dissolving of the rack
                // and shore, consumed over a few hundred ticks. (An earlier
                // second pour sat on the open water surface and crept across
                // the basin, but acid that creeps to the edges dissolves the
                // shore and floor and seeps into the dry chunks, where it eats
                // the rock vaults — so the surface pour is gone; the sealed
                // pocket below and this local rack pour are the acid budget.) ---
                for ly in 11..13i32 {
                    for lx in 2..7i32 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Acid);
                    }
                }
                // --- lava drops above the basin (clear columns): they fall into
                // the water over the first ~20 ticks, cooling to rock + steam ---
                for ly in 17..19i32 {
                    for lx in 12..14i32 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Lava);
                    }
                }
                // --- shore lava: lands on the sand shelf and oozes toward the
                // basin, dripping into the water — and across the chunk boundary
                // into the neighbouring dry chunk's oil field ---
                bench_spawn_chunk(&mut world, cx, cy, 25, 9, ParticalType::Lava);
                bench_spawn_chunk(&mut world, cx, cy, 26, 14, ParticalType::Lava);
                // --- two gunpowder piles buried under the floor: fire burns
                // the surface but never reaches rows 1..2, so the fuses burn
                // down untouched. The lx 26 pile is lit (fuse ~1500): it
                // detonates mid-run, cratering the floor and dropping the
                // shore kit into it. The lx 18 pile is an inert reserve (fuse
                // 6000 > run length): it never detonates, so gunpowder survives
                // to the end. It sits > 6 cells from the lit pile, out of the
                // blast's chain-fuse reach. ---
                for ly in 1..3i32 {
                    bench_spawn_fused(&mut world, cx, cy, 26, ly, ParticalType::Gunpowder, 1500);
                    bench_spawn_fused(&mut world, cx, cy, 18, ly, ParticalType::Gunpowder, 6000);
                }
                // --- wood tree on the east shore + two fire sparks: the tree
                // and the plant bed burn slowly (2 %/tick), well clear of the
                // water (rows 4..5), so the fire is not snuffed ---
                for ly in 6..14i32 {
                    bench_spawn_chunk(&mut world, cx, cy, 29, ly, ParticalType::Wood);
                }
                bench_spawn_chunk(&mut world, cx, cy, 30, 6, ParticalType::Fire);
                bench_spawn_chunk(&mut world, cx, cy, 28, 10, ParticalType::Fire);
                // --- smoke puffs ---
                bench_spawn_chunk(&mut world, cx, cy, 6, 15, ParticalType::Smoke);
                bench_spawn_chunk(&mut world, cx, cy, 18, 20, ParticalType::Smoke);
                bench_spawn_chunk(&mut world, cx, cy, 24, 17, ParticalType::Smoke);
            } else {
                // --- floor: rock keel at row 0 (see the wet-chunk note), then
                // deep sand rows 1..4 ---
                for lx in 0..CHUNK_SIZE as i32 {
                    bench_spawn_chunk(&mut world, cx, cy, lx, 0, ParticalType::Rock);
                }
                for ly in 1..5i32 {
                    for lx in 0..CHUNK_SIZE as i32 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Sand);
                    }
                }
                // --- rock-sealed oil capsule (columns 20..23, rows 1..2): an
                // oil block walled in by the vault's east wall, rock and the
                // keel. With no sand neighbour the oil can never soak away, and
                // with rock above it it can never ooze out — buried oil migrates
                // up through the bed and burns, but a sealed capsule is static
                // and survives to the end of the run. (The late lx 28 blast
                // craters the capsule's east rock side, but the oil stays put:
                // nothing makes it flow into open air.) ---
                for ly in 1..3i32 {
                    for lx in 20..24i32 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Oil);
                    }
                }
                for ly in 1..3i32 {
                    bench_spawn_chunk(&mut world, cx, cy, 24, ly, ParticalType::Rock);
                }
                for lx in 20..24i32 {
                    bench_spawn_chunk(&mut world, cx, cy, lx, 3, ParticalType::Rock);
                }
                // --- oil slick scattered on the sand surface: disconnected
                // cells only ignite when a fire or oozy lava front reaches
                // them, so the slick burns in staggered pulses instead of all
                // at once. Oil also soaks into the sand (5 %/tick), turning
                // the floor beneath the field into slow-burning fuel. ---
                for lx in 2..30i32 {
                    if (lx * 5 + cx * 3 + cy * 7) % 4 == 0 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, 6, ParticalType::Oil);
                    }
                }
                // --- two poured oil pools: the fast, early burn (a spark
                // lights them within a few ticks) ---
                for ly in 6..8i32 {
                    for lx in 3..8i32 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Oil);
                    }
                    for lx in 28..31i32 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Oil);
                    }
                }
                // --- wood palisades: the slow-burn backbone (2 %/tick spread).
                // They catch from the sparks, the pool fires, blast fire balls
                // and oozing lava at different times, and burn for hundreds of
                // ticks each, so wood fire carries well into the run. ---
                for ly in 6..11i32 {
                    for palisade_x in [10i32, 20, 26] {
                        bench_spawn_chunk(&mut world, cx, cy, palisade_x, ly, ParticalType::Wood);
                        bench_spawn_chunk(
                            &mut world,
                            cx,
                            cy,
                            palisade_x + 1,
                            ly,
                            ParticalType::Wood,
                        );
                    }
                }
                // --- three gunpowder piles buried under the floor, scheduled
                // across the run: the lx 4 pile is lit (fuse ~400, early-mid
                // run), the lx 28 pile is lit late (fuse ~4000, final stretch),
                // and the lx 16 pile is an inert reserve (fuse 6000 > run
                // length) that never detonates, so gunpowder survives to the
                // end. All three are buried at rows 1..2 in the sand bed: fire
                // can never reach them early, so the fuse schedule holds, and
                // with no air neighbour a buried cell cannot slide around —
                // gunpowder spreads like sand, and a spreading reserve could
                // wander into a lit pile's chain-fuse radius and detonate. The
                // blasts crater the floor and drop the surface kit into it.
                // ---
                for ly in 1..3i32 {
                    bench_spawn_fused(&mut world, cx, cy, 4, ly, ParticalType::Gunpowder, 400);
                    bench_spawn_fused(&mut world, cx, cy, 28, ly, ParticalType::Gunpowder, 4000);
                    bench_spawn_fused(&mut world, cx, cy, 11, ly, ParticalType::Gunpowder, 6000);
                }
                // --- sealed rock vault (columns 15..18), keel-based: walls at
                // lx 14 and 19 (rows 1..9) plus a roof at row 10 hold a lava
                // block resting directly on the keel. The keel is the world
                // floor (solid), so the contained lava physically cannot
                // escape downwards; an earlier design stacked the lava on a
                // wood layer over the sand floor, and the lava eventually
                // broke through the floor and flooded the bed. The roof also
                // keeps the blast craters' cross-boundary water (which seeps
                // through the floor in the later runs) from reaching the lava.
                // ---
                for ly in 1..10i32 {
                    bench_spawn_chunk(&mut world, cx, cy, 14, ly, ParticalType::Rock);
                    bench_spawn_chunk(&mut world, cx, cy, 19, ly, ParticalType::Rock);
                }
                for lx in 14..20i32 {
                    bench_spawn_chunk(&mut world, cx, cy, lx, 10, ParticalType::Rock);
                }
                for ly in 1..5i32 {
                    for lx in 15..19i32 {
                        bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Lava);
                    }
                }
                // --- wood tree on the west side, next to a fire spark ---
                for ly in 6..14i32 {
                    bench_spawn_chunk(&mut world, cx, cy, 1, ly, ParticalType::Wood);
                }
                // --- fire sparks: one beside the tree and west pool, one beside
                // the east palisade and pool. They ignite their neighbours
                // within a few ticks; the pool fires and blast fire balls then
                // chase the slick, and the wood creep carries ignition onward. ---
                bench_spawn_chunk(&mut world, cx, cy, 2, 6, ParticalType::Fire);
                bench_spawn_chunk(&mut world, cx, cy, 28, 6, ParticalType::Fire);
                // --- smoke puffs ---
                bench_spawn_chunk(&mut world, cx, cy, 7, 16, ParticalType::Smoke);
                bench_spawn_chunk(&mut world, cx, cy, 17, 22, ParticalType::Smoke);
                bench_spawn_chunk(&mut world, cx, cy, 23, 18, ParticalType::Smoke);
            }
            // --- inert rock ballast: static rock scattered in the empty sky
            // band (rows 25..30, above every structure, reaction and smoke
            // puff) so the world carries the same ~52k particle load as
            // perf_bench_busy_world (52,416) without touching any reaction.
            // Rock is never simulated, so the ballast neither falls nor burns;
            // the scatter is deterministic (11 distinct cells per chunk — the
            // coprime column step 11 keeps the columns distinct). ---
            for k in 0..11i32 {
                let lx = (cx * 13 + cy * 7 + k * 11) % CHUNK_SIZE as i32;
                let ly = 25 + (k + cx + cy) % 6;
                bench_spawn_chunk(&mut world, cx, cy, lx, ly, ParticalType::Rock);
            }
        }
    }

    world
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
        overwrites: Vec::new(),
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
                ParticalType::Oil => simulate_oil(&mut ctx, wx, wy),
                ParticalType::Gunpowder => simulate_gunpowder(&mut ctx, wx, wy),
                ParticalType::Lava => simulate_lava(&mut ctx, wx, wy),
                ParticalType::Acid => simulate_acid(&mut ctx, wx, wy),
                ParticalType::Plant => simulate_plant(&mut ctx, wx, wy),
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

/// Print a whole-world census of all 12 element types under `label`.
#[cfg(test)]
fn print_element_census(label: &str, world: &World) {
    eprintln!("perf_bench_busy_all_elements {label} census:");
    for t in [
        ParticalType::Air,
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
    ] {
        eprintln!("  {:<10} {}", t.name(), count_type(world, t));
    }
}

/// All-element throughput: the same 208-chunk, ~52k-particle scale as
/// `perf_bench_busy_world`, but every one of the 12 elements is placed and
/// arranged (see [`build_all_elements_world`]) so the Phase 2 reactions — oil
/// fires, gunpowder chains, lava flows and cooling, acid baths, plant growth
/// and burning — keep running for a good part of the tick budget instead of
/// finishing in the first stretch.
///
/// This bench only measures and prints: **no performance limit is encoded
/// here**. The coordinator compares the average ms/tick against the 2.0 ms
/// budget, and reads the slowest-single-step and end-state census lines to
/// check that the reactive mix survived the run.
#[test]
#[ignore]
fn perf_bench_busy_all_elements() {
    eprintln!("power throttling disabled: {}", disable_power_throttling());
    use std::time::Instant;

    const CHUNKS_X: i32 = 16;
    const CHUNKS_Y: i32 = 13; // 208 chunks

    // Same tick budget as the other benches: TICKS env override, 5000 default.
    let ticks: u32 = match std::env::var("TICKS") {
        Ok(v) => v.trim().parse().unwrap_or_else(|_| {
            panic!("perf_bench_busy_all_elements: TICKS env var is not a number: {v:?}")
        }),
        Err(_) => 5000,
    };

    let mut world = build_all_elements_world();

    eprintln!(
        "perf_bench_busy_all_elements: {} chunks, TICKS={ticks}",
        CHUNKS_X * CHUNKS_Y
    );
    print_element_census("initial", &world);

    // Warm-up ticks: rayon pool spin-up, page faults, cache warming.
    for _ in 0..5 {
        update(&mut world);
    }

    // Time every tick individually as well as the whole run: a large gunpowder
    // blast or a field of plants growing could hide in the average, so the
    // slowest single step is reported next to the average.
    let mut worst_ms = 0.0f64;
    let mut worst_tick = 0u32;
    let start = Instant::now();
    for tick in 0..ticks {
        let t0 = Instant::now();
        update(&mut world);
        let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
        if dt_ms > worst_ms {
            worst_ms = dt_ms;
            worst_tick = tick;
        }
    }
    let elapsed = start.elapsed();

    let ms_per_tick = elapsed.as_secs_f64() * 1000.0 / ticks as f64;
    eprintln!(
        "perf_bench_busy_all_elements: {:.3} ms/tick over {} ticks ({:.2?} total)",
        ms_per_tick, ticks, elapsed
    );
    eprintln!(
        "perf_bench_busy_all_elements: slowest single step {:.3} ms (tick {})",
        worst_ms, worst_tick
    );
    print_element_census("end-state", &world);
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
// appended temporarily to src/sim.rs tests for debugging
