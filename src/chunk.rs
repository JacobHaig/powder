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

    /// Particles arriving from neighboring chunks this frame.
    /// During parallel simulation, cross-boundary moves are queued here
    /// instead of writing directly to the neighbor (avoids borrow conflicts).
    /// Drained into `cells` after each rayon pass.
    #[serde(skip)]
    pub incoming: Vec<(u16, u16, Partical)>,

    /// Number of cells holding a simulation-active particle
    /// (see [`ParticalType::is_active`]: Sand/Water/Fire/Smoke).
    ///
    /// When this is zero the chunk contains nothing the simulators act on and
    /// [`sim::update`] skips it entirely — the dirty-chunk optimisation that
    /// keeps large stretches of empty world nearly free. Maintained
    /// incrementally by every active/inert transition (`set_at`, the incoming
    /// drain, particle expiry); [`Chunk::recount_active`] recomputes it from
    /// scratch and is used after loading a chunk from disk (the field is not
    /// persisted). Swaps never change the total, so the swap fast path does not
    /// touch it.
    #[serde(skip)]
    pub active_count: u32,
}

impl Chunk {
    pub fn new_empty() -> Self {
        Chunk {
            cells: (0..CHUNK_SIZE * CHUNK_SIZE)
                .map(|_| Partical::new(ParticalType::Air))
                .collect(),
            incoming: Vec::new(),
            active_count: 0,
        }
    }

    pub fn get_at(&self, lx: u16, ly: u16) -> Option<&Partical> {
        self.cells.get(lx as usize + ly as usize * CHUNK_SIZE)
    }

    pub fn get_mut_at(&mut self, lx: u16, ly: u16) -> Option<&mut Partical> {
        self.cells.get_mut(lx as usize + ly as usize * CHUNK_SIZE)
    }

    pub fn set_at(&mut self, lx: u16, ly: u16, p: Partical) {
        let idx = lx as usize + ly as usize * CHUNK_SIZE;
        if idx < self.cells.len() {
            let was_active = self.cells[idx].partical_type.is_active();
            let now_active = p.partical_type.is_active();
            self.cells[idx] = p;
            if now_active && !was_active {
                self.active_count += 1;
            } else if was_active && !now_active {
                self.active_count = self.active_count.saturating_sub(1);
            }
        }
    }

    /// True if the chunk holds at least one simulation-active particle.
    #[inline]
    pub fn has_active(&self) -> bool {
        self.active_count > 0
    }

    /// Recompute `active_count` from the cell grid. Used after deserializing a
    /// chunk from disk (the counter is transient and not persisted), and by
    /// tests that verify the incremental counter stays in sync.
    pub fn recount_active(&mut self) {
        self.active_count = self
            .cells
            .iter()
            .filter(|p| p.partical_type.is_active())
            .count() as u32;
    }
}
