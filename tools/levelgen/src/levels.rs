//! The four chapter-1 tutorial levels, each a readable builder function.
//!
//! Terrain style: bedrock floor (`Rock`, y 0–3), rolling sand dunes or authored
//! basins, wood structures as specified. Everything is deterministic: dune
//! jitter comes from a std LCG seeded per level — no rand dependency.
//!
//! Levels fit one 500×250 viewport; coordinates are world space, y UP,
//! origin bottom-left.

use crate::level::{
    encode_rle_runs, Goal, LevelFile, PaletteEntry, Stars, SurvivalStars, Terrain, Zone,
};
use powder::map::ParticalType;
// The round-2 clarity rework shares its play-area geometry with the winning-
// run scripts (`powder::game::runs`), so terrain and solution can never
// disagree about where the puzzle's moving parts are.
pub use powder::game::runs::{
    BLAST_BASIN_WALL_X, BLAST_BASIN_WALL_Y0, BLAST_BASIN_WALL_Y1, BLAST_CISTERN_H, BLAST_CISTERN_W,
    BLAST_CISTERN_X, BLAST_CISTERN_Y, BLAST_RESERVOIR_H, BLAST_RESERVOIR_W, BLAST_RESERVOIR_X,
    BLAST_RESERVOIR_Y, BLAST_RIDGE_W, BLAST_RIDGE_X, BLAST_RIDGE_Y0, BLAST_RIDGE_Y1, DAM_LAKE_H,
    DAM_LAKE_W, DAM_LAKE_X, DAM_LAKE_Y, DAM_MOUTH_X, DAM_MOUTH_Y0, DAM_MOUTH_Y1, DAM_TUNNEL_X1,
    DRIP_GARDEN_ACID_EVERY, DRIP_GARDEN_SEED_STEP, DRIP_GARDEN_TERRACE_BASE_Y,
    DRIP_GARDEN_TERRACE_RISE, DRIP_GARDEN_TERRACE_STEPS, DRIP_GARDEN_TERRACE_W,
    DRIP_GARDEN_TERRACE_X0, DRIP_GARDEN_WALL_EAST_X, DRIP_GARDEN_WALL_WEST_X, OIL_RUN_BRAZIER_H,
    OIL_RUN_BRAZIER_W, OIL_RUN_BRAZIER_X, OIL_RUN_BRAZIER_Y, OIL_RUN_FIRE_X, OIL_RUN_FIRE_Y,
    OIL_RUN_SHAFT_EAST_X, OIL_RUN_SHAFT_WEST_X, OIL_RUN_SHAFT_Y0, OIL_RUN_SHAFT_Y1,
    SPROUT_SEED_STEP, SPROUT_TERRACE_BASE_Y, SPROUT_TERRACE_RISE, SPROUT_TERRACE_STEPS,
    SPROUT_TERRACE_W, SPROUT_TERRACE_X0, SPROUT_WALL_EAST_X, SPROUT_WALL_WEST_X,
    STEAM_BASIN_EAST_X, STEAM_BASIN_WEST_X, STEAM_BASIN_Y0, STEAM_BASIN_Y1,
};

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
//
// Clarity pass (chapter-1 rework): the zone carries the display label
// "Catch Basin" and the level carries a plain `goal_sentence` — the HUD never
// quotes the internal zone id. The zone (y 4–20) reaches above the
// palette-bar band (y 0–13), and the pour solution is unchanged.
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
            label: Some("Catch Basin".into()),
        }],
        goal: Goal::ZoneFill {
            zone: "outlet".into(),
            element: "Water".into(),
            need: 40,
        },
        goal_sentence: Some(
            "The basin sits dry on the right. Pour water into the catch basin and let it pool deep."
                .into(),
        ),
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
        survival_stars: None,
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
// reach it.
//
// Round-4 rework (the margin pass): each threatened column's base line is
// TWO fires flanking a centre gap — the gap cell is itself a cardinal
// neighbour of BOTH flanking fires, so one water drop snuffs a whole line,
// and because the sim checks water BEFORE it spreads, a line snuffed on its
// first tick never ignites the column at all. Doing nothing still loses: the
// flanking fires ignite the column bases and burn both threatened columns
// down (the playtest's no-water scenario).
//
// Round-5 rework (the human-paced plans pass): a pocket is carved in the
// sand directly under each fire — (cx-1, 6) and (cx+1, 6), the y=5 sand
// below them keeping any water that lands there resting. Water only rests
// where the cell below it is solid, and a snuff needs water on a fire's
// cardinal neighbour at the fire's first tick, so the pockets give a
// hand-drawn water line a second stable snuffing height below the fires (the
// fire row y 7 itself stays the first: water drawn across it rests beside
// the fires on the y=6 sand). The human plan draws a short water line across
// the gap and both fires of each pair at y 7 plus a shorter line one row
// above (y 8) in the opening pause: however the hand lands 1-2 cells off,
// water rests on a cardinal neighbour of every fire of its pair (the
// measured sweep: the old four single clicks scored 1/20 because a click
// landing 1-2 cells low painted into solid sand and no water landed at all).
// A line drawn two cells high lets a fire take its 2 %/tick roll or two
// before the water settles — a rolled ignition costs a few base cells at
// most, and losing the level takes BOTH threatened columns burning down
// (one column's slow burn lands wood ~325+, clear of min_count 300). The
// wood total (375) and the minimum (300) are untouched. The firefight and
// the puzzle are unchanged.
//
// Clarity pass (chapter-1 rework): fixed-tick stars measured nothing — every
// win settles at tick 1000 — so the win is rated by the wood still standing
// at the win tick: `survival_stars` (one = min_count 300: every win earns at
// least 1★; three = 365 of the 375 starting cells: a near-pristine snuff —
// the scripted snuff loses no wood at all).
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
    // The snuff pockets (round-5): carve the sand cell directly under each
    // fire — the y=5 sand below keeps resting water on the fire's underside
    // (see the round-5 rework note).
    for cx in GROVE_FIRE_COLUMNS {
        for dx in [-1, 1] {
            g.set(cx + dx, 6, ParticalType::Air);
        }
    }
    // Fire lines at the base of columns 2 and 4 (y 7, under the column
    // bases): two fires flanking the centre gap — the gap cell is a cardinal
    // neighbour of both fires (see the round-4/5 notes above).
    for cx in GROVE_FIRE_COLUMNS {
        for dx in [-1, 1] {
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
        goal_sentence: Some(
            "Fires are lit under two grove columns. Snuff them with water before the wood burns away."
                .into(),
        ),
        palette: vec![PaletteEntry::new("Water", 25)],
        par_ticks: 1000,
        stars: Stars {
            one: 1200,
            two: 1100,
            three: 1000,
        },
        survival_stars: Some(SurvivalStars {
            one: 300,
            two: 340,
            three: 365,
        }),
    }
}

// ---------------------------------------------------------------------------
// L3 — Pyre (erase_all): fire spreads to adjacent wood; plan ignition points
// so the chain reaches everything; 5 fires must cover the lattice.
//
// Design note (tuned vs. the brief, twice): the brief's lattice (beams
// x 40–360, posts every 80) is ~2200 wood cells strung on 320-cell single-file
// beams. Fire spreads at 2 %/tick per wood neighbour, so a burning frontier
// advances ~1 cell per 25–50 ticks along a beam — and chains *stall* whenever
// a fire expires before igniting the next cell: the first compacted lattice
// (beams x 170–330, posts every 20) still stranded 465 of 1309 cells after
// 2000 ticks in headless playtest. Single-file wood chains are unreliable in
// this engine, so the shipped level is five solid pyre stacks (11×6 each):
// dense 2D spread burns each stack reliably from its centre fire within par,
// and the five-fire quota still poses the coverage puzzle (every stack needs
// a fire; misplace one and EraseAll fails). `pyre_spec_grid` keeps the brief's
// original geometry for the `--pyre-spec` baseline that documents the retune.
//
// Clarity pass (chapter-1 rework): a plain `goal_sentence` replaces the
// generated objective. The tick stars stay — EraseAll is a speed goal, so
// ticks rate it meaningfully (the scripted ignition burns all 330 cells by
// tick 290, par 800). The five-fire coverage puzzle is unchanged.
//
// Round-4 rework (the spare-fire quota): a fire lives 100–300 ticks and
// ignites wood at 2 %/tick, so a single fire expires before its stack catches
// ~3 % of the time; with a quota of exactly 5 one expired fire ended the
// attempt with no redo.
//
// Round-5 rework (the human-paced plans pass): the Fire quota is 30 and each
// pyre is lit with a short hand-drawn line, not a single click. The sweep's
// placement jitter moves every stroke 1–2 cells, and a single click on a
// stack top misses the stack's ignition halo almost every time under that
// jitter — fire ignites wood only in a cardinal neighbour, and fire never
// moves. Each pyre's stroke is one path: a row across the stack (inside the
// wood, where paint lands on nothing) climbing a column of fire cells above
// the stack top. Whatever 1–2-cell slip the hand adds, one of the column's
// fire cells lands on the stack's top halo row, so every stack gets its fire;
// the cells inside the wood cost no quota (paint only lands on Air), so the
// five-line play spends ~15 of the 30 — the unspent half satisfies the 3★
// slack rule (≥ 10 % of the palette quota unspent) with room to spare, and
// the spare fires let a player relight an expired stack.
// ---------------------------------------------------------------------------

