//! The level format: JSON level files, RLE terrain, and world application.
//!
//! A level is data ([`Level`], serde JSON, committed under `levels/*.json`).
//! [`load_level`] reads and validates one; [`apply_level`] resets a [`World`]
//! from it — reseed from `level.seed`, drop the old board, spawn the terrain —
//! so the same level always produces the same deterministic board.
//!
//! # JSON shape
//!
//! Serde defaults; enum variants are tagged, [`ParticalType`] is a string:
//!
//! ```json
//! {
//!   "name": "First Rain",
//!   "chapter": 1,
//!   "size": [500, 250],
//!   "seed": 12345,
//!   "terrain": { "Rle": [["Sand", 100], ["Air", 50], ["Rock", 7]] },
//!   "zones": [ { "id": "outlet", "x": 400, "y": 0, "w": 60, "h": 20 } ],
//!   "goal": { "ZoneFill": { "zone": "outlet", "element": "Water", "need": 40 } },
//!   "palette": [ { "element": "Water", "quota": 60 }, { "element": "Sand", "quota": 20 } ],
//!   "par_ticks": 300,
//!   "stars": { "one": 600, "two": 450, "three": 300 }
//! }
//! ```
//!
//! An empty board is `"terrain": "Empty"`.
//!
//! # Terrain (RLE)
//!
//! [`Terrain::Rle`] is a list of `(element, count)` runs. Decoding is
//! row-major from `y = 0` (the bottom row first): the concatenation of the
//! runs — each `count` cells of `element` — must cover `size.0 * size.1`
//! cells exactly, or the level is rejected with
//! [`LevelError::BadTerrain`]. Cell `i` of the decoded grid sits at
//! `x = i % size.0`, `y = i / size.0`.

use std::path::Path;

use rand::rngs::ChaCha8Rng;
use rand::SeedableRng;
use serde::{Deserialize, Serialize};

use crate::chunk::{Chunk, CHUNK_SIZE};
use crate::game::goals::{GoalSpec, StarThresholds, SurvivalStars, Zone};
use crate::map::{Partical, ParticalType};
use crate::world::World;

/// One paintable element and how much the player may place of it in a level
/// (quota; 0 disables the element — see the game plan §4.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaletteEntry {
    pub element: ParticalType,
    pub quota: u32,
}

/// The level's starting board.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Terrain {
    /// All-Air board (fresh chunks only).
    Empty,
    /// Run-length encoded cell grid — see the module docs for the decode
    /// order and the exact-coverage requirement.
    Rle(Vec<(ParticalType, u32)>),
}

/// A complete level definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Level {
    pub name: String,
    pub chapter: u32,
    /// Level size in cells, `(width, height)`. The level occupies world
    /// coordinates `[0, width) × [0, height)` with the origin at the
    /// bottom-left; y increases upward.
    pub size: (usize, usize),
    /// Seed for the world's deterministic streams (see
    /// [`World::with_seed`]). Same level ⇒ same board ⇒ same evolution.
    pub seed: u64,
    pub terrain: Terrain,
    pub zones: Vec<Zone>,
    pub goal: GoalSpec,
    /// Optional plain player-facing sentence saying what to do — the HUD
    /// objective line. When absent the shell falls back to
    /// [`GoalSpec::objective`], which may quote internal zone ids; reworked
    /// levels set this so the HUD never leaks ids.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_sentence: Option<String>,
    pub palette: Vec<PaletteEntry>,
    /// Par tick count for scoring reference.
    pub par_ticks: u32,
    pub stars: StarThresholds,
    /// Optional star table for fixed-tick survival goals (`KeepAlive` /
    /// `Contain`): rates the win by how much of the protected element was
    /// preserved at the win tick instead of by ticks (see [`SurvivalStars`]).
    /// Absent ⇒ the tick + quota-slack rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub survival_stars: Option<SurvivalStars>,
}

impl Level {
    /// The level's player-facing objective statement: the authored
    /// `goal_sentence` when present, otherwise the goal spec's generated
    /// text ([`GoalSpec::objective`]).
    pub fn objective(&self) -> String {
        match &self.goal_sentence {
            Some(s) if !s.trim().is_empty() => s.clone(),
            _ => self.goal.objective(),
        }
    }
}

/// Why a level could not be loaded or applied.
#[derive(Debug)]
pub enum LevelError {
    /// The level file could not be read.
    Io(std::io::Error),
    /// The level file is not valid level JSON.
    Json(serde_json::Error),
    /// The terrain is malformed (e.g. RLE runs do not cover the grid exactly).
    BadTerrain(String),
    /// The goal is malformed (e.g. references an unknown zone, or zones share
    /// an id).
    BadGoal(String),
}

