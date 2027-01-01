//! Scripted winning runs for campaign levels — the shared source of truth
//! behind both "is this level winnable?" and its progression captures.
//!
//! Every shipped level's *intended solution* is encoded here as a deterministic
//! paint script: the same [`crate::sim::update`] / [`World::spawn_at`] /
//! [`GoalEvaluator`] pipeline `levelgen playtest` drives. Two consumers share
//! it, so the playtest verdict and the start/mid/end pictures can never drift
//! apart:
//!
//! * `levelgen playtest` runs the script and judges the engine's own goal
//!   evaluator (winnable / losable verification);
//! * the winning-run capture path (`powder-capture --win-run`) runs the same
//!   script, captures the start (tick 0), a middle moment with the player's
//!   material on the board, and the winning tick — and refuses to write
//!   anything unless the run ends on [`GoalOutcome::Won`]. A progression shot
//!   that does not end on a win is a bug, not a deliverable.
//!
//! The geometry constants the scripts and the level builders share (the Oil
//! Cache defence berm, the Acid Bath gate/cistern layout, and the round-2
//! clarity rework's play-area constants for L5-L7 and L10-L12) live here too:
//! the levelgen builders import them, so terrain and solution can never
//! disagree about where the puzzle's moving parts are.
//!
//! Determinism: scripts paint through the world-level spawn stream and only
//! the seeded sim advances the world — same level + same script ⇒ same result.

use crate::game::goals::{GoalEvaluator, GoalOutcome, GoalSpec};
use crate::game::levels::Level;
use crate::map::ParticalType;
use crate::sim::update;
use crate::world::World;

// ---------------------------------------------------------------------------
// L8 — The Oil Cache: the defence berm (shared with the level builder's
// design notes and the playtest diagnostics).
// ---------------------------------------------------------------------------

/// The playtest defence: a rock wall on the step-9 tread (tread y 111,
/// x 57–59), catching the cascade that falls off step 8. The lava pools on
/// the step-8 tread behind it (bounded west by step 7's taller body); the
/// wall must stand above the pool the (reworked, wider) lava pocket forms —
/// a 12-tall berm overtopped, a 19-tall one held the old 12-cell pocket, and
/// the 48-cell pocket needs the 30-tall wall (y 112–141).
pub const OIL_CACHE_BERM_X: i32 = 57;
pub const OIL_CACHE_BERM_Y0: i32 = 112;
pub const OIL_CACHE_BERM_Y1: i32 = 141;
/// Tick the scripted defence places the berm (the player builds it while the
/// cascade is still on the upper treads).
pub const OIL_CACHE_BERM_TICK: u32 = 20;
/// The middle capture moment: the berm is on the board and the lava is
/// mid-staircase (material placed, threat in motion).
pub const OIL_CACHE_MID_TICK: u32 = 120;

// ---------------------------------------------------------------------------
// L9 — Acid Bath: the two-gate cascade (shared with the level builder and
// the playtest script). The reservoir is high on the west mesa; gate A dams
// its east edge, a 3-cell gap follows, then gate B; dissolving both releases
// the stored body as one torrent down the vertical fall into the cistern.
// ---------------------------------------------------------------------------

/// Wood gate A: x 331–334, y 171–190 (top 190), at the mesa's east edge.
pub const ACID_GATE_A_X: i32 = 331;
pub const ACID_GATE_A_W: i32 = 4;
/// Acid pour point for gate A: above the gate top (y 190), rotated across
/// its width — poured on top every dissolve target is wood.
pub const ACID_GATE_A_POUR_Y: i32 = 192;
/// Wood gate B: x 338–341, y 171–190, 3 cells east of gate A (the x 335–337
/// gap between them makes the two bites distinct).
pub const ACID_GATE_B_X: i32 = 338;
pub const ACID_GATE_B_W: i32 = 4;
/// Acid pour point for gate B: above its top, rotated across its width.
pub const ACID_GATE_B_POUR_X: i32 = 338;
pub const ACID_GATE_B_POUR_Y: i32 = 192;
/// The gap between the gates (where the reservoir stocks up behind gate B).
pub const ACID_GAP_X: i32 = 335;
pub const ACID_GAP_W: i32 = 3;

// ---------------------------------------------------------------------------
// L5 — Oil Run: the snuffed-shaft oil run (shared with the level builder).
//
// The pour shaft drops ~185 cells from the top of the board to the brazier
// basin on its pedestal; a terrain fire burns in the shaft mid-fall. Oil
// poured past a burning fire ignites (25 %/tick), so the run is: snuff the
// fire with water beside it (tick 0), then pour the oil quota down the shaft
// mouth. The brazier zone sits on the pedestal top (y 16+), clear of the
// palette-bar band.
// ---------------------------------------------------------------------------