/// Five pyre stack centres (x). Each stack is a solid wood block 11 wide ×
/// 6 tall (y 4–9) — dense enough that fire spreads through it in 2D within
/// par (single-file wood chains at 2 %/tick cannot be relied on — see the
/// design notes in levels/README.md).
pub const PYRE_STACK_CENTRES: [i32; 5] = [90, 170, 250, 330, 410];
// The ignition points live with the shared winning-run script
// (`powder::game::runs::PYRE_FIRE_POINTS`) — the playtest drives that same
// script, so the solution and the puzzle can never disagree.

pub fn pyre_grid() -> Grid {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);
    for cx in PYRE_STACK_CENTRES {
        g.fill_rect(cx - 5, 4, 11, 6, ParticalType::Wood);
    }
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
        goal_sentence: Some(
            "Five pyres stand in the field. Light one fire on each and let every stack burn to ash."
                .into(),
        ),
        // Forty fires for five line-ignited pyres (round-5): the five-line
        // play spends ~20 at rest, and the sweep's 1-2-cell jitter pushes some
        // line cells onto air (measured: up to ~37 spent on a heavy slip), so
        // an expired fire stays relightable and the unspent slack carries the
        // 3★ rule. Measured up from 30: at 30 the jitter's extra paint
        // exhausted the quota in ~10 % of sweep variations.
        palette: vec![PaletteEntry::new("Fire", 40)],
        par_ticks: 800,
        stars: Stars {
            one: 1000,
            two: 900,
            three: 800,
        },
        survival_stars: None,
    }
}

/// The brief's original (untuned) lattice — beams x 40–360, posts every 80 —
/// used only by the `--pyre-spec` playtest baseline. Not shipped.
pub fn pyre_spec_grid() -> Grid {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);
    for y in [10, 16, 22] {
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
pub const PYRE_SPEC_FIRE_POINTS: [(i32, i32); 5] =
    [(200, 6), (40, 12), (120, 12), (280, 12), (360, 12)];

// ---------------------------------------------------------------------------
// L4 — The Dam (contain): containment, gaps and height; water pressure finds
// every gap.
//
// Design note (tuned vs. the brief): the brief's lake is sealed by full rock
// walls at x 20 and x 150 up to y 44 with the water surface at y 40 — nothing
// can leak, so the contain goal is won with zero action. The shipped right
// wall carries the conduit mouth (open cells y 4–28) instead: the lake drains
// through it into the enclosed conduit and out at x 400 toward the protected
// zone (see the in-builder notes and `levelgen playtest --dam-sweep`). The
// player plugs the mouth with the wood/rock quota before the water arrives.
//
// Clarity pass (chapter-1 rework): the zone carries the display label "Sand
// Flats" and the level a plain `goal_sentence` — no internal id in the HUD.
// Fixed-tick stars measured nothing — every win settles at tick 800 — so the
// win is rated by the lake body still held at the win tick: `survival_stars`
// (water contained, thresholds read off the `levelgen playtest --plug-sweep`
// curve: plug t0 holds 4773, the shipped t20 plug holds 4599, the latest
// winning plugs (~t150–200) hold ~4250–4300). The mouth plug and the puzzle
// are unchanged.
// ---------------------------------------------------------------------------

// The mouth/conduit/lake geometry lives with the shared winning-run script
// (`powder::game::runs`: DAM_MOUTH_*, DAM_TUNNEL_X1, DAM_LAKE_*) — the
// builder and the solution read the same constants, so terrain and star rule
// can never disagree about where the lake is.

pub fn the_dam() -> LevelFile {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);

    // Left lake wall.
    for y in 0..=44 {
        g.set(20, y, ParticalType::Rock);
    }
    // Right lake wall with the conduit mouth (y 4–28) — the only leak.
    for y in 0..DAM_MOUTH_Y0 {
        g.set(DAM_MOUTH_X, y, ParticalType::Rock);
    }
    for y in DAM_MOUTH_Y1 + 1..=44 {
        g.set(DAM_MOUTH_X, y, ParticalType::Rock);
    }
    // Lake: x 21–149 filled with water y 4–40 (the shared DAM_LAKE_* rect —
    // the Contain star rule rates the win by this body's survival).
    g.fill_rect(
        DAM_LAKE_X,
        DAM_LAKE_Y,
        DAM_LAKE_W,
        DAM_LAKE_H,
        ParticalType::Water,
    );

    // Rock conduit (tuned design — see levels/README.md): the lake drains
    // through the mouth into an enclosed tunnel (interior y 4–28, rock roof
    // y 29–31, x 151–399). A full lake floods any open terrain at ~5 cells/tick
    // no matter how small the breach (measured by `levelgen playtest
    // --dam-sweep`), and any enclosure tall enough to hold the lake would never
    // overflow — so the conduit gives the Contain goal real semantics: the
    // tunnel fills, then overflows at x 400 toward the protected zone. The
    // player plugs the mouth (or walls the tunnel) before it fills; water
    // pressure finds gaps in a partial plug.
    for y in DAM_MOUTH_Y1 + 1..=DAM_MOUTH_Y1 + 3 {
        for x in DAM_MOUTH_X + 1..=DAM_TUNNEL_X1 {
            g.set(x, y, ParticalType::Rock);
        }
    }

    // Gentle sand runout x 400–479 (h 4 → 2, surface y 8 → 6) under the
    // protected zone: conduit overflow lands here and spreads into the zone.
    for x in 400..=479i32 {
        let h = 4 - ((x - 400) * 2) / 79;
        for y in 4..=3 + h.max(2) {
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
            label: Some("Sand Flats".into()),
        }],
        goal: Goal::Contain {
            element: "Water".into(),
            zone: "protected".into(),
            until_tick: 800,
        },
        goal_sentence: Some(
            "The lake is draining. Plug the conduit mouth with rock before the water floods the sand flats."
                .into(),
        ),
        palette: vec![PaletteEntry::new("Wood", 40), PaletteEntry::new("Rock", 30)],
        par_ticks: 800,
        stars: Stars {
            one: 1000,
            two: 900,
            three: 800,
        },
        survival_stars: Some(SurvivalStars {
            one: 4000,
            two: 4400,
            three: 4650,
        }),
    }
}

// ---------------------------------------------------------------------------
// Chapter 2 — Heat & powder: Oil, Gunpowder, Lava (game-plan §5/§6).
//
// Each chapter-2 level introduces one new element and its verb, and the
// chapter finale combines two of them. All fit one 500×250 viewport.
// ---------------------------------------------------------------------------