impl std::fmt::Display for LevelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LevelError::Io(e) => write!(f, "level io error: {}", e),
            LevelError::Json(e) => write!(f, "level json error: {}", e),
            LevelError::BadTerrain(m) => write!(f, "bad terrain: {}", m),
            LevelError::BadGoal(m) => write!(f, "bad goal: {}", m),
        }
    }
}

impl std::error::Error for LevelError {}

/// Read and validate a level file.
///
/// Validation: non-zero size; RLE terrain covers the grid exactly; zone ids
/// are unique; goal zone references resolve. [`apply_level`] re-checks terrain
/// coverage independently, so levels built in code (not via `load_level`) are
/// safe to apply.
pub fn load_level(path: &Path) -> Result<Level, LevelError> {
    let text = std::fs::read_to_string(path).map_err(LevelError::Io)?;
    let level: Level = serde_json::from_str(&text).map_err(LevelError::Json)?;
    validate(&level)?;
    Ok(level)
}

/// Domain separator so terrain spawn randomness is independent of the paint
/// stream (both derive from `level.seed`, but must not share stream positions).
const TERRAIN_RNG_DOMAIN: u64 = 0x7E52_7E41_DEAD_BEAF;

/// Reseed the world from `level.seed`, clear the existing board, and spawn the
/// terrain — the deterministic level start.
///
/// * [`World::clear`] drops all loaded chunks (without saving them to disk)
///   and resets the tick.
/// * [`World::reseed`] reseeds the world's deterministic streams from
///   `level.seed`.
/// * Chunks covering `[0, size.0) × [0, size.1)` are created fresh in memory
///   (never loaded from `world/chunks/`), so the board depends only on the
///   level data.
/// * Terrain cells are spawned from a seeded terrain stream; Air cells are
///   left as the fresh chunks' Air.
///
/// Note: chunks *outside* the level rect are not pre-created; if the
/// front-end later loads them from disk (camera movement via
/// [`World::update_active_chunks`]), stale sandbox chunks could appear at the
/// level's edges. Level front-ends should keep the camera inside the level or
/// clear `world/chunks/` between sandbox and campaign.
pub fn apply_level(world: &mut World, level: &Level) -> Result<(), LevelError> {
    let (w, h) = level.size;
    if w == 0 || h == 0 {
        return Err(LevelError::BadTerrain("level size must be non-zero".into()));
    }

    // Full deterministic reset: drop the old board, reseed from the level.
    world.clear();
    world.reseed(level.seed);

    // Fresh in-memory chunks covering the level rect.
    let cx_max = (w - 1) / CHUNK_SIZE;
    let cy_max = (h - 1) / CHUNK_SIZE;
    for cy in 0..=cy_max {
        for cx in 0..=cx_max {
            world
                .chunks
                .insert((cx as i32, cy as i32), Chunk::new_empty());
        }
    }

    // Decode terrain (re-checks exact coverage) and spawn non-Air cells.
    let cells = match &level.terrain {
        Terrain::Empty => Vec::new(),
        Terrain::Rle(runs) => decode_rle(runs, level.size)?,
    };
    let mut rng = ChaCha8Rng::seed_from_u64(level.seed ^ TERRAIN_RNG_DOMAIN);
    for (i, t) in cells.iter().enumerate() {
        if *t == ParticalType::Air {
            continue; // fresh chunks are already Air
        }
        let x = (i % w) as i32;
        let y = (i / w) as i32;
        let mut p = Partical::new_with_rng(t.clone(), &mut rng);
        // The level's own placed material: flagged so the campaign erase rule
        // (erase undoes the player's placement, never the level) refuses to
        // delete it — the L2/L3/L6 right-click sidesteps key on this flag.
        p.level_owned = true;
        world.set_at(x, y, p);
    }

    Ok(())
}

/// Decode RLE runs into a row-major cell grid (y=0 bottom first).
///
/// Returns [`LevelError::BadTerrain`] unless the runs cover
/// `size.0 * size.1` cells exactly.
fn decode_rle(
    runs: &[(ParticalType, u32)],
    size: (usize, usize),
) -> Result<Vec<ParticalType>, LevelError> {
    let total = size.0 * size.1;
    let mut cells = Vec::with_capacity(total);
    for (t, count) in runs {
        for _ in 0..*count {
            cells.push(t.clone());
        }
    }
    if cells.len() != total {
        return Err(LevelError::BadTerrain(format!(
            "RLE terrain covers {} cells, expected {} for size {:?}",
            cells.len(),
            total,
            size
        )));
    }
    Ok(cells)
}

