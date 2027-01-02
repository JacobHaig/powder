//! powder — the game shell: window, fixed-timestep loop, input, HUD, modes.
//!
//! The `powder` lib crate owns the simulation; this bin owns the game around
//! it: the SDL window + render loop, input handling ([`event`]), HUD drawing
//! ([`render`]), and the mode state machine (this file), following game plan
//! §4.5:
//!
//! ```text
//! Menu → LevelSelect → Playing → (WinOverlay | LoseOverlay) → Retry/Next/Menu
//!       ↘ Sandbox (unlimited, no goals, Esc → Menu)
//! ```
//!
//! Launch-folder independence: `levels/` is discovered relative to the working
//! directory first, then by walking up from the executable's own directory
//! ([`find_levels_root`]), so a double click on `powder.exe` works from any
//! launch folder; the process working directory is then anchored to the
//! discovered root ([`anchor_launch_dir`]) so `levels/*.json` and the
//! `world/chunks/` sandbox cache both stay with the repo.
//!
//! Campaign rules (§4.2–§4.7): levels load from `levels/*.json` (sorted by
//! chapter/name), campaign levels open paused with the one-cell brush
//! selected (place material first; Space starts the clock), painting
//! decrements per-element quotas (blocked at 0), right-click erase refunds
//! quota and undoes the player's own placement only — the level's own
//! material is immune (`game::paint::erase_player_circle`) — sandbox erase is
//! free, goals are evaluated every 10 ticks via the engine's
//! [`powder::game::goals`], wins and losses freeze the sim
//! behind an overlay, and stars/best-ticks/unlocks persist to
//! `%APPDATA%/powder/save.json` (corrupt or missing ⇒ fresh start).
//!
//! Input rebinds (§4.8): number keys 1–9/0/-/= select palette elements
//! directly, Tab cycles, the wheel cycles brush size (1/4/8/12/20 cells), R
//! restarts, Space pauses (skips ticks, keeps rendering), Esc toggles the
//! menu, Enter advances.
//!
//! The fixed 100 Hz timestep loop underneath all modes is unchanged: sim ticks
//! are driven by a real-time accumulator capped at [`MAX_TICKS_PER_FRAME`],
//! rendering happens every frame, and the loop paces itself to ~100 Hz.

use powder::game::campaign::{self, Campaign, GoalSettled};
use powder::game::layout;
use powder::game::levels::Level;
use powder::game::paint::{erase_circle, paint_circle, BRUSH_SIZES};
use powder::map::{self, ParticalType};
use powder::{sim, terrain, world};
use sdl3::keyboard::Keycode;
use sdl3::pixels::{Color, PixelFormat};
use sdl3::render::{ScaleMode, TextureAccess};

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::event::Input;

mod event;
mod render;

/// Simulation runs on a fixed 100 Hz timestep, independent of frame rate.
const TICK_SECS: f32 = 1.0 / 100.0;
/// Cap catch-up ticks per frame so a slow frame cannot trigger a death spiral.
const MAX_TICKS_PER_FRAME: usize = 5;

/// Frames the headless boot check (`POWDER_SMOKE_BOOT_CHECK`) renders before
/// printing its boot-ok line and exiting — enough to exercise window
/// creation, texture setup, level loading and the tick/render loop without
/// driving any input.
const BOOT_CHECK_FRAMES: u32 = 10;

/// Evaluate goals every N sim ticks (game plan §6: "goal evaluation every 10
/// ticks via GoalEvaluator").
const GOAL_EVAL_EVERY: u64 = 10;

// ---------------------------------------------------------------------------
// View state for the HUD (B2). The draw functions live in render.rs.
// ---------------------------------------------------------------------------

/// One element chip in the bottom bar.
pub struct ChipInfo {
    /// Hotkey label shown on the chip ("1".."9", "0", "-", "=").
    pub hotkey: &'static str,
    /// Element name ("Water", …).
    pub name: &'static str,
    /// Representative swatch colour.
    pub color: [u8; 3],
    /// Remaining quota in campaign levels; `None` = unlimited (sandbox).
    pub quota: Option<i32>,
}

/// A goal zone: a world-space rect (y-up) for the tinted overlay. The tint is
/// chosen by [`render::draw_zones`] (cycled by zone index), so zones carry no
/// colour of their own. `label` is the zone's player-facing display name
/// (drawn inside the zone; empty string = no label, the pre-label behaviour).
pub struct ZoneRect<'a> {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub label: &'a str,
}

/// Per-frame HUD view state, consumed by the draw functions in render.rs.
pub struct HudState<'a> {
    pub level_name: &'a str,
    /// Static objective statement ("what to do"); empty = sandbox.
    pub goal_objective: &'a str,
    /// Goal sentence (campaign); empty = no goal line (sandbox).
    pub goal_text: &'a str,
    pub tick: u64,
    pub par_ticks: Option<u64>,
    pub chips: &'a [ChipInfo],
    pub selected: usize,
    pub zones: &'a [ZoneRect<'a>],
    /// World coords of the viewport bottom-left (the camera).
    pub camera: (i32, i32),
    /// Viewport height in cells — the world rows on screen (campaign: the
    /// region above the reserved palette-bar band; sandbox: the full window).
    /// The zone overlay flips through this height so zones map onto the world
    /// texture exactly (see [`render::draw_zones`]).
    pub view_h: i32,
    pub paused: bool,
    pub brush_radius: i32,
    /// On-screen hint line drawn under the PAUSED indicator while the level
    /// is paused; empty = no hint. The campaign shell fills this with
    /// [`render::PAUSE_HINT`] while a level sits paused before its first
    /// tick (place material, then Space starts); sandbox never sets it.
    pub hint: &'a str,
}

/// View state for the win/lose overlay panel.
pub struct OverlayState<'a> {
    pub won: bool,
    pub level_name: &'a str,
    pub ticks: u64,
    pub par_ticks: Option<u64>,
    /// Stars earned, 0..=3.
    pub stars: u8,
    pub best_ticks: Option<u64>,
    /// Lose reason from the goal engine (empty when won).
    pub reason: &'a str,
}

// ---------------------------------------------------------------------------
// Input / palette constants (B3, game plan §4.8)
// ---------------------------------------------------------------------------

// The brush vocabulary (BRUSH_SIZES) lives with the paint primitives in the
// library (powder::game::paint) so headless drivers share the real radii.
/// Default brush index (radius 8) — the sandbox default and the index fresh
/// saves start at.
const DEFAULT_BRUSH: usize = 2;
/// Brush index campaign levels start with: the one-cell brush, so one click
/// places exactly one cell (one Fire on one pyre/cache). Reset on every
/// campaign start/restart (see [`begin_level`]); not persisted — the saved
/// brush stays the player's sandbox preference.
const CAMPAIGN_BRUSH: usize = 0;

/// Palette hotkeys in order: 1–9, 0, -, = (up to 12 elements — the v1 cap).
const HOTKEYS: [Keycode; 12] = [
    Keycode::_1,
    Keycode::_2,
    Keycode::_3,
    Keycode::_4,
    Keycode::_5,
    Keycode::_6,
    Keycode::_7,
    Keycode::_8,
    Keycode::_9,
    Keycode::_0,
    Keycode::Minus,
    Keycode::Equals,
];
const HOTKEY_LABELS: [&str; 12] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "="];

