//! Headless playtest: runs each chapter-1 level through the real engine and
//! the real goal system — `powder::game::levels::load_level` / `apply_level`
//! for the board, `powder::game::goals::GoalEvaluator` for win/lose, and
//! `powder::sim::update` for the tick — with scripted paints. No SDL, no
//! window, no input.
//!
//! `apply_level` reseeds the world from `level.seed` and spawns the terrain
//! from a seeded stream (fresh in-memory chunks, never the on-disk
//! `world/chunks/` state), and every paint goes through `World::spawn_at`, so
//! a scenario is fully deterministic: same level + same script ⇒ same result
//! (the Phase 1 determinism gate).

use powder::game::goals::{GoalEvaluator, GoalOutcome};
use powder::game::levels::{apply_level, Level, Terrain};
use powder::game::runs::WinRunReport;
use powder::map::ParticalType;
use powder::sim::update;
use powder::world::World;

use crate::levels::{self, Grid};

#[derive(PartialEq, Clone, Copy)]
pub enum Status {
    Pass,
    Fail,
}

impl Status {
    fn label(&self) -> &'static str {
        match self {
            Status::Pass => "PASS",
            Status::Fail => "FAIL",
        }
    }
}

struct Outcome {
    status: Status,
    details: String,
}

// ---------------------------------------------------------------------------
// World construction — via the engine's own level application
// ---------------------------------------------------------------------------

fn build_world(level: &Level) -> World {
    let mut world = World::new();
    apply_level(&mut world, level)
        .unwrap_or_else(|e| panic!("apply_level failed for '{}': {}", level.name, e));
    world
}

