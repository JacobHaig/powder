# `levels/` — campaign levels (chapters 1–3)

Data-driven level files for the powder campaign, generated and validated by
`tools/levelgen/` (a separate cargo project with a path dependency on the
engine). Levels are JSON; the engine loads them through
`powder::game::levels::load_level` (game-plan §4.4). The campaign is ordered
by the engine's `load_campaign` (`src/main.rs`): files are sorted by
`(chapter, filename)`, so the zero-padded numeric prefix is the play order and
winning level *i* unlocks level *i+1* sequentially. Three chapters of four:

**Chapter 1 — the four basics (Phase 1).**

| File | Level | Goal | Teaches |
|---|---|---|---|
| `01-first-rain.json` | First Rain | `ZoneFill` outlet ← 40 Water | flow downhill, pooling, limited quotas, sand as a dam |
| `02-the-grove.json` | The Grove | `KeepAlive` Wood ≥ 300 to tick 1000 | water extinguishes fire, fire spreads, spend water wisely |
| `03-pyre.json` | Pyre | `EraseAll` Wood | fire spreads to adjacent wood, plan ignition coverage |
| `04-the-dam.json` | The Dam | `Contain` Water ∉ zone for 800 ticks | containment, gaps and height, water pressure finds gaps |

**Chapter 2 — the Phase 2 combustibles (Oil, Gunpowder, Lava).**

| File | Level | Goal | Teaches |
|---|---|---|---|
| `05-oil-run.json` | Oil Run | `ZoneFill` brazier ← 30 Oil | oil floats on water, snuff the fire gate to let it run, pour quota |
| `06-powder-cache.json` | Powder Cache | `EraseAll` Gunpowder | gunpowder chain-detonates; one fuse clears every cache (demolish) |
| `07-steam-and-stone.json` | Steam and Stone | `Transform` ≥ 30 Rock | lava meets water → rock; transmute the pool (transform verb) |
| `08-the-oil-cache.json` | The Oil Cache | `KeepAlive` Oil ≥ 150 to tick 700 | defend the cache from a slow lava ooze with a rock berm |

**Chapter 3 — the Phase 2 corrosives/living (Acid, Plant) + mixed verbs.**

| File | Level | Goal | Teaches |
|---|---|---|---|
| `09-acid-bath.json` | Acid Bath | `ZoneFill` cistern ← 45 Water | acid dissolves the wood bulkhead; dissolve-then-flow (dissolve verb) |
| `10-the-green-clog.json` | The Drip Garden | `KeepAlive` Plant ≥ 122 to tick 600 | cultivate under a threat: an acid seep wells up through the terraced garden; watered plants outgrow it (§5 growth rule) |
| `11-sprouts.json` | Sprouts | `GrowTo` ≥ 240 Plant | visible cultivation: a dense sowing of 150 dry seeds across fifteen sand terraces; watered seeds sprout upward until the garden grows past its sowing |
| `12-blast-the-ridge.json` | Blast the Ridge | `ZoneFill` cistern ← 50 Water | gunpowder blast blows through the ridge; demolish-then-flow (mixed) |

All twelve fit one 500×250 viewport (no scrolling). Seeds are fixed per level
for determinism: chapter 1 keeps 101/202/303/404; chapters 2–3 follow the level
number (505, 606, 707, 808, 909, 1010, 1111, 1212).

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
| `GrowTo` | `element, need` | world-wide `element` count ≥ `need` | — |
| `Transform` | `target, need` | world-wide `target` count ≥ `need` | — |