/// Validate a level: non-zero size, unique zone ids, goal zone references
/// resolve, RLE terrain covers the grid exactly.
fn validate(level: &Level) -> Result<(), LevelError> {
    if level.size.0 == 0 || level.size.1 == 0 {
        return Err(LevelError::BadTerrain("level size must be non-zero".into()));
    }

    let mut seen_ids = std::collections::HashSet::new();
    for zone in &level.zones {
        if !seen_ids.insert(zone.id.as_str()) {
            return Err(LevelError::BadGoal(format!(
                "duplicate zone id '{}'",
                zone.id
            )));
        }
    }

    match &level.goal {
        GoalSpec::ZoneFill { zone, .. } | GoalSpec::Contain { zone, .. } => {
            if !level.zones.iter().any(|z| z.id == *zone) {
                return Err(LevelError::BadGoal(format!(
                    "goal references unknown zone '{}'",
                    zone
                )));
            }
        }
        GoalSpec::KeepAlive { .. }
        | GoalSpec::EraseAll { .. }
        | GoalSpec::GrowTo { .. }
        | GoalSpec::Transform { .. } => {}
    }

    if let Terrain::Rle(runs) = &level.terrain {
        decode_rle(runs, level.size)?;
    }

    // Survival-star table: ordered minimums (one ≤ two ≤ three). Only
    // meaningful with a fixed-tick survival goal (KeepAlive / Contain), but a
    // mismatch there is a design error the authoring-side validator catches;
    // here we only check the ordering.
    if let Some(ss) = &level.survival_stars {
        if !(ss.one <= ss.two && ss.two <= ss.three) {
            return Err(LevelError::BadGoal(format!(
                "survival_stars must satisfy one <= two <= three (got {} / {} / {})",
                ss.one, ss.two, ss.three
            )));
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// 64×32 level: rock floor, sand band, air above; one outlet zone; a
    /// ZoneFill goal; runs cover 64*32 = 2048 cells exactly (64 + 256 + 1728).
    fn sample_level() -> Level {
        Level {
            name: "Test Level".into(),
            chapter: 1,
            size: (64, 32),
            seed: 0xC0FFEE,
            terrain: Terrain::Rle(vec![
                (ParticalType::Rock, 64),
                (ParticalType::Sand, 64 * 4),
                (ParticalType::Air, 64 * 27),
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
                need: 10,
            },
            goal_sentence: None,
            palette: vec![PaletteEntry {
                element: ParticalType::Water,
                quota: 60,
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
    fn rle_decodes_row_major_from_bottom_and_must_cover_exactly() {
        // 2×2 grid: bottom row Sand, top row Water.
        let runs = vec![(ParticalType::Sand, 2), (ParticalType::Water, 2)];
        let cells = decode_rle(&runs, (2, 2)).unwrap();
        assert_eq!(
            cells,
            vec![
                ParticalType::Sand,
                ParticalType::Sand, // y = 0 (bottom row first)
                ParticalType::Water,
                ParticalType::Water, // y = 1
            ]
        );

        // Short coverage: BadTerrain.
        let short = vec![(ParticalType::Sand, 3)];
        assert!(matches!(
            decode_rle(&short, (2, 2)),
            Err(LevelError::BadTerrain(_))
        ));

        // Over coverage: BadTerrain.
        let long = vec![(ParticalType::Sand, 5)];
        assert!(matches!(
            decode_rle(&long, (2, 2)),
            Err(LevelError::BadTerrain(_))
        ));
    }

    #[test]
    fn level_round_trips_through_json() {
        let level = sample_level();
        let json = serde_json::to_string(&level).unwrap();
        let back: Level = serde_json::from_str(&json).unwrap();
        assert_eq!(back, level);
        // Absent optional fields stay absent in the JSON (backward-compatible
        // level files without goal_sentence / survival_stars still load).
        assert!(!json.contains("goal_sentence"), "{}", json);
        assert!(!json.contains("survival_stars"), "{}", json);
    }

    #[test]
    fn objective_prefers_the_authored_sentence() {
        let mut level = sample_level();
        // No sentence: falls back to the goal spec's generated text.
        assert_eq!(level.objective(), level.goal.objective());
        // Sentence present: it wins, and round-trips through JSON.
        level.goal_sentence = Some("Fill the outlet with water.".into());
        assert_eq!(level.objective(), "Fill the outlet with water.");
        let json = serde_json::to_string(&level).unwrap();
        assert!(json.contains("goal_sentence"), "{}", json);
        let back: Level = serde_json::from_str(&json).unwrap();
        assert_eq!(back.objective(), "Fill the outlet with water.");
    }

    #[test]
    fn survival_stars_must_be_ordered() {
        let mut level = sample_level();
        level.survival_stars = Some(SurvivalStars {
            one: 300,
            two: 200,
            three: 100,
        });
        assert!(matches!(validate(&level), Err(LevelError::BadGoal(_))));
        level.survival_stars = Some(SurvivalStars {
            one: 100,
            two: 200,
            three: 300,
        });
        assert!(validate(&level).is_ok());
    }

    #[test]
    fn apply_level_reseeds_spawns_and_is_deterministic() {
        let level = sample_level();

        let mut w1 = World::with_seed(0);
        apply_level(&mut w1, &level).unwrap();
        let mut w2 = World::with_seed(0);
        apply_level(&mut w2, &level).unwrap();

        // Reseeded from the level seed; tick reset.
        assert_eq!(w1.seed, level.seed);
        assert_eq!(w2.seed, level.seed);
        assert_eq!(w1.tick, 0);
        assert_eq!(w2.tick, 0);

        // Terrain spawned where the runs say: rock floor row, sand band,
        // air above.
        assert_eq!(w1.get_at(0, 0).unwrap().partical_type, ParticalType::Rock);
        assert_eq!(w1.get_at(63, 0).unwrap().partical_type, ParticalType::Rock);
        assert_eq!(w1.get_at(5, 3).unwrap().partical_type, ParticalType::Sand);
        assert_eq!(w1.get_at(5, 10).unwrap().partical_type, ParticalType::Air);

        // Chunks covering [0,64)×[0,32) are loaded — exactly two chunks
        // (64 wide = 2 chunks, 32 tall = 1 chunk row); nothing else.
        assert!(w1.chunk((0, 0)).is_some());
        assert!(w1.chunk((1, 0)).is_some());
        assert!(w1.chunk((2, 0)).is_none());
        assert!(w1.chunk((0, 1)).is_none());

        // A previous world's chunks are dropped, not carried over.
        let mut w3 = World::with_seed(9);
        w3.chunks.insert((5, 5), Chunk::new_empty());
        w3.set_at(5 * 32 + 1, 5 * 32 + 1, Partical::new(ParticalType::Fire));
        apply_level(&mut w3, &level).unwrap();
        assert!(w3.chunk((5, 5)).is_none());

        // Deterministic: same level ⇒ identical world hash (terrain colours
        // and everything else included).
        assert_eq!(w1.hash_deterministic(), w2.hash_deterministic());
        assert_eq!(w1.hash_deterministic(), w3.hash_deterministic());
    }

    #[test]
    fn apply_level_rejects_bad_terrain_coverage() {
        let mut level = sample_level();
        level.terrain = Terrain::Rle(vec![(ParticalType::Sand, 10)]);
        let mut world = World::with_seed(0);
        assert!(matches!(
            apply_level(&mut world, &level),
            Err(LevelError::BadTerrain(_))
        ));
    }

    #[test]
    fn load_level_reads_json_and_validates() {
        let level = sample_level();
        let json = serde_json::to_string_pretty(&level).unwrap();

        let path =
            std::env::temp_dir().join(format!("powder_test_level_{}.json", std::process::id()));

        // Happy path.
        std::fs::write(&path, &json).unwrap();
        let loaded = load_level(&path).unwrap();
        assert_eq!(loaded, level);

        // Goal references an unknown zone: BadGoal.
        let mut bad_goal = sample_level();
        bad_goal.goal = GoalSpec::ZoneFill {
            zone: "nowhere".into(),
            element: ParticalType::Water,
            need: 1,
        };
        std::fs::write(&path, serde_json::to_string(&bad_goal).unwrap()).unwrap();
        assert!(matches!(load_level(&path), Err(LevelError::BadGoal(_))));

        // Duplicate zone ids: BadGoal.
        let mut dup_zones = sample_level();
        dup_zones.zones.push(Zone {
            id: "outlet".into(),
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            label: None,
        });
        std::fs::write(&path, serde_json::to_string(&dup_zones).unwrap()).unwrap();
        assert!(matches!(load_level(&path), Err(LevelError::BadGoal(_))));

        // Terrain does not cover the grid: BadTerrain.
        let mut bad_terrain = sample_level();
        bad_terrain.terrain = Terrain::Rle(vec![(ParticalType::Sand, 10)]);
        std::fs::write(&path, serde_json::to_string(&bad_terrain).unwrap()).unwrap();
        assert!(matches!(load_level(&path), Err(LevelError::BadTerrain(_))));

        // Not valid JSON at all: Json.
        std::fs::write(&path, "{ not json").unwrap();
        assert!(matches!(load_level(&path), Err(LevelError::Json(_))));

        std::fs::remove_file(&path).ok();
    }
}