fn count_type(world: &World, t: &ParticalType) -> usize {
    let mut n = 0usize;
    for chunk in world.chunks.values() {
        for p in &chunk.cells {
            if p.partical_type == *t {
                n += 1;
            }
        }
    }
    n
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
// Diagnostics
// ---------------------------------------------------------------------------

/// Does the engine implement "water adjacent to fire extinguishes it"
/// (Phase 1 task A2)? Probe: one fire with a water neighbour, run a few
/// ticks; the fire cell must no longer hold Fire.
fn probe_extinguish_rule() -> bool {
    let mut world = World::new();
    world
        .chunks
        .insert((0, 0), powder::chunk::Chunk::new_empty());
    world.spawn_at(16, 16, ParticalType::Fire); // lifetime 100–300, cannot expire in 5 ticks
    world.spawn_at(17, 16, ParticalType::Water);
    for _ in 0..5 {
        update(&mut world);
    }
    !matches!(
        world.get_at(16, 16).map(|p| &p.partical_type),
        Some(ParticalType::Fire)
    )
}

// ---------------------------------------------------------------------------
// Scenarios — each drives the real GoalEvaluator, so the win/lose judgement
// is the game's own, not a reimplementation.
// ---------------------------------------------------------------------------

/// L2 losability: run the KeepAlive goal untouched. The fires at the bases of
/// columns 2 and 4 burn enough wood to drop the count below `min_count` — the
/// level is losable by doing nothing. The winnable run is the shared
/// winning-run script (`powder::game::runs::grove_waterfight_run`) — the same
/// script the enforced capture path steps to the win — driven by
/// `shared_win_scenario` in `run`.
fn scenario_grove_losable(level: &Level) -> Outcome {
    let mut world = build_world(level);
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let (min_count, until) = match &level.goal {
        powder::game::goals::GoalSpec::KeepAlive {
            min_count,
            until_tick,
            ..
        } => (*min_count, *until_tick as u32),
        _ => unreachable!(),
    };
    let wood_start = count_type(&world, &ParticalType::Wood);
    let mut traj: Vec<String> = Vec::new();
    for tick in 0..=until {
        update(&mut world);
        if tick % 200 == 0 {
            traj.push(format!(
                "t{}:wood={}",
                tick,
                count_type(&world, &ParticalType::Wood)
            ));
        }
        match ev.evaluate(&world, tick) {
            GoalOutcome::Lost { reason } => {
                let wood = count_type(&world, &ParticalType::Wood);
                return Outcome {
                    status: Status::Pass,
                    details: format!(
                        "no water: Lost at tick {} — {} (wood {} → {} < {} ⇒ losable) [{}]",
                        tick,
                        reason,
                        wood_start,
                        wood,
                        min_count,
                        traj.join(" ")
                    ),
                };
            }
            GoalOutcome::Won => {
                let wood = count_type(&world, &ParticalType::Wood);
                return Outcome {
                    status: Status::Fail,
                    details: format!(
                        "no water: Won at tick {} with wood {} → {} ≥ {} — level is not losable [{}]",
                        tick, wood_start, wood, min_count, traj.join(" ")
                    ),
                };
            }
            GoalOutcome::InProgress { .. } => {}
        }
    }
    Outcome {
        status: Status::Fail,
        details: "goal never settled within the tick budget".into(),
    }
}


/// L3 core: place fires at ignition points; the EraseAll goal wins when the
/// last wood cell burns. Returns the outcome details plus the win tick (None
/// if the wood survived the tick budget).
fn erase_scenario(
    world: &mut World,
    level: &Level,
    fire_points: &[(i32, i32)],
    max_ticks: u32,
) -> (String, Option<u32>) {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let wood_start = count_type(world, &ParticalType::Wood);
    for (x, y) in fire_points {
        world.spawn_at(*x, *y, ParticalType::Fire);
    }
    let mut traj: Vec<String> = Vec::new();
    let mut burn_tick: Option<u32> = None;
    for tick in 0..=max_ticks {
        update(world);
        let wood = count_type(world, &ParticalType::Wood);
        if tick % 200 == 0 {
            traj.push(format!("t{}:{}", tick, wood));
        }
        if let GoalOutcome::Won = ev.evaluate(world, tick) {
            burn_tick = Some(tick);
            break;
        }
    }
    // Stranded diagnostic: where did the fire chain fail to reach?
    let stranded_diag = if burn_tick.is_none() {
        let mut bands = [0usize; 20]; // 25-cell x-bands across the 500-wide world
        let (mut min_x, mut max_x) = (i32::MAX, i32::MIN);
        let (mut min_y, mut max_y) = (i32::MAX, i32::MIN);
        world.for_each_cell_in_rect(0, 0, 500, 250, |x, y, p| {
            if p.partical_type == ParticalType::Wood {
                let b = (x.max(0) as usize) / 25;
                if b < bands.len() {
                    bands[b] += 1;
                }
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        });
        let hist: Vec<String> = bands
            .iter()
            .enumerate()
            .filter(|(_, &n)| n > 0)
            .map(|(b, n)| format!("x{}-{}:{}", b * 25, b * 25 + 24, n))
            .collect();
        format!(
            " | STRANDED wood: bbox x[{}..{}] y[{}..{}], bands {}",
            min_x,
            max_x,
            min_y,
            max_y,
            hist.join(" ")
        )
    } else {
        String::new()
    };
    let details = format!(
        "{} wood cells; burn tick: {}; [{}]{}",
        wood_start,
        match burn_tick {
            Some(t) => format!("{}", t),
            None => format!("not erased within {} ticks", max_ticks),
        },
        traj.join(" "),
        stranded_diag
    );
    (details, burn_tick)
}

/// L4 losability: run the Contain goal untouched. The lake drains through the
/// conduit mouth and reaches the protected zone — the level is losable by
/// doing nothing. The winnable run is the shared winning-run script
/// (`powder::game::runs::dam_mouth_plug_run`) — the same script the enforced
/// capture path steps to the win — driven by `shared_win_scenario` in `run`.
fn scenario_dam_losable(level: &Level) -> Outcome {
    let mut world = build_world(level);
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let until = match &level.goal {
        powder::game::goals::GoalSpec::Contain { until_tick, .. } => *until_tick as u32,
        _ => unreachable!(),
    };
    for tick in 0..=until {
        update(&mut world);
        match ev.evaluate(&world, tick) {
            GoalOutcome::Lost { reason } => {
                return Outcome {
                    status: Status::Pass,
                    details: format!(
                        "no dam: Lost at tick {} — {} (water reached the zone ⇒ losable)",
                        tick, reason
                    ),
                };
            }
            GoalOutcome::Won => {
                return Outcome {
                    status: Status::Fail,
                    details: format!(
                        "no dam: Won at tick {} — water never entered the zone within {} \
                         ticks, level is not losable",
                        tick, until
                    ),
                };
            }
            GoalOutcome::InProgress { .. } => {}
        }
    }
    Outcome {
        status: Status::Fail,
        details: "goal never settled within the tick budget".into(),
    }
}


// ---------------------------------------------------------------------------
// Chapter 2 scenarios (L5–L8) and chapter 3 scenarios (L9–L12).
//
// Each winnable scenario drives a scripted play through `World::spawn_at`
// (the same paint stream the game uses) and judges the engine's own
// `GoalEvaluator`. Each "no-action" scenario runs the level untouched and
// asserts the goal does NOT win — winning requires player action.
// ---------------------------------------------------------------------------

/// Run a level untouched for `max_ticks`; the goal must not reach `Won`
/// (a level that wins by doing nothing is broken). A `Lost` outcome or an
/// unsettled goal both pass this check.
fn scenario_no_action(level: &Level, max_ticks: u32) -> Outcome {
    let mut world = build_world(level);
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    for tick in 0..=max_ticks {
        update(&mut world);
        match ev.evaluate(&world, tick) {
            GoalOutcome::Won => {
                return Outcome {
                    status: Status::Fail,
                    details: format!(
                        "no action: Won at tick {} — the level is winnable by doing nothing",
                        tick
                    ),
                }
            }
            GoalOutcome::Lost { reason } => {
                return Outcome {
                    status: Status::Pass,
                    details: format!(
                        "no action: Lost at tick {} — {} (not winnable by idling)",
                        tick, reason
                    ),
                }
            }
            GoalOutcome::InProgress { .. } => {}
        }
    }
    Outcome {
        status: Status::Pass,
        details: format!(
            "no action: goal unsettled within {} ticks (not winnable by doing nothing)",
            max_ticks
        ),
    }
}

/// The shared win scenario for a level whose intended solution is encoded as
/// a winning-run script (`powder::game::runs`): run the script — the SAME one
/// the enforced start/mid/end capture path steps to the win — and judge the
/// engine's own GoalEvaluator. Win must land within par.
///
/// Determinism gate (load-bearing): the script is run a second time on a
/// fresh world; the two settled worlds must agree on the win tick AND the
/// full world hash. The capture path re-runs the script to reproduce its
/// middle moment, so any divergence would make the progression shots
/// unreproducible.
fn shared_win_scenario(
    level: &Level,
    script: fn(&Level, &mut World, Option<u32>) -> WinRunReport,
    what: &str,
) -> Outcome {
    let mut world = build_world(level);
    let report = script(level, &mut world, None);
    match report.won_at {
        None => Outcome {
            status: Status::Fail,
            details: format!("{} never won — [{}]", what, report.notes),
        },
        Some(t) if t > level.par_ticks => Outcome {
            status: Status::Fail,
            details: format!("{} won at tick {} but par is {}", what, t, level.par_ticks),
        },
        Some(t) => {
            // Determinism gate: a second run must settle identically.
            let mut world2 = build_world(level);
            let report2 = script(level, &mut world2, None);
            let h1 = world.hash_deterministic();
            let h2 = world2.hash_deterministic();
            if report2.won_at != report.won_at || h1 != h2 {
                Outcome {
                    status: Status::Fail,
                    details: format!(
                        "{} not deterministic: win {:?} vs {:?}, hash {:016x} vs {:016x}",
                        what, report.won_at, report2.won_at, h1, h2
                    ),
                }
            } else {
                Outcome {
                    status: Status::Pass,
                    details: format!(
                        "{}: Won at tick {} (par {}); {} [{}] — deterministic 
                         (2 runs, hash {:016x})",
                        what, t, level.par_ticks, report.material_placed, report.notes, h1
                    ),
                }
            }
        }
    }
}

/// L8 The Oil Cache (reworked) — no-defense must be losable (lava reaches the
/// vault and burns the oil below `min_count`); the scripted rock berm on a
/// middle tread must hold the cascade and win at `until_tick`. The winnable
/// run IS the shared winning-run script (`powder::game::runs::
/// oil_cache_berm_run`) — the same script the enforced start/mid/end capture
/// path steps to the win — so the playtest verdict and the progression
/// pictures can never disagree. The win also reports the surviving oil count
/// — the level's star rule rates the defence by that count
/// (`survival_stars`), not by ticks.
fn scenario_oil_cache(level: &Level, defend: bool) -> Outcome {
    use crate::levels::{OIL_CACHE_VAULT_W, OIL_CACHE_VAULT_X0};
    let mut world = build_world(level);
    let oil_start = count_type(&world, &ParticalType::Oil);
    if defend {
        let report = powder::game::runs::oil_cache_berm_run(level, &mut world, None);
        let oil_end = count_type(&world, &ParticalType::Oil);
        // The reworked star rule: surviving oil at the win tick.
        let star_note = match level_survival_stars(level) {
            Some(ss) => format!(
                " (survival stars: {} → {}★)",
                oil_end,
                if (oil_end as u32) >= ss.three {
                    3
                } else if (oil_end as u32) >= ss.two {
                    2
                } else {
                    1
                }
            ),
            None => String::new(),
        };
        return match report.won_at {
            Some(t) if t <= level.par_ticks => Outcome {
                status: Status::Pass,
                details: format!(
                    "scripted berm held: Won at tick {} with oil {} → {} ⇒ winnable{} [{}]",
                    t, oil_start, oil_end, star_note, report.notes
                ),
            },
            Some(t) => Outcome {
                status: Status::Fail,
                details: format!(
                    "scripted berm held: Won at tick {} but par is {}",
                    t, level.par_ticks
                ),
            },
            None => Outcome {
                status: Status::Fail,
                details: format!(
                    "scripted berm failed to hold the cascade (geometry/quota needs 
                     tuning) — [{}]",
                    report.notes
                ),
            },
        };
    }
    // No-defense run: untouched, the goal must NOT win (losability).
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let until = match &level.goal {
        powder::game::goals::GoalSpec::KeepAlive { until_tick, .. } => *until_tick as u32,
        _ => unreachable!(),
    };
    let mut traj: Vec<String> = Vec::new();
    let mut reached_cache: Option<u32> = None;
    for tick in 0..=until {
        update(&mut world);
        if tick % 100 == 0 {
            traj.push(format!(
                "t{}:oil={} lava={}",
                tick,
                count_type(&world, &ParticalType::Oil),
                count_type(&world, &ParticalType::Lava)
            ));
        }
        // Detect lava reaching the oil vault interior.
        if reached_cache.is_none()
            && count_in_rect(
                &world,
                OIL_CACHE_VAULT_X0,
                16,
                OIL_CACHE_VAULT_W,
                17,
                &ParticalType::Lava,
            ) > 0
        {
            reached_cache = Some(tick);
        }
        match ev.evaluate(&world, tick) {
            GoalOutcome::Lost { reason } => {
                return Outcome {
                    status: Status::Pass,
                    details: format!(
                        "no defense: Lost at tick {} — {} (lava reached the cache ⇒ losable; 
                         first lava in the basin tick {:?}) [{}]",
                        tick,
                        reason,
                        reached_cache,
                        traj.join(" ")
                    ),
                };
            }
            GoalOutcome::Won => {
                return Outcome {
                    status: Status::Fail,
                    details: format!(
                        "no defense: Won at tick {} — lava never burned the oil below the 
                         threshold within {} ticks; level is not losable",
                        tick, until
                    ),
                };
            }
            GoalOutcome::InProgress { .. } => {}
        }
    }
    Outcome {
        status: Status::Fail,
        details: "goal never settled within the tick budget".into(),
    }
}