/// Sandbox palette: all current elements with unlimited paint. Air is kept in
/// the list (the original element cycle contained it); painting Air erases,
/// though right-click erase now covers that too. Phase 2 adds the heat &
/// combustibles family (Oil, Gunpowder, Lava) and the corrosive & living
/// family (Acid, Plant) ahead of Air, keeping the original 1–6 hotkeys
/// stable. Twelve entries fill the 1–9/0/-/= hotkeys exactly.
const SANDBOX_PALETTE: [ParticalType; 12] = [
    ParticalType::Sand,
    ParticalType::Rock,
    ParticalType::Water,
    ParticalType::Wood,
    ParticalType::Fire,
    ParticalType::Smoke,
    ParticalType::Oil,
    ParticalType::Gunpowder,
    ParticalType::Lava,
    ParticalType::Acid,
    ParticalType::Plant,
    ParticalType::Air,
];

/// Representative swatch colour for an element — calmer than the
/// per-particle jittered sim colours. Water uses the same calm blue the
/// terrain's water renders in (see [`terrain::WATER_SWATCH`]) so the chip
/// matches the world instead of the old strong (0, 50, 255).
fn swatch_for(t: &ParticalType) -> [u8; 3] {
    match t {
        ParticalType::Air => [225, 225, 225],
        ParticalType::Sand => [192, 178, 128],
        ParticalType::Rock => [135, 135, 135],
        ParticalType::Water => terrain::WATER_SWATCH,
        ParticalType::Wood => [54, 38, 27],
        ParticalType::Fire => [226, 88, 34],
        ParticalType::Smoke => [115, 130, 118],
        // Phase 2 combustion family — calm versions of the sim colours.
        ParticalType::Oil => [92, 70, 38],
        ParticalType::Gunpowder => [62, 60, 66],
        ParticalType::Lava => [196, 66, 22],
        // Phase 2 corrosive/living family — calm versions of the sim colours.
        ParticalType::Acid => [120, 200, 40],
        ParticalType::Plant => [40, 115, 55],
    }
}

/// Menu entries, in order.
const MENU_ITEMS: [&str; 3] = ["CAMPAIGN", "SANDBOX", "QUIT"];

/// Camera pan speed in cells per frame while an arrow key is held (~200
/// cells/s at the 100 Hz loop — comparable to the old auto-repeat panning).
const PAN_CELLS_PER_FRAME: f32 = 2.0;

/// Sandbox zoom: pixels-per-cell levels. Every value must divide both
/// WINDOW_WIDTH (2000) and WINDOW_HEIGHT (1000) so the cell viewport stays a
/// whole number of cells and the nearest-neighbour upscale stays crisp. The
/// lowest level (2) keeps the per-frame cell count manageable; index 1 (4
/// px/cell) is the default. Campaign does not zoom: it uses the fixed
/// [`layout::CAMPAIGN_PPC`] from the shared layout contract (kept equal to
/// index 1 here so the two framings stay visually consistent).
const ZOOM_LEVELS: [i32; 7] = [2, 4, 8, 10, 20, 50, 100];
/// Default zoom level index (4 px/cell — matches the campaign's fixed
/// [`layout::CAMPAIGN_PPC`]).
const DEFAULT_ZOOM_LEVEL: usize = 1;
/// Holding Shift while panning multiplies this into the pan speed.
const SHIFT_PAN_MULT: f32 = 3.0;

/// Game mode state machine (game plan §4.5).
#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Menu,
    LevelSelect,
    /// Campaign play: sim + quotas + goal evaluation + HUD.
    Playing,
    /// Win overlay: sim frozen, overlay drawn, stars recorded.
    WinOverlay,
    /// Lose overlay: sim frozen, overlay drawn with the goal's reason.
    LoseOverlay,
    Sandbox,
}

// ---------------------------------------------------------------------------
// B4: campaign — levels, quotas, goals, stars, save (game plan §4.2–§4.7)
// ---------------------------------------------------------------------------

/// Per-level progress record persisted in the save file.
#[derive(Serialize, Deserialize, Clone, Default)]
struct LevelRecord {
    /// Whether the level has ever been won (separate from `best_ticks`,
    /// which can legitimately be 0 for an instant win).
    #[serde(default)]
    won: bool,
    /// Best (fewest) ticks to win (valid once `won`).
    #[serde(default)]
    best_ticks: u64,
    /// Best star rating earned, 0..=3.
    #[serde(default)]
    stars: u8,
}

/// Persistent save (`%APPDATA%/powder/save.json`). Corrupt or missing ⇒
/// fresh start, never a crash (§4.7).
#[derive(Serialize, Deserialize, Clone)]
struct SaveData {
    /// Highest unlocked level index (0-based). Winning level `i` unlocks
    /// `i + 1`, capped at `levels.len() - 1`.
    #[serde(default)]
    unlocked: usize,
    /// Per-level records, indexed by sorted level order. (Index-keyed per the
    /// B4 spec; a re-shuffled or re-named level set orphans old records —
    /// acceptable for v1, save hardening is a Phase 3 task.)
    #[serde(default)]
    levels: Vec<LevelRecord>,
    /// Brush size index into [`BRUSH_SIZES`].
    #[serde(default)]
    brush: usize,
}

impl Default for SaveData {
    fn default() -> Self {
        SaveData {
            unlocked: 0,
            levels: Vec::new(),
            brush: DEFAULT_BRUSH,
        }
    }
}

// The campaign attempt state (quota, evaluator, HUD strings) lives in the
// library: powder::game::campaign::Campaign — imported above.

/// Save file location: `%APPDATA%/powder/save.json`, falling back to
/// `<home>/.powder/save.json` when APPDATA is unset. `None` only when no home
/// directory can be determined — persistence is then skipped, never fatal.
fn save_path() -> Option<PathBuf> {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Some(PathBuf::from(appdata).join("powder").join("save.json"));
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|home| PathBuf::from(home).join(".powder").join("save.json"))
}

/// Read the save file; missing/corrupt ⇒ [`SaveData::default`] (fresh start).
fn load_save() -> SaveData {
    save_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|text| serde_json::from_str::<SaveData>(&text).ok())
        .unwrap_or_default()
}

/// Write the save file; IO/serialisation errors are ignored (persistence is
/// best-effort — the game must never crash on save, §4.7).
fn write_save(save: &SaveData) {
    let Some(p) = save_path() else { return };
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    if let Ok(json) = serde_json::to_string_pretty(save) {
        std::fs::write(p, json).ok();
    }
}

// ---------------------------------------------------------------------------
// Launch-time path resolution: the game must find its levels no matter where
// it is started, so a double click on powder.exe works — today only a launch
// from the repo folder (CWD containing levels/) finds them.
// ---------------------------------------------------------------------------

/// How far above the exe's own directory the levels search walks: the exe dir
/// itself plus this many ancestors. The release exe ships two levels below
/// the repo root (`<repo>/target/release/powder.exe`), so two steps cover the
/// standard layout; the extra steps cover dev builds (`target/debug`) and
/// slightly relocated exes, while keeping the search an explicit bounded walk
/// instead of a filesystem crawl.
const EXE_LEVELS_WALK_DEPTH: usize = 5;

/// True when `levels` holds at least one `.json` file — the same bar
/// [`campaign::load_campaign`] applies when it scans the folder, so a lone
/// `README.md` (the shipped `levels/README.md`) or an empty folder never
/// masquerades as a level set.
fn levels_dir_is_usable(levels: &Path) -> bool {
    std::fs::read_dir(levels)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .any(|e| e.path().extension().and_then(|x| x.to_str()) == Some("json"))
        })
        .unwrap_or(false)
}

