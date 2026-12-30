//! The four chapter-1 tutorial levels, each a readable builder function.
//!
//! Terrain style: bedrock floor (`Rock`, y 0–3), rolling sand dunes or authored
//! basins, wood structures as specified. Everything is deterministic: dune
//! jitter comes from a std LCG seeded per level — no rand dependency.
//!
//! Levels fit one 500×250 viewport; coordinates are world space, y UP,
//! origin bottom-left.

use crate::level::{encode_rle_runs, LevelFile, PaletteEntry, Stars, Terrain, Zone, Goal};
use powder::map::ParticalType;

/// Flat cell grid, indexed `x + y * width` (y up, row-major from y=0).
pub struct Grid {
    pub w: usize,
    pub h: usize,
    pub cells: Vec<ParticalType>,
}

impl Grid {
    pub fn new(w: usize, h: usize) -> Self {
        Grid {
            w,
            h,
            cells: vec![ParticalType::Air; w * h],
        }
    }

    pub fn set(&mut self, x: i32, y: i32, t: ParticalType) {
        if x >= 0 && (x as usize) < self.w && y >= 0 && (y as usize) < self.h {
            self.cells[y as usize * self.w + x as usize] = t;
        }
    }

    /// Fill `[x0, x0+w) × [y0, y0+h)` (y up).
    pub fn fill_rect(&mut self, x0: i32, y0: i32, w: i32, h: i32, t: ParticalType) {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                self.set(x, y, t.clone());
            }
        }
    }

    pub fn count(&self, t: &ParticalType) -> usize {
        self.cells.iter().filter(|c| **c == *t).count()
    }

    /// Merge adjacent same-type cells into `[name, count]` runs (row-major).
    pub fn rle(&self) -> Vec<(String, u64)> {
        encode_rle_runs(&self.cells)
    }
}

/// Deterministic std LCG (Knuth constants) — dune jitter only.
pub struct Lcg(u64);

impl Lcg {
    pub fn new(seed: u64) -> Self {
        Lcg(seed.wrapping_mul(0x9E3779B97F4A7C15) ^ 0xD1342540DEF6D2)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    pub fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + (self.next() % (hi - lo + 1) as u64) as i32
    }
}

fn bedrock(g: &mut Grid) {
    g.fill_rect(0, 0, g.w as i32, 4, ParticalType::Rock);
}

// ---------------------------------------------------------------------------
// L1 — First Rain (zone_fill): water flows downhill and pools; quotas are
// limited; sand can dam/channel.
// ---------------------------------------------------------------------------

pub fn first_rain() -> LevelFile {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);

    // Rolling sand dunes on the left half (x 0–340), heights 4–20 above the
    // bedrock surface: two sine waves for the roll + LCG jitter, clamped.
    let mut lcg = Lcg::new(101);
    for x in 0..=340i32 {
        let xf = x as f64;
        let base = 12.0 + 6.0 * (xf / 38.0).sin() + 4.0 * (xf / 11.0 + 1.7).sin();
        let height = (base + lcg.range(-2, 2) as f64).clamp(4.0, 20.0) as i32;
        for y in 4..=3 + height {
            g.set(x, y, ParticalType::Sand);
        }
    }

    // Dry basin on the right: floor at y 4 (bedrock top), walls at x 350 and
    // x 480 rising to y 24. Interior x 351–479 stays open air.
    for y in 0..=24 {
        g.set(350, y, ParticalType::Rock);
        g.set(480, y, ParticalType::Rock);
    }

    LevelFile {
        name: "First Rain".into(),
        chapter: 1,
        size: [500, 250],
        seed: 101,
        terrain: Terrain::Rle(g.rle()),
        zones: vec![Zone {
            id: "outlet".into(),
            x: 430,
            y: 4,
            w: 50,
            h: 16,
        }],
        goal: Goal::ZoneFill {
            zone: "outlet".into(),
            element: "Water".into(),
            need: 40,
        },
        palette: vec![
            PaletteEntry::new("Water", 60),
            PaletteEntry::new("Sand", 20),
        ],
        par_ticks: 300,
        stars: Stars {
            one: 600,
            two: 450,
            three: 300,
        },
    }
}

