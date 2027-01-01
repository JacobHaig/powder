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

Element names: `Air, Sand, Rock, Water, Wood, Fire, Smoke` (Phase 1), plus
the Phase 2 families — combustibles `Oil/Gunpowder/Lava` (piece 1) and
corrosive/living `Acid/Plant` (piece 2). The validator rejects unknown
names.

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

## Command reference

Full tool docs: [`tools/levelgen/README.md`](../tools/levelgen/README.md).
Everything below also works through the root Makefile
(`make levels-check`, `make levels-generate`, …; `make help` lists them).

The tool is a separate cargo project (its own workspace) so the powder crate
manifest stays untouched. Build with the shared target dir and `-j 2` (max 6
cargo jobs on this PC):

```sh
cd tools/levelgen
CARGO_TARGET_DIR=<repo>/target cargo build --release -j 2
./target/release/levelgen help             # or <repo>/target/release/levelgen.exe
```

### The fast loop (run this after every level change)

```sh
./target/release/levelgen check        # drift + validate + playtest, ~1s
```

One command, three stages: `generate --check` (levels/ must be byte-identical
to the generators), `validate` (schema + engine loader), `playtest` (headless
win/lose verification). `--fast` skips the simulation.

### Generating

```sh
./target/release/levelgen generate            # write levels/*.json
./target/release/levelgen generate --check    # report drift, write nothing
```

`generate` writes `levels/*.json` (repo root `levels/`, or `--out DIR`).
Generation is **deterministic**: terrain is authored in code per level plus a
std LCG (seeded per level) for dune jitter — no rand dependency, no RNG
anywhere in generation. Re-running produces byte-identical files, so
`generate --check` is the drift gate: hand-edited levels or stale commits
fail it.

### Validating

```sh
./target/release/levelgen validate            # all levels/*.json
./target/release/levelgen validate --file levels/01-first-rain.json
```

Checks the schema by construction: RLE coverage (`Σ runs == size`), element
names, zone bounds/ids, goal↔zone cross-references, palette sanity, star
ordering (`one > two > three`, three-star ≤ par) — then round-trips every
level through the engine's own `powder::game::levels::load_level` so
authoring and gameplay share one code path. Exit code 1 on any error.

### Previewing

```sh
./target/release/levelgen show                                # summary cards
./target/release/levelgen show --file levels/04-the-dam.json --ascii
```

`show` parses the JSON only (no simulation) and prints goal, zones, palette,
stars, and terrain composition; `--ascii` adds a downsampled terrain map with
zone outlines. `playtest --level N` runs a single level; a filter that matches
nothing is an error, not a silent no-op.

## Headless playtest

```sh
./target/release/levelgen playtest              # all four levels
./target/release/levelgen playtest --level 3    # one level
./target/release/levelgen playtest --pyre-spec  # L3 spec-lattice baseline (see below)
./target/release/levelgen playtest --dam-sweep  # sweep L4 conduit-mouth heights (tuning aid)
```

