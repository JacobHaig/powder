//! Scripted winning runs for campaign levels — the shared source of truth
//! behind both "is this level winnable?" and its progression captures.
//!
//! Every shipped level's *intended solution* is encoded here as a deterministic
//! paint script: the same [`crate::sim::update`] / [`World::spawn_at`] /
//! [`GoalEvaluator`] pipeline `levelgen playtest` drives. Two consumers share
//! it, so the playtest verdict and the start/mid/end pictures can never drift
//! apart:
//!
//! * `levelgen playtest` runs the script and judges the engine's own goal
//!   evaluator (winnable / losable verification);
//! * the winning-run capture path (`powder-capture --win-run`) runs the same
//!   script, captures the start (tick 0), a middle moment with the player's
//!   material on the board, and the winning tick — and refuses to write
//!   anything unless the run ends on [`GoalOutcome::Won`]. A progression shot
//!   that does not end on a win is a bug, not a deliverable.
//!
//! The geometry constants the scripts and the level builders share (the Oil
//! Cache defence berm, the Acid Bath gate/cistern layout, and the round-2
//! clarity rework's play-area constants for L5-L7 and L10-L12) live here too:
//! the levelgen builders import them, so terrain and solution can never
//! disagree about where the puzzle's moving parts are.
//!
//! Determinism: scripts paint through the world-level spawn stream and only
//! the seeded sim advances the world — same level + same script ⇒ same result.

use crate::game::goals::{GoalEvaluator, GoalOutcome, GoalSpec};
use crate::game::levels::Level;
use crate::map::ParticalType;
use crate::sim::update;
use crate::world::World;

// ---------------------------------------------------------------------------
// L1 — First Rain: the pour-into-the-basin run (shared with the level
// builder's design notes and the playtest diagnostics).
//
// Rolling sand dunes cover the left half (x 0–340); the right half holds a
// dry basin (floor y 4, walls x 350 / x 480 up to y 24). The outlet zone
// (x 430–480, y 4–20) sits inside the basin, clear of the palette-bar band.
// The intended solution is the plain pour: water down at x 455 falls into
// the basin interior and pools in the outlet.
// ---------------------------------------------------------------------------

/// Pour point: one water cell per tick, above the basin interior (the basin
/// runs x 351–479, open to the sky above y 24). The fall lands inside the
/// outlet zone and pools on the bedrock floor.
pub const FIRST_RAIN_POUR_X: i32 = 455;
pub const FIRST_RAIN_POUR_Y: i32 = 50;
/// The outlet zone rect (mirrors the level file's zone; the capture paths
/// and the playtest read the geometry from here, never from the goal text).
pub const FIRST_RAIN_OUTLET_X: i32 = 430;
pub const FIRST_RAIN_OUTLET_Y: i32 = 4;
pub const FIRST_RAIN_OUTLET_W: i32 = 50;
pub const FIRST_RAIN_OUTLET_H: i32 = 16;
/// Tick budget for the pour script (the scenario's proven horizon).
pub const FIRST_RAIN_MAX_TICKS: u32 = 600;

// ---------------------------------------------------------------------------
// L2 — The Grove: the single-drop snuff (shared with the playtest script).
//
// Five wood columns (x 59–61, 129–131, 199–201, 269–271, 339–341, y 8–32)
// stand on a sand floor (top y 6). Fires burn at the base of columns 2 and
// 4: two fires flanking a centre gap under each column base — (129, 7) +
// (131, 7) and (269, 7) + (271, 7). Water poured beside a fire snuffs it (the
// extinguish rule); the gap cell is itself a cardinal neighbour of BOTH
// flanking fires, and because the sim checks the water before it spreads,
// fires snuffed on their first tick never ignite the columns at all.
//
// Why the pockets (the round-5 rework): the round-4 fires sat at y 7 on solid
// sand, so a water line could only rest at the fire row — a hand that drew
// the line 1-2 cells low painted into sand and no water landed at all (the
// robustness sweep measured 1/20 on single-click snuffs). The sand cell
// directly under each fire is now carved (the snuff pockets, y 6): water
// drawn 1-2 cells low rests in a pocket on the y=5 sand, right under a fire,
// and snuffs it on the first tick. The human plan (the proof harness) draws a
// short water line across the gap and both fires at y 7 plus a shorter line
// one row above — however the hand lands 1-2 cells off, water rests on a
// cardinal neighbour of every fire of its pair. The scripted snuff below is
// the tick-perfect form: one water cell beside each fire line, snuffing every
// line on its first tick, losing no wood. Doing nothing still loses: the
// flanking fires ignite the column bases and burn both threatened columns
// down (the playtest's no-water scenario).
//
// The goal (KeepAlive Wood ≥ min_count) settles at `until_tick`; the star
// rule rates the win by the wood still standing (`survival_stars`).
// ---------------------------------------------------------------------------

/// Snuff spots: the cells beside each two-cell fire line — one cell outside
/// each fire (cardinal neighbours of the fire cells). Water placed here on
/// the level's opening pause snuffs the whole line on the fires' first tick.
pub const GROVE_SNUFF_SPOTS: [(i32, i32); 4] = [(128, 7), (132, 7), (268, 7), (272, 7)];
/// The snuff tick: every line is snuffed at tick 0 — the fires are checked
/// against adjacent water before they can spread, so a line snuffed on its
/// first tick never ignites the column.
pub const GROVE_SNUFF_TICK: u32 = 0;
/// The middle capture moment: the water is on the board and both fire lines
/// are snuffed — material placed, the threat out, the grove standing.
pub const GROVE_MID_TICK: u32 = 10;

// ---------------------------------------------------------------------------
// L3 — Pyre: the five-pyre ignition (shared with the level builder).
//
// Five solid pyre stacks (11 wide × 6 tall, y 4–9) at centres 90 / 170 /
// 250 / 330 / 410. One fire per stack centre is the coverage puzzle: fire
// spreads through dense wood in 2D, but a misplaced fire leaves its stack
// standing and EraseAll fails. The goal settles when the last wood cell
// burns; the star rule is tick-based (a speed goal).
//
// A fire lives 100–300 ticks and ignites wood at 2 %/tick, so a single fire
// expires before its stack catches ~3 % of the time (the round-4 rework's
// spare-fire rationale). The Fire quota is 40 (round-5): the human plan lights
// each pyre with a short hand-drawn line — a row across the stack and a short
// diagonal climb to a column of fire cells above the stack top — so whatever
// 1-2-cell slip the hand adds, two fire cells land on the stack's ignition
// halo (the centre column on the top halo row, a row cell on a side halo cell)
// and the doubled fire burns the stack to ash; the cells inside the wood cost
// no quota (paint only lands on Air), so the five-line play spends ~20 of the
// 40 at rest and the unspent slack carries the 3★ rule and the sweep jitter's
// extra paint (measured: a heavy slip spends ~37; at 30 the quota exhausted in
// ~10 % of variations). The spare fires also let a player relight an expired
// stack.
// The script below is the tick-perfect form of the same solution: one fire
// per stack.
// ---------------------------------------------------------------------------

/// Ignition points: the centre of each pyre stack — one fire per pyre.
pub const PYRE_FIRE_POINTS: [(i32, i32); 5] = [(90, 6), (170, 6), (250, 6), (330, 6), (410, 6)];
/// Tick budget for the burn script (the scenario's proven horizon).
pub const PYRE_MAX_TICKS: u32 = 1500;