// ---------------------------------------------------------------------------
// L2 — The Grove (keep_alive): water extinguishes fire; fire spreads; spend
// water wisely.
//
// Design note (tuned vs. the brief): the brief places the base fires *inside*
// the column footprint (column y 6–30, fire at y 7 centre). A fire fully
// surrounded by wood can never be reached by water — the wood shell blocks it —
// which would make the level unwinnable. The columns here start at y 8 and the
// fire sits at y 7 directly beneath each column base: still "at the base of the
// column", but side-exposed so water poured on the floor beside the column can
// reach it. Each threatened column gets a three-cell fire line across its base
// (one fire per column can fail to catch — 2 %/tick spread — making the lose
// condition probabilistic; a full base line makes it near-certain).
// ---------------------------------------------------------------------------

pub const GROVE_COLUMNS: [i32; 5] = [60, 130, 200, 270, 340];
pub const GROVE_FIRE_COLUMNS: [i32; 2] = [130, 270];

pub fn the_grove() -> LevelFile {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);
    // Flat sand floor to y 6.
    g.fill_rect(0, 4, 500, 3, ParticalType::Sand);
    // Five wood columns, width 3, height 25 (y 8–32).
    for cx in GROVE_COLUMNS {
        g.fill_rect(cx - 1, 8, 3, 25, ParticalType::Wood);
    }
    // Fire lines at the base of columns 2 and 4 (y 7, under the column bases).
    for cx in GROVE_FIRE_COLUMNS {
        for dx in -1..=1 {
            g.set(cx + dx, 7, ParticalType::Fire);
        }
    }

    LevelFile {
        name: "The Grove".into(),
        chapter: 1,
        size: [500, 250],
        seed: 202,
        terrain: Terrain::Rle(g.rle()),
        zones: vec![],
        goal: Goal::KeepAlive {
            protect: "Wood".into(),
            min_count: 300,
            until_tick: 1000,
        },
        palette: vec![PaletteEntry::new("Water", 25)],
        par_ticks: 1000,
        stars: Stars {
            one: 1200,
            two: 1100,
            three: 1000,
        },
    }
}

// ---------------------------------------------------------------------------
// L3 — Pyre (erase_all): fire spreads to adjacent wood; plan ignition points
// so the chain reaches everything; 5 fires must cover the lattice.
//
// Design note (tuned vs. the brief): the brief's lattice (beams x 40–360,
// posts every 80 cells) is ~2200 wood cells strung on 320-cell single-file
// beams. Fire spreads at 2 %/tick per wood neighbour, so a burning frontier
// advances ~1 cell per 25–50 ticks along a beam: the brief's geometry needs
// several thousand ticks to erase, far outside par. The lattice here keeps the
// same structure — three width-2 beams, vertical posts, a base pile — but at a
// scale the chain can actually reach: beams x 170–330, posts every 20 cells.
// Every beam segment is ≤ 20 cells, so five fires placed on posts/pile cover
// the whole lattice within par. `pyre_spec_grid` keeps the brief's original
// geometry for the playtest baseline that documents why it was retuned.
// ---------------------------------------------------------------------------

pub const PYRE_BEAM_YS: [i32; 3] = [10, 16, 22];
pub const PYRE_X0: i32 = 170;
pub const PYRE_X1: i32 = 330;
/// Suggested ignition points for the playtest script (posts between beams,
/// plus one in the pile): mimics a player who planned coverage.
pub const PYRE_FIRE_POINTS: [(i32, i32); 5] = [
    (170, 12),
    (210, 12),
    (250, 6),
    (290, 12),
    (330, 12),
];

pub fn pyre_grid() -> Grid {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);
    // Three horizontal wood beams (width 2), x 170–330.
    for y in PYRE_BEAM_YS {
        g.fill_rect(PYRE_X0, y, PYRE_X1 - PYRE_X0 + 1, 2, ParticalType::Wood);
    }
    // Vertical wood posts every 20 cells, y 4–26.
    let mut x = PYRE_X0;
    while x <= PYRE_X1 {
        for y in 4..=26 {
            g.set(x, y, ParticalType::Wood);
        }
        x += 20;
    }
    // Wood pile at the base (x 230–270, y 4–8).
    g.fill_rect(230, 4, 41, 5, ParticalType::Wood);
    g
}

pub fn pyre() -> LevelFile {
    let g = pyre_grid();
    LevelFile {
        name: "Pyre".into(),
        chapter: 1,
        size: [500, 250],
        seed: 303,
        terrain: Terrain::Rle(g.rle()),
        zones: vec![],
        goal: Goal::EraseAll {
            element: "Wood".into(),
        },
        palette: vec![PaletteEntry::new("Fire", 5)],
        par_ticks: 800,
        stars: Stars {
            one: 1000,
            two: 900,
            three: 800,
        },
    }
}

