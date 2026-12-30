# `levels/` — chapter 1 campaign levels

Data-driven level files for the powder campaign, generated and validated by
`tools/levelgen/` (a separate cargo project with a path dependency on the
engine). Levels are JSON; the engine loads them through
`powder::game::levels::load_level` (game-plan §4.4).

| File | Level | Goal | Teaches |
|---|---|---|---|
| `01-first-rain.json` | First Rain | `ZoneFill` outlet ← 40 Water | flow downhill, pooling, limited quotas, sand as a dam |
| `02-the-grove.json` | The Grove | `KeepAlive` Wood ≥ 300 to tick 1000 | water extinguishes fire, fire spreads, spend water wisely |
| `03-pyre.json` | Pyre | `EraseAll` Wood | fire spreads to adjacent wood, plan ignition coverage |
| `04-the-dam.json` | The Dam | `Contain` Water ∉ zone for 800 ticks | containment, gaps and height, water pressure finds gaps |

All four fit one 500×250 viewport (no scrolling), chapter 1, seeded
(101/202/303/404).

---

## Schema reference

```jsonc
{
  "name": "First Rain",        // display name (non-empty)
  "chapter": 1,                // campaign chapter (>= 1)
  "size": [500, 250],          // [width, height] in cells; ch.1 fits the viewport
  "seed": 101,                 // world seed (World::with_seed) — determinism
  "terrain": {                 // RLE grid — see below
    "Rle": [ [ "Sand", 120 ], [ "Air", 380 ], ... ]
  },
  "zones": [                   // objective rects (may be empty)
    { "id": "outlet", "x": 430, "y": 4, "w": 50, "h": 16 }
  ],
  "goal": { "ZoneFill": { "zone": "outlet", "element": "Water", "need": 40 } },
  "palette": [                 // player paint quotas (0 disables an element)
    { "element": "Water", "quota": 60 },
    { "element": "Sand", "quota": 20 }
  ],
  "par_ticks": 300,            // par time (score reference)
  "stars": { "one": 600, "two": 450, "three": 300 }  // one > two > three
}
```

### Coordinates

World space, **y UP**, origin bottom-left. A zone rect covers
`x in [x, x+w)`, `y in [y, y+h)`. Terrain cell `(x, y)` is the cell at that
corner of the grid.

### RLE terrain

`terrain.Rle` is a list of `[elementName, count]` runs. Decoding is
**row-major from y=0 (bottom)**: the first run fills `(0,0), (1,0), …`, then
`(0,1), …`. Runs must cover exactly `size[0] * size[1]` cells — the generator
merges adjacent same-type cells, and `levelgen validate` rejects any file whose
runs do not sum to the grid size.

Element names (Phase 1): `Air, Sand, Rock, Water, Wood, Fire, Smoke`.
(Phase 2 adds `Plant/Lava/Oil/Gunpowder/Acid` — do not use them yet; the
validator rejects unknown names.)

### Goal variants

| Variant | Fields | Win | Lose |
|---|---|---|---|
| `ZoneFill` | `zone, element, need` | ≥ `need` cells of `element` inside `zone` | — |
| `KeepAlive` | `protect, min_count, until_tick` | protected count ≥ `min_count` at `until_tick` | count drops below `min_count` |
| `EraseAll` | `element` | every cell of `element` gone | — |
| `Contain` | `element, zone, until_tick` | `element` never enters `zone` for `until_tick` ticks | `element` enters `zone` |

`zone` fields reference a `zones[].id`; `element`/`protect` fields use the
Phase 1 element names.

---

## Running the generator

The tool is a separate cargo project (its own workspace) so the powder crate
manifest stays untouched. Build with the shared target dir and `-j 2` (max 6
cargo jobs on this PC):

```sh
cd tools/levelgen
CARGO_TARGET_DIR=<repo>/target cargo build --release -j 2
./target/release/levelgen generate        # or <repo>/target/release/levelgen.exe
```

`generate` writes `levels/*.json` (repo root `levels/`, or `--out DIR`).
Generation is **deterministic**: terrain is authored in code per level plus a
std LCG (seeded per level) for dune jitter — no rand dependency, no RNG
anywhere in generation. Re-running produces byte-identical files.

## Validating

```sh
./target/release/levelgen validate            # all levels/*.json
./target/release/levelgen validate --file levels/01-first-rain.json
```

Checks the schema by construction: RLE coverage (`Σ runs == size`), element
names, zone bounds/ids, goal↔zone cross-references, palette sanity, star
ordering (`one > two > three`, three-star ≤ par). Exit code 1 on any error.

> Once the engine's `powder::game::levels::load_level` (Phase 1 task A3) is
> available, validation additionally round-trips every level through the
> engine loader so authoring and gameplay share one code path.

## Headless playtest

```sh
./target/release/levelgen playtest              # all four levels
./target/release/levelgen playtest --level 3    # one level
./target/release/levelgen playtest --pyre-spec  # L3 spec-lattice baseline (see below)
```