/// L5 — Oil Run (zone_fill, Oil) — round-2 clarity rework.
///
/// Oil is a light, flammable liquid: it falls down a shaft and pools, and it
/// burns with a long, steady fire. A fire burns inside the pour shaft — oil
/// poured past it ignites (25 %/tick) and burns away — so the player must
/// snuff it with water first (the Phase 1 extinguish rule) or pour around it.
/// Teaches: oil flows/falls, oil is flammable, water extinguishes, quotas.
///
/// Rework notes (the round-2 clarity standard, shared with the L8/L9 pilots):
/// * **Nothing under the palette bar.** The brazier basin sits on a
///   full-width rock pedestal (top y 15): the oil pools at y 16+ and the zone
///   (y 16–29) is clear of the bottom bar band (y 0–13).
/// * **The board fills.** The pour shaft now runs the full board height
///   (y 21–200): the oil *runs* ~185 cells from the top of the board down to
///   the basin — the level's name on the board — and the pedestal ground band
///   (y 4–15) runs to both edges instead of leaving the basin floating in
///   empty space.
/// * **No dead decoration.** There was none to drop (the old board was
///   bedrock + basin + shaft + the hazard fire, all load-bearing); the fire
///   is the puzzle, not scenery.
/// * **No id leak.** The zone carries the display label "Brazier" and the
///   level carries a plain `goal_sentence`.
///
/// Geometry: a vertical pour shaft (rock walls x 100 / x 112, interior
/// x 101–111, y 21–200) drops into the brazier basin (rock walls x 80 /
/// x 230, y 16–32) on the pedestal. A terrain fire sits in the shaft at
/// (106, 100), mid-fall. The snuff/pour geometry lives with the shared
/// winning-run script (`powder::game::runs`).
pub fn oil_run() -> LevelFile {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);

    // Pedestal: full-width rock band x 0–499, y 4–15 (top y 15) — the ground
    // fills the board and every play body sits above the palette-bar band.
    g.fill_rect(0, 4, 500, 12, ParticalType::Rock);
    // Brazier basin on the pedestal: rock walls x 80 and x 230 (y 16–32);
    // interior x 81–229 is open air down to the pedestal top. Oil poured down
    // the shaft pools here (it floats on any water that reaches it).
    for y in 16..=32 {
        g.set(80, y, ParticalType::Rock);
        g.set(230, y, ParticalType::Rock);
    }
    // Pour shaft: rock walls x 100 and x 112 (y 21–200); interior x 101–111
    // is the falling column. The shaft mouth opens into the basin (the basin
    // floor is the pedestal top y 15; the mouth sits at y 21).
    for y in OIL_RUN_SHAFT_Y0..=OIL_RUN_SHAFT_Y1 {
        g.set(OIL_RUN_SHAFT_WEST_X, y, ParticalType::Rock);
        g.set(OIL_RUN_SHAFT_EAST_X, y, ParticalType::Rock);
    }
    // The hazard: a fire burning in the shaft, mid-fall. Oil poured past it
    // ignites; the player snuffs it with water first (or waits out its
    // 100–300 tick lifetime, or pours around it).
    g.set(OIL_RUN_FIRE_X, OIL_RUN_FIRE_Y, ParticalType::Fire);

    LevelFile {
        name: "Oil Run".into(),
        chapter: 2,
        size: [500, 250],
        seed: 505,
        terrain: Terrain::Rle(g.rle()),
        zones: vec![Zone {
            id: "brazier".into(),
            x: OIL_RUN_BRAZIER_X,
            y: OIL_RUN_BRAZIER_Y,
            w: OIL_RUN_BRAZIER_W,
            h: OIL_RUN_BRAZIER_H,
            label: Some("Brazier".into()),
        }],
        goal: Goal::ZoneFill {
            zone: "brazier".into(),
            element: "Oil".into(),
            need: 30,
        },
        // No em dash / arrows: FONT8X8 has no glyph for them (the
        // font-coverage test in render.rs fails the build if one returns).
        goal_sentence: Some(
            "Fill the brazier with oil. Snuff the shaft fire with water first, or the oil burns."
                .into(),
        ),
        palette: vec![PaletteEntry::new("Oil", 50), PaletteEntry::new("Water", 15)],
        par_ticks: 400,
        stars: Stars {
            one: 800,
            two: 600,
            three: 400,
        },
        survival_stars: None,
    }
}

/// L6 — Powder Cache (erase_all, Gunpowder) — round-2 clarity rework.
///
/// Gunpowder is inert until fire or lava touches it, then detonates — and a
/// detonation fuses any powder within radius 6, so a packed cache chain-
/// detonates from a single ignition. Five separated caches must each be
/// ignited: the coverage puzzle is real (misplace a fire and that cache
/// survives `EraseAll`). Teaches: gunpowder chains, plan ignition coverage.
/// Caches are 90 cells apart — far beyond the radius-6 chain — so no cache
/// can light another.
///
/// Round-5 rework (the human-paced plans pass): the Fire quota is 30 and each
/// cache is lit with a short hand-drawn line, not a single click. The sweep's
/// placement jitter moves every stroke 1–2 cells, and a single click above a
/// cache top misses the cache almost every time under that jitter — fire
/// detonates powder only in a cardinal neighbour, and fire never moves. Each
/// cache's stroke is one path: a row across the cache (inside the powder,
/// where paint lands on nothing) climbing a column of fire cells above the
/// cache top. Whatever 1–2-cell slip the hand adds, one of the column's fire
/// cells lands on the cache's top halo row and the cache detonates for sure
/// (ignition by contact is deterministic — no per-tick roll); the cells
/// inside the powder cost no quota (paint only lands on Air), so the five-line
/// play spends ~15 of the 30 — the unspent half satisfies the 3★ slack rule
/// (≥ 10 % of the palette quota unspent). The puzzle is unchanged: five
/// caches far apart, each needs its own fire.
///
/// Rework notes (the round-2 clarity standard, shared with the L8/L9 pilots):
/// * **Nothing under the palette bar.** The caches sit on a full-width rock
///   shelf (top y 15): the powder stacks at y 16–20, clear of the bottom bar
///   band (y 0–13) — the whole puzzle reads on the board, and the demolition
///   craters the blasts carve in the shelf read as consequences, not damage.
/// * **The board fills.** The shelf band (y 4–15) runs to both edges instead
///   of leaving five caches sitting in an empty void; the spread across
///   x 65–435 is the coverage puzzle's own geometry.
/// * **No dead decoration.** Nothing to drop — bedrock, shelf, caches and the
///   five ignition points are all load-bearing. The ignition points live with
///   the shared winning-run script (`powder::game::runs`), so the playtest
///   verdict and the progression captures light the same five fuses.
pub fn powder_cache() -> LevelFile {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);

    // Rock shelf: full-width band x 0–499, y 4–15 (top y 15) — the caches sit
    // above the palette-bar band and the blasts leave readable craters.
    g.fill_rect(0, 4, 500, 12, ParticalType::Rock);
    // Five gunpowder caches (solid blocks, y 16–20) on the shelf, centres
    // 90 apart. Each is ≤ 14 wide, so one ignition chains the whole block
    // (every cell is within the radius-6 fuse reach of a chain front).
    const CACHE_CENTRES: [i32; 5] = [70, 160, 250, 340, 430];
    const CACHE_HALFWIDTHS: [i32; 5] = [5, 6, 4, 7, 5];
    for (cx, hw) in CACHE_CENTRES.iter().zip(CACHE_HALFWIDTHS.iter()) {
        g.fill_rect(cx - hw, 16, hw * 2, 5, ParticalType::Gunpowder);
    }

    LevelFile {
        name: "Powder Cache".into(),
        chapter: 2,
        size: [500, 250],
        seed: 606,
        terrain: Terrain::Rle(g.rle()),
        zones: vec![],
        goal: Goal::EraseAll {
            element: "Gunpowder".into(),
        },
        // No em dash / arrows: FONT8X8 has no glyph for them (the
        // font-coverage test in render.rs fails the build if one returns).
        // Paused-start honesty fix: the old sentence's "before the powder
        // slumps" clause implied a reaction race, but every campaign level
        // opens paused — the player places all five fires before the clock
        // starts and the caches chain-detonate on start (human-speed audit:
        // "no reaction race exists"), so the slumps threat it warned about
        // does not exist for the player. What the sentence says now is the
        // real puzzle: the caches sit 90 cells apart, far beyond the
        // radius-6 fuse reach, so no fire chains to the next cache — each
        // of the five needs its own fire.
        goal_sentence: Some(
            "Burn every powder cache. Each needs its own fire. One fire cannot reach the next cache."
                .into(),
        ),
        // Thirty-six fires for five line-lit caches (round-5): the five-line
        // play spends ~15 at rest, and the sweep's 1-2-cell jitter pushes some
        // line cells onto air (measured: the old full-width climb exhausted a
        // 30-fire quota in ~5 % of variations), so the unspent slack carries
        // the 3★ rule and a heavy slip still lights every cache.
        palette: vec![PaletteEntry::new("Fire", 36)],
        par_ticks: 700,
        stars: Stars {
            one: 1100,
            two: 900,
            three: 700,
        },
        survival_stars: None,
    }
}

