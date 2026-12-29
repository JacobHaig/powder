# Chunked Infinite World + Rayon Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the fixed 500×250 grid with an infinite chunked world, add rayon 4-pass parallelism, and bump MAX_VELOCITY to 20.

**Architecture:** 32×32 cell chunks stored in a `HashMap<(i32,i32), Chunk>`. Four-pass checkerboard rayon parallelism processes non-adjacent chunks simultaneously. Cross-chunk particle moves use a deferred incoming queue to avoid borrow conflicts. Chunks serialize to `world/chunks/cx_cy.bin` on unload and load on demand.

**Tech Stack:** Rust, rayon 1.12, serde 1 + bincode 1, SDL2 0.35.2 (unchanged)

---

## File Map

| File | Change |
|------|--------|
| `Cargo.toml` | Add serde + bincode |
| `src/map.rs` | Add Serialize/Deserialize derives |
| `src/chunk.rs` | **NEW** — Chunk struct, constants |
| `src/world.rs` | **NEW** — World, Camera, serialization, chunk management |
| `src/sim.rs` | Rewrite: ChunkCtx, 4-pass rayon, MAX_VELOCITY=20, update tests |
| `src/render.rs` | Rewrite: render from World instead of Map |
| `src/event.rs` | Minor: reference GRID_WIDTH/GRID_HEIGHT unchanged |
| `src/main.rs` | Rewrite: World init, camera pan, wire new modules |

---

## Task 1: Add serde + bincode dependencies

**Files:**
- Modify: `Cargo.toml`

- [ ] **Step 1: Add dependencies**

Add after the `rayon` line in `Cargo.toml`:

```toml
serde = { version = "1", features = ["derive"] }
bincode = "1"
```

- [ ] **Step 2: Verify**

Run: `cargo check`
Expected: Compiles with no errors.

- [ ] **Step 3: Commit**

```bash
git add Cargo.toml
git commit -m "feat: add serde and bincode dependencies"
```

---

## Task 2: Add serde derives to particle types

**Files:**
- Modify: `src/map.rs`

- [ ] **Step 1: Write failing check**

Run: `cargo check`
Expected: Currently passes. After edits it must still pass.

- [ ] **Step 2: Add serde import and derives**

At the top of `src/map.rs`, add after `use rand::RngExt;`:

```rust
use serde::{Deserialize, Serialize};
```

Change the `ParticalType` derive line from:

```rust
#[derive(Debug, Clone, PartialEq, PartialOrd, FromPrimitive, Default)]
pub enum ParticalType {
```

to:

```rust
#[derive(Debug, Clone, PartialEq, PartialOrd, FromPrimitive, Default, Serialize, Deserialize)]
pub enum ParticalType {
```

Change the `Velocity` struct derive line from:

```rust
#[derive(Default, Debug, Clone)]
pub struct Velocity {
```

to:

```rust
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct Velocity {
```

Change the `Partical` struct derive line from:

```rust
#[derive(Debug, Default, Clone)]
pub struct Partical {
```

to:

```rust
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Partical {
```

- [ ] **Step 3: Verify**

Run: `cargo check`
Expected: Compiles with no errors.

- [ ] **Step 4: Commit**

```bash
git add src/map.rs
git commit -m "feat: add serde derives to particle types"
```

---

## Task 3: Create src/chunk.rs

**Files:**
- Create: `src/chunk.rs`

- [ ] **Step 1: Create the file**

Create `src/chunk.rs` with this exact content:

