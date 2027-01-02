//! powder-human-proof — the human-speed proof harness.
//!
//! # The question
//!
//! Can a *person* win every campaign level with mouse and keyboard — no luck,
//! no fast reflexes? This tool answers it through the same code the mouse
//! drives, at human speed:
//!
//! * **paused phase** — every campaign level opens paused (the shell's
//!   `begin_level`): the player places material at leisure, with no click-rate
//!   limit, before pressing Space;
//! * **running phase** — at most 4 mouse-down clicks per second (in any 1-second
//!   / 100-tick window), and a held button only along a path a hand could draw:
//!   the cursor moves at most [`HUMAN_DRAG_STEP`] cells per tick (no instant
//!   jumps), painting cells along the way;
//! * **simulation** — the engine's fixed 100 Hz tick ([`TICK_SECS`] = 1/100 in
//!   the shell), one input sample per tick, goal evaluation every 10 ticks
//!   (the shell's `GOAL_EVAL_EVERY`), exactly as the game loop does it;
//! * **painting** — through [`powder::game::campaign::Campaign::paint`] /
//!   `erase` — the campaign mouse path verbatim: real brush sizes
//!   ([`powder::game::paint::BRUSH_SIZES`]), the level's real palette quotas,
//!   quota budgeting and refunds included. No re-implementation.
//!
//! # Proof standard
//!
//! A level is **proven** when its human plan (the level's intended solution,
//! translated from the `powder::game::runs` win script into clicks/drags at
//! human rate) reaches `GoalOutcome::Won` within the level's tick budget, and
//! the run is deterministic: the same plan + seed settles to the same world
//! hash on a second run.
//!
//! Tick budget: the goal's intrinsic deadline for survival goals
//! (`KeepAlive`/`Contain` settle at `until_tick`); otherwise the larger of the
//! win-script's proven horizon (`runs::*_MAX_TICKS`) and the plan's own input
//! span plus [`SETTLE_SLACK`] ticks to let the board settle — human input
//! rates stretch delivery time, and a pouring level must not be failed purely
//! because 4 clicks/s deliver material slower than the script's 1 cell/tick.
//!
//! # Robustness sweep
//!
//! The audit above answers "can the intended plan win?". The sweep answers
//! the next question: "do the wins depend on one exact plan?" For every
//! level it runs [`SWEEP_VARIATIONS`] **seeded variations** of the human
//! plan, each jittered by a deterministic stream (seeded from
//! [`SWEEP_SEED`] + level + variation index, so a sweep is reproducible):
//!
//! * **placement jitter** — every stroke's painted cells are translated by
//!   one or two cells (Chebyshev) from the base plan, as far as the
//!   clickable bounds allow. The translation is per *stroke*, so a dragged
//!   path keeps its shape: a hand-drawn stroke, placed a cell or two off —
//!   never a torn, per-cell scramble no hand could draw;
//! * **click delay** — every running-phase stroke starts up to half a
//!   second (50 ticks) later than planned, one uniform delay per variation:
//!   a late start, with the click order and spacing (and so the 4-clicks/s
//!   rate) preserved.
//!
//! Each variation runs through the same [`run_proof`] path as the audit —
//! stopped at its win (or loss), budget-capped, no determinism re-run (the
//! base plan's determinism is the audit's job, so the sweep never re-
//! simulates a settled prefix twice). The report is the wins-per-level
//! table plus the sweep's wall-clock time; a level winning under 18 of 20
//! is flagged fragile and its missed variations printed with their jitter,
//! outcome and settle counters — the "why" material.
//!
//! # Usage
//!
//! ```text
//! cargo run --release --bin powder-human-proof            # audit all 12 levels
//! cargo run --release --bin powder-human-proof -- --level 9
//! cargo run --release --bin powder-human-proof -- --list-levels
//! cargo run --release --bin powder-human-proof -- --dump-level 9   # ASCII board (plan authoring)
//! cargo run --release --bin powder-human-proof -- --sweep  # robustness sweep (wins per level)
//! cargo run --release --bin powder-human-proof -- --sweep --level 2 --variations 20
//! ```
//!
//! Headless: the tool never initialises SDL video — no window can appear.
//! Exit code 0 when every level passes, 1 otherwise (an audit result, not a
//! bug: a FAIL names the level's human-speed obstacle). The sweep is a
//! measurement: it reports its table and always exits 0.

use rand::rngs::ChaCha8Rng;
use rand::{RngExt, SeedableRng};
use std::time::Instant;

use powder::game::campaign::{self, GoalSettled};
use powder::game::goals::GoalSpec;
use powder::game::layout;
use powder::game::levels::Level;
use powder::game::paint::BRUSH_SIZES;
use powder::game::runs;
use powder::map::ParticalType;
use powder::{sim, world::World};

/// The shell's fixed timestep: 100 Hz.
const TICK_HZ: u64 = 100;
/// At most 4 mouse-down clicks per second while a level runs.
const CLICKS_PER_SEC: u64 = 4;
/// One second in ticks — the click-rate window.
const CLICK_WINDOW_TICKS: u64 = TICK_HZ;
/// The fastest a hand may drag: cells per tick of cursor travel while the
/// button is held. 2 cells/tick at 100 Hz = 200 cells/s = 800 px/s at the
/// campaign's 4 px/cell — a fast but hand-drawable controlled stroke. The
/// plans below stick to 1 cell/tick (400 px/s — a relaxed pour); the bound
/// exists so a "drag" can never be an instant jump or a teleporting cursor.
const HUMAN_DRAG_STEP: i32 = 2;
/// Goal evaluation cadence (the shell's GOAL_EVAL_EVERY).
const GOAL_EVAL_EVERY: u64 = 10;
/// Ticks allowed after the plan's last input for the board to settle.
const SETTLE_SLACK: u64 = 300;
/// Hard cap on the proof run length (keeps the audit bounded; every level's
/// budget lands well under it).
const HARD_TICK_CAP: u64 = 3000;

// ---------------------------------------------------------------------------
// The human input plan
// ---------------------------------------------------------------------------

/// One stroke of the mouse: a sequence of cells painted in order with one
/// brush and one palette element.
///
/// * A **click** is a single-cell stroke (the button goes down and up on one
///   tick — one cell painted).
/// * A **drag** is a multi-cell stroke: the cursor travels the path, painting
///   one cell per tick (`cells[i]` at tick `start + i`). Consecutive path
///   points must be within [`HUMAN_DRAG_STEP`] (Chebyshev) — a path a hand
///   could draw, never an instant jump.
///
/// `start == None` marks a **paused** stroke: painted while the level sits
/// paused (no ticks run), with no click-rate limit — the level's open-pause
/// placement window ("Place now. Space starts.").
#[derive(Clone, Debug)]
struct Stroke {
    /// Palette entry index (the level's palette order).
    palette_idx: usize,
    brush: usize,
    cells: Vec<(i32, i32)>,
    /// Running-phase start tick; `None` = paused phase.
    start: Option<u64>,
    /// Human-readable label for the report.
    label: String,
}

impl Stroke {
    /// A paused-phase click (the button goes down and up on one tick while
    /// the level sits paused — one cell). Used by the plan-validation tests;
    /// the round-5 plans draw paused line strokes instead.
    #[allow(dead_code)]
    fn click(
        level: &Level,
        palette_idx: usize,
        brush: usize,
        at: (i32, i32),
        label: &str,
    ) -> Stroke {
        let _ = level;
        Stroke {
            palette_idx,
            brush,
            cells: vec![at],
            start: None,
            label: label.to_string(),
        }
    }
    fn paused_drag(
        level: &Level,
        palette_idx: usize,
        brush: usize,
        cells: Vec<(i32, i32)>,
        label: &str,
    ) -> Stroke {
        let _ = level;
        Stroke {
            palette_idx,
            brush,
            cells,
            start: None,
            label: label.to_string(),
        }
    }
    /// A running-phase click (the button goes down and up on one tick).
    /// Used by the click-rate test; the round-5 plans draw paused line
    /// strokes instead, so no non-test caller remains.
    #[allow(dead_code)]
    fn running_click(
        level: &Level,
        palette_idx: usize,
        brush: usize,
        tick: u64,
        at: (i32, i32),
        label: &str,
    ) -> Stroke {
        let _ = level;
        Stroke {
            palette_idx,
            brush,
            cells: vec![at],
            start: Some(tick),
            label: label.to_string(),
        }
    }
    fn running_drag(
        level: &Level,
        palette_idx: usize,
        brush: usize,
        start: u64,
        cells: Vec<(i32, i32)>,
        label: &str,
    ) -> Stroke {
        let _ = level;
        Stroke {
            palette_idx,
            brush,
            cells,
            start: Some(start),
            label: label.to_string(),
        }
    }

    /// Ticks the stroke occupies while running (empty for paused strokes).
    fn span(&self) -> (u64, u64) {
        match self.start {
            Some(s) => (s, s + self.cells.len() as u64),
            None => (0, 0),
        }
    }
}

/// A full human plan: paused strokes (placement window) + running strokes
/// (scheduled by tick).
struct HumanPlan {
    strokes: Vec<Stroke>,
}

