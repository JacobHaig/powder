use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use rand::rngs::ChaCha8Rng;
use rand::{RngExt, SeedableRng};

use crate::chunk::{cell_index, Chunk, CHUNK_SIZE};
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

    /// How many extra chunks to keep loaded/simulating beyond the viewport on
    /// each side (see [`World::update_active_chunks`]).
    ///
    /// The default of `1` reproduces the original "viewport plus one chunk of
    /// buffer" behaviour: just enough off-screen world to catch particles falling
    /// or flowing out of view before they are culled. Raising it (e.g. to 2-3)
    /// keeps more of the world alive and simulating at once — useful when you want
    /// off-screen physics to settle before it scrolls into view — at a proportional
    /// cost in loaded chunks, memory, and per-tick CPU. The dirty-chunk skip in
    /// [`sim::update`] keeps the extra inactive chunks cheap.
    pub margin_chunks: i32,

    /// Seed for all deterministic simulation streams.
    ///
    /// Per-(chunk, tick) sim RNG streams are seeded from this value (mixed with
    /// the chunk coordinate and the tick), and the world-level spawn stream is
    /// seeded from it directly. Same seed + same spawn script ⇒ identical
    /// result (see [`World::hash_deterministic`]).
    pub seed: u64,

    /// Number of simulation ticks applied since creation or the last
    /// [`World::clear`]. Incremented by [`crate::sim::update`] and mixed into
    /// every chunk's per-tick RNG stream seed.
    pub tick: u64,

    /// World-level RNG for single-threaded spawns (player paint, scripted
    /// level edits). Advanced once per spawn; seeded from [`World::seed`].
    /// Simulation randomness does *not* come from here — each chunk draws from
    /// its own per-(chunk, tick) stream inside [`crate::sim::update`].
    spawn_rng: ChaCha8Rng,

    /// Whether freshly-loaded chunks are filled with procedural terrain (see
    /// [`crate::terrain`]). Off by default so campaign levels and engine tests
    /// see exactly the historic empty-chunk behaviour; the sandbox front-end
    /// enables it on entry (and disables it on exit) via
    /// [`World::set_terrain_enabled`].
    terrain_enabled: bool,
}

impl World {
    /// Sandbox / back-compat constructor: the seed comes from OS entropy, so
    /// runs are *not* reproducible. Use [`World::with_seed`] for deterministic
    /// worlds (replays, daily challenges, levels).
    pub fn new() -> Self {
        World::with_seed(rand::rng().random::<u64>())
    }

    /// Deterministic constructor: same seed ⇒ same RNG streams ⇒ reproducible
    /// simulation given the same spawn script.
    pub fn with_seed(seed: u64) -> Self {
        World {
            chunks: HashMap::new(),
            camera: Camera { x: 0.0, y: 0.0 },
            margin_chunks: 1,
            seed,
            tick: 0,
            spawn_rng: ChaCha8Rng::seed_from_u64(seed),
            terrain_enabled: false,
        }
    }

    /// Enable or disable procedural terrain generation for chunks loaded from
    /// here on (see [`crate::terrain`]). The sandbox turns this on at entry;
    /// campaign never does, so levels keep their exact boards.
    pub fn set_terrain_enabled(&mut self, enabled: bool) {
        self.terrain_enabled = enabled;
    }

    /// Whether [`World::set_terrain_enabled`] is on.
    pub fn terrain_enabled(&self) -> bool {
        self.terrain_enabled
    }

    /// Refill every loaded pure-Air chunk with procedural terrain (no-op when
    /// terrain generation is disabled or a chunk holds content). Fixes up
    /// chunks streamed in *before* terrain was enabled — e.g. the startup
    /// viewport load — so entering the sandbox never lands the player in void.
    pub fn refill_terrain_voids(&mut self) {
        if !self.terrain_enabled {
            return;
        }
        let coords: Vec<(i32, i32)> = self
            .chunks
            .iter()
            .filter(|(_, c)| c.is_all_air())
            .map(|(k, _)| *k)
            .collect();
        for coord in coords {
            if let Some(chunk) = self.chunks.get_mut(&coord) {
                crate::terrain::generate_chunk(chunk, coord.0, coord.1, self.seed);
            }
        }
    }

    /// Reseed the world's deterministic streams (spawn stream + the base of
    /// every per-(chunk, tick) sim stream). Does not clear chunks or reset the
    /// tick; [`World::clear`] + [`World::reseed`] together give a full reset.
    pub fn reseed(&mut self, seed: u64) {
        self.seed = seed;
        self.spawn_rng = ChaCha8Rng::seed_from_u64(seed);
    }

