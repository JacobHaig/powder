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
//! Cache defence berm, the Acid Bath gate/cistern layout) live here too: the
//! levelgen builders import them, so terrain and solution can never disagree
//! about where the puzzle's moving parts are.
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
// Dispatcher
// ---------------------------------------------------------------------------

/// The winning-run script for a campaign level, if one is encoded here.
///
/// Levels without a script return `None`: the playtest keeps using its own
/// scenarios for them, and the winning-run capture path reports that the
/// capture discipline has not landed for that level yet (the remaining levels
/// are separate later pieces). Keyed by level name — explicit and readable.
pub fn win_run(level: &Level, world: &mut World, stop_after: Option<u32>) -> Option<WinRunReport> {
    match level.name.as_str() {
        "The Oil Cache" => Some(oil_cache_berm_run(level, world, stop_after)),
        "Acid Bath" => Some(acid_bath_two_gate_run(level, world, stop_after)),
        _ => None,
    }
}