`zone` fields reference a `zones[].id`; `element`/`protect`/`target` fields use
element names (Phase 1 `Air/Sand/Rock/Water/Wood/Fire/Smoke` plus the Phase 2
`Oil/Gunpowder/Lava/Acid/Plant`). `GrowTo` and `Transform` count cells anywhere
in the loaded world, so a level that uses them keeps `need` **above** the
starting count of that element (L11 starts with 150 Plant seeds and asks for
240; L7 starts with no Rock and asks for 30) — otherwise the goal would be met
with zero action. Neither element is placed in the palette, so the count can only
rise by playing the level (cultivating / transmuting), not by painting the goal.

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
./target/release/levelgen playtest              # all twelve levels
./target/release/levelgen playtest --level 3    # one level
./target/release/levelgen playtest --pyre-spec  # L3 spec-lattice baseline (see below)
./target/release/levelgen playtest --dam-sweep  # sweep L4 conduit-mouth heights (tuning aid)
./target/release/levelgen playtest --oil-cache-diag  # sweep L8 lava-cascade geometry (tuning aid)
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
- **L5 Oil Run** snuff the fire blocking the run (water), then pour the oil
  quota ⇒ it floats and runs into the brazier, `ZoneFill` ≥ 30 (winnable);
  no action ⇒ the goal never settles (unwinnable).
- **L6 Powder Cache** touch one cache's fuse ⇒ the five caches chain-detonate
  and `EraseAll` Gunpowder completes (winnable, by tick 2); no action ⇒ the
  powder sits inert (unwinnable — gunpowder needs fire or lava, never time).
- **L7 Steam and Stone** pour water onto the lava pool ⇒ lava+water → rock,
  `Transform` ≥ 30 Rock (winnable); no action ⇒ no rock is ever made
  (unwinnable).
- **L8 The Oil Cache** no defence ⇒ the slow lava ooze reaches the cache and
  oil drops below 150 before t700 (losable); a scripted rock berm blocking the
  cascade at step 10 ⇒ the cache holds to t700 (winnable).
- **L9 Acid Bath** pour acid onto the wood bulkhead ⇒ it dissolves at the
  waterline, the reservoir drains into the cistern, `ZoneFill` ≥ 45 (winnable);
  no action ⇒ the bulkhead dams the pool, the cistern stays dry (unwinnable).
- **L10 The Drip Garden** water the terraced garden while the acid seep eats it ⇒
  watered plants touch Water+Sand and grow into the air, refilling the gaps the
  acid opens, `KeepAlive` Plant ≥ 122 to t600 (winnable); no action ⇒ the seep
  out-eats the garden and it drops below 122 at t17 (losable).
- **L11 Sprouts** water the dense sowing ⇒ watered seeds touch Water+Sand and
  sprout upward into the air, `GrowTo` ≥ 240 Plant — the 150-seed garden
  visibly grows past its sowing (winnable); no action ⇒ dry seeds never grow
  under the §5 rule (unwinnable).
- **L12 Blast the Ridge** pack gunpowder against the ridge's dry base and fire
  it ⇒ the blast cavity blows through the ridge, the reservoir drains into the
  cistern, `ZoneFill` ≥ 50 (winnable); no action ⇒ the ridge holds (unwinnable).

Every chapter 2–3 level also runs a generic `scenario_no_action` check: left
untouched, the goal must never reach `Won` within its tick budget — so no level
is winnable by doing nothing.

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
  `par_ticks`** (validator warns otherwise). **Every level sets three = par** —
  the par time *is* the three-star bar.
- `one > two > three` strictly; the gaps are the skill curve. Early/tutorial
  levels get generous gaps (L1: 600/450/300); later chapters tighten toward par
  (L9–L12: 1100/900/700 over a 700 par).
- The engine's star rule (`award_stars`, `src/main.rs`) is **3★ = finish at or
  below `stars.three` ticks AND leave ≥ 10 % of the total palette quota
  unspent**; 2★/1★ come from the `two`/`one` tick thresholds alone, and every
  win earns at least 1★. The slack clause rewards solving a level with material
  to spare, not just fast ticks.
- Quotas are the main difficulty dial: raise a quota to make a level
  forgiving, lower it to force planning. `par_ticks` mainly affects stars, not
  solvability (except `KeepAlive`/`Contain`, whose `until_tick` is the clock).
- Any change to a level's numbers must be justified by a playtest run
  (numbers below) and recorded here.

### Per-level star tuning (all thresholds vs. the scripted playtest win)

`par` = `stars.three`; the playtest column is the tick the headless scenario
wins (or loses, for the losable half of `KeepAlive`/`Contain` levels). Every
winning scenario finishes **at or below par**, so the three-star tick bar is
attainable; the quotas below it leave the 3★ slack (≥ 10 % unspent) reachable
by efficient play.