    /// Discard all loaded chunks and reset tick state.
    ///
    /// Chunks are dropped, *not* saved to disk — level application starts from
    /// a clean board rather than the previous world's persisted state. The
    /// spawn stream is left as-is; pair with [`World::reseed`] for a fully
    /// deterministic restart.
    pub fn clear(&mut self) {
        self.chunks.clear();
        self.tick = 0;
    }

    /// Deterministic spawn helper for player paint and scripted spawns:
    /// builds the particle from the world-level spawn stream (seeded from
    /// [`World::seed`], advanced per spawn) and writes it at `(wx, wy)`.
    ///
    /// Spawns happen single-threaded in the main loop, so one world-level
    /// stream is enough for determinism here; simulation randomness lives in
    /// the per-(chunk, tick) streams inside [`crate::sim::update`].
    pub fn spawn_at(&mut self, wx: i32, wy: i32, p_type: ParticalType) {
        let p = Partical::new_with_rng(p_type, &mut self.spawn_rng);
        self.set_at(wx, wy, p);
    }

    /// Deterministic content hash of the whole world: every loaded cell's
    /// (type, colour, lifetime, velocity bits) mixed in chunk-coord order.
    ///
    /// Two worlds with the same seed and the same spawn script must produce
    /// the same hash after the same number of ticks — this is what the replay
    /// test (and any future daily-challenge / repro-bug-report tooling) checks.
    pub fn hash_deterministic(&self) -> u64 {
        let mut coords: Vec<&(i32, i32)> = self.chunks.keys().collect();
        coords.sort();
        // FNV-1a over every cell field, in a stable order.
        let mut h = 0xCBF2_9CE4_8422_2325u64;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x100_0000_01B3);
        };
        for coord in coords {
            if let Some(chunk) = self.chunks.get(coord) {
                for p in chunk.cells.iter() {
                    mix(partical_type_id(&p.partical_type) as u64);
                    mix(p.color[0] as u64);
                    mix(p.color[1] as u64);
                    mix(p.color[2] as u64);
                    mix(p.lifetime as u64);
                    mix(p.velocity.vx.to_bits() as u64);
                    mix(p.velocity.vy.to_bits() as u64);
                }
            }
        }
        h
    }

    /// Ensure a chunk at `coord` is loaded (from disk, generated terrain, or
    /// fresh Air — see [`World::make_chunk`]).
    pub fn ensure_chunk(&mut self, coord: (i32, i32)) {
        if !self.chunks.contains_key(&coord) {
            let chunk = self.make_chunk(coord);
            self.chunks.insert(coord, chunk);
        }
    }

    /// Load a chunk from disk, or create one.
    ///
    /// With [`World::terrain_enabled`] on, two cases avoid the "bare void":
    /// chunks with no persisted file are generated with [`crate::terrain`],
    /// and persisted chunks that are pure Air — leftovers of the pre-terrain
    /// world, or boards the player fully erased — are regenerated. Chunks
    /// with content are always kept as-is, so player builds persist.
    fn make_chunk(&self, coord: (i32, i32)) -> Chunk {
        if let Some(mut chunk) = load_chunk(coord.0, coord.1) {
            if self.terrain_enabled && chunk.is_all_air() {
                crate::terrain::generate_chunk(&mut chunk, coord.0, coord.1, self.seed);
            }
            chunk
        } else if self.terrain_enabled {
            let mut chunk = Chunk::new_empty();
            crate::terrain::generate_chunk(&mut chunk, coord.0, coord.1, self.seed);
            chunk
        } else {
            Chunk::new_empty()
        }
    }

    /// Convert world cell coordinates to (chunk_coord, local_x, local_y).
    pub fn chunk_coord(wx: i32, wy: i32) -> ((i32, i32), u16, u16) {
        let cx = wx.div_euclid(CHUNK_SIZE as i32);
        let cy = wy.div_euclid(CHUNK_SIZE as i32);
        let lx = wx.rem_euclid(CHUNK_SIZE as i32) as u16;
        let ly = wy.rem_euclid(CHUNK_SIZE as i32) as u16;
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

    /// Shared reference to a loaded chunk by coordinate.
    ///
    /// Additive accessor letting callers (e.g. the renderer) iterate a chunk's
    /// cells directly instead of doing a per-cell HashMap lookup.
    #[inline]
    pub fn chunk(&self, coord: (i32, i32)) -> Option<&Chunk> {
        self.chunks.get(&coord)
    }

    /// Mutable reference to a loaded chunk by coordinate.
    #[inline]
    pub fn chunk_mut(&mut self, coord: (i32, i32)) -> Option<&mut Chunk> {
        self.chunks.get_mut(&coord)
    }

    /// Call `f(world_x, world_y, &Partical)` for every loaded cell lying in the
    /// rectangle `[x0, x0 + width) × [y0, y0 + height)`.
    ///
    /// Additive helper for callers (e.g. the renderer) that want to walk the
    /// visible world without a per-cell HashMap lookup per pixel. Only loaded
    /// chunks are visited; cells that fall outside every loaded chunk are skipped
    /// (the caller can distinguish those via [`World::get_at`] if needed).
    pub fn for_each_cell_in_rect(
        &self,
        x0: i32,
        y0: i32,
        width: i32,
        height: i32,
        mut f: impl FnMut(i32, i32, &Partical),
    ) {
        if width <= 0 || height <= 0 {
            return;
        }
        let cs = CHUNK_SIZE as i32;
        let x1 = x0 + width;
        let y1 = y0 + height;
        let min_cx = x0.div_euclid(cs);
        let max_cx = (x0 + width - 1).div_euclid(cs);
        let min_cy = y0.div_euclid(cs);
        let max_cy = (y0 + height - 1).div_euclid(cs);

        for cy in min_cy..=max_cy {
            for cx in min_cx..=max_cx {
                if let Some(chunk) = self.chunks.get(&(cx, cy)) {
                    let base_x = cx * cs;
                    let base_y = cy * cs;
                    for ly in 0..CHUNK_SIZE {
                        let wy = base_y + ly as i32;
                        if wy < y0 || wy >= y1 {
                            continue;
                        }
                        for lx in 0..CHUNK_SIZE {
                            let wx = base_x + lx as i32;
                            if wx < x0 || wx >= x1 {
                                continue;
                            }
                            f(wx, wy, &chunk.cells[cell_index(lx, ly)]);
                        }
                    }
                }
            }
        }
    }

    fn swap(&mut self, wx1: i32, wy1: i32, wx2: i32, wy2: i32) {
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

    /// Load chunks entering the active region, save and unload chunks leaving it.
    ///
    /// The active region is the full viewport rect expanded by
    /// [`World::margin_chunks`] chunks on every side. The default margin of 1 is
    /// the visible-area default; raise it to keep more of the world simulating at
    /// once (see the field docs for the trade-off).
    pub fn update_active_chunks(&mut self, view_w: i32, view_h: i32) {
        let cs = CHUNK_SIZE as i32;
        let cam_x = self.camera.x as i32;
        let cam_y = self.camera.y as i32;
        let m = self.margin_chunks.max(0);
        // Cover the full viewport rect — `view_w`×`view_h` cells, which the
        // caller derives from the current zoom level — plus `margin_chunks` of
        // buffer each side. Zooming out widens the activated region so the
        // extra visible cells are simulated and rendered, not left as void.
        let min_cx = cam_x.div_euclid(cs) - m;
        let max_cx = (cam_x + view_w - 1).div_euclid(cs) + m;
        let min_cy = cam_y.div_euclid(cs) - m;
        let max_cy = (cam_y + view_h - 1).div_euclid(cs) + m;

        let desired: HashSet<(i32, i32)> = (min_cx..=max_cx)
            .flat_map(|cx| (min_cy..=max_cy).map(move |cy| (cx, cy)))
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
                let chunk = self.make_chunk(coord);
                self.chunks.insert(coord, chunk);
            }
        }
    }
}

/// Stable numeric id for a [`ParticalType`], used by
/// [`World::hash_deterministic`]. Order is part of the hash contract — do not
/// renumber without re-running the replay test. New variants append at the
/// end (Phase 2 combustion family: 7–9; corrosive/living family: 10–11).
fn partical_type_id(t: &ParticalType) -> u8 {
    match t {
        ParticalType::Air => 0,
        ParticalType::Sand => 1,
        ParticalType::Rock => 2,
        ParticalType::Water => 3,
        ParticalType::Wood => 4,
        ParticalType::Fire => 5,
        ParticalType::Smoke => 6,
        ParticalType::Oil => 7,
        ParticalType::Gunpowder => 8,
        ParticalType::Lava => 9,
        ParticalType::Acid => 10,
        ParticalType::Plant => 11,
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
    let mut chunk: Chunk = bincode::deserialize(&bytes).ok()?;
    // `active` and `touched` are transient (serde-skipped); rebuild the bitmap
    // from the grid so the dirty-chunk skip and active-cell iteration in
    // sim::update see the right cells. Old saves made before these fields
    // existed deserialize fine because they are skipped.
    chunk.rebuild_active();
    chunk.touched = false;
    Some(chunk)
}