// ---------------------------------------------------------------------------
// L4 — The Dam: the mouth-plug defence (shared with the level builder).
//
// The lake (x 21–149, y 4–40, 4773 cells) is held by walls at x 20 and
// x 150; the right wall carries the conduit mouth (the only leak, x 150,
// open y 4–28). The lake drains through it into the enclosed conduit
// (x 151–399, interior y 4–28, rock roof y 29–31), which feeds the sand
// runout (x 400–479) under the protected zone. A thin water sheet stalls on
// the flat; a deep body flows — so the plug must land before the conduit
// deepens. The goal (Contain Water ∉ zone) settles at `until_tick`; the star
// rule rates the win by the lake body still held (`survival_stars`).
// ---------------------------------------------------------------------------

/// The conduit mouth: the only leak, x 150, open y 4–28.
pub const DAM_MOUTH_X: i32 = 150;
pub const DAM_MOUTH_Y0: i32 = 4;
pub const DAM_MOUTH_Y1: i32 = 28;
/// Conduit: x 151–399, interior y 4–28, rock roof y 29–31.
pub const DAM_TUNNEL_X1: i32 = 399;
/// The lake body the dam holds: x 21–149, y 4–40. The Contain star rule
/// rates a win by how much of this body is still held at the win tick.
pub const DAM_LAKE_X: i32 = 21;
pub const DAM_LAKE_W: i32 = 129;
pub const DAM_LAKE_Y: i32 = 4;
pub const DAM_LAKE_H: i32 = 37;
/// Tick the scripted defence plugs the mouth: rock fills the opening y 4–28
/// (25 cells of the 30 rock quota).
pub const DAM_PLUG_TICK: u32 = 20;
/// The middle capture moment: the plug is on the board and the conduit is
/// still draining — material placed, threat in motion.
pub const DAM_MID_TICK: u32 = 40;

// ---------------------------------------------------------------------------
// L8 — The Oil Cache: the defence berm (shared with the level builder's
// design notes and the playtest diagnostics).
// ---------------------------------------------------------------------------

/// The playtest defence: a rock wall on the step-9 tread (tread y 111,
/// x 57–59), catching the cascade that falls off step 8. The lava pools on
/// the step-8 tread behind it (bounded west by step 7's taller body); the
/// wall must stand above the pool the (reworked, wider) lava pocket forms —
/// a 12-tall berm overtopped, a 19-tall one held the old 12-cell pocket, and
/// the 48-cell pocket needs the 30-tall wall (y 112–141).
pub const OIL_CACHE_BERM_X: i32 = 57;
pub const OIL_CACHE_BERM_Y0: i32 = 112;
pub const OIL_CACHE_BERM_Y1: i32 = 141;
/// Tick the scripted defence places the berm (the player builds it while the
/// cascade is still on the upper treads).
pub const OIL_CACHE_BERM_TICK: u32 = 20;
/// The middle capture moment: the berm is on the board and the lava is
/// mid-staircase (material placed, threat in motion).
pub const OIL_CACHE_MID_TICK: u32 = 120;

// ---------------------------------------------------------------------------
// L9 — Acid Bath: the two-gate cascade (shared with the level builder and
// the playtest script). The reservoir is high on the west mesa; gate A dams
// its east edge, a 3-cell gap follows, then gate B; dissolving both releases
// the stored body as one torrent down the vertical fall into the cistern.
// ---------------------------------------------------------------------------

/// Wood gate A: x 331–334, y 171–190 (top 190), at the mesa's east edge.
pub const ACID_GATE_A_X: i32 = 331;
pub const ACID_GATE_A_W: i32 = 4;
/// Acid pour point for gate A: above the gate top (y 190), rotated across
/// its width — poured on top every dissolve target is wood.
pub const ACID_GATE_A_POUR_Y: i32 = 192;
/// Wood gate B: x 338–341, y 171–190, 3 cells east of gate A (the x 335–337
/// gap between them makes the two bites distinct).
pub const ACID_GATE_B_X: i32 = 338;
pub const ACID_GATE_B_W: i32 = 4;
/// Acid pour point for gate B: above its top, rotated across its width.
pub const ACID_GATE_B_POUR_X: i32 = 338;
pub const ACID_GATE_B_POUR_Y: i32 = 192;
/// The gap between the gates (where the reservoir stocks up behind gate B).
pub const ACID_GAP_X: i32 = 335;
pub const ACID_GAP_W: i32 = 3;

// ---------------------------------------------------------------------------
// L5 — Oil Run: the snuffed-shaft oil run (shared with the level builder).
//
// The pour shaft drops ~185 cells from the top of the board to the brazier
// basin on its pedestal; a terrain fire burns in the shaft mid-fall. Oil
// poured past a burning fire ignites (25 %/tick), so the run is: snuff the
// fire with water beside it (tick 0), then pour the oil quota down the shaft
// mouth. The brazier zone sits on the pedestal top (y 16+), clear of the
// palette-bar band.
// ---------------------------------------------------------------------------

/// Pour shaft: rock walls x 100 / x 112 (y 21-200); interior x 101-111 is
/// the falling column. The shaft mouth opens into the brazier basin below.
pub const OIL_RUN_SHAFT_WEST_X: i32 = 100;
pub const OIL_RUN_SHAFT_EAST_X: i32 = 112;
pub const OIL_RUN_SHAFT_Y0: i32 = 21;
pub const OIL_RUN_SHAFT_Y1: i32 = 200;
/// The hazard: a fire burning in the shaft at (106, 100), mid-fall.
pub const OIL_RUN_FIRE_X: i32 = 106;
pub const OIL_RUN_FIRE_Y: i32 = 100;
/// Snuff points: one cell either side of the fire — water painted here is a
/// cardinal neighbour on the fire's own tick (the extinguish rule).
pub const OIL_RUN_SNUFF_WEST: (i32, i32) = (105, 100);
pub const OIL_RUN_SNUFF_EAST: (i32, i32) = (107, 100);
/// Oil pour point: above the shaft top (y 200), the falling column enters the
/// shaft here and runs ~185 cells down to the basin.
pub const OIL_RUN_POUR_X: i32 = 106;
pub const OIL_RUN_POUR_Y: i32 = 205;
/// First oil pour tick (the fire is snuffed at tick 0; the pour waits a beat
/// so the snuff settles).
pub const OIL_RUN_POUR_START: u32 = 5;
/// The brazier basin: rock walls x 80 / x 230 on the pedestal (top y 15);
/// the zone is the basin interior above the pedestal top (y 16-29).
pub const OIL_RUN_BRAZIER_X: i32 = 90;
pub const OIL_RUN_BRAZIER_Y: i32 = 16;
pub const OIL_RUN_BRAZIER_W: i32 = 130;
pub const OIL_RUN_BRAZIER_H: i32 = 14;
/// Tick budget for the oil-run script (the scenario's proven horizon).
pub const OIL_RUN_MAX_TICKS: u32 = 700;

// ---------------------------------------------------------------------------
// L6 — Powder Cache: the five-fuse coverage puzzle (shared with the level
// builder). Five gunpowder caches 90 cells apart on a rock shelf; the fuse
// radius is 6, so no cache can light another — each needs its own fire, and
// all five must be lit promptly: gunpowder slumps to its angle of repose
// within a few ticks, and a slumped cache can shed cells beyond the fuse
// reach (measured: one fuse per 100 ticks strands 2 cells, the goal never
// settles). The script lights all five fuses at tick 0 — the prompt light a
// player gives, and the only light that burns every cache.
// ---------------------------------------------------------------------------

/// Ignition points: one fire above each cache top (cache y 16-20 on the
/// shelf, top y 15). Fire placed here ignites the cache on the next tick.
pub const POWDER_CACHE_FIRE_POINTS: [(i32, i32); 5] =
    [(70, 21), (160, 21), (250, 21), (340, 21), (430, 21)];
