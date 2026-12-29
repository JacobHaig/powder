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
}

impl Chunk {
    pub fn new_empty() -> Self {
        Chunk {
            cells: (0..CHUNK_SIZE * CHUNK_SIZE)
                .map(|_| Partical::new(ParticalType::Air))
                .collect(),
            incoming: Vec::new(),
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
            self.cells[idx] = p;
        }
    }
}