/// L9 Acid Bath (reworked, two-gate cascade) — winnable: dissolve gate A
/// (acid poured above it, rotated across its width) so the deep reservoir
/// spills into the gap behind gate B; then dissolve gate B so the whole stored
/// body lets go as one dense torrent down the vertical waterfall into the
/// cistern. ZoneFill Water wins at ≥ `need`. Both gates must fall: there is no
/// bypass around a gate pair at the mesa's east edge.
///
/// The winnable run IS the shared winning-run script (`powder::game::runs::
/// acid_bath_two_gate_run`) — the same script the enforced start/mid/end
/// capture path steps to the win.
fn scenario_acid_bath(level: &Level) -> Outcome {
    let mut world = build_world(level);
    let report = powder::game::runs::acid_bath_two_gate_run(level, &mut world, None);
    let acid_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Acid)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    match report.won_at {
        Some(t) if t <= level.par_ticks => Outcome {
            status: Status::Pass,
            details: format!(
                "pour=true : cistern ZoneFill won at tick {} (par {}); {} acid poured of {}; \
                 [{}]",
                t, level.par_ticks, report.material_placed, acid_quota, report.notes
            ),
        },
        Some(t) => Outcome {
            status: Status::Fail,
            details: format!(
                "cistern ZoneFill won at tick {} but par is {}",
                t, level.par_ticks
            ),
        },
        None => Outcome {
            status: Status::Fail,
            details: format!(
                "two-gate cascade never filled the cistern (geometry/quota needs tuning) — [{}]",
                report.notes
            ),
        },
    }
}