/// The middle capture moment: the fuses are lit (all five fires on the
/// board) and the first cache is going up — material placed, the chain in
/// motion. The whole run settles in a handful of ticks (a lit cache
/// chain-detonates in ~2), so the middle moment is tick 1.
pub const POWDER_CACHE_MID_TICK: u32 = 1;
/// Tick budget for the five-fuse script.
pub const POWDER_CACHE_MAX_TICKS: u32 = 800;

// ---------------------------------------------------------------------------
// L7 — Steam and Stone: the two-pour transmute (shared with the level
// builder). The board is deliberately rock-free, so every rock cell in the
// world is player-created: pour the water quota into the dry mixing basin,
// then the lava quota — each lava-water contact cools to rock.
// ---------------------------------------------------------------------------

/// Mixing basin: sand walls x 180 / x 320 (y 8-52); interior x 181-319.
/// Wide enough that the poured water spreads into a film the lava meets
/// wherever it lands (a narrow basin lets the first rock pile up and shield
/// the pour point from the water — measured in playtest).
pub const STEAM_BASIN_WEST_X: i32 = 180;
pub const STEAM_BASIN_EAST_X: i32 = 320;
pub const STEAM_BASIN_Y0: i32 = 8;
pub const STEAM_BASIN_Y1: i32 = 52;
/// Pour band: both pours rotate across x 222-278 (the basin's middle) — a
/// single-point pour wastes lava on dry sand (measured: 22/45 rock).
pub const STEAM_POUR_X0: i32 = 222;
pub const STEAM_POUR_W: i32 = 57;
/// Pour height: above the basin floor, inside the walls.
pub const STEAM_POUR_Y: i32 = 35;
/// Tick budget for the two-pour script.
pub const STEAM_MAX_TICKS: u32 = 800;

// ---------------------------------------------------------------------------
// L10 — The Drip Garden: the acid-seep cultivation race (shared with the
// level builder). A plant garden rests on TERRACED sand beds; acid wells up
// among the seeds on every terrace, dissolving the plants it touches. The
// player has water only: watered plants touch Water+Sand and grow UP into the
// air above their terrace (§5 growth rule), refilling the gaps the acid opens.
// The goal (KeepAlive Plant) holds the garden above min_count until
// until_tick — the core verb is cultivate; acid is the supporting threat.
//
// Why terraces (the round-3 visibility fix): on the old single flat bed the
// win tick showed a 1-2-cell plant band under a layer of poured water — blue
// dots, not a garden (§5 growth is interface-local, so a flat bed caps the
// garden at the seed row). Stepping the beds up east gives every terrace its
// own wet seed row that sprouts UP into the air above it: at the win tick the
// garden is a stack of green bands climbing the terraces, clearly visible
// above the water line and clearly more numerous than the dry sowing at t0,
// even after the acid seep has eaten its share.
// ---------------------------------------------------------------------------

/// Terrace geometry: `DRIP_GARDEN_TERRACE_STEPS` beds, each
/// `DRIP_GARDEN_TERRACE_W` wide, stepping up east by `DRIP_GARDEN_TERRACE_RISE`.
/// Step `i` occupies x [`DRIP_GARDEN_TERRACE_X0`] + i*W .. +W-1 with its sand
/// top at `DRIP_GARDEN_TERRACE_BASE_Y` + i*RISE; its seed row is one cell
/// above that. Solid sand fill from the bedrock up (stable, and deep enough
/// that an acid well cannot eat down through a terrace and consume itself).
pub const DRIP_GARDEN_TERRACE_X0: i32 = 40;
pub const DRIP_GARDEN_TERRACE_W: i32 = 30;
pub const DRIP_GARDEN_TERRACE_RISE: i32 = 2;
pub const DRIP_GARDEN_TERRACE_STEPS: i32 = 15;
pub const DRIP_GARDEN_TERRACE_BASE_Y: i32 = 26;
/// Seed spacing along each terrace surface. Dry seeds never grow (no water):
/// the garden only moves when the player waters it or the acid eats it.
pub const DRIP_GARDEN_SEED_STEP: i32 = 3;
/// The acid seep: a single acid cell directly over EVERY `N`-th seed on every
/// terrace (`DRIP_GARDEN_ACID_EVERY`). The acid's down-neighbour scan hits the
/// seed first, so its bites land on the garden instead of the bed; it is
/// consumed as it feeds (25 %/bite, §5), so the seep is a finite burst that
/// eats its share of the garden before the watered growth outgrows it.
/// Measured: N=4 (one well per 4 seeds, ~45 wells) is the balance — a no-action
/// run settles below min_count (losable), while a watered run outgrows the
/// seep and the garden reads as a thicket at the win tick. N=3 was too hot:
/// the seep ate the watered garden's ramp low enough that no min_count kept
/// the no-action run losable AND the watered run alive.
pub const DRIP_GARDEN_ACID_EVERY: i32 = 4;
/// Containing walls: west (x 38) holds the lowest terrace's water, east
/// (x 490) holds the top terraces'. Both run from the bedrock past the
/// highest water line so no drop reaches the palette-bar band.
pub const DRIP_GARDEN_WALL_WEST_X: i32 = 38;
pub const DRIP_GARDEN_WALL_EAST_X: i32 = 490;
/// Water pour: [`DRIP_GARDEN_POUR_PER_TICK`] cells per tick, sweeping across
/// the whole terrace band at [`DRIP_GARDEN_POUR_Y`] (just above the top
/// terrace) — the player sweeps water over the beds; droplets land on each
/// terrace and wet its seeds. Water never evaporates, so the wet beds keep
/// growing after the pour ends (and water does not dilute acid, §5).
///
/// The pour rate is deliberately brisk (the quota lands in ~10 ticks): water
/// poured from this height takes several ticks to fall and spread onto the
/// seed rows, and the acid seep eats during that ramp. A brisk sweep wets the
/// beds fast enough that watered regrowth outpaces the seep before it can
/// strip the garden below min_count (measured: pour 6/tick lost the run; 30
/// wins it with margin).
pub const DRIP_GARDEN_POUR_Y: i32 = 58;
pub const DRIP_GARDEN_POUR_PER_TICK: u32 = 30;
/// Tick budget for the water-the-garden script.
pub const DRIP_GARDEN_MAX_TICKS: u32 = 800;

// ---------------------------------------------------------------------------
// L11 — Sprouts: the watered-seed cultivation (shared with the level
// builder). A dry sowing of plant seeds rests on TERRACED sand beds; the
// player brings the water. A seed touching Water+Sand sprouts into the air
// above its terrace — and the goal (GrowTo Plant) asks for enough growth to
// read on the board.
//
// Why terraces (the round-3 visibility fix): on a single flat bed a wetted
// seed can only grow into the air directly above/beside it, so the whole
// garden is a 1-2-cell-tall band mixed in with the poured water — the end
// picture reads as blue dots, not a garden (§5 growth is interface-local: a
// plant cell only grows while IT touches both Water and Sand, so height has
// to come from sand at height). Stepping the beds up east gives every terrace
// its own wet seed row that sprouts UP into the air above it: the grown
// garden is a stack of green bands climbing the terraces, clearly more
// numerous and clearly visible at the win tick than the dry sowing at t0.
// Water poured over the terraces lands as droplets on each bed (it freezes
// on the flats instead of running off), wetting every terrace.
// ---------------------------------------------------------------------------

