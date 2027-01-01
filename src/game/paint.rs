//! The painting primitives the mouse drives — the single source of truth
//! shared by the game shell's input handling and any headless driver (the
//! human-speed proof harness, capture tooling).
//!
//! [`paint_circle`] fills a disc of one element into Air cells; campaign
//! painting is quota-capped by the caller through `budget` (the shell passes
//! the palette entry's remaining quota; sandbox passes `None` for unlimited).
//! [`erase_circle`] clears a disc back to Air and reports the erased element
//! types in deterministic scan order, so campaign can refund quota per type —
//! the sandbox's free-form erase. [`erase_player_circle`] is the campaign
//! variant: it refuses [`Partical::level_owned`] cells (the level's own
//! placed material), so right-clicking the level's fires or its EraseAll
//! targets can never delete them and win a level without solving it, while
//! every cell the player painted stays undoable. Both spawn through
//! [`World::spawn_at`] — the world-level deterministic spawn stream — so any
//! paint sequence is replay-deterministic (§4.3).
//!
//! [`BRUSH_SIZES`] is the brush vocabulary the mouse wheel cycles; campaign
//! levels open with the one-cell brush (index 0) selected.

use crate::map::ParticalType;
use crate::world;

/// Brush radii in cells, cycled with the mouse wheel. The smallest entry
/// (radius 1) paints exactly one cell — the precise-placement brush: level 3
/// (Pyre) and level 6 (Powder Cache) hand out five Fire for five far-apart
/// targets, which a radius-4 disc would waste in a single click.
pub const BRUSH_SIZES: [i32; 5] = [1, 4, 8, 12, 20];

/// Paint a filled disc of `p_type` into Air cells around (`wx`, `wy`).
///
/// Scan order is deterministic (rows top-to-bottom, columns left-to-right).
/// Spawns go through [`world::World::spawn_at`] so particle colours/lifetimes
/// draw from the world's seeded spawn stream (replay determinism, §4.3).
///
/// `budget` caps how many cells may be painted (campaign quota); `None` means
/// unlimited (sandbox). Returns the number of cells actually painted.
pub fn paint_circle(
    world: &mut world::World,
    wx: i32,
    wy: i32,
    p_type: ParticalType,
    radius: i32,
    budget: Option<u32>,
) -> u32 {
    let mut painted = 0u32;
    for yy in -radius..radius {
        for xx in -radius..radius {
            if xx * xx + yy * yy < radius * radius {
                if let Some(b) = budget {
                    if painted >= b {
                        return painted;
                    }
                }
                let tx = wx + xx;
                let ty = wy + yy;
                if world.is_available(tx, ty) {
                    world.spawn_at(tx, ty, p_type.clone());
                    painted += 1;
                }
            }
        }
    }
    painted
}

/// Erase: set every non-Air cell in the disc around (`wx`, `wy`) back to Air.
///
/// Returns the erased element types in deterministic scan order — campaign
/// levels refund quota per type (capped at initial); sandbox erases free.
///
/// This is the sandbox's free-form erase: it clears ANY non-Air cell. The
/// campaign mouse path uses [`erase_player_circle`] instead, which refuses
/// level-owned cells.
pub fn erase_circle(world: &mut world::World, wx: i32, wy: i32, radius: i32) -> Vec<ParticalType> {
    let mut erased = Vec::new();
    for yy in -radius..radius {
        for xx in -radius..radius {
            if xx * xx + yy * yy < radius * radius {
                let tx = wx + xx;
                let ty = wy + yy;
                if let Some(p) = world.get_at(tx, ty) {
                    if p.partical_type != ParticalType::Air {
                        erased.push(p.partical_type.clone());
                        world.spawn_at(tx, ty, ParticalType::Air);
                    }
                }
            }
        }
    }
    erased
}

/// Campaign erase: set every non-Air cell in the disc around (`wx`, `wy`) back
/// to Air — EXCEPT [`Partical::level_owned`] cells, the level's own placed
/// material (the terrain [`crate::game::levels::apply_level`] spawns from the
/// level data).
///
/// The rule: right-click undoes the player's own placement, never the level.
/// Player-painted, runtime-spawned and simulation-created cells are not
/// level-owned and stay erasable (undo preserved); level material — the L2
/// fires under the grove columns, the L3/L6 EraseAll targets, the L9 gates,
/// the L10 acid seep — is immune, closing the sidesteps where right-clicking
/// level material would win a level without solving it. Refunds are keyed on
/// what was actually erased, so erasing level material refunds nothing.
///
/// Returns the erased element types in deterministic scan order (same
/// contract as [`erase_circle`]).
pub fn erase_player_circle(
    world: &mut world::World,
    wx: i32,
    wy: i32,
    radius: i32,
) -> Vec<ParticalType> {
    let mut erased = Vec::new();
    for yy in -radius..radius {
        for xx in -radius..radius {
            if xx * xx + yy * yy < radius * radius {
                let tx = wx + xx;
                let ty = wy + yy;
                if let Some(p) = world.get_at(tx, ty) {
                    if p.partical_type != ParticalType::Air && !p.level_owned {
                        erased.push(p.partical_type.clone());
                        world.spawn_at(tx, ty, ParticalType::Air);
                    }
                }
            }
        }
    }
    erased
}