/// The level's survival-star table, if it carries one (for playtest reports).
fn level_survival_stars(level: &Level) -> Option<powder::game::goals::SurvivalStars> {
    level.survival_stars.clone()
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        crate::help(Some("playtest"));
        return 0;
    }
    let mut level_filter: Option<usize> = None;
    let mut pyre_spec = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--level" => {
                let raw = match args.get(i + 1) {
                    Some(v) if !v.starts_with('-') => v.clone(),
                    _ => crate::usage("--level requires a number (e.g. --level 2)"),
                };
                level_filter = Some(match raw.parse::<usize>() {
                    Ok(n) => n,
                    Err(_) => crate::usage(&format!("--level expects a number, got '{}'", raw)),
                });
                i += 2;
            }
            "--pyre-spec" => {
                pyre_spec = true;
                i += 1;
            }
            "--debug-grove" => {
                debug_grove();
                return 0;
            }
            "--dam-sweep" => {
                debug_dam_sweep();
                return 0;
            }
            "--plug-sweep" => {
                debug_plug_sweep();
                return 0;
            }
            "--oil-cache-diag" => {
                debug_oil_cache();
                return 0;
            }
            "--acid-bath-diag" => {
                debug_acid_bath();
                return 0;
            }
            other => {
                if other.starts_with('-') {
                    crate::usage(&format!("unknown option '{}' for playtest", other));
                }
                i += 1;
            }
        }
    }

    let extinguish_rule = probe_extinguish_rule();
    println!(
        "engine probe: water-extinguishes-fire rule (A2): {}",
        if extinguish_rule {
            "present"
        } else {
            "MISSING (the extinguish rule is not implemented — L2 cannot be won)"
        }
    );
    println!();

    let root = crate::find_repo_root();
    let levels_dir = root.join("levels");

    if pyre_spec {
        // Baseline experiment: the brief's original sparse lattice, to
        // document why L3 was retuned. Not a shipped level.
        println!("== L3 baseline: spec lattice (beams x 40–360, posts every 80) ==");
        let grid = levels::pyre_spec_grid();
        let wood = grid.count(&ParticalType::Wood);
        let level = spec_baseline_level(&grid);
        let mut world = build_world(&level);
        let (details, burn_tick) =
            erase_scenario(&mut world, &level, &levels::PYRE_SPEC_FIRE_POINTS, 6000);
        println!(
            "  {} wood cells; baseline: {} (par judgement skipped — report only)",
            wood, details
        );
        let _ = burn_tick;
        println!();
        return 0;
    }

    let entries = crate::level_files_in(&levels_dir);
    if entries.is_empty() {
        crate::fail(&format!("no level JSONs in {}", levels_dir.display()));
    }

    // A --level filter that matches nothing is a typo, not a silent no-op.
    if let Some(f) = level_filter {
        if !entries.iter().any(|p| crate::level_index(p) == Some(f)) {
            let available: Vec<String> = entries
                .iter()
                .filter_map(|p| crate::level_index(p))
                .map(|n| n.to_string())
                .collect();
            crate::usage(&format!(
                "no level matches --level {} (available: {})",
                f,
                available.join(", ")
            ));
        }
    }

    let mut any_fail = false;
    for path in entries {
        // Load through the engine's own loader — the playtest exercises the
        // exact code path the game uses.
        let level = match powder::game::levels::load_level(&path) {
            Ok(l) => l,
            Err(e) => {
                eprintln!(
                    "levelgen: {} rejected by the engine loader: {}",
                    crate::display_path(&path),
                    e
                );
                return 1;
            }
        };
        let idx = crate::level_index(&path).unwrap_or(0);
        if let Some(f) = level_filter {
            if idx != f {
                continue;
            }
        }

        println!(
            "== L{} {} ({}) ==",
            idx,
            level.name,
            crate::display_path(&path)
        );
        let scenarios: Vec<(&str, Outcome)> = match idx {
            1 => vec![
                (
                    "pour-into-outlet (must be winnable)",
                    shared_win_scenario(
                        &level,
                        powder::game::runs::first_rain_pour_run,
                        "first rain",
                    ),
                ),
                (
                    "no-action (must not be winnable)",
                    scenario_no_action(&level, 400),
                ),
            ],
            2 => vec![
                (
                    "no-water (must be losable)",
                    scenario_grove_losable(&level),
                ),
                (
                    "scripted-waterfight (must be winnable)",
                    shared_win_scenario(
                        &level,
                        powder::game::runs::grove_waterfight_run,
                        "grove waterfight",
                    ),
                ),
            ],
            3 => vec![
                (
                    "ignite-5-pyres (must be winnable)",
                    shared_win_scenario(&level, powder::game::runs::pyre_ignite_run, "pyre ignition"),
                ),
                (
                    "no-action (must not be winnable)",
                    scenario_no_action(&level, 900),
                ),
            ],
            4 => vec![
                (
                    "no-dam (must be losable)",
                    scenario_dam_losable(&level),
                ),
                (
                    "scripted-mouth-plug (must be winnable)",
                    shared_win_scenario(
                        &level,
                        powder::game::runs::dam_mouth_plug_run,
                        "dam mouth plug",
                    ),
                ),
            ],
            5 => vec![
                (
                    "snuff-then-pour (must be winnable)",
                    shared_win_scenario(
                        &level,
                        powder::game::runs::oil_run_snuff_and_pour_run,
                        "oil run",
                    ),
                ),
                (
                    "no-action (must not be winnable)",
                    scenario_no_action(&level, 600),
                ),
            ],
            6 => vec![
                (
                    "ignite-5-caches (must be winnable)",
                    shared_win_scenario(
                        &level,
                        powder::game::runs::powder_cache_five_fuses_run,
                        "five-fuse coverage",
                    ),
                ),
                (
                    "no-action (must not be winnable)",
                    scenario_no_action(&level, 600),
                ),
            ],
            7 => vec![
                (
                    "pour-water-then-lava (must be winnable)",
                    shared_win_scenario(
                        &level,
                        powder::game::runs::steam_and_stone_two_pour_run,
                        "two-pour transmute",
                    ),
                ),
                (
                    "no-action (must not be winnable)",
                    scenario_no_action(&level, 500),
                ),
            ],
            8 => vec![
                (
                    "no-defense (must be losable)",
                    scenario_oil_cache(&level, false),
                ),
                (
                    "scripted-berm (must be winnable)",
                    scenario_oil_cache(&level, true),
                ),
            ],
            9 => vec![
                (
                    "two-gate-cascade (must be winnable)",
                    scenario_acid_bath(&level),
                ),
                (
                    "no-action (must not be winnable)",
                    scenario_no_action(&level, 1000),
                ),
            ],
            10 => vec![
                (
                    "water-the-garden (must be winnable)",
                    shared_win_scenario(
                        &level,
                        powder::game::runs::drip_garden_water_run,
                        "drip garden",
                    ),
                ),
                (
                    "no-action (must not be winnable)",
                    scenario_no_action(&level, 700),
                ),
            ],
            11 => vec![
                (
                    "water-seeds (must be winnable)",
                    shared_win_scenario(
                        &level,
                        powder::game::runs::sprouts_water_run,
                        "water-the-seeds",
                    ),
                ),
                (
                    "no-action (must not be winnable)",
                    scenario_no_action(&level, 500),
                ),
            ],
            12 => vec![
                (
                    "charge-and-blast (must be winnable)",
                    shared_win_scenario(
                        &level,
                        powder::game::runs::blast_the_ridge_charge_run,
                        "charge-and-blast",
                    ),
                ),
                (
                    "no-action (must not be winnable)",
                    scenario_no_action(&level, 700),
                ),
            ],
            _ => {
                println!("  (no playtest script for level {} — skipped)", idx);
                continue;
            }
        };
        for (name, out) in scenarios {
            if out.status == Status::Fail {
                any_fail = true;
            }
            println!("  {}: {} — {}", name, out.status.label(), out.details);
        }
        println!();
    }

    if any_fail {
        return 1;
    }
    0
}