/// Pour shaft: rock walls x 100 / x 112 (y 21-200); interior x 101-111 is
/// the falling column. The shaft mouth opens into the brazier basin below.
pub const OIL_RUN_SHAFT_WEST_X: i32 = 100;
pub const OIL_RUN_SHAFT_EAST_X: i32 = 112;
pub const OIL_RUN_SHAFT_Y0: i32 = 21;
pub const OIL_RUN_SHAFT_Y1: i32 = 200;
/// The hazard: a fire burning in the shaft at (106, 100), mid-fall.
pub const OIL_RUN_FIRE_X: i32 = 106;
pub const OIL_RUN_FIRE_Y: i32 = 100;
/// Snuff points: one cell either side of the fire — water painted here is a
/// cardinal neighbour on the fire's own tick (the extinguish rule).
pub const OIL_RUN_SNUFF_WEST: (i32, i32) = (105, 100);
pub const OIL_RUN_SNUFF_EAST: (i32, i32) = (107, 100);
/// Oil pour point: above the shaft top (y 200), the falling column enters the
/// shaft here and runs ~185 cells down to the basin.
pub const OIL_RUN_POUR_X: i32 = 106;
pub const OIL_RUN_POUR_Y: i32 = 205;
/// First oil pour tick (the fire is snuffed at tick 0; the pour waits a beat
/// so the snuff settles).
pub const OIL_RUN_POUR_START: u32 = 5;
/// The brazier basin: rock walls x 80 / x 230 on the pedestal (top y 15);
/// the zone is the basin interior above the pedestal top (y 16-29).
pub const OIL_RUN_BRAZIER_X: i32 = 90;
pub const OIL_RUN_BRAZIER_Y: i32 = 16;
pub const OIL_RUN_BRAZIER_W: i32 = 130;
pub const OIL_RUN_BRAZIER_H: i32 = 14;
/// Tick budget for the oil-run script (the scenario's proven horizon).
pub const OIL_RUN_MAX_TICKS: u32 = 700;

// ---------------------------------------------------------------------------
// L6 — Powder Cache: the five-fuse coverage puzzle (shared with the level
// builder). Five gunpowder caches 90 cells apart on a rock shelf; the fuse
// radius is 6, so no cache can light another — each needs its own fire.
// The script lights them in sequence (a player would too — and it gives the
// progression captures a readable middle moment with caches still standing).
// ---------------------------------------------------------------------------

/// Ignition points: one fire above each cache top (cache y 16-20 on the
/// shelf, top y 15). Fire placed here ignites the cache on the next tick.
pub const POWDER_CACHE_FIRE_POINTS: [(i32, i32); 5] =
    [(70, 21), (160, 21), (250, 21), (340, 21), (430, 21)];
/// The middle capture moment: the fuses are lit (all five fires on the
/// board) and the first cache is going up — material placed, the chain in
/// motion. The whole run settles in a handful of ticks (a lit cache
/// chain-detonates in ~2), so the middle moment is tick 1.
pub const POWDER_CACHE_MID_TICK: u32 = 1;
/// Tick budget for the five-fuse script.
pub const POWDER_CACHE_MAX_TICKS: u32 = 800;

// ---------------------------------------------------------------------------
// L7 — Steam and Stone: the two-pour transmute (shared with the level
// builder). The board is deliberately rock-free, so every rock cell in the
// world is player-created: pour the water quota into the dry mixing basin,
// then the lava quota — each lava-water contact cools to rock.
// ---------------------------------------------------------------------------

/// Mixing basin: sand walls x 180 / x 320 (y 8-52); interior x 181-319.
/// Wide enough that the poured water spreads into a film the lava meets
/// wherever it lands (a narrow basin lets the first rock pile up and shield
/// the pour point from the water — measured in playtest).
pub const STEAM_BASIN_WEST_X: i32 = 180;
pub const STEAM_BASIN_EAST_X: i32 = 320;
pub const STEAM_BASIN_Y0: i32 = 8;
pub const STEAM_BASIN_Y1: i32 = 52;
/// Pour band: both pours rotate across x 222-278 (the basin's middle) — a
/// single-point pour wastes lava on dry sand (measured: 22/45 rock).
pub const STEAM_POUR_X0: i32 = 222;
pub const STEAM_POUR_W: i32 = 57;
/// Pour height: above the basin floor, inside the walls.
pub const STEAM_POUR_Y: i32 = 35;
/// Tick budget for the two-pour script.
pub const STEAM_MAX_TICKS: u32 = 800;