/// Terrace geometry: `SPROUT_TERRACE_STEPS` beds, each `SPROUT_TERRACE_W`
/// wide, stepping up east by `SPROUT_TERRACE_RISE`. Step `i` occupies
/// x [`SPROUT_TERRACE_X0`] + i*W .. +W-1 with its sand top at
/// `SPROUT_TERRACE_BASE_Y` + i*RISE; its seed row is one cell above that.
/// Solid sand fill from the bedrock up (stable, no angle-of-repose shed).
pub const SPROUT_TERRACE_X0: i32 = 40;
pub const SPROUT_TERRACE_W: i32 = 30;
pub const SPROUT_TERRACE_RISE: i32 = 2;
pub const SPROUT_TERRACE_STEPS: i32 = 15;
pub const SPROUT_TERRACE_BASE_Y: i32 = 26;
/// Seed spacing along each terrace surface (a dry sowing the player waters).
pub const SPROUT_SEED_STEP: i32 = 3;
/// Containing walls: west (x 38) holds the lowest terrace's water, east
/// (x 490) holds the top terraces'. Both run from the bedrock past the
/// highest water line so nothing spills into the palette-bar band.
pub const SPROUT_WALL_WEST_X: i32 = 38;
pub const SPROUT_WALL_EAST_X: i32 = 490;
/// Water pour: [`SPROUT_POUR_PER_TICK`] cells per tick, rotating across the
/// whole terrace band at [`SPROUT_POUR_Y`] (just above the top terrace) — the
/// player sweeps water over the beds; droplets land on each terrace and wet
/// its seeds. Water never evaporates, so the wet beds keep growing.
pub const SPROUT_POUR_Y: i32 = 58;
pub const SPROUT_POUR_PER_TICK: u32 = 6;
/// Tick budget for the water-the-seeds script.
pub const SPROUT_MAX_TICKS: u32 = 800;

// ---------------------------------------------------------------------------
// L12 — Blast the Ridge: the packed-charge demolition (shared with the
// level builder). A four-cell rock ridge holds back the reservoir; the
// player packs a gunpowder charge against the ridge's DRY base and fires it:
// the blast cavity (radius 4) blows through the ridge at its base and the
// reservoir drains through the low gap into the cistern.
// ---------------------------------------------------------------------------

/// The ridge: four cells of rock x 245-248, y 16-42 on the pedestal —
/// thin enough that one well-placed charge's radius-4 cavity blows through.
pub const BLAST_RIDGE_X: i32 = 245;
pub const BLAST_RIDGE_W: i32 = 4;
pub const BLAST_RIDGE_Y0: i32 = 16;
pub const BLAST_RIDGE_Y1: i32 = 42;
/// The charge pocket: dry air x 249-253, y 16-19 against the ridge's dry
/// (east) base — painting only fills Air cells, so the charge goes on the
/// dry side.
pub const BLAST_CHARGE_X0: i32 = 249;
pub const BLAST_CHARGE_W: i32 = 5;
pub const BLAST_CHARGE_Y0: i32 = 16;
pub const BLAST_CHARGE_Y1: i32 = 19;
/// Fire placement for the packed charge (cardinal neighbour of the pocket).
pub const BLAST_FIRE_X: i32 = 254;
pub const BLAST_FIRE_Y: i32 = 18;
/// Pack tick and fire tick (the player packs, then lights).
pub const BLAST_PACK_TICK: u32 = 10;
pub const BLAST_FIRE_TICK: u32 = 15;
/// The reservoir: water pooled x 61-244, y 16-28 behind the ridge; west wall
/// x 58 (y 16-42).
pub const BLAST_RESERVOIR_X: i32 = 61;
pub const BLAST_RESERVOIR_W: i32 = 184;
pub const BLAST_RESERVOIR_Y: i32 = 16;
pub const BLAST_RESERVOIR_H: i32 = 13;
/// The cistern: zone x 270-419, y 16-31 on the pedestal top (y 15). A rock
/// east wall (x 420-421) contains the drained water in the basin so the
/// cistern actually holds what washes into it (an open floor lets the drain
/// spread out of the zone).
pub const BLAST_CISTERN_X: i32 = 270;
pub const BLAST_CISTERN_W: i32 = 150;
pub const BLAST_CISTERN_Y: i32 = 16;
pub const BLAST_CISTERN_H: i32 = 16;
pub const BLAST_BASIN_WALL_X: i32 = 420;
pub const BLAST_BASIN_WALL_Y0: i32 = 16;
pub const BLAST_BASIN_WALL_Y1: i32 = 30;
/// Tick budget for the charge-and-blast script.
pub const BLAST_MAX_TICKS: u32 = 1000;
/// The reservoir pool on the mesa top: x 5–330, y 171–188 (deliberately deep
/// and wide — a breach drains as one dense torrent; dense water flows instead
/// of freezing on the flat, the L2 liquid quirk).
pub const ACID_RESERVOIR_X: i32 = 5;
pub const ACID_RESERVOIR_W: i32 = 326;
pub const ACID_RESERVOIR_Y: i32 = 171;
pub const ACID_RESERVOIR_H: i32 = 18;
/// The cistern: x 342–499 at the foot of the fall, zone y 16–33 on its
/// pedestal (top y 15) — every water body stays clear of the palette-bar
/// band (y 0–13).
pub const ACID_CISTERN_X: i32 = 342;
pub const ACID_CISTERN_W: i32 = 158;
/// Tick budget for the two-gate script (the scenario's proven horizon).
pub const ACID_MAX_TICKS: u32 = 1400;

// ---------------------------------------------------------------------------
// The run report
// ---------------------------------------------------------------------------

/// What a winning run settled on. `won_at` is `None` unless the engine's own
/// [`GoalEvaluator`] reached [`GoalOutcome::Won`] — the capture path fails
/// loudly on `None` rather than shipping a progression shot that does not end
/// on a win.
#[derive(Clone, Debug)]
pub struct WinRunReport {
    /// The tick the goal settled on Won, if it did.
    pub won_at: Option<u32>,
    /// The middle capture moment (player material on the board), once the
    /// script's mid-run condition fires.
    pub mid_tick: Option<u32>,
    /// Total player-material cells the script placed (berm rock / acid).
    pub material_placed: u64,
    /// Human-readable diagnostics for the playtest/capture logs.
    pub notes: String,
}

// ---------------------------------------------------------------------------
// Counting helpers (read-only against the world)
// ---------------------------------------------------------------------------