/// Debug helper: isolated water behaviour on L2's sand floor vs L1's rock
/// floor, then the L2 fire-line interaction.
fn debug_grove() {
    debug_water_floor();
    println!("--- L2 fire line ---");
    let root = crate::find_repo_root();
    let path = root.join("levels").join("02-the-grove.json");
    let level = powder::game::levels::load_level(&path).expect("load");
    let mut world = build_world(&level);
    for tick in 0..=40u32 {
        if tick < 10 && tick % 2 == 0 {
            world.spawn_at(128, 7, ParticalType::Water);
            world.spawn_at(132, 7, ParticalType::Water);
        }
        update(&mut world);
        let mut waters: Vec<(i32, i32)> = Vec::new();
        let mut fires: Vec<(i32, i32)> = Vec::new();
        world.for_each_cell_in_rect(0, 0, 500, 250, |x, y, p| match p.partical_type {
            ParticalType::Water => waters.push((x, y)),
            ParticalType::Fire => fires.push((x, y)),
            _ => {}
        });
        println!(
            "t{}: wood={} water={} {:?} fires={} {:?}",
            tick,
            count_type(&world, &ParticalType::Wood),
            waters.len(),
            waters,
            fires.len(),
            fires
        );
    }
}

fn debug_water_floor() {
    use powder::chunk::Chunk;
    use powder::map::Partical;
    // Sand floor like L2 (y 4-6) and a rock floor like L1's basin (y 0-3).
    let mut world = World::new();
    world.chunks.insert((0, 0), Chunk::new_empty());
    for x in 0..32i32 {
        for y in 0..4 {
            world.set_at(x, y, Partical::new(ParticalType::Rock)); // bedrock
        }
        for y in 4..7 {
            world.set_at(x, y, Partical::new(ParticalType::Sand));
        }
        for y in 20..23 {
            world.set_at(x, y, Partical::new(ParticalType::Rock));
        }
    }
    world.spawn_at(10, 7, ParticalType::Water); // at rest on the sand floor
    world.spawn_at(20, 23, ParticalType::Water); // at rest on the rock floor
    for tick in 0..=20u32 {
        // Pour 1 water/tick at x 26 onto the rock floor (L1-style pour).
        if tick < 15 {
            world.spawn_at(26, 30, ParticalType::Water);
        }
        update(&mut world);
        let mut ws: Vec<(i32, i32, f32, f32)> = Vec::new();
        world.for_each_cell_in_rect(0, 0, 32, 32, |x, y, p| {
            if p.partical_type == ParticalType::Water {
                ws.push((x, y, p.velocity.vx, p.velocity.vy));
            }
        });
        println!("t{}: water (x,y,vx,vy) {:?}", tick, ws);
    }
}