// ---------------------------------------------------------------------------
// L10 — The Green Clog: the acid-on-plant clog (shared with the level
// builder). A plant pillar plugs the reservoir's east edge; acid poured on
// the clog top dissolves it down through the waterline and the reservoir
// drains east across the pedestal top into the cistern zone.
// ---------------------------------------------------------------------------

/// The clog: plant pillar x 245-252, y 16-28 on the pedestal (top y 15),
/// two cells above the water surface (y 26) so it holds the water back.
pub const GREEN_CLOG_X: i32 = 245;
pub const GREEN_CLOG_W: i32 = 8;
pub const GREEN_CLOG_Y0: i32 = 16;
pub const GREEN_CLOG_Y1: i32 = 28;
/// Acid pour point: above the clog top (y 28), rotated across its width —
/// poured on top every dissolve target is plant.
pub const GREEN_CLOG_POUR_Y: i32 = 30;
/// The reservoir: water pooled x 81-244, y 16-26 behind the clog; west wall
/// x 80 (y 16-42).
pub const GREEN_CLOG_RESERVOIR_X: i32 = 81;
pub const GREEN_CLOG_RESERVOIR_W: i32 = 164;
pub const GREEN_CLOG_RESERVOIR_Y: i32 = 16;
pub const GREEN_CLOG_RESERVOIR_H: i32 = 11;
/// The cistern: zone x 280-399, y 16-31 on the pedestal top (y 15) — clear
/// of the palette-bar band. A rock east wall (x 400-401) contains the drained
/// water in the basin so the cistern actually holds what washes into it
/// (an open floor lets the thin drain sheet spread out of the zone).
pub const GREEN_CLOG_CISTERN_X: i32 = 280;
pub const GREEN_CLOG_CISTERN_W: i32 = 120;
pub const GREEN_CLOG_CISTERN_Y: i32 = 16;
pub const GREEN_CLOG_CISTERN_H: i32 = 16;
pub const GREEN_CLOG_BASIN_WALL_X: i32 = 400;
pub const GREEN_CLOG_BASIN_WALL_Y0: i32 = 16;
pub const GREEN_CLOG_BASIN_WALL_Y1: i32 = 30;
/// Tick budget for the acid-on-clog script.
pub const GREEN_CLOG_MAX_TICKS: u32 = 1000;

// ---------------------------------------------------------------------------
// L11 — Sprouts: the watered-seed cultivation (shared with the level
// builder). Ten dry plant seeds rest on the contained sand bed; the player
// brings the water. A seed touching Water+Sand sprouts into the air.
// ---------------------------------------------------------------------------

/// Seed positions: ten dry seeds resting on the sand bed (top y 26), one
/// cell row at y 27, spaced across the bed.
pub const SPROUT_SEED_X: [i32; 10] = [70, 118, 166, 214, 262, 310, 358, 406, 454, 486];
/// Seed row (y 27) and the water pour row (y 28, one cell above each seed).
pub const SPROUT_SEED_Y: i32 = 27;
pub const SPROUT_WATER_Y: i32 = 28;
/// Water one seed per this many ticks (the quota paces the watering).
pub const SPROUT_WATER_EVERY: u32 = 3;
/// Tick budget for the water-the-seeds script.
pub const SPROUT_MAX_TICKS: u32 = 800;

// ---------------------------------------------------------------------------
// L12 — Blast the Ridge: the packed-charge demolition (shared with the
// level builder). A four-cell rock ridge holds back the reservoir; the
// player packs a gunpowder charge against the ridge's DRY base and fires it:
// the blast cavity (radius 4) blows through the ridge at its base and the
// reservoir drains through the low gap into the cistern.
// ---------------------------------------------------------------------------

