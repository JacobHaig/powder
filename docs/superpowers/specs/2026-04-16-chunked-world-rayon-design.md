# Design: Chunked Infinite World + Rayon Parallelism

**Date:** 2026-04-16
**Scope:** Phase 2 — Chunked world foundation + multi-core simulation

---

## Goals

1. Replace fixed-size grid with an infinite chunked world
2. Add rayon multi-core parallelism (4-pass checkerboard)
3. Chunk serialization to disk (persistent world)
4. Camera-driven chunk load/unload
5. Bump `MAX_VELOCITY` from 10 to 20

---

## Section 1: Chunk Architecture

Replace `Map { grid: Vec<Vec<Partical>> }` with a chunk-based world.

### Constants

```rust
pub const CHUNK_SIZE: usize = 32;
pub const ACTIVE_CHUNK_RADIUS: i32 = 5;
```

Chunk size 32 > MAX_VELOCITY 20 — the safety constraint for 4-pass correctness.  
Active radius 5 → up to 11×11 = 121 chunks loaded at once (~2.4 MB). Designed to scale to 4× (484 chunks, ~9.6 MB) for future zoom-out support.

### Chunk Struct

```rust
#[derive(Serialize, Deserialize)]
pub struct Chunk {
    /// Flat row-major particle grid. Access: cells[x + y * CHUNK_SIZE].
    pub cells: Box<[Partical; CHUNK_SIZE * CHUNK_SIZE]>,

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
```

`Box<[Partical; CHUNK_SIZE * CHUNK_SIZE]>` — flat heap allocation. No stack overflow risk when creating/moving chunks. Faster cache access than `Vec<Vec<>>`.

### World Struct

Replaces `Map`. Chunk coordinates are integer grid positions — chunk `(cx, cy)` covers world cells `(cx*32 .. cx*32+31, cy*32 .. cy*32+31)`.

```rust
pub struct World {
    pub chunks: HashMap<(i32, i32), Chunk>,
    pub camera: Camera,
}

impl World {
    /// Convert world cell (x, y) to chunk coord and local offset.
    pub fn chunk_coord(x: i32, y: i32) -> ((i32, i32), (u8, u8)) {
        let cx = x.div_euclid(CHUNK_SIZE as i32);
        let cy = y.div_euclid(CHUNK_SIZE as i32);
        let lx = x.rem_euclid(CHUNK_SIZE as i32) as u8;
        let ly = y.rem_euclid(CHUNK_SIZE as i32) as u8;
        ((cx, cy), (lx, ly))
    }

    pub fn get_at(&self, x: i32, y: i32) -> Option<&Partical> { ... }
    pub fn get_mut_at(&mut self, x: i32, y: i32) -> Option<&mut Partical> { ... }
    pub fn set_at(&mut self, x: i32, y: i32, p: Partical) { ... }
}
```

Fixed `GRID_WIDTH` / `GRID_HEIGHT` constants are removed. World is unbounded.

---

## Section 2: Rayon 4-Pass Checkerboard

### Why 4 Passes

Particles move diagonally (sand: down-left/down-right, water: left/right). A particle at the corner of chunk `(0,0)` can reach chunk `(1,1)` in one frame. A 2-pass checkerboard would race on diagonally adjacent same-color chunks.

4-pass separates same-pass chunks by one full chunk in **both** x and y. MAX_VELOCITY 20 < CHUNK_SIZE 32 — impossible to cross two chunk boundaries in one frame.

### Pass Pattern

```
Pass 1: col%2==0 && row%2==0
Pass 2: col%2==1 && row%2==0
Pass 3: col%2==0 && row%2==1
Pass 4: col%2==1 && row%2==1
```

### Cross-Chunk Boundary — Deferred Queue

During parallel simulation, a chunk cannot directly write to a neighboring chunk (borrow conflict in Rust). Solution: deferred incoming queue.

**During parallel pass:**
- Each chunk simulates its cells normally using existing sequential logic
- When a particle would cross a chunk boundary, it is removed from the source chunk and pushed to the **source chunk's own** `outgoing: Vec<((i32,i32), u8, u8, Partical)>` buffer (target chunk coord + local x/y + particle)

**After each pass:**
- Drain all `outgoing` buffers sequentially into target chunks' `incoming` vecs
- Apply all `incoming` entries to target chunk `cells`
- Clear `incoming`

Cross-boundary moves are rare (only boundary-edge particles with outward velocity) — the sequential drain is negligible cost.

### Implementation Sketch