fn count_world(world: &World, t: &ParticalType) -> usize {
    world
        .chunks
        .values()
        .flat_map(|chunk| chunk.cells.iter())
        .filter(|p| p.partical_type == *t)
        .count()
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

/// Vertical spread of a particle type: `(distinct rows, min y, max y)`. The
/// win-run reports use this to prove the garden is a visible thicket (many
/// rows climbing the terraces) and not a one-row band hiding under water.
fn type_row_span(world: &World, t: &ParticalType) -> (usize, i32, i32) {
    let mut rows: std::collections::BTreeSet<i32> = std::collections::BTreeSet::new();
    let mut min_y = i32::MAX;
    let mut max_y = i32::MIN;
    for (coord, chunk) in &world.chunks {
        for (i, p) in chunk.cells.iter().enumerate() {
            if p.partical_type == *t {
                let cs = crate::chunk::CHUNK_SIZE as i32;
                let y = coord.1 * cs + (i / cs as usize) as i32;
                rows.insert(y);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    let n = rows.len();
    (n, min_y, max_y)
}

// ---------------------------------------------------------------------------
// L1 — First Rain: the scripted pour into the catch basin
// ---------------------------------------------------------------------------

/// Run the First Rain winning script: pour the water quota down at
/// [`FIRST_RAIN_POUR_X`], one cell per tick, above the basin. The goal
/// (ZoneFill Water ≥ need in the outlet) must settle Won within
/// [`FIRST_RAIN_MAX_TICKS`].
///
/// The middle capture moment is 10 ticks after the first water lands in the
/// outlet — the pour in motion, the pool forming.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn first_rain_pour_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let water_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Water)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let mut poured = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut traj: Vec<String> = Vec::new();
    for tick in 0..=FIRST_RAIN_MAX_TICKS {
        if poured < water_quota {
            world.spawn_at(FIRST_RAIN_POUR_X, FIRST_RAIN_POUR_Y, ParticalType::Water);
            poured += 1;
        }
        update(world);
        let in_zone = count_in_rect(
            world,
            FIRST_RAIN_OUTLET_X,
            FIRST_RAIN_OUTLET_Y,
            FIRST_RAIN_OUTLET_W,
            FIRST_RAIN_OUTLET_H,
            &ParticalType::Water,
        );
        // The middle moment: the first water has landed in the outlet.
        if mid_tick.is_none() && in_zone > 0 {
            mid_tick = Some(tick + 10);
        }
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 50 == 0 {
            traj.push(format!("t{}:water_in_outlet={}", tick, in_zone));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let in_zone = count_in_rect(
        world,
        FIRST_RAIN_OUTLET_X,
        FIRST_RAIN_OUTLET_Y,
        FIRST_RAIN_OUTLET_W,
        FIRST_RAIN_OUTLET_H,
        &ParticalType::Water,
    );
    let mut notes = format!(
        "water poured {} of {}; {} in the outlet at settle; [{}]",
        poured,
        water_quota,
        in_zone,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: poured,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L2 — The Grove: the scripted single-drop snuff
// ---------------------------------------------------------------------------

/// Run the Grove winning script: snuff both fire lines at tick 0
/// ([`GROVE_SNUFF_SPOTS`]) — water beside the fires is checked before they
/// can spread, so the lines go out on their first tick without igniting the
/// columns. The goal (KeepAlive Wood ≥ min_count) must settle Won by
/// `until_tick`; the star rule rates the win by the wood still standing
/// (`survival_stars`), reported here as the surviving count.
///
/// The middle capture moment is [`GROVE_MID_TICK`]: the water is on the
/// board, both fire lines are snuffed, the grove stands.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn grove_waterfight_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let until = match &level.goal {
        GoalSpec::KeepAlive { until_tick, .. } => *until_tick as u32,
        _ => 1000,
    };
    let water_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Water)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let wood_start = count_world(world, &ParticalType::Wood);
    let mut poured = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut traj: Vec<String> = Vec::new();
    for tick in 0..=until {
        if poured < water_quota && tick == GROVE_SNUFF_TICK {
            for (sx, sy) in GROVE_SNUFF_SPOTS {
                world.spawn_at(sx, sy, ParticalType::Water);
                poured += 1;
            }
        }
        if tick == GROVE_MID_TICK && mid_tick.is_none() {
            mid_tick = Some(tick);
        }
        update(world);
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 200 == 0 {
            traj.push(format!(
                "t{}:wood={}",
                tick,
                count_world(world, &ParticalType::Wood)
            ));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let wood_end = count_world(world, &ParticalType::Wood);
    let mut notes = format!(
        "water poured {} of {}; wood {} → {}; [{}]",
        poured,
        water_quota,
        wood_start,
        wood_end,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: poured,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L3 — Pyre: the scripted five-pyre ignition
// ---------------------------------------------------------------------------

/// Run the Pyre winning script: light one fire on each of the five pyre
/// stack centres at tick 0 ([`PYRE_FIRE_POINTS`]). Fire spreads through the
/// dense stacks in 2D; the goal (EraseAll Wood) settles Won when the last
/// wood cell burns, within [`PYRE_MAX_TICKS`].
///
/// The middle capture moment is 5 ticks after the first stack cell burns —
/// the fires are lit, the chains under way, stacks still standing.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn pyre_ignite_run(level: &Level, world: &mut World, stop_after: Option<u32>) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let wood_start = count_world(world, &ParticalType::Wood);
    let mut lit = 0usize;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut traj: Vec<String> = Vec::new();
    for tick in 0..=PYRE_MAX_TICKS {
        if tick == 0 && lit == 0 {
            for (fx, fy) in PYRE_FIRE_POINTS {
                world.spawn_at(fx, fy, ParticalType::Fire);
                lit += 1;
            }
        }
        update(world);
        let wood = count_world(world, &ParticalType::Wood);
        // The middle moment: the first stack cell has burned.
        if mid_tick.is_none() && wood < wood_start {
            mid_tick = Some(tick + 5);
        }
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 100 == 0 {
            traj.push(format!("t{}:wood={}", tick, wood));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let wood_end = count_world(world, &ParticalType::Wood);
    let mut notes = format!(
        "wood {} → {}; {} fires lit; [{}]",
        wood_start,
        wood_end,
        lit,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: lit as u64,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L4 — The Dam: the scripted mouth plug
// ---------------------------------------------------------------------------

/// Run the Dam winning script: plug the conduit mouth at [`DAM_PLUG_TICK`]
/// (rock fills the opening x 150, y 4–28 — 25 cells of the 30 rock quota),
/// then let the lake run. The goal (Contain Water ∉ protected zone) must
/// settle Won by `until_tick`; the star rule rates the win by the lake body
/// still held (`survival_stars`), reported here as the surviving count.
///
/// The middle capture moment is [`DAM_MID_TICK`]: the plug is on the board
/// and the conduit is still draining.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn dam_mouth_plug_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let until = match &level.goal {
        GoalSpec::Contain { until_tick, .. } => *until_tick as u32,
        _ => 800,
    };
    let lake_start = count_in_rect(
        world,
        DAM_LAKE_X,
        DAM_LAKE_Y,
        DAM_LAKE_W,
        DAM_LAKE_H,
        &ParticalType::Water,
    );
    let mut plugged = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut traj: Vec<String> = Vec::new();
    for tick in 0..=until {
        if tick == DAM_PLUG_TICK {
            for y in DAM_MOUTH_Y0..=DAM_MOUTH_Y1 {
                world.spawn_at(DAM_MOUTH_X, y, ParticalType::Rock);
                plugged += 1;
            }
        }
        if tick == DAM_MID_TICK && mid_tick.is_none() {
            mid_tick = Some(tick);
        }
        update(world);
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 100 == 0 {
            traj.push(format!(
                "t{}:lake={} conduit={}",
                tick,
                count_in_rect(
                    world,
                    DAM_LAKE_X,
                    DAM_LAKE_Y,
                    DAM_LAKE_W,
                    DAM_LAKE_H,
                    &ParticalType::Water
                ),
                count_in_rect(
                    world,
                    DAM_MOUTH_X + 1,
                    DAM_MOUTH_Y0,
                    DAM_TUNNEL_X1 - DAM_MOUTH_X,
                    DAM_MOUTH_Y1 - DAM_MOUTH_Y0 + 1,
                    &ParticalType::Water
                )
            ));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let lake_end = count_in_rect(
        world,
        DAM_LAKE_X,
        DAM_LAKE_Y,
        DAM_LAKE_W,
        DAM_LAKE_H,
        &ParticalType::Water,
    );
    // Water past the conduit's east end (the runout under the zone): any of
    // it at the win tick is water the dam failed to hold back, even where the
    // zone rect does not reach.
    let escaped = count_in_rect(
        world,
        DAM_TUNNEL_X1 + 1,
        DAM_MOUTH_Y0,
        500 - DAM_TUNNEL_X1 - 1,
        30,
        &ParticalType::Water,
    );
    let mut notes = format!(
        "lake {} → {}; {} rock plugged the mouth; {} water past the conduit; [{}]",
        lake_start,
        lake_end,
        plugged,
        escaped,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: plugged,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L8 — The Oil Cache: the scripted rock-berm defence
// ---------------------------------------------------------------------------

/// Run the Oil Cache winning script: place the rock berm on the step-9 tread
/// at [`OIL_CACHE_BERM_TICK`], then let the cascade run. The goal (KeepAlive
/// Oil) must settle Won by `until_tick`.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn oil_cache_berm_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let until = match &level.goal {
        GoalSpec::KeepAlive { until_tick, .. } => *until_tick as u32,
        _ => 700,
    };
    let oil_start = count_world(world, &ParticalType::Oil);
    let mut traj: Vec<String> = Vec::new();
    let mut placed = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    for tick in 0..=until {
        if tick == OIL_CACHE_BERM_TICK {
            for y in OIL_CACHE_BERM_Y0..=OIL_CACHE_BERM_Y1 {
                world.spawn_at(OIL_CACHE_BERM_X, y, ParticalType::Rock);
                placed += 1;
            }
        }
        if tick == OIL_CACHE_MID_TICK {
            mid_tick = Some(tick);
        }
        update(world);
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 100 == 0 {
            traj.push(format!(
                "t{}:oil={} lava={}",
                tick,
                count_world(world, &ParticalType::Oil),
                count_world(world, &ParticalType::Lava)
            ));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let oil_end = count_world(world, &ParticalType::Oil);
    let mut notes = format!(
        "oil {} → {}; {} rock placed; [{}]",
        oil_start,
        oil_end,
        placed,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: placed,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L9 — Acid Bath: the scripted two-gate cascade
// ---------------------------------------------------------------------------

/// Run the Acid Bath winning script: dissolve gate A (acid poured above it,
/// rotated across its width) so the deep reservoir spills into the gap behind
/// gate B, then dissolve gate B so the stored body lets go as one torrent down
/// the vertical fall. The goal (ZoneFill Water ≥ need in the cistern) must
/// settle Won within [`ACID_MAX_TICKS`].
///
/// The middle capture moment is 15 ticks after gate A breaches — the player's
/// acid is on the board and the reservoir is visibly spilling into the gap.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn acid_bath_two_gate_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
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
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut peak = 0usize;
    for tick in 0..=ACID_MAX_TICKS {
        // Phase A: feed gate A until it is breached through (the reservoir has
        // spilled into the gap) and a little more has been poured to deepen the
        // breach — or after a hard cap.
        if !gate_a_done && poured_a < acid_quota {
            let cx = (ACID_GATE_A_X as usize + (tick as usize) % ACID_GATE_A_W as usize) as i32;
            world.spawn_at(cx, ACID_GATE_A_POUR_Y, ParticalType::Acid);
            poured_a += 1;
            if !gate_a_open
                && count_in_rect(
                    world,
                    ACID_GAP_X,
                    ACID_RESERVOIR_Y,
                    ACID_GAP_W,
                    ACID_RESERVOIR_H,
                    &ParticalType::Water,
                ) > 0
            {
                gate_a_open = true;
                // The middle capture moment: the player's acid is on the gate
                // and the reservoir is visibly spilling into the gap behind
                // gate B. Recorded as soon as the breach shows — the run may
                // settle Won before the pour caps, so this must not hang off
                // gate_a_done.
                if mid_tick.is_none() {
                    mid_tick = Some(tick + 15);
                }
            }
            let reservoir = count_in_rect(
                world,
                ACID_RESERVOIR_X,
                ACID_RESERVOIR_Y,
                ACID_RESERVOIR_W,
                ACID_RESERVOIR_H,
                &ParticalType::Water,
            );
            if (gate_a_open && reservoir < 2300) || poured_a >= 260 {
                gate_a_done = true;
            }
        }
        // Phase B: feed gate B until the quota is spent so the breach reaches
        // the gate bottom and the stored body drains steadily.
        if gate_a_done && poured_a + poured_b < acid_quota {
            let cx = (ACID_GATE_B_POUR_X as usize + ((tick / 5) as usize) % ACID_GATE_B_W as usize)
                as i32;
            world.spawn_at(cx, ACID_GATE_B_POUR_Y, ParticalType::Acid);
            poured_b += 1;
            // Water past gate B = it has dropped off the mesa edge and is
            // falling down the chasm toward the cistern.
            if !gate_b_open
                && count_in_rect(
                    world,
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
        update(world);
        let z = count_in_rect(
            world,
            ACID_CISTERN_X,
            16,
            ACID_CISTERN_W,
            ACID_RESERVOIR_H,
            &ParticalType::Water,
        );
        peak = peak.max(z);
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let poured = poured_a + poured_b;
    let slack_ok = acid_quota.saturating_sub(poured) * 10 >= acid_quota;
    let mut notes = format!(
        "acid poured A={} B={} of {}; gates A {} / B {}; peak {} water in cistern; \
         3-star slack {}",
        poured_a,
        poured_b,
        acid_quota,
        if gate_a_open { "open" } else { "SHUT" },
        if gate_b_open { "open" } else { "SHUT" },
        peak,
        if slack_ok { "ok" } else { "MISS" }
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: poured,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L5 — Oil Run: the scripted snuff-and-pour
// ---------------------------------------------------------------------------

/// Run the Oil Run winning script: snuff the shaft fire at tick 0 (water
/// beside it), then pour the oil quota down the shaft mouth one cell per tick
/// from [`OIL_RUN_POUR_START`]. The goal (ZoneFill Oil in the brazier) must
/// settle Won by [`OIL_RUN_MAX_TICKS`].
///
/// The middle capture moment is 10 ticks after the first oil lands in the
/// brazier — the snuffed shaft, the oil run in motion, material on the board.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn oil_run_snuff_and_pour_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let oil_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Oil)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let mut poured = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut traj: Vec<String> = Vec::new();
    for tick in 0..=OIL_RUN_MAX_TICKS {
        // Tick 0: snuff the shaft fire — water on both sides of it is a
        // cardinal neighbour on the fire's own tick (the extinguish rule).
        if tick == 0 {
            world.spawn_at(
                OIL_RUN_SNUFF_WEST.0,
                OIL_RUN_SNUFF_WEST.1,
                ParticalType::Water,
            );
            world.spawn_at(
                OIL_RUN_SNUFF_EAST.0,
                OIL_RUN_SNUFF_EAST.1,
                ParticalType::Water,
            );
        }
        // Pour the oil quota down the shaft once the snuff has settled.
        if tick >= OIL_RUN_POUR_START && poured < oil_quota {
            world.spawn_at(OIL_RUN_POUR_X, OIL_RUN_POUR_Y, ParticalType::Oil);
            poured += 1;
        }
        update(world);
        // The middle moment: the first oil has landed in the brazier.
        if mid_tick.is_none()
            && count_in_rect(
                world,
                OIL_RUN_BRAZIER_X,
                OIL_RUN_BRAZIER_Y,
                OIL_RUN_BRAZIER_W,
                OIL_RUN_BRAZIER_H,
                &ParticalType::Oil,
            ) > 0
        {
            mid_tick = Some(tick + 10);
        }
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 100 == 0 {
            traj.push(format!(
                "t{}:oil_in_brazier={}",
                tick,
                count_in_rect(
                    world,
                    OIL_RUN_BRAZIER_X,
                    OIL_RUN_BRAZIER_Y,
                    OIL_RUN_BRAZIER_W,
                    OIL_RUN_BRAZIER_H,
                    &ParticalType::Oil
                )
            ));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let in_zone = count_in_rect(
        world,
        OIL_RUN_BRAZIER_X,
        OIL_RUN_BRAZIER_Y,
        OIL_RUN_BRAZIER_W,
        OIL_RUN_BRAZIER_H,
        &ParticalType::Oil,
    );
    let mut notes = format!(
        "oil poured {} of {}; {} oil in brazier at settle; [{}]",
        poured,
        oil_quota,
        in_zone,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: poured,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L6 — Powder Cache: the scripted five-fuse coverage
// ---------------------------------------------------------------------------

/// Run the Powder Cache winning script: light one fire above each of the five
/// caches at tick 0 ([`POWDER_CACHE_FIRE_POINTS`]). Each cache chain-detonates
/// from its own fuse (radius 6 eats a cache up to 14 wide); the caches are 90
/// cells apart, so no cache can light another — the coverage puzzle is real.
/// The goal (EraseAll Gunpowder) must settle Won by [`POWDER_CACHE_MAX_TICKS`].
///
/// All five fuses are lit at once, promptly: gunpowder slumps to its angle of
/// repose within a few ticks (powder physics), and a cache left slumped for a
/// long time can shed cells beyond the fuse radius — prompt ignition burns the
/// caches as packed blocks, the way a player lights them. The middle capture
/// moment is [`POWDER_CACHE_MID_TICK`]: the fuses are lit and the first cache
/// is going up.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn powder_cache_five_fuses_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let powder_start = count_world(world, &ParticalType::Gunpowder);
    let mut lit = 0usize;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut traj: Vec<String> = Vec::new();
    for tick in 0..=POWDER_CACHE_MAX_TICKS {
        // Light all five fuses at tick 0.
        if tick == 0 && lit == 0 {
            for (fx, fy) in POWDER_CACHE_FIRE_POINTS {
                world.spawn_at(fx, fy, ParticalType::Fire);
                lit += 1;
            }
        }
        if tick == POWDER_CACHE_MID_TICK && mid_tick.is_none() {
            mid_tick = Some(tick);
        }
        update(world);
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 100 == 0 {
            traj.push(format!(
                "t{}:gunpowder={}",
                tick,
                count_world(world, &ParticalType::Gunpowder)
            ));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let powder_end = count_world(world, &ParticalType::Gunpowder);
    let mut notes = format!(
        "gunpowder {} → {}; {} fuses lit; [{}]",
        powder_start,
        powder_end,
        lit,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: lit as u64,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L7 — Steam and Stone: the scripted two-pour transmute
// ---------------------------------------------------------------------------

/// Run the Steam and Stone winning script: pour the water quota into the dry
/// mixing basin (ticks 0..water_quota, rotated across the pour band), then the
/// lava quota (ticks water_quota..water_quota+lava_quota, same band). Each
/// lava-water contact cools to rock; the goal (Transform ≥ need Rock) must
/// settle Won by [`STEAM_MAX_TICKS`].
///
/// The middle capture moment is 3 ticks after the first rock forms — water
/// pooled in the basin, lava falling, the transmute visibly under way.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn steam_and_stone_two_pour_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let water_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Water)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let lava_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Lava)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let mut poured = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut rock_peak = 0usize;
    for tick in 0..=STEAM_MAX_TICKS {
        // Water first (ticks 0..water_quota), then lava — both spread across
        // the pour band, one cell per tick rotating.
        if poured < water_quota + lava_quota {
            let px = STEAM_POUR_X0 + (tick as i32) % STEAM_POUR_W;
            let element = if poured < water_quota {
                ParticalType::Water
            } else {
                ParticalType::Lava
            };
            world.spawn_at(px, STEAM_POUR_Y, element);
            poured += 1;
        }
        update(world);
        let rock = count_world(world, &ParticalType::Rock);
        rock_peak = rock_peak.max(rock);
        // The middle moment: the first rock has formed — the transmute is
        // visibly under way (water pooled, lava falling).
        if mid_tick.is_none() && rock > 0 {
            mid_tick = Some(tick + 3);
        }
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let rock_end = count_world(world, &ParticalType::Rock);
    let mut notes = format!(
        "poured {} of {} (water+lava); rock {} (peak {}) at settle;",
        poured,
        water_quota + lava_quota,
        rock_end,
        rock_peak
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: poured,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L10 — The Drip Garden: the scripted water-the-garden run
// ---------------------------------------------------------------------------

/// Run the Drip Garden winning script: pour the water quota
/// ([`DRIP_GARDEN_POUR_PER_TICK`] cells per tick) sweeping across the whole
/// terrace band at [`DRIP_GARDEN_POUR_Y`] until the quota is spent. Water lands
/// as droplets on each terrace bed; watered plants touch Water+Sand and grow UP
/// into the air above their terrace (§5), refilling the gaps the acid seep
/// eats. The goal (KeepAlive Plant ≥ min_count) must hold Won until the goal's
/// `until_tick` (within [`DRIP_GARDEN_MAX_TICKS`]).
///
/// The middle capture moment is 5 ticks after the first regrowth — the seep
/// biting, the watered beds sprouting, the race visibly on.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn drip_garden_water_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let water_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Water)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let plant_start = count_world(world, &ParticalType::Plant);
    let mut poured = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut plant_low = plant_start;
    let mut traj: Vec<String> = Vec::new();
    let band = DRIP_GARDEN_TERRACE_STEPS * DRIP_GARDEN_TERRACE_W;
    for tick in 0..=DRIP_GARDEN_MAX_TICKS {
        // Water POUR_PER_TICK cells per tick, sweeping across the whole terrace
        // band — droplets land on each bed and wet its seeds (water persists,
        // so the wet beds outgrow the acid seep).
        if poured < water_quota {
            for i in 0..DRIP_GARDEN_POUR_PER_TICK {
                let idx = (tick * DRIP_GARDEN_POUR_PER_TICK + i) % band as u32;
                let px = DRIP_GARDEN_TERRACE_X0 + idx as i32;
                world.spawn_at(px, DRIP_GARDEN_POUR_Y, ParticalType::Water);
                poured += 1;
            }
        }
        update(world);
        let plant = count_world(world, &ParticalType::Plant);
        plant_low = plant_low.min(plant);
        // The middle moment: the first regrowth — a watered seed has sprouted
        // past the seep's first bite; the race is visibly on.
        if mid_tick.is_none() && plant > plant_start {
            mid_tick = Some(tick + 5);
        }
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 50 == 0 {
            traj.push(format!("t{}:plant={}", tick, plant));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let plant_end = count_world(world, &ParticalType::Plant);
    let acid_left = count_world(world, &ParticalType::Acid);
    // Visibility proof: the garden must read as a thicket climbing the
    // terraces — count the plant rows and their vertical span at the settle.
    let (p_rows, p_min, p_max) = type_row_span(world, &ParticalType::Plant);
    let water = count_world(world, &ParticalType::Water);
    let (w_rows, w_min, w_max) = type_row_span(world, &ParticalType::Water);
    let mut notes = format!(
        "water poured {} of {}; plant {} → {} (low {}) across {} rows (y {}-{}); \
         acid left {} (water {} across {} rows, y {}-{}); [{}]",
        poured,
        water_quota,
        plant_start,
        plant_end,
        plant_low,
        p_rows,
        p_min,
        p_max,
        acid_left,
        water,
        w_rows,
        w_min,
        w_max,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: poured,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L11 — Sprouts: the scripted seed watering
// ---------------------------------------------------------------------------

/// Run the Sprouts winning script: pour the water quota
/// ([`SPROUT_POUR_PER_TICK`] cells per tick) sweeping across the whole terrace
/// band at [`SPROUT_POUR_Y`] until the quota is spent. Water lands as droplets
/// on each terrace bed; a seed touching Water+Sand sprouts UP into the air
/// above its terrace, so the grown garden is a stack of green bands climbing
/// the terraces. The goal (GrowTo Plant ≥ need) must settle Won by
/// [`SPROUT_MAX_TICKS`].
///
/// The middle capture moment is 5 ticks after the first sprout breaks — the
/// watered seeds, the first growth, the rest of the beds still dry.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn sprouts_water_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let water_quota = level
        .palette
        .iter()
        .find(|p| p.element == ParticalType::Water)
        .map(|p| p.quota as u64)
        .unwrap_or(0);
    let plant_start = count_world(world, &ParticalType::Plant);
    let mut poured = 0u64;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut traj: Vec<String> = Vec::new();
    let band = SPROUT_TERRACE_STEPS * SPROUT_TERRACE_W;
    for tick in 0..=SPROUT_MAX_TICKS {
        // Pour SPROUT_POUR_PER_TICK cells per tick, sweeping across the whole
        // terrace band — droplets land on each bed and wet its seeds; water
        // persists, so the wet beds keep the garden growing.
        for i in 0..SPROUT_POUR_PER_TICK {
            if poured >= water_quota {
                break;
            }
            let idx = (tick * SPROUT_POUR_PER_TICK + i) % band as u32;
            let px = SPROUT_TERRACE_X0 + idx as i32;
            world.spawn_at(px, SPROUT_POUR_Y, ParticalType::Water);
            poured += 1;
        }
        update(world);
        let plant = count_world(world, &ParticalType::Plant);
        // The middle moment: the first sprout has broken — growth is visibly
        // under way.
        if mid_tick.is_none() && plant > plant_start {
            mid_tick = Some(tick + 5);
        }
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if tick % 50 == 0 {
            traj.push(format!("t{}:plant={}", tick, plant));
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let plant_end = count_world(world, &ParticalType::Plant);
    // Visibility proof: the garden must read as a thicket climbing the
    // terraces — count the plant rows and their vertical span at the settle.
    let (p_rows, p_min, p_max) = type_row_span(world, &ParticalType::Plant);
    let water = count_world(world, &ParticalType::Water);
    let (w_rows, w_min, w_max) = type_row_span(world, &ParticalType::Water);
    let mut notes = format!(
        "water poured {} of {}; plant {} → {} across {} rows (y {}-{}); \
         water {} across {} rows (y {}-{}); [{}]",
        poured,
        water_quota,
        plant_start,
        plant_end,
        p_rows,
        p_min,
        p_max,
        water,
        w_rows,
        w_min,
        w_max,
        traj.join(" ")
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: poured,
        notes,
    }
}

// ---------------------------------------------------------------------------
// L12 — Blast the Ridge: the scripted charge-and-blast
// ---------------------------------------------------------------------------

/// Run the Blast the Ridge winning script: pack a gunpowder charge against
/// the ridge's dry base ([`BLAST_CHARGE_X0`]..+width, y
/// [`BLAST_CHARGE_Y0`]..=[`BLAST_CHARGE_Y1`]) at [`BLAST_PACK_TICK`], fire it
/// at [`BLAST_FIRE_TICK`]. The blast cavity blows through the four-cell ridge
/// at its base and the reservoir drains through the low gap into the cistern;
/// the goal (ZoneFill Water ≥ need) must settle Won by [`BLAST_MAX_TICKS`].
///
/// The middle capture moment is 5 ticks after the first water reaches the
/// cistern — the breach open, the reservoir visibly draining.
///
/// `stop_after`, when set, halts the script after that tick (the capture path
/// uses it to reproduce the middle moment deterministically).
pub fn blast_the_ridge_charge_run(
    level: &Level,
    world: &mut World,
    stop_after: Option<u32>,
) -> WinRunReport {
    let mut ev = GoalEvaluator::new(&level.goal, &level.zones);
    let mut packed = 0u64;
    let mut fired = false;
    let mut won_at = None;
    let mut mid_tick = None;
    let mut lost: Option<String> = None;
    let mut peak = 0usize;
    for tick in 0..=BLAST_MAX_TICKS {
        if tick == BLAST_PACK_TICK {
            for y in BLAST_CHARGE_Y0..=BLAST_CHARGE_Y1 {
                for x in BLAST_CHARGE_X0..BLAST_CHARGE_X0 + BLAST_CHARGE_W {
                    world.spawn_at(x, y, ParticalType::Gunpowder);
                    packed += 1;
                }
            }
        }
        if tick == BLAST_FIRE_TICK && !fired {
            world.spawn_at(BLAST_FIRE_X, BLAST_FIRE_Y, ParticalType::Fire);
            fired = true;
        }
        update(world);
        let z = count_in_rect(
            world,
            BLAST_CISTERN_X,
            BLAST_CISTERN_Y,
            BLAST_CISTERN_W,
            BLAST_CISTERN_H,
            &ParticalType::Water,
        );
        peak = peak.max(z);
        // The middle moment: the breach is open — the first water has reached
        // the cistern.
        if mid_tick.is_none() && z > 0 {
            mid_tick = Some(tick + 5);
        }
        match ev.evaluate(world, tick) {
            GoalOutcome::Won => {
                won_at = Some(tick);
                break;
            }
            GoalOutcome::Lost { reason } => {
                lost = Some(reason);
                break;
            }
            GoalOutcome::InProgress { .. } => {}
        }
        if stop_after == Some(tick) {
            break;
        }
    }
    let mut notes = format!(
        "{} gunpowder packed, fired={}; peak {} water in cistern",
        packed, fired, peak
    );
    if let Some(reason) = &lost {
        notes = format!("LOST — {}; {}", reason, notes);
    }
    WinRunReport {
        won_at,
        mid_tick,
        material_placed: packed,
        notes,
    }
}

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

/// The winning-run script for a campaign level, if one is encoded here.
///
/// Every shipped campaign level has a script: the playtest drives the same
/// script for its winnable verdict, and the winning-run capture path steps it
/// to the win for the enforced start/mid/end progression pictures. Keyed by
/// level name — explicit and readable.
pub fn win_run(level: &Level, world: &mut World, stop_after: Option<u32>) -> Option<WinRunReport> {
    match level.name.as_str() {
        "First Rain" => Some(first_rain_pour_run(level, world, stop_after)),
        "The Grove" => Some(grove_waterfight_run(level, world, stop_after)),
        "Pyre" => Some(pyre_ignite_run(level, world, stop_after)),
        "The Dam" => Some(dam_mouth_plug_run(level, world, stop_after)),
        "Oil Run" => Some(oil_run_snuff_and_pour_run(level, world, stop_after)),
        "Powder Cache" => Some(powder_cache_five_fuses_run(level, world, stop_after)),
        "Steam and Stone" => Some(steam_and_stone_two_pour_run(level, world, stop_after)),
        "The Oil Cache" => Some(oil_cache_berm_run(level, world, stop_after)),
        "Acid Bath" => Some(acid_bath_two_gate_run(level, world, stop_after)),
        "The Drip Garden" => Some(drip_garden_water_run(level, world, stop_after)),
        "Sprouts" => Some(sprouts_water_run(level, world, stop_after)),
        "Blast the Ridge" => Some(blast_the_ridge_charge_run(level, world, stop_after)),
        _ => None,
    }
}