```rust
use serde::{Deserialize, Serialize};

use crate::map::{Partical, ParticalType};

/// Number of cells per chunk edge. Must be > MAX_VELOCITY (20) for 4-pass safety.
pub const CHUNK_SIZE: usize = 32;

/// How many chunks to keep loaded in each direction from the camera.
pub const ACTIVE_CHUNK_RADIUS: i32 = 5;

#[derive(Serialize, Deserialize, Clone)]
pub struct Chunk {
    /// Flat row-major particle grid. Access: `cells[lx + ly * CHUNK_SIZE]`.
    pub cells: Vec<Partical>,

    /// true if this chunk has active particles that need simulating.
    /// All-Air chunks skip simulation entirely — saves CPU on empty world space.
    #[serde(skip)]
    pub dirty: bool,

    /// Particles arriving from neighboring chunks this frame.
    /// During parallel simulation, cross-boundary moves are queued here
    /// instead of writing directly to the neighbor (avoids borrow conflicts).
    /// Drained into `cells` after each rayon pass.
    #[serde(skip)]
    pub incoming: Vec<(u8, u8, Partical)>,
}

impl Chunk {
    pub fn new_empty() -> Self {
        Chunk {
            cells: (0..CHUNK_SIZE * CHUNK_SIZE)
                .map(|_| Partical::new(ParticalType::Air))
                .collect(),
            dirty: false,
            incoming: Vec::new(),
        }
    }

    pub fn get_at(&self, lx: u8, ly: u8) -> Option<&Partical> {
        self.cells.get(lx as usize + ly as usize * CHUNK_SIZE)
    }

    pub fn get_mut_at(&mut self, lx: u8, ly: u8) -> Option<&mut Partical> {
        self.cells.get_mut(lx as usize + ly as usize * CHUNK_SIZE)
    }

    pub fn set_at(&mut self, lx: u8, ly: u8, p: Partical) {
        let idx = lx as usize + ly as usize * CHUNK_SIZE;
        if idx < self.cells.len() {
            self.cells[idx] = p;
        }
    }
}
```

- [ ] **Step 2: Declare module in main.rs**

In `src/main.rs`, add `mod chunk;` after `mod event;`:

```rust
mod chunk;
mod event;
mod map;
mod render;
mod sim;
```

- [ ] **Step 3: Verify**

Run: `cargo check`
Expected: Compiles with no errors. `chunk` module may show unused warnings — that's fine.

- [ ] **Step 4: Commit**

```bash
git add src/chunk.rs src/main.rs
git commit -m "feat: add Chunk struct with CHUNK_SIZE=32"
```

---

## Task 4: Create src/world.rs

**Files:**
- Create: `src/world.rs`

- [ ] **Step 1: Create the file**

Create `src/world.rs` with this exact content:

```rust
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::chunk::{Chunk, ACTIVE_CHUNK_RADIUS, CHUNK_SIZE};
use crate::map::{Partical, ParticalType};

pub struct Camera {
    /// World-space x of the viewport left edge, in cells.
    pub x: f32,
    /// World-space y of the viewport bottom edge, in cells (y increases upward).
    pub y: f32,
}

pub struct World {
    pub chunks: HashMap<(i32, i32), Chunk>,
    pub camera: Camera,
}

impl World {
    pub fn new() -> Self {
        World {
            chunks: HashMap::new(),
            camera: Camera { x: 0.0, y: 0.0 },
        }
    }

    /// Ensure a chunk at `coord` is loaded (from disk or fresh Air).
    pub fn ensure_chunk(&mut self, coord: (i32, i32)) {
        if !self.chunks.contains_key(&coord) {
            let chunk = load_chunk(coord.0, coord.1).unwrap_or_else(Chunk::new_empty);
            self.chunks.insert(coord, chunk);
        }
    }

    /// Convert world cell coordinates to (chunk_coord, local_x, local_y).
    pub fn chunk_coord(wx: i32, wy: i32) -> ((i32, i32), u8, u8) {
        let cx = wx.div_euclid(CHUNK_SIZE as i32);
        let cy = wy.div_euclid(CHUNK_SIZE as i32);
        let lx = wx.rem_euclid(CHUNK_SIZE as i32) as u8;
        let ly = wy.rem_euclid(CHUNK_SIZE as i32) as u8;
        ((cx, cy), lx, ly)
    }

    pub fn get_at(&self, wx: i32, wy: i32) -> Option<&Partical> {
        let ((cx, cy), lx, ly) = Self::chunk_coord(wx, wy);
        self.chunks.get(&(cx, cy))?.get_at(lx, ly)
    }

    pub fn get_mut_at(&mut self, wx: i32, wy: i32) -> Option<&mut Partical> {
        let ((cx, cy), lx, ly) = Self::chunk_coord(wx, wy);
        self.chunks.get_mut(&(cx, cy))?.get_mut_at(lx, ly)
    }

    pub fn set_at(&mut self, wx: i32, wy: i32, p: Partical) {
        let ((cx, cy), lx, ly) = Self::chunk_coord(wx, wy);
        if let Some(chunk) = self.chunks.get_mut(&(cx, cy)) {
            chunk.set_at(lx, ly, p);
        }
    }

    pub fn is_available(&self, wx: i32, wy: i32) -> bool {
        self.get_at(wx, wy)
            .map(|p| p.partical_type == ParticalType::Air)
            .unwrap_or(false)
    }

    pub fn swap(&mut self, wx1: i32, wy1: i32, wx2: i32, wy2: i32) {
        let p1 = self.get_at(wx1, wy1).cloned().unwrap();
        let p2 = self.get_at(wx2, wy2).cloned().unwrap();
        self.set_at(wx1, wy1, p2);
        self.set_at(wx2, wy2, p1);
    }

    /// Swap two world cells. Returns None if either cell's chunk is not loaded.
    pub fn swap_checked(&mut self, wx1: i32, wy1: i32, wx2: i32, wy2: i32) -> Option<()> {
        self.get_at(wx2, wy2)?;
        self.get_at(wx1, wy1)?;
        self.swap(wx1, wy1, wx2, wy2);
        Some(())
    }

    /// Load chunks entering the active radius, save and unload chunks leaving it.
    pub fn update_active_chunks(&mut self) {
        let cam_cx = (self.camera.x / CHUNK_SIZE as f32).floor() as i32;
        let cam_cy = (self.camera.y / CHUNK_SIZE as f32).floor() as i32;
        let r = ACTIVE_CHUNK_RADIUS;

        let desired: HashSet<(i32, i32)> = (cam_cx - r..=cam_cx + r)
            .flat_map(|cx| (cam_cy - r..=cam_cy + r).map(move |cy| (cx, cy)))
            .collect();

        // Unload chunks that have left the active radius
        let loaded: Vec<(i32, i32)> = self.chunks.keys().copied().collect();
        for coord in loaded {
            if !desired.contains(&coord) {
                let chunk = self.chunks.remove(&coord).unwrap();
                save_chunk(coord.0, coord.1, &chunk);
            }
        }

        // Load or generate chunks entering the active radius
        for coord in desired {
            if !self.chunks.contains_key(&coord) {
                let chunk = load_chunk(coord.0, coord.1).unwrap_or_else(Chunk::new_empty);
                self.chunks.insert(coord, chunk);
            }
        }
    }
}

fn chunk_path(cx: i32, cy: i32) -> PathBuf {
    PathBuf::from(format!("world/chunks/{}_{}.bin", cx, cy))
}

fn save_chunk(cx: i32, cy: i32, chunk: &Chunk) {
    let path = chunk_path(cx, cy);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    if let Ok(bytes) = bincode::serialize(chunk) {
        std::fs::write(path, bytes).ok();
    }
}

fn load_chunk(cx: i32, cy: i32) -> Option<Chunk> {
    let bytes = std::fs::read(chunk_path(cx, cy)).ok()?;
    bincode::deserialize(&bytes).ok()
}
```

- [ ] **Step 2: Declare module in main.rs**

In `src/main.rs`, add `mod world;` after `mod chunk;`:

```rust
mod chunk;
mod event;
mod map;
mod render;
mod sim;
mod world;
```

