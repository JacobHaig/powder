//! Game layer on top of the simulation engine: goals and the level format.
//!
//! The engine (`map`/`chunk`/`world`/`sim`) stays pure simulation; this module
//! adds the game concepts on top of it:
//!
//! * [`goals`] — [`goals::GoalSpec`], [`goals::Zone`], [`goals::GoalOutcome`]
//!   and [`goals::GoalEvaluator`]: win/lose evaluation of a goal against a
//!   [`World`], tick by tick.
//! * [`levels`] — [`levels::Level`], [`levels::load_level`] and
//!   [`levels::apply_level`]: the JSON level format (`levels/*.json`), RLE
//!   terrain, and applying a level to a seeded world.
//! * [`runs`] — the scripted winning runs for campaign levels: the shared
//!   source of truth behind `levelgen playtest`'s winnable verdicts and the
//!   enforced start/mid/end progression captures (which refuse to ship a
//!   picture that does not end on a win).
//! * [`layout`] — the campaign world→screen layout contract: the shared
//!   source of truth for the game shell's viewport reservation and the
//!   capture tool's mirror of it (same world rows visible, same positions,
//!   palette bar in the same reserved band).
//!
//! Determinism: levels carry a `seed`; [`levels::apply_level`] reseeds the
//! world from it, so the same level always produces the same board and the
//! same simulation evolution (see [`crate::world::World::with_seed`]).

pub mod goals;
pub mod layout;
pub mod levels;
pub mod runs;