| Lvl | Level | par = 3★ | 2★ / 1★ | Playtest win | Palette (3★ needs ≤ 90 % spent) |
|---|---|---|---|---|---|
| L1 | First Rain | 300 | 450 / 600 | t66 | Water 60 + Sand 20 (pour peaks 49/60 in zone) |
| L2 | The Grove | 1000 | 1100 / 1200 | t1000 (holds to the clock) | Water 25 (script spends 4; human line-play spends 22 → 12 % slack) |
| L3 | Pyre | 800 | 900 / 1000 | t290 | Fire 40 (human line-play spends ~20 at rest → 50 % slack; sweep jitter up to ~37) |
| L4 | The Dam | 800 | 900 / 1000 | t800 (holds to the clock) | Wood 40 + Rock 30 (plug uses ~25 rock) |
| L5 | Oil Run | 400 | 600 / 800 | t219 | Oil 50 + Water 15 (50 oil poured) |
| L6 | Powder Cache | 700 | 900 / 1100 | t2 (chain is instant) | Fire 36 (human line-play spends ~15; script lights 5 fuses) |
| L7 | Steam and Stone | 500 | 700 / 900 | t158 | Lava 60 + Water 60 (30 rock made, need 30) |
| L8 | The Oil Cache | 700 | 850 / 1000 | t700 (holds to the clock) | Rock 60 + Sand 20 (scripted berm: 30 rock) |
| L9 | Acid Bath | 700 | 900 / 1100 | t254 | Acid 450 (script pours 255 → 43 % slack) |
| L10 | The Drip Garden | 600 | 700 / 900 | t600 (holds to the clock) | Water 300 (all poured by t100) |
| L11 | Sprouts | 500 | 700 / 900 | t134 | Water 300 (300 poured; the plant count at the win rates the stars) |
| L12 | Blast the Ridge | 700 | 900 / 1100 | t154 | Gunpowder 30 + Fire 4 (charge + fuse) |

Notes on the tighter spots:

- **L3 Pyre** (round-5): the five-line play spends ~20 of the Fire 40 quota at
  rest (four painted cells per pyre: the side-halo cell plus the three-cell
  fire column), so 3★ has both the tick bar (burn inside par 800; script: t290)
  and the ≥ 10 % unspent slack (50 % at rest). The sweep's 1-2-cell jitter
  pushes some line cells onto air (measured: up to ~37 spent on a heavy slip),
  which is why the quota sits at 40 — at 30 the jitter exhausted it in ~10 %
  of variations. The coverage puzzle *is* the level: every stack needs its own
  doubled fire.
- **L10 The Drip Garden** wins *at* its `until_tick` (600 = par), so the tick
rule always hands out 3★; the level carries `survival_stars` instead, rating
the win by the garden still standing at t600 (the script's run ends at 208
plant cells → 3★ on the 122/160/195 table).
- **KeepAlive/Contain** levels (L2, L4, L8) win *at* their `until_tick`, which
equals par — the clock is the challenge, and holding to it earns 3★ on ticks.
L2 and L8 additionally carry `survival_stars`, rating the win by the element
still standing (L2: 375 wood → 3★ on the 300/340/365 table; the human
line-play snuffs every fire on its first tick, losing no wood).
- **L6 Powder Cache** (round-5): the five-line play spends ~15 of the Fire 36
quota (three painted cells per cache), so 3★ has the tick bar (the chain is
instant: script t2) and generous slack; the quota covers the sweep jitter's
extra paint (measured: the old full-width climb exhausted a 30-fire quota in
~5 % of variations).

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
  Round-5 (the human-paced plans pass): the sand cell directly under each fire
  is carved into a **snuff pocket** (y 6, the y=5 sand below it keeping resting
  water in place). Water only rests where the cell below it is solid, so a
  hand-drawn water line landing 1-2 cells low used to paint into solid sand and
  snuff nothing (the robustness sweep measured 1/20 on single-click snuffs);
  the pockets give the line a second stable resting height right under a fire.
  The human plan draws a nine-cell water line across the gap and both fires at
  the fire row plus a seven-cell line one row above per pair (22 of the 25
  water): however the hand lands, water rests on a cardinal neighbour of every
  fire of its pair — the sweep now measures 20/20. Losing the level takes both
  threatened columns burning down (one column's slow burn lands wood ~325+,
  clear of the 300 minimum); no water still loses (measured: Lost t377).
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
  its centre fire within par, and the coverage puzzle stands — every stack
  needs its own fire, misplace one and `EraseAll` fails. Round-5 (the
  human-paced plans pass): the Fire quota is 40 and the human plan lights each
  pyre with a short hand-drawn line — a row across the stack at y 6 (wood
  cells: no quota cost) plus one air cell past the east edge (the side-halo
  source) and a three-cell diagonal climb to a fire column at the stack centre
  (halo row y 10 plus two rows above). Whatever 1-2-cell slip the hand adds,
  two fire cells land on the stack's halo (the centre column on the top halo
  row, a row cell on a side halo cell) — the doubled fire also kills the ~3 %
  single-fire expiry roll. The four painted cells per pyre spend ~20 of the 40
  at rest; the sweep's jitter pushes some line cells onto air (measured: up to
  ~37 spent on a heavy slip), which is why the quota sits at 40 — at 30 the
  jitter exhausted it in ~10 % of variations. The sweep measures 20/20.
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