/// The ridge: four cells of rock x 245-248, y 16-42 on the pedestal —
/// thin enough that one well-placed charge's radius-4 cavity blows through.
pub const BLAST_RIDGE_X: i32 = 245;
pub const BLAST_RIDGE_W: i32 = 4;
pub const BLAST_RIDGE_Y0: i32 = 16;
pub const BLAST_RIDGE_Y1: i32 = 42;
/// The charge pocket: dry air x 249-253, y 16-19 against the ridge's dry
/// (east) base — painting only fills Air cells, so the charge goes on the
/// dry side.
pub const BLAST_CHARGE_X0: i32 = 249;
pub const BLAST_CHARGE_W: i32 = 5;
pub const BLAST_CHARGE_Y0: i32 = 16;
pub const BLAST_CHARGE_Y1: i32 = 19;
/// Fire placement for the packed charge (cardinal neighbour of the pocket).
pub const BLAST_FIRE_X: i32 = 254;
pub const BLAST_FIRE_Y: i32 = 18;
/// Pack tick and fire tick (the player packs, then lights).
pub const BLAST_PACK_TICK: u32 = 10;
pub const BLAST_FIRE_TICK: u32 = 15;
/// The reservoir: water pooled x 61-244, y 16-28 behind the ridge; west wall
/// x 58 (y 16-42).
pub const BLAST_RESERVOIR_X: i32 = 61;
pub const BLAST_RESERVOIR_W: i32 = 184;
pub const BLAST_RESERVOIR_Y: i32 = 16;
pub const BLAST_RESERVOIR_H: i32 = 13;
/// The cistern: zone x 270-419, y 16-31 on the pedestal top (y 15). A rock
/// east wall (x 420-421) contains the drained water in the basin so the
/// cistern actually holds what washes into it (an open floor lets the drain
/// spread out of the zone).
pub const BLAST_CISTERN_X: i32 = 270;
pub const BLAST_CISTERN_W: i32 = 150;
pub const BLAST_CISTERN_Y: i32 = 16;
pub const BLAST_CISTERN_H: i32 = 16;
pub const BLAST_BASIN_WALL_X: i32 = 420;
pub const BLAST_BASIN_WALL_Y0: i32 = 16;
pub const BLAST_BASIN_WALL_Y1: i32 = 30;
/// Tick budget for the charge-and-blast script.
pub const BLAST_MAX_TICKS: u32 = 1000;
/// The reservoir pool on the mesa top: x 5–330, y 171–188 (deliberately deep
/// and wide — a breach drains as one dense torrent; dense water flows instead
/// of freezing on the flat, the L2 liquid quirk).
pub const ACID_RESERVOIR_X: i32 = 5;
pub const ACID_RESERVOIR_W: i32 = 326;
pub const ACID_RESERVOIR_Y: i32 = 171;
pub const ACID_RESERVOIR_H: i32 = 18;
/// The cistern: x 342–499 at the foot of the fall, zone y 16–33 on its
/// pedestal (top y 15) — every water body stays clear of the palette-bar
/// band (y 0–13).
pub const ACID_CISTERN_X: i32 = 342;
pub const ACID_CISTERN_W: i32 = 158;
/// Tick budget for the two-gate script (the scenario's proven horizon).
pub const ACID_MAX_TICKS: u32 = 1400;

// ---------------------------------------------------------------------------
// The run report
// ---------------------------------------------------------------------------

/// What a winning run settled on. `won_at` is `None` unless the engine's own
/// [`GoalEvaluator`] reached [`GoalOutcome::Won`] — the capture path fails
/// loudly on `None` rather than shipping a progression shot that does not end
/// on a win.
#[derive(Clone, Debug)]
pub struct WinRunReport {
    /// The tick the goal settled on Won, if it did.
    pub won_at: Option<u32>,
    /// The middle capture moment (player material on the board), once the
    /// script's mid-run condition fires.
    pub mid_tick: Option<u32>,
    /// Total player-material cells the script placed (berm rock / acid).
    pub material_placed: u64,
    /// Human-readable diagnostics for the playtest/capture logs.
    pub notes: String,
}

// ---------------------------------------------------------------------------
// Counting helpers (read-only against the world)
// ---------------------------------------------------------------------------

fn count_world(world: &World, t: &ParticalType) -> usize {
    world
        .chunks
        .values()
        .flat_map(|chunk| chunk.cells.iter())
        .filter(|p| p.partical_type == *t)
        .count()
}

fn count_in_rect(world: &World, x0: i32, y0: i32, w: i32, h: i32, t: &ParticalType) -> usize {
    let mut n = 0usize;
    world.for_each_cell_in_rect(x0, y0, w, h, |_, _, p| {
        if p.partical_type == *t {
            n += 1;
        }
    });
    n
}

// ---------------------------------------------------------------------------
// L8 — The Oil Cache: the scripted rock-berm defence
// ---------------------------------------------------------------------------

