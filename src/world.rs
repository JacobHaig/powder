use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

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
}

impl World {
    pub fn new() -> Self {
        World {
            chunks: HashMap::new(),
            camera: Camera { x: 0.0, y: 0.0 },
            margin_chunks: 1,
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
    pub fn update_active_chunks(&mut self) {
        use crate::map::{GRID_HEIGHT, GRID_WIDTH};
        let cs = CHUNK_SIZE as i32;
        let cam_x = self.camera.x as i32;
        let cam_y = self.camera.y as i32;
        let m = self.margin_chunks.max(0);
        // Cover the full viewport rect plus `margin_chunks` of buffer each side.
        let min_cx = cam_x.div_euclid(cs) - m;
        let max_cx = (cam_x + GRID_WIDTH as i32 - 1).div_euclid(cs) + m;
        let min_cy = cam_y.div_euclid(cs) - m;
        let max_cy = (cam_y + GRID_HEIGHT as i32 - 1).div_euclid(cs) + m;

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
    let mut chunk: Chunk = bincode::deserialize(&bytes).ok()?;
    // `active` and `touched` are transient (serde-skipped); rebuild the bitmap
    // from the grid so the dirty-chunk skip and active-cell iteration in
    // sim::update see the right cells. Old saves made before these fields
    // existed deserialize fine because they are skipped.
    chunk.rebuild_active();
    chunk.touched = false;
    Some(chunk)
}