/// Pure levels-root discovery, factored out for tests (see the tests below
/// and [`anchor_launch_dir`]).
///
/// Candidate order:
/// 1. the launch folder (`cwd`) — launching from the repo root (or any folder
///    containing `levels/*.json`) keeps working exactly as before;
/// 2. `exe_dir/levels`, then bounded ancestors of the executable's own
///    directory — `exe_dir/../levels`, `exe_dir/../../levels`, … up to
///    [`EXE_LEVELS_WALK_DEPTH`] steps — the double-click case, where the CWD
///    has nothing to do with the repo.
///
/// Returns the first directory whose `levels/` child holds at least one
/// `.json`, or `None` when no candidate qualifies.
fn find_levels_root(cwd: &Path, exe_dir: Option<&Path>) -> Option<PathBuf> {
    if levels_dir_is_usable(&cwd.join("levels")) {
        return Some(cwd.to_path_buf());
    }
    let mut dir = exe_dir?.to_path_buf();
    for _ in 0..=EXE_LEVELS_WALK_DEPTH {
        if levels_dir_is_usable(&dir.join("levels")) {
            return Some(dir);
        }
        dir = dir.parent()?.to_path_buf();
    }
    None
}

/// Anchor the process working directory before anything touches a relative
/// path, so every CWD-relative runtime path resolves against one place no
/// matter where the game was started:
///
/// * levels found at the CWD (the repo-root launch) ⇒ nothing changes — the
///   behaviour is byte for byte what it was;
/// * levels found via the exe walk (double click / shortcut from elsewhere)
///   ⇒ the CWD moves to the levels root, so `campaign::load_campaign` finds
///   `levels/*.json` and the `world/chunks/` sandbox cache stays in the
///   gitignored repo location it always used — old caches keep working, and
///   nothing is scattered into the launch folder;
/// * no levels anywhere ⇒ the CWD moves onto the exe's own directory, so a
///   broken install keeps its chunk cache next to the executable instead of
///   dropping files into whatever folder the game happened to be started
///   from. (The game boots level-less — the level-select screen shows the
///   existing "NO LEVELS FOUND" state.)
///
/// A failure to change directory is warned about and non-fatal: the game
/// continues from the launch folder exactly as it does today.
fn anchor_launch_dir() {
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_path_buf()));
    match find_levels_root(&cwd, exe_dir.as_deref()) {
        Some(root) => {
            if root != cwd && std::env::set_current_dir(&root).is_err() {
                eprintln!(
                    "powder: found the levels root at {} but could not change into it; \
                     continuing from {}",
                    root.display(),
                    cwd.display()
                );
            }
        }
        None => {
            if let Some(dir) = exe_dir {
                if dir != cwd {
                    let _ = std::env::set_current_dir(&dir);
                }
            }
        }
    }
}

// The campaign loader lives in the library: powder::game::campaign::
// load_campaign — the shell and the headless proof harness share the exact
// level order (index = sorted campaign position).

// The star rules and element counters live in the library:
// powder::game::campaign::{award_stars, award_survival_stars, count_element,
// count_element_in_rect} — the shell no longer needs them directly.

/// Start campaign level `idx`: fresh deterministic board from the level data,
/// quotas reset, tick counter reset, goal evaluator built.
///
/// `world/chunks/` is cleared first: [`campaign::start_campaign`] (via
/// [`levels::apply_level`]) only pre-creates chunks inside the level rect, and
/// [`world::World::update_active_chunks`] would otherwise reload stale sandbox
/// chunks from disk at the viewport margin — they could flow into the level
/// (see the levels.rs docs).
///
/// Returns `None` if the level index is out of range or the level fails to
/// apply (validated at load, so this should not happen for loaded levels).
fn start_level(world: &mut world::World, levels: &[Level], idx: usize) -> Option<Campaign> {
    let level = levels.get(idx)?;
    let _ = std::fs::remove_dir_all("world/chunks");
    campaign::start_campaign(world, level, idx)
}

/// Evaluate the campaign goal once. Returns `None` while the goal is in
/// progress (the HUD goal line is refreshed), `Some(true)` on Won (stars
/// computed by the library's star rule, best ticks/unlock recorded in the
/// save), `Some(false)` on Lost (the goal's reason is stored for the lose
/// overlay).
fn evaluate_goal(
    camp: &mut Campaign,
    world: &world::World,
    tick: u64,
    levels: &[Level],
    save: &mut SaveData,
) -> Option<bool> {
    // The library evaluates the goal and awards stars (campaign::Campaign::
    // evaluate); the shell only records the win in the save. (camp.index is
    // always a valid level index — set by start_level — so the lookup cannot
    // fail for a live campaign.)
    let level = levels.get(camp.index)?;
    match camp.evaluate(world, tick, level) {
        GoalSettled::InProgress => None,
        GoalSettled::Won { stars: earned } => {
            // Record: unlock the next level, keep best ticks + best stars.
            save.unlocked = save
                .unlocked
                .max(camp.index + 1)
                .min(levels.len().saturating_sub(1));
            while save.levels.len() <= camp.index {
                save.levels.push(LevelRecord::default());
            }
            let rec = &mut save.levels[camp.index];
            if !rec.won || tick < rec.best_ticks {
                rec.won = true;
                rec.best_ticks = tick;
            }
            rec.stars = rec.stars.max(earned);
            write_save(save);
            Some(true)
        }
        GoalSettled::Lost => Some(false),
    }
}

/// Start (or restart) level `idx`: fresh board, quotas and ticks, then prime
/// the goal line with an immediate evaluation. Returns the resulting mode —
/// `Playing`, or a win/lose overlay when the goal settles immediately (e.g.
/// a trivially-satisfiable test level). Falls back to `LevelSelect` if the
/// level could not be started.
///
/// The level opens PAUSED with the one-cell brush selected: the sim runs on
/// a fixed 100 Hz timestep, and levels like 3 (Pyre) / 6 (Powder Cache) /
/// 10 would otherwise be decided within a few ticks of opening — before a
/// human can react. Paused, the player places material at leisure (painting
/// is not gated by `paused`; only the tick loop is) and Space starts the
/// clock. The brush resets to [`CAMPAIGN_BRUSH`] on every campaign
/// start/restart so each level begins with the precise one-cell brush.
fn begin_level(
    world: &mut world::World,
    levels: &[Level],
    save: &mut SaveData,
    campaign: &mut Option<Campaign>,
    tick: &mut u64,
    selected: &mut usize,
    paused: &mut bool,
    brush: &mut usize,
    idx: usize,
) -> Mode {
    let mut camp = match start_level(world, levels, idx) {
        Some(camp) => camp,
        None => return Mode::LevelSelect,
    };
    *tick = 0;
    *selected = (*selected).min(levels[idx].palette.len().saturating_sub(1));
    *paused = true;
    *brush = CAMPAIGN_BRUSH;
    let settled = evaluate_goal(&mut camp, world, *tick, levels, save);
    *campaign = Some(camp);
    match settled {
        Some(true) => Mode::WinOverlay,
        Some(false) => Mode::LoseOverlay,
        None => Mode::Playing,
    }
}