// ---------------------------------------------------------------------------
// Tests — the primitives a headless driver shares with the mouse
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::Chunk;
    use crate::map::Partical;

    /// Single-chunk test world (fresh in-memory chunk, no disk).
    fn test_world() -> world::World {
        let mut world = world::World::with_seed(7);
        world.chunks.insert((0, 0), Chunk::new_empty());
        world
    }

    #[test]
    fn brush_sizes_are_the_wheel_vocabulary() {
        // The game shell and the human-speed proof harness share this list —
        // one-cell first (the campaign default), wheel-cycle order stable.
        assert_eq!(BRUSH_SIZES, [1, 4, 8, 12, 20]);
    }

    #[test]
    fn one_cell_brush_paints_exactly_one_cell() {
        let mut world = test_world();
        let painted = paint_circle(&mut world, 10, 10, ParticalType::Water, 1, None);
        assert_eq!(painted, 1);
        assert_eq!(
            world.get_at(10, 10).unwrap().partical_type,
            ParticalType::Water
        );
        // Neighbours untouched.
        assert_eq!(
            world.get_at(11, 10).unwrap().partical_type,
            ParticalType::Air
        );
    }

    #[test]
    fn radius_four_brush_paints_a_45_cell_disc() {
        let mut world = test_world();
        // Disc of radius 4: cells with xx^2 + yy^2 < 16 over -4..4 — 45 cells.
        let expected = (-4..4)
            .flat_map(|yy| (-4..4).map(move |xx| xx * xx + yy * yy < 16))
            .filter(|inside| *inside)
            .count();
        assert_eq!(expected, 45);
        let painted = paint_circle(&mut world, 10, 10, ParticalType::Water, 4, None);
        assert_eq!(painted as usize, expected);
        assert_eq!(
            world.get_at(10, 10).unwrap().partical_type,
            ParticalType::Water
        );
        assert_eq!(
            world.get_at(13, 10).unwrap().partical_type,
            ParticalType::Water
        );
        // Just outside the disc: untouched.
        assert_eq!(
            world.get_at(14, 10).unwrap().partical_type,
            ParticalType::Air
        );
    }

    #[test]
    fn budget_caps_painting() {
        let mut world = test_world();
        // A radius-4 disc wants 45 cells; the budget stops it at 10.
        let painted = paint_circle(&mut world, 10, 10, ParticalType::Water, 4, Some(10));
        assert_eq!(painted, 10);
        // A second paint with an exhausted budget places nothing.
        let painted = paint_circle(&mut world, 10, 10, ParticalType::Water, 4, Some(0));
        assert_eq!(painted, 0);
    }

    #[test]
    fn paint_only_lands_on_air() {
        let mut world = test_world();
        world.set_at(10, 10, Partical::new(ParticalType::Rock));
        // Centre occupied: the one-cell brush paints nothing there.
        let painted = paint_circle(&mut world, 10, 10, ParticalType::Water, 1, None);
        assert_eq!(painted, 0);
        assert_eq!(
            world.get_at(10, 10).unwrap().partical_type,
            ParticalType::Rock
        );
        // A radius-4 disc paints the air around the rock, not the rock.
        let painted = paint_circle(&mut world, 10, 10, ParticalType::Water, 4, None);
        assert_eq!(painted, 44);
        assert_eq!(
            world.get_at(10, 10).unwrap().partical_type,
            ParticalType::Rock
        );
    }

    #[test]
    fn erase_reports_types_and_clears_to_air() {
        let mut world = test_world();
        world.set_at(10, 10, Partical::new(ParticalType::Water));
        world.set_at(11, 10, Partical::new(ParticalType::Sand));
        let erased = erase_circle(&mut world, 10, 10, 1);
        // One-cell disc: only (10, 10) — Water.
        assert_eq!(erased, vec![ParticalType::Water]);
        assert_eq!(
            world.get_at(10, 10).unwrap().partical_type,
            ParticalType::Air
        );
        assert_eq!(
            world.get_at(11, 10).unwrap().partical_type,
            ParticalType::Sand
        );

        // Radius 2 disc over both cells: both reported, deterministic order
        // (rows top-to-bottom: (10, 11) is air — skipped; (10, 10) Water,
        // (11, 10) Sand … scan is yy then xx, so Water at yy 0 / xx 0 comes
        // before Sand at yy 0 / xx 1).
        let erased = erase_circle(&mut world, 10, 10, 2);
        assert_eq!(erased, vec![ParticalType::Sand]);
        assert_eq!(
            world.get_at(11, 10).unwrap().partical_type,
            ParticalType::Air
        );
    }

    #[test]
    fn paint_is_replay_deterministic() {
        // Same seed + same paint sequence ⇒ identical world hash (the spawn
        // stream colours/lifetimes included).
        let mut w1 = test_world();
        let mut w2 = test_world();
        for (x, y) in [(5, 5), (6, 5), (7, 5)] {
            paint_circle(&mut w1, x, y, ParticalType::Water, 2, None);
            paint_circle(&mut w2, x, y, ParticalType::Water, 2, None);
        }
        assert_eq!(w1.hash_deterministic(), w2.hash_deterministic());
    }
}
