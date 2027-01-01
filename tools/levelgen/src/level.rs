//! Level JSON schema (the Phase 1 contract), the RLE terrain codec, and
//! by-construction validation.
//!
//! The schema is the contract the engine worker implements
//! `powder::game::levels::load_level` against (game-plan §4.4 + the Phase 1
//! task brief). Until that loader lands, `validate` checks the JSON against
//! the schema by construction; once it lands, validation also round-trips
//! through the engine loader.
//!
//! Coordinate conventions: world space, **y UP**, origin bottom-left. A zone
//! rect covers `x in [x, x+w)`, `y in [y, y+h)`. RLE terrain decodes
//! row-major from y=0 (bottom): the first run fills `(0,0), (1,0), …`, then
//! `(0,1), …`.

use powder::map::ParticalType;
use serde::{Deserialize, Serialize};

/// Element names allowed in level files (the engine's `ParticalType`
/// variants). Phase 2 piece 1 added the heat & combustibles family
/// (Oil/Gunpowder/Lava); piece 2 added the corrosive & living family
/// (Acid/Plant).
pub const LEVEL_ELEMENTS: [&str; 12] = [
    "Air",
    "Sand",
    "Rock",
    "Water",
    "Wood",
    "Fire",
    "Smoke",
    "Oil",
    "Gunpowder",
    "Lava",
    "Acid",
    "Plant",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LevelFile {
    pub name: String,
    pub chapter: u32,
    /// `[width, height]` in cells. Chapter 1 levels fit one 500×250 viewport.
    pub size: [u32; 2],
    pub seed: u64,
    pub terrain: Terrain,
    pub zones: Vec<Zone>,
    pub goal: Goal,
    /// Optional plain player-facing sentence saying what to do (the HUD
    /// objective line). Absent ⇒ the engine falls back to the generated text,
    /// which may quote internal zone ids.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_sentence: Option<String>,
    pub palette: Vec<PaletteEntry>,
    pub par_ticks: u64,
    pub stars: Stars,
    /// Optional star table for fixed-tick survival goals (`KeepAlive` /
    /// `Contain`) — rates the win by preserved cells instead of by ticks.
    /// Absent ⇒ the tick + quota-slack rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub survival_stars: Option<SurvivalStars>,
}

/// `{"Rle": [["Sand", 120], ["Air", 380], …]}` — row-major from y=0 (bottom).
/// Adjacent same-type cells are merged into one run by the generator.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Terrain {
    Rle(Vec<(String, u64)>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Zone {
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// Optional player-facing display name, drawn on the board over the zone
    /// and used by the goal progress strings instead of the internal id.
    /// Absent ⇒ the id is shown (the pre-label behaviour).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Externally tagged goal variants: `{"ZoneFill": {"zone": …, …}}`.
/// Mirrors the engine's [`powder::game::goals::GoalSpec`] one-for-one —
/// Phase 2 added `GrowTo` (cultivate) and `Transform` (transmute).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Goal {
    ZoneFill {
        zone: String,
        element: String,
        need: u32,
    },
    KeepAlive {
        protect: String,
        min_count: u32,
        until_tick: u64,
    },
    EraseAll {
        element: String,
    },
    Contain {
        element: String,
        zone: String,
        until_tick: u64,
    },
    /// Grow at least `need` cells of `element` (Phase 2 — Plant). The count
    /// is world-wide, so a `GrowTo` level must NOT put `element` in the
    /// palette (painting it would satisfy the goal without cultivating).
    GrowTo {
        element: String,
        need: u32,
    },
    /// Create at least `need` cells of `target` (Phase 2 — transmutation,
    /// e.g. Water+Lava -> Rock). World-wide count: a `Transform` level's
    /// terrain must not already contain `target` cells above `need`, or the
    /// pre-existing cells would count toward the goal.
    Transform {
        target: String,
        need: u32,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaletteEntry {
    pub element: String,
    pub quota: u32,
}

/// Minimum-count thresholds for rating a fixed-tick (`KeepAlive`) win by how
/// cleanly the goal was met: at the win tick the protected element's
/// surviving count is compared against these (3★ if ≥ `three`, 2★ if ≥
/// `two`, else 1★). Ordered ascending — unlike [`Stars`], which are tick
/// thresholds ordered descending.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SurvivalStars {
    pub one: u64,
    pub two: u64,
    pub three: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stars {
    pub one: u64,
    pub two: u64,
    pub three: u64,
}

impl PaletteEntry {
    pub fn new(element: &str, quota: u32) -> Self {
        PaletteEntry {
            element: element.to_string(),
            quota,
        }
    }
}

/// Map a schema element name to the engine particle type.
pub fn element_from_name(name: &str) -> Option<ParticalType> {
    match name {
        "Air" => Some(ParticalType::Air),
        "Sand" => Some(ParticalType::Sand),
        "Rock" => Some(ParticalType::Rock),
        "Water" => Some(ParticalType::Water),
        "Wood" => Some(ParticalType::Wood),
        "Fire" => Some(ParticalType::Fire),
        "Smoke" => Some(ParticalType::Smoke),
        "Oil" => Some(ParticalType::Oil),
        "Gunpowder" => Some(ParticalType::Gunpowder),
        "Lava" => Some(ParticalType::Lava),
        "Acid" => Some(ParticalType::Acid),
        "Plant" => Some(ParticalType::Plant),
        _ => None,
    }
}

/// Map an engine particle type back to its schema name.
pub fn element_name(t: &ParticalType) -> &'static str {
    match t {
        ParticalType::Air => "Air",
        ParticalType::Sand => "Sand",
        ParticalType::Rock => "Rock",
        ParticalType::Water => "Water",
        ParticalType::Wood => "Wood",
        ParticalType::Fire => "Fire",
        ParticalType::Smoke => "Smoke",
        ParticalType::Oil => "Oil",
        ParticalType::Gunpowder => "Gunpowder",
        ParticalType::Lava => "Lava",
        ParticalType::Acid => "Acid",
        ParticalType::Plant => "Plant",
    }
}

/// Decode the RLE terrain into a flat grid indexed `x + y * width` (y up,
/// row-major from y=0). Errors if runs do not cover exactly `size.0 * size.1`
/// cells or name an unknown element.
pub fn decode_rle(level: &LevelFile) -> Result<Vec<ParticalType>, String> {
    let w = level.size[0] as usize;
    let h = level.size[1] as usize;
    let total = w * h;
    let runs = match &level.terrain {
        Terrain::Rle(r) => r,
    };
    let sum: u64 = runs.iter().map(|(_, c)| *c).sum();
    if sum as usize != total {
        return Err(format!(
            "RLE runs cover {} cells but size {}x{} needs {}",
            sum, w, h, total
        ));
    }
    let mut cells = vec![ParticalType::Air; total];
    let mut i = 0usize;
    for (name, count) in runs {
        let t =
            element_from_name(name).ok_or_else(|| format!("unknown terrain element '{}'", name))?;
        for _ in 0..*count {
            if i >= total {
                return Err(format!(
                    "RLE run of {} '{}' overruns the {}-cell grid",
                    count, name, total
                ));
            }
            cells[i] = t.clone();
            i += 1;
        }
    }
    Ok(cells)
}

/// Encode a flat grid (row-major, y up) into merged `[name, count]` RLE runs.
pub fn encode_rle_runs(cells: &[ParticalType]) -> Vec<(String, u64)> {
    let mut runs: Vec<(String, u64)> = Vec::new();
    for c in cells {
        let name = element_name(c).to_string();
        if let Some((last, count)) = runs.last_mut() {
            if *last == name {
                *count += 1;
                continue;
            }
        }
        runs.push((name, 1));
    }
    runs
}

#[derive(Debug, Default)]
pub struct ValidationReport {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl ValidationReport {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Validate a level file against the schema by construction: run coverage,
/// element names, zone/goal/palette cross-references, star ordering.
pub fn validate(level: &LevelFile, source: &str) -> ValidationReport {
    let mut r = ValidationReport::default();
    let err = |r: &mut ValidationReport, m: String| r.errors.push(format!("{}: {}", source, m));
    let warn = |r: &mut ValidationReport, m: String| r.warnings.push(format!("{}: {}", source, m));

    if level.name.trim().is_empty() {
        err(&mut r, "name is empty".into());
    }
    if level.chapter < 1 {
        err(&mut r, "chapter must be >= 1".into());
    }
    let (w, h) = (level.size[0], level.size[1]);
    if w == 0 || h == 0 {
        err(&mut r, "size components must be > 0".into());
        return r;
    }
    if w > 500 || h > 250 {
        warn(
            &mut r,
            format!("size {}x{} exceeds the 500x250 chapter-1 viewport", w, h),
        );
    }

    // Terrain coverage + element names.
    match &level.terrain {
        Terrain::Rle(runs) => {
            if runs.is_empty() {
                err(&mut r, "terrain has no runs".into());
            }
            let sum: u64 = runs.iter().map(|(_, c)| *c).sum();
            if sum as usize != (w as usize) * (h as usize) {
                err(
                    &mut r,
                    format!(
                        "RLE runs cover {} cells, size needs {}",
                        sum,
                        (w as usize) * (h as usize)
                    ),
                );
            }
            for (i, (name, count)) in runs.iter().enumerate() {
                if element_from_name(name).is_none() {
                    err(&mut r, format!("run {}: unknown element '{}'", i, name));
                }
                if *count == 0 {
                    err(&mut r, format!("run {}: zero-length run", i));
                }
            }
        }
    }

    // Zones: unique ids, positive extents, inside the world.
    let mut zone_ids: Vec<&str> = Vec::new();
    for z in &level.zones {
        if z.id.is_empty() {
            err(&mut r, "zone with empty id".into());
        }
        if zone_ids.contains(&z.id.as_str()) {
            err(&mut r, format!("duplicate zone id '{}'", z.id));
        }
        zone_ids.push(&z.id);
        if z.w <= 0 || z.h <= 0 {
            err(&mut r, format!("zone '{}': w/h must be > 0", z.id));
        }
        if z.x < 0 || z.y < 0 || z.x + z.w > w as i32 || z.y + z.h > h as i32 {
            err(
                &mut r,
                format!(
                    "zone '{}': rect ({},{},{}x{}) outside world {}x{}",
                    z.id, z.x, z.y, z.w, z.h, w, h
                ),
            );
        }
    }

    // Goal cross-references.
    match &level.goal {
        Goal::ZoneFill {
            zone,
            element,
            need,
        } => {
            if !zone_ids.contains(&zone.as_str()) {
                err(
                    &mut r,
                    format!("goal ZoneFill references unknown zone '{}'", zone),
                );
            }
            if element_from_name(element).is_none() {
                err(
                    &mut r,
                    format!("goal ZoneFill: unknown element '{}'", element),
                );
            }
            if *need == 0 {
                err(&mut r, "goal ZoneFill: need must be > 0".into());
            }
        }
        Goal::KeepAlive {
            protect,
            min_count,
            until_tick,
        } => {
            if element_from_name(protect).is_none() {
                err(
                    &mut r,
                    format!("goal KeepAlive: unknown element '{}'", protect),
                );
            }
            if *min_count == 0 {
                err(&mut r, "goal KeepAlive: min_count must be > 0".into());
            }
            if *until_tick == 0 {
                err(&mut r, "goal KeepAlive: until_tick must be > 0".into());
            }
        }
        Goal::EraseAll { element } => {
            if element_from_name(element).is_none() {
                err(
                    &mut r,
                    format!("goal EraseAll: unknown element '{}'", element),
                );
            }
        }
        Goal::Contain {
            element,
            zone,
            until_tick,
        } => {
            if element_from_name(element).is_none() {
                err(
                    &mut r,
                    format!("goal Contain: unknown element '{}'", element),
                );
            }
            if !zone_ids.contains(&zone.as_str()) {
                err(
                    &mut r,
                    format!("goal Contain references unknown zone '{}'", zone),
                );
            }
            if *until_tick == 0 {
                err(&mut r, "goal Contain: until_tick must be > 0".into());
            }
        }
        Goal::GrowTo { element, need } => {
            if element_from_name(element).is_none() {
                err(
                    &mut r,
                    format!("goal GrowTo: unknown element '{}'", element),
                );
            }
            if *need == 0 {
                err(&mut r, "goal GrowTo: need must be > 0".into());
            }
        }
        Goal::Transform { target, need } => {
            if element_from_name(target).is_none() {
                err(
                    &mut r,
                    format!("goal Transform: unknown element '{}'", target),
                );
            }
            if *need == 0 {
                err(&mut r, "goal Transform: need must be > 0".into());
            }
        }
    }

    // Palette: known elements, no duplicates, sane quotas.
    let mut palette_elements: Vec<&str> = Vec::new();
    for p in &level.palette {
        if element_from_name(&p.element).is_none() {
            err(&mut r, format!("palette: unknown element '{}'", p.element));
        }
        if palette_elements.contains(&p.element.as_str()) {
            err(
                &mut r,
                format!("palette: duplicate element '{}'", p.element),
            );
        }
        palette_elements.push(&p.element);
        if p.quota == 0 {
            warn(
                &mut r,
                format!("palette: '{}' quota 0 (element disabled)", p.element),
            );
        }
    }

    // GrowTo counts world-wide cells: if the goal element is also in the
    // palette, painting it would satisfy the goal without any cultivation —
    // a design smell worth flagging (shipped GrowTo levels keep the goal
    // element out of the palette by design).
    if let Goal::GrowTo { element, .. } = &level.goal {
        if palette_elements.contains(&element.as_str()) {
            warn(
                &mut r,
                format!(
                    "goal GrowTo counts '{}', but '{}' is also in the palette — \
                     painting it would satisfy the goal without growing anything",
                    element, element
                ),
            );
        }
    }

    // Stars: strictly descending thresholds, three-star at/below par.
    if !(level.stars.one > level.stars.two && level.stars.two > level.stars.three) {
        err(
            &mut r,
            format!(
                "stars must satisfy one > two > three (got {} / {} / {})",
                level.stars.one, level.stars.two, level.stars.three
            ),
        );
    }
    if level.stars.three > level.par_ticks {
        warn(
            &mut r,
            format!(
                "three-star threshold {} is above par {}",
                level.stars.three, level.par_ticks
            ),
        );
    }
    if level.par_ticks == 0 {
        err(&mut r, "par_ticks must be > 0".into());
    }

    // Goal sentence: a plain player-facing statement of what to do. Empty
    // sentences are ignored by the engine (fallback), so flag them.
    if let Some(s) = &level.goal_sentence {
        if s.trim().is_empty() {
            warn(&mut r, "goal_sentence is present but empty".into());
        }
    }

    // Survival stars: ascending minimum surviving counts (the opposite order
    // to the tick thresholds), and only meaningful with a fixed-tick survival
    // goal (KeepAlive or Contain — both settle at `until_tick`, so the tick
    // rule alone cannot rate them; the shell rates them by the preserved
    // count).
    if let Some(ss) = &level.survival_stars {
        if !(ss.one <= ss.two && ss.two <= ss.three) {
            err(
                &mut r,
                format!(
                    "survival_stars must satisfy one <= two <= three (got {} / {} / {})",
                    ss.one, ss.two, ss.three
                ),
            );
        }
        match &level.goal {
            Goal::KeepAlive { min_count, .. } => {
                if ss.one < *min_count as u64 {
                    warn(
                        &mut r,
                        format!(
                            "survival_stars.one ({}) is below the goal's min_count ({}) - a win could earn 0 stars",
                            ss.one, min_count
                        ),
                    );
                }
            }
            Goal::Contain { .. } => {
                // No min_count to anchor against: the thresholds are absolute
                // preserved-count minimums (the Dam rates the lake body).
            }
            _ => warn(
                &mut r,
                "survival_stars is set but the goal is neither KeepAlive nor Contain — the table would never be used".to_string(),
            ),
        }
    }

    r
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// A small, valid 4x3 level: Rock floor (y 0), Sand (y 1), Air (y 2).
    fn sample() -> LevelFile {
        LevelFile {
            name: "Test".into(),
            chapter: 1,
            size: [4, 3],
            seed: 7,
            terrain: Terrain::Rle(vec![
                ("Rock".into(), 4),
                ("Sand".into(), 4),
                ("Air".into(), 4),
            ]),
            zones: vec![Zone {
                id: "goal".into(),
                x: 0,
                y: 0,
                w: 4,
                h: 2,
                label: None,
            }],
            goal: Goal::ZoneFill {
                zone: "goal".into(),
                element: "Water".into(),
                need: 2,
            },
            goal_sentence: None,
            palette: vec![PaletteEntry::new("Water", 10)],
            par_ticks: 100,
            stars: Stars {
                one: 300,
                two: 200,
                three: 100,
            },
            survival_stars: None,
        }
    }

    fn errors_of(level: LevelFile) -> Vec<String> {
        let mut r = validate(&level, "test");
        std::mem::take(&mut r.errors)
    }

    #[test]
    fn sample_level_is_valid() {
        let r = validate(&sample(), "test");
        assert!(r.errors.is_empty(), "unexpected errors: {:?}", r.errors);
        assert!(
            r.warnings.is_empty(),
            "unexpected warnings: {:?}",
            r.warnings
        );
    }

    #[test]
    fn rle_round_trip() {
        let g = vec![
            ParticalType::Rock,
            ParticalType::Rock,
            ParticalType::Sand,
            ParticalType::Air,
            ParticalType::Air,
        ];
        let runs = encode_rle_runs(&g);
        assert_eq!(
            runs,
            vec![
                ("Rock".to_string(), 2),
                ("Sand".to_string(), 1),
                ("Air".to_string(), 2),
            ]
        );
        // Decode through a level-shaped file.
        let level = LevelFile {
            size: [5, 1],
            terrain: Terrain::Rle(runs.clone()),
            ..sample()
        };
        let decoded = decode_rle(&level).unwrap();
        assert_eq!(decoded, g);
        // Re-encoding the decode is a fixed point.
        assert_eq!(encode_rle_runs(&decoded), runs);
    }

    #[test]
    fn decode_rejects_coverage_mismatch() {
        let level = LevelFile {
            size: [4, 3],
            terrain: Terrain::Rle(vec![("Rock".into(), 5)]), // 5 != 12
            ..sample()
        };
        let e = decode_rle(&level).unwrap_err();
        assert!(
            e.contains("cover"),
            "message should mention coverage: {}",
            e
        );
    }

    #[test]
    fn decode_rejects_unknown_element() {
        // "Mud" is not an engine element — the decoder must reject it.
        let level = LevelFile {
            size: [4, 3],
            terrain: Terrain::Rle(vec![("Mud".into(), 12)]),
            ..sample()
        };
        let e = decode_rle(&level).unwrap_err();
        assert!(e.contains("unknown terrain element"), "{}", e);
    }

    #[test]
    fn element_names_round_trip() {
        for name in LEVEL_ELEMENTS {
            let t = element_from_name(name).expect("level element name must map");
            assert_eq!(element_name(&t), name);
        }
        // Phase 2 piece 2 landed Acid and Plant — they round-trip above.
        assert!(element_from_name("Plant").is_some());
        assert!(element_from_name("Acid").is_some());
    }

    #[test]
    fn validate_flags_rle_coverage() {
        let level = LevelFile {
            terrain: Terrain::Rle(vec![("Rock".into(), 4), ("Air".into(), 4)]), // 8 != 12
            ..sample()
        };
        let errs = errors_of(level);
        assert!(
            errs.iter().any(|e| e.contains("RLE runs cover")),
            "{:?}",
            errs
        );
    }

    #[test]
    fn validate_flags_unknown_element_and_zero_run() {
        let level = LevelFile {
            terrain: Terrain::Rle(vec![
                ("Mud".into(), 8),
                ("Air".into(), 0),
                ("Rock".into(), 4),
            ]),
            ..sample()
        };
        let errs = errors_of(level);
        assert!(
            errs.iter().any(|e| e.contains("unknown element 'Mud'")),
            "{:?}",
            errs
        );
        assert!(
            errs.iter().any(|e| e.contains("zero-length run")),
            "{:?}",
            errs
        );
    }

    #[test]
    fn validate_flags_zone_problems() {
        // Duplicate id.
        let mut level = sample();
        level.zones.push(Zone {
            id: "goal".into(),
            x: 0,
            y: 2,
            w: 1,
            h: 1,
            label: None,
        });
        assert!(errors_of(level)
            .iter()
            .any(|e| e.contains("duplicate zone id")));
        // Outside the world.
        let mut level = sample();
        level.zones[0].x = 3;
        level.zones[0].w = 4; // 3 + 4 > 4
        assert!(errors_of(level).iter().any(|e| e.contains("outside world")));
        // Non-positive extent.
        let mut level = sample();
        level.zones[0].h = 0;
        assert!(errors_of(level)
            .iter()
            .any(|e| e.contains("w/h must be > 0")));
    }

    #[test]
    fn validate_flags_goal_cross_references() {
        let mut level = sample();
        level.goal = Goal::ZoneFill {
            zone: "missing".into(),
            element: "Water".into(),
            need: 2,
        };
        assert!(errors_of(level)
            .iter()
            .any(|e| e.contains("unknown zone 'missing'")));

        let mut level = sample();
        level.goal = Goal::ZoneFill {
            zone: "goal".into(),
            element: "Mud".into(),
            need: 2,
        };
        assert!(errors_of(level)
            .iter()
            .any(|e| e.contains("unknown element 'Mud'")));

        let mut level = sample();
        level.goal = Goal::KeepAlive {
            protect: "Wood".into(),
            min_count: 0,
            until_tick: 50,
        };
        assert!(errors_of(level).iter().any(|e| e.contains("min_count")));
    }

    #[test]
    fn validate_flags_star_and_par_problems() {
        let mut level = sample();
        level.stars.one = 50; // one < two
        assert!(errors_of(level)
            .iter()
            .any(|e| e.contains("one > two > three")));

        let mut level = sample();
        level.par_ticks = 0;
        assert!(errors_of(level).iter().any(|e| e.contains("par_ticks")));
    }

    #[test]
    fn validate_warns_three_star_above_par() {
        let mut level = sample();
        level.stars.three = 500; // > par 100, still one > two > three
        level.stars.two = 600;
        level.stars.one = 700;
        let r = validate(&level, "test");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(
            r.warnings.iter().any(|w| w.contains("above par")),
            "{:?}",
            r.warnings
        );
    }

    #[test]
    fn validate_flags_empty_name_and_bad_chapter() {
        let mut level = sample();
        level.name = "  ".into();
        level.chapter = 0;
        let errs = errors_of(level);
        assert!(
            errs.iter().any(|e| e.contains("name is empty")),
            "{:?}",
            errs
        );
        assert!(errs.iter().any(|e| e.contains("chapter")), "{:?}", errs);
    }

    #[test]
    fn validate_flags_zero_size() {
        let mut level = sample();
        level.size = [0, 3];
        let errs = errors_of(level);
        assert!(
            errs.iter().any(|e| e.contains("size components")),
            "{:?}",
            errs
        );
    }

    #[test]
    fn validate_flags_grow_to_and_transform_problems() {
        // GrowTo: unknown element, zero need.
        let mut level = sample();
        level.goal = Goal::GrowTo {
            element: "Moss".into(),
            need: 5,
        };
        assert!(errors_of(level)
            .iter()
            .any(|e| e.contains("unknown element 'Moss'")));
        let mut level = sample();
        level.goal = Goal::GrowTo {
            element: "Plant".into(),
            need: 0,
        };
        assert!(errors_of(level).iter().any(|e| e.contains("need")));

        // Transform: unknown target, zero need.
        let mut level = sample();
        level.goal = Goal::Transform {
            target: "Glass".into(),
            need: 5,
        };
        assert!(errors_of(level)
            .iter()
            .any(|e| e.contains("unknown element 'Glass'")));
        let mut level = sample();
        level.goal = Goal::Transform {
            target: "Rock".into(),
            need: 0,
        };
        assert!(errors_of(level).iter().any(|e| e.contains("need")));
    }

    #[test]
    fn validate_warns_grow_to_element_in_palette() {
        // GrowTo counts world-wide cells — a palette entry for the same
        // element would let the player paint the goal instead of growing it.
        let mut level = sample();
        level.goal = Goal::GrowTo {
            element: "Plant".into(),
            need: 10,
        };
        level.palette.push(PaletteEntry::new("Plant", 20));
        let r = validate(&level, "test");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(
            r.warnings
                .iter()
                .any(|w| w.contains("without growing anything")),
            "{:?}",
            r.warnings
        );
        // Without the palette entry: no warning.
        let mut level = sample();
        level.goal = Goal::GrowTo {
            element: "Plant".into(),
            need: 10,
        };
        let r = validate(&level, "test");
        assert!(
            !r.warnings
                .iter()
                .any(|w| w.contains("without growing anything")),
            "{:?}",
            r.warnings
        );
    }

    #[test]
    fn validate_flags_survival_star_and_sentence_problems() {
        // survival_stars must be ascending (the opposite order to tick stars).
        let mut level = sample();
        level.goal = Goal::KeepAlive {
            protect: "Wood".into(),
            min_count: 10,
            until_tick: 100,
        };
        level.survival_stars = Some(SurvivalStars {
            one: 300,
            two: 200,
            three: 100,
        });
        assert!(
            errors_of(level)
                .iter()
                .any(|e| e.contains("one <= two <= three")),
            "descending survival table should error"
        );
        // Ascending table on a KeepAlive goal: valid, no warnings.
        let mut level = sample();
        level.goal = Goal::KeepAlive {
            protect: "Wood".into(),
            min_count: 10,
            until_tick: 100,
        };
        level.survival_stars = Some(SurvivalStars {
            one: 10,
            two: 200,
            three: 300,
        });
        let r = validate(&level, "test");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        // survival_stars.one below min_count: warning (a win could earn 0).
        let mut level = sample();
        level.goal = Goal::KeepAlive {
            protect: "Wood".into(),
            min_count: 50,
            until_tick: 100,
        };
        level.survival_stars = Some(SurvivalStars {
            one: 10,
            two: 200,
            three: 300,
        });
        let r = validate(&level, "test");
        assert!(
            r.warnings.iter().any(|w| w.contains("min_count")),
            "{:?}",
            r.warnings
        );
        // Empty goal sentence: warning.
        let mut level = sample();
        level.goal_sentence = Some("  ".into());
        let r = validate(&level, "test");
        assert!(
            r.warnings.iter().any(|w| w.contains("goal_sentence")),
            "{:?}",
            r.warnings
        );
    }

    #[test]
    fn optional_fields_round_trip_through_json() {
        // Absent optional fields serialise to nothing (old level files stay
        // valid, and the engine's loader never sees the keys).
        let json = serde_json::to_string(&sample()).unwrap();
        assert!(!json.contains("goal_sentence"), "{}", json);
        assert!(!json.contains("survival_stars"), "{}", json);
        assert!(!json.contains("label"), "{}", json);
        // Present optional fields round-trip.
        let mut level = sample();
        level.goal_sentence = Some("Fill the goal.".into());
        level.zones[0].label = Some("Goal".into());
        level.survival_stars = Some(SurvivalStars {
            one: 1,
            two: 2,
            three: 3,
        });
        let json = serde_json::to_string(&level).unwrap();
        let back: LevelFile = serde_json::from_str(&json).unwrap();
        assert_eq!(back.goal_sentence.as_deref(), Some("Fill the goal."));
        assert_eq!(back.zones[0].label.as_deref(), Some("Goal"));
        assert_eq!(back.survival_stars.unwrap().three, 3);
    }

    #[test]
    fn grow_to_and_transform_round_trip_through_json() {
        // The engine's GoalSpec uses the same externally-tagged shape with
        // string element names — verify the JSON the generator writes matches.
        let mut level = sample();
        level.goal = Goal::GrowTo {
            element: "Plant".into(),
            need: 15,
        };
        let json = serde_json::to_string(&level.goal).unwrap();
        assert_eq!(json, r#"{"GrowTo":{"element":"Plant","need":15}}"#);
        let back: Goal = serde_json::from_str(&json).unwrap();
        assert!(matches!(back, Goal::GrowTo { need: 15, .. }));

        level.goal = Goal::Transform {
            target: "Rock".into(),
            need: 30,
        };
        let json = serde_json::to_string(&level.goal).unwrap();
        assert_eq!(json, r#"{"Transform":{"target":"Rock","need":30}}"#);
        let back: Goal = serde_json::from_str(&json).unwrap();
        assert!(matches!(back, Goal::Transform { need: 30, .. }));
    }
}