## Design notes — chapters 2–3 (Phase 2 elements, all playtest-justified)

Each Phase 2 element (`Oil`, `Gunpowder`, `Lava`, `Acid`, `Plant`) appears in at
least two levels (enforced by the `every_new_element_appears_in_at_least_two_levels`
unit test): Oil L5/L8, Gunpowder L6/L12, Lava L7/L8, Acid L9/L10, Plant L10/L11.
L12 is the mixed-verb level (demolish+flow); L10 features acid as the
supporting threat under a plant-cultivate core.

- **L8 The Oil Cache — the slow lava ooze is the standout §5 finding; the rule
  was kept and the level designed around it.** Lava oozes sideways at only
  ~0.2 cells/tick and random-walks, so a flat pool is far too slow to threaten
  anything (measured: horizontal ooze never reached the cache). A geometry sweep
  (`levelgen playtest --oil-cache-diag`) found the fix: a **staircase cascade**
  (3-wide treads × 12 drop × 18 steps) gives the lava a fast *vertical* fall
  path that reaches the basin at tick 460 and burns the cache to 0. Two subtleties
  fell out of the sweep: the rock body of each step blocks uphill ooze on the
  treads below it, but the **top step needs a left wall** or the pocket leaks
  straight onto the open bedrock. Shipped geometry: a 294-cell oil cache, a
  12-cell lava trickle at the top of the staircase, `KeepAlive` Oil ≥ 150 to
  t700, and a Rock 60 + Sand 20 palette whose scripted defence is a rock wall
  blocking the cascade at step 10 (x 62, y 116–127). No defence ⇒ Lost t584;
  berm ⇒ Won t700.
- **L9 Acid Bath — acid ooze makes `EraseAll` unreliable, so the goal is a fill
  threshold.** Acid oozes sideways (~50 %/tick for surface cells) far more
  readily than it dissolves (10 %/tick), so an "erase every wood cell" goal
  always strands a cell or two in the dissolution channels the acid opens for
  itself — measured across six configurations: isolated 6-tall crates stranded
  their bottom 4 rows, 420 acid still stranded 1 corner cell of an isolated
  crate, and even one *contiguous* raft stranded 1 interior cell. A `ZoneFill`
  threshold is what acid physics can actually guarantee: a partial dissolution
  still opens a path. The level was rebuilt around that: acid dissolves a 4-wide
  **wood bulkhead** damming a reservoir, and the reservoir drains into a cistern
  (≥ 45 water). The script pours only until the outlet opens (91 of 140 acid),
  which also demonstrates the 3★ slack rule.
