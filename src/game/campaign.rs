//! Campaign rules in the library: quotas, goal evaluation, and stars — the
//! logic the game shell drives with the mouse, factored out of `main.rs` so a
//! headless driver (the human-speed proof harness) can run the exact campaign
//! code the mouse drives, not a re-implementation of it.
//!
//! * [`Campaign`] — one in-flight campaign attempt: per-element quota (paint
//!   blocked at 0, erase refunds capped at initial), the goal evaluator, and
//!   the HUD strings. [`Campaign::paint`] / [`Campaign::erase`] are the shell's
//!   mouse paths verbatim (quota budgeting included);
//!   [`Campaign::evaluate`] settles the goal and awards stars.
//! * [`award_stars`] / [`award_survival_stars`] — the star rules (game plan
//!   §4.3 + B4 spec).
//! * [`start_campaign`] — load a level the way the game does: fresh
//!   deterministic board from the level data, quotas reset, goal evaluator
//!   built, camera parked at the level origin.
//! * [`load_campaign`] — scan `levels/*.json`, load and validate each, sort by
//!   (chapter, filename): the campaign's level order (the index the shell, the
//!   capture tool, and the proof harness all key levels by).
//! * [`PAUSE_HINT`] — the campaign opening-pause hint, library-resident so
//!   the game shell and the capture tool's paused-start picture read one
//!   constant and can never drift.
//!
//! Determinism: [`start_campaign`] goes through
//! [`levels::apply_level`] (reseed from `level.seed`) and every paint goes
//! through [`paint::paint_circle`] → [`World::spawn_at`], so same level + same
//! input ⇒ same result (see [`World::hash_deterministic`]).

use std::path::PathBuf;

use crate::game::goals::{GoalEvaluator, GoalOutcome, GoalSpec, StarThresholds, SurvivalStars};
use crate::game::levels::{apply_level, load_level, Level, PaletteEntry};
use crate::game::paint::{erase_player_circle, paint_circle};
use crate::game::runs;
use crate::map::ParticalType;
use crate::world::World;

/// The campaign opening-pause hint: the line the game shell draws under the
/// PAUSED indicator while a campaign level sits paused before its first tick
/// ("place material now, Space starts the clock"). Library-resident single
/// source of truth — `render::PAUSE_HINT` re-exports it for the shell, and
/// powder-capture's `--paused-start` picture draws this same constant, so the
/// hint can never drift between game and capture. FONT8X8-only text: the
/// font-coverage tests (render.rs and powder-capture) fail the build on an
/// uncovered character (the font has no em dash or arrow glyphs).
pub const PAUSE_HINT: &str = "Place now. Space starts.";

/// One in-flight campaign attempt.
pub struct Campaign {
    /// Index into the sorted level list.
    pub index: usize,
    /// Remaining quota per palette entry (painting is blocked at 0; refunds
    /// are capped at the initial quota, so this never goes negative).
    pub quota: Vec<i32>,
    /// Initial quota per palette entry — erase refunds cap here.
    pub initial_quota: Vec<u32>,
    /// Total quota across the palette (star slack rule, see [`award_stars`]).
    pub total_quota: u32,
    /// Goal evaluator for this attempt (rebuilt on start).
    pub evaluator: GoalEvaluator,
    /// Latest `InProgress` progress string — the HUD goal line.
    pub goal_text: String,
    /// Static objective statement ("what to do") for the HUD objective line.
    pub goal_objective: String,
    /// Latest `Lost` reason - the lose overlay line.
    pub lose_reason: String,
}

/// What a campaign goal evaluation settled on: [`GoalSettled::InProgress`]
/// leaves the HUD goal line refreshed on the [`Campaign`]; `Won` carries the
/// awarded stars (the shell records them in the save); `Lost` stores the
/// goal's reason on the [`Campaign`] for the lose overlay.
#[derive(Clone, Debug, PartialEq)]
pub enum GoalSettled {
    InProgress,
    Won { stars: u8 },
    Lost,
}

