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
use powder::map::ParticalType;
use powder::sim::update;
use powder::world::World;

use crate::levels::{self, Grid};

#[derive(PartialEq, Clone, Copy)]
pub enum Status {
    Pass,
    Fail,
    Pending,
}

impl Status {
    fn label(&self) -> &'static str {
        match self {
            Status::Pass => "PASS",
            Status::Fail => "FAIL",
            Status::Pending => "PENDING-ENGINE",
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

/// L1: pour the whole water quota into the basin; the outlet zone must reach
/// `need` water within par. Two judgements are reported: the engine's
/// `ZoneFill` win tick, and a stricter "settled" tick (count held ≥ need for
/// 30 consecutive ticks — falling water passing through the zone must not
/// score a false win).
fn scenario_first_rain(level: &Level) -> Outcome {
    let mut world = build_world(level);
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Water)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let need = match &level.goal {
        powder::game::goals::GoalSpec::ZoneFill { need, .. } => *need,
        _ => unreachable!(),
    };
    let mut peak = 0usize;
    let mut engine_won: Option<u32> = None;
    let mut settled_at: Option<u32> = None;
    let mut reached: Option<(u32, usize)> = None;
    for tick in 0..=600u32 {
        if (tick as u64) < quota {
            world.spawn_at(455, 50, ParticalType::Water);
        }
        update(&mut world);
        let z = count_in_rect(&world, 430, 4, 50, 16, &ParticalType::Water);
        peak = peak.max(z);
        if engine_won.is_none() {
            if let GoalOutcome::Won = ev.evaluate(&world, tick) {
                engine_won = Some(tick);
            }
        }
        match reached {
            None => {
                if z >= need {
                    reached = Some((tick, z));
                }
            }
            Some((start, _)) => {
                if z < need {
                    reached = None; // dropped back — not settled
                } else if settled_at.is_none() && tick - start >= 30 {
                    settled_at = Some(start); // held ≥ need for 30 ticks
                }
            }
        }
        if engine_won.is_some() && settled_at.is_some() && tick > settled_at.unwrap() + 60 {
            break;
        }
    }
    let water_left =
        quota.saturating_sub((count_type(&world, &ParticalType::Water) as u64).min(quota));
    let settled_txt = match settled_at {
        Some(t) => format!("settled (held 30 ticks) from tick {}", t),
        None => "never settled".to_string(),
    };
    match engine_won {
        Some(t) if t <= level.par_ticks => Outcome {
            status: Status::Pass,
            details: format!(
                "engine ZoneFill won at tick {} (par {}); {}; peak {}; water left ~{}",
                t, level.par_ticks, settled_txt, peak, water_left
            ),
        },
        Some(t) => Outcome {
            status: Status::Fail,
            details: format!(
                "engine ZoneFill won at tick {} but par is {}",
                t, level.par_ticks
            ),
        },
        None => Outcome {
            status: Status::Fail,
            details: format!(
                "outlet never reached {} water (peak {} of {} poured); {}",
                need, peak, quota, settled_txt
            ),
        },
    }
}

/// L2: run the KeepAlive goal to `until_tick`. With no water the fires must
/// burn enough wood to trigger the loss (level losable); spending the water
/// quota on the threatened column bases must keep wood ≥ min_count (level
/// winnable). Requires the engine's water-extinguishes-fire rule (A2) for the
/// water run — reported PENDING without it.
fn scenario_grove(level: &Level, use_water: bool, extinguish_rule: bool) -> Outcome {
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
    // Two-phase firefight (the engine's rule does all the work — no water is
    // ever painted onto a fire cell):
    //  * tick 0: water beside the fire lines snuffs the OUTER fires (the fire
    //    sees the adjacent water on the same tick).
    //  * ticks 2–6: the outer fire cells are now Air; water painted there is
    //    adjacent to the CENTRE fires and snuffs those too.
    // (Water poured in isolation freezes on a flat floor — |vx|=1 gives a
    //  diagonal destination the floor blocks — so flowing water to the centre
    //  is not an option; adjacency painting is what a player does anyway.)
    let side_spots = [(128, 7), (132, 7), (268, 7), (272, 7)];
    let inner_spots = [(129, 7), (131, 7), (269, 7), (271, 7)];
    let quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Water)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let mut poured = 0u64;
    let mut traj: Vec<String> = Vec::new();
    for tick in 0..=until {
        if use_water && poured < quota {
            let spots: Option<&[(i32, i32)]> = if tick == 0 {
                Some(&side_spots)
            } else if tick == 2 || tick == 4 || tick == 6 {
                Some(&inner_spots)
            } else {
                None
            };
            if let Some(spots) = spots {
                for (sx, sy) in spots {
                    world.spawn_at(*sx, *sy, ParticalType::Water);
                    poured += 1;
                }
            }
        }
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
                if use_water {
                    return Outcome {
                        status: if extinguish_rule {
                            Status::Fail
                        } else {
                            Status::Pending
                        },
                        details: format!(
                            "water spent ({} of {}): Lost at tick {} — {} [wood {} → {}; {}]",
                            poured,
                            quota,
                            tick,
                            reason,
                            wood_start,
                            wood,
                            traj.join(" ")
                        ),
                    };
                }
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
                if use_water {
                    return Outcome {
                        status: Status::Pass,
                        details: format!(
                            "water spent ({} of {}): Won at tick {} with wood {} → {} ≥ {} ⇒ winnable [{}]",
                            poured, quota, tick, wood_start, wood, min_count, traj.join(" ")
                        ),
                    };
                }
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

/// L3 (shipped level): run the erase scenario against the level JSON itself;
/// pass when every wood cell burns within par.
fn scenario_pyre(level: &Level) -> Outcome {
    let mut world = build_world(level);
    let (details, burn_tick) = erase_scenario(&mut world, level, &levels::PYRE_FIRE_POINTS, 2000);
    match burn_tick {
        Some(t) if t <= level.par_ticks => Outcome {
            status: Status::Pass,
            details: format!(
                "all wood burned by tick {} (par {}) — {}",
                t, level.par_ticks, details
            ),
        },
        Some(t) => Outcome {
            status: Status::Fail,
            details: format!(
                "all wood burned by tick {} but par is {} (slow chain) — {}",
                t, level.par_ticks, details
            ),
        },
        None => Outcome {
            status: Status::Fail,
            details: format!("wood not erased within 2000 ticks — {}", details),
        },
    }
}

/// L4: run the Contain goal to `until_tick`. With no dam the draining lake
/// must reach the protected zone (loss ⇒ losable); with a scripted mouth plug
/// (rock filling the conduit mouth, built at tick 20) water must never enter
/// (win ⇒ winnable).
fn scenario_dam(level: &Level, build_dam: bool) -> Outcome {
    let mut world = build_world(level);
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let until = match &level.goal {
        powder::game::goals::GoalSpec::Contain { until_tick, .. } => *until_tick as u32,
        _ => unreachable!(),
    };
    for tick in 0..=until {
        if build_dam && tick == 20 {
            // Plug the conduit mouth: rock fills the wall opening y 4–28
            // (25 cells of the 30 rock quota).
            for y in 4..=28 {
                world.spawn_at(150, y, ParticalType::Rock);
            }
        }
        update(&mut world);
        match ev.evaluate(&world, tick) {
            GoalOutcome::Lost { reason } => {
                if build_dam {
                    return Outcome {
                        status: Status::Fail,
                        details: format!(
                            "scripted mouth plug leaked: Lost at tick {} — {} (geometry \
                             or quota needs tuning)",
                            tick, reason
                        ),
                    };
                }
                return Outcome {
                    status: Status::Pass,
                    details: format!(
                        "no dam: Lost at tick {} — {} (water reached the zone ⇒ losable)",
                        tick, reason
                    ),
                };
            }
            GoalOutcome::Won => {
                if build_dam {
                    return Outcome {
                        status: Status::Pass,
                        details: format!(
                            "scripted mouth plug held: Won at tick {} — water never \
                             entered the zone ⇒ winnable",
                            tick
                        ),
                    };
                }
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
            "MISSING (L2 water scenario will be PENDING)"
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
            1 => vec![("pour-into-basin", scenario_first_rain(&level))],
            2 => vec![
                (
                    "no-water (must be losable)",
                    scenario_grove(&level, false, extinguish_rule),
                ),
                (
                    "water-spent (must be winnable)",
                    scenario_grove(&level, true, extinguish_rule),
                ),
            ],
            3 => vec![("ignite-5-fires", scenario_pyre(&level))],
            4 => vec![
                ("no-dam (must be losable)", scenario_dam(&level, false)),
                (
                    "scripted-dam (must be winnable)",
                    scenario_dam(&level, true),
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
        }],
        goal: GoalSpec::Contain {
            element: ParticalType::Water,
            zone: "protected".into(),
            until_tick: 800,
        },
        palette: vec![],
        par_ticks: 800,
        stars: StarThresholds {
            one: 1000,
            two: 900,
            three: 800,
        },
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
        palette: vec![],
        par_ticks: 800,
        stars: powder::game::goals::StarThresholds {
            one: 1000,
            two: 900,
            three: 800,
        },
    }
}
