# Powder game plan — from physics sandbox to game

Status: **draft v1** — 2026-12-30. Engine work (SDL3 cutover, chunked world,
perf) is done and merged; this plan turns the engine into a game.
Open owner decisions are collected in §10.

---

## 1. Where we are: engine assets the game can build on

What exists today (all merged on `master`):

- **Fixed 100 Hz timestep** (`main.rs`) with catch-up cap — simulation is
  frame-rate independent, which is the precondition for fair scoring and
  deterministic replays.
- **Chunked, effectively infinite world** (`world.rs`, 32×32 chunks) with a
  configurable `margin_chunks` active coverage — levels can be large without
  costing sim time outside the viewport.
- **Dirty-chunk skip + 1024-bit active-cell bitmaps** (`sim.rs`, `chunk.rs`) —
  empty/inert chunks cost ~nothing; this is what makes *adding new elements*
  cheap if they play by the active/inert rules.
- **Element interactions already in the sim**: fire spreads to wood (2 %/tick),
  fire produces smoke, sand/water fall and swap, sand+water are conservation-
  tested across chunk boundaries (`count_sand_water` test).
- **Additive render API** (`World::chunk/chunk_mut/for_each_cell_in_rect`) and
  a single `render::draw_texture` entry point — a HUD can be layered on top
  without touching the sim.
- **Zero-DLL Windows build** (statically linked SDL3) — shipping the game is
  "copy one exe".
- **A world seeder already exists** (used for screenshot validation): a small
  program that writes `world/chunks/*.bin`. It is the prototype for level
  authoring (§4.4).

What is missing to make it a *game*: goals, constraints, progression,
feedback, structure (modes/levels), and enough element variety to make the
goals interesting.

## 2. Vision and pillars

**Powder becomes a puzzle game about element interactions.** Every design
decision serves four pillars:

1. **Readable cause and effect** — the player sees *why* something happened
   (fire climbed the wood because oil was there; the dam held because the gap
   was two cells high). The sim is the puzzle board; no hidden state.
2. **Constraints create decisions** — limited element quotas, tick pars, and
   threats (spreading fire, rising water) force choices. Unlimited sandbox is
   the *contrast* that makes puzzles meaningful, not the main mode.
3. **Short levels, fast retries** — a level is 1–5 minutes; `R` restarts
   instantly; failure is information, not punishment.
4. **Mastery curve** — each level teaches one verb, later levels combine
   verbs, and 3-star scoring rewards planning ahead (fewer resources, fewer
   ticks).

## 3. Shape of the game

Recommended shape: **level-based puzzle campaign + free sandbox + daily
challenge**.

- **Campaign** — ~12–14 handcrafted levels across 6+ goal types, organized in
  small chapters (each chapter introduces one element/verb and combines it).
  Progression: levels unlock by completion; stars per level persist.
- **Sandbox** — today's experience preserved exactly: infinite world, all
  elements, unlimited paint, no goals. This is the owner's current play mode
  and remains one menu choice away.
- **Daily challenge** (later phase) — one fixed level + fixed palette + date
  seed; everyone gets the same board; local best score. Requires the seeded
  RNG from Phase 1.

Alternatives considered and why they were rejected for v1:

- *Survival/management* (keep a fire alive, defend a base over waves): needs
  spawn waves and difficulty tuning — more engine than the current sim wants;
  possible as a later mode built on the same goal system.
- *Procedural/generated levels*: hard to guarantee solvability and fun; the
  engine's strength is authored, readable boards. (Seeded generation is fine
  for *daily challenges* where the board is fixed and shared.)
- *Platformer/character hybrid*: adds a non-particle entity concept; conflicts
  with the "everything is a particle" pillar. Out of scope (§11).

## 4. Core systems

### 4.1 Goals and win/lose conditions

A **goal engine** (`src/game/goals.rs`, new) evaluates a `GoalSpec` against
the world every N ticks (cheap queries via `for_each_cell_in_rect`). Goal
types for v1:

| Goal type | Win condition | Lose condition | Teaches |
|---|---|---|---|
| `zone_fill` | ≥ N cells of element X inside a zone | — | flow, channeling |
| `keep_alive` | protected cells (e.g. wood) survive to tick T | protected count drops below threshold | counter-play (water vs fire) |
| `erase_all` | all cells of element X gone | — | chain reactions (fire spreading) |
| `contain` | element X never enters a zone for T ticks | X enters zone | building, gaps, height |
| `grow_to` | ≥ N plant cells | — | planting + water |
| `transform` | ≥ N cells of target element created | — | lava+water→rock, acid, explosions |

Zones are axis-aligned rects defined in the level file, drawn with a tinted
overlay so the player always sees the objective area.

### 4.2 Resource quotas (the puzzle tension)

In campaign levels, painting **costs from a per-element quota** (e.g. 60
water, 20 sand). HUD shows each chip's remaining count; quota 0 disables the
element. Erasing refunds (right-click) in campaign; sandbox is unlimited.
This single system converts the sandbox into puzzles: the question is never
"can I do this?" but "can I do this with what I have?"

### 4.3 Scoring, stars, determinism

- Score per level = ticks used + resources left. Stars: 3★ at/below par ticks
  with quota slack, 2★/1★ looser thresholds (per-level `stars` field).
- **Determinism is load-bearing.** Phase 1 task 1 plumbs a seeded RNG through
  `World` (`World::with_seed(u64)`) replacing the global `rand::rng()` in
  `Partical::new` and all sim probability calls. Same seed + same paint
  script ⇒ identical result (verified by a replay test hashing the world).
  This unlocks fair stars, daily challenges, and reproducible bug reports.

### 4.4 Level format and authoring path

Levels are data: `levels/*.json` (serde), committed to the repo:

```json
{
  "name": "First Rain",
  "chapter": 1,
  "size": [500, 250],
  "seed": 12345,
  "terrain": { "kind": "rle", "data": "<run-length encoded cell grid>" },
  "zones": [ { "id": "outlet", "rect": [400, 0, 60, 20] } ],
  "goal": { "type": "zone_fill", "zone": "outlet", "element": "Water", "need": 40 },
  "palette": [ { "element": "Water", "quota": 60 }, { "element": "Sand", "quota": 20 } ],
  "par_ticks": 300,
  "stars": { "one": 600, "two": 450, "three": 300 }
}
```

Authoring path (increasing effort, same format):

1. **Phase 1**: scripted generators — the existing seeder pattern, extended to
   emit the JSON + RLE terrain. Levels are code-reviewed and playtested.
2. **Phase 3 (stretch)**: in-game **editor mode** — paint terrain, place
   zones, set quota/pars, export the level file. This is the force multiplier
   for content volume once the format is stable.

### 4.5 Game states and flow

`main.rs` grows a state machine (the sim loop stays as-is underneath):

```
Menu → LevelSelect → Playing → (WinOverlay | LoseOverlay) → Retry / Next / Menu
                  ↘ Sandbox (unlimited, no goals, Esc → Menu)
```

- `Playing`: fixed-timestep sim + paint + goal evaluation + HUD.
- Win/lose freezes the sim (keep rendering), shows the overlay, `R` retries,
  `Enter` advances, `Esc` leaves.
- `Space` pauses (skips ticks; rendering continues).

### 4.6 HUD and feedback