/// L7 — Steam and Stone (transform, Lava) — round-2 clarity rework.
///
/// The transmute verb: Water + Lava -> Rock + smoke. The board is deliberately
/// rock-free (a sand floor and a dry sand-walled basin) so every rock cell in
/// the world is player-created — `Transform` counts world-wide cells, and a
/// rock bedrock would count toward the goal for free. The basin starts dry: the
/// player must bring BOTH elements (pour water, then lava, or vice versa) to
/// make rock. Teaches: lava + water -> rock, transmutation, quotas.
///
/// Rework notes (the round-2 clarity standard, shared with the L8/L9 pilots):
/// * **The board fills.** The mixing basin is widened to x 180–320 (was
///   x 220–280) and deepened to y 8–52: the level's one feature now reads at
///   board scale instead of as a small pit in a void. The rock-free rule caps
///   what scenery this board can carry — there is deliberately no rock
///   anywhere, so the basin + sand floor are the whole board by design.
/// * **No dead decoration.** The basin walls are the containment (load-
///   bearing); nothing inert was added to fill space — under the rock-free
///   rule, extra decoration could only be sand, which would read as terrain
///   without being part of the puzzle.
/// * **No id leak.** Zoneless level; the `goal_sentence` names both elements
///   and the order.
///
/// The pour band (x 222–278, rotated one cell per tick) lives with the shared
/// winning-run script (`powder::game::runs`): a single-point pour lets the
/// first rock pile up and shield the pour point from the water (measured:
/// 22/45 rock), so both pours spread across the band.
pub fn steam_and_stone() -> LevelFile {
    let mut g = Grid::new(500, 250);
    // Sand floor (NOT rock — the Transform goal counts rock cells, and a rock
    // bedrock would pre-fill the goal). Particles rest on y 0 (the world below
    // y<0 is solid), so the sand floor is for readability, not containment.
    g.fill_rect(0, 0, 500, 8, ParticalType::Sand);

    // Dry mixing basin: sand walls x 180 and x 320 (y 8–52); interior
    // x 181–319 is empty. Wide, so the poured water spreads into a thin film
    // the lava meets wherever it lands (a narrow basin lets the first rock
    // pile up and shield the pour point from the water — measured in
    // playtest). The player pours water in (it pools on the sand floor, held
    // by the walls — liquids only move into Air), then lava: each lava cell
    // touching water cools to Rock.
    for y in STEAM_BASIN_Y0..=STEAM_BASIN_Y1 {
        g.set(STEAM_BASIN_WEST_X, y, ParticalType::Sand);
        g.set(STEAM_BASIN_EAST_X, y, ParticalType::Sand);
    }

    LevelFile {
        name: "Steam and Stone".into(),
        chapter: 2,
        size: [500, 250],
        seed: 707,
        terrain: Terrain::Rle(g.rle()),
        zones: vec![],
        goal: Goal::Transform {
            target: "Rock".into(),
            need: 30,
        },
        // No em dash / arrows: FONT8X8 has no glyph for them (the
        // font-coverage test in render.rs fails the build if one returns).
        goal_sentence: Some(
            "Make rock from water and lava. Pour water into the basin, then pour the lava into it."
                .into(),
        ),
        // Water 90 (not 60): the poured water spreads into a thin film across
        // the 139-wide basin interior, and a 57-cell film leaves ~40 % of the
        // columns dry — jittered lava then lands off-film and only 24-29 of
        // the 30 rock form. A 90-cell film keeps ~65 % of the columns wet, so
        // the lava band meets water wherever it slips (measured: 18-20/20).
        // Lava stays the limiting element (60 < the 30-rock need is a 50 %
        // efficiency ask), so the puzzle — pour both, transmute — is unchanged.
        palette: vec![
            PaletteEntry::new("Lava", 60),
            PaletteEntry::new("Water", 90),
        ],
        par_ticks: 500,
        stars: Stars {
            one: 900,
            two: 700,
            three: 500,
        },
        survival_stars: None,
    }
}

/// L8 — The Oil Cache (keep_alive, Oil + Lava) — reworked pilot.
///
/// The chapter-2 finale combines the two remaining elements. A finite lava
/// pocket on the north-west plateau cascades down a rock staircase and drops
/// into the oil vault at the foot; if lava reaches the oil it ignites it
/// (25 %/tick) and the fire races through the cache — `KeepAlive` Oil fails.
/// The player blocks the cascade with a rock wall on one of the middle treads
/// before the flow reaches the vault. Teaches: lava ignites oil, protection
/// under a deadline.
///
/// Rework notes (the manager's findings, round 1 + round 2):
/// * **Nothing under the palette bar.** The oil vault sits on a rock pedestal
///   (oil at y 16–18), clear of the bottom bar band (y 0–13); the campaign
///   view also reserves the bar band, so important content can never render
///   under it.
/// * **The lava threat reads.** The pocket on the top plateau is now 6 wide ×
///   8 tall (48 cells, 4× the old trickle) — a visible stream, not a few
///   pixels. The cascade geometry (3-wide treads) is unchanged, so the proven
///   per-step timing holds; the wider berm (`powder::game::runs`, 30 tall)
///   holds the bigger pool the pocket forms behind it.
/// * **No dead decoration.** The cave pockets (square holes that never
///   interact), the rock slope and the eastern hills are gone; the play area
///   fills the board instead — plateau + staircase west, and the oil vault
///   trough (x 80–330) on a pedestal that runs to the east edge.
/// * **Meaningful stars.** Fixed-tick wins all settle at tick 700, so the
///   tick rule handed out 3 stars for any win; this level instead carries
///   `survival_stars` — rated by how much oil survived at the win tick (a
///   near-pristine berm keeps ~all 753 cells; a leaky one burns its way down
///   toward the 150 floor).
///
/// Design note (playtest-driven, `levelgen playtest --oil-cache-diag`):
/// lava *oozing* sideways creeps at ~0.2 cells/tick and random-walks, so a
/// long horizontal flow path can never reach a distant cache inside
/// `until_tick` — falling, by contrast, is fast and reliable, so the flow
/// path is a staircase of treads: each step's rock body (fill y 4..its tread)
/// sits uphill-left of every lower tread and blocks lava oozing back uphill,
/// so only the TOP step needs a left wall (or the pocket leaks off its left
/// edge onto the open bedrock and never cascades); lava oozes off the open
/// right edge and falls to the next tread. The final tread feeds a short
/// cantilevered ledge that drops the flow into the vault.
pub const OIL_CACHE_STEPS: i32 = 14;
/// 3-wide treads: the proven cascade width — narrow treads keep the per-step
/// ooze delay low (~26 ticks/step measured on the original 18-step geometry;
/// 4-wide treads measured ~45, too slow to stay losable inside `until_tick`).
pub const OIL_CACHE_STEP_W: i32 = 3;
pub const OIL_CACHE_STEP_DROP: i32 = 11;
pub const OIL_CACHE_X0: i32 = 30;
pub const OIL_CACHE_TOP0: i32 = 210;
/// The lava pocket: 6 wide × 8 tall on the top plateau (x 27–32, y 211–218,
/// 48 cells), held in by the wall at x 26 (see the builder). The pocket's
/// east edge is the tread edge (x 32) — the flow oozes off it and cascades.
pub const OIL_CACHE_LAVA_W: i32 = 6;
pub const OIL_CACHE_LAVA_H: i32 = 8;
/// The oil vault: interior x 80–330, oil at y 16–18 on the pedestal top (y
/// 15), rock walls x 79 / x 331. The wide trough fills the board east of the
/// staircase instead of leaving dead space.
pub const OIL_CACHE_VAULT_X0: i32 = 80;
pub const OIL_CACHE_VAULT_W: i32 = 251;
/// The playtest defence berm lives with the shared winning-run script
/// (`powder::game::runs`), so the playtest verdict and the progression
/// captures place it at exactly the same cells.

