use rand::{Rng, RngExt};
use serde::{Deserialize, Serialize};
// use crate::map::_IMPL_NUM_FromPrimitive_FOR_ParticalType::_num_traits::Saturating;

pub const WINDOW_WIDTH: usize = 1000 * 2;
pub const WINDOW_HEIGHT: usize = 500 * 2;

const A: usize = 1;

pub const GRID_WIDTH: usize = 500 * A;
pub const GRID_HEIGHT: usize = 250 * A;

#[derive(Debug, Clone, PartialEq, PartialOrd, FromPrimitive, Default, Serialize, Deserialize)]
pub enum ParticalType {
    #[default]
    Air,
    Sand,
    Rock,
    Water,
    Wood,
    Fire,
    Smoke,
    /// Phase 2 combustion family: a light, viscous liquid that floats on
    /// water, soaks into sand, and burns with a long, steady fire.
    Oil,
    /// Phase 2 combustion family: a granular solid (powder physics) that is
    /// inert until fire or lava touches it, then explodes.
    Gunpowder,
    /// Phase 2 combustion family: a heavy, slow liquid that ignites what it
    /// touches and cools to rock when it meets water.
    Lava,
    /// Phase 2 corrosive family: a liquid that flows like water and dissolves
    /// rock, sand, wood, plant, oil and gunpowder on contact — consuming
    /// itself as it feeds. Water does not dilute or neutralise it (v1), and it
    /// resists fire and lava.
    Acid,
    /// Phase 2 living family: a static solid that grows into adjacent Air when
    /// touching Water and Sand (soil); it never replaces sand or water. Burns
    /// like wood and is dissolved by acid.
    Plant,
}