- **Top bar**: level name (left), goal sentence (center, e.g. "Get 40 water to
  the outlet"), tick counter + par (right).
- **Bottom bar**: element chips `[hotkey][color swatch][count]`; selected chip
  highlighted; quota 0 drawn dimmed.
- **Win/lose overlay**: centered panel — result, stars, ticks vs par, prompt
  line.
- **Text**: embed a small public-domain 8×8 bitmap font as a const table and
  draw glyphs as rects/textures. Decision: **no SDL3_ttf** — keeps the
  zero-DLL, zero-extra-C-dependency build and matches the pixel aesthetic.
- Zone overlays tinted at ~30 % alpha so objectives are visible at a glance.
- New: `render::draw_hud(canvas, &hud_state)` alongside `draw_texture`.

### 4.7 Persistence and progression

`%APPDATA%/powder/save.json` (serde JSON): unlocked level index, per-level
best ticks + stars, settings (brush size, audio volume later). Written on
level completion; read at startup. Corrupt/missing save ⇒ fresh start, never
crash.

### 4.8 Input changes (`event.rs` / `main.rs`)

- Number keys **1–9, 0, -, =** select elements *directly* (replaces the
  current `1`-cycles-type behavior; cycle moves to `Tab`).
- **R** restart level, **Esc** menu/pause, **Space** pause, **Enter** advance.
- **Mouse wheel** cycles brush size (1 / 4 / 8 / 12 / 20 cells; campaign
  levels open with the 1-cell brush selected).
- **Right-click** erase (refund in campaign, free in sandbox).
- Arrow-key panning stays (sandbox); campaign levels fit one viewport, so
  panning is optional there.

## 5. Element roadmap

Current elements: Air, Sand, Rock, Water, Wood, Fire, Smoke (7).

**Phase 1 rule addition (decision needed, §10):** `Water` adjacent to `Fire`
extinguishes it (fire → Air + one smoke puff). Without this, "firefighting"
goals don't exist — fire currently only expires on its own lifetime.

**Phase 2 adds five elements** (each = one new puzzle verb):

| Element | Behavior | Verb |
|---|---|---|
| **Plant** | grows into adjacent Air when touching Water *and* Sand (soil); burns like wood | cultivate |
| **Lava** | heavy fluid (sinks through water); ignites wood/oil/plant; Water+Lava → Rock + smoke | transmute / hazard |
| **Oil** | light fluid, floats on water; ignites at 10 %/tick from fire, burns fast | trap / accelerant |
| **Gunpowder** | inert until fire touches it → explodes (radius ~6: cells → Fire, chains other gunpowder) | demolish |
| **Acid** | dissolves Rock/Wood/Sand/Plant (consumed 1:1, leaves Air) | erode |

Interaction matrix (v1 target — each cell gets a unit test):

| ↓ row \ col → | Fire | Water | Lava | Oil | Wood | Plant | Rock | Gunpowder | Acid |
|---|---|---|---|---|---|---|---|---|---|
| **Fire** | — | extinguish | — | ignite | ignite (2 %) | ignite | — | explode | — |
| **Water** | extinguish | — | → Rock+smoke | floats | — | grows | — | — | — |
| **Lava** | — | → Rock+smoke | — | ignite | ignite | ignite | — | explode | — |
| **Oil** | ignite | floats | — | — | — | — | — | — | dissolve |
| **Gunpowder** | explode | — | explode | — | — | — | — | chain | dissolve |
| **Acid** | — | diluted? (v1: no) | — | dissolve | dissolve | dissolve | dissolve | dissolve | — |

Deferred/stretch elements: **Ice** (freezes water, melts near fire),
**Steam** (rises, condenses to water — needs a second fluid phase; likely cut
for v1). Total v1 palette: 12 elements — fits hotkeys 1–9, 0, -, =.

All new *active* elements (Plant growth ticks, Lava/Oil/Acid flow) must join
the dirty-chunk/active-bitmap system so empty regions stay free; inert ones
(Rock already is) stay out of the sim loop.

## 6. Phases, milestones, acceptance criteria

### Phase 0 — Engine (DONE)
SDL3, chunked world, perf work, zero-DLL build. Merged.

### Phase 1 — Game core + first campaign chapter  ("is it a game?" milestone)

Tasks:
1. Seeded RNG: `World::with_seed`, plumb through `Partical::new` + sim
   probability calls; replay test (same seed+inputs ⇒ identical world hash).
2. Water-extinguishes-fire rule (+ unit test).
3. Goal engine (`src/game/`): `GoalSpec`, zone queries, tick evaluation;
   level loader (`levels/*.json`, RLE terrain).
4. Game state machine in `main.rs` (Menu → LevelSelect → Playing → overlays);
   HUD (bitmap font, chips, goal line, stars); quotas + erase/refund; input
   rebinds (§4.8); pause/restart.
5. Chapter 1: four tutorial levels (scripted authoring):
   - **L1 First Rain** (`zone_fill`): 40 water into an outlet; quota 60 water.
     Teaches flow + quotas. Par 300.
   - **L2 The Grove** (`keep_alive`): fire spreads through wood columns; keep
     all wood alive to tick 1000; quota 25 water. Teaches the extinguish rule
     + fire spread tension. (Lose = wood below threshold.)
   - **L3 Pyre** (`erase_all`): burn *all* wood; quota 5 fire. Teaches planning
     chain reactions. Par for stars only, no lose.
   - **L4 The Dam** (`contain`): lake must not reach the protected zone for 800
     ticks; quota wood/stone. Teaches containment, gaps, height.
6. Tests + perf gate (§7) for everything above.

Acceptance:
- A player completes L1–L4 from goal text alone (owner playtest, no hints).
- Determinism: replay test green; two runs of L3 with same seed+paint ⇒ same
  wood-burn tick.
- Perf gate green (§7). All 7→8 element interactions tested.
- Win/lose/retry/next loop works; stars recorded in save file.

Effort: ~4–5 worker-days.

### Phase 2 — Elements + content depth

Tasks: five new elements (§5) with interaction-matrix unit tests; 8–10 new
levels across `grow_to` / `transform` / `demolish` (gunpowder) / `dissolve`
(acid) / mixed-verb levels; chapter structure + unlock progression; per-level
star tuning documented (par + quota slack per level).

Acceptance: every matrix cell has a test; campaign ≥ 12 levels; each new
element appears in ≥ 2 levels; perf gate green with all 12 elements.

Effort: ~4 worker-days.

### Phase 3 — Meta and modes

Tasks: level-select map with stars/locks; save file hardening (migration,
corrupt-save recovery); **sandbox mode** (today's behavior, all elements,
unlimited); **daily challenge** (date seed, fixed board, local best);
*stretch*: in-game level editor exporting `levels/*.json`.

Acceptance: progression persists across runs; sandbox matches pre-game
behavior; daily challenge reproducible from date alone; editor (if built)
exports playable levels.

Effort: ~2 worker-days (+2–3 stretch for editor).

### Phase 4 — Polish and ship

Tasks: title/menu screen pass; bitmap-font text pass (all strings); color and
difficulty tuning from playtests; QoL (brush-size persistence, slow-mo toggle
= skip every other tick — cheap and great for puzzles); *decision*: audio via
statically-linked SDL3_mixer or ship silent (§10); packaging: single exe +
icon + release zip; final owner playtest of the full campaign.

Acceptance: clean-Windows run of the exe; 60 fps render + 100 Hz sim at
2000×1000 through the whole campaign; owner sign-off.

Effort: ~2–3 worker-days.

**Total: ~12–15 worker-days across Phases 1–4**, with an owner playtest gate
after every phase (screenshots/visual validation as done for the SDL3 work).

## 7. Engineering gates (every phase)

- **Perf gate**: busy benchmark (`sim::perf_bench_busy_world`, ignored test)
  stays **< 2.0 ms/tick** at the 208-chunk dataset (current: ~0.52–0.54 ms);
  empty-world benchmark stays < 0.25 ms/tick. Measured in a quiet window per
  the established protocol (power throttling off per process).
- **Determinism gate**: replay test green in CI-less local runs (same seed +
  input script ⇒ identical world hash) — required from Phase 1 on.
- **Conservation gate**: existing `sand_and_water_conserved_across_chunk_
  boundaries` test stays green; new fluids (lava/oil/acid) get equivalent
  conservation or explicit-consumption tests.
- **Active-bitmap discipline**: any new element that simulates must update the
  chunk active bitmap (the `is_active()` contract in `map.rs`); inert elements
  must not wake chunks.
- **Build hygiene**: `cargo build --release -j 3` and `cargo test --release -j 3`
  green before every commit; no DLLs reappear (static SDL3 stays).

## 8. Execution plan (how the work gets done)

Same worker model as the SDL3/perf work — shared workspace, strict file
ownership, commit+push per task, owner playtest gates between phases:

- **Worker A (engine/lib)**: `src/lib.rs`, `src/sim.rs`, `src/world.rs`,
  `src/map.rs`, `src/chunk.rs`, new `src/game/` — seeded RNG, interactions,
  goal engine, level loader, element implementations + tests.
- **Worker B (shell/bin)**: `src/main.rs`, `src/render.rs`, `src/event.rs`,
  `Cargo.toml` — state machine, HUD + bitmap font, input, modes, save file.
- **Worker C (content)**: `levels/`, authoring scripts (seeder extension) —
  level generation, tuning, star pars. (Phase 1 can fold C into A/B.)

Sequencing within a phase: engine tasks before shell tasks that consume them
(e.g. goal engine before win overlay); content last, tuned against the real
build. Each task ends green (build+tests), committed and pushed; the phase
ends with a coordinator-granted quiet-window perf measurement and an owner
playtest (screenshot validation like the SDL3 session).

## 9. Risks and mitigations

| Risk | Mitigation |
|---|---|
| Scope creep (elements/levels/modes explode) | Hard v1 caps: 5 new elements, ~14 levels, editor = stretch only (§11). |
| "Fun" is unverifiable by tests | Owner playtest gate after every phase with screenshots; tune quotas/pars from observed attempts; keep levels 1–5 min. |
| Perf regressions from new fluids | Active-bitmap discipline + perf gate per phase (§7); new elements benched in the busy dataset before merge. |
| Determinism leaks (global RNG survives) | Phase 1 task 1 is *plumb the seed first*; replay test guards it; code review greps for `rand::rng()` in sim paths. |
| Water-fire rule changes existing sandbox feel | It's additive (fire becomes counterable); sandbox keeps unlimited water so nothing breaks — owner playtest confirms (§10 Q2). |
| Level authoring becomes the bottleneck | Scripted generation first (seeder pattern), editor in Phase 3; format is stable JSON from day one. |
| Bitmap font effort underestimated | 8×8 public-domain table + rect drawing is ~1 day; fallback: ship Phase 1 HUD with swatches + tick numbers only, text in Phase 4. |

## 10. Open questions for the owner

1. **Direction**: campaign + sandbox + daily challenge — confirmed, or prefer
   a different primary mode (e.g. survival)?
2. **Water extinguishes fire**: OK to add this rule? It changes sandbox
   behavior (fire becomes counterable) but is required for firefighting goals.
3. **Campaign identity**: keep "powder/sander" as the name, or give the
   campaign a name/theme (affects menu art and level flavor text)?
4. **Audio**: worth statically linking SDL3_mixer for fire/water/win sounds,
   or ship v1 silent?
5. **Launch mode**: should the game open on the campaign menu, or straight
   into sandbox (today's behavior) with campaign one click away?
6. **Level target**: is ~12–14 levels the right v1 campaign size, or smaller
   (e.g. 8) to ship sooner?

## 11. Scope guards (not in v1)

- Multiplayer / online leaderboards / accounts.
- Story, cutscenes, dialogue, voice.
- Non-particle entities (characters, creatures, vehicles).
- Mobile / web ports (the engine is desktop Rust + SDL3; a wasm port is a
  separate future project).
- Procedural campaign generation (seeded generation is for daily challenges
  only).
- Second fluid phases (steam/condensation) unless Phase 4 has slack.

## 12. Definition of done — v1

- [ ] ≥ 12 levels across ≥ 6 goal types, 3-star scoring, deterministic replays.
- [ ] 12 elements with a fully unit-tested interaction matrix.
- [ ] Menu → level select → play → win/lose → progression loop, save persists.
- [ ] Sandbox mode preserved (unlimited, no goals).
- [ ] 60 fps render + 100 Hz sim at 2000×1000; perf gates green (§7).
- [ ] Single-exe Windows build, zero runtime DLLs.
- [ ] Owner playtest sign-off on the full campaign.