- **L10 The Drip Garden — the acid seep is the supporting threat; cultivation
  is the core verb (round-3 redesign).** The old L10 (The Green Clog) was an
  Acid Bath clone (acid dissolves a plug, water fills a cistern). The redesign
  keeps acid featured but as an environmental threat: 26 single-cell acid wells
  well up over seed columns in a contained sand bed (a shallow sand layer over
  a rock base). The player's only element is Water — watered plants touch
  Water+Sand and grow into the air (§5), refilling the gaps the acid eats; the
  goal is `KeepAlive` Plant ≥ 46 to t600. Measured delivery options that failed:
  a falling spout dumps ~16 cells/tick (a flash flood that consumes itself on
  the bed in ~20 ticks); a surface pool oozes at ~0.2 cells/tick but eats
  straight down and vanishes before reaching the seeds; dense multi-cell
  clusters eat the garden faster than watered growth can ramp (a loss at tick
  5). Single wells directly over seeds (the acid's down-neighbour scan hits the
  seed first) put its bites on the garden at a rate growth can answer: no
  action ⇒ Lost t24; the script's run dips to 51 and recovers to 92.
  Superseded by the terrace rework: the bed is now fifteen sand terraces rising
  east (30 wide, 2 rise each), the sowing is 150 seeds, acid wells sit under
  every fourth seed of each terrace, and the goal is `KeepAlive` Plant ≥ 122 to
  t600 — no action loses at t17 (121 < 122) and the script's run dips to 124
  and recovers to 208.
- **L11 Sprouts — the growth must be visible (round-3 rework).** The round-2
  board had ten single-cell seeds and a win that needed four more plant cells —
  the player could hardly see anything grow. Staying inside the §5 rules, the
  round-3 level sows a **dense bed of 60 dry seeds** (step 7) on the contained
  sand bed and asks `GrowTo` Plant **≥ 120**: the garden must visibly double
  (the growth ceiling measured ~132 under a full pour, so 120 asks for a real
  thicket). Water is poured just above the seed row (y 29) across the whole bed
  — a near-row pour wets the seeds at once and the growth ramps fast (the old
  one-cell-above-each-seed trickle grew four cells in 112 ticks); water never
  evaporates, so the persistent wet film keeps the garden growing after the
  pour ends. The goal element is deliberately **not** in the palette: `GrowTo`
  counts world-wide Plant, so a Plant chip would let the player paint the goal
  instead of cultivating it. Water 800 quota; the script grows 60 → 120 by
  t94 (570 water poured). Superseded by the terrace rework: the sowing is now
  150 seeds across fifteen terraces rising east, the goal is `GrowTo` Plant
  ≥ 240, and the Water quota is 300 — the script grows 150 → 240 by t134 (300
  poured) and the human plan wins at t90 (242 plants).
- **L7 Steam and Stone — widened basin after a shielding failure.** A single-
  point pour let the first rock pile shield the pour point (measured: 22/30 rock,
  FAIL). Fixed by widening the basin (sand walls x 220 / x 280) and spreading the
  pour across the basin mouth; now 44 rock at t116 (need 30). `Transform` counts
  world rock and the level starts with none (sand floor), so "create 30 rock"
  is purely the lava+water → rock transmute.
- **L6 Powder Cache — gunpowder is inert until fired, then chains.** A lit
  cache chain-detonates its whole block (the blast fuses powder within radius 6
  and clears a cavity), so `EraseAll` Gunpowder completes by tick 2. But the
  five caches sit 90 cells apart — far beyond the fuse reach — so **each cache
  needs its own fire** (the goal sentence says exactly that; one fire cannot
  reach the next cache). Round-5 (the human-paced plans pass): the Fire quota
  is 36 and the human plan draws one short line per cache while paused — a row
  through the cache (gunpowder cells: no quota cost) dropping a three-cell fire
  column at the cache centre through the top halo row (y 21) and two rows
  above; whatever 1-2-cell slip the hand adds, a column cell lands on the top
  halo and the cache detonates for sure (ignition by contact is deterministic
  — no per-tick roll). The three painted cells per cache spend ~15 of the 36;
  the sweep measures 20/20 (the old full-width climb exhausted a 30-fire quota
  in ~5 % of variations under a two-cell-high slip). No action never wins —
  gunpowder needs fire or lava contact, never time.