impl ParticalType {
    /// Whether this type takes part in the falling-sand simulation.
    ///
    /// `Air`, `Rock` and `Wood` are inert: the simulators treat them as static
    /// scenery, so a chunk containing only inert particles never needs to be
    /// simulated. This is the basis of the dirty-chunk skip in `sim::update`.
    ///
    /// Phase 2 adds the combustibles family (Oil/Gunpowder/Lava — they flow,
    /// soak, detonate or cool) and the corrosive/living family (Acid flows and
    /// dissolves; Plant grows a tick per cell), all of which simulate.
    #[inline]
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            ParticalType::Sand
                | ParticalType::Water
                | ParticalType::Fire
                | ParticalType::Smoke
                | ParticalType::Oil
                | ParticalType::Gunpowder
                | ParticalType::Lava
                | ParticalType::Acid
                | ParticalType::Plant
        )
    }

    /// Human-readable name ("Water", "Sand", …) for HUD text, goal progress
    /// strings, and level-file error messages.
    pub fn name(&self) -> &'static str {
        match self {
            ParticalType::Air => "Air",
            ParticalType::Sand => "Sand",
            ParticalType::Rock => "Rock",
            ParticalType::Water => "Water",
            ParticalType::Wood => "Wood",
            ParticalType::Fire => "Fire",
            ParticalType::Smoke => "Smoke",
            ParticalType::Oil => "Oil",
            ParticalType::Gunpowder => "Gunpowder",
            ParticalType::Lava => "Lava",
            ParticalType::Acid => "Acid",
            ParticalType::Plant => "Plant",
        }
    }
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct Velocity {
    pub vx: f32,
    pub vy: f32,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Partical {
    pub partical_type: ParticalType,
    pub velocity: Velocity,
    pub is_updated: bool,
    pub color: [u8; 3],
    pub lifetime: u32,
    /// Whether this particle is part of the level's OWN placed material —
    /// the terrain `apply_level` spawns from the level data (see
    /// [`crate::game::levels::apply_level`]).
    ///
    /// Campaign right-click erase refuses level-owned cells (the erase rule:
    /// "erase undoes the player's own placement, never the level") — that is
    /// what closes the sidesteps where right-clicking the level's fires
    /// (L2) or its EraseAll targets (L3/L6) would win a level without
    /// solving it. Player-painted, runtime-spawned (`World::spawn_at`) and
    /// simulation-created particles are NOT level-owned and stay erasable,
    /// so undoing one's own placement is preserved. The flag rides along
    /// with particle movement (swaps move the whole particle), so moved
    /// level material stays level-owned.
    pub level_owned: bool,
}

impl Partical {
    /// Non-deterministic constructor: draws lifetime and colour jitter from the
    /// thread-local rng (`rand::rng()`).
    ///
    /// Kept for sandbox / back-compat contexts. Deterministic paths (the
    /// simulation, seeded spawns, level terrain) must use
    /// [`Partical::new_with_rng`] with a seeded stream instead.
    pub fn new(p_type: ParticalType) -> Partical {
        Partical::new_with_rng(p_type, &mut rand::rng())
    }

    /// Deterministic constructor: draws lifetime and colour jitter from `rng`.
    ///
    /// Given the same rng state, always produces the same particle. The rng
    /// parameter is where Fire/Smoke lifetime rolls and all colour jitter come
    /// from, so routing every spawn through a seeded stream (per-(chunk, tick)
    /// sim streams, or the world-level paint stream) makes results reproducible.
    pub fn new_with_rng(p_type: ParticalType, rng: &mut impl Rng) -> Partical {
        let lifetime = match p_type {
            ParticalType::Fire => rng.random_range(100u32..=300),
            ParticalType::Smoke => rng.random_range(50u32..=150),
            _ => 0,
        };
        Partical {
            is_updated: false,
            color: color_lookup_with_rng(&p_type, rng),
            partical_type: p_type,
            velocity: Velocity::default(),
            lifetime,
            // Constructors never produce level-owned material: only
            // `apply_level`'s terrain spawn flags a particle as level-owned.
            level_owned: false,
        }
    }
}

fn color_lookup_with_rng(p_type: &ParticalType, rng: &mut impl Rng) -> [u8; 3] {
    match p_type {
        ParticalType::Air => {
            let v: i8 = rng.random_range(-10..1i8);
            [
                (255u8).saturating_add_signed(v),
                (255u8).saturating_add_signed(v),
                (255u8).saturating_add_signed(v),
            ]
        }
        ParticalType::Sand => [
            (192u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (178u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (128u8).saturating_add_signed(rng.random_range(-10i8..10)),
        ],
        ParticalType::Rock => [
            (135u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (135u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (135u8).saturating_add_signed(rng.random_range(-10i8..10)),
        ],
        ParticalType::Water => [
            (0u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (50u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (255u8).saturating_add_signed(rng.random_range(-10i8..10)),
        ],
        ParticalType::Wood => [
            (54u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (38u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (27u8).saturating_add_signed(rng.random_range(-10i8..10)),
        ],
        ParticalType::Fire => [
            (226u8).saturating_add_signed(rng.random_range(-20i8..20)),
            (88u8).saturating_add_signed(rng.random_range(-20i8..20)),
            34,
        ],
        ParticalType::Smoke => [
            (115u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (130u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (118u8).saturating_add_signed(rng.random_range(-10i8..10)),
        ],
        // Phase 2 combustion family. Colours sit in the same muted, saturated
        // register as the terrain palette: oil is a dark amber (clearly not
        // water-blue or wood-brown), gunpowder a cold charcoal (distinct from
        // rock grey and smoke), lava a deep molten orange-red (darker and
        // redder than the fire flicker so a lava pool reads as rock-melt, not
        // open flame).
        ParticalType::Oil => [
            (92u8).saturating_add_signed(rng.random_range(-8i8..8)),
            (70u8).saturating_add_signed(rng.random_range(-8i8..8)),
            (38u8).saturating_add_signed(rng.random_range(-8i8..8)),
        ],
        ParticalType::Gunpowder => [
            (62u8).saturating_add_signed(rng.random_range(-8i8..8)),
            (60u8).saturating_add_signed(rng.random_range(-8i8..8)),
            (66u8).saturating_add_signed(rng.random_range(-8i8..8)),
        ],
        ParticalType::Lava => [
            (196u8).saturating_add_signed(rng.random_range(-14i8..14)),
            (66u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (22u8).saturating_add_signed(rng.random_range(-6i8..6)),
        ],
        // Phase 2 corrosive/living family. Acid is a corrosive yellow-green —
        // saturated enough to read as "eating" the terrain, and far from
        // water-blue, oil-amber and the grey-green of smoke. Plant is a deep
        // leafy green — darker and bluer than acid's yellow-green, and clearly
        // not wood-brown.
        ParticalType::Acid => [
            (120u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (200u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (40u8).saturating_add_signed(rng.random_range(-10i8..10)),
        ],
        ParticalType::Plant => [
            (40u8).saturating_add_signed(rng.random_range(-8i8..8)),
            (115u8).saturating_add_signed(rng.random_range(-8i8..8)),
            (55u8).saturating_add_signed(rng.random_range(-8i8..8)),
        ],
    }
}

/// Deterministic background colour for an Air cell at flat chunk index `idx`.
///
/// [`Partical::new`] jitters Air from the thread rng; bulk chunk creation must
/// not touch the thread rng — that would leak non-determinism into freshly
/// created chunks and break seeded replays (`World::hash_deterministic` mixes
/// every cell's colour). This derives the same jitter band from the cell index
/// instead, so every run produces bit-identical fresh chunks.
pub(crate) fn air_color(idx: usize) -> [u8; 3] {
    // Knuth multiplicative hash over the flat index, mapped into the same
    // 245..=255 white band color_lookup_with_rng uses for Air.
    let v = (((idx as u64).wrapping_mul(2654435761) >> 25) % 11) as i8 - 10;
    let c = 255u8.saturating_add_signed(v);
    [c, c, c]
}

// type Grid = [[u32; GRID_WIDTH]; GRID_HEIGHT];

#[derive(Debug)]
pub struct Map {
    pub grid: Vec<Vec<Partical>>,
}

pub fn get_index(x: isize, y: isize) -> isize {
    x + y * GRID_WIDTH as isize
}

impl Map {
    pub fn get_at(&self, x: isize, y: isize) -> Option<&Partical> {
        self.grid.get(y as usize)?.get(x as usize)
    }

    pub fn get_mut_at(&mut self, x: isize, y: isize) -> Option<&mut Partical> {
        self.grid.get_mut(y as usize)?.get_mut(x as usize)
    }

    pub fn set_at(&mut self, x: isize, y: isize, partical: Partical) -> Option<()> {
        if !self.within_bounds(x, y) {
            return None;
        }

        self.grid[y as usize][x as usize] = partical;
        Some(())
    }

    pub fn get_coord(&self, index: isize) -> (isize, isize) {
        let x = index.rem_euclid(GRID_WIDTH as isize);
        let y = index / GRID_WIDTH as isize;

        (x, y)
    }

    pub fn within_bounds(&self, x: isize, y: isize) -> bool {
        y >= 0 && y < GRID_HEIGHT as isize && x >= 0 && x < GRID_WIDTH as isize
    }

    pub fn swap(&mut self, x1: isize, y1: isize, x2: isize, y2: isize) -> Option<()> {
        let p2 = self.get_mut_at(x2, y2).unwrap().clone();
        let p1 = self.get_mut_at(x1, y1).unwrap().clone();

        self.set_at(x2, y2, p1).unwrap();
        self.set_at(x1, y1, p2).unwrap();

        Some(())
    }

    pub fn swap_checked(&mut self, x1: isize, y1: isize, x2: isize, y2: isize) -> Option<()> {
        if self.within_bounds(x2, y2) {
            return self.swap(x1, y1, x2, y2);
        }

        None
    }

    pub fn is_empty(&self, x: isize, y: isize) -> bool {
        if !self.within_bounds(x, y) {
            return false;
        }

        if self.get_at(x, y).is_some() {
            return false;
        }

        true
    }
    pub fn is_avalible(&self, x: isize, y: isize) -> bool {
        if !self.within_bounds(x, y) {
            return false;
        }

        if let Some(val) = self.get_at(x, y) {
            return val.partical_type == ParticalType::Air;
        }

        false
    }

    pub fn is_occupied(&self, x: isize, y: isize) -> bool {
        if !self.within_bounds(x, y) {
            return false;
        }

        if self.get_at(x, y).is_some() {
            return true;
        }

        false
    }
}

#[test]
fn test_saturating_add_on_unsigned() {
    let a = 0u8.saturating_add_signed(-10i8);
    let b = 255u8.saturating_add_signed(10i8);

    assert_eq!(a, 0);
    assert_eq!(b, 255);
}