impl HumanPlan {
    fn new(strokes: Vec<Stroke>) -> Self {
        HumanPlan { strokes }
    }
    /// Last tick the running phase needs an input (0 if paused-only).
    fn input_span(&self) -> u64 {
        self.strokes
            .iter()
            .filter_map(|s| s.start.map(|_| s.span().1))
            .max()
            .unwrap_or(0)
    }
}

/// Horizontal run from `x0` to `x1` inclusive at row `y`, 1 cell per step
/// (either direction).
fn hline(y: i32, x0: i32, x1: i32) -> Vec<(i32, i32)> {
    let (lo, hi) = (x0.min(x1), x0.max(x1));
    (lo..=hi).map(|x| (x, y)).collect()
}
/// Vertical run from `y0` to `y1` inclusive at column `x`, 1 cell per step
/// (either direction).
fn vline(x: i32, y0: i32, y1: i32) -> Vec<(i32, i32)> {
    let (lo, hi) = (y0.min(y1), y0.max(y1));
    (lo..=hi).map(|y| (x, y)).collect()
}

/// A rigid back-and-forth path over the columns `xs` between rows `y0` and
/// `y1` inclusive: up one column, one step across, down the next — the cells
/// of a hand sweeping a fill back and forth. Consecutive cells are one step
/// apart, so the path stays hand-drawable; drawn as ONE stroke it moves as a
/// rigid block under the sweep's placement jitter (independent per-stroke
/// jitter would tear a multi-column fill apart and let gaps open).
fn serpentine(xs: std::ops::RangeInclusive<i32>, y0: i32, y1: i32) -> Vec<(i32, i32)> {
    let (lo, hi) = (y0.min(y1), y0.max(y1));
    let mut cells = Vec::new();
    for (i, x) in xs.enumerate() {
        let rows: Vec<i32> = if i % 2 == 0 {
            (lo..=hi).collect()
        } else {
            (lo..=hi).rev().collect()
        };
        for y in rows {
            cells.push((x, y));
        }
    }
    cells
}

// ---------------------------------------------------------------------------
// Plan validation — the human-speed constraints, checked before the run
// ---------------------------------------------------------------------------

/// Chebyshev distance between two cells.
fn chebyshev(a: (i32, i32), b: (i32, i32)) -> i32 {
    (a.0 - b.0).abs().max((a.1 - b.1).abs())
}

/// The cells a human can actually click: the world viewport above the palette
/// bar (the shell's `cursor_in_world` maps screen pixels to world rows
/// `1..=view_h`; the reserved bar band and the row below the viewport floor
/// are unreachable), intersected with the level rect.
fn paintable_bounds(level: &Level) -> (i32, i32, i32, i32) {
    let (vw, vh) = layout::campaign_view_cells();
    let x_max = level.size.0.min(vw as usize) as i32;
    let y_max = level.size.1.min(vh as usize) as i32;
    (0, 1, x_max, y_max)
}