/// Run the Oil Cache winning script: place the rock berm on the step-9 tread
/// at [`OIL_CACHE_BERM_TICK`], then let the cascade run. The goal (KeepAlive
/// Oil) must settle Won by `until_tick`.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn oil_cache_berm_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let until = match &level.goal {
        GoalSpec::KeepAlive { until_tick, .. } => *until_tick as u32,
        _ => 700,
    };
    let oil_start = count_world(world, &ParticalType::Oil);
    let mut traj: Vec<String> = Vec::new();
    let mut placed = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    for tick in 0..=until {
        if tick == OIL_CACHE_BERM_TICK {
            for y in OIL_CACHE_BERM_Y0..=OIL_CACHE_BERM_Y1 {
                world.spawn_at(OIL_CACHE_BERM_X, y, ParticalType::Rock);
                placed += 1;
            }
        }
        if tick == OIL_CACHE_MID_TICK {
            mid_tick = Some(tick);
        }
        update(world);
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 100 == 0 {
            traj.push(format!(
                "t{}:oil={} lava={}",
                tick,
                count_world(world, &ParticalType::Oil),
                count_world(world, &ParticalType::Lava)
            ));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let oil_end = count_world(world, &ParticalType::Oil);
    let mut notes = format!(
        "oil {} → {}; {} rock placed; [{}]",
        oil_start,
        oil_end,
        placed,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: placed,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L9 — Acid Bath: the scripted two-gate cascade
// ---------------------------------------------------------------------------

/// Run the Acid Bath winning script: dissolve gate A (acid poured above it,
/// rotated across its width) so the deep reservoir spills into the gap behind
/// gate B, then dissolve gate B so the stored body lets go as one torrent down
/// the vertical fall. The goal (ZoneFill Water ≥ need in the cistern) must
/// settle Won within [`ACID_MAX_TICKS`].
///
/// The middle capture moment is 15 ticks after gate A breaches — the player's
/// acid is on the board and the reservoir is visibly spilling into the gap.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn acid_bath_two_gate_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let acid_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Acid)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let mut poured_a = 0u64;
    let mut poured_b = 0u64;
    let mut gate_a_open = false;
    let mut gate_a_done = false;
    let mut gate_b_open = false;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut peak = 0usize;
    for tick in 0..=ACID_MAX_TICKS {
        // Phase A: feed gate A until it is breached through (the reservoir has
        // spilled into the gap) and a little more has been poured to deepen the
        // breach — or after a hard cap.
        if !gate_a_done && poured_a < acid_quota {
            let cx = (ACID_GATE_A_X as usize + (tick as usize) % ACID_GATE_A_W as usize) as i32;
            world.spawn_at(cx, ACID_GATE_A_POUR_Y, ParticalType::Acid);
            poured_a += 1;
            if !gate_a_open
                && count_in_rect(
                    world,
                    ACID_GAP_X,
                    ACID_RESERVOIR_Y,
                    ACID_GAP_W,
                    ACID_RESERVOIR_H,
                    &ParticalType::Water,
                ) > 0
            {
                gate_a_open = true;
                // The middle capture moment: the player's acid is on the gate
                // and the reservoir is visibly spilling into the gap behind
                // gate B. Recorded as soon as the breach shows — the run may
                // settle Won before the pour caps, so this must not hang off
                // gate_a_done.
                if mid_tick.is_none() {
                    mid_tick = Some(tick + 15);
                }
            }
            let reservoir = count_in_rect(
                world,
                ACID_RESERVOIR_X,
                ACID_RESERVOIR_Y,
                ACID_RESERVOIR_W,
                ACID_RESERVOIR_H,
                &ParticalType::Water,
            );
            if (gate_a_open && reservoir < 2300) || poured_a >= 260 {
                gate_a_done = true;
            }
        }
        // Phase B: feed gate B until the quota is spent so the breach reaches
        // the gate bottom and the stored body drains steadily.
        if gate_a_done && poured_a + poured_b < acid_quota {
            let cx = (ACID_GATE_B_POUR_X as usize + ((tick / 5) as usize) % ACID_GATE_B_W as usize)
                as i32;
            world.spawn_at(cx, ACID_GATE_B_POUR_Y, ParticalType::Acid);
            poured_b += 1;
            // Water past gate B = it has dropped off the mesa edge and is
            // falling down the chasm toward the cistern.
            if !gate_b_open
                && count_in_rect(
                    world,
                    ACID_CISTERN_X,
                    16,
                    ACID_CISTERN_W,
                    120,
                    &ParticalType::Water,
                ) > 0
            {
                gate_b_open = true;
            }
        }
        update(world);
        let z = count_in_rect(
            world,
            ACID_CISTERN_X,
            16,
            ACID_CISTERN_W,
            ACID_RESERVOIR_H,
            &ParticalType::Water,
        );
        peak = peak.max(z);
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let poured = poured_a + poured_b;
    let slack_ok = acid_quota.saturating_sub(poured) * 10 >= acid_quota;
    let mut notes = format!(
        "acid poured A={} B={} of {}; gates A {} / B {}; peak {} water in cistern; \
         3-star slack {}",
        poured_a,
        poured_b,
        acid_quota,
        if gate_a_open { "open" } else { "SHUT" },
        if gate_b_open { "open" } else { "SHUT" },
        peak,
        if slack_ok { "ok" } else { "MISS" }
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: poured,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L5 — Oil Run: the scripted snuff-and-pour
// ---------------------------------------------------------------------------

/// Run the Oil Run winning script: snuff the shaft fire at tick 0 (water
/// beside it), then pour the oil quota down the shaft mouth one cell per tick
/// from [`OIL_RUN_POUR_START`]. The goal (ZoneFill Oil in the brazier) must
/// settle Won by [`OIL_RUN_MAX_TICKS`].
///
/// The middle capture moment is 10 ticks after the first oil lands in the
/// brazier — the snuffed shaft, the oil run in motion, material on the board.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn oil_run_snuff_and_pour_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let oil_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Oil)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let mut poured = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut traj: Vec<String> = Vec::new();
    for tick in 0..=OIL_RUN_MAX_TICKS {
        // Tick 0: snuff the shaft fire — water on both sides of it is a
        // cardinal neighbour on the fire's own tick (the extinguish rule).
        if tick == 0 {
            world.spawn_at(
                OIL_RUN_SNUFF_WEST.0,
                OIL_RUN_SNUFF_WEST.1,
                ParticalType::Water,
            );
            world.spawn_at(
                OIL_RUN_SNUFF_EAST.0,
                OIL_RUN_SNUFF_EAST.1,
                ParticalType::Water,
            );
        }
        // Pour the oil quota down the shaft once the snuff has settled.
        if tick >= OIL_RUN_POUR_START && poured < oil_quota {
            world.spawn_at(OIL_RUN_POUR_X, OIL_RUN_POUR_Y, ParticalType::Oil);
            poured += 1;
        }
        update(world);
        // The middle moment: the first oil has landed in the brazier.
        if mid_tick.is_none()
            && count_in_rect(
                world,
                OIL_RUN_BRAZIER_X,
                OIL_RUN_BRAZIER_Y,
                OIL_RUN_BRAZIER_W,
                OIL_RUN_BRAZIER_H,
                &ParticalType::Oil,
            ) > 0
        {
            mid_tick = Some(tick + 10);
        }
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 100 == 0 {
            traj.push(format!(
                "t{}:oil_in_brazier={}",
                tick,
                count_in_rect(
                    world,
                    OIL_RUN_BRAZIER_X,
                    OIL_RUN_BRAZIER_Y,
                    OIL_RUN_BRAZIER_W,
                    OIL_RUN_BRAZIER_H,
                    &ParticalType::Oil
                )
            ));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let in_zone = count_in_rect(
        world,
        OIL_RUN_BRAZIER_X,
        OIL_RUN_BRAZIER_Y,
        OIL_RUN_BRAZIER_W,
        OIL_RUN_BRAZIER_H,
        &ParticalType::Oil,
    );
    let mut notes = format!(
        "oil poured {} of {}; {} oil in brazier at settle; [{}]",
        poured,
        oil_quota,
        in_zone,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: poured,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L6 — Powder Cache: the scripted five-fuse coverage
// ---------------------------------------------------------------------------

/// Run the Powder Cache winning script: light one fire above each of the five
/// caches at tick 0 ([`POWDER_CACHE_FIRE_POINTS`]). Each cache chain-detonates
/// from its own fuse (radius 6 eats a cache up to 14 wide); the caches are 90
/// cells apart, so no cache can light another — the coverage puzzle is real.
/// The goal (EraseAll Gunpowder) must settle Won by [`POWDER_CACHE_MAX_TICKS`].
///
/// All five fuses are lit at once, promptly: gunpowder slumps to its angle of
/// repose within a few ticks (powder physics), and a cache left slumped for a
/// long time can shed cells beyond the fuse radius — prompt ignition burns the
/// caches as packed blocks, the way a player lights them. The middle capture
/// moment is [`POWDER_CACHE_MID_TICK`]: the fuses are lit and the first cache
/// is going up.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn powder_cache_five_fuses_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let powder_start = count_world(world, &ParticalType::Gunpowder);
    let mut lit = 0usize;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut traj: Vec<String> = Vec::new();
    for tick in 0..=POWDER_CACHE_MAX_TICKS {
        // Light all five fuses at tick 0.
        if tick == 0 && lit == 0 {
            for (fx, fy) in POWDER_CACHE_FIRE_POINTS {
                world.spawn_at(fx, fy, ParticalType::Fire);
                lit += 1;
            }
        }
        if tick == POWDER_CACHE_MID_TICK && mid_tick.is_none() {
            mid_tick = Some(tick);
        }
        update(world);
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 100 == 0 {
            traj.push(format!(
                "t{}:gunpowder={}",
                tick,
                count_world(world, &ParticalType::Gunpowder)
            ));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let powder_end = count_world(world, &ParticalType::Gunpowder);
    let mut notes = format!(
        "gunpowder {} → {}; {} fuses lit; [{}]",
        powder_start,
        powder_end,
        lit,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: lit as u64,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L7 — Steam and Stone: the scripted two-pour transmute
// ---------------------------------------------------------------------------

/// Run the Steam and Stone winning script: pour the water quota into the dry
/// mixing basin (ticks 0..water_quota, rotated across the pour band), then the
/// lava quota (ticks water_quota..water_quota+lava_quota, same band). Each
/// lava-water contact cools to rock; the goal (Transform ≥ need Rock) must
/// settle Won by [`STEAM_MAX_TICKS`].
///
/// The middle capture moment is 3 ticks after the first rock forms — water
/// pooled in the basin, lava falling, the transmute visibly under way.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn steam_and_stone_two_pour_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let water_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Water)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let lava_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Lava)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let mut poured = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut rock_peak = 0usize;
    for tick in 0..=STEAM_MAX_TICKS {
        // Water first (ticks 0..water_quota), then lava — both spread across
        // the pour band, one cell per tick rotating.
        if poured < water_quota + lava_quota {
            let px = STEAM_POUR_X0 + (tick as i32) % STEAM_POUR_W;
            let element = if poured < water_quota {
                ParticalType::Water
            } else {
                ParticalType::Lava
            };
            world.spawn_at(px, STEAM_POUR_Y, element);
            poured += 1;
        }
        update(world);
        let rock = count_world(world, &ParticalType::Rock);
        rock_peak = rock_peak.max(rock);
        // The middle moment: the first rock has formed — the transmute is
        // visibly under way (water pooled, lava falling).
        if mid_tick.is_none() && rock > 0 {
            mid_tick = Some(tick + 3);
        }
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let rock_end = count_world(world, &ParticalType::Rock);
    let mut notes = format!(
        "poured {} of {} (water+lava); rock {} (peak {}) at settle;",
        poured,
        water_quota + lava_quota,
        rock_end,
        rock_peak
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: poured,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L10 — The Green Clog: the scripted acid-on-clog dissolve
// ---------------------------------------------------------------------------

/// Run the Green Clog winning script: pour acid onto the plant clog top
/// ([`GREEN_CLOG_POUR_Y`], rotated across the clog width), one cell per tick,
/// until the quota is spent. As the clog dissolves below the waterline the
/// reservoir drains east into the cistern; the goal (ZoneFill Water ≥ need)
/// must settle Won by [`GREEN_CLOG_MAX_TICKS`].
///
/// The middle capture moment is 5 ticks after the first water reaches the
/// cistern — the clog visibly eaten down, the reservoir draining.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn green_clog_acid_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let acid_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Acid)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let mut poured = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut peak = 0usize;
    for tick in 0..=GREEN_CLOG_MAX_TICKS {
        if poured < acid_quota {
            let cx = GREEN_CLOG_X + (tick as i32) % GREEN_CLOG_W;
            world.spawn_at(cx, GREEN_CLOG_POUR_Y, ParticalType::Acid);
            poured += 1;
        }
        update(world);
        let z = count_in_rect(
            world,
            GREEN_CLOG_CISTERN_X,
            GREEN_CLOG_CISTERN_Y,
            GREEN_CLOG_CISTERN_W,
            GREEN_CLOG_CISTERN_H,
            &ParticalType::Water,
        );
        peak = peak.max(z);
        // The middle moment: the reservoir is draining — the first water has
        // reached the cistern.
        if mid_tick.is_none() && z > 0 {
            mid_tick = Some(tick + 5);
        }
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let clog_left = count_in_rect(
        world,
        GREEN_CLOG_X,
        GREEN_CLOG_Y0,
        GREEN_CLOG_W,
        GREEN_CLOG_Y1 - GREEN_CLOG_Y0 + 1,
        &ParticalType::Plant,
    );
    let mut notes = format!(
        "acid poured {} of {}; clog plant left {}; peak {} water in cistern",
        poured, acid_quota, clog_left, peak
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: poured,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L11 — Sprouts: the scripted seed watering
// ---------------------------------------------------------------------------

/// Run the Sprouts winning script: water each dry seed in turn (one cell
/// above it, [`SPROUT_WATER_Y`]), one seed per [`SPROUT_WATER_EVERY`] ticks,
/// until the water quota is spent. A seed touching Water+Sand sprouts into
/// the air; the goal (GrowTo Plant ≥ need) must settle Won by
/// [`SPROUT_MAX_TICKS`].
///
/// The middle capture moment is 5 ticks after the first sprout breaks — the
/// watered seeds, the first growth, the rest of the bed still dry.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn sprouts_water_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let water_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Water)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let plant_start = count_world(world, &ParticalType::Plant);
    let mut poured = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut traj: Vec<String> = Vec::new();
    for tick in 0..=SPROUT_MAX_TICKS {
        // Water each seed in turn, one per SPROUT_WATER_EVERY ticks.
        if poured < water_quota && tick % SPROUT_WATER_EVERY == 0 {
            let idx = (tick / SPROUT_WATER_EVERY) as usize;
            if idx < SPROUT_SEED_X.len() {
                world.spawn_at(SPROUT_SEED_X[idx], SPROUT_WATER_Y, ParticalType::Water);
                poured += 1;
            }
        }
        update(world);
        let plant = count_world(world, &ParticalType::Plant);
        // The middle moment: the first sprout has broken — growth is visibly
        // under way.
        if mid_tick.is_none() && plant > plant_start {
            mid_tick = Some(tick + 5);
        }
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 50 == 0 {
            traj.push(format!("t{}:plant={}", tick, plant));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let plant_end = count_world(world, &ParticalType::Plant);
    let mut notes = format!(
        "water poured {} of {}; plant {} → {}; [{}]",
        poured,
        water_quota,
        plant_start,
        plant_end,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: poured,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L12 — Blast the Ridge: the scripted charge-and-blast
// ---------------------------------------------------------------------------

/// Run the Blast the Ridge winning script: pack a gunpowder charge against
/// the ridge's dry base ([`BLAST_CHARGE_X0`]..+width, y
/// [`BLAST_CHARGE_Y0`]..=[`BLAST_CHARGE_Y1`]) at [`BLAST_PACK_TICK`], fire it
/// at [`BLAST_FIRE_TICK`]. The blast cavity blows through the four-cell ridge
/// at its base and the reservoir drains through the low gap into the cistern;
/// the goal (ZoneFill Water ≥ need) must settle Won by [`BLAST_MAX_TICKS`].
///
/// The middle capture moment is 5 ticks after the first water reaches the
/// cistern — the breach open, the reservoir visibly draining.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn blast_the_ridge_charge_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let mut packed = 0u64;
    let mut fired = false;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut peak = 0usize;
    for tick in 0..=BLAST_MAX_TICKS {
        if tick == BLAST_PACK_TICK {
            for y in BLAST_CHARGE_Y0..=BLAST_CHARGE_Y1 {
                for x in BLAST_CHARGE_X0..BLAST_CHARGE_X0 + BLAST_CHARGE_W {
                    world.spawn_at(x, y, ParticalType::Gunpowder);
                    packed += 1;
                }
            }
        }
        if tick == BLAST_FIRE_TICK && !fired {
            world.spawn_at(BLAST_FIRE_X, BLAST_FIRE_Y, ParticalType::Fire);
            fired = true;
        }
        update(world);
        let z = count_in_rect(
            world,
            BLAST_CISTERN_X,
            BLAST_CISTERN_Y,
            BLAST_CISTERN_W,
            BLAST_CISTERN_H,
            &ParticalType::Water,
        );
        peak = peak.max(z);
        // The middle moment: the breach is open — the first water has reached
        // the cistern.
        if mid_tick.is_none() && z > 0 {
            mid_tick = Some(tick + 5);
        }
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let mut notes = format!(
        "{} gunpowder packed, fired={}; peak {} water in cistern",
        packed, fired, peak
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: packed,
        notes,
    }
}

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

/// The winning-run script for a campaign level, if one is encoded here.
///
/// Every shipped campaign level has a script: the playtest drives the same
/// script for its winnable verdict, and the winning-run capture path steps it
/// to the win for the enforced start/mid/end progression pictures. Keyed by
/// level name — explicit and readable.
pub fn win_run(level: &Level, world: &mut World, stop_after: Option<u32>) -> Option<WinRunReport> {
    match level.name.as_str() {
        "Oil Run" => Some(oil_run_snuff_and_pour_run(level, world, stop_after)),
        "Powder Cache" => Some(powder_cache_five_fuses_run(level, world, stop_after)),
        "Steam and Stone" => Some(steam_and_stone_two_pour_run(level, world, stop_after)),
        "The Oil Cache" => Some(oil_cache_berm_run(level, world, stop_after)),
        "Acid Bath" => Some(acid_bath_two_gate_run(level, world, stop_after)),
        "The Green Clog" => Some(green_clog_acid_run(level, world, stop_after)),
        "Sprouts" => Some(sprouts_water_run(level, world, stop_after)),
        "Blast the Ridge" => Some(blast_the_ridge_charge_run(level, world, stop_after)),
        _ => None,
    }
}