pub fn oil_cache() -> LevelFile {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);

    // --- the western cliff: a solid rock mass under the staircase ----------
    // Plateau mass west of the staircase (x 0–29, up to the top tread level).
    g.fill_rect(0, 4, 30, OIL_CACHE_TOP0 - 3, ParticalType::Rock);
    // Rock staircase: 14 steps of 3-cell treads dropping 11 each, left-to-right
    // (tops 210 down to 67). Each step's body fills y 4..its tread.
    for i in 0..OIL_CACHE_STEPS {
        let x0 = OIL_CACHE_X0 + i * OIL_CACHE_STEP_W;
        let top = OIL_CACHE_TOP0 - i * OIL_CACHE_STEP_DROP;
        g.fill_rect(x0, 4, OIL_CACHE_STEP_W, top - 3, ParticalType::Rock);
    }
    // Top-step left wall (x 26, holds the lava pocket on the plateau top).
    for y in OIL_CACHE_TOP0 + 1..OIL_CACHE_TOP0 + 12 {
        g.set(OIL_CACHE_X0 - 4, y, ParticalType::Rock);
    }
    // Footing lip for the defence berm on the step-9 tread (x 57-59, y 112-113):
    // the player's berm is a rock wall the hand can slip 1-2 cells — a raised
    // or shifted berm leaves a gap beneath it (or a leak column beside it) and
    // the pool drains down the staircase toward the vault. The lip is a
    // position-independent footing: any berm slipped up to two cells still
    // stands on it, so the wall holds the pool whatever the placement.
    let step9_x = OIL_CACHE_X0 + 9 * OIL_CACHE_STEP_W;
    let step9_top = OIL_CACHE_TOP0 - 9 * OIL_CACHE_STEP_DROP;
    g.fill_rect(step9_x, step9_top + 1, OIL_CACHE_STEP_W, 2, ParticalType::Rock);
    // Cantilevered ledge off the last tread (x 69–71, tread y 67): the flow
    // oozes off the tread, lands on the ledge, and drops off its right edge
    // (x 80) into the vault below.
    g.fill_rect(72, 64, 8, 3, ParticalType::Rock);

    // --- the oil vault on its pedestal (clear of the palette-bar band) ----
    // Pedestal: rock mesa x 60–499, top y 15 — the vault trough sits on it so
    // the oil (y 16–18) is well above the bar band (y 0–13), and the ground
    // runs to the east edge instead of leaving dead space.
    g.fill_rect(60, 4, 440, 12, ParticalType::Rock);
    // Vault trough: rock walls x 79 / x 331 (y 16–32); oil pooled x 80–330,
    // y 16–18 (753 cells) on the pedestal top, headroom above for the lava.
    for y in 16..=32 {
        g.set(79, y, ParticalType::Rock);
        g.set(331, y, ParticalType::Rock);
    }
    g.fill_rect(
        OIL_CACHE_VAULT_X0,
        16,
        OIL_CACHE_VAULT_W,
        3,
        ParticalType::Oil,
    );

    // --- the lava flow: a wide pocket on the top plateau ------------------
    // 6 wide × 8 tall (48 cells): the threat reads on the board, and the
    // bigger pool behind the berm is what the 30-tall defence wall holds.
    // The pocket's east edge is the tread edge — the flow oozes off it and
    // cascades; the oil fire (25 %/tick spread) does the burning.
    g.fill_rect(
        OIL_CACHE_X0 - 3,
        OIL_CACHE_TOP0 + 1,
        OIL_CACHE_LAVA_W,
        OIL_CACHE_LAVA_H,
        ParticalType::Lava,
    );

    LevelFile {
        name: "The Oil Cache".into(),
        chapter: 2,
        size: [500, 250],
        seed: 808,
        terrain: Terrain::Rle(g.rle()),
        zones: vec![],
        // The wide trough holds 753 oil cells, so the protection floor moves
        // up with it: a no-action run burns past 450 before tick 700 (measured:
        // ~463 at t650, ~376 at t700 — losable with margin), a held berm keeps
        // the cache pristine. The old 150 floor was tuned for the 303-cell
        // trough.
        goal: Goal::KeepAlive {
            protect: "Oil".into(),
            min_count: 450,
            until_tick: 700,
        },
        // No em dash: FONT8X8 has no glyph for it (it rendered as a gap);
        // the font-coverage test in render.rs fails the build if one returns.
        goal_sentence: Some(
            "Keep the oil cache safe. Block the lava cascade with rock walls before it reaches the oil."
                .into(),
        ),
        palette: vec![
            PaletteEntry::new("Rock", 60),
            PaletteEntry::new("Sand", 20),
        ],
        par_ticks: 700,
        stars: Stars {
            one: 1000,
            two: 850,
            three: 700,
        },
        // Fixed-tick win: rate the defence by surviving oil, not ticks.
        // A pristine berm keeps all 753 cells; a leaky one burns toward the
        // 450-cell protection floor.
        survival_stars: Some(SurvivalStars {
            one: 450,
            two: 600,
            three: 730,
        }),
    }
}
// ---------------------------------------------------------------------------
// Chapter 3 — Corrosion & life: Acid, Plant (game-plan §5/§6).
// ---------------------------------------------------------------------------

/// L9 — Acid Bath (zone_fill, Acid — the dissolve verb) — reworked pilot.
///
/// The manager's third finding: Acid Bath / The Green Clog / Blast the Ridge
/// were all "water left, wall in the middle, zone right" — one puzzle three
/// times. This rework gives Acid Bath its own shape and solution path: a
/// **vertical two-gate cascade**. A deep reservoir rests high on the north-west
/// mesa, dammed by TWO wood gates in series (gate A, then a 3-cell gap, then
/// gate B). Dissolve gate A and the reservoir spills into the gap, where gate B
/// holds it; dissolve gate B and the whole reservoir — plus the gap's stock —
/// lets go as ONE dense torrent and drops ~154 cells straight down a vertical
/// waterfall into the cistern. ZoneFill Water wins once 45 cells have arrived.
/// The shape is a descent (high west to low east, a tall waterfall, two staged
/// gates), not the flat left-to-right drain of the other chapter-3 levels.
///
/// The goal stays a fill threshold, not `EraseAll`: playtesting showed acid
/// oozes (~50 %/tick) far more readily than it dissolves (10 %/tick), so an
/// erase-everything goal always strands a cell or two. Teaches: acid dissolves
/// wood, staged flow, quotas.
///
/// Rework notes (the manager's findings, round 1 + round 2):
/// * **Nothing under the palette bar.** The cistern zone sits at y 16–33 on its
///   own pedestal; every water body (reservoir, gap stock, waterfall, cistern)
///   is at y ≥ 16, clear of the bar band (y 0–13).
/// * **The board fills.** Round 1 left the whole right half empty (the puzzle
///   ended at x 241 of 500). Round 2 moves the play area east and widens it:
///   the mesa now spans x 4–341 with the deep reservoir on top, the two gates
///   sit at its east edge (x 331–341), and the cistern pedestal runs x 342–499
///   to the board's edge — the puzzle itself fills the board.
/// * **No dead decoration.** The mesa caves (square holes that never interact)
///   are gone; nothing looks like part of the puzzle without being part of it.
/// * **No id leak.** The zone carries the display label "Cistern" (drawn on the
///   board) and the level carries a plain `goal_sentence`; the progress line
///   reads "n/45 Water in Cistern".
///
/// Design note (playtest-driven, the hard-won part): water only SPREADS when it
/// is crowded — isolated cells freeze on flat ground (the L2 liquid quirk). An
/// earlier geometry metered the flow to a thin trickle over flat shelves, and the
/// trickle froze before reaching the cistern. Two decisions fix that for good:
/// (1) the reservoir is DEEP (2358 cells), so when a gate breaches it drains as
/// one dense torrent that flows instead of freezing; and (2) the last leg is a
/// free vertical FALL, which a fall never stalls on — so even a thin breach
/// reliably reaches the cistern. Both gates are poured from their tops: acid
/// eaten from the side would drill the rock under the pour point (the dissolve
/// order checks the cell below first), but poured on top every dissolve target
/// is wood.
/// The gate/cistern/reservoir geometry lives with the shared winning-run
/// script (`powder::game::runs`), so the terrain, the playtest script and the
/// progression captures agree on where the puzzle's moving parts are:
/// gate A x 331–334, gap x 335–337, gate B x 338–341 (all y 171–190),
/// reservoir x 5–330 y 171–188, cistern x 342–499.
pub use powder::game::runs::{
    ACID_CISTERN_W, ACID_CISTERN_X, ACID_GATE_A_W, ACID_GATE_A_X, ACID_GATE_B_W, ACID_GATE_B_X,
    ACID_RESERVOIR_H, ACID_RESERVOIR_W, ACID_RESERVOIR_X, ACID_RESERVOIR_Y,
};