```rust
fn simulate_pass(world: &mut World, pass: u8) {
    let coords: Vec<(i32, i32)> = world.chunks.keys()
        .filter(|(cx, cy)| {
            (cx.rem_euclid(2) as u8) == (pass & 1) &&
            (cy.rem_euclid(2) as u8) == (pass >> 1)
        })
        .copied()
        .collect();

    // Parallel: simulate each chunk, collect outgoing cross-boundary moves
    let outgoing: Vec<_> = coords.par_iter()
        .map(|&coord| simulate_chunk(/* chunk cells ref */, coord))
        .collect();

    // Sequential: apply outgoing moves to target chunks
    for moves in outgoing {
        for (target_coord, lx, ly, particle) in moves {
            if let Some(chunk) = world.chunks.get_mut(&target_coord) {
                chunk.incoming.push((lx, ly, particle));
            }
        }
    }

    // Apply incoming to cells
    for chunk in world.chunks.values_mut() {
        for (lx, ly, p) in chunk.incoming.drain(..) {
            chunk.cells[lx as usize + ly as usize * CHUNK_SIZE] = p;
        }
    }
}

pub fn update(world: &mut World) {
    for pass in 0..4 {
        simulate_pass(world, pass);
    }
    // Reset is_updated flags
    for chunk in world.chunks.values_mut() {
        for cell in chunk.cells.iter_mut() {
            cell.is_updated = false;
        }
    }
}
```

### MAX_VELOCITY Bump

`const MAX_VELOCITY: f32 = 20.0;` — safety constraint still holds (20 < 32).

---

## Section 3: Chunk Serialization

### Dependencies

```toml
serde = { version = "1", features = ["derive"] }
bincode = "1"
```

### Serde Derives

```rust
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Partical { ... }

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, FromPrimitive)]
pub enum ParticalType { ... }

#[derive(Serialize, Deserialize, Debug, Default, Clone)]
pub struct Velocity { ... }
```

`dirty` and `incoming` are marked `#[serde(skip)]` — transient state, not persisted.

### File Layout

```
world/
  chunks/
    0_0.bin
    1_-2.bin     ← negative coords use minus sign in filename
    -3_5.bin
```

### Save / Load

```rust
fn chunk_path(cx: i32, cy: i32) -> PathBuf {
    PathBuf::from(format!("world/chunks/{}_{}.bin", cx, cy))
}

fn save_chunk(cx: i32, cy: i32, chunk: &Chunk) {
    std::fs::create_dir_all("world/chunks").ok();
    let bytes = bincode::serialize(chunk).unwrap();
    std::fs::write(chunk_path(cx, cy), bytes).ok();
}

fn load_chunk(cx: i32, cy: i32) -> Option<Chunk> {
    let bytes = std::fs::read(chunk_path(cx, cy)).ok()?;
    bincode::deserialize(&bytes).ok()
}
```

**Timing:** lazy — save on unload, load on demand. No background IO thread in Phase 2.

---

## Section 4: Camera + Active Chunk Loading

### Camera

```rust
pub struct Camera {
    /// World-space position of the viewport top-left corner, in cells.
    pub x: f32,
    pub y: f32,
}
```

Phase 2: pan with arrow keys / WASD. Player character (Phase 3) takes over camera.

### Load/Unload Per Frame

```rust
fn update_active_chunks(world: &mut World) {
    let cam_cx = (world.camera.x / CHUNK_SIZE as f32) as i32;
    let cam_cy = (world.camera.y / CHUNK_SIZE as f32) as i32;

    let r = ACTIVE_CHUNK_RADIUS;
    let desired: HashSet<(i32,i32)> = (cam_cx-r ..= cam_cx+r)
        .flat_map(|cx| (cam_cy-r ..= cam_cy+r).map(move |cy| (cx, cy)))
        .collect();

    // Unload chunks leaving active set
    let loaded: Vec<_> = world.chunks.keys().copied().collect();
    for coord in &loaded {
        if !desired.contains(coord) {
            let chunk = world.chunks.remove(coord).unwrap();
            save_chunk(coord.0, coord.1, &chunk);
        }
    }

    // Load chunks entering active set
    for coord in &desired {
        if !world.chunks.contains_key(coord) {
            let chunk = load_chunk(coord.0, coord.1)
                .unwrap_or_else(|| Chunk::new_empty());
            world.chunks.insert(*coord, chunk);
        }
    }
}
```

### Rendering

Single streaming SDL2 texture (same as current). Each frame: walk visible world cells, compute chunk + local offset, read particle color, write to pixel buffer. O(screen pixels) — identical to current approach.

---

## Out of Scope (Later Phases)

- Player character + pixel-perfect collision (Phase 3)
- Mining + inventory (Phase 4)
- Extensible particle type system (Phase 5)
- Procedural world generation (Phase 6)
- Crafting system (Phase 7)
- Lighting, sound, UI polish (Phase 8)
- Async IO for chunk streaming
- LOD / sleep tiers for distant chunks
- Chunk compression (zstd/lz4)