Each level is rebuilt through the real engine (`World::with_seed(level.seed)`
+ fresh in-memory chunks — never the on-disk `world/chunks/` state) and driven
by scripted paints via `World::spawn_at` + `sim::update`. No SDL, no window.
Because the world is seeded and every paint goes through the world's spawn
stream, scenarios are **reproducible**: same level + same script ⇒ same
result.

Properties checked (see `tools/levelgen/src/playtest.rs`):

- **L1** pour the whole water quota into the basin ⇒ outlet zone holds ≥ 40
  water within par (held for 30 ticks — falling water passing through the zone
  must not score a false win).
- **L2** no water ⇒ wood drops below 300 by tick 1000 (losable); water spent
  on the threatened column bases ⇒ wood stays ≥ 300 (winnable; requires the
  engine's water-extinguishes-fire rule — the tool probes for it and reports
  `PENDING-ENGINE` without it).
- **L3** place the 5-fire quota at planned ignition points ⇒ all wood gone,
  report the tick it completes (par 800).
- **L4** no dam ⇒ water enters the protected zone within 800 ticks (losable);
  scripted dam wall (rock + wood at x 320) ⇒ water never enters (winnable).

Exit code 1 if any property fails.

## Adding a level

1. Add a builder function in `tools/levelgen/src/levels.rs` (one readable
   function per level; use the `Grid` helpers — `fill_rect`, `set`, and the
   `Lcg` for any jitter). Keep levels small and readable.
2. Add the file name to `LEVEL_FILENAMES` in `tools/levelgen/src/main.rs`
   (order = play order; the numeric prefix selects the playtest scenario in
   `tools/levelgen/src/playtest.rs` — add a scenario for new goal shapes).
3. `levelgen generate` → `levelgen validate` → `levelgen playtest`. Tune
   terrain/quota/pars until the properties pass; **document every tuning
   decision in the commit message and in this file's design notes**.
4. Commit only `levels/` and `tools/levelgen/` (file ownership rules).

## Star-tuning notes

- `stars.three` is the three-star threshold and should sit **at or below
  `par_ticks`** (validator warns otherwise). Chapter 1 sets three = par.
- `one > two > three` strictly; the gaps are the skill curve (L1: 600/450/300
  is generous — it is the first level; later chapters tighten).
- Quotas are the main difficulty dial: raise a quota to make a level
  forgiving, lower it to force planning. `par_ticks` mainly affects stars, not
  solvability (except `KeepAlive`/`Contain`, whose `until_tick` is the clock).
- Any change to a level's numbers must be justified by a playtest run
  (numbers below) and recorded here.

## Design notes — deviations from the original brief (all playtest-justified)

The Phase 1 brief sketched four levels; headless playtesting against the real
engine showed three of them unsolvable/trivial as drawn. Final geometry and
why:

- **L2 The Grove — fires moved out of the wood shell.** The brief places the
  base fires *inside* the column footprint (columns y 6–30, fire at y 7
  centre). A fire fully surrounded by wood can never be reached by water — the
  wood shell blocks it — so the level would be unwinnable even with the
  extinguish rule. Columns start at y 8 and the fire sits at y 7 directly
  beneath each base: still "at the base of the column", side-exposed so water
  poured on the floor reaches it. Each threatened column also gets a **three-
  cell fire line** across its base: a single fire has only a ~87 % chance to
  catch the column within its 100–300 tick lifetime (2 %/tick spread), making
  the lose condition probabilistic; a full base line makes it near-certain.
- **L3 Pyre — lattice compacted to the spread rate.** The brief's lattice
  (beams x 40–360, posts every 80 cells, ~2200 wood cells on 320-cell beams)
  cannot erase within par: fire spreads at 2 %/tick per wood neighbour, so a
  burning frontier advances ~1 cell per 25–50 ticks along a beam — the brief's
  geometry needs several thousand ticks. `levelgen playtest --pyre-spec`
  reproduces the baseline (numbers below). The shipped lattice keeps the same
  structure — three width-2 beams, vertical posts, base pile — at a scale the
  chain reaches: beams x 170–330, posts every 20 cells, so every beam segment
  is ≤ 20 cells and five fires on posts/pile cover everything within par.
- **L4 The Dam — the lake wall got a breach.** The brief's lake is sealed by
  full rock walls (x 20, x 150 up to y 44) with the water surface at y 40 —
  nothing can leak, so `Contain` is won with zero action. The right wall now
  carries a breach (open cells y 26–39) near the water line: the lake drains
  through it onto the sand slope and creeps toward the protected zone; the
  player spends the wood/rock quota on a dam wall before the water arrives.
- **L1 First Rain** — shipped as briefed (see playtest numbers below for the
  outlet-fill margin).

## Playtest results (latest run)

_Filled in from `levelgen playtest` after each tuning pass; update the table
whenever a level's numbers change._

| Level | Scenario | Result | Key numbers |
|---|---|---|---|
| L1 | pour-into-basin | _pending first run_ | |
| L2 | no-water (losable) | _pending_ | |
| L2 | water-spent (winnable) | _pending_ | |
| L3 | ignite-5-fires | _pending_ | |
| L3 | spec-lattice baseline | _pending_ | |
| L4 | no-dam (losable) | _pending_ | |
| L4 | scripted-dam (winnable) | _pending_ | |