pub fn acid_bath() -> LevelFile {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);

    // --- stage 1: the high mesa and its deep reservoir -------------------
    // Mesa: rock x 4–341, y 4–170 (top y 170) — solid ground filling the west
    // two-thirds of the board (no cave pockets: square holes that never
    // interact read as puzzle decoration and are left out).
    g.fill_rect(4, 4, 338, 167, ParticalType::Rock);
    // Reservoir trough on the mesa top: west wall x 4 (y 171–196); water
    // pooled x 5–330, y 171–188 (surface y 188, 5868 cells). The reservoir is
    // deliberately DEEP and wide: when a gate breaches it drains as one dense
    // torrent, and dense water flows instead of freezing on the flat (L2
    // quirk).
    for y in 171..=196 {
        g.set(ACID_RESERVOIR_X - 1, y, ParticalType::Rock);
    }
    g.fill_rect(
        ACID_RESERVOIR_X,
        ACID_RESERVOIR_Y,
        ACID_RESERVOIR_W,
        ACID_RESERVOIR_H,
        ParticalType::Water,
    );
    // Gate A: the 4-wide wood wall damming the reservoir's east edge (x
    // 331–334, y 171–190, taller than the water surface y 188). Acid poured
    // above it dissolves it down to the waterline and the reservoir spills
    // east into the gap.
    g.fill_rect(ACID_GATE_A_X, 171, ACID_GATE_A_W, 20, ParticalType::Wood);
    // Gate B: a second wood wall 3 cells east (x 338–341, y 171–190), leaving
    // a x 335–337 gap between the gates. Dissolving gate A lets the reservoir
    // into the gap, where gate B holds it; dissolving gate B releases the
    // stored water — and the reservoir behind it — as one torrent. Two gates,
    // two bites: the level's puzzle (praised in review — kept).
    g.fill_rect(ACID_GATE_B_X, 171, ACID_GATE_B_W, 20, ParticalType::Wood);

    // --- stage 2: the waterfall and the cistern --------------------------
    // East of gate B the mesa ends (x 341) and a vertical waterfall chasm
    // (x 342–499, y 16–170) drops ~155 cells straight down to the cistern. A
    // free fall never stalls (the L2 quirk only freezes water trying to spread
    // across flat ground), so even a thin breach reliably reaches the cistern.
    // The chasm is bounded west by the mesa face (x 341); east the cistern
    // pedestal runs to the board's edge (x 499), so the play area fills the
    // board instead of leaving the right half empty.
    // Cistern: pedestal x 342–499 (top y 15) at the foot of the waterfall, so
    // the water (y 16+) is clear of the palette-bar band. The zone is the
    // cistern itself; its label is drawn on the board.
    g.fill_rect(ACID_CISTERN_X, 4, ACID_CISTERN_W, 12, ParticalType::Rock);

    LevelFile {
        name: "Acid Bath".into(),
        chapter: 3,
        size: [500, 250],
        seed: 909,
        terrain: Terrain::Rle(g.rle()),
        zones: vec![Zone {
            id: "cistern".into(),
            x: ACID_CISTERN_X,
            y: 16,
            w: ACID_CISTERN_W,
            h: 18,
            label: Some("Cistern".into()),
        }],
        goal: Goal::ZoneFill {
            zone: "cistern".into(),
            element: "Water".into(),
            need: 45,
        },
        // No em dash: FONT8X8 has no glyph for it (it rendered as a gap);
        // the font-coverage test in render.rs fails the build if one returns.
        goal_sentence: Some(
            "Acid eats wood. Dissolve both wooden gates and let the reservoir wash down into the cistern."
                .into(),
        ),
        // Acid is consumed as it feeds (25 %/bite) and oozes off the gates'
        // edges; two 20-row gates plus waste need a generous quota.
        palette: vec![PaletteEntry::new("Acid", 450)],
        par_ticks: 800,
        stars: Stars {
            one: 1200,
            two: 1000,
            three: 800,
        },
        survival_stars: None,
    }
}
/// L10 — The Drip Garden (keep_alive, Plant — cultivate under a threat) —
/// round-3 visibility rework: terraced beds.
///
/// The core idea and verb are PLANTS: acid wells up among a plant garden and
/// dissolves the plants it touches, and the player's only element is Water —
/// watered plants touch Water+Sand and grow UP into the air above their bed
/// (§5 growth rule), refilling the gaps the acid opens. Keep the garden at or
/// above `min_count` plants until `until_tick`. Teaches: plant growth as
/// regeneration, acid dissolves plant, sustained quotas.
///
/// The round-3 fix (the manager's finding) is about what the WIN PICTURE reads
/// as. §5 growth is interface-local — a plant cell only grows while IT touches
/// Water+Sand — so on the old single flat bed the whole garden was a 1–2-cell
/// band under a layer of poured water: at the win tick the plants were green
/// dots under blue, not a garden. The beds are now TERRACES (as in Sprouts):
/// `DRIP_GARDEN_TERRACE_STEPS` sand steps rise east, each carrying a dry
/// sowing. Every wetted seed sprouts UP into the air above its terrace, so at
/// the win tick the garden is a stack of green bands climbing the terraces —
/// clearly visible above the water line and clearly more numerous than the dry
/// sowing at t0, even after the acid seep has eaten its share.
///
/// Why this is not the Acid Bath / old-Clog puzzle: no gate, no plug to
/// dissolve, no reservoir, no cistern, and the player never pours acid. The
/// acid is an environmental seep (terrain, not palette); the player's verb is
/// cultivate — water the beds so the garden outgrows the acid. L9 shows acid
/// as a precision tool on wood; this shows plants living (and being eaten).
///
/// Clarity standard (shared with the round-2 rework):
/// * **Nothing under the palette bar.** The terraces rise from the bedrock
///   (y 4); the lowest seed row (y 27) and the whole garden sit clear of the
///   bottom bar band (y 0–13). The containing walls keep every drop of water
///   on the terraces.
/// * **The board fills.** The terraces span x 40–489 and the acid seep wells
///   up among the seeds across them: the threat (seep), the target (garden)
///   and the tool (water pour) all read at board scale.
/// * **No dead decoration.** Every terrace, wall, seed and acid well is
///   load-bearing. No Plant in the palette: KeepAlive counts world-wide Plant
///   cells, so a Plant chip would let the player paint the goal instead of
///   cultivating it.
/// * **No id leak.** Zoneless level; the goal sentence names the threat and
///   the verb.
///
/// The terrace/seep geometry lives with the shared winning-run script
/// (`powder::game::runs`), so terrain and solution agree on where the
/// puzzle's moving parts are.
pub fn drip_garden() -> LevelFile {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);

    // Terraced garden beds: DRIP_GARDEN_TERRACE_STEPS sand steps, each 30 wide,
    // rising east by DRIP_GARDEN_TERRACE_RISE. Step i is solid sand from the
    // bedrock (y 4) up to its top (DRIP_GARDEN_TERRACE_BASE_Y + i*RISE); a dry
    // sowing of seeds rests on each surface, one cell above the top. The sand
    // is deep enough that an acid well cannot eat down through a terrace and
    // consume itself.
    for i in 0..DRIP_GARDEN_TERRACE_STEPS {
        let x0 = DRIP_GARDEN_TERRACE_X0 + i * DRIP_GARDEN_TERRACE_W;
        let top = DRIP_GARDEN_TERRACE_BASE_Y + i * DRIP_GARDEN_TERRACE_RISE;
        g.fill_rect(x0, 4, DRIP_GARDEN_TERRACE_W, top - 3, ParticalType::Sand);
        let surf = top + 1;
        let mut sx = x0 + 1;
        let mut j = 0;
        while sx < x0 + DRIP_GARDEN_TERRACE_W {
            g.set(sx, surf, ParticalType::Plant);
            // The acid seep: a single well directly over every N-th seed. The
            // acid's down-neighbour scan hits the seed first, so its bites land
            // on the garden instead of the bed; it is consumed as it feeds
            // (25 %/bite), so the seep is a finite burst the watered growth
            // outgrows.
            if j % DRIP_GARDEN_ACID_EVERY == 0 {
                g.set(sx, surf + 1, ParticalType::Acid);
            }
            j += 1;
            sx += DRIP_GARDEN_SEED_STEP;
        }
    }
    // Containing walls: west holds the lowest terrace's water, east the top
    // terraces'. Both run from the bedrock past the highest water line so no
    // drop reaches the palette-bar band.
    let west_top = DRIP_GARDEN_TERRACE_BASE_Y + 10;
    let east_top =
        DRIP_GARDEN_TERRACE_BASE_Y + DRIP_GARDEN_TERRACE_STEPS * DRIP_GARDEN_TERRACE_RISE + 8;
    for y in 4..=west_top {
        g.set(DRIP_GARDEN_WALL_WEST_X, y, ParticalType::Rock);
    }
    for y in 4..=east_top {
        g.set(DRIP_GARDEN_WALL_EAST_X, y, ParticalType::Rock);
    }

    LevelFile {
        name: "The Drip Garden".into(),
        chapter: 3,
        size: [500, 250],
        seed: 1010,
        terrain: Terrain::Rle(g.rle()),
        zones: vec![],
        goal: Goal::KeepAlive {
            protect: "Plant".into(),
            min_count: 122,
            until_tick: 600,
        },
        // No em dash / arrows: FONT8X8 has no glyph for them (the
        // font-coverage test in render.rs fails the build if one returns).
        goal_sentence: Some(
            "Acid seeps up through the terraced garden. Water it and let the plants outgrow the acid."
                .into(),
        ),
        // No Plant in the palette: KeepAlive counts world-wide Plant cells,
        // so a Plant chip would let the player paint the goal instead of
        // growing it. Water quota trimmed 800 -> 300: on terraces the water
        // lands as droplets on each bed, so a third of the old dump wets every
        // terrace and the win picture reads green, not blue.
        palette: vec![PaletteEntry::new("Water", 300)],
        par_ticks: 600,
        stars: Stars {
            one: 900,
            two: 700,
            three: 600,
        },
        // Fixed-tick win: rate the defence by the garden still standing at
        // the win tick (the script's notes carry the measured curve). A well
        // watered garden reaches ~208 plants across the terraces by t600; a
        // no-action run settles at ~120, below min_count (the level is losable
        // by doing nothing).
        survival_stars: Some(SurvivalStars {
            one: 122,
            two: 160,
            three: 195,
        }),
    }
}