/// The brief's original (untuned) lattice — beams x 40–360, posts every 80 —
/// used only by the `--pyre-spec` playtest baseline. Not shipped.
pub fn pyre_spec_grid() -> Grid {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);
    for y in PYRE_BEAM_YS {
        g.fill_rect(40, y, 321, 2, ParticalType::Wood);
    }
    for x in [40, 120, 200, 280, 360] {
        for y in 4..=24 {
            g.set(x, y, ParticalType::Wood);
        }
    }
    g.fill_rect(180, 4, 41, 5, ParticalType::Wood);
    g
}

/// Ignition points for the spec baseline: pile centre + post/beam junctions.
pub const PYRE_SPEC_FIRE_POINTS: [(i32, i32); 5] = [
    (200, 6),
    (40, 12),
    (120, 12),
    (280, 12),
    (360, 12),
];

// ---------------------------------------------------------------------------
// L4 — The Dam (contain): containment, gaps and height; water pressure finds
// every gap.
//
// Design note (tuned vs. the brief): the brief's lake is sealed by full rock
// walls at x 20 and x 150 up to y 44 with the water surface at y 40 — nothing
// can leak, so the contain goal is won with zero action. The right wall here
// carries a breach (open cells y 26–39) near the water line: the lake drains
// through it onto the sand slope and creeps toward the protected zone. The
// player spends the wood/rock quota on a dam wall before the water arrives.
// ---------------------------------------------------------------------------

pub const DAM_BREACH_Y0: i32 = 26;
pub const DAM_BREACH_Y1: i32 = 39;

pub fn the_dam() -> LevelFile {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);

    // Left lake wall.
    for y in 0..=44 {
        g.set(20, y, ParticalType::Rock);
    }
    // Right lake wall with a breach at y 26–39 (the leak the player must dam).
    for y in 0..DAM_BREACH_Y0 {
        g.set(150, y, ParticalType::Rock);
    }
    for y in DAM_BREACH_Y1 + 1..=44 {
        g.set(150, y, ParticalType::Rock);
    }
    // Lake: x 21–149 filled with water y 4–40.
    g.fill_rect(21, 4, 129, 37, ParticalType::Water);

    // Gentle sand slope from x 150 to x 480: height falls from 22 at x 151 to
    // 2 at x 479 (surface y 26 → y 6), so water leaving the breach flows right
    // and down toward the protected zone.
    for x in 151..=479i32 {
        let h = 2 + (((479 - x) * 20 + 164) / 328);
        for y in 4..=3 + h {
            g.set(x, y, ParticalType::Sand);
        }
    }

    LevelFile {
        name: "The Dam".into(),
        chapter: 1,
        size: [500, 250],
        seed: 404,
        terrain: Terrain::Rle(g.rle()),
        zones: vec![Zone {
            id: "protected".into(),
            x: 400,
            y: 4,
            w: 60,
            h: 30,
        }],
        goal: Goal::Contain {
            element: "Water".into(),
            zone: "protected".into(),
            until_tick: 800,
        },
        palette: vec![
            PaletteEntry::new("Wood", 40),
            PaletteEntry::new("Rock", 30),
        ],
        par_ticks: 800,
        stars: Stars {
            one: 1000,
            two: 900,
            three: 800,
        },
    }
}

/// All four chapter-1 levels, in play order.
pub fn build_all() -> Vec<LevelFile> {
    vec![first_rain(), the_grove(), pyre(), the_dam()]
}

/// Quick per-level content summary for the generator's report.
pub fn summarize(level: &LevelFile) -> String {
    let cells = crate::level::decode_rle(level).expect("generated level decodes");
    let mut counts: Vec<String> = Vec::new();
    for name in crate::level::PHASE1_ELEMENTS {
        let t = crate::level::element_from_name(name).unwrap();
        let n = cells.iter().filter(|c| **c == t).count();
        if n > 0 {
            counts.push(format!("{}={}", name, n));
        }
    }
    format!(
        "{} (seed {}): {} | wood cells check: {}",
        level.name,
        level.seed,
        counts.join(" "),
        cells
            .iter()
            .filter(|c| **c == ParticalType::Wood)
            .count()
    )
}
