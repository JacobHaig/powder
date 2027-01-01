//! Goal specs, zones, and the win/lose evaluator.
//!
//! A [`GoalSpec`] describes what the player must achieve; a [`GoalEvaluator`]
//! is constructed once per level attempt (with the level's zones) and called
//! once per evaluated tick by the front-end (which decides the cadence, e.g.
//! every 10 ticks). Evaluation is read-only against the [`World`]: it counts
//! cells via the additive iteration API ([`World::for_each_cell_in_rect`] for
//! zones, direct chunk iteration for world-wide counts) and never mutates.
//!
//! Zones are axis-aligned rects in world coordinates (y UP). A zone covers
//! cells `x in [x, x+w)`, `y in [y, y+h)`.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::map::ParticalType;
use crate::world::World;

/// An axis-aligned objective rectangle in world coordinates (y UP).
///
/// Covers cells `x in [x, x+w)`, `y in [y, y+h)`. Zones are referenced from
/// [`GoalSpec`] variants by `id`; the level file defines them and the
/// front-end draws a tinted overlay so the player sees the objective area.
///
/// `label` is an optional player-facing display name: when present the
/// front-end draws it on the board over the zone and the goal progress
/// strings use it instead of the internal `id` (which must never leak into
/// the HUD). Absent ⇒ the id is shown, as before.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Zone {
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl Zone {
    /// The zone's player-facing display name: the authored `label` when the
    /// level file carries one, otherwise the zone id title-cased ("outlet" ⇒
    /// "Outlet"). The board overlay draws this over *every* zone, so a label
    /// is visible wherever a zone exists even when the level file has no
    /// explicit one — the id itself never reaches the screen raw.
    pub fn display_label(&self) -> String {
        match &self.label {
            Some(l) if !l.trim().is_empty() => l.clone(),
            _ => {
                let mut chars: Vec<char> = self.id.chars().collect();
                if let Some(first) = chars.first_mut() {
                    *first = first.to_ascii_uppercase();
                }
                chars.into_iter().collect()
            }
        }
    }
}

/// What the player must achieve in a level.
///
/// Serialises as a tagged JSON object, e.g.
/// `{"ZoneFill": {"zone": "outlet", "element": "Water", "need": 40}}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum GoalSpec {
    /// Get at least `need` cells of `element` inside the zone `zone`.
    ZoneFill {
        zone: String,
        element: ParticalType,
        need: usize,
    },
    /// Keep at least `min_count` cells of `protect` alive until `until_tick`.
    /// Losing a protected cell below the threshold loses the level immediately.
    KeepAlive {
        protect: ParticalType,
        min_count: usize,
        until_tick: u32,
    },
    /// Erase every cell of `element` from the world.
    EraseAll { element: ParticalType },
    /// Keep `element` out of the zone `zone` until `until_tick`. One cell
    /// entering the zone loses the level immediately.
    Contain {
        element: ParticalType,
        zone: String,
        until_tick: u32,
    },
    /// Grow at least `need` cells of `element` (Phase 2 — Plant). Defined
    /// now so the format is stable; unused by Phase 1 levels.
    GrowTo { element: ParticalType, need: usize },
    /// Create at least `need` cells of `target` (Phase 2 — transmutation).
    /// Defined now so the format is stable; unused by Phase 1 levels.
    Transform { target: ParticalType, need: usize },
}

impl GoalSpec {
    /// A short player-facing statement of what the level asks for - the HUD
    /// objective line. Distinct from the live progress strings produced by
    /// [`GoalEvaluator::evaluate`]: this says *what to do*, those say *how
    /// you are doing*. Rendered by the shell above the live progress.
    pub fn objective(&self) -> String {
        match self {
            GoalSpec::ZoneFill {
                zone,
                element,
                need,
                ..
            } => format!("Fill '{}' with {} {}", zone, need, element.name()),
            GoalSpec::KeepAlive {
                protect,
                min_count,
                until_tick,
            } => format!(
                "Keep {}+ {} alive until tick {}",
                min_count,
                protect.name(),
                until_tick
            ),
            GoalSpec::EraseAll { element } => format!("Erase all {}", element.name()),
            GoalSpec::Contain {
                element,
                zone,
                until_tick,
            } => format!(
                "Keep {} out of '{}' until tick {}",
                element.name(),
                zone,
                until_tick
            ),
            GoalSpec::GrowTo { element, need } => format!("Grow {} {}", need, element.name()),
            GoalSpec::Transform { target, need } => format!("Create {} {}", need, target.name()),
        }
    }
}