- **L5 Oil Run — oil floats and runs; snuff the gate.** Oil floats on water and
  runs downhill into the brazier; a fire gate blocks the run until snuffed with
  water. ZoneFill Oil ≥ 30.
- **L12 Blast the Ridge — the charge goes on the dry side.** Painting only fills
  Air cells, and the reservoir's wet face is underwater, so the gunpowder charge
  is packed against the ridge's **dry** base and fired; the blast cavity (radius
  4) blows through the four-cell ridge and the reservoir drains through the low
  gap into the cistern (≥ 50 water). Demolish mixed with flow.

## Playtest results (latest run)

From `levelgen playtest` (release build, engine A1–A3, seeded worlds —
results are deterministic: consecutive runs produce identical output).
Update this table whenever a level's numbers change.

| Level | Scenario | Result | Key numbers |
|---|---|---|---|
| L1 | pour-into-outlet | **PASS** | engine ZoneFill won tick 66 (par 300); 60 water poured, 40 in the outlet at settle |
| L2 | no-water (losable) | **PASS** | Lost tick 377 — wood 375 → 299 < 300 |
| L2 | scripted-waterfight (winnable) | **PASS** | 4/25 water; Won tick 1000 — wood 375 → 375 (zero loss); deterministic (2 runs, same hash) |
| L3 | ignite-5-pyres | **PASS** | all 330 wood burned by tick 290 (par 800); 5 fires lit |
| L3 | no-action (unwinnable) | **PASS** | goal unsettled within 900 ticks |
| L3 | spec-lattice baseline | report-only | 1592/2201 wood stranded after 6000 ticks — justifies the retune |
| L4 | no-dam (losable) | **PASS** | Lost tick 712 — conduit overflow reached the zone (800 limit) |
| L4 | scripted mouth plug (winnable) | **PASS** | Won tick 800 — water never entered the zone; 25 rock plugged the mouth |
| L5 | snuff-then-pour (winnable) | **PASS** | oil ZoneFill won tick 219 (par 400); 30 oil in brazier at settle; 50 oil poured |
| L5 | no-action (unwinnable) | **PASS** | goal unsettled within 600 ticks |
| L6 | ignite-5-caches (winnable) | **PASS** | all 270 gunpowder chain-detonated by tick 2 (par 700); 5 fuses lit |
| L6 | no-action (unwinnable) | **PASS** | goal unsettled within 600 ticks |
| L7 | pour-water-then-lava (winnable) | **PASS** | rock Transform won tick 158 (par 500); 150 poured (water+lava), 30 rock made, need 30 |
| L7 | no-action (unwinnable) | **PASS** | goal unsettled within 500 ticks |
| L8 | no-defense (losable) | **PASS** | Lost tick 662 — oil 753 → 447 < 450 (lava reached the cache) |
| L8 | scripted-berm (winnable) | **PASS** | Won tick 700 — oil 753 → 753 (berm held the cascade); 30 rock placed |
| L9 | two-gate-cascade (winnable) | **PASS** | cistern ZoneFill won tick 254 (par 800); 255 of 450 acid poured; peak 47 water (3★ slack ok) |
| L9 | no-action (unwinnable) | **PASS** | goal unsettled within 1000 ticks |
| L10 | water-the-garden (winnable) | **PASS** | KeepAlive Plant won tick 600 (par 600); plant 150 → 208 (low 124 ≥ 122); 300 water poured; deterministic (2 runs, same hash) |
| L10 | no-action (losable) | **PASS** | Lost tick 17 — plant 121 < 122 (the seep out-eats the garden) |
| L11 | water-seeds (winnable) | **PASS** | plant GrowTo won tick 134 (par 500); 150 → 240 plant cells, need 240; 300 water poured; deterministic (2 runs, same hash) |
| L11 | no-action (unwinnable) | **PASS** | goal unsettled within 500 ticks |
| L12 | charge-and-blast (winnable) | **PASS** | cistern ZoneFill won tick 154 (par 700); 20 gunpowder packed, fired; peak 50 water |
| L12 | no-action (unwinnable) | **PASS** | goal unsettled within 700 ticks |