/// L11 — Sprouts (grow_to, Plant) — round-3 visibility rework: terraced beds.
///
/// The cultivate verb. Plant growth is interface-local (§5): a seed only
/// grows into an adjacent Air cell while IT touches BOTH Water and Sand, and
/// a grown cell does not inherit the trigger — so on a single flat bed the
/// whole garden is a 1–2-cell-tall band mixed in with the poured water. The
/// manager's finding on that board: at the win tick the plants read as green
/// dots under a layer of water — blue, not a garden.
///
/// The round-3 fix stays inside the §5 rules and gives the garden HEIGHT by
/// giving the sand height: the beds are TERRACES. `SPROUT_TERRACE_STEPS`
/// sand steps rise east by `SPROUT_TERRACE_RISE`; each carries a dry sowing
/// of seeds on its surface. Water poured over the terraces lands as droplets
/// on each bed (water freezes on the flats instead of running off), and every
/// wetted seed sprouts UP into the air above its terrace. At the win tick the
/// garden is a stack of green bands climbing the terraces — clearly more
/// numerous and clearly visible (above the water line, not submerged) than
/// the dry sowing at t0.
///
/// The goal element is deliberately NOT in the palette (painting Plant would
/// satisfy `GrowTo` without cultivating). Teaches: the water+sand growth
/// interface, quotas, visible cultivation.
///
/// Clarity standard (shared with the round-2 rework):
/// * **Nothing under the palette bar.** The terraces rise from the bedrock
///   (y 4); the lowest seed row (y 27) and the whole garden sit clear of the
///   bottom bar band (y 0–13). The containing walls keep every drop of water
///   on the terraces, out of the bar band.
/// * **The board fills.** The terraces span x 40–489 (15 steps × 30) — the
///   cultivation reads across the whole board.
/// * **No dead decoration.** Every terrace, wall and seed is load-bearing.
/// * **Distinct from the dissolve/blast levels.** This is the only level
///   where the player's element GROWS the goal: no reservoir, no wall to
///   break — a dry sowing on terraces and the water.
///
/// The terrace geometry lives with the shared winning-run script
/// (`powder::game::runs`), so terrain and solution agree on where the beds
/// and the pour are.
pub fn sprouts() -> LevelFile {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);

    // Terraced seed beds: SPROUT_TERRACE_STEPS sand steps, each 30 wide,
    // rising east by SPROUT_TERRACE_RISE. Step i is solid sand from the
    // bedrock (y 4) up to its top (SPROUT_TERRACE_BASE_Y + i*RISE); a dry
    // sowing of seeds rests on each surface, one cell above the top.
    for i in 0..SPROUT_TERRACE_STEPS {
        let x0 = SPROUT_TERRACE_X0 + i * SPROUT_TERRACE_W;
        let top = SPROUT_TERRACE_BASE_Y + i * SPROUT_TERRACE_RISE;
        g.fill_rect(x0, 4, SPROUT_TERRACE_W, top - 3, ParticalType::Sand);
        let surf = top + 1;
        let mut sx = x0 + 1;
        while sx < x0 + SPROUT_TERRACE_W {
            g.set(sx, surf, ParticalType::Plant);
            sx += SPROUT_SEED_STEP;
        }
    }
    // Containing walls: west holds the lowest terrace's water, east the top
    // terraces'. Both run from the bedrock past the highest water line so no
    // drop reaches the palette-bar band.
    let west_top = SPROUT_TERRACE_BASE_Y + 10;
    let east_top = SPROUT_TERRACE_BASE_Y + SPROUT_TERRACE_STEPS * SPROUT_TERRACE_RISE + 8;
    for y in 4..=west_top {
        g.set(SPROUT_WALL_WEST_X, y, ParticalType::Rock);
    }
    for y in 4..=east_top {
        g.set(SPROUT_WALL_EAST_X, y, ParticalType::Rock);
    }

    LevelFile {
        name: "Sprouts".into(),
        chapter: 3,
        size: [500, 250],
        seed: 1111,
        terrain: Terrain::Rle(g.rle()),
        zones: vec![],
        goal: Goal::GrowTo {
            element: "Plant".into(),
            need: 240,
        },
        // No Plant in the palette: GrowTo counts world-wide Plant cells, so a
        // Plant chip would let the player paint the goal instead of growing it.
        // No em dash / arrows: FONT8X8 has no glyph for them (the
        // font-coverage test in render.rs fails the build if one returns).
        goal_sentence: Some(
            "Water the terraced seed beds. Every watered seed sprouts up into the air.".into(),
        ),
        palette: vec![PaletteEntry::new("Water", 300)],
        par_ticks: 500,
        stars: Stars {
            one: 900,
            two: 700,
            three: 500,
        },
        survival_stars: None,
    }
}