/// Result of evaluating a goal at one tick.
#[derive(Clone, Debug)]
pub enum GoalOutcome {
    /// Goal not yet settled; `progress` is a short human-readable status
    /// (e.g. "23/40 Water in 'outlet'") for the HUD goal line.
    InProgress { progress: String },
    /// Goal achieved.
    Won,
    /// Goal failed; `reason` explains why (for the lose overlay).
    Lost { reason: String },
}

/// Tick thresholds for the three star ratings. A level's stars are awarded by
/// comparing ticks used against these (fewer ticks ⇒ more stars); the shell
/// decides the exact award rule.
///
/// Note: for fixed-tick goals (`KeepAlive`, `Contain`) every win settles at
/// the same tick, so tick thresholds alone cannot rate skill — such levels
/// may carry a [`SurvivalStars`] table instead (the level's `survival_stars`
/// field), which the shell rates by the preserved count.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StarThresholds {
    pub one: u32,
    pub two: u32,
    pub three: u32,
}

/// Minimum-count thresholds for rating a fixed-tick survival win
/// (`KeepAlive` / `Contain`) by *how cleanly the goal was met* instead of by
/// ticks: at the win tick the preserved element's count is compared against
/// these. A `KeepAlive` win already guarantees `min_count` survivors, so
/// `one` should sit at (or just above) `min_count`; a `Contain` win has no
/// `min_count`, so its thresholds are absolute preserved-count minimums (the
/// Dam rates the lake body still held). Either way every win earns at least
/// 1★, while a near-pristine defence (almost nothing lost) earns 3★. Stars
/// reflect skill, not mere survival.
///
/// Award rule (shell side): 3★ if count ≥ `three`, 2★ if count ≥ `two`,
/// otherwise 1★.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SurvivalStars {
    pub one: u32,
    pub two: u32,
    pub three: u32,
}

/// Evaluates a [`GoalSpec`] against the world, once per evaluated tick.
///
/// Constructed once per level attempt with the goal and the level's zones:
/// zone ids referenced by the goal are resolved to rects here. An id the goal
/// references but that no zone provides makes [`GoalEvaluator::evaluate`]
/// return [`GoalOutcome::Lost`] naming the id — it never panics.
///
/// Outcomes are sticky: once a goal has been Won or Lost, later `evaluate`
/// calls keep returning that outcome (the front-end stops evaluating on win /
/// lose anyway; stickiness keeps double-evaluation harmless).
pub struct GoalEvaluator {
    goal: GoalSpec,
    /// Zone id -> rect, resolved at construction.
    zones: HashMap<String, (i32, i32, i32, i32)>,
    /// Zone id -> player-facing label (only zones that carry one), used by the
    /// progress strings so internal ids never leak into the HUD.
    zone_labels: HashMap<String, String>,
    /// Sticky final outcome once settled.
    settled: Option<GoalOutcome>,
}

impl GoalEvaluator {
    /// Build an evaluator for `goal`, resolving zone ids against `zones`.
    ///
    /// Pass an empty slice for zoneless goals (KeepAlive, EraseAll, GrowTo,
    /// Transform). Zone ids are resolved here; a zoneless-goal check happens
    /// at evaluate time (unknown id ⇒ Lost, never panic).
    pub fn new(goal: &GoalSpec, zones: &[Zone]) -> Self {
        let zone_labels: HashMap<String, String> = zones
            .iter()
            .filter_map(|z| z.label.as_ref().map(|l| (z.id.clone(), l.clone())))
            .collect();
        let zones: HashMap<String, (i32, i32, i32, i32)> = zones
            .iter()
            .map(|z| (z.id.clone(), (z.x, z.y, z.w, z.h)))
            .collect();
        GoalEvaluator {
            goal: goal.clone(),
            zones,
            zone_labels,
            settled: None,
        }
    }

    /// How a zone is named in player-facing progress strings: its display
    /// label when the level defines one, otherwise the quoted internal id
    /// (the pre-label behaviour).
    fn zone_name(&self, id: &str) -> String {
        match self.zone_labels.get(id) {
            Some(label) => label.clone(),
            None => format!("'{}'", id),
        }
    }