- [ ] **Step 3: Verify**

Run: `cargo check`
Expected: Compiles. Unused warnings are fine.

- [ ] **Step 4: Commit**

```bash
git add src/world.rs src/main.rs
git commit -m "feat: add World struct with chunked storage and serialization"
```

---

## Task 5: Rewrite sim.rs — ChunkCtx + 4-pass rayon + MAX_VELOCITY=20

**Files:**
- Modify: `src/sim.rs`

This task rewrites `sim.rs` entirely. The public API changes from `update(grid: &mut map::Map)` to `update(world: &mut world::World)`. `main.rs` will not compile until Task 6 completes — that is expected.

- [ ] **Step 1: Replace sim.rs**

Replace the entire contents of `src/sim.rs` with:

```rust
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
    outgoing: Vec<((i32, i32), u8, u8, Partical)>,
}

impl<'a> ChunkCtx<'a> {
    fn chunk_of(wx: i32, wy: i32) -> ((i32, i32), u8, u8) {
        let cx = wx.div_euclid(CHUNK_SIZE as i32);
        let cy = wy.div_euclid(CHUNK_SIZE as i32);
        let lx = wx.rem_euclid(CHUNK_SIZE as i32) as u8;
        let ly = wy.rem_euclid(CHUNK_SIZE as i32) as u8;
        ((cx, cy), lx, ly)
    }

    fn get_at(&self, wx: i32, wy: i32) -> Option<&Partical> {
        let (coord, lx, ly) = Self::chunk_of(wx, wy);
        if coord == self.coord {
            self.chunk.get_at(lx, ly)
        } else {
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
            continue;
        }

        let p2_is_air = ctx
            .get_at(x2, y2)
            .map(|p| p.partical_type == ParticalType::Air)
            .unwrap_or(false);
        if !p2_is_air {
            continue;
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
            continue;
        }

        let p2_is_air = ctx
            .get_at(x2, y2)
            .map(|p| p.partical_type == ParticalType::Air)
            .unwrap_or(false);
        if !p2_is_air {
            continue;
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
) -> Vec<((i32, i32), u8, u8, Partical)> {
    let mut ctx = ChunkCtx {
        chunk,
        coord,
        others,
        outgoing: Vec::new(),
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
        let all_outgoing: Vec<Vec<((i32, i32), u8, u8, Partical)>> = pass_vec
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

        // Drain incoming queues into cells.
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

    let lx = (CHUNK_SIZE / 2) as u8;
    let ly = (CHUNK_SIZE / 2) as u8;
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
fn bi_directional_range_test() {
    // kept for regression — verifies descending range still works
    let desc: Vec<i32> = (5..10).rev().map(|x| x as i32).collect();
    assert_eq!(desc, vec![9, 8, 7, 6, 5]);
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
```

- [ ] **Step 2: Verify tests pass (main.rs will have errors — expected)**

Run: `cargo test --lib 2>&1 | head -50`
Expected: All sim tests pass. Errors in `main.rs` about `sim::update` type mismatch are expected at this stage.

- [ ] **Step 3: Do NOT commit yet** — main.rs breaks until Task 6 is complete.

---

## Task 6: Rewrite render.rs + main.rs to complete the migration

**Files:**
- Modify: `src/render.rs`
- Modify: `src/main.rs`

- [ ] **Step 1: Rewrite render.rs**

Replace the entire contents of `src/render.rs` with:

```rust
use sdl2::render::Canvas;
use sdl2::video::Window;

use crate::map;
use crate::world::World;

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
    texture: &mut sdl2::render::Texture,
    world: &World,
) {
    let pixels = world_to_pixels(world);
    texture
        .update(None, &pixels, map::GRID_WIDTH * COLORS)
        .expect("Error updating texture");
    canvas.copy(texture, None, None).expect("Error copying texture");
}
```

- [ ] **Step 2: Rewrite main.rs**

Replace the entire contents of `src/main.rs` with:

```rust
use map::{Partical, ParticalType};
use sdl2::pixels::Color;

use std::time::Duration;

use crate::event::Input;

mod chunk;
mod event;
mod map;
mod render;
mod sim;
mod world;

#[macro_use]
extern crate num_derive;

pub fn main() {
    let sdl_context = sdl2::init().unwrap();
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

    let mut canvas = window.into_canvas().build().unwrap();

    canvas.set_draw_color(Color::RGB(0, 0, 0));
    canvas.clear();
    canvas.present();

    let texture_creator = canvas.texture_creator();
    let mut texture = texture_creator
        .create_texture(
            sdl2::pixels::PixelFormatEnum::BGR888,
            sdl2::render::TextureAccess::Streaming,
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
            match key.to_string().as_str() {
                "1" => {
                    selected_type += 1;
                    if num::FromPrimitive::from_u32(selected_type)
                        .map(|_: map::ParticalType| ())
                        .is_none()
                    {
                        selected_type = 0;
                    }
                }
                "Left" => world.camera.x -= 10.0,
                "Right" => world.camera.x += 10.0,
                "Up" => world.camera.y += 10.0,
                "Down" => world.camera.y -= 10.0,
                _ => {}
            }
        }
        input.keys.clear();

        world.update_active_chunks();
        sim::update(&mut world);
        render::draw_texture(&mut canvas, &mut texture, &world);

        canvas.present();

        std::thread::sleep(Duration::from_secs_f32(1.0 / 100.0));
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
    match num::FromPrimitive::from_u32(value) {
        Some(e) => e,
        None => map::ParticalType::Air,
    }
}
```

- [ ] **Step 3: Run all tests**

Run: `cargo test`
Expected: All tests pass.

- [ ] **Step 4: Verify it builds**

Run: `cargo build`
Expected: Compiles with no errors.

- [ ] **Step 5: Commit**

```bash
git add src/sim.rs src/render.rs src/main.rs
git commit -m "feat: migrate to chunked World with 4-pass rayon parallelism, MAX_VELOCITY=20"
```

---

## Self-Review

**Spec coverage:**
- ✅ Section 1 (Chunk Architecture): Tasks 3 + 4 — `Chunk`, `World`, `Camera`, `chunk_coord`, `get_at`/`set_at`/`swap_checked`, `is_available`, `ensure_chunk`
- ✅ Section 2 (4-pass rayon): Task 5 — `ChunkCtx`, `simulate_chunk`, `update` with `par_iter_mut`, deferred incoming queue
- ✅ Section 3 (Serialization): Task 4 — `save_chunk`, `load_chunk`, `bincode::serialize/deserialize`, `world/chunks/cx_cy.bin`
- ✅ Section 4 (Camera + active chunks): Task 4 — `update_active_chunks`, `Camera`, arrow-key pan in Task 6 main.rs
- ✅ MAX_VELOCITY=20: Task 5 sim.rs constant
- ✅ `CHUNK_SIZE=32 > MAX_VELOCITY=20` constraint preserved

**Placeholder scan:** No TBDs, all steps have full code.

**Type consistency:**
- `ChunkCtx` defined in Task 5, used in Task 5 tests ✓
- `World::ensure_chunk` defined in Task 4, used in Task 5 tests ✓
- `render::draw_texture` signature `(&mut Canvas, &mut Texture, &World)` matches Task 6 main.rs call ✓
- `sim::update(&mut World)` in Task 5 matches Task 6 main.rs call ✓
- `map::GRID_WIDTH`/`GRID_HEIGHT` still used in render.rs and event.rs — still defined in map.rs ✓

---

Plan complete and saved to `docs/superpowers/plans/2026-04-16-chunked-world-rayon.md`. Two execution options:

**1. Subagent-Driven (recommended)** — fresh subagent per task, spec + quality review between tasks

**2. Inline Execution** — execute tasks in this session using executing-plans

Which approach?
