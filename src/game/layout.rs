//! The campaign world→screen layout contract — the single source of truth
//! shared by the game shell (`src/main.rs` / `src/render.rs`) and the
//! headless capture tool (`src/bin/powder-capture.rs`).
//!
//! # The game's campaign frame
//!
//! The game window is [`map::WINDOW_WIDTH`]×[`map::WINDOW_HEIGHT`] px. The
//! campaign draws the world at [`CAMPAIGN_PPC`] px/cell into the region
//! *above* the bottom palette bar:
//!
//! * the world viewport is [`campaign_view_cells`] cells (500×236 with the
//!   defaults — the world rows `0..236`, camera parked at the level origin),
//! * the world texture blits into [`campaign_world_dest_px`] (the full window
//!   width, from the window top down to the palette bar),
//! * the palette bar occupies the reserved band [`HUD_BOTTOM_H`] px tall at
//!   the window bottom — [`palette_band_cells`] cell rows — so no world cell
//!   ever renders under it (the "nothing important under the bar" mechanism),
//! * the top HUD band ([`HUD_TOP_H`] px) draws translucent over the viewport's
//!   top rows; campaign levels keep their content clear of it (gated by the
//!   capture suite's `campaign_levels_fit_visible_viewport`).
//!
//! # The capture mirror
//!
//! `powder-capture` frames campaign captures with exactly this contract: the
//! same world rows visible, at the same positions, with its palette bar
//! drawn inside the same reserved band below the world image — never over a
//! world row. The drift test `capture_matches_game_world_layout` (in
//! powder-capture) fails if the two renderers diverge; the game-side pin
//! `campaign_frame_layout_matches_shared_contract` (render.rs tests) fails
//! if the shell's frame layout diverges from this contract.

use crate::map;

/// Pixels per world cell in the campaign viewport (fixed framing — the game
/// does not zoom in campaign; sandbox zoom lives in the shell).
pub const CAMPAIGN_PPC: i32 = 4;

/// Height in px of the top HUD bar (drawn translucent over the world's top
/// rows — level content stays clear of it, see the module docs).
pub const HUD_TOP_H: i32 = 48;

/// Height in px of the bottom HUD bar (the palette bar): a reserved band
/// *below* the campaign world viewport — no world cell ever renders under
/// it. Public because the capture tool reserves the same band under its
/// world image.
pub const HUD_BOTTOM_H: i32 = 56;

/// The campaign world viewport in cells: the world rows the game shows above
/// the palette bar (with the defaults: 500×236 — world rows `0..236`, the
/// camera parked at the level origin). [`palette_band_cells`] cell rows of
/// reserved band sit below it; the two tile the window exactly.
pub fn campaign_view_cells() -> (i32, i32) {
    (
        map::GRID_WIDTH as i32,
        (map::WINDOW_HEIGHT as i32 - HUD_BOTTOM_H) / CAMPAIGN_PPC,
    )
}

/// Window-pixel rect the campaign world texture blits into: the full window
/// width, from the window top down to the palette bar (with the defaults:
/// `(0, 0, 2000, 944)` — exactly [`campaign_view_cells`] × [`CAMPAIGN_PPC`]).
pub fn campaign_world_dest_px() -> (i32, i32, i32, i32) {
    (
        0,
        0,
        map::WINDOW_WIDTH as i32,
        map::WINDOW_HEIGHT as i32 - HUD_BOTTOM_H,
    )
}

/// The reserved palette-bar band height in *cell rows*: [`HUD_BOTTOM_H`] px
/// at [`CAMPAIGN_PPC`] px/cell (14 with the defaults). Capture tools reserve
/// this band under the world image so their palette bar covers no world row,
/// the same band the game's bar occupies under the campaign viewport.
pub fn palette_band_cells() -> i32 {
    HUD_BOTTOM_H / CAMPAIGN_PPC
}

/// The viewport's top [`HUD_TOP_H`] px in cell rows at [`CAMPAIGN_PPC`] — the
/// rows the translucent top HUD band covers. Level content must stay below
/// it (see the module docs).
pub fn top_hud_band_cells() -> i32 {
    HUD_TOP_H / CAMPAIGN_PPC
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layout contract is internally consistent and pins the numbers
    /// both renderers (and the drift tests) are written against. Changing a
    /// constant here changes the game *and* the capture together — these
    /// pins force a conscious re-check of both sides.
    #[test]
    fn layout_contract_pins() {
        // Window geometry: 2000x1000 window, 500x250 grid.
        assert_eq!(map::WINDOW_WIDTH, 2000);
        assert_eq!(map::WINDOW_HEIGHT, 1000);
        assert_eq!(map::GRID_WIDTH, 500);
        assert_eq!(map::GRID_HEIGHT, 250);
        // Campaign framing: 4 px/cell, 56 px palette bar -> 500x236 viewport.
        assert_eq!(CAMPAIGN_PPC, 4);
        assert_eq!(HUD_TOP_H, 48);
        assert_eq!(HUD_BOTTOM_H, 56);
        assert_eq!(campaign_view_cells(), (500, 236));
        assert_eq!(campaign_world_dest_px(), (0, 0, 2000, 944));
        assert_eq!(palette_band_cells(), 14);
        assert_eq!(top_hud_band_cells(), 12);
        // The world band and the palette band tile the window exactly:
        // viewport rows + reserved band = the full window height.
        let (_vw, vh) = campaign_view_cells();
        assert_eq!(vh * CAMPAIGN_PPC + HUD_BOTTOM_H, map::WINDOW_HEIGHT as i32);
        assert_eq!(palette_band_cells() * CAMPAIGN_PPC, HUD_BOTTOM_H);
        assert_eq!(top_hud_band_cells() * CAMPAIGN_PPC, HUD_TOP_H);
        // The world dest matches the viewport cell-for-cell.
        let (vw, _) = campaign_view_cells();
        let (_, _, dw, dh) = campaign_world_dest_px();
        assert_eq!(vw * CAMPAIGN_PPC, dw);
        assert_eq!(vh * CAMPAIGN_PPC, dh);
    }
}
