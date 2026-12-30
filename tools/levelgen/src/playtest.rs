//! Headless playtest: runs each chapter-1 level through the real engine
//! (`powder::world::World` + `powder::sim::update`) with scripted paints —
//! no SDL, no window, no input.
//!
//! Worlds are built with `World::with_seed(level.seed)` and fresh in-memory
//! chunks (never the on-disk `world/chunks/` state), and every paint goes
//! through `World::spawn_at`, so a scenario is fully deterministic given the
//! level seed: same level + same script ⇒ same result (the Phase 1
//! determinism gate).
//!
//! Level application here decodes the JSON RLE and spawns the terrain itself.
//! Once the engine's `powder::game::levels::load_level`/`apply_level` (task
//! A3) lands, this switches to the engine loader so the playtest exercises
//! the exact code path the game uses.

use powder::chunk::{Chunk, CHUNK_SIZE};
use powder::map::ParticalType;
use powder::sim::update;
use powder::world::World;

use crate::level::{decode_rle, LevelFile};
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
// World construction
// ---------------------------------------------------------------------------

/// Build a world covering `w × h` cells from a decoded terrain grid. Chunks
/// are fresh and in-memory only — the tool never reads or writes
/// `world/chunks/`, so results cannot be contaminated by on-disk state.
fn build_world(seed: u64, w: usize, h: usize, cells: &[ParticalType]) -> World {
    let mut world = World::with_seed(seed);
    let cs = CHUNK_SIZE as i32;
    let (wi, hi) = (w as i32, h as i32);
    for cx in 0..=(wi - 1) / cs {
        for cy in 0..=(hi - 1) / cs {
            world.chunks.insert((cx, cy), Chunk::new_empty());
        }
    }
    for (i, t) in cells.iter().enumerate() {
        if matches!(t, ParticalType::Air) {
            continue;
        }
        let x = (i % w) as i32;
        let y = (i / w) as i32;
        world.spawn_at(x, y, t.clone());
    }
    world
}

fn build_world_from_level(level: &LevelFile) -> World {
    let cells = decode_rle(level)
        .unwrap_or_else(|e| panic!("level '{}' does not decode: {}", level.name, e));
    build_world(level.seed, level.size[0] as usize, level.size[1] as usize, &cells)
}

fn build_world_from_grid(grid: &Grid, seed: u64) -> World {
    build_world(seed, grid.w, grid.h, &grid.cells)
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
/// (Phase 1 task A2)? Probe: one fire with water neighbour, run a few ticks;
/// the fire cell must no longer hold Fire.
fn probe_extinguish_rule() -> bool {
    let mut world = World::with_seed(7);
    world.chunks.insert((0, 0), Chunk::new_empty());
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
// Scenarios
// ---------------------------------------------------------------------------

/// L1: pour the whole water quota into the basin; the outlet zone must reach
/// `need` water within par (and hold it — falling water passing through the
/// zone must not count as a false win).
fn scenario_first_rain(level: &LevelFile) -> Outcome {
    let mut world = build_world_from_level(level);
    let pour_x = 455;
    let pour_y = 50;
    let quota = level
        .palette
        .iter()
        .find(|p| p.element == "Water")
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let need = match &level.goal {
        crate::level::Goal::ZoneFill { need, .. } => *need as usize,
        _ => unreachable!(),
    };
    let mut peak = 0usize;
    let mut settled_at: Option<u64> = None;
    let mut reached_at: Option<(u64, usize)> = None;
    let max_ticks = 600u64;
    for tick in 0..=max_ticks {
        if tick < quota {
            world.spawn_at(pour_x, pour_y, ParticalType::Water);
        }
        update(&mut world);
        let z = count_in_rect(&world, 430, 4, 50, 16, &ParticalType::Water);
        peak = peak.max(z);
        match reached_at {
            None => {
                if z >= need {
                    reached_at = Some((tick, z));
                }
            }
            Some((start, _)) => {
                if z < need {
                    reached_at = None; // dropped back — not settled
                } else if settled_at.is_none() && tick - start >= 30 {
                    settled_at = Some(start); // held ≥ need for 30 ticks
                }
            }
        }
        if let Some(s) = settled_at {
            if tick > s + 60 {
                break;
            }
        }
    }
    let water_left = quota.saturating_sub((count_type(&world, &ParticalType::Water) as u64).min(quota));
    match settled_at {
        Some(t) if t <= level.par_ticks => Outcome {
            status: Status::Pass,
            details: format!(
                "outlet held ≥{} water from tick {} (par {}); peak {}; water remaining ~{}",
                need, t, level.par_ticks, peak, water_left
            ),
        },
        Some(t) => Outcome {
            status: Status::Fail,
            details: format!(
                "outlet held ≥{} water from tick {} but par is {}",
                need, t, level.par_ticks
            ),
        },
        None => Outcome {
            status: Status::Fail,
            details: format!(
                "outlet never held ≥{} water (peak {} of {} poured)",
                need, peak, quota
            ),
        },
    }
}

/// L2 lose condition: no water at all — the fires must burn enough wood to
/// drop the count below `min_count` by `until_tick`.
fn scenario_grove_no_water(level: &LevelFile) -> Outcome {
    let mut world = build_world_from_level(level);
    let (min_count, until) = match &level.goal {
        crate::level::Goal::KeepAlive {
            min_count,
            until_tick,
            ..
        } => (*min_count as usize, *until_tick),
        _ => unreachable!(),
    };
    let wood_start = count_type(&world, &ParticalType::Wood);
    let mut traj: Vec<String> = Vec::new();
    for tick in 0..=until {
        update(&mut world);
        if tick % 200 == 0 {
            traj.push(format!("t{}:{}", tick, count_type(&world, &ParticalType::Wood)));
        }
    }
    let wood_end = count_type(&world, &ParticalType::Wood);
    if wood_end < min_count {
        Outcome {
            status: Status::Pass,
            details: format!(
                "no water: wood {} → {} by tick {} (< {} ⇒ losable) [{}]",
                wood_start, wood_end, until, min_count, traj.join(" ")
            ),
        }
    } else {
        Outcome {
            status: Status::Fail,
            details: format!(
                "no water: wood stayed {} ≥ {} — level is not losable [{}]",
                wood_end, min_count, traj.join(" ")
            ),
        }
    }
}

/// L2 win condition: spend the water quota on the threatened column bases;
/// wood must stay ≥ `min_count` at `until_tick`. Requires the engine's
/// water-extinguishes-fire rule (task A2) — reported PENDING without it.
fn scenario_grove_water(level: &LevelFile, extinguish_rule: bool) -> Outcome {
    let mut world = build_world_from_level(level);
    let (min_count, until) = match &level.goal {
        crate::level::Goal::KeepAlive {
            min_count,
            until_tick,
            ..
        } => (*min_count as usize, *until_tick),
        _ => unreachable!(),
    };
    // Pour spots flank columns 2 (x 130) and 4 (x 270); water falls to the
    // floor and spreads to the fire lines at y 7.
    let spots = [(127, 10), (133, 10), (267, 10), (273, 10)];
    let quota = level
        .palette
        .iter()
        .find(|p| p.element == "Water")
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let mut poured = 0u64;
    for tick in 0..=until {
        if tick < 100 && tick % 4 == 0 && poured < quota {
            let (sx, sy) = spots[(tick / 4) as usize % spots.len()];
            world.spawn_at(sx, sy, ParticalType::Water);
            poured += 1;
        }
        update(&mut world);
    }
    let wood_end = count_type(&world, &ParticalType::Wood);
    if !extinguish_rule {
        return Outcome {
            status: Status::Pending,
            details: format!(
                "water script ran ({} poured); wood {} at tick {} — cannot judge until the \
                 engine's water-extinguishes-fire rule (A2) lands",
                poured, wood_end, until
            ),
        };
    }
    if wood_end >= min_count {
        Outcome {
            status: Status::Pass,
            details: format!(
                "water spent ({} of {}): wood {} ≥ {} at tick {} ⇒ winnable",
                poured, quota, wood_end, min_count, until
            ),
        }
    } else {
        Outcome {
            status: Status::Fail,
            details: format!(
                "water spent ({} of {}): wood {} < {} at tick {} — quota too small or fires \
                 spread too fast",
                poured, quota, wood_end, min_count, until
            ),
        }
    }
}

/// L3 core: place fires at ignition points; every wood cell must burn away,
/// and the report gives the tick it completes.
fn erase_scenario(
    world: &mut World,
    fire_points: &[(i32, i32)],
    max_ticks: u64,
    par: u64,
) -> Outcome {
    let wood_start = count_type(world, &ParticalType::Wood);
    for (x, y) in fire_points {
        world.spawn_at(*x, *y, ParticalType::Fire);
    }
    let mut traj: Vec<String> = Vec::new();
    let mut burn_tick: Option<u64> = None;
    for tick in 0..=max_ticks {
        update(world);
        let wood = count_type(world, &ParticalType::Wood);
        if tick % 200 == 0 {
            traj.push(format!("t{}:{}", tick, wood));
        }
        if wood == 0 {
            burn_tick = Some(tick);
            break;
        }
    }
    match burn_tick {
        Some(t) if t <= par => Outcome {
            status: Status::Pass,
            details: format!(
                "all {} wood burned by tick {} (par {}) [{}]",
                wood_start, t, par, traj.join(" ")
            ),
        },
        Some(t) => Outcome {
            status: Status::Fail,
            details: format!(
                "all wood burned by tick {} but par is {} (slow chain) [{}]",
                t, par, traj.join(" ")
            ),
        },
        None => Outcome {
            status: Status::Fail,
            details: format!(
                "wood not erased within {} ticks (started {}) [{}]",
                max_ticks,
                wood_start,
                traj.join(" ")
            ),
        },
    }
}

/// L3 (shipped level): run the erase scenario against the level JSON itself.
fn scenario_pyre(level: &LevelFile) -> Outcome {
    let mut world = build_world_from_level(level);
    erase_scenario(
        &mut world,
        &levels::PYRE_FIRE_POINTS,
        2000,
        level.par_ticks,
    )
}

/// L4 lose condition: no dam — lake water draining through the breach must
/// reach the protected zone within `until_tick`.
fn scenario_dam_no_dam(level: &LevelFile) -> Outcome {
    let mut world = build_world_from_level(level);
    let until = match &level.goal {
        crate::level::Goal::Contain { until_tick, .. } => *until_tick,
        _ => unreachable!(),
    };
    let mut entry: Option<u64> = None;
    for tick in 0..=until {
        update(&mut world);
        if count_in_rect(&world, 400, 4, 60, 30, &ParticalType::Water) > 0 {
            entry = Some(tick);
            break;
        }
    }
    match entry {
        Some(t) => Outcome {
            status: Status::Pass,
            details: format!(
                "no dam: water entered the protected zone at tick {} (≤ {} ⇒ losable)",
                t, until
            ),
        },
        None => Outcome {
            status: Status::Fail,
            details: format!(
                "no dam: water never entered the zone within {} ticks — level is not losable",
                until
            ),
        },
    }
}

/// L4 win condition: a scripted dam wall (rock y 4–33 + wood y 34–73 at
/// x 320, built at tick 20) must keep water out of the zone for `until_tick`.
fn scenario_dam_with_dam(level: &LevelFile) -> Outcome {
    let mut world = build_world_from_level(level);
    let until = match &level.goal {
        crate::level::Goal::Contain { until_tick, .. } => *until_tick,
        _ => unreachable!(),
    };
    let mut entry: Option<u64> = None;
    for tick in 0..=until {
        if tick == 20 {
            for y in 4..=33 {
                world.spawn_at(320, y, ParticalType::Rock);
            }
            for y in 34..=73 {
                world.spawn_at(320, y, ParticalType::Wood);
            }
        }
        update(&mut world);
        if count_in_rect(&world, 400, 4, 60, 30, &ParticalType::Water) > 0 {
            entry = Some(tick);
            break;
        }
    }
    match entry {
        None => Outcome {
            status: Status::Pass,
            details: format!(
                "scripted dam at x 320 held: no water in the zone for {} ticks ⇒ winnable",
                until
            ),
        },
        Some(t) => Outcome {
            status: Status::Fail,
            details: format!(
                "scripted dam leaked: water entered the zone at tick {} — geometry or quota \
                 needs tuning",
                t
            ),
        },
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

pub fn run(args: &[String]) {
    let mut level_filter: Option<usize> = None;
    let mut pyre_spec = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--level" => {
                level_filter = args.get(i + 1).and_then(|s| s.parse().ok());
                i += 2;
            }
            "--pyre-spec" => {
                pyre_spec = true;
                i += 1;
            }
            _ => i += 1,
        }
    }

    let extinguish_rule = probe_extinguish_rule();
    println!(
        "engine probe: water-extinguishes-fire rule (A2): {}",
        if extinguish_rule { "present" } else { "MISSING (L2 water scenario will be PENDING)" }
    );
    println!();

    let root = crate::find_repo_root();
    let levels_dir = root.join("levels");
    let mut any_fail = false;

    if pyre_spec {
        // Baseline experiment: the brief's original sparse lattice, to document
        // why L3 was retuned. Not a shipped level.
        println!("== L3 baseline: spec lattice (beams x 40–360, posts every 80) ==");
        let grid = levels::pyre_spec_grid();
        let wood = grid.count(&ParticalType::Wood);
        let mut world = build_world_from_grid(&grid, 303);
        let out = erase_scenario(
            &mut world,
            &levels::PYRE_SPEC_FIRE_POINTS,
            6000,
            u64::MAX, // report-only baseline: no par judgement
        );
        println!(
            "  {} wood cells; {} — {}",
            wood,
            out.status.label(),
            out.details
        );
        println!();
        return;
    }

    let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(&levels_dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {}", levels_dir.display(), e))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "json").unwrap_or(false))
        .collect();
    entries.sort();
    if entries.is_empty() {
        eprintln!("no level JSONs in {} — run `levelgen generate` first", levels_dir.display());
        std::process::exit(1);
    }

    for path in entries {
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {}", path.display(), e));
        let level: LevelFile = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("{} does not parse: {}", path.display(), e));
        let idx = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.split('-').next())
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        if let Some(f) = level_filter {
            if idx != f {
                continue;
            }
        }

        println!("== L{} {} ({}) ==", idx, level.name, path.display());
        let scenarios: Vec<(&str, Outcome)> = match idx {
            1 => vec![("pour-into-basin", scenario_first_rain(&level))],
            2 => vec![
                ("no-water (must be losable)", scenario_grove_no_water(&level)),
                (
                    "water-spent (must be winnable)",
                    scenario_grove_water(&level, extinguish_rule),
                ),
            ],
            3 => vec![("ignite-5-fires", scenario_pyre(&level))],
            4 => vec![
                ("no-dam (must be losable)", scenario_dam_no_dam(&level)),
                ("scripted-dam (must be winnable)", scenario_dam_with_dam(&level)),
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
        std::process::exit(1);
    }
}