    /// Evaluate the goal once. Call once per evaluated tick (the shell decides
    /// the cadence, e.g. every 10 ticks).
    ///
    /// * `ZoneFill` / `GrowTo` / `Transform`: Won when the count reaches
    ///   `need`.
    /// * `EraseAll`: Won when the count reaches 0.
    /// * `KeepAlive` / `Contain`: Lost immediately on violation; Won at
    ///   `tick >= until_tick` if the condition held.
    pub fn evaluate(&mut self, world: &World, tick: u32) -> GoalOutcome {
        if let Some(outcome) = &self.settled {
            return outcome.clone();
        }
        let outcome = self.evaluate_tick(world, tick);
        if !matches!(outcome, GoalOutcome::InProgress { .. }) {
            self.settled = Some(outcome.clone());
        }
        outcome
    }

    fn evaluate_tick(&self, world: &World, tick: u32) -> GoalOutcome {
        match &self.goal {
            GoalSpec::ZoneFill {
                zone,
                element,
                need,
            } => {
                let Some(rect) = self.zone_rect(zone) else {
                    return GoalOutcome::Lost {
                        reason: format!("zone '{}' is not defined in the level", zone),
                    };
                };
                let count = self.count_in_zone(world, rect, element);
                if count >= *need {
                    GoalOutcome::Won
                } else {
                    GoalOutcome::InProgress {
                        progress: format!(
                            "{}/{} {} in {}",
                            count,
                            need,
                            element.name(),
                            self.zone_name(zone)
                        ),
                    }
                }
            }
            GoalSpec::KeepAlive {
                protect,
                min_count,
                until_tick,
            } => {
                let count = self.count_world(world, protect);
                if count < *min_count {
                    GoalOutcome::Lost {
                        reason: format!(
                            "only {} {} cells left — {} needed to hold",
                            count,
                            protect.name(),
                            min_count
                        ),
                    }
                } else if tick >= *until_tick {
                    GoalOutcome::Won
                } else {
                    GoalOutcome::InProgress {
                        progress: format!(
                            "{} {} cells held — {} ticks to go",
                            count,
                            protect.name(),
                            until_tick.saturating_sub(tick)
                        ),
                    }
                }
            }
            GoalSpec::EraseAll { element } => {
                let count = self.count_world(world, element);
                if count == 0 {
                    GoalOutcome::Won
                } else {
                    GoalOutcome::InProgress {
                        progress: format!("{} {} cells remain", count, element.name()),
                    }
                }
            }
            GoalSpec::Contain {
                element,
                zone,
                until_tick,
            } => {
                let Some(rect) = self.zone_rect(zone) else {
                    return GoalOutcome::Lost {
                        reason: format!("zone '{}' is not defined in the level", zone),
                    };
                };
                let count = self.count_in_zone(world, rect, element);
                if count > 0 {
                    GoalOutcome::Lost {
                        reason: format!(
                            "{} entered the protected zone {}",
                            element.name(),
                            self.zone_name(zone)
                        ),
                    }
                } else if tick >= *until_tick {
                    GoalOutcome::Won
                } else {
                    GoalOutcome::InProgress {
                        progress: format!(
                            "zone {} clean — {} ticks to go",
                            self.zone_name(zone),
                            until_tick.saturating_sub(tick)
                        ),
                    }
                }
            }
            GoalSpec::GrowTo { element, need } => {
                let count = self.count_world(world, element);
                if count >= *need {
                    GoalOutcome::Won
                } else {
                    GoalOutcome::InProgress {
                        progress: format!("{}/{} {}", count, need, element.name()),
                    }
                }
            }
            GoalSpec::Transform { target, need } => {
                let count = self.count_world(world, target);
                if count >= *need {
                    GoalOutcome::Won
                } else {
                    GoalOutcome::InProgress {
                        progress: format!("{}/{} {} created", count, need, target.name()),
                    }
                }
            }
        }
    }

    /// Rect for a zone id, resolved at construction. `None` ⇒ unknown id.
    fn zone_rect(&self, id: &str) -> Option<(i32, i32, i32, i32)> {
        self.zones.get(id).copied()
    }