Each level is loaded through the engine's own `powder::game::levels::load_level`
and applied with `apply_level` (reseeds from `level.seed`, fresh in-memory
chunks — never the on-disk `world/chunks/` state); win/lose is judged by the
engine's `GoalEvaluator`, and scripted paints go through `World::spawn_at` +
`sim::update`. No SDL, no window. Because the world is seeded and every paint
goes through the world's spawn stream, scenarios are **reproducible**: same
level + same script ⇒ same result (verified: consecutive runs produce
identical output).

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
3. `levelgen generate` → `levelgen check` (drift + validate + playtest in
   one command). Tune terrain/quota/pars until the properties pass;
   **document every tuning decision in the commit message and in this file's
   design notes**.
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
  painted beside it works. Each threatened column also gets a **three-cell
  fire line** across its base: a single fire has only a ~87 % chance to catch
  the column within its 100–300 tick lifetime (2 %/tick spread), making the
  lose condition probabilistic; a full base line makes it near-certain.
  Firefighting note (engine quirk found while tuning): water poured *in
  isolation* freezes on a flat floor — a water cell with |vx|=1 gets a
  diagonal destination the floor blocks, so it never flows; water only
  spreads when crowded (|vx| ≥ 2 accumulates via the side-occupied arms).
  Painting water *adjacent* to a fire still works perfectly (the extinguish
  rule checks adjacency on the fire's own simulate tick), which is what the
  playtest script and any player do: paint the fire line's flanks first, then
  the cells the snuffed fires leave behind (adjacent to the centre fires).
- **L3 Pyre — five compact pyre stacks, not a lattice.** The brief's lattice
  (beams x 40–360, posts every 80 cells, ~2200 wood cells on 320-cell beams)
  cannot erase at all: fire spreads at 2 %/tick per wood neighbour, single-file
  wood chains advance ~1 cell per 25–50 ticks, and chains *stall* whenever a
  fire expires before igniting the next cell. `levelgen playtest --pyre-spec`
  reproduces the baseline: **1592 of 2201 cells still standing after 6000
  ticks** — the burn flatlines at ~t1400. An intermediate compacted lattice
  (beams x 170–330, posts every 20) also failed (465/1309 stranded after 2000
  ticks). Single-file chains are unreliable in this engine, so the shipped
  level is **five solid pyre stacks** (11×6 wood blocks at x centres
  90/170/250/330/410, y 4–9): dense 2D spread burns each stack reliably from
  its centre fire within par, and the five-fire quota still poses the coverage
  puzzle — every stack needs a fire, misplace one and `EraseAll` fails.
- **L4 The Dam — a rock conduit, not a slope-side dam.** The brief's lake is
  sealed by full rock walls (x 20, x 150 up to y 44) with the water surface at
  y 40 — nothing can leak, so `Contain` is won with zero action. Adding a
  breach did not produce a "slow leak": a full lake (4773 cells, surface y 40)
  floods any open terrain at ~4–7 cells/tick regardless of breach size or
  position (`levelgen playtest --dam-sweep` measured 35–67 ticks to the zone
  across ten breach geometries — no human reaction window), and any enclosure
  tall enough to hold the lake back would never overflow. The shipped design
  keeps the brief's lake/walls/zone and replaces the open slope with an
  **enclosed rock conduit**: the lake drains through a mouth (y 4–28) in the
  right wall into a tunnel (x 151–399, interior y 4–28, rock roof y 29–31).
  The tunnel fills (~700 ticks), then overflows at x 400 onto the sand runout
  into the protected zone. The player plugs the mouth (25 of the 30 rock
  quota) or walls the tunnel before it fills; a partial plug leaks — water
  pressure finds gaps. Mouth height is the tuning knob (sweep: y4-20 → zone at
  785, y4-28 → 712, y4-32 → 667; smaller mouths never overflow within 800);
  shipped at y 4–28 for an 88-tick losability margin and a ~7 s reaction
  window.
- **L1 First Rain** — shipped as briefed. Margin: the scripted pour peaks at
  49/60 water in the outlet (need 40); the engine's `ZoneFill` wins at tick 66
  (par 300), settled by tick 229.

## Playtest results (latest run)

From `levelgen playtest` (release build, engine A1–A3, seeded worlds —
results are deterministic: consecutive runs produce identical output).
Update this table whenever a level's numbers change.

| Level | Scenario | Result | Key numbers |
|---|---|---|---|
| L1 | pour-into-basin | **PASS** | engine ZoneFill won tick 66 (par 300); settled tick 229; peak 49/60 water |
| L2 | no-water (losable) | **PASS** | Lost tick 521 — wood 375 → 299 < 300 |
| L2 | water-spent (winnable) | **PASS** | 16/25 water; Won tick 1000 — wood 375 → 375 (zero loss) |
| L3 | ignite-5-fires | **PASS** | all 330 wood burned by tick 290 (par 800) |
| L3 | spec-lattice baseline | report-only | 1592/2201 wood stranded after 6000 ticks — justifies the retune |
| L4 | no-dam (losable) | **PASS** | Lost tick 712 — conduit overflow reached the zone (800 limit) |
| L4 | scripted mouth plug (winnable) | **PASS** | Won tick 800 — water never entered the zone |
