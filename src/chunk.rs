use serde::{Deserialize, Serialize};

use crate::map::{air_color, Partical, ParticalType, Velocity};

/// Number of cells per chunk edge. Must be > MAX_VELOCITY (20) for 4-pass safety.
pub const CHUNK_SIZE: usize = 32;

/// How many chunks to keep loaded in each direction from the camera.
pub const ACTIVE_CHUNK_RADIUS: i32 = 5;

/// Number of 64-bit words in a chunk's active-particle bitmap
/// (`CHUNK_SIZE * CHUNK_SIZE / 64` = 1024 / 64 = 16).
pub const ACTIVE_WORDS: usize = CHUNK_SIZE * CHUNK_SIZE / 64;

/// Bit index of a cell within a chunk, from local coordinates.
#[inline]
pub fn cell_index(lx: usize, ly: usize) -> usize {
    lx + ly * CHUNK_SIZE
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Chunk {
    /// Flat row-major particle grid. Access: `cells[lx + ly * CHUNK_SIZE]`.
    pub cells: Vec<Partical>,

    /// Particles arriving from neighboring chunks this frame.
    /// During parallel simulation, cross-boundary moves are queued here
    /// instead of writing directly to the neighbor (avoids borrow conflicts).
    /// Drained into `cells` after each rayon pass.
    #[serde(skip)]
    pub incoming: Vec<(u16, u16, Partical)>,

    /// Bitmap of cells holding a simulation-active particle (see
    /// [`ParticalType::is_active`]: Sand/Water/Fire/Smoke/Oil/Gunpowder/Lava/
    /// Acid/Plant).
    /// Bit `i` corresponds
    /// to cell index `i` (`lx + ly * CHUNK_SIZE`).
    ///
    /// This is the single source of truth for "does this chunk need simulating"
    /// and for which cells to visit. Two optimisations ride on it:
    ///
    /// * **Dirty-chunk skip** — a chunk whose bitmap is all zero holds nothing
    ///   the simulators act on (Air/Rock/Wood are inert), so [`sim::update`]
    ///   skips it without scanning. This keeps empty world space nearly free.
    /// * **Active-cell iteration** — simulation visits only the set bits (a few
    ///   hundred) instead of all 1024 cells, which is the dominant cost in a
    ///   particle-dense world.
    ///
    /// Maintained incrementally by every active/inert transition (`set_at`, the
    /// incoming drain, particle expiry, swaps). [`Chunk::rebuild_active`]
    /// recomputes it from the grid and is used after loading a chunk from disk
    /// (the bitmap is transient and not persisted).
    #[serde(skip)]
    pub active: [u64; ACTIVE_WORDS],

    /// Set while [`sim::update`] is running when the chunk is simulated or
    /// receives a cross-chunk incoming particle that carries `is_updated`. The
    /// end-of-tick `is_updated` reset only visits chunks with this flag, so
    /// empty regions never pay for a reset sweep. A plain bool (not a set) keeps
    /// the marking cost to a single store even when thousands of particles cross
    /// chunk boundaries in a tick. Transient; not persisted (defaults to false).
    #[serde(skip)]
    pub touched: bool,
}

impl Chunk {
    pub fn new_empty() -> Self {
        Chunk {
            cells: (0..CHUNK_SIZE * CHUNK_SIZE)
                .map(|idx| Partical {
                    partical_type: ParticalType::Air,
                    velocity: Velocity::default(),
                    is_updated: false,
                    // Deterministic background jitter — chunk creation must not
                    // touch the thread rng, or fresh chunks would differ between
                    // runs and break seeded replays (see map::air_color).
                    color: air_color(idx),
                    lifetime: 0,
                    level_owned: false,
                })
                .collect(),
            incoming: Vec::new(),
            active: [0; ACTIVE_WORDS],
            touched: false,
        }
    }

    pub fn get_at(&self, lx: u16, ly: u16) -> Option<&Partical> {
        self.cells.get(cell_index(lx as usize, ly as usize))
    }

    pub fn get_mut_at(&mut self, lx: u16, ly: u16) -> Option<&mut Partical> {
        self.cells.get_mut(cell_index(lx as usize, ly as usize))
    }

    pub fn set_at(&mut self, lx: u16, ly: u16, p: Partical) {
        let idx = cell_index(lx as usize, ly as usize);
        if idx < self.cells.len() {
            self.set_cell(idx, p);
        }
    }

    /// Write a particle to a flat cell index, keeping the active bitmap in sync.
    #[inline]
    pub fn set_cell(&mut self, idx: usize, p: Partical) {
        if idx >= self.cells.len() {
            return;
        }
        let was_active = self.cells[idx].partical_type.is_active();
        let now_active = p.partical_type.is_active();
        self.cells[idx] = p;
        if now_active != was_active {
            self.set_active_bit(idx, now_active);
        }
    }

    /// Set or clear the active-bitmap bit for a flat cell index.
    #[inline]
    pub fn set_active_bit(&mut self, idx: usize, active: bool) {
        let (word, bit) = (idx / 64, idx % 64);
        if word < ACTIVE_WORDS {
            if active {
                self.active[word] |= 1u64 << bit;
            } else {
                self.active[word] &= !(1u64 << bit);
            }
        }
    }

    /// True if the active-bitmap bit for a flat cell index is set.
    #[inline]
    pub fn is_active_bit(&self, idx: usize) -> bool {
        let (word, bit) = (idx / 64, idx % 64);
        word < ACTIVE_WORDS && (self.active[word] >> bit) & 1 == 1
    }

    /// True if the chunk holds at least one simulation-active particle.
    #[inline]
    pub fn has_active(&self) -> bool {
        self.active.iter().any(|&w| w != 0)
    }

    /// True if every cell is Air. Lets [`crate::world`] spot "bare void"
    /// chunks — pre-terrain leftovers or fully-erased boards — so terrain
    /// generation can refill them while leaving built chunks alone.
    #[inline]
    pub fn is_all_air(&self) -> bool {
        self.cells
            .iter()
            .all(|p| p.partical_type == ParticalType::Air)
    }

    /// Number of active cells (popcount of the bitmap). Used by tests and any
    /// caller that needs an exact count; the hot paths use [`Chunk::has_active`]
    /// or iterate the bits directly.
    pub fn active_popcount(&self) -> u32 {
        self.active.iter().map(|&w| w.count_ones()).sum()
    }

    /// Recompute the active bitmap from the cell grid. Used after deserializing
    /// a chunk from disk (the bitmap is transient and not persisted) and by
    /// tests that verify the incremental bitmap stays in sync.
    pub fn rebuild_active(&mut self) {
        self.active = [0; ACTIVE_WORDS];
        // Touch `cells` (read) and `active` (write) as disjoint fields so the
        // borrow checker allows a single pass.
        for (idx, p) in self.cells.iter().enumerate() {
            if p.partical_type.is_active() {
                let (word, bit) = (idx / 64, idx % 64);
                if word < ACTIVE_WORDS {
                    self.active[word] |= 1u64 << bit;
                }
            }
        }
    }
}
