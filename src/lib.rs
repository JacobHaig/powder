//! # powder — a falling-sand game simulation engine
//!
//! `powder` is an engine for massive-cell particle simulations: an unbounded,
//! chunked world of falling-sand-style particles (sand, water, rock, wood, fire,
//! smoke, oil, gunpowder, lava) simulated in parallel across CPU cores. It is
//! designed to be embedded as a library — the simulation core has no rendering
//! or windowing dependency,
//! so a front-end (SDL, web, headless benchmark, …) can drive it independently.
//!
//! ## Module map
//!
//! * [`map`] — the particle vocabulary: [`map::Partical`], [`map::ParticalType`],
//!   [`map::Velocity`], colour lookup, and the viewport/grid constants.
//! * [`chunk`] — [`chunk::Chunk`], a fixed 32×32 cell tile of the world, plus the
//!   active-particle bitmap that drives the dirty-chunk optimisation.
//! * [`world`] — [`world::World`], the chunked world: camera-driven load/unload,
//!   cell accessors, bincode persistence to `world/chunks/`, and the iteration
//!   helpers a renderer can use.
//! * [`sim`] — [`sim::update`], the simulation step: a 4-pass checkerboard rayon
//!   sweep over chunks, cross-chunk move queueing, and the per-type particle
//!   physics (sand, water, fire, smoke).
//! * [`terrain`] — [`terrain::generate_chunk`], seeded procedural terrain for
//!   the sandbox: hills, lakes, rock outcrops, caves, and wood trees, generated
//!   per chunk or as a guaranteed starting region.
//! * [`game`] — the game layer on top of the engine: [`game::goals`] (goal specs,
//!   zones, the win/lose evaluator), [`game::levels`] (the JSON level format,
//!   RLE terrain, level loading/application), [`game::campaign`] (the campaign
//!   rules — quotas, goal evaluation, stars — the mouse's code path),
//!   [`game::paint`] (the painting primitives — quota-budgeted paint,
//!   refunding erase, brush sizes), [`game::runs`] (the scripted winning runs)
//!   and [`game::layout`] (the campaign world→screen layout contract).
//!
//! ## A tick
//!
//! The engine advances in discrete ticks. Call [`sim::update`] once per tick (for
//! example from a fixed-timestep accumulator); each call simulates every loaded
//! chunk exactly once. [`world::World::update_active_chunks`] streams chunks in
//! and out around the camera and should be called once per frame from the
//! front-end. See [`sim::update`] for the determinism bounds of the parallel
//! sweep.
//!
//! ## Determinism
//!
//! A [`world::World`] created with [`world::World::with_seed`] is fully
//! reproducible: every chunk draws its simulation randomness from a per-
//! (chunk, tick) ChaCha8 stream seeded by the world seed, the chunk coordinate,
//! and the tick, so same seed + same spawn script ⇒ identical result no matter
//! how rayon schedules chunks. [`world::World::hash_deterministic`] hashes the
//! whole world state for replay verification; spawns from the main loop should
//! go through [`world::World::spawn_at`] (the world-level deterministic spawn
//! stream) rather than [`map::Partical::new`], which draws from the unseeded
//! thread rng.
//!
//! ## Performance design
//!
//! Two ideas keep large worlds cheap to simulate:
//!
//! * **Dirty-chunk skip** — a chunk whose cells are all inert (Air/Rock/Wood) is
//!   not simulated at all. See [`chunk::Chunk::active`].
//! * **Active-cell iteration** — simulation of a chunk visits only its active
//!   cells (via the chunk's bitmap) rather than all [`chunk::CHUNK_SIZE`]<sup>2</sup>
//!   cells.
//!
//! The public API below is the stable contract for front-ends; changes are
//! additive.

#[macro_use]
extern crate num_derive;

pub mod chunk;
pub mod game;
pub mod map;
pub mod sim;
pub mod terrain;
pub mod world;