    /// Count cells of `element` inside a zone rect, via the additive
    /// iteration API (unloaded chunks contribute nothing).
    fn count_in_zone(
        &self,
        world: &World,
        rect: (i32, i32, i32, i32),
        element: &ParticalType,
    ) -> usize {
        let (x, y, w, h) = rect;
        let mut count = 0usize;
        world.for_each_cell_in_rect(x, y, w, h, |_wx, _wy, p| {
            if &p.partical_type == element {
                count += 1;
            }
        });
        count
    }

    /// Count cells of `element` anywhere in the loaded world.
    fn count_world(&self, world: &World, element: &ParticalType) -> usize {
        world
            .chunks
            .values()
            .flat_map(|chunk| chunk.cells.iter())
            .filter(|p| &p.partical_type == element)
            .count()
    }
}

// ---------------------------------------------------------------------------
// Tests — small synthetic worlds, one case per goal variant
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::Chunk;
    use crate::map::Partical;

    /// Single-chunk synthetic world (fresh in-memory chunk, no disk).
    fn test_world() -> World {
        let mut world = World::with_seed(1);
        world.chunks.insert((0, 0), Chunk::new_empty());
        world
    }

    fn is_in_progress(outcome: &GoalOutcome) -> bool {
        matches!(outcome, GoalOutcome::InProgress { .. })
    }

    #[test]
    fn zone_fill_progress_then_win() {
        let mut world = test_world();
        let zones = vec![Zone {
            id: "outlet".into(),
            x: 4,
            y: 4,
            w: 4,
            h: 4,
            label: None,
        }];
        let goal = GoalSpec::ZoneFill {
            zone: "outlet".into(),
            element: ParticalType::Water,
            need: 2,
        };
        let mut ev = GoalEvaluator::new(&goal, &zones);

        // Empty zone: in progress.
        assert!(is_in_progress(&ev.evaluate(&world, 0)));

        // One water inside the zone rect [4,8)×[4,8): still in progress.
        world.set_at(5, 5, Partical::new(ParticalType::Water));
        assert!(is_in_progress(&ev.evaluate(&world, 0)));

        // Water outside the zone does not count.
        world.set_at(20, 20, Partical::new(ParticalType::Water));
        assert!(is_in_progress(&ev.evaluate(&world, 0)));

        // Second water inside: won.
        world.set_at(6, 6, Partical::new(ParticalType::Water));
        assert!(matches!(ev.evaluate(&world, 10), GoalOutcome::Won));
    }

    #[test]
    fn zone_fill_unknown_zone_is_lost_not_panic() {
        let world = test_world();
        let goal = GoalSpec::ZoneFill {
            zone: "missing".into(),
            element: ParticalType::Water,
            need: 1,
        };
        let mut ev = GoalEvaluator::new(&goal, &[]);
        match ev.evaluate(&world, 0) {
            GoalOutcome::Lost { reason } => assert!(reason.contains("missing")),
            other => panic!("expected Lost, got {:?}", other),
        }
    }

    #[test]
    fn keep_alive_wins_at_until_tick() {
        let mut world = test_world();
        world.set_at(2, 2, Partical::new(ParticalType::Wood));
        world.set_at(3, 2, Partical::new(ParticalType::Wood));
        let goal = GoalSpec::KeepAlive {
            protect: ParticalType::Wood,
            min_count: 2,
            until_tick: 100,
        };
        let mut ev = GoalEvaluator::new(&goal, &[]);

        assert!(is_in_progress(&ev.evaluate(&world, 50)));
        assert!(matches!(
            ev.evaluate(&world, 99),
            GoalOutcome::InProgress { .. }
        ));
        assert!(matches!(ev.evaluate(&world, 100), GoalOutcome::Won));
        // Sticky: still won afterwards.
        assert!(matches!(ev.evaluate(&world, 150), GoalOutcome::Won));
    }

    #[test]
    fn keep_alive_loses_when_count_drops_below_min() {
        let mut world = test_world();
        world.set_at(2, 2, Partical::new(ParticalType::Wood));
        world.set_at(3, 2, Partical::new(ParticalType::Wood));
        let goal = GoalSpec::KeepAlive {
            protect: ParticalType::Wood,
            min_count: 2,
            until_tick: 100,
        };
        let mut ev = GoalEvaluator::new(&goal, &[]);

        // One wood cell burns away before the deadline: immediate loss,
        // even though the tick is still early.
        world.set_at(3, 2, Partical::new(ParticalType::Air));
        match ev.evaluate(&world, 10) {
            GoalOutcome::Lost { reason } => assert!(reason.contains("1")),
            other => panic!("expected Lost, got {:?}", other),
        }
        // Sticky.
        assert!(matches!(ev.evaluate(&world, 20), GoalOutcome::Lost { .. }));
    }

    #[test]
    fn erase_all_wins_when_element_gone() {
        let mut world = test_world();
        let goal = GoalSpec::EraseAll {
            element: ParticalType::Fire,
        };
        let mut ev = GoalEvaluator::new(&goal, &[]);

        world.set_at(8, 8, Partical::new(ParticalType::Fire));
        assert!(is_in_progress(&ev.evaluate(&world, 0)));

        world.set_at(8, 8, Partical::new(ParticalType::Air));
        assert!(matches!(ev.evaluate(&world, 1), GoalOutcome::Won));
    }

    #[test]
    fn contain_wins_if_never_violated() {
        let world = test_world();
        let zones = vec![Zone {
            id: "home".into(),
            x: 10,
            y: 10,
            w: 3,
            h: 3,
            label: Some("Garden".into()),
        }];
        let goal = GoalSpec::Contain {
            element: ParticalType::Water,
            zone: "home".into(),
            until_tick: 50,
        };
        let mut ev = GoalEvaluator::new(&goal, &zones);

        // The progress line names the zone by its label, never the internal id.
        match ev.evaluate(&world, 49) {
            GoalOutcome::InProgress { progress } => {
                assert!(progress.contains("Garden"), "{}", progress);
                assert!(!progress.contains("home"), "{}", progress);
            }
            other => panic!("expected InProgress, got {:?}", other),
        }
        assert!(matches!(ev.evaluate(&world, 50), GoalOutcome::Won));
    }

    #[test]
    fn contain_loses_when_element_enters_zone() {
        let mut world = test_world();
        let zones = vec![Zone {
            id: "home".into(),
            x: 10,
            y: 10,
            w: 3,
            h: 3,
            label: None,
        }];
        let goal = GoalSpec::Contain {
            element: ParticalType::Water,
            zone: "home".into(),
            until_tick: 50,
        };
        let mut ev = GoalEvaluator::new(&goal, &zones);

        world.set_at(11, 11, Partical::new(ParticalType::Water));
        match ev.evaluate(&world, 0) {
            GoalOutcome::Lost { reason } => assert!(reason.contains("home")),
            other => panic!("expected Lost, got {:?}", other),
        }
    }

    #[test]
    fn zone_display_label_falls_back_to_title_cased_id() {
        // No label: the id title-cased — a label is visible wherever a zone
        // exists, and the raw id never reaches the screen.
        let z = Zone {
            id: "outlet".into(),
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            label: None,
        };
        assert_eq!(z.display_label(), "Outlet");
        // Authored label wins verbatim.
        let z = Zone {
            id: "cistern".into(),
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            label: Some("Big Cistern".into()),
        };
        assert_eq!(z.display_label(), "Big Cistern");
        // A blank label falls back like an absent one.
        let z = Zone {
            id: "basin".into(),
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            label: Some("   ".into()),
        };
        assert_eq!(z.display_label(), "Basin");
    }

    #[test]
    fn grow_to_and_transform_count_world_cells() {
        let mut world = test_world();

        // GrowTo (Phase 2 — defined now, exercised with Sand).
        let grow = GoalSpec::GrowTo {
            element: ParticalType::Sand,
            need: 2,
        };
        let mut ev = GoalEvaluator::new(&grow, &[]);
        world.set_at(1, 1, Partical::new(ParticalType::Sand));
        assert!(is_in_progress(&ev.evaluate(&world, 0)));
        world.set_at(2, 1, Partical::new(ParticalType::Sand));
        assert!(matches!(ev.evaluate(&world, 0), GoalOutcome::Won));

        // Transform (Phase 2 — defined now, exercised with Rock).
        let transform = GoalSpec::Transform {
            target: ParticalType::Rock,
            need: 1,
        };
        let mut ev2 = GoalEvaluator::new(&transform, &[]);
        assert!(is_in_progress(&ev2.evaluate(&world, 0))); // no rock yet
        world.set_at(3, 1, Partical::new(ParticalType::Rock));
        assert!(matches!(ev2.evaluate(&world, 0), GoalOutcome::Won));
    }
}