/// L12 — Blast the Ridge (zone_fill, Gunpowder — mixed verb) — round-2
/// clarity rework.
///
/// The demolish verb mixed with flow. A rock ridge holds back a reservoir; the
/// cistern downstream is dry. Gunpowder is inert until fire touches it — the
/// player packs a charge against the ridge's DRY base and fires it: the blast
/// cavity (radius 4) blows through the four-cell ridge, and the reservoir
/// drains through the low gap into the cistern. The charge goes on the dry
/// side because painting only fills Air cells (the wet face is underwater).
/// Teaches: gunpowder demolition, blasting a way through, quotas.
///
/// Rework notes (the round-2 clarity standard, shared with the L8/L9 pilots):
/// * **Nothing under the palette bar.** Reservoir, ridge and cistern all sit
///   on a full-width rock pedestal (top y 15): the water pools at y 16–28 and
///   the cistern zone (y 16–31) is clear of the bottom bar band (y 0–13).
/// * **The board fills.** The pedestal band (y 4–15) runs to both edges and
///   the ridge rises to y 42: a tall thin spire against the deep reservoir —
///   the demolition target reads at board scale.
/// * **Distinct from The Drip Garden.** The verb is a PACKED charge fired at
///   a ROCK ridge base (instant breach, low gap); the drip garden's verb is
///   cultivating plants against an acid drip (no breach at all). Different
///   element, different placement, different threat.
/// * **No id leak.** The zone carries the display label "Cistern".
///
/// The ridge/charge/cistern geometry lives with the shared winning-run script
/// (`powder::game::runs`), so terrain and solution agree on where the puzzle's
/// moving parts are.
pub fn blast_the_ridge() -> LevelFile {
    let mut g = Grid::new(500, 250);
    bedrock(&mut g);

    // Pedestal: full-width rock band x 0–499, y 4–15 (top y 15) — reservoir,
    // ridge and cistern all sit above the palette-bar band.
    g.fill_rect(0, 4, 500, 12, ParticalType::Rock);
    // Reservoir: rock west wall x 60 (y 16–42); water pooled x 61–244,
    // y 16–28 (the ridge top y 42 stands well above the water surface, so the
    // ridge holds the water back).
    for y in 16..=42 {
        g.set(60, y, ParticalType::Rock);
    }
    g.fill_rect(
        BLAST_RESERVOIR_X,
        BLAST_RESERVOIR_Y,
        BLAST_RESERVOIR_W,
        BLAST_RESERVOIR_H,
        ParticalType::Water,
    );

    // The ridge: four cells of rock (x 247–250, y 16–42) holding the water
    // back. Thin enough that one well-placed charge's radius-4 cavity blows
    // through at its base. The ridge sits two cells east of BLAST_RIDGE_X so
    // the player's charge (rows packed at x 249–253) always loses its first
    // cells to the ridge face under 1–2 cell placement jitter: the charge's
    // effective west edge lands on x 251 whatever the slip, and a radius-4
    // cavity from x 251 always clears the ridge's west face at x 247 — the
    // breach opens for every jittered placement, never just the exact one.
    for y in BLAST_RIDGE_Y0..=BLAST_RIDGE_Y1 {
        for dx in 0..BLAST_RIDGE_W {
            g.set(BLAST_RIDGE_X + 2 + dx, y, ParticalType::Rock);
        }
    }
    // Cistern basin containment: a rock east wall (x 420–421) so the drained
    // water pools in the cistern instead of spreading out of the zone.
    for y in BLAST_BASIN_WALL_Y0..=BLAST_BASIN_WALL_Y1 {
        g.set(BLAST_BASIN_WALL_X, y, ParticalType::Rock);
        g.set(BLAST_BASIN_WALL_X + 1, y, ParticalType::Rock);
    }

    LevelFile {
        name: "Blast the Ridge".into(),
        chapter: 3,
        size: [500, 250],
        seed: 1212,
        terrain: Terrain::Rle(g.rle()),
        zones: vec![Zone {
            id: "cistern".into(),
            x: BLAST_CISTERN_X,
            y: BLAST_CISTERN_Y,
            w: BLAST_CISTERN_W,
            h: BLAST_CISTERN_H,
            label: Some("Cistern".into()),
        }],
        goal: Goal::ZoneFill {
            zone: "cistern".into(),
            element: "Water".into(),
            need: 50,
        },
        // No em dash / arrows: FONT8X8 has no glyph for them (the
        // font-coverage test in render.rs fails the build if one returns).
        goal_sentence: Some(
            "Gunpowder breaks rock. Pack a charge on the dry base, fire it, and drain the reservoir."
                .into(),
        ),
        palette: vec![
            PaletteEntry::new("Gunpowder", 30),
            PaletteEntry::new("Fire", 4),
        ],
        par_ticks: 700,
        stars: Stars {
            one: 1100,
            two: 900,
            three: 700,
        },
        survival_stars: None,
    }
}

/// All twelve campaign levels, in play order (chapter 1, then 2, then 3).
pub fn build_all() -> Vec<LevelFile> {
    vec![
        first_rain(),
        the_grove(),
        pyre(),
        the_dam(),
        oil_run(),
        powder_cache(),
        steam_and_stone(),
        oil_cache(),
        acid_bath(),
        drip_garden(),
        sprouts(),
        blast_the_ridge(),
    ]
}

/// Quick per-level content summary for the generator's report.
pub fn summarize(level: &LevelFile) -> String {
    let cells = crate::level::decode_rle(level).expect("generated level decodes");
    let mut counts: Vec<String> = Vec::new();
    for name in crate::level::LEVEL_ELEMENTS {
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
        cells.iter().filter(|c| **c == ParticalType::Wood).count()
    )
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lcg_is_deterministic_and_in_range() {
        let mut a = Lcg::new(42);
        let mut b = Lcg::new(42);
        for _ in 0..100 {
            assert_eq!(a.next(), b.next());
        }
        // range() stays in bounds and is driven by the same stream.
        let mut r = Lcg::new(7);
        for _ in 0..100 {
            let v = r.range(-2, 2);
            assert!((-2..=2).contains(&v), "range leak: {}", v);
        }
        // A different seed diverges.
        assert_ne!(Lcg::new(42).next(), Lcg::new(43).next());
    }

    #[test]
    fn grid_set_and_fill_rect_respect_bounds() {
        let mut g = Grid::new(4, 3);
        g.set(-1, 0, ParticalType::Rock); // out of bounds — ignored
        g.set(4, 0, ParticalType::Rock); // out of bounds — ignored
        g.fill_rect(2, 1, 5, 5, ParticalType::Sand); // clipped to the grid
        assert_eq!(g.count(&ParticalType::Rock), 0);
        // Columns x 2-3, rows y 1-2 (y up): 2 * 2 = 4 cells.
        assert_eq!(g.count(&ParticalType::Sand), 4);
        assert_eq!(g.count(&ParticalType::Air), 8);
    }

    #[test]
    fn build_all_produces_the_twelve_shipped_levels() {
        let built = build_all();
        assert_eq!(built.len(), 12);
        let names: Vec<&str> = built.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "First Rain",
                "The Grove",
                "Pyre",
                "The Dam",
                "Oil Run",
                "Powder Cache",
                "Steam and Stone",
                "The Oil Cache",
                "Acid Bath",
                "The Drip Garden",
                "Sprouts",
                "Blast the Ridge",
            ]
        );
        for level in &built {
            // Every generated level must decode (coverage + element names).
            crate::level::decode_rle(level)
                .unwrap_or_else(|e| panic!("{} does not decode: {}", level.name, e));
            // …and pass the authoring-side schema with no errors.
            let r = crate::level::validate(level, &level.name);
            assert!(r.errors.is_empty(), "{}: {:?}", level.name, r.errors);
        }
        // Seeds are fixed per level (determinism contract): chapter 1 keeps
        // 101/202/303/404; chapters 2–3 follow the level number (505…1212).
        let seeds: Vec<u64> = built.iter().map(|l| l.seed).collect();
        assert_eq!(
            seeds,
            vec![101, 202, 303, 404, 505, 606, 707, 808, 909, 1010, 1111, 1212]
        );
        // Chapters are contiguous and ordered: 1×4, then 2×4, then 3×4.
        let chapters: Vec<u32> = built.iter().map(|l| l.chapter).collect();
        assert_eq!(chapters, vec![1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3]);
    }

    #[test]
    fn every_new_element_appears_in_at_least_two_levels() {
        // Game-plan §6 acceptance: each Phase 2 element appears in ≥ 2 levels.
        let built = build_all();
        for element in ["Oil", "Gunpowder", "Lava", "Acid", "Plant"] {
            let t = crate::level::element_from_name(element).unwrap();
            let levels_with = built
                .iter()
                .filter(|l| {
                    let cells = crate::level::decode_rle(l).unwrap();
                    cells.iter().any(|c| *c == t) || l.palette.iter().any(|p| p.element == element)
                })
                .count();
            assert!(
                levels_with >= 2,
                "element '{}' appears in only {} levels",
                element,
                levels_with
            );
        }
    }

    #[test]
    fn summarize_reports_terrain_composition() {
        let level = first_rain();
        let s = summarize(&level);
        assert!(s.contains("First Rain"), "{}", s);
        assert!(s.contains("Sand="), "{}", s);
        assert!(s.contains("Rock="), "{}", s);
    }
}