/// L9 flow diagnostic: runs the winning script and reports the water count in
/// each stage of the cascade every 50 ticks, so a stall (water pooling on the
/// mesa, a gate not breaching, the fall missing the cistern) is visible.
fn debug_acid_bath() {
    use powder::game::runs::{
        ACID_CISTERN_W, ACID_CISTERN_X, ACID_GAP_W, ACID_GAP_X, ACID_GATE_A_POUR_Y, ACID_GATE_A_W,
        ACID_GATE_A_X, ACID_GATE_B_POUR_X, ACID_GATE_B_POUR_Y, ACID_GATE_B_W, ACID_RESERVOIR_H,
        ACID_RESERVOIR_W, ACID_RESERVOIR_X, ACID_RESERVOIR_Y,
    };
    const REGIONS: [(&str, i32, i32, i32, i32); 5] = [
        (
            "reservoir",
            ACID_RESERVOIR_X,
            ACID_RESERVOIR_Y,
            ACID_RESERVOIR_W,
            ACID_RESERVOIR_H,
        ),
        (
            "gap",
            ACID_GAP_X,
            ACID_RESERVOIR_Y,
            ACID_GAP_W,
            ACID_RESERVOIR_H,
        ),
        ("fall", ACID_CISTERN_X, 16, ACID_CISTERN_W, 120),
        ("cistern", ACID_CISTERN_X, 16, ACID_CISTERN_W, 18),
        ("total-water", 0, 0, 500, 250),
    ];
    let root = crate::find_repo_root();
    let path = root.join("levels").join("09-acid-bath.json");
    let level = powder::game::levels::load_level(&path).expect("load");
    let mut world = build_world(&level);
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
    for t in 0..powder::game::runs::ACID_MAX_TICKS {
        // Two-phase pour (mirrors the shared script): feed gate A until it is
        // breached through (or the hard cap), then breach gate B.
        if !gate_a_done && poured_a < acid_quota {
            let cx = (ACID_GATE_A_X as usize + (t as usize) % ACID_GATE_A_W as usize) as i32;
            world.spawn_at(cx, ACID_GATE_A_POUR_Y, ParticalType::Acid);
            poured_a += 1;
            if !gate_a_open
                && count_in_rect(
                    &world,
                    ACID_GAP_X,
                    ACID_RESERVOIR_Y,
                    ACID_GAP_W,
                    ACID_RESERVOIR_H,
                    &ParticalType::Water,
                ) > 0
            {
                gate_a_open = true;
            }
            let reservoir = count_in_rect(
                &world,
                ACID_RESERVOIR_X,
                ACID_RESERVOIR_Y,
                ACID_RESERVOIR_W,
                ACID_RESERVOIR_H,
                &ParticalType::Water,
            );
            if (gate_a_open && reservoir < 2300) || poured_a >= 260 {
                gate_a_done = true;
            }
        } else if poured_a + poured_b < acid_quota {
            let cx =
                (ACID_GATE_B_POUR_X as usize + ((t / 5) as usize) % ACID_GATE_B_W as usize) as i32;
            world.spawn_at(cx, ACID_GATE_B_POUR_Y, ParticalType::Acid);
            poured_b += 1;
            if !gate_b_open
                && count_in_rect(
                    &world,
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
        if t % 50 == 0 {
            let counts: Vec<String> = REGIONS
                .iter()
                .map(|(name, x, y, w, h)| {
                    format!(
                        "{}={}",
                        name,
                        count_in_rect(&world, *x, *y, *w, *h, &ParticalType::Water)
                    )
                })
                .collect();
            println!(
                "t{}: acid_left={} gates=[A:{} B:{}] {}",
                t,
                acid_quota.saturating_sub(poured_a + poured_b),
                gate_a_open,
                gate_b_open,
                counts.join(" ")
            );
        }
        update(&mut world);
    }
}

/// L8 tuning diagnostic: run the shipped oil-cache terrain with no defense and
/// report the lava's bounding box + the oil count over time, so the flow's
/// speed and reach can be read directly (the staircase arrival tick is the
/// tuning knob: it must reach the vault inside `until_tick` with enough burn
/// time left to drop the oil below `min_count`, but leave a reaction window).
fn debug_oil_cache() {
    use crate::levels::{OIL_CACHE_VAULT_W, OIL_CACHE_VAULT_X0};
    let root = crate::find_repo_root();
    let path = root.join("levels").join("08-the-oil-cache.json");
    let level = powder::game::levels::load_level(&path).expect("load");
    let mut world = build_world(&level);
    println!("== L8 oil-cache flow diagnostic (shipped terrain, no defense) ==");
    let mut arrival: Option<u32> = None;
    for tick in 0..=700u32 {
        update(&mut world);
        if arrival.is_none()
            && count_in_rect(
                &world,
                OIL_CACHE_VAULT_X0,
                16,
                OIL_CACHE_VAULT_W,
                17,
                &ParticalType::Lava,
            ) > 0
        {
            arrival = Some(tick);
        }
        if tick % 50 == 0 {
            let (mut min_x, mut max_x, mut min_y, mut max_y) =
                (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
            let mut lava = 0usize;
            world.for_each_cell_in_rect(0, 0, 500, 250, |x, y, p| {
                if p.partical_type == ParticalType::Lava {
                    lava += 1;
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            });
            println!(
                "t{}: lava={} bbox x[{}..{}] y[{}..{}] oil={}",
                tick,
                lava,
                if lava == 0 { -1 } else { min_x },
                max_x,
                if lava == 0 { -1 } else { min_y },
                max_y,
                count_type(&world, &ParticalType::Oil)
            );
        }
    }
    println!(
        "first lava in the vault: {:?} (losability needs the burn to finish by t700)",
        arrival
    );
}

/// L4 star-design sweep: plug the conduit mouth at a range of ticks and
/// report, for each, whether the run still wins, how much lake water is held
/// at the settle tick (the `survival_stars` metric — water contained, not
/// ticks), and how much water got past the conduit's east end. The shipped
/// plug tick and the star thresholds are chosen from this curve.
fn debug_plug_sweep() {
    use powder::game::runs::{
        DAM_LAKE_H, DAM_LAKE_W, DAM_LAKE_X, DAM_LAKE_Y, DAM_MOUTH_X, DAM_MOUTH_Y0, DAM_MOUTH_Y1,
        DAM_TUNNEL_X1,
    };
    let root = crate::find_repo_root();
    let path = root.join("levels").join("04-the-dam.json");
    let level = powder::game::levels::load_level(&path).expect("load");
    println!("== L4 plug sweep: plug tick -> outcome, lake held, water past the conduit ==");
    for plug_tick in [0u32, 5, 10, 20, 40, 80, 150, 250, 400, 600] {
        let mut world = build_world(&level);
        let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
        let until = match &level.goal {
            powder::game::goals::GoalSpec::Contain { until_tick, .. } => *until_tick as u32,
            _ => unreachable!(),
        };
        let mut won_at = None;
        let mut lost_at = None;
        for tick in 0..=until {
            if tick == plug_tick {
                for y in DAM_MOUTH_Y0..=DAM_MOUTH_Y1 {
                    world.spawn_at(DAM_MOUTH_X, y, ParticalType::Rock);
                }
            }
            update(&mut world);
            match ev.evaluate(&world, tick) {
                GoalOutcome::Won => {
                    won_at = Some(tick);
                    break;
                }
                GoalOutcome::Lost { .. } => {
                    lost_at = Some(tick);
                    break;
                }
                GoalOutcome::InProgress { .. } => {}
            }
        }
        let lake = count_in_rect(
            &world,
            DAM_LAKE_X,
            DAM_LAKE_Y,
            DAM_LAKE_W,
            DAM_LAKE_H,
            &ParticalType::Water,
        );
        let escaped = count_in_rect(
            &world,
            DAM_TUNNEL_X1 + 1,
            DAM_MOUTH_Y0,
            500 - DAM_TUNNEL_X1 - 1,
            30,
            &ParticalType::Water,
        );
        let outcome = match (won_at, lost_at) {
            (Some(t), _) => format!("Won at t{}", t),
            (None, Some(t)) => format!("Lost at t{}", t),
            (None, None) => "unsettled".to_string(),
        };
        println!(
            "  plug t{:>3}: {:<12} lake held {} water past conduit {}",
            plug_tick, outcome, lake, escaped
        );
    }
}

/// L4 tuning sweep: rebuild the dam terrain in memory for a range of breach
/// configs and report the no-dam water arrival tick at the protected zone.
/// The shipped breach is chosen from this curve (target: arrival ~200–500
/// ticks so a human can react, but < 800 so the level stays losable).
fn debug_dam_sweep() {
    // Sweep the conduit mouth height: the tuning knob for fill time (the
    // player's reaction window) vs. losability within until_tick.
    for mouth_top in [10, 14, 16, 20, 24, 28, 32] {
        let level = dam_variant_level(mouth_top);
        println!("mouth y4-{}: {}", mouth_top, dam_no_dam_arrival(&level));
    }
}

fn dam_variant_level(mouth_top: i32) -> Level {
    use powder::game::goals::{GoalSpec, StarThresholds, Zone};
    let mut g = levels::Grid::new(500, 250);
    g.fill_rect(0, 0, 500, 4, ParticalType::Rock);
    for y in 0..=44 {
        g.set(20, y, ParticalType::Rock);
    }
    for y in 0..4 {
        g.set(150, y, ParticalType::Rock);
    }
    for y in mouth_top + 1..=44 {
        g.set(150, y, ParticalType::Rock);
    }
    g.fill_rect(21, 4, 129, 37, ParticalType::Water);
    // Conduit roof just above the mouth.
    for y in mouth_top + 1..=mouth_top + 3 {
        for x in 151..=399 {
            g.set(x, y, ParticalType::Rock);
        }
    }
    for x in 400..=479i32 {
        let h = 4 - ((x - 400) * 2) / 79;
        for y in 4..=3 + h.max(2) {
            g.set(x, y, ParticalType::Sand);
        }
    }
    let runs: Vec<(ParticalType, u32)> = g
        .rle()
        .into_iter()
        .map(|(name, count)| {
            (
                crate::level::element_from_name(&name).unwrap(),
                count as u32,
            )
        })
        .collect();
    Level {
        name: format!("Dam sweep mouth y4-{}", mouth_top),
        chapter: 1,
        size: (500, 250),
        seed: 404,
        terrain: Terrain::Rle(runs),
        zones: vec![Zone {
            id: "protected".into(),
            x: 400,
            y: 4,
            w: 60,
            h: 30,
            label: None,
        }],
        goal: GoalSpec::Contain {
            element: ParticalType::Water,
            zone: "protected".into(),
            until_tick: 800,
        },
        goal_sentence: None,
        palette: vec![],
        par_ticks: 800,
        stars: StarThresholds {
            one: 1000,
            two: 900,
            three: 800,
        },
        survival_stars: None,
    }
}

fn dam_no_dam_arrival(level: &Level) -> String {
    let mut world = build_world(level);
    for tick in 0..=800u32 {
        update(&mut world);
        if count_in_rect(&world, 400, 4, 60, 30, &ParticalType::Water) > 0 {
            return format!("arrival tick {}", tick);
        }
    }
    "never (not losable within 800)".to_string()
}

/// Build an engine `Level` in code for the spec-lattice baseline (no JSON).
fn spec_baseline_level(grid: &Grid) -> Level {
    let runs: Vec<(ParticalType, u32)> = grid
        .rle()
        .into_iter()
        .map(|(name, count)| {
            (
                crate::level::element_from_name(&name).unwrap(),
                count as u32,
            )
        })
        .collect();
    Level {
        name: "Pyre (spec baseline)".into(),
        chapter: 1,
        size: (grid.w, grid.h),
        seed: 303,
        terrain: Terrain::Rle(runs),
        zones: vec![],
        goal: powder::game::goals::GoalSpec::EraseAll {
            element: ParticalType::Wood,
        },
        goal_sentence: None,
        palette: vec![],
        par_ticks: 800,
        stars: powder::game::goals::StarThresholds {
            one: 1000,
            two: 900,
            three: 800,
        },
        survival_stars: None,
    }
}
