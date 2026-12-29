use std::collections::HashMap;

use rand::RngExt;
use rayon::prelude::*;

use crate::chunk::{Chunk, CHUNK_SIZE};
use crate::map::{Partical, ParticalType};
use crate::world::World;

const MAX_VELOCITY: f32 = 20.0;

// ---------------------------------------------------------------------------
// Bresenham line — integer only, no floating point
// ---------------------------------------------------------------------------

fn line(x0: i32, y0: i32, x1: i32, y1: i32) -> Vec<(i32, i32)> {
    let mut result = Vec::with_capacity(24);

    let dx = (x1 - x0).abs();
    let dy = (y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };

    let mut x = x0;
    let mut y = y0;
    let mut err = dx - dy;

    while x != x1 || y != y1 {
        result.push((x, y));
        let e2 = 2 * err;
        if e2 > -dy {
            err -= dy;
            x += sx;
        }
        if e2 < dx {
            err += dx;
            y += sy;
        }
    }
    result.push((x1, y1));
    result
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

fn apply_force(ctx: &mut ChunkCtx, wx: i32, wy: i32) -> Vec<(i32, i32)> {
    const GRAVITY: f32 = 1.0;

    let p = ctx.get_mut_at(wx, wy).unwrap();
    p.velocity.vy -= GRAVITY;
    p.velocity.vy = p.velocity.vy.clamp(-MAX_VELOCITY, MAX_VELOCITY);
    p.velocity.vx = p.velocity.vx.clamp(-MAX_VELOCITY, MAX_VELOCITY);

    let dest_x = wx + p.velocity.vx as i32;
    let dest_y = wy + p.velocity.vy as i32;
    line(wx, wy, dest_x, dest_y)
}

// ---------------------------------------------------------------------------
// Particle simulators
// ---------------------------------------------------------------------------

fn simulate_sand(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    let is_occupied_down = !ctx.is_available(wx, wy - 1);
    let is_occupied_down_left = !ctx.is_available(wx - 1, wy - 1);
    let is_occupied_down_right = !ctx.is_available(wx + 1, wy - 1);

    {
        let p = ctx.get_mut_at(wx, wy).unwrap();
        if is_occupied_down {
            p.velocity.vy = 0.0;
            match (is_occupied_down_left, is_occupied_down_right) {
                (true, false) => {
                    p.velocity.vx += 1.0 * rand::rng().random_range(1..=3) as f32;
                }
                (false, true) => {
                    p.velocity.vx += -1.0 * rand::rng().random_range(1..=3) as f32;
                }
                (false, false) => {
                    if rand::rng().random_bool(0.5) {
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

    let path = apply_force(ctx, wx, wy);
    for window in path.windows(2) {
        let (x1, y1) = window[0];
        let (x2, y2) = window[1];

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

        if ctx.swap_checked(x1, y1, x2, y2).is_some() {
            continue;
        } else {
            return;
        }
    }
}

fn simulate_water(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    let is_occupied_down = !ctx.is_available(wx, wy - 1);
    let is_occupied_down_left = !ctx.is_available(wx - 1, wy - 1);
    let is_occupied_down_right = !ctx.is_available(wx + 1, wy - 1);
    let is_occupied_left = !ctx.is_available(wx - 1, wy);
    let is_occupied_right = !ctx.is_available(wx + 1, wy);

    {
        let p = ctx.get_mut_at(wx, wy).unwrap();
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
                        if rand::rng().random_bool(0.5) {
                            p.velocity.vx += 1.0;
                        } else {
                            p.velocity.vx += -1.0;
                        }
                    }
                }
                (false, true, true, true) => {
                    p.velocity.vx += -1.0 * rand::rng().random_range(1..=2) as f32;
                }
                (true, true, true, false) => {
                    p.velocity.vx += 1.0 * rand::rng().random_range(1..=2) as f32;
                }
                (_, false, false, _) => {
                    if rand::rng().random_bool(0.5) {
                        p.velocity.vx += 1.0;
                    } else {
                        p.velocity.vx += -1.0;
                    }
                }
                (_, true, false, _) => {
                    p.velocity.vx = 1.0 * rand::rng().random_range(1..=2) as f32;
                }
                (_, false, true, _) => {
                    p.velocity.vx = -1.0 * rand::rng().random_range(1..=2) as f32;
                }
                (true, true, true, true) => {
                    p.velocity.vx = 0.0;
                    p.velocity.vy = 0.0;
                    return;
                }
            }
        }
    }

    let path = apply_force(ctx, wx, wy);
    for window in path.windows(2) {
        let (x1, y1) = window[0];
        let (x2, y2) = window[1];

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

        if ctx.swap_checked(x1, y1, x2, y2).is_some() {
            continue;
        } else {
            return;
        }
    }
}

fn simulate_smoke(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    // 1. Lifetime decay
    {
        let p = ctx.get_mut_at(wx, wy).unwrap();
        if p.lifetime == 0 {
            *p = Partical::new(ParticalType::Air);
            return;
        }
        p.lifetime -= 1;
        if p.lifetime == 0 {
            *p = Partical::new(ParticalType::Air);
            return;
        }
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
    let diags = if rand::rng().random_bool(0.5) {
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
    if rand::rng().random_bool(0.3) {
        let side = if rand::rng().random_bool(0.5) { wx - 1 } else { wx + 1 };
        if ctx.is_available(side, wy) {
            ctx.swap_checked(wx, wy, side, wy);
        }
    }
}

fn simulate_fire(ctx: &mut ChunkCtx, wx: i32, wy: i32) {
    // 1. Lifetime decay
    {
        let p = ctx.get_mut_at(wx, wy).unwrap();
        if p.lifetime == 0 {
            *p = Partical::new(ParticalType::Air);
            return;
        }
        p.lifetime -= 1;
        if p.lifetime == 0 {
            *p = Partical::new(ParticalType::Air);
            return;
        }
    }

    // 2. Spread to adjacent wood — 2% chance per neighbour
    for (nx, ny) in [(wx, wy + 1), (wx, wy - 1), (wx - 1, wy), (wx + 1, wy)] {
        let is_wood = ctx
            .get_at(nx, ny)
            .map(|n| n.partical_type == ParticalType::Wood)
            .unwrap_or(false);
        if is_wood && rand::rng().random_bool(0.02) {
            ctx.set_at(nx, ny, Partical::new(ParticalType::Fire));
        }
    }

    // 3. Produce smoke above — 15% chance
    let above_is_air = ctx
        .get_at(wx, wy + 1)
        .map(|a| a.partical_type == ParticalType::Air)
        .unwrap_or(false);
    if above_is_air && rand::rng().random_bool(0.15) {
        let mut smoke = Partical::new(ParticalType::Smoke);
        smoke.is_updated = true; // prevent double-simulation on birth tick
        ctx.set_at(wx, wy + 1, smoke);
    }

    // 4. Colour flicker
    if let Some(p) = ctx.get_mut_at(wx, wy) {
        p.color = [
            (226u8).saturating_add_signed(rand::rng().random_range(-20i8..20)),
            (88u8).saturating_add_signed(rand::rng().random_range(-20i8..20)),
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
) -> Vec<((i32, i32), u16, u16, Partical)> {
    let mut ctx = ChunkCtx {
        chunk,
        coord,
        others,
        outgoing: Vec::new(),
        outgoing_view: HashMap::new(),
    };

    for ly in 0..CHUNK_SIZE {
        for lx in 0..CHUNK_SIZE {
            let wx = coord.0 * CHUNK_SIZE as i32 + lx as i32;
            let wy = coord.1 * CHUNK_SIZE as i32 + ly as i32;

            let idx = lx + ly * CHUNK_SIZE;
            let ptype = ctx.chunk.cells[idx].partical_type.clone();
            let is_updated = ctx.chunk.cells[idx].is_updated;

            if is_updated {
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

// ---------------------------------------------------------------------------
// update — 4-pass checkerboard rayon parallelism
// ---------------------------------------------------------------------------

pub fn update(world: &mut World) {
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

        // Parallel: each pass chunk simulates independently, reads idle chunks.
        let all_outgoing: Vec<Vec<((i32, i32), u16, u16, Partical)>> = pass_vec
            .par_iter_mut()
            .map(|(coord, chunk)| simulate_chunk(chunk, *coord, &others))
            .collect();

        // Merge pass chunks back into others.
        for (coord, chunk) in pass_vec {
            others.insert(coord, chunk);
        }

        // Apply cross-chunk moves. Only write to Air cells to avoid particle duplication.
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
                chunk.cells[lx as usize + ly as usize * CHUNK_SIZE] = p;
            }
        }

        world.chunks = others;
    }

    // Reset is_updated flags for next frame.
    for chunk in world.chunks.values_mut() {
        for p in chunk.cells.iter_mut() {
            p.is_updated = false;
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn fire_with_lifetime_1_becomes_air_after_update() {
    use crate::chunk::CHUNK_SIZE;
    use crate::map::{Partical, ParticalType};
    use crate::world::World;

    let mut world = World::new();
    world.ensure_chunk((0, 0));
    world.ensure_chunk((0, 1)); // fire may try to spawn smoke above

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
    use crate::chunk::CHUNK_SIZE;
    use crate::map::{Partical, ParticalType};
    use crate::world::World;

    let mut world = World::new();
    world.ensure_chunk((0, 0));
    world.ensure_chunk((0, 1)); // smoke may try to rise into this chunk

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
    use std::collections::HashMap;
    use crate::chunk::{Chunk, CHUNK_SIZE};
    use crate::map::{Partical, ParticalType};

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
    };

    let path = apply_force(&mut ctx, wx, wy);

    let last = path.last().unwrap();
    let dx = (last.0 - wx).abs();
    let dy = (last.1 - wy).abs();
    assert!(
        dx <= MAX_VELOCITY as i32,
        "vx not clamped: dx={}",
        dx
    );
    assert!(
        dy <= MAX_VELOCITY as i32,
        "vy not clamped: dy={}",
        dy
    );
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