/// Validate a plan against the human-speed constraints. Errors are plan bugs
/// (a harness failure to report loudly), not level failures.
fn validate_plan(plan: &HumanPlan, level: &Level) -> Result<(), String> {
    let (x0, y0, x1, y1) = paintable_bounds(level);
    let mut running_starts: Vec<u64> = Vec::new();
    for (i, s) in plan.strokes.iter().enumerate() {
        if s.brush >= BRUSH_SIZES.len() {
            return Err(format!("stroke {i}: brush {} out of range", s.brush));
        }
        if s.palette_idx >= level.palette.len() {
            return Err(format!(
                "stroke {i}: palette index {} out of range",
                s.palette_idx
            ));
        }
        if s.cells.is_empty() {
            return Err(format!("stroke {i}: empty stroke"));
        }
        for (j, c) in s.cells.iter().enumerate() {
            if c.0 < x0 || c.0 >= x1 || c.1 < y0 || c.1 > y1 {
                return Err(format!(
                    "stroke {} cell {} ({},{}) is not clickable (viewport {}..{} x {}..{})",
                    i, j, c.0, c.1, x0, x1, y0, y1
                ));
            }
        }
        // A held button may only travel a hand-drawable path: consecutive
        // painted cells within HUMAN_DRAG_STEP (never an instant jump).
        for w in s.cells.windows(2) {
            let step = chebyshev(w[0], w[1]);
            if step > HUMAN_DRAG_STEP {
                return Err(format!(
                    "stroke {} ({}) jumps {} cells between painted cells — faster than a hand can draw (max {})",
                    i, s.label, step, HUMAN_DRAG_STEP
                ));
            }
        }
        if let Some(start) = s.start {
            // Running strokes may not overlap on a tick (one cursor, one button).
            let (a0, a1) = s.span();
            for (j, t) in plan.strokes.iter().enumerate() {
                if j == i {
                    continue;
                }
                if t.start.is_some() {
                    let (b0, b1) = t.span();
                    if a0 < b1 && b0 < a1 {
                        return Err(format!(
                            "stroke {} ({}) overlaps stroke {} ({}) on the running timeline",
                            i, s.label, j, t.label
                        ));
                    }
                }
            }
            running_starts.push(start);
        }
    }
    // Click rate: at most CLICKS_PER_SEC mouse-downs in any 1-second window.
    // Each running stroke begins with a mouse-down (click or drag start).
    running_starts.sort_unstable();
    let k = CLICKS_PER_SEC as usize;
    for w in running_starts.windows(k + 1) {
        if w[k] - w[0] < CLICK_WINDOW_TICKS {
            return Err(format!(
                "click rate exceeded: {} mouse-downs within ticks {}..={} (max {} per second)",
                k + 1,
                w[0],
                w[k],
                CLICKS_PER_SEC
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The proof run
// ---------------------------------------------------------------------------

/// How a proof run settled.
#[derive(Clone, Debug)]
enum Outcome {
    Won {
        tick: u64,
        stars: u8,
    },
    Lost {
        tick: u64,
        reason: String,
    },
    /// The budget ran out with the goal still in progress.
    BudgetExhausted {
        tick: u64,
    },
}

/// Everything the audit records for one run.
struct ProofRecord {
    outcome: Outcome,
    /// World hash at the settle (or budget exhaustion) — determinism proof.
    hash: u64,
    /// Quota remaining per palette entry at the end.
    quota_left: Vec<i32>,
    /// Key counters sampled at the settle (goal-shaped).
    counters: String,
    /// Lowest value the KeepAlive-protected count took across evaluations
    /// (the "dip" — how close the level came to losing), and the tick it took.
    protect_dip: Option<(usize, u64)>,
    /// Per-stroke paint accounting (expected vs painted cells).
    stroke_log: Vec<String>,
    warnings: Vec<String>,
}

/// Count cells of `t` in a rect (read-only).
fn count_rect(world: &World, rect: (i32, i32, i32, i32), t: &ParticalType) -> usize {
    campaign::count_element_in_rect(world, rect, t)
}

/// Count cells of `t` anywhere (read-only).
fn count_world(world: &World, t: &ParticalType) -> usize {
    campaign::count_element(world, t)
}

/// Goal-shaped key counters for the report.
fn sample_counters(world: &World, level: &Level) -> String {
    let zone_rect = |id: &str| -> Option<(i32, i32, i32, i32)> {
        level
            .zones
            .iter()
            .find(|z| z.id == id)
            .map(|z| (z.x, z.y, z.w, z.h))
    };
    match &level.goal {
        GoalSpec::ZoneFill {
            zone,
            element,
            need,
        } => {
            let n = zone_rect(zone)
                .map(|r| count_rect(world, r, element))
                .unwrap_or(0);
            format!("{} in '{}' {}/{}", element.name(), zone, n, need)
        }
        GoalSpec::KeepAlive {
            protect, min_count, ..
        } => {
            format!(
                "{} {} (min {})",
                count_world(world, protect),
                protect.name(),
                min_count
            )
        }
        GoalSpec::Contain { element, zone, .. } => {
            let in_zone = zone_rect(zone)
                .map(|r| count_rect(world, r, element))
                .unwrap_or(0);
            let lake = count_rect(
                world,
                (
                    runs::DAM_LAKE_X,
                    runs::DAM_LAKE_Y,
                    runs::DAM_LAKE_W,
                    runs::DAM_LAKE_H,
                ),
                element,
            );
            format!(
                "{} in '{}' {} / {} held in the lake rect",
                element.name(),
                zone,
                in_zone,
                lake
            )
        }
        GoalSpec::EraseAll { element } => {
            format!("{} left {}", element.name(), count_world(world, element))
        }
        GoalSpec::GrowTo { element, need } => {
            format!(
                "{} {} / {}",
                element.name(),
                count_world(world, element),
                need
            )
        }
        GoalSpec::Transform { target, need } => {
            format!(
                "{} {} / {}",
                target.name(),
                count_world(world, target),
                need
            )
        }
    }
}

/// The protected element of a KeepAlive goal, if any (its count is tracked
/// for the dip).
fn protected_element(level: &Level) -> Option<ParticalType> {
    match &level.goal {
        GoalSpec::KeepAlive { protect, .. } => Some(protect.clone()),
        _ => None,
    }
}

/// Run one human-speed proof: load the level the way the game does, apply the
/// plan through the campaign mouse path, step at 100 Hz, evaluate every 10
/// ticks. `budget` caps the running phase.
fn run_proof(level: &Level, idx: usize, plan: &HumanPlan, budget: u64) -> ProofRecord {
    // Mirror the shell's start_level: stale on-disk chunks must not stream
    // into the level (world/chunks/ is gitignored game state).
    let _ = std::fs::remove_dir_all("world/chunks");
    let mut world = World::with_seed(0);
    let mut camp = campaign::start_campaign(&mut world, level, idx)
        .unwrap_or_else(|| panic!("level {} failed to apply", level.name));
    let (vw, vh) = layout::campaign_view_cells();
    let mut warnings = Vec::new();
    let mut stroke_log = Vec::new();

    // Mirror begin_level: the goal is evaluated once at tick 0, before any
    // placement (a trivially-settled test level would end here).
    let mut settled: Option<Outcome> = None;
    let mut protect_dip: Option<(usize, u64)> = None;
    let note_dip = |dip: &mut Option<(usize, u64)>, n: usize, tick: u64| {
        if dip.map(|(d, _)| n < d).unwrap_or(true) {
            *dip = Some((n, tick));
        }
    };
    match camp.evaluate(&world, 0, level) {
        GoalSettled::Won { stars } => settled = Some(Outcome::Won { tick: 0, stars }),
        GoalSettled::Lost => {
            settled = Some(Outcome::Lost {
                tick: 0,
                reason: camp.lose_reason.clone(),
            })
        }
        GoalSettled::InProgress => {}
    }

    // --- paused phase: place at leisure (no click-rate limit) -------------
    if settled.is_none() {
        for s in plan.strokes.iter().filter(|s| s.start.is_none()) {
            let radius = BRUSH_SIZES[s.brush];
            let mut painted_total = 0u32;
            for (x, y) in &s.cells {
                let painted = camp.paint(&mut world, &level.palette, s.palette_idx, *x, *y, radius);
                painted_total += painted;
            }
            let expected = s.cells.len() as u32;
            stroke_log.push(format!(
                "paused {} [{}]: {}/{} cells painted (quota left {})",
                s.label,
                level.palette[s.palette_idx].element.name(),
                painted_total,
                expected,
                camp.quota[s.palette_idx]
            ));
            if painted_total < expected {
                warnings.push(format!(
                    "paused stroke '{}' painted {} of {} cells (occupied cells or quota)",
                    s.label, painted_total, expected
                ));
            }
        }
    }

    // --- running phase: 100 Hz ticks, one input sample per tick -----------
    let running: Vec<&Stroke> = plan.strokes.iter().filter(|s| s.start.is_some()).collect();
    let mut tick: u64 = 0;
    if settled.is_none() {
        while tick < budget {
            // Input for this tick (the shell paints at frame start, before
            // the tick's sim update): a click paints its one cell; a drag
            // paints the cursor's path cell for this tick.
            for s in &running {
                let start = s.start.unwrap();
                let offset = tick.wrapping_sub(start);
                if offset < s.cells.len() as u64 {
                    let (x, y) = s.cells[offset as usize];
                    let radius = BRUSH_SIZES[s.brush];
                    let painted =
                        camp.paint(&mut world, &level.palette, s.palette_idx, x, y, radius);
                    if painted == 0 && offset == 0 {
                        warnings.push(format!(
                            "running stroke '{}' at tick {}: no cell painted (occupied or quota exhausted)",
                            s.label, tick
                        ));
                    }
                }
            }
            world.update_active_chunks(vw, vh);
            sim::update(&mut world);
            tick += 1;
            if tick % GOAL_EVAL_EVERY == 0 {
                // Track the KeepAlive dip before settling.
                if let Some(protect) = protected_element(level) {
                    let n = count_world(&world, &protect);
                    note_dip(&mut protect_dip, n, tick);
                }
                match camp.evaluate(&world, tick, level) {
                    GoalSettled::InProgress => {}
                    GoalSettled::Won { stars } => {
                        settled = Some(Outcome::Won { tick, stars });
                        break;
                    }
                    GoalSettled::Lost => {
                        settled = Some(Outcome::Lost {
                            tick,
                            reason: camp.lose_reason.clone(),
                        });
                        break;
                    }
                }
            }
        }
        if settled.is_none() {
            settled = Some(Outcome::BudgetExhausted { tick });
        }
    }

    let outcome = settled.unwrap();
    // Final counters + dip at the settle.
    if let Some(protect) = protected_element(level) {
        let n = count_world(&world, &protect);
        note_dip(&mut protect_dip, n, tick);
    }
    let counters = sample_counters(&world, level);

    ProofRecord {
        outcome,
        hash: world.hash_deterministic(),
        quota_left: camp.quota.clone(),
        counters,
        protect_dip,
        stroke_log,
        warnings,
    }
}

/// The level's tick budget (see the module docs for the policy).
fn budget_for(level: &Level, plan: &HumanPlan) -> u64 {
    let deadline = match &level.goal {
        GoalSpec::KeepAlive { until_tick, .. } | GoalSpec::Contain { until_tick, .. } => {
            Some(*until_tick as u64)
        }
        _ => None,
    };
    let script_horizon = match level.name.as_str() {
        "First Rain" => runs::FIRST_RAIN_MAX_TICKS as u64,
        "The Grove" => 1000,
        "Pyre" => runs::PYRE_MAX_TICKS as u64,
        "The Dam" => 800,
        "Oil Run" => runs::OIL_RUN_MAX_TICKS as u64,
        "Powder Cache" => runs::POWDER_CACHE_MAX_TICKS as u64,
        "Steam and Stone" => runs::STEAM_MAX_TICKS as u64,
        "The Oil Cache" => 700,
        "Acid Bath" => runs::ACID_MAX_TICKS as u64,
        "The Drip Garden" => runs::DRIP_GARDEN_MAX_TICKS as u64,
        "Sprouts" => runs::SPROUT_MAX_TICKS as u64,
        "Blast the Ridge" => runs::BLAST_MAX_TICKS as u64,
        _ => 1000,
    };
    let span_budget = plan.input_span() + SETTLE_SLACK;
    deadline
        .unwrap_or(0)
        .max(script_horizon)
        .max(span_budget)
        .min(HARD_TICK_CAP)
}

// ---------------------------------------------------------------------------
// The per-level human plans — the intended solutions (src/game/runs.rs)
// translated into clicks/drags at human rate.
// ---------------------------------------------------------------------------

fn palette_idx(level: &Level, element: &ParticalType) -> usize {
    level
        .palette
        .iter()
        .position(|p| &p.element == element)
        .unwrap_or_else(|| {
            panic!(
                "level '{}' has no {} in its palette",
                level.name,
                element.name()
            )
        })
}

/// The human plan for campaign level `idx` (0-based, sorted order — the same
/// index the shell, the capture tool and `levelgen` use).
fn plan_for(idx: usize, level: &Level) -> HumanPlan {
    // Each plan resolves only the palette entries it uses (a level's palette
    // is the level's real quota set — a plan may not invent elements).
    let water = || palette_idx(level, &ParticalType::Water);
    let fire = || palette_idx(level, &ParticalType::Fire);
    let rock = || palette_idx(level, &ParticalType::Rock);
    let oil = || palette_idx(level, &ParticalType::Oil);
    let acid = || palette_idx(level, &ParticalType::Acid);
    let lava = || palette_idx(level, &ParticalType::Lava);
    let gunpowder = || palette_idx(level, &ParticalType::Gunpowder);
    // Every plan uses the one-cell brush (BRUSH_SIZES[0]) — the campaign
    // default and the precise tool these solutions need.
    let b = 0usize;

    match idx {
        // L1 First Rain — the script pours 1 water/tick at (455, 50) above the
        // basin (runs::first_rain_pour_run). Human translation: hold the
        // button and sweep the pour across the basin mouth (x 440-470, inside
        // the outlet's x range) at 1 cell/tick — the same water, delivered by
        // a hand-drawn drag instead of a tick-perfect pour. Two sweeps cover
        // the 60 quota.
        0 => HumanPlan::new(vec![
            Stroke::running_drag(level, water(), b, 0, hline(50, 440, 470), "sweep 1"),
            Stroke::running_drag(level, water(), b, 35, hline(50, 440, 470), "sweep 2"),
        ]),
        // L2 The Grove — the script snuffs the four flanking fire cells at
        // tick 0 (runs::GROVE_SNUFF_SPOTS). Each threatened column carries
        // two fires flanking a centre gap ((129,7)+(131,7), (269,7)+(271,7));
        // the round-5 snuff pockets (the sand cell carved directly under each
        // fire, y 6) give a water line a second stable resting height below
        // the fires. Human translation: draw two short water lines per pair
        // while paused — a nine-cell line across the gap and both fires at the
        // fire row (y 7, x cx-4..cx+4; water rests beside the fires on the
        // y=6 sand and in the centre gap snuffs the whole line) plus a
        // seven-cell line one row above (y 8, x cx-3..cx+3; water falls to
        // the fire row, and drawn two cells low it lands in the pockets under
        // the fires). 22 of the 25 water quota. Whatever 1-2-cell slip the
        // hand adds, water rests on a cardinal neighbour of every fire of its
        // pair (the measured sweep: the old four single clicks scored 1/20
        // because a click landing 1-2 cells low painted into solid sand and
        // no water landed at all).
        1 => HumanPlan::new(vec![
            Stroke::paused_drag(level, water(), b, hline(7, 126, 134), "snuff line west"),
            Stroke::paused_drag(level, water(), b, hline(8, 127, 133), "high line west"),
            Stroke::paused_drag(level, water(), b, hline(7, 266, 274), "snuff line east"),
            Stroke::paused_drag(level, water(), b, hline(8, 267, 273), "high line east"),
        ]),
        // L3 Pyre — the script lights one fire per stack centre (runs::
        // PYRE_FIRE_POINTS, inside the stacks via spawn_at). A human can only
        // paint Fire into Air, and fire ignites wood only in a cardinal
        // neighbour — a single click on a stack top misses the stack's
        // ignition halo under the sweep's 1-2-cell placement jitter (a fire
        // never moves, so a click landing above the halo row is dead). Human
        // translation: one short line per pyre, drawn while paused — a row
        // across the stack at y 6 reaching one cell past the stack's east
        // edge (the row's wood cells cost no quota; the one air cell beside
        // the stack is the stroke's only side-halo source) then a short
        // diagonal climb — three wood cells at the drag's two-cell-per-tick
        // limit — down to the fire column at the stack centre: the halo row
        // (y 10) plus two rows above. Whatever 1-2-cell slip the hand adds,
        // every offset lands two fire cells on the stack's halo — the centre
        // column cell on the top halo row and a row cell on a side halo cell
        // — so every stack gets a doubled fire (the measured sweep: single-fire
        // offsets left a 3 % expiry roll per stack, and a seven-cell climb
        // painting seven air cells under a two-cell-high slip exhausted the
        // quota before the last pyre was lit); the four painted cells per
        // stack keep the five-line play at ~20 of the 40-fire quota (slack
        // for the 3-star rule and for the jitter's extra paint).
        2 => {
            let mut strokes = Vec::new();
            for (i, cx) in [90i32, 170, 250, 330, 410].into_iter().enumerate() {
                let mut cells: Vec<(i32, i32)> = Vec::new();
                // The row across the stack, one cell past the east edge (the
                // east-edge cell is the side-halo source; wood cells free).
                cells.extend(hline(6, cx - 5, cx + 6));
                // Diagonal climb to the column above the stack top (wood
                // cells: free; two cells per tick is the drag's limit).
                cells.push((cx + 4, 7));
                cells.push((cx + 2, 8));
                cells.push((cx, 9));
                // The fire column: halo row y 10 plus two rows above.
                cells.push((cx, 10));
                cells.push((cx, 11));
                cells.push((cx, 12));
                strokes.push(Stroke::paused_drag(
                    level,
                    fire(),
                    b,
                    cells,
                    &format!("pyre {}", i + 1),
                ));
            }
            HumanPlan::new(strokes)
        }
        // L4 The Dam — the script plugs the conduit mouth at tick 20 (runs::
        // dam_mouth_plug_run: rock fills x 150, y 4-28). Human translation:
        // the level opens paused with the lake frozen — place the whole plug
        // before pressing Space. The mouth is sealed before the first drop
        // moves; strictly earlier than the script. The mouth is a 1-cell slot,
        // so a single-column plug has zero horizontal tolerance (one cell left
        // and it lands in the lake painting nothing; one cell right and the
        // mouth stays open): the plug is drawn as one rigid serpentine over
        // x 148-152, a hand sweeping the whole plug in one motion. Any 1-2
        // cell slip still covers the slot; the lake-side columns paint nothing
        // (water cells) and cost no quota, and a slipped plug standing in the
        // lake still blocks the floor flow the leak needs.
        3 => HumanPlan::new(vec![Stroke::paused_drag(
            level,
            rock(),
            b,
            serpentine(148..=152, 4, 28),
            "plug the mouth",
        )]),
        // L5 Oil Run — the script snuffs the shaft fire at tick 0 (runs::
        // OIL_RUN_SNUFF_WEST/EAST) then pours the oil quota down the shaft
        // (runs::oil_run_snuff_and_pour_run). Human translation: snuff water
        // placed while paused; the oil quota placed as a column inside the
        // shaft while paused — on Space it all falls past the (already
        // snuffed) fire into the brazier. No running input at all: the whole
        // solution fits the placement window. The snuff is three short water
        // columns (x 105-107, y 99-103) around the fire at (106,100): water
        // extinguishes fire only in a cardinal neighbour (and from directly
        // above it), a single click has very few valid offsets under 1-2 cell
        // jitter, while a column covers the fire's row and the cells above and
        // below it across the whole jitter band. The fire's own cell paints
        // nothing (occupied), so the columns fit the 15-cell water quota.
        4 => HumanPlan::new(vec![
            Stroke::paused_drag(level, water(), b, vline(105, 99, 103), "snuff column west"),
            Stroke::paused_drag(
                level,
                water(),
                b,
                vline(106, 99, 103),
                "snuff column centre",
            ),
            Stroke::paused_drag(level, water(), b, vline(107, 99, 103), "snuff column east"),
            Stroke::paused_drag(level, oil(), b, vline(106, 200, 151), "oil column in shaft"),
        ]),
        // L6 Powder Cache — the script lights all five fuses at tick 0
        // (runs::POWDER_CACHE_FIRE_POINTS) because a slumped cache sheds cells
        // beyond the fuse reach: prompt light is the only light that burns
        // every cache. A human can only paint Fire into Air, and fire
        // detonates powder only in a cardinal neighbour — a single click above
        // a cache top misses the cache under the sweep's 1-2-cell placement
        // jitter (a fire never moves, so a click landing above the cache's top
        // halo row is dead). Human translation: the level opens paused — draw
        // one short line across each cache while paused: a row through the
        // cache stopping two cells east of the centre (gunpowder cells: the
        // paint lands on nothing, so it costs no quota) dropping a short fire
        // column at the cache centre through the top halo row (y 21) and two
        // rows above. Whatever 1-2-cell slip the hand adds, the centre column
        // cell lands on the cache's top halo and the cache detonates for sure
        // (ignition by contact is deterministic — no per-tick roll); the three
        // painted cells per cache keep the five-line play at ~15 of the 36-fire
        // quota — the measured sweep showed the old full-width climb painting
        // five air cells under a two-cell-high slip and exhausting the quota
        // before the last cache was lit. The puzzle is unchanged: five caches
        // far apart, each needs its own fire.
        5 => {
            let mut strokes = Vec::new();
            // Cache centres and half-widths (mirroring the level builder).
            let caches = [(70i32, 5i32), (160, 6), (250, 4), (340, 7), (430, 5)];
            for (i, (cx, hw)) in caches.into_iter().enumerate() {
                let mut cells: Vec<(i32, i32)> = Vec::new();
                // The row across the cache, stopping two cells east of the
                // centre (gunpowder cells: free, no paint).
                cells.extend(hline(18, cx - hw, cx + 2));
                // Short climb: the three cells above the centre column are
                // still gunpowder (free); a two-cell-high slip lifts them
                // onto the halo row instead of painting five air cells.
                cells.push((cx + 2, 19));
                cells.push((cx + 1, 19));
                cells.push((cx, 19));
                cells.push((cx, 20));
                // The fire column: halo row y 21 plus two rows above.
                cells.push((cx, 21));
                cells.push((cx, 22));
                cells.push((cx, 23));
                strokes.push(Stroke::paused_drag(
                    level,
                    fire(),
                    b,
                    cells,
                    &format!("cache {}", i + 1),
                ));
            }
            HumanPlan::new(strokes)
        }
        // L7 Steam and Stone — the script pours the water quota across the
        // mixing band one cell per tick (runs::steam_and_stone_two_pour_run:
        // x 222-278 at y 35, ticks 0..60), then the lava quota one cell per
        // tick. Human translation: the same cadence as hand-drawn drags — a
        // 1-cell/tick drag delivers exactly one cell per tick (400 px/s, a
        // brisk controlled stroke): water band dragged at ticks 0-59 (it falls
        // into the basin and pools), lava band dragged from tick 65 once the
        // pool is established — every lava cell landing on water cools to
        // rock. A paused water sheet pools too narrowly for the lava to find
        // (measured: 17/30 rock); the script's staggered pour is the dynamics
        // the level was balanced around. The water band is drawn wider than
        // the lava band (x 214-289 vs x 222-281, 76 of the 90-cell water
        // quota): the pool it forms then spans the lava band's whole 1-2 cell
        // slip range, so every jittered lava cell still lands on water (a
        // band-matched pool leaves the lava's edge columns off-film and only
        // 24-29 of the 30 rock form — measured). The wider band delivers over
        // ticks 0-75, so the lava pour starts at tick 80, after it.
        6 => HumanPlan::new(vec![
            Stroke::running_drag(level, water(), b, 0, hline(35, 214, 289), "water band"),
            Stroke::running_drag(level, lava(), b, 80, hline(35, 222, 281), "lava band"),
        ]),
        // L8 The Oil Cache — the script places the rock berm on the step-9
        // tread at tick 20 (runs::OIL_CACHE_BERM_*: x 57, y 112-141) while the
        // cascade is still on the upper treads. Human translation: the level
        // opens paused with the cascade frozen — build the whole berm before
        // pressing Space. Strictly earlier than the script's tick-20 placement.
        // The berm is two columns wide, drawn as one rigid serpentine: a
        // single-column berm leaks the cascade when the hand slips a cell
        // sideways (measured: the oil drops below the 450 minimum), while a
        // rigid two-column berm holds its thickness under 1-2 cell jitter.
        // The tread cells under the berm's foot paint nothing (already rock),
        // so it fits the 60-cell rock quota.
        7 => HumanPlan::new(vec![Stroke::paused_drag(
            level,
            rock(),
            b,
            serpentine(57..=58, 112, 141),
            "the berm",
        )]),
        // L9 Acid Bath — the script pours acid above gate A until the reservoir
        // spills into the gap (runs::acid_bath_two_gate_run; the playtest wins
        // with gate A alone: 255 acid, gate B never touched). Human
        // translation: fill the air above gate A (x 331-334, y 191-236 — the
        // clickable ceiling) with acid while paused; on Space the acid rains
        // onto the gate, dissolves it through, and the reservoir washes down
        // into the cistern. The fill is drawn as one rigid serpentine over
        // x 328-336: the water only passes where EVERY gate column (x 331-334)
        // is dissolved through — four independently jittered columns overlap or
        // drift off the gate and an undissolved column dams the spill even with
        // acid to spare. One rigid stroke keeps all four columns covered for
        // any 1-2 cell slip; the acid quota (450) covers the 414-cell band.
        8 => HumanPlan::new(vec![Stroke::paused_drag(
            level,
            acid(),
            b,
            serpentine(331..=336, 191, 236),
            "acid fill",
        )]),
        // L10 The Drip Garden — the script pours 30 water/tick sweeping the
        // terrace band at y 58 until the 300 quota lands (runs::
        // drip_garden_water_run: the sweep covers x 40-339, the west ten
        // terraces). Human translation: place the whole 300-cell pour band
        // while paused (one 300-cell horizontal drag at y 58); on Space the
        // water falls onto the beds at once — every wet bed starts growing
        // from the first landing, with no click-rate limit during placement.
        9 => HumanPlan::new(vec![Stroke::paused_drag(
            level,
            water(),
            b,
            hline(58, 40, 339),
            "the pour band",
        )]),
        // L11 Sprouts — same terrace geometry as L10, no acid: the script
        // pours 6 water/tick across the band (runs::sprouts_water_run). Human
        // translation: the whole 300-cell band placed while paused; on Space
        // the water lands on the seed beds and every watered seed sprouts.
        // GrowTo has no deadline — growth time is free.
        10 => HumanPlan::new(vec![Stroke::paused_drag(
            level,
            water(),
            b,
            hline(58, 40, 339),
            "the seed band",
        )]),
        // L12 Blast the Ridge — the script packs a gunpowder charge against
        // the ridge's dry base at tick 10 and fires it at tick 15 (runs::
        // blast_the_ridge_charge_run: x 249-253, y 16-19; fire at (254, 18)).
        // Human translation: pack the charge while paused (four 5-cell
        // horizontal drags) and lay the fuse against it while paused — on
        // Space the fuse lights immediately (tick-0 prompt light, like L6) and
        // the blast opens the breach. Two tolerance tweaks for the 1-2 cell
        // placement jitter: the charge rows and the fuse sit two cells higher
        // than the board's floor top (y 15), so a slipped row or fuse no
        // longer paints into solid rock (it falls the two cells onto the
        // floor when the clock starts — the charge lands against the ridge
        // base either way); and the fuse is a 2x2 fire block on the charge's
        // dry-side face (the full fire quota) — fire ignites gunpowder only
        // in a cardinal neighbour, and a block two columns wide meets the
        // charge's right edge wherever the rows slipped.
        11 => {
            let mut strokes = Vec::new();
            for y in 18..=21 {
                strokes.push(Stroke::paused_drag(
                    level,
                    gunpowder(),
                    b,
                    hline(y, 249, 253),
                    &format!("charge row y{}", y),
                ));
            }
            // The fuse is a 2x2 fire block on the charge's dry-side face
            // (the full fire quota): fire ignites gunpowder only in a
            // cardinal neighbour, and a block two columns wide meets the
            // charge's right edge wherever the rows slipped (the block, the
            // column it stands on, and the column beside it all touch).
            strokes.push(Stroke::paused_drag(
                level,
                fire(),
                b,
                vec![(254, 17), (255, 17), (255, 18), (254, 18)],
                "the fuse",
            ));
            HumanPlan::new(strokes)
        }
        _ => panic!("no human plan for level index {}", idx),
    }
}

// ---------------------------------------------------------------------------
// The audit
// ---------------------------------------------------------------------------

fn format_outcome(rec: &ProofRecord) -> String {
    match &rec.outcome {
        Outcome::Won { tick, stars } => format!("PASS  won@{} ({} stars)", tick, stars),
        Outcome::Lost { tick, reason } => format!("FAIL  lost@{} — {}", tick, reason),
        Outcome::BudgetExhausted { tick } => {
            format!("FAIL  budget exhausted@{} — goal unsettled", tick)
        }
    }
}

fn audit_level(idx: usize, level: &Level, determinism: bool) -> bool {
    let plan = plan_for(idx, level);
    if let Err(e) = validate_plan(&plan, level) {
        println!(
            "L{:2} {:<18} FAIL  plan invalid: {}",
            idx + 1,
            level.name,
            e
        );
        return false;
    }
    let budget = budget_for(level, &plan);
    let rec = run_proof(level, idx, &plan, budget);
    let passed = matches!(rec.outcome, Outcome::Won { .. });

    println!(
        "L{:2} {:<18} {}  budget {}  quota left {:?}  {}",
        idx + 1,
        level.name,
        format_outcome(&rec),
        budget,
        rec.quota_left,
        rec.counters
    );
    if let Some((dip, dip_tick)) = rec.protect_dip {
        println!("     protect dip: {} @ tick {}", dip, dip_tick);
    }
    println!("     hash {:016x}", rec.hash);
    for line in &rec.stroke_log {
        println!("     {}", line);
    }
    for w in &rec.warnings {
        println!("     warning: {}", w);
    }

    if !determinism {
        return passed;
    }
    // Determinism: the same plan + seed must settle to the same world hash.
    let rec2 = run_proof(level, idx, &plan, budget);
    let same = rec2.hash == rec.hash
        && format_outcome(&rec2) == format_outcome(&rec)
        && rec2.quota_left == rec.quota_left;
    if same {
        println!("     determinism: OK (2 runs, identical hash + outcome)");
    } else {
        println!(
            "     determinism: FAIL — run 2: {} hash {:016x}",
            format_outcome(&rec2),
            rec2.hash
        );
    }
    passed && same
}

// ---------------------------------------------------------------------------
// The robustness sweep — seeded jitter variations around each human plan
// ---------------------------------------------------------------------------

/// Default number of seeded variations per level in the robustness sweep.
const SWEEP_VARIATIONS: usize = 20;
/// Base seed of the sweep's jitter streams. Fixed, so a sweep on the same
/// tree + level data produces the exact same variations — the wins/losses
/// are reproducible measurements, not a one-off sample. (The digits spell
/// "POWDER" in ASCII.)
const SWEEP_SEED: u64 = 0x504F_5744_4552;
/// A variation's running-phase clicks start up to half a second late: the
/// uniform per-variation delay, in ticks (50 at 100 Hz).
const SWEEP_MAX_CLICK_DELAY: u64 = 50;
/// A variation's placements move by up to this many cells (Chebyshev) from
/// the base plan.
const SWEEP_MAX_OFFSET: i32 = 2;
/// The sweep flags a level fragile below this many wins out of
/// [`SWEEP_VARIATIONS`] (the manager's 18-of-20 threshold).
const SWEEP_FRAGILE_WINS: usize = 18;

/// The per-(level, variation) jitter stream seed — injective in both
/// arguments (variations stay under 1000), so no two variations of a level
/// ever share a jitter stream.
fn sweep_seed(base: u64, idx: usize, variation: usize) -> u64 {
    base + (idx as u64) * 1000 + variation as u64
}

/// One variation's jitter: a per-stroke placement translation plus the
/// uniform running-click delay.
#[derive(Clone, Debug, PartialEq)]
struct Jitter {
    /// Per-stroke (dx, dy) translation of every painted cell. (0, 0) only
    /// for a stroke pinned against every clickable bound — no non-zero
    /// translation of it fits (reported, never silent).
    offsets: Vec<(i32, i32)>,
    /// Ticks every running stroke starts later: 0..=SWEEP_MAX_CLICK_DELAY.
    click_delay: u64,
}

/// The (dx, dy) window that keeps every painted cell of `cells` inside the
/// clickable bounds `(x0, x1) x (y0, y1)`, clipped to the ±[`SWEEP_MAX_OFFSET`]
/// move spec. Always non-empty for a valid base stroke (the base cells
/// themselves are inside the bounds).
fn offset_window(cells: &[(i32, i32)], bounds: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let (x0, y0, x1, y1) = bounds;
    let min_x = cells.iter().map(|c| c.0).min().unwrap();
    let max_x = cells.iter().map(|c| c.0).max().unwrap();
    let min_y = cells.iter().map(|c| c.1).min().unwrap();
    let max_y = cells.iter().map(|c| c.1).max().unwrap();
    (
        (x0 - min_x).max(-SWEEP_MAX_OFFSET),
        ((x1 - 1) - max_x).min(SWEEP_MAX_OFFSET),
        (y0 - min_y).max(-SWEEP_MAX_OFFSET),
        (y1 - max_y).min(SWEEP_MAX_OFFSET),
    )
}

/// Sample one variation's jitter for `plan`: every stroke translated by one
/// or two cells (Chebyshev) as far as the clickable bounds allow, and every
/// running start delayed uniformly by 0..=`SWEEP_MAX_CLICK_DELAY` ticks.
/// Reproducible: the same (base, idx, variation) always yields the same
/// jitter.
fn jitter_for(plan: &HumanPlan, level: &Level, base: u64, idx: usize, variation: usize) -> Jitter {
    let mut rng = ChaCha8Rng::seed_from_u64(sweep_seed(base, idx, variation));
    let bounds = paintable_bounds(level);
    let mut offsets = Vec::with_capacity(plan.strokes.len());
    for s in &plan.strokes {
        let (dx_lo, dx_hi, dy_lo, dy_hi) = offset_window(&s.cells, bounds);
        // Resample until the stroke actually moves — a zero move is not a
        // variation. The deterministic fallback below guarantees a move
        // whenever any translation in the window exists.
        let mut tries = 0;
        let mut off = (0, 0);
        while off == (0, 0) && tries < 16 {
            let dx = if dx_hi > dx_lo {
                rng.random_range(dx_lo..=dx_hi)
            } else {
                dx_lo
            };
            let dy = if dy_hi > dy_lo {
                rng.random_range(dy_lo..=dy_hi)
            } else {
                dy_lo
            };
            off = (dx, dy);
            tries += 1;
        }
        if off == (0, 0) {
            // First non-zero translation in the window (a pinned stroke —
            // window is the single point (0, 0) — stays put).
            'find: for dx in dx_lo..=dx_hi {
                for dy in dy_lo..=dy_hi {
                    if (dx, dy) != (0, 0) {
                        off = (dx, dy);
                        break 'find;
                    }
                }
            }
        }
        offsets.push(off);
    }
    let click_delay = rng.random_range(0..=SWEEP_MAX_CLICK_DELAY);
    Jitter {
        offsets,
        click_delay,
    }
}

/// Apply one jitter to a plan: translate every stroke's painted cells and
/// shift every running start by the variation's click delay. The base plan
/// is untouched; the result is a fresh, still human-speed-valid plan (a
/// translated path keeps its shape; a uniform delay keeps spacing and order).
fn jitter_plan(plan: &HumanPlan, jitter: &Jitter) -> HumanPlan {
    let strokes = plan
        .strokes
        .iter()
        .zip(&jitter.offsets)
        .map(|(s, &(dx, dy))| Stroke {
            palette_idx: s.palette_idx,
            brush: s.brush,
            cells: s.cells.iter().map(|(x, y)| (x + dx, y + dy)).collect(),
            start: s.start.map(|t| t + jitter.click_delay),
            label: s.label.clone(),
        })
        .collect();
    HumanPlan::new(strokes)
}

/// One variation's sweep record.
struct VariationRecord {
    variation: usize,
    seed: u64,
    jitter: Jitter,
    won: bool,
    /// Human-readable settle: `won@tick (stars)`, `lost@tick — reason`, or
    /// `budget exhausted@tick`.
    outcome: String,
    win_tick: Option<u64>,
    counters: String,
    quota_left: Vec<i32>,
    warnings: Vec<String>,
}

/// The sweep result for one level.
struct LevelSweep {
    idx: usize,
    name: String,
    results: Vec<VariationRecord>,
    elapsed: std::time::Duration,
}

impl LevelSweep {
    fn wins(&self) -> usize {
        self.results.iter().filter(|r| r.won).count()
    }
    fn win_ticks(&self) -> Vec<u64> {
        let mut v: Vec<u64> = self.results.iter().filter_map(|r| r.win_tick).collect();
        v.sort_unstable();
        v
    }
}

/// Run the full variation sweep for one level: [`variations`] seeded jitter
/// plans, each through the same [`run_proof`] path as the audit (stopped at
/// its win or loss, budget-capped — the budget follows the jittered plan's
/// own input span, so a late-starting plan is not failed for its delay).
fn run_sweep_for_level(idx: usize, level: &Level, variations: usize, base: u64) -> LevelSweep {
    let start = Instant::now();
    let base_plan = plan_for(idx, level);
    if let Err(e) = validate_plan(&base_plan, level) {
        panic!("level {} base plan invalid: {}", level.name, e);
    }
    let mut results = Vec::with_capacity(variations);
    for v in 0..variations {
        let jitter = jitter_for(&base_plan, level, base, idx, v);
        let plan = jitter_plan(&base_plan, &jitter);
        // Jitter is constructed to stay inside the human-speed constraints;
        // a violation here would be a harness bug, not level fragility.
        if let Err(e) = validate_plan(&plan, level) {
            panic!(
                "level {} variation {}: jittered plan invalid: {}",
                level.name, v, e
            );
        }
        let budget = budget_for(level, &plan);
        let rec = run_proof(level, idx, &plan, budget);
        let (won, outcome, win_tick) = match &rec.outcome {
            Outcome::Won { tick, stars } => {
                (true, format!("won@{} ({} stars)", tick, stars), Some(*tick))
            }
            Outcome::Lost { tick, reason } => (false, format!("lost@{} — {}", tick, reason), None),
            Outcome::BudgetExhausted { tick } => {
                (false, format!("budget exhausted@{}", tick), None)
            }
        };
        results.push(VariationRecord {
            variation: v,
            seed: sweep_seed(base, idx, v),
            jitter,
            won,
            outcome,
            win_tick,
            counters: rec.counters,
            quota_left: rec.quota_left,
            warnings: rec.warnings,
        });
    }
    LevelSweep {
        idx,
        name: level.name.clone(),
        results,
        elapsed: start.elapsed(),
    }
}

fn median(v: &[u64]) -> u64 {
    match v.len() {
        0 => 0,
        n => v[n / 2],
    }
}

/// Run the robustness sweep over the campaign (or one level with `only`)
/// and print the wins-per-level table. A measurement, not an audit: always
/// exits 0.
fn run_sweep(levels: &[Level], variations: usize, base: u64, only: Option<usize>) {
    let total_start = Instant::now();
    println!(
        "robustness sweep — {} seeded variations per level: every stroke's placements moved 1-{} cells, running clicks up to {} ticks ({} ms) late",
        variations,
        SWEEP_MAX_OFFSET,
        SWEEP_MAX_CLICK_DELAY,
        SWEEP_MAX_CLICK_DELAY * 1000 / TICK_HZ
    );
    println!(
        "jitter base seed {:#018x} — same tree + levels give the same variations; fragile = under {} of {} wins",
        base,
        SWEEP_FRAGILE_WINS,
        variations
    );
    let range: Vec<usize> = match only {
        Some(n) => vec![n],
        None => (0..levels.len()).collect(),
    };
    let mut runs = 0usize;
    let mut fragile: Vec<usize> = Vec::new();
    for idx in range {
        let Some(level) = levels.get(idx) else {
            eprintln!("level index {} out of range ({} levels)", idx, levels.len());
            std::process::exit(2);
        };
        let sweep = run_sweep_for_level(idx, level, variations, base);
        let wins = sweep.wins();
        runs += sweep.results.len();
        let ticks = sweep.win_ticks();
        let tick_col = if ticks.is_empty() {
            String::from("-")
        } else {
            format!(
                "win ticks med {} ({}-{})",
                median(&ticks),
                ticks[0],
                ticks[ticks.len() - 1]
            )
        };
        let flag = if wins < SWEEP_FRAGILE_WINS {
            fragile.push(idx);
            "  FRAGILE"
        } else {
            ""
        };
        println!(
            "L{:2} {:<18} {:2}/{} wins{}   {}   {:.1} s",
            sweep.idx + 1,
            sweep.name,
            wins,
            variations,
            flag,
            tick_col,
            sweep.elapsed.as_secs_f64()
        );
        if wins < SWEEP_FRAGILE_WINS {
            println!("     missed variations:");
            for r in sweep.results.iter().filter(|r| !r.won) {
                println!(
                    "       v{:2} seed {:#018x} delay {}t offsets {:?}: {}",
                    r.variation, r.seed, r.jitter.click_delay, r.jitter.offsets, r.outcome
                );
                println!(
                    "          counters: {}  quota left {:?}",
                    r.counters, r.quota_left
                );
                for w in &r.warnings {
                    println!("          warning: {}", w);
                }
            }
        }
    }
    let total = total_start.elapsed();
    println!(
        "\nsweep complete — {} runs in {:.1} s wall clock ({:.2} s/run average)",
        runs,
        total.as_secs_f64(),
        total.as_secs_f64() / runs.max(1) as f64
    );
    if fragile.is_empty() {
        println!(
            "every level won at least {} of {} variations",
            SWEEP_FRAGILE_WINS, variations
        );
    } else {
        println!(
            "fragile levels (under {} of {}): {}",
            SWEEP_FRAGILE_WINS,
            variations,
            fragile
                .iter()
                .map(|i| format!("L{} {}", i + 1, levels[*i].name))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}

fn dump_level(level: &Level) {
    // ASCII board: rows printed top (high y) to bottom (y 0), 2 chars per
    // cell column group for readability. Plan-authoring aid only.
    let (w, h) = level.size;
    let sym = |t: &ParticalType| -> char {
        match t {
            ParticalType::Air => '.',
            ParticalType::Sand => ',',
            ParticalType::Rock => '#',
            ParticalType::Water => '~',
            ParticalType::Wood => 'W',
            ParticalType::Fire => 'F',
            ParticalType::Smoke => 'S',
            ParticalType::Oil => 'o',
            ParticalType::Gunpowder => 'g',
            ParticalType::Lava => 'L',
            ParticalType::Acid => 'A',
            ParticalType::Plant => 'P',
        }
    };
    println!("{} ({}x{}, seed {})", level.name, w, h, level.seed);
    let _ = std::fs::remove_dir_all("world/chunks");
    let mut world = World::with_seed(0);
    campaign::start_campaign(&mut world, level, 0).expect("level applies");
    for y in (0..h as i32).rev().step_by(2) {
        let mut row = String::new();
        for x in 0..w as i32 {
            let t = world.get_at(x, y).map(|p| p.partical_type.clone());
            row.push(match t {
                Some(t) => sym(&t),
                None => '?',
            });
        }
        println!("{:4} {}", y, row);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut only: Option<usize> = None;
    let mut list = false;
    let mut dump: Option<usize> = None;
    let mut no_determinism = false;
    let mut sweep = false;
    let mut variations = SWEEP_VARIATIONS;
    let mut sweep_base = SWEEP_SEED;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--level" => {
                only = Some(args[i + 1].parse().expect("--level needs an index"));
                i += 1;
            }
            "--list-levels" => list = true,
            "--dump-level" => {
                dump = Some(args[i + 1].parse().expect("--dump-level needs an index"));
                i += 1;
            }
            "--no-determinism" => no_determinism = true,
            "--sweep" => sweep = true,
            "--variations" => {
                variations = args[i + 1].parse().expect("--variations needs a count");
                i += 1;
            }
            "--sweep-seed" => {
                sweep_base = args[i + 1].parse().expect("--sweep-seed needs a number");
                i += 1;
            }
            other => {
                eprintln!("unknown argument: {}", other);
                std::process::exit(2);
            }
        }
        i += 1;
    }

    let (levels, skipped) = campaign::load_campaign();
    if skipped > 0 {
        eprintln!("warning: {} level file(s) skipped", skipped);
    }
    if levels.is_empty() {
        eprintln!("no levels loaded — run from the repository root");
        std::process::exit(2);
    }

    if list {
        for (i, l) in levels.iter().enumerate() {
            println!("{:2}  {} — {}", i, l.name, l.objective());
        }
        return;
    }
    if let Some(d) = dump {
        if let Some(l) = levels.get(d) {
            dump_level(l);
        } else {
            eprintln!("level index {} out of range", d);
            std::process::exit(2);
        }
        return;
    }

    if sweep {
        run_sweep(&levels, variations, sweep_base, only);
        return;
    }

    println!(
        "human-speed proof — {} levels, {} clicks/s cap, drag <= {} cells/tick, 100 Hz ticks, eval every {} ticks",
        levels.len(),
        CLICKS_PER_SEC,
        HUMAN_DRAG_STEP,
        GOAL_EVAL_EVERY
    );
    let mut all_passed = true;
    let range: Vec<usize> = match only {
        Some(n) => vec![n],
        None => (0..levels.len()).collect(),
    };
    for idx in range {
        let Some(level) = levels.get(idx) else {
            eprintln!("level index {} out of range ({} levels)", idx, levels.len());
            std::process::exit(2);
        };
        if !audit_level(idx, level, !no_determinism) {
            all_passed = false;
        }
    }
    println!(
        "\n{}",
        if all_passed {
            "ALL LEVELS PROVEN WINNABLE AT HUMAN SPEED"
        } else {
            "AUDIT COMPLETE — see FAIL lines above"
        }
    );
    if !all_passed {
        std::process::exit(1);
    }
}

// ---------------------------------------------------------------------------
// Tests — the harness mechanics (the 12-level audit itself runs via the
// binary; these pin the constraints and the end-to-end path on a synthetic
// level so the suite stays fast).
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use powder::chunk::Chunk;
    use powder::game::campaign::Campaign;
    use powder::game::goals::{GoalSpec, StarThresholds, Zone};
    use powder::game::levels::{PaletteEntry, Terrain};

    /// 64×32 synthetic level: rock floor, a walled basin (walls x 39 / x 49,
    /// rows y 1-8) holding the outlet zone, ZoneFill water 2, water quota 10 —
    /// small and fast for the mechanics tests. The walls matter: on a flat
    /// floor a two-cell pour spreads out of the zone (water sheets), exactly
    /// as the real levels' basins/cisterns contain theirs.
    fn test_level() -> Level {
        // Rows y 1-8: Air x 0-38, Rock x 39 (wall), Air x 40-48 (basin),
        // Rock x 49 (wall), Air x 50-63 — 39+1+9+1+14 = 64 cells per row.
        let basin_row = vec![
            (ParticalType::Air, 39),
            (ParticalType::Rock, 1),
            (ParticalType::Air, 9),
            (ParticalType::Rock, 1),
            (ParticalType::Air, 14),
        ];
        let mut terrain_runs = vec![(ParticalType::Rock, 64)]; // floor row y 0
        for _ in 1..=8 {
            terrain_runs.extend_from_slice(&basin_row);
        }
        terrain_runs.push((ParticalType::Air, 64 * 23)); // rows y 9-31
        Level {
            name: "Proof Test".into(),
            chapter: 1,
            size: (64, 32),
            seed: 4242,
            terrain: Terrain::Rle(terrain_runs),
            zones: vec![Zone {
                id: "outlet".into(),
                x: 40,
                y: 1,
                w: 9,
                h: 8,
                label: None,
            }],
            goal: GoalSpec::ZoneFill {
                zone: "outlet".into(),
                element: ParticalType::Water,
                need: 2,
            },
            goal_sentence: None,
            palette: vec![PaletteEntry {
                element: ParticalType::Water,
                quota: 10,
            }],
            par_ticks: 300,
            stars: StarThresholds {
                one: 600,
                two: 450,
                three: 300,
            },
            survival_stars: None,
        }
    }

    #[test]
    fn brush_vocabulary_is_the_games_wheel_cycle() {
        // The harness paints with the shell's real brush radii — one source.
        assert_eq!(BRUSH_SIZES, [1, 4, 8, 12, 20]);
    }

    #[test]
    fn drag_paths_must_be_hand_drawable() {
        let level = test_level();
        // A 1-cell/tick path: hand-drawable.
        let ok = HumanPlan::new(vec![Stroke::paused_drag(
            &level,
            0,
            0,
            hline(5, 10, 20),
            "slow drag",
        )]);
        assert!(validate_plan(&ok, &level).is_ok());
        // A 2-cell/tick path: at the bound, still allowed.
        let two_step: Vec<(i32, i32)> = (0..10).map(|i| (10 + i * 2, 5)).collect();
        let ok2 = HumanPlan::new(vec![Stroke::paused_drag(
            &level,
            0,
            0,
            two_step,
            "fast drag",
        )]);
        assert!(validate_plan(&ok2, &level).is_ok());
        // A 5-cell jump: rejected — an instant jump is not a drawn path.
        let jump = vec![(10, 5), (15, 5)];
        let bad = HumanPlan::new(vec![Stroke::paused_drag(&level, 0, 0, jump, "teleport")]);
        let err = validate_plan(&bad, &level).unwrap_err();
        assert!(err.contains("faster than a hand can draw"), "{}", err);
    }

    #[test]
    fn running_clicks_are_limited_to_four_per_second() {
        let level = test_level();
        let click = |t: u64| Stroke::running_click(&level, 0, 0, t, (10, 5), "click");
        // Four clicks spaced 25 ticks: exactly 4 per second — allowed.
        let ok = HumanPlan::new(vec![click(0), click(25), click(50), click(75)]);
        assert!(validate_plan(&ok, &level).is_ok());
        // A fifth click at tick 100: the window [0, 99] still holds 4 — allowed.
        let ok2 = HumanPlan::new(vec![click(0), click(25), click(50), click(75), click(100)]);
        assert!(validate_plan(&ok2, &level).is_ok());
        // A burst of five clicks inside one second: rejected.
        let bad = HumanPlan::new(vec![click(0), click(10), click(20), click(30), click(40)]);
        let err = validate_plan(&bad, &level).unwrap_err();
        assert!(err.contains("click rate exceeded"), "{}", err);
        // A drag start counts as a mouse-down too.
        let bad2 = HumanPlan::new(vec![
            click(0),
            click(10),
            click(20),
            click(30),
            Stroke::running_drag(&level, 0, 0, 35, hline(5, 10, 12), "drag"),
        ]);
        assert!(validate_plan(&bad2, &level).is_err());
    }

    #[test]
    fn paint_targets_must_lie_in_the_clickable_viewport() {
        let level = test_level();
        // The campaign viewport is 500x236 with the palette-bar band reserved:
        // world rows 1..=236 are clickable, row 0 and the bar band are not.
        // (The test level is 64x32, so rows 1..=32 are its clickable span.)
        let bad_low = HumanPlan::new(vec![Stroke::click(&level, 0, 0, (10, 0), "row 0")]);
        assert!(validate_plan(&bad_low, &level).is_err());
        let bad_high = HumanPlan::new(vec![Stroke::click(&level, 0, 0, (10, 33), "over the top")]);
        assert!(validate_plan(&bad_high, &level).is_err());
        let bad_x = HumanPlan::new(vec![Stroke::click(&level, 0, 0, (64, 5), "off the level")]);
        assert!(validate_plan(&bad_x, &level).is_err());
        let ok = HumanPlan::new(vec![Stroke::click(&level, 0, 0, (10, 32), "top row")]);
        assert!(validate_plan(&ok, &level).is_ok());
    }

    #[test]
    fn paused_placement_then_space_wins_at_human_speed() {
        // End-to-end: the placement window (paused, unlimited clicks) fills
        // the zone through the campaign mouse path; Space starts the 100 Hz
        // clock; the goal settles Won; the run is deterministic.
        let level = test_level();
        let plan = HumanPlan::new(vec![Stroke::paused_drag(
            &level,
            0,
            0,
            hline(2, 43, 44),
            "two drops over the outlet",
        )]);
        validate_plan(&plan, &level).unwrap();
        let budget = budget_for(&level, &plan);
        let rec = run_proof(&level, 0, &plan, budget);
        assert!(
            matches!(rec.outcome, Outcome::Won { .. }),
            "expected a win, got {:?}",
            rec.outcome
        );
        // The two water cells were painted through the quota path.
        assert_eq!(rec.quota_left, vec![8]);
        // Determinism: a second run settles to the same hash and outcome.
        let rec2 = run_proof(&level, 0, &plan, budget);
        assert_eq!(rec.hash, rec2.hash);
        assert_eq!(format_outcome(&rec), format_outcome(&rec2));
    }

    #[test]
    fn erase_removes_fire_and_refunds_nothing_outside_the_palette() {
        // Audit flag behind L2: right-click erase is a mouse action the
        // campaign provides, and erase_circle clears *any* non-Air cell —
        // Fire included. Erasing a fire while paused deletes it with no tick
        // run (the sim is frozen), so the ignition race never starts. That is
        // a way around puzzles built on fire — recorded as a mechanic fact,
        // deliberately NOT used as any level's proof plan.
        let level = test_level();
        let mut world = World::with_seed(0);
        world.chunks.insert((0, 0), Chunk::new_empty());
        world.spawn_at(10, 10, ParticalType::Fire);
        let mut camp = Campaign::new(0, &level);
        // Fire is not in the test palette (water only): erased, no refund.
        let erased = camp.erase(&mut world, &level.palette, 10, 10, 1);
        assert_eq!(erased, vec![ParticalType::Fire]);
        assert_eq!(
            world.get_at(10, 10).unwrap().partical_type,
            ParticalType::Air
        );
        assert_eq!(camp.quota, vec![10]);
    }

    #[test]
    fn quota_blocks_overpainting_and_is_reported() {
        // A stroke asking for more cells than the quota allows is truncated by
        // the campaign paint path (budget = remaining quota) and reported.
        let level = test_level();
        let cells: Vec<(i32, i32)> = (0..20).map(|i| (10 + i, 5)).collect();
        let plan = HumanPlan::new(vec![Stroke::paused_drag(&level, 0, 0, cells, "over quota")]);
        validate_plan(&plan, &level).unwrap();
        let rec = run_proof(&level, 0, &plan, budget_for(&level, &plan));
        assert_eq!(rec.quota_left, vec![0]);
        assert!(
            rec.warnings.iter().any(|w| w.contains("painted 10 of 20")),
            "{:?}",
            rec.warnings
        );
    }

    // ------------------------------------------------------------------
    // The robustness sweep — jitter mechanics
    // ------------------------------------------------------------------

    #[test]
    fn sweep_jitter_stays_human_speed_valid_on_every_level() {
        // Every seeded variation of every shipped level must remain a valid
        // human plan: placements inside the clickable bounds (moved 1-2
        // cells unless the stroke is pinned against every bound), delays
        // within half a second, drag paths still hand-drawable, click rate
        // still respected.
        let (levels, skipped) = campaign::load_campaign();
        assert_eq!(skipped, 0, "shipped levels must all load");
        for (idx, level) in levels.iter().enumerate() {
            let plan = plan_for(idx, level);
            let bounds = paintable_bounds(level);
            for v in 0..SWEEP_VARIATIONS {
                let jitter = jitter_for(&plan, level, SWEEP_SEED, idx, v);
                assert!(
                    jitter.click_delay <= SWEEP_MAX_CLICK_DELAY,
                    "level {} variation {}: delay {} exceeds the half-second cap",
                    level.name,
                    v,
                    jitter.click_delay
                );
                assert_eq!(jitter.offsets.len(), plan.strokes.len());
                for (s, &off) in plan.strokes.iter().zip(&jitter.offsets) {
                    let (dx_lo, dx_hi, dy_lo, dy_hi) = offset_window(&s.cells, bounds);
                    assert!(
                        dx_lo <= off.0 && off.0 <= dx_hi && dy_lo <= off.1 && off.1 <= dy_hi,
                        "level {} variation {}: stroke {} offset {:?} outside its window",
                        level.name,
                        v,
                        s.label,
                        off
                    );
                    // The window always contains (0, 0) (base cells are
                    // clickable), so a single-point window can only be (0, 0)
                    // — a pinned stroke — and every other stroke must move.
                    let pinned = dx_lo == dx_hi && dy_lo == dy_hi;
                    if pinned {
                        assert_eq!(off, (0, 0), "pinned stroke {} must stay put", s.label);
                    } else {
                        assert_ne!(off, (0, 0), "stroke {} must actually move", s.label);
                    }
                }
                let jp = jitter_plan(&plan, &jitter);
                validate_plan(&jp, level).unwrap_or_else(|e| {
                    panic!(
                        "level {} variation {}: jittered plan invalid: {}",
                        level.name, v, e
                    )
                });
            }
        }
    }

    #[test]
    fn sweep_jitter_is_reproducible_and_differs_between_variations() {
        let (levels, _) = campaign::load_campaign();
        let level = &levels[0];
        let plan = plan_for(0, level);
        let a = jitter_for(&plan, level, SWEEP_SEED, 0, 3);
        let b = jitter_for(&plan, level, SWEEP_SEED, 0, 3);
        assert_eq!(
            a, b,
            "the same (base, level, variation) must draw the same jitter"
        );
        // A different seed base re-draws everything (the sweep is seedable).
        let other = jitter_for(&plan, level, SWEEP_SEED + 1, 0, 3);
        assert_ne!(a, other, "a different base seed must re-draw the jitter");
        // Consecutive variations draw different jitter (offsets or delay).
        let mut distinct = 1;
        for v in 1..SWEEP_VARIATIONS {
            if jitter_for(&plan, level, SWEEP_SEED, 0, v) != a {
                distinct += 1;
            }
        }
        assert!(
            distinct >= SWEEP_VARIATIONS - 2,
            "variations must draw different jitter ({} distinct of {})",
            distinct,
            SWEEP_VARIATIONS
        );
    }

    #[test]
    fn sweep_runs_end_to_end_and_settles_reproducibly() {
        // Two variations of the fastest campaign level (L12 Blast the Ridge),
        // run twice: the seeded sweep must settle identically every time —
        // the wins-per-level table is a reproducible measurement.
        let (levels, _) = campaign::load_campaign();
        let idx = levels.len() - 1;
        let level = &levels[idx];
        let s1 = run_sweep_for_level(idx, level, 2, SWEEP_SEED);
        let s2 = run_sweep_for_level(idx, level, 2, SWEEP_SEED);
        assert_eq!(s1.results.len(), 2);
        for (a, b) in s1.results.iter().zip(&s2.results) {
            assert_eq!(a.seed, b.seed);
            assert_eq!(a.jitter, b.jitter);
            assert_eq!(a.won, b.won);
            assert_eq!(a.outcome, b.outcome);
            assert_eq!(a.counters, b.counters);
            assert!(
                a.outcome.starts_with("won@")
                    || a.outcome.starts_with("lost@")
                    || a.outcome.starts_with("budget exhausted@"),
                "unrecognised settle: {}",
                a.outcome
            );
        }
    }
}
