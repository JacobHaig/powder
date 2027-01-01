# `tools/levelgen/` — chapter-1 level tooling

A separate cargo project (own workspace, path dependency on the `powder`
engine) that owns the level workflow: **generate → validate → playtest**,
plus a fast one-command loop, an ASCII level preview, and a drift gate that
keeps `levels/*.json` in sync with the generators.

Level format, design notes, and tuning history live in
[`levels/README.md`](../../levels/README.md). This file is the command
reference.

## Quick start

Everything runs through the root `Makefile` (which builds into the shared
`target/` with `-j 2`), or directly with cargo:

```sh
make levels-check                      # the fast loop (recommended)
make help                              # all targets
```

Directly, from the repo root:

```sh
cd tools/levelgen
CARGO_TARGET_DIR=../../target cargo build --release -j 2
../../target/release/levelgen help     # or .\target\release\levelgen.exe
```

## Commands

| Command | What it does |
|---|---|
| `levelgen generate [--out DIR] [--check]` | write `levels/*.json` (deterministic). `--check` compares against disk instead of writing — exit 1 on drift. |
| `levelgen validate [--file PATH]...` | schema + engine-loader checks on one file (repeatable `--file`) or every `levels/*.json`. |
| `levelgen playtest [--level N] [--pyre-spec]` | headless win/lose verification through the real engine. `--level N` runs one level; a filter that matches nothing is an error, not a silent no-op. |
| `levelgen check [--fast]` | **the authoring loop in one command**: generator drift + validate + playtest (`--fast` skips the simulation). |
| `levelgen show [--file PATH]... [--ascii]` | summarize level files; `--ascii` draws a downsampled terrain map with zone outlines. No simulation — instant. |
| `levelgen help [command]` | usage; `help <command>` for one command's detail. |

Exit codes: `0` success · `1` validation/playtest/drift failure · `2` usage
error.

### The fast loop

```sh
levelgen check            # drift + validate + playtest, ~1s after first build
make levels-check         # same thing through the Makefile
```

`check` is the gate to run after every level change — and the one CI should
run. Its three stages:

1. **generator drift** — `generate --check`: every `levels/*.json` must be
   byte-identical to what the builders in `src/levels.rs` produce. Catches
   hand-edited levels and stale commits.
2. **validate** — schema checks (RLE coverage, element names, zone
   bounds/ids, goal↔zone cross-references, palette sanity, star ordering)
   plus a round-trip through the engine's own
   `powder::game::levels::load_level`.
3. **playtest** — each level loaded and applied through the engine, driven
   by scripted paints, judged by the game's own `GoalEvaluator`. Scenarios
   are deterministic (same level + same script ⇒ same result).

### Previewing a level

```sh
levelgen show                                   # one card per level
levelgen show --file levels/04-the-dam.json --ascii
```

`--ascii` downsamples the 500×250 world to 5×5 cells per character
(100×50 map, top = y max) and outlines every zone:

```
  ####################################################################################################
  ..................................................................... #                         #
  ................................      ............................... #                         #
  ..............................          .....     ................... #                         #
  ..      ..........                                  ........    ..... #                         #
                                                                                        +outlet--+
                                                                                        |        |
                                                                                        +--------+
  legend: # Rock  . Sand  ~ Water  T Wood  * Fire  % Smoke  o Oil  g Gunpowder  L Lava  A Acid  P Plant  (space) Air  [+---+] zone
```

It only parses JSON and decodes RLE — no engine simulation — so it is the
fastest way to eyeball geometry before committing to a playtest.

## Makefile targets

```
make levels-check        fast loop: drift + validate + playtest
make levels-generate     regenerate levels/*.json (deterministic)
make levels-validate     validate level JSONs against the schema
make levels-playtest     headless playtest of every level
make levels-show         summarize levels
make levels-all          regenerate + validate + playtest
make pyre-spec           L3 spec-lattice baseline experiment (report only)
```

Extra tool flags go through `ARGS` (quote multi-word values):

```sh
make levels-playtest ARGS="--level 2"
make levels-show     ARGS=--ascii
make levels-check    ARGS=--fast
```

## Tests

```sh
cd tools/levelgen
CARGO_TARGET_DIR=../../target cargo test --release -j 2
```

- **Unit tests** (`src/level.rs`, `src/levels.rs`): RLE codec round-trips,
  every `validate` error/warning branch, grid bounds, LCG determinism, and
  a gate that all four builders produce decodable, schema-clean levels.
- **CLI tests** (`tests/cli.rs`): run the built binary end-to-end — shipped
  levels validate, `generate --check` reports them in sync, `show` lists
  them, broken levels are rejected, usage errors exit 2, and `check` passes
  the full loop. These are the regression gate for `levels/`.

## Adding a level

See "Adding a level" in [`levels/README.md`](../../levels/README.md). In
short: builder function in `src/levels.rs` → file name in `LEVEL_FILENAMES`
(`src/main.rs`) → playtest scenario in `src/playtest.rs` → `levelgen check`
until green → commit `levels/` + `tools/levelgen/` together.