impl Campaign {
    /// Build the attempt state for `level`: quotas reset from the palette,
    /// goal evaluator built, HUD strings primed.
    pub fn new(index: usize, level: &Level) -> Self {
        let quota: Vec<i32> = level.palette.iter().map(|p| p.quota as i32).collect();
        let initial_quota: Vec<u32> = level.palette.iter().map(|p| p.quota).collect();
        let total_quota: u32 = initial_quota.iter().sum();
        let evaluator = GoalEvaluator::new(&level.goal, &level.zones);
        Campaign {
            index,
            quota,
            initial_quota,
            total_quota,
            evaluator,
            goal_text: String::new(),
            // The authored plain sentence when the level carries one; the goal
            // spec's generated text otherwise (never an internal zone id for
            // reworked levels).
            goal_objective: level.objective(),
            lose_reason: String::new(),
        }
    }

    /// Quota spent = initial - remaining, per entry (never negative).
    pub fn spent(&self) -> u32 {
        self.initial_quota
            .iter()
            .zip(self.quota.iter())
            .map(|(init, rem)| (*init as i32 - *rem).max(0) as u32)
            .sum()
    }

    /// The campaign mouse-paint path: paint the selected palette element at
    /// (`wx`, `wy`) with the given brush radius, capped at the element's
    /// remaining quota (blocked at 0). Returns the number of cells painted.
    pub fn paint(
        &mut self,
        world: &mut World,
        palette: &[PaletteEntry],
        selected: usize,
        wx: i32,
        wy: i32,
        radius: i32,
    ) -> u32 {
        // Paint costs quota; blocked at 0.
        if let Some(entry) = palette.get(selected) {
            let budget = self.quota[selected].max(0) as u32;
            let painted = paint_circle(world, wx, wy, entry.element.clone(), radius, Some(budget));
            self.quota[selected] -= painted as i32;
            painted
        } else {
            0
        }
    }

    /// The campaign mouse-erase path: erase the disc at (`wx`, `wy`) and
    /// refund the painted quota — one unit per erased palette element, capped
    /// at the initial quota (so erasing can never inflate a quota past what
    /// the level granted). Non-palette elements refund nothing. Returns the
    /// erased element types.
    ///
    /// The campaign erase rule: this undoes the player's own placement, never
    /// the level. [`crate::map::Partical::level_owned`] cells — the level's
    /// own placed material (the terrain [`apply_level`] spawns from the level
    /// data) — are immune ([`erase_player_circle`]), so right-clicking the
    /// level's fires (L2) or its EraseAll targets (L3/L6) cannot delete them
    /// and win a level without solving it. Player-painted, runtime-spawned
    /// and simulation-created cells stay erasable.
    pub fn erase(
        &mut self,
        world: &mut World,
        palette: &[PaletteEntry],
        wx: i32,
        wy: i32,
        radius: i32,
    ) -> Vec<ParticalType> {
        let erased = erase_player_circle(world, wx, wy, radius);
        for t in &erased {
            if let Some(i) = palette.iter().position(|p| &p.element == t) {
                self.quota[i] = (self.quota[i] + 1).min(self.initial_quota[i] as i32);
            }
        }
        erased
    }

    /// Evaluate the campaign goal once (the shell's cadence: every 10 ticks).
    /// Returns [`GoalSettled::InProgress`] while the goal runs (the HUD goal
    /// line is refreshed on `self`), `Won { stars }` on a win (stars awarded
    /// by the level's star rule), `Lost` on a loss (the reason stored on
    /// `self`). The shell records the win in the save; this function is pure
    /// against the save.
    pub fn evaluate(&mut self, world: &World, tick: u64, level: &Level) -> GoalSettled {
        let outcome = self
            .evaluator
            .evaluate(world, tick.min(u32::MAX as u64) as u32);
        match outcome {
            GoalOutcome::InProgress { progress } => {
                self.goal_text = progress;
                GoalSettled::InProgress
            }
            GoalOutcome::Won => {
                let ticks = tick;
                let spent = self.spent();
                // Fixed-tick survival levels with a survival table rate the win
                // by how much was preserved (skill), not by ticks — every such
                // win settles at `until_tick`, so the tick rule alone would hand
                // out 3★ for any win. KeepAlive rates the surviving protected
                // count; Contain rates the preserved body held in the level's
                // reservoir (the Dam's lake — geometry shared via `runs`).
                GoalSettled::Won {
                    stars: match (&level.goal, &level.survival_stars) {
                        (GoalSpec::KeepAlive { protect, .. }, Some(ss)) => {
                            award_survival_stars(count_element(world, protect), ss)
                        }
                        (GoalSpec::Contain { element, .. }, Some(ss)) => award_survival_stars(
                            count_element_in_rect(
                                world,
                                (
                                    runs::DAM_LAKE_X,
                                    runs::DAM_LAKE_Y,
                                    runs::DAM_LAKE_W,
                                    runs::DAM_LAKE_H,
                                ),
                                element,
                            ),
                            ss,
                        ),
                        _ => award_stars(ticks, &level.stars, self.total_quota, spent),
                    },
                }
            }
            GoalOutcome::Lost { reason } => {
                self.lose_reason = reason;
                GoalSettled::Lost
            }
        }
    }
}

/// Star rule (game plan §4.3 + B4 spec): 3★ requires finishing at or below
/// `stars.three` ticks AND leaving at least 10 % of the total palette quota
/// unspent. The slack rule is a documented design choice: it rewards solving
/// the level with material to spare, not just fast ticks (a speedrun that
/// burns every grain of sand earns 2★ at best). 2★/1★ come from the `two`/
/// `one` tick thresholds alone; every win earns at least 1★.
///
/// This is the *tick* rule — it cannot rate skill on fixed-tick goals
/// (`KeepAlive`/`Contain`), where every win settles at the same tick and
/// trivially reaches the 3★ tick. Such levels may instead carry a
/// [`SurvivalStars`] table (the level's `survival_stars` field), rated by
/// [`award_survival_stars`].
pub fn award_stars(ticks: u64, stars: &StarThresholds, total_quota: u32, spent: u32) -> u8 {
    let slack_ok = total_quota.saturating_sub(spent) * 10 >= total_quota;
    if ticks <= stars.three as u64 && slack_ok {
        3
    } else if ticks <= stars.two as u64 {
        2
    } else {
        1
    }
}

/// Star rule for fixed-tick survival wins (`KeepAlive` / `Contain`): rate
/// *how cleanly the goal was met* — the preserved element's count at the win
/// tick — instead of the (identical-for-every-win) tick. A `KeepAlive` win
/// already guarantees the goal's `min_count`; a `Contain` win's preserved
/// body is rated against the level's absolute thresholds. Either way every
/// win earns at least 1★; a near-pristine defence earns 3★. See
/// [`SurvivalStars`].
pub fn award_survival_stars(survived: usize, ss: &SurvivalStars) -> u8 {
    let survived = survived as u32;
    if survived >= ss.three {
        3
    } else if survived >= ss.two {
        2
    } else {
        1
    }
}

/// Count cells of `t` anywhere in the loaded world — used to rate a
/// fixed-tick win by how much of the protected element survived.
pub fn count_element(world: &World, t: &ParticalType) -> usize {
    world
        .chunks
        .values()
        .flat_map(|chunk| chunk.cells.iter())
        .filter(|p| &p.partical_type == t)
        .count()
}

/// Count cells of `t` inside a world rect `(x, y, w, h)` — used to rate a
/// fixed-tick `Contain` win by how much of the contained element is still
/// held in the level's reservoir (the Dam's lake; the rect is shared via
/// [`runs`]), not by how much of it escaped.
pub fn count_element_in_rect(world: &World, rect: (i32, i32, i32, i32), t: &ParticalType) -> usize {
    let (x, y, w, h) = rect;
    let mut n = 0usize;
    world.for_each_cell_in_rect(x, y, w, h, |_wx, _wy, p| {
        if &p.partical_type == t {
            n += 1;
        }
    });
    n
}

/// Start campaign level `idx` on `level`: fresh deterministic board from the
/// level data, quotas reset, goal evaluator built, camera parked at the level
/// origin (campaign levels fit one viewport).
///
/// Returns `None` if the level fails to apply (validated at load, so this
/// should not happen for loaded levels). Note: [`apply_level`] only pre-creates
/// chunks inside the level rect — front-ends that stream chunks around the
/// camera must keep stale on-disk chunks out of the way (the shell clears
/// `world/chunks/` before calling this; headless drivers should too).
pub fn start_campaign(world: &mut World, level: &Level, idx: usize) -> Option<Campaign> {
    if apply_level(world, level).is_err() {
        eprintln!("level {} failed to apply", level.name);
        return None;
    }
    // Levels fit one viewport: park the camera at the level origin.
    world.camera.x = 0.0;
    world.camera.y = 0.0;
    // Campaign levels are framed for the fixed viewport.
    world.update_active_chunks(
        crate::map::GRID_WIDTH as i32,
        crate::map::GRID_HEIGHT as i32,
    );
    Some(Campaign::new(idx, level))
}

/// Scan `levels/*.json`, load and validate each, sort by (chapter, filename).
///
/// Unreadable or invalid files are skipped rather than bricking the campaign;
/// the skipped count is surfaced on the level-select screen. Returns the
/// sorted levels plus the number of files that failed to load.
pub fn load_campaign() -> (Vec<Level>, usize) {
    let mut loaded: Vec<(u32, String, Level)> = Vec::new();
    let mut skipped = 0usize;
    if let Ok(entries) = std::fs::read_dir("levels") {
        let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match load_level(&path) {
                Ok(level) => {
                    // Order within a chapter follows the filename: the
                    // zero-padded numeric prefix (01-, 02-, ...) is the
                    // designed play order. Sorting by display *name* instead
                    // scrambles it alphabetically (First Rain, Pyre, The Dam,
                    // The Grove), breaking the tutorial progression.
                    let order = path
                        .file_name()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_string();
                    loaded.push((level.chapter, order, level));
                }
                Err(e) => {
                    eprintln!("skipping level {:?}: {}", path, e);
                    skipped += 1;
                }
            }
        }
    }
    loaded.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    (loaded.into_iter().map(|(_, _, l)| l).collect(), skipped)
}