pub fn main() {
    // Launch-folder independence: find levels/ from wherever the game is
    // started and anchor the working directory to its root (see
    // find_levels_root / anchor_launch_dir) before anything reads a relative
    // path.
    anchor_launch_dir();

    let sdl_context = sdl3::init().unwrap();
    let video_subsystem = sdl_context.video().unwrap();

    let window = video_subsystem
        .window(
            "sander",
            map::WINDOW_WIDTH as u32,
            map::WINDOW_HEIGHT as u32,
        )
        .position_centered()
        .build()
        .unwrap();

    let mut canvas = window.into_canvas();

    canvas.set_draw_color(Color::RGB(0, 0, 0));
    canvas.clear();
    canvas.present();

    let texture_creator = canvas.texture_creator();
    // XBGR8888: explicit 32-bit format, memory order R,G,B,X on little-endian —
    // the same layout as SDL2's misleadingly-named "BGR888" (which was XBGR8888).
    let mut texture = texture_creator
        .create_texture(
            PixelFormat::XBGR8888,
            TextureAccess::Streaming,
            map::GRID_WIDTH as u32,
            map::GRID_HEIGHT as u32,
        )
        .unwrap();
    // The world is a 500x250 pixel buffer upscaled 4x onto the 2000x1000
    // window. Nearest keeps every cell a crisp 4x4 block; the default linear
    // filter interpolates between pixels and makes the whole screen blurry.
    texture.set_scale_mode(ScaleMode::Nearest);

    let mut input = Input::new();
    let mut event_pump = sdl_context.event_pump().unwrap();

    let mut world = world::World::new();
    world.update_active_chunks(map::GRID_WIDTH as i32, map::GRID_HEIGHT as i32);

    // --- session state ---
    let (levels, skipped_levels) = campaign::load_campaign();
    let mut save = load_save();
    let mut mode = Mode::Menu;
    let mut paused = false;
    let mut brush = save.brush.min(BRUSH_SIZES.len() - 1);
    let mut selected = 0usize;
    let mut menu_sel = 0usize;
    let mut level_sel = 0usize;
    let mut tick: u64 = 0;
    let mut campaign: Option<Campaign> = None;
    // Sandbox zoom: index into ZOOM_LEVELS, plus the viewport (in cells) the
    // current world texture was built at (the texture is rebuilt when the
    // viewport changes — e.g. campaign entry switches 500x250 -> 500x236).
    let mut zoom_level = DEFAULT_ZOOM_LEVEL;
    let mut current_view = (map::GRID_WIDTH as i32, map::GRID_HEIGHT as i32);

    // Smoke-test hooks (mirror the env-gated bench mode): used for integration
    // checks and screenshot capture without driving the UI.
    //   POWDER_SMOKE_LEVEL=<n>   start directly in campaign level <n>
    //   POWDER_SMOKE_SANDBOX=1   start directly in sandbox mode
    //   POWDER_SMOKE_LEVELSELECT=1  start directly in the level-select screen
    //   POWDER_SMOKE_ZOOM=<i>   sandbox at zoom level <i> (a ZOOM_LEVELS index),
    //                           seeded with a test pattern for headless checks
    //   POWDER_SMOKE_BOOT_CHECK=1  headless boot smoke: render a few frames,
    //                              then print a boot-ok line (levels found)
    //                              and exit — launch-folder verification with
    //                              SDL_VIDEODRIVER=dummy: no window, no input,
    //                              no process kill needed.
    let boot_check = std::env::var_os("POWDER_SMOKE_BOOT_CHECK").is_some();
    let mut boot_frames: u32 = 0;
    if let Ok(n) = std::env::var("POWDER_SMOKE_LEVEL") {
        if let Ok(idx) = n.parse::<usize>() {
            if idx < levels.len() {
                mode = begin_level(
                    &mut world,
                    &levels,
                    &mut save,
                    &mut campaign,
                    &mut tick,
                    &mut selected,
                    &mut paused,
                    &mut brush,
                    idx,
                );
            } else {
                eprintln!(
                    "POWDER_SMOKE_LEVEL={} out of range ({} levels loaded)",
                    idx,
                    levels.len()
                );
            }
        }
    } else if std::env::var_os("POWDER_SMOKE_SANDBOX").is_some() {
        mode = Mode::Sandbox;
        frame_sandbox_camera(&mut world, map::GRID_WIDTH as i32, map::GRID_HEIGHT as i32);
        enter_sandbox(&mut world, map::GRID_WIDTH as i32, map::GRID_HEIGHT as i32);
    } else if std::env::var_os("POWDER_SMOKE_LEVELSELECT").is_some() {
        mode = Mode::LevelSelect;
    } else if let Ok(z) = std::env::var("POWDER_SMOKE_ZOOM") {
        // Boot into the sandbox at a specific zoom level (a ZOOM_LEVELS index)
        // with a seeded test pattern, so zoom rendering and chunk streaming can
        // be verified without driving input. The pattern sits inside the region
        // startup's update_active_chunks loaded, so spawn_at lands.
        mode = Mode::Sandbox;
        if let Ok(zi) = z.parse::<usize>() {
            zoom_level = zi.min(ZOOM_LEVELS.len() - 1);
        }
        let vw = (map::WINDOW_WIDTH / ZOOM_LEVELS[zoom_level] as usize) as i32;
        let vh = (map::WINDOW_HEIGHT / ZOOM_LEVELS[zoom_level] as usize) as i32;
        enter_sandbox(&mut world, vw, vh);
        for y in 20..100 {
            for x in 40..200 {
                world.spawn_at(x, y, ParticalType::Rock);
            }
        }
        for y in 20..80 {
            for x in 240..340 {
                world.spawn_at(x, y, ParticalType::Water);
            }
        }
        for y in 20..60 {
            for x in 380..460 {
                world.spawn_at(x, y, ParticalType::Sand);
            }
        }
    }

    // Fixed-timestep pacing: real elapsed time accumulates into sim ticks.
    let mut last = Instant::now();
    let mut accumulator = 0.0f32;

    'running: loop {
        event::get_mouse_event(&mut event_pump, &mut input);

        if input.quit {
            break 'running;
        }

        // Palette size for the current mode (campaign palette when playing).
        let palette_len = match mode {
            Mode::Playing | Mode::WinOverlay | Mode::LoseOverlay => campaign
                .as_ref()
                .and_then(|c| levels.get(c.index))
                .map(|l| l.palette.len())
                .unwrap_or(0),
            Mode::Sandbox => SANDBOX_PALETTE.len(),
            _ => 0,
        };

        // ---- keys (edge-triggered; auto-repeat filtered in event.rs) ----
        for key in &input.keys {
            match mode {
                Mode::Menu => match key {
                    Keycode::Up => menu_sel = menu_sel.saturating_sub(1),
                    Keycode::Down => menu_sel = (menu_sel + 1) % MENU_ITEMS.len(),
                    Keycode::Return => match menu_sel {
                        0 => {
                            // Campaign → level select.
                            level_sel = level_sel.min(levels.len().saturating_sub(1));
                            mode = Mode::LevelSelect;
                        }
                        1 => {
                            mode = Mode::Sandbox;
                            // Enter the generated world: enable terrain and
                            // prime the starting region at the current zoom's
                            // viewport (+ one chunk of margin).
                            let vw = (map::WINDOW_WIDTH / ZOOM_LEVELS[zoom_level] as usize) as i32;
                            let vh = (map::WINDOW_HEIGHT / ZOOM_LEVELS[zoom_level] as usize) as i32;
                            frame_sandbox_camera(&mut world, vw, vh);
                            enter_sandbox(&mut world, vw, vh);
                            // Restart pacing so the menu duration doesn't cash
                            // out as catch-up ticks.
                            last = Instant::now();
                            accumulator = 0.0;
                        }
                        _ => break 'running, // QUIT
                    },
                    _ => {}
                },
                Mode::LevelSelect => match key {
                    Keycode::Up => level_sel = level_sel.saturating_sub(1),
                    Keycode::Down => {
                        if !levels.is_empty() {
                            level_sel = (level_sel + 1).min(levels.len() - 1);
                        }
                    }
                    Keycode::Return => {
                        // Start the selected level if it exists and is unlocked.
                        if level_sel < levels.len() && level_sel <= save.unlocked {
                            // begin_level opens the level paused (place first,
                            // Space starts) with the one-cell brush selected.
                            mode = begin_level(
                                &mut world,
                                &levels,
                                &mut save,
                                &mut campaign,
                                &mut tick,
                                &mut selected,
                                &mut paused,
                                &mut brush,
                                level_sel,
                            );
                            last = Instant::now();
                            accumulator = 0.0;
                        }
                    }
                    _ => {}
                },
                Mode::Playing | Mode::WinOverlay | Mode::LoseOverlay => match key {
                    // Number keys select palette elements directly (§4.8);
                    // cycling moved to Tab.
                    k if HOTKEYS.contains(k) => {
                        if mode == Mode::Playing {
                            if let Some(idx) = HOTKEYS.iter().position(|h| h == k) {
                                if idx < palette_len {
                                    selected = idx;
                                }
                            }
                        }
                    }
                    Keycode::Tab => {
                        if mode == Mode::Playing && palette_len > 0 {
                            selected = (selected + 1) % palette_len;
                        }
                    }
                    Keycode::R => {
                        // Restart: same level, fresh board + quotas + ticks
                        // (begin_level re-opens it paused, one-cell brush).
                        if let Some(idx) = campaign.as_ref().map(|c| c.index) {
                            mode = begin_level(
                                &mut world,
                                &levels,
                                &mut save,
                                &mut campaign,
                                &mut tick,
                                &mut selected,
                                &mut paused,
                                &mut brush,
                                idx,
                            );
                        }
                    }
                    Keycode::Space => {
                        if mode == Mode::Playing {
                            paused = !paused;
                        }
                    }
                    Keycode::Return => {
                        // Win overlay → next level (or level select after the
                        // last one); lose overlay → retry.
                        match mode {
                            Mode::WinOverlay => {
                                if let Some(next) = campaign.as_ref().map(|c| c.index + 1) {
                                    if next < levels.len() {
                                        mode = begin_level(
                                            &mut world,
                                            &levels,
                                            &mut save,
                                            &mut campaign,
                                            &mut tick,
                                            &mut selected,
                                            &mut paused,
                                            &mut brush,
                                            next,
                                        );
                                    } else {
                                        mode = Mode::LevelSelect;
                                    }
                                }
                            }
                            Mode::LoseOverlay => {
                                if let Some(idx) = campaign.as_ref().map(|c| c.index) {
                                    mode = begin_level(
                                        &mut world,
                                        &levels,
                                        &mut save,
                                        &mut campaign,
                                        &mut tick,
                                        &mut selected,
                                        &mut paused,
                                        &mut brush,
                                        idx,
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                },
                Mode::Sandbox => match key {
                    // Number keys select palette elements directly (§4.8).
                    k if HOTKEYS.contains(k) => {
                        if let Some(idx) = HOTKEYS.iter().position(|h| h == k) {
                            if idx < SANDBOX_PALETTE.len() {
                                selected = idx;
                            }
                        }
                    }
                    Keycode::Tab => selected = (selected + 1) % SANDBOX_PALETTE.len(),
                    Keycode::R => {
                        // Restart: fresh empty sandbox board.
                        reset_sandbox(&mut world);
                        tick = 0;
                    }
                    Keycode::Space => paused = !paused,
                    _ => {}
                },
            }
        }

        // Esc: menu/pause toggle — leaves any mode for the menu (Menu ignores
        // it; quitting is a menu item).
        if input.keys.contains(&Keycode::Escape) && mode != Mode::Menu {
            if mode == Mode::Sandbox {
                // Terrain generation is sandbox-only: leave it off so campaign
                // levels never see generated world streaming in around them.
                world.set_terrain_enabled(false);
            }
            mode = Mode::Menu;
            paused = false;
            campaign = None;
        }

        // Mouse wheel: in the sandbox it zooms (scroll toward the user = zoom
        // in, away = zoom out), anchored on the cursor so the point under it
        // stays put. Holding Ctrl turns the wheel back into the brush-size
        // cycler (1/4/8/12/20 cells, persisted). Campaign keeps wheel = brush.
        if input.wheel != 0 {
            let ctrl = input.is_held(Keycode::LCtrl) || input.is_held(Keycode::RCtrl);
            if mode == Mode::Sandbox && !ctrl {
                let old_ppc = ZOOM_LEVELS[zoom_level];
                let mut steps = input.wheel.unsigned_abs().min(4);
                while steps > 0 {
                    zoom_level = if input.wheel > 0 {
                        zoom_level.saturating_sub(1)
                    } else {
                        (zoom_level + 1).min(ZOOM_LEVELS.len() - 1)
                    };
                    steps -= 1;
                }
                let new_ppc = ZOOM_LEVELS[zoom_level];
                if new_ppc != old_ppc {
                    if let Some(px) = input.cursur_pos {
                        let old_vh = map::WINDOW_HEIGHT as f32 / old_ppc as f32;
                        let new_vh = map::WINDOW_HEIGHT as f32 / new_ppc as f32;
                        // World point under the cursor before the zoom…
                        let wx = world.camera.x + px.x() as f32 / old_ppc as f32;
                        let wy = world.camera.y + (old_vh - px.y() as f32 / old_ppc as f32);
                        // …must stay under the cursor after it.
                        world.camera.x = wx - px.x() as f32 / new_ppc as f32;
                        world.camera.y = wy - (new_vh - px.y() as f32 / new_ppc as f32);
                    }
                }
            } else {
                let mut steps = input.wheel.unsigned_abs().min(8);
                while steps > 0 {
                    brush = if input.wheel > 0 {
                        (brush + 1) % BRUSH_SIZES.len()
                    } else {
                        (brush + BRUSH_SIZES.len() - 1) % BRUSH_SIZES.len()
                    };
                    steps -= 1;
                }
                save.brush = brush;
                write_save(&save);
            }
        }

        // Viewport for the current mode, through the shared campaign layout
        // contract ([`powder::game::layout`]): campaign levels are framed for
        // the fixed [`layout::CAMPAIGN_PPC`] viewport *minus the bottom
        // palette bar* — the world is drawn into the region above the bar
        // ([`layout::HUD_BOTTOM_H`]), which is reserved empty space, so no
        // world cell ever renders under the bar (the "nothing important under
        // the bar" mechanism; powder-capture mirrors the same contract, gated
        // by its `capture_matches_game_world_layout` drift test). The sandbox
        // uses the owner's zoom level over the full window. Computed after
        // the wheel/keys handlers so a zoom or mode change this frame takes
        // effect immediately; the world texture is rebuilt whenever the
        // viewport changes.
        let in_campaign = matches!(mode, Mode::Playing | Mode::WinOverlay | Mode::LoseOverlay);
        let ppc = if in_campaign {
            layout::CAMPAIGN_PPC
        } else {
            ZOOM_LEVELS[zoom_level]
        };
        let (view_w, view_h) = frame_viewport(in_campaign, ppc);
        if (view_w, view_h) != current_view {
            texture = texture_creator
                .create_texture(
                    PixelFormat::XBGR8888,
                    TextureAccess::Streaming,
                    view_w as u32,
                    view_h as u32,
                )
                .unwrap();
            texture.set_scale_mode(ScaleMode::Nearest);
            current_view = (view_w, view_h);
        }
        // Where the world texture blits: campaign → the viewport region above
        // the palette bar (the shared layout contract); sandbox → the full
        // window.
        let texture_dest = frame_world_dest(in_campaign);

        // Panning (sandbox): arrow keys or WASD, Shift to move faster. Speed is
        // scaled by zoom so a held key moves a consistent number of screen
        // pixels at any magnification. Campaign levels fit one viewport.
        if mode == Mode::Sandbox {
            let shift = input.is_held(Keycode::LShift) || input.is_held(Keycode::RShift);
            let speed = PAN_CELLS_PER_FRAME
                * (ZOOM_LEVELS[DEFAULT_ZOOM_LEVEL] as f32 / ppc as f32)
                * if shift { SHIFT_PAN_MULT } else { 1.0 };
            let mut dx = 0.0f32;
            let mut dy = 0.0f32;
            if input.is_held(Keycode::Left) || input.is_held(Keycode::A) {
                dx -= 1.0;
            }
            if input.is_held(Keycode::Right) || input.is_held(Keycode::D) {
                dx += 1.0;
            }
            if input.is_held(Keycode::Up) || input.is_held(Keycode::W) {
                dy += 1.0;
            }
            if input.is_held(Keycode::Down) || input.is_held(Keycode::S) {
                dy -= 1.0;
            }
            world.camera.x += dx * speed;
            world.camera.y += dy * speed;
        }

        // ---- painting / erasing ----
        if let Some(pos) = input.cursur_pos {
            // pos is raw window pixels; convert to world cells at the current
            // zoom (viewport is view_h cells tall, world y increases upward).
            let wx = world.camera.x as i32 + pos.x() / ppc;
            let wy = world.camera.y as i32 + (view_h - pos.y() / ppc);
            let radius = BRUSH_SIZES[brush];
            // The cursor must be over the world viewport: in campaign the
            // bottom palette bar sits over reserved space below the viewport,
            // so clicks there must not paint into the world.
            let cursor_in_world = pos.y() < view_h * ppc;
            match mode {
                Mode::Sandbox => {
                    // Unlimited paint; erase is free.
                    if cursor_in_world && input.mouse_left {
                        paint_circle(
                            &mut world,
                            wx,
                            wy,
                            SANDBOX_PALETTE[selected.min(SANDBOX_PALETTE.len() - 1)].clone(),
                            radius,
                            None,
                        );
                    } else if cursor_in_world && input.mouse_right {
                        erase_circle(&mut world, wx, wy, radius);
                    }
                }
                Mode::Playing => {
                    if cursor_in_world {
                        if let Some(camp) = campaign.as_mut() {
                            let palette = &levels[camp.index].palette;
                            if input.mouse_left {
                                // Paint costs quota; blocked at 0. The campaign
                                // mouse path lives in the library
                                // (campaign::Campaign::paint) so headless
                                // drivers run the exact code the mouse drives.
                                camp.paint(&mut world, palette, selected, wx, wy, radius);
                            } else if input.mouse_right {
                                // Campaign erase: undoes the player's own
                                // placement (refunding its quota) and refuses
                                // the level's own material — the mouse path
                                // lives in the library (campaign::Campaign::erase).
                                camp.erase(&mut world, palette, wx, wy, radius);
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        // ---- simulation: fixed 100 Hz timestep (unchanged underneath all
        // modes); paused skips ticks but keeps rendering; win/lose overlays
        // freeze the sim ----
        let sim_active = (mode == Mode::Sandbox || mode == Mode::Playing) && !paused;
        let mut behind = false;
        // Accumulate real time since the last frame, capped so that a long
        // stall cannot make us simulate a huge backlog in one go.
        let now = Instant::now();
        if sim_active {
            accumulator += now.duration_since(last).as_secs_f32();
            if accumulator > MAX_TICKS_PER_FRAME as f32 * TICK_SECS {
                accumulator = MAX_TICKS_PER_FRAME as f32 * TICK_SECS;
                behind = true;
            }

            // One sim tick per fixed 1/100 s of elapsed time; render every frame.
            let mut ticks = 0;
            while accumulator >= TICK_SECS && ticks < MAX_TICKS_PER_FRAME {
                world.update_active_chunks(view_w, view_h);
                sim::update(&mut world);
                tick += 1;
                accumulator -= TICK_SECS;
                ticks += 1;

                // Goal evaluation every 10 ticks (campaign only). A settled
                // goal freezes the sim immediately (break) behind its overlay.
                if mode == Mode::Playing && tick % GOAL_EVAL_EVERY == 0 {
                    if let Some(camp) = campaign.as_mut() {
                        match evaluate_goal(camp, &world, tick, &levels, &mut save) {
                            Some(true) => {
                                mode = Mode::WinOverlay;
                                break;
                            }
                            Some(false) => {
                                mode = Mode::LoseOverlay;
                                break;
                            }
                            None => {}
                        }
                    }
                }
            }
        }
        last = now;

        // ---- render ----
        match mode {
            Mode::Menu => render_menu(&mut canvas, menu_sel),
            Mode::LevelSelect => {
                render_level_select(&mut canvas, level_sel, &levels, &save, skipped_levels)
            }
            Mode::Sandbox => {
                render::draw_texture(&mut canvas, &mut texture, &world, view_w, view_h, None);

                let chips: Vec<ChipInfo> = SANDBOX_PALETTE
                    .iter()
                    .enumerate()
                    .map(|(i, t)| ChipInfo {
                        hotkey: HOTKEY_LABELS[i],
                        name: t.name(),
                        color: swatch_for(t),
                        quota: None, // sandbox: unlimited
                    })
                    .collect();
                let zones: Vec<ZoneRect> = Vec::new();
                let hud = HudState {
                    level_name: "SANDBOX",
                    goal_objective: "", // no objective line in sandbox
                    goal_text: "",      // no goal line in sandbox
                    tick,
                    par_ticks: None,
                    chips: &chips,
                    selected,
                    zones: &zones,
                    camera: (world.camera.x as i32, world.camera.y as i32),
                    view_h,
                    paused,
                    brush_radius: BRUSH_SIZES[brush],
                    hint: "", // sandbox: no pause hint (unlimited paint, no goals)
                };
                render::draw_zones(&mut canvas, &hud);
                render::draw_hud_top(&mut canvas, &hud);
                render::draw_hud_bottom(&mut canvas, &hud);
            }
            Mode::Playing | Mode::WinOverlay | Mode::LoseOverlay => {
                render::draw_texture(
                    &mut canvas,
                    &mut texture,
                    &world,
                    view_w,
                    view_h,
                    texture_dest,
                );
                if let Some(camp) = &campaign {
                    if let Some(level) = levels.get(camp.index) {
                        // A campaign level opens paused (see [`begin_level`]):
                        // while it sits paused before its first tick, show the
                        // placement hint under the PAUSED indicator. Once the
                        // clock has run (tick > 0) or the level is running, no
                        // hint — a mid-level pause shows only PAUSED.
                        let hint = if mode == Mode::Playing && paused && tick == 0 {
                            render::PAUSE_HINT
                        } else {
                            ""
                        };
                        // Every zone carries a visible label: the authored one
                        // when present, else the id title-cased (never blank,
                        // never the raw id) — `render::draw_zones` draws it on
                        // the board.
                        let zone_labels: Vec<String> =
                            level.zones.iter().map(|z| z.display_label()).collect();
                        let zones: Vec<ZoneRect> = level
                            .zones
                            .iter()
                            .zip(&zone_labels)
                            .map(|(z, label)| ZoneRect {
                                x: z.x,
                                y: z.y,
                                w: z.w,
                                h: z.h,
                                label: label.as_str(),
                            })
                            .collect();
                        let chips: Vec<ChipInfo> = level
                            .palette
                            .iter()
                            .enumerate()
                            .map(|(i, p)| ChipInfo {
                                hotkey: HOTKEY_LABELS.get(i).copied().unwrap_or("?"),
                                name: p.element.name(),
                                color: swatch_for(&p.element),
                                quota: Some(camp.quota[i]),
                            })
                            .collect();
                        let hud = HudState {
                            level_name: &level.name,
                            goal_objective: &camp.goal_objective,
                            goal_text: &camp.goal_text,
                            tick,
                            par_ticks: Some(level.par_ticks as u64),
                            chips: &chips,
                            selected,
                            zones: &zones,
                            camera: (world.camera.x as i32, world.camera.y as i32),
                            view_h,
                            paused,
                            brush_radius: BRUSH_SIZES[brush],
                            hint,
                        };
                        render::draw_zones(&mut canvas, &hud);
                        render::draw_hud_top(&mut canvas, &hud);
                        render::draw_hud_bottom(&mut canvas, &hud);

                        if mode == Mode::WinOverlay || mode == Mode::LoseOverlay {
                            let rec = save.levels.get(camp.index);
                            let won = mode == Mode::WinOverlay;
                            render::draw_overlay(
                                &mut canvas,
                                &OverlayState {
                                    won,
                                    level_name: &level.name,
                                    ticks: tick,
                                    par_ticks: Some(level.par_ticks as u64),
                                    stars: if won {
                                        rec.map(|r| r.stars).unwrap_or(0)
                                    } else {
                                        0
                                    },
                                    best_ticks: rec.and_then(|r| {
                                        if r.won {
                                            Some(r.best_ticks)
                                        } else {
                                            None
                                        }
                                    }),
                                    reason: if won { "" } else { &camp.lose_reason },
                                },
                            );
                        }
                    }
                }
            }
        }

        canvas.present();

        // Headless boot check: a fixed number of frames, then a self-terminating
        // success line (see the hook docs above).
        if boot_check {
            boot_frames += 1;
            if boot_frames >= BOOT_CHECK_FRAMES {
                eprintln!(
                    "powder: boot check ok: {} level(s) loaded, {} frame(s) rendered",
                    levels.len(),
                    boot_frames
                );
                break 'running;
            }
        }

        input.keys.clear();
        input.wheel = 0;

        // If we were behind, loop immediately to catch up; otherwise sleep
        // out the remainder of the tick so the loop runs at ~100 Hz.
        if !behind {
            std::thread::sleep(std::time::Duration::from_secs_f32(
                (TICK_SECS - accumulator).max(0.0),
            ));
        }
    }
}

/// Menu screen: title, decorative stars, selectable items, hint line.
fn render_menu<T: sdl3::render::RenderTarget>(canvas: &mut sdl3::render::Canvas<T>, sel: usize) {
    canvas.set_draw_color(Color::RGB(10, 10, 16));
    let _ = canvas.clear();

    let title = "POWDER";
    let tw = render::text_width(title, 6);
    render::draw_text(
        canvas,
        title,
        (map::WINDOW_WIDTH as i32 - tw) / 2,
        200,
        Color::RGB(240, 240, 240),
        6,
    );
    // Decorative stars above the title (also exercises draw_star).
    for i in 0..3i32 {
        render::draw_star(
            canvas,
            map::WINDOW_WIDTH as i32 / 2 + (i - 1) * 90,
            140,
            2,
            true,
            Color::RGB(255, 215, 0),
        );
    }

    for (i, item) in MENU_ITEMS.iter().enumerate() {
        let selected = i == sel;
        let label = if selected {
            format!("> {} <", item)
        } else {
            format!("  {}  ", item)
        };
        let lw = render::text_width(&label, 3);
        render::draw_text(
            canvas,
            &label,
            (map::WINDOW_WIDTH as i32 - lw) / 2,
            420 + i as i32 * 64,
            if selected {
                Color::RGB(255, 215, 0)
            } else {
                Color::RGB(160, 160, 160)
            },
            3,
        );
    }

    let hint = "UP/DOWN SELECT   ENTER CONFIRM";
    let hw = render::text_width(hint, 2);
    render::draw_text(
        canvas,
        hint,
        (map::WINDOW_WIDTH as i32 - hw) / 2,
        map::WINDOW_HEIGHT as i32 - 80,
        Color::RGB(110, 110, 110),
        2,
    );
}

/// Level-select screen: numbered levels with best stars and lock state.
fn render_level_select<T: sdl3::render::RenderTarget>(
    canvas: &mut sdl3::render::Canvas<T>,
    sel: usize,
    levels: &[Level],
    save: &SaveData,
    skipped: usize,
) {
    canvas.set_draw_color(Color::RGB(10, 10, 16));
    let _ = canvas.clear();

    let title = "SELECT LEVEL";
    let tw = render::text_width(title, 4);
    render::draw_text(
        canvas,
        title,
        (map::WINDOW_WIDTH as i32 - tw) / 2,
        80,
        Color::RGB(240, 240, 240),
        4,
    );

    if levels.is_empty() {
        let empty = "NO LEVELS FOUND - PLACE LEVELS IN levels/*.json";
        let ew = render::text_width(empty, 2);
        render::draw_text(
            canvas,
            empty,
            (map::WINDOW_WIDTH as i32 - ew) / 2,
            300,
            Color::RGB(150, 150, 150),
            2,
        );
    } else {
        // Up to 14 rows fit the screen at 48 px each.
        for (i, level) in levels.iter().enumerate().take(14) {
            let y = 200 + i as i32 * 48;
            let locked = i > save.unlocked;
            let rec = save.levels.get(i);
            let stars = rec.map(|r| r.stars).unwrap_or(0);

            let mut label = format!("{}. {}", i + 1, level.name);
            if locked {
                label.push_str("   [LOCKED]");
            }
            let color = if locked {
                Color::RGB(90, 90, 90)
            } else if i == sel {
                Color::RGB(255, 215, 0)
            } else {
                Color::RGB(200, 200, 200)
            };
            let marker = if i == sel && !locked { "> " } else { "  " };
            render::draw_text(canvas, &format!("{}{}", marker, label), 300, y, color, 2);

            // Best ticks + star shapes on the right.
            if let Some(r) = rec {
                if r.won {
                    let bline = format!("BEST {}", r.best_ticks);
                    render::draw_text(canvas, &bline, 1300, y, Color::RGB(150, 150, 150), 2);
                }
            }
            for s in 0..3i32 {
                let earned = s < stars as i32 && !locked;
                render::draw_star(
                    canvas,
                    1650 + s * 40,
                    y + 8,
                    1,
                    earned,
                    if earned {
                        Color::RGB(255, 215, 0)
                    } else {
                        Color::RGB(80, 80, 80)
                    },
                );
            }
        }
        if skipped > 0 {
            let note = format!("{} LEVEL FILE(S) SKIPPED - SEE CONSOLE", skipped);
            render::draw_text(
                canvas,
                &note,
                300,
                map::WINDOW_HEIGHT as i32 - 140,
                Color::RGB(200, 120, 120),
                2,
            );
        }
    }

    let hint = "UP/DOWN SELECT   ENTER PLAY   ESC BACK";
    let hw = render::text_width(hint, 2);
    render::draw_text(
        canvas,
        hint,
        (map::WINDOW_WIDTH as i32 - hw) / 2,
        map::WINDOW_HEIGHT as i32 - 80,
        Color::RGB(110, 110, 110),
        2,
    );
}

/// Per-frame world viewport (in cells) for the current mode, through the
/// shared layout contract ([`powder::game::layout`]): campaign → the world
/// rows above the reserved palette-bar band (the same framing powder-capture
/// mirrors — pinned to the contract by
/// `campaign_frame_layout_matches_shared_contract` in the render tests);
/// sandbox → the full window at the owner's zoom.
fn frame_viewport(in_campaign: bool, ppc: i32) -> (i32, i32) {
    if in_campaign {
        layout::campaign_view_cells()
    } else {
        (
            (map::WINDOW_WIDTH / ppc as usize) as i32,
            (map::WINDOW_HEIGHT / ppc as usize) as i32,
        )
    }
}

/// Where the world texture blits for the current mode: campaign → the
/// viewport region above the palette bar (the shared layout contract's
/// [`layout::campaign_world_dest_px`]); sandbox → the full window (`None`).
fn frame_world_dest(in_campaign: bool) -> Option<(i32, i32, i32, i32)> {
    if in_campaign {
        Some(layout::campaign_world_dest_px())
    } else {
        None
    }
}

/// Enter the sandbox: turn on procedural terrain generation and guarantee a
/// generated starting region around the camera — the current viewport plus
/// one chunk of margin. Chunks that already hold content (player builds from
/// an earlier session) are kept; void chunks are filled with terrain. Called
/// from every path into [`Mode::Sandbox`].
fn enter_sandbox(world: &mut world::World, view_w: i32, view_h: i32) {
    world.set_terrain_enabled(true);
    // Refill void chunks already in memory (streamed in before terrain was
    // enabled — e.g. the startup viewport load), then guarantee the starting
    // region around the camera: viewport plus one chunk of margin.
    world.refill_terrain_voids();
    let pad = 32;
    let x0 = world.camera.x as i32 - pad;
    let y0 = world.camera.y as i32 - pad;
    terrain::generate_starting_region(world, x0, y0, view_w + 2 * pad, view_h + 2 * pad);
}

/// Frame the opening sandbox picture: when the camera is still at the default
/// origin, drop it so the terrain surface sits around 60 % up the viewport —
/// the composition reads as ground under a gradient sky instead of half-empty
/// sky. A camera the player has panned is left exactly where they left it.
/// Only fresh sandbox entries frame; a reset keeps the player's viewpoint.
fn frame_sandbox_camera(world: &mut world::World, view_w: i32, view_h: i32) {
    if world.camera.x != 0.0 || world.camera.y != 0.0 {
        return;
    }
    let mid_x = (view_w / 2).max(0);
    let surf = terrain::height_at(mid_x, world.seed).floor() as f32;
    world.camera.y = surf - view_h as f32 * 0.6;
}

/// Reset the sandbox world to a freshly generated board.
///
/// Chunks persist to `world/chunks/` and are reloaded by
/// [`world::World::update_active_chunks`], so a true reset must drop the files
/// too (gitignored game state — never committed). The world is then cleared
/// and reseeded from its current seed for a deterministic spawn stream, and
/// the starting terrain is regenerated around the camera.
fn reset_sandbox(world: &mut world::World) {
    let _ = std::fs::remove_dir_all("world/chunks");
    world.clear();
    world.reseed(world.seed);
    // Default viewport; the next frame re-activates for the current zoom.
    world.update_active_chunks(map::GRID_WIDTH as i32, map::GRID_HEIGHT as i32);
    // Terrain generation stays enabled: regenerate the starting world.
    enter_sandbox(world, map::GRID_WIDTH as i32, map::GRID_HEIGHT as i32);
}

// The painting primitives live in the library: powder::game::paint::{
// paint_circle, erase_circle} — imported above; the sandbox and campaign
// branches above call them directly.

// ---------------------------------------------------------------------------
// Tests — launch-time path resolution (levels discovery from any launch
// folder). The helpers under test are pure (cwd + exe dir in, levels root
// out), so they are exercised here with temporary directory layouts instead
// of touching the process working directory.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// A unique scratch directory under %TEMP% for one test (test threads run
    /// in parallel: tag + pid + nanos keep the names apart).
    fn scratch_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "powder-levels-{}-{}-{}",
            tag,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).expect("create scratch dir");
        dir
    }

    fn rm_rf(path: &Path) {
        let _ = fs::remove_dir_all(path);
    }

    /// Seed `<root>/levels/` with the given file names.
    fn seed_levels(root: &Path, names: &[&str]) {
        let dir = root.join("levels");
        fs::create_dir_all(&dir).unwrap();
        for name in names {
            fs::write(dir.join(name), "{}").unwrap();
        }
    }

    #[test]
    fn cwd_levels_root_wins_over_the_exe_walk() {
        // Launching from a folder that has levels/ keeps the CWD hit even
        // when the exe's own ancestry has one too — the repo-root launch
        // behaves exactly as before.
        let cwd = scratch_dir("cwd-wins");
        let exe_dir = scratch_dir("cwd-wins-exe");
        seed_levels(&cwd, &["01-cwd.json"]);
        seed_levels(&exe_dir, &["01-exe.json"]);
        assert_eq!(find_levels_root(&cwd, Some(&exe_dir)), Some(cwd.clone()));
        rm_rf(&cwd);
        rm_rf(&exe_dir);
    }

    #[test]
    fn exe_ancestor_walk_finds_the_repo_root() {
        // Fake install layout: <repo>/target/release/powder.exe launched from
        // an unrelated folder (the double-click / shortcut case): the walk
        // goes exe_dir -> target -> repo and finds the repo's levels/.
        let repo = scratch_dir("exe-walk-repo");
        seed_levels(&repo, &["01-first-rain.json", "02-the-grove.json"]);
        let exe_dir = repo.join("target").join("release");
        fs::create_dir_all(&exe_dir).unwrap();
        let launch_cwd = scratch_dir("exe-walk-launch");
        assert_eq!(
            find_levels_root(&launch_cwd, Some(&exe_dir)),
            Some(repo.clone())
        );
        rm_rf(&repo);
        rm_rf(&launch_cwd);
    }

    #[test]
    fn levels_dir_without_json_is_not_usable() {
        // A levels/ holding only a README (the shipped levels/README.md case)
        // or nothing at all must not be accepted as a level set.
        let readme_only = scratch_dir("readme-only");
        fs::create_dir_all(readme_only.join("levels")).unwrap();
        fs::write(
            readme_only.join("levels").join("README.md"),
            "levels live here",
        )
        .unwrap();
        assert_eq!(find_levels_root(&readme_only, None), None);
        let empty = scratch_dir("empty-levels");
        fs::create_dir_all(empty.join("levels")).unwrap();
        assert_eq!(find_levels_root(&empty, None), None);
        rm_rf(&readme_only);
        rm_rf(&empty);
    }

    #[test]
    fn walk_is_bounded_and_tolerates_a_missing_exe_dir() {
        // A deep chain with no levels anywhere: the bounded walk must stop
        // and return None (no runaway, no panic); with no exe dir at all
        // (current_exe unavailable) only the CWD is searched.
        let root = scratch_dir("bounded");
        let exe_dir = root
            .join("a")
            .join("b")
            .join("c")
            .join("d")
            .join("e")
            .join("f");
        fs::create_dir_all(&exe_dir).unwrap();
        assert_eq!(find_levels_root(&root, Some(&exe_dir)), None);
        assert_eq!(find_levels_root(&root, None), None);
        rm_rf(&root);
    }

    #[test]
    fn shipped_repo_levels_are_discoverable_from_the_crate_root() {
        // The real repo layout (levels/ with the shipped JSONs + README.md)
        // is a levels root when launched from the crate root — the CWD-first
        // path cargo and `make run` use.
        let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(levels_dir_is_usable(&crate_root.join("levels")));
        assert_eq!(
            find_levels_root(crate_root, None),
            Some(crate_root.to_path_buf())
        );
    }
}