// ---------------------------------------------------------------------------
// Tests — the campaign logic the mouse and the proof harness share
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::Chunk;
    use crate::game::goals::{GoalSpec, StarThresholds, Zone};
    use crate::game::levels::{PaletteEntry, Terrain};
    use crate::map::Partical;

    /// 64×32 test level: rock floor, one water-outlet zone, a ZoneFill goal,
    /// water + sand palette (mirrors the levels.rs sample).
    fn sample_level() -> Level {
        Level {
            name: "Test Level".into(),
            chapter: 1,
            size: (64, 32),
            seed: 0xC0FFEE,
            terrain: Terrain::Rle(vec![(ParticalType::Rock, 64), (ParticalType::Air, 64 * 31)]),
            zones: vec![Zone {
                id: "outlet".into(),
                x: 40,
                y: 0,
                w: 8,
                h: 8,
                label: None,
            }],
            goal: GoalSpec::ZoneFill {
                zone: "outlet".into(),
                element: ParticalType::Water,
                need: 2,
            },
            goal_sentence: None,
            palette: vec![
                PaletteEntry {
                    element: ParticalType::Water,
                    quota: 10,
                },
                PaletteEntry {
                    element: ParticalType::Sand,
                    quota: 5,
                },
            ],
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
    fn campaign_new_primes_quota_and_evaluator() {
        let level = sample_level();
        let camp = Campaign::new(3, &level);
        assert_eq!(camp.index, 3);
        assert_eq!(camp.quota, vec![10, 5]);
        assert_eq!(camp.initial_quota, vec![10, 5]);
        assert_eq!(camp.total_quota, 15);
        assert_eq!(camp.spent(), 0);
        // The authored objective falls back to the goal spec's text.
        assert!(camp.goal_objective.contains("outlet"));
    }

    #[test]
    fn campaign_paint_spends_quota_and_is_budget_capped() {
        let level = sample_level();
        let mut world = World::with_seed(0);
        world.chunks.insert((0, 0), Chunk::new_empty());
        let mut camp = Campaign::new(0, &level);

        // Radius-4 disc wants 45 water cells; the quota of 10 caps it.
        let painted = camp.paint(&mut world, &level.palette, 0, 10, 10, 4);
        assert_eq!(painted, 10);
        assert_eq!(camp.quota[0], 0);
        assert_eq!(camp.spent(), 10);
        // Exhausted quota blocks further painting.
        let painted = camp.paint(&mut world, &level.palette, 0, 20, 10, 4);
        assert_eq!(painted, 0);
        assert_eq!(camp.quota[0], 0);
        // A different palette entry keeps its own budget.
        let painted = camp.paint(&mut world, &level.palette, 1, 30, 10, 4);
        assert_eq!(painted, 5);
        assert_eq!(camp.quota[1], 0);
    }

    #[test]
    fn campaign_erase_refunds_capped_at_initial() {
        let level = sample_level();
        let mut world = World::with_seed(0);
        world.chunks.insert((0, 0), Chunk::new_empty());
        let mut camp = Campaign::new(0, &level);

        // Paint 3 water, then erase them: refund one per erased cell, capped
        // at the initial quota (never above it).
        camp.paint(&mut world, &level.palette, 0, 10, 10, 1);
        camp.paint(&mut world, &level.palette, 0, 11, 10, 1);
        camp.paint(&mut world, &level.palette, 0, 12, 10, 1);
        assert_eq!(camp.quota[0], 7);
        let erased = camp.erase(&mut world, &level.palette, 11, 10, 1);
        assert_eq!(erased, vec![ParticalType::Water]);
        assert_eq!(camp.quota[0], 8);

        // Erasing a non-palette element (terrain rock) refunds nothing.
        world.set_at(20, 10, Partical::new(ParticalType::Rock));
        let erased = camp.erase(&mut world, &level.palette, 20, 10, 1);
        assert_eq!(erased, vec![ParticalType::Rock]);
        assert_eq!(camp.quota, vec![8, 5]);

        // Refunds never exceed the initial quota: paint one water, erase it
        // twice (the cell is air the second time — nothing erased, no refund).
        camp.paint(&mut world, &level.palette, 0, 30, 10, 1);
        assert_eq!(camp.quota[0], 7);
        camp.erase(&mut world, &level.palette, 30, 10, 1);
        assert_eq!(camp.quota[0], 8);
        camp.erase(&mut world, &level.palette, 30, 10, 1);
        assert_eq!(camp.quota[0], 8);
    }

    #[test]
    fn campaign_evaluate_settles_zone_fill_with_stars() {
        let level = sample_level();
        let mut world = World::with_seed(0);
        // The zone (x 40–47) sits in chunk (1, 0) — load both chunks so the
        // zone rect's cells exist for the count.
        world.chunks.insert((0, 0), Chunk::new_empty());
        world.chunks.insert((1, 0), Chunk::new_empty());
        let mut camp = Campaign::new(0, &level);

        // In progress at first.
        assert_eq!(camp.evaluate(&world, 10, &level), GoalSettled::InProgress);
        assert!(camp.goal_text.contains("outlet"));

        // Two water in the zone: Won, tick 100 ≤ three (300) with slack ok.
        world.set_at(41, 1, Partical::new(ParticalType::Water));
        world.set_at(42, 1, Partical::new(ParticalType::Water));
        assert_eq!(
            camp.evaluate(&world, 100, &level),
            GoalSettled::Won { stars: 3 }
        );
    }

    #[test]
    fn award_stars_slack_rule() {
        let stars = StarThresholds {
            one: 600,
            two: 450,
            three: 300,
        };
        // Fast + slack ⇒ 3★.
        assert_eq!(award_stars(250, &stars, 100, 50), 3);
        // Fast but no slack (spent everything) ⇒ 2★.
        assert_eq!(award_stars(250, &stars, 100, 95), 2);
        // Middle band ⇒ 2★.
        assert_eq!(award_stars(400, &stars, 100, 0), 2);
        // Slow ⇒ 1★ (every win earns at least 1★).
        assert_eq!(award_stars(700, &stars, 100, 0), 1);
    }

    #[test]
    fn award_survival_stars_thresholds() {
        let ss = SurvivalStars {
            one: 300,
            two: 340,
            three: 365,
        };
        assert_eq!(award_survival_stars(370, &ss), 3);
        assert_eq!(award_survival_stars(350, &ss), 2);
        assert_eq!(award_survival_stars(310, &ss), 1);
        assert_eq!(award_survival_stars(100, &ss), 1);
    }

    #[test]
    fn start_campaign_applies_level_and_resets_quota() {
        let level = sample_level();
        let mut world = World::with_seed(0);
        // A stale chunk from a previous session must not survive the reset.
        world.chunks.insert((9, 9), Chunk::new_empty());
        let camp = start_campaign(&mut world, &level, 1).expect("level applies");
        assert_eq!(camp.index, 1);
        assert_eq!(camp.quota, vec![10, 5]);
        assert_eq!(world.tick, 0);
        assert_eq!(world.seed, level.seed);
        assert!(world.chunk((9, 9)).is_none());
        // Rock floor spawned by the RLE terrain.
        assert_eq!(
            world.get_at(0, 0).unwrap().partical_type,
            ParticalType::Rock
        );
    }

    #[test]
    fn load_campaign_is_sorted_and_reads_the_shipped_set() {
        let (levels, skipped) = load_campaign();
        assert_eq!(skipped, 0, "shipped levels must all load");
        assert!(!levels.is_empty());
        // Sorted by (chapter, filename): the chapter-1 tutorials come first in
        // play order, and the order is stable across calls.
        let names: Vec<&str> = levels.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            &names[..4.min(names.len())],
            ["First Rain", "The Grove", "Pyre", "The Dam"]
        );
        let (again, _) = load_campaign();
        let names2: Vec<&str> = again.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, names2);
    }

    // ------------------------------------------------------------------
    // The campaign erase rule: undo the player's placement, never the level.
    // ------------------------------------------------------------------

    /// A 64×32 test level whose terrain carries one Fire cell (the level's
    /// own placed fire) at (0, 1) — the erase-rule fixture.
    fn level_with_terrain_fire() -> Level {
        Level {
            name: "Fire Level".into(),
            chapter: 1,
            size: (64, 32),
            seed: 0xF1A3,
            terrain: Terrain::Rle(vec![
                (ParticalType::Rock, 64),
                (ParticalType::Fire, 1),
                (ParticalType::Air, 64 * 31 - 1),
            ]),
            zones: vec![Zone {
                id: "outlet".into(),
                x: 40,
                y: 0,
                w: 8,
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
    fn campaign_erase_undoes_the_players_own_placement() {
        // The undo half of the rule: material the player painted through the
        // campaign mouse path is erasable, and the erase refunds its quota.
        let level = sample_level();
        let mut world = World::with_seed(0);
        world.chunks.insert((0, 0), Chunk::new_empty());
        let mut camp = Campaign::new(0, &level);
        camp.paint(&mut world, &level.palette, 0, 10, 10, 1);
        camp.paint(&mut world, &level.palette, 0, 11, 10, 1);
        assert_eq!(camp.quota[0], 8);
        let erased = camp.erase(&mut world, &level.palette, 10, 10, 1);
        assert_eq!(erased, vec![ParticalType::Water]);
        assert_eq!(
            world.get_at(10, 10).unwrap().partical_type,
            ParticalType::Air
        );
        assert_eq!(camp.quota[0], 9);
        // The neighbour the player painted stays put (the disc was one cell).
        assert_eq!(
            world.get_at(11, 10).unwrap().partical_type,
            ParticalType::Water
        );
    }

    #[test]
    fn campaign_erase_refuses_level_owned_material() {
        // The immunity half of the rule: the level's own placed material
        // (apply_level terrain) cannot be erased — no sidestep that deletes a
        // level threat or an EraseAll target — while the player's own paint
        // right beside it stays undoable.
        let level = level_with_terrain_fire();
        let mut world = World::with_seed(0);
        let mut camp = start_campaign(&mut world, &level, 0).expect("level applies");
        // The terrain fire is level-owned: erasing over it deletes nothing.
        let erased = camp.erase(&mut world, &level.palette, 0, 1, 2);
        assert!(erased.is_empty(), "level fire must be immune: {:?}", erased);
        assert_eq!(
            world.get_at(0, 1).unwrap().partical_type,
            ParticalType::Fire
        );
        // A runtime-spawned (non-level) cell right beside it is still
        // erasable — the immunity is about level material, not the element.
        world.spawn_at(2, 1, ParticalType::Water);
        let erased = camp.erase(&mut world, &level.palette, 2, 1, 1);
        assert_eq!(erased, vec![ParticalType::Water]);
        // And the player's own paint elsewhere is undoable with its refund.
        camp.paint(&mut world, &level.palette, 0, 20, 20, 1);
        assert_eq!(camp.quota[0], 9);
        let erased = camp.erase(&mut world, &level.palette, 20, 20, 1);
        assert_eq!(erased, vec![ParticalType::Water]);
        assert_eq!(camp.quota[0], 10);
        // The terrain fire is untouched by all of the above.
        assert_eq!(
            world.get_at(0, 1).unwrap().partical_type,
            ParticalType::Fire
        );
    }

    #[test]
    fn l2_erase_sidestep_cannot_win_the_grove() {
        // The sidestep the rule exists to close: right-click-erase the level's
        // fires while the level sits paused (no tick runs, so the ignition
        // race never starts) and win the KeepAlive goal with the grove
        // intact. The campaign erase refuses the level's fires, the no-water
        // run still ends Lost — the sidestep cannot win L2.
        let (levels, skipped) = load_campaign();
        assert_eq!(skipped, 0);
        let level = &levels[1];
        assert_eq!(level.name, "The Grove");
        let mut world = World::with_seed(0);
        let mut camp = start_campaign(&mut world, level, 1).expect("level applies");
        let fires_before = count_element(&world, &ParticalType::Fire);
        assert!(fires_before > 0, "the grove level must carry fires");
        // The sidestep attempt: sweep right-click over every fire cell (and
        // the gaps between them) with a generous brush, while paused.
        for (fx, fy) in [(129, 7), (130, 7), (131, 7), (269, 7), (270, 7), (271, 7)] {
            camp.erase(&mut world, &level.palette, fx, fy, 2);
        }
        assert_eq!(
            count_element(&world, &ParticalType::Fire),
            fires_before,
            "the level's fires must survive the erase sweep"
        );
        // No water, no further input: the goal must still settle Lost (the
        // fires the erase could not delete burn the grove down).
        let until = match &level.goal {
            GoalSpec::KeepAlive { until_tick, .. } => *until_tick as u64,
            _ => unreachable!(),
        };
        let mut tick = 0u64;
        let mut settled_lost = false;
        while tick <= until {
            crate::sim::update(&mut world);
            tick += 1;
            if tick % 10 == 0 {
                if let GoalSettled::Lost = camp.evaluate(&world, tick, level) {
                    settled_lost = true;
                    break;
                }
            }
        }
        assert!(
            settled_lost,
            "the erase sidestep must not win L2: the no-water run had to end Lost"
        );
    }
}
