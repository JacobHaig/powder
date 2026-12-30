# SDL3 migration — design and plan (powder)

Date: 2026-12-29. Status: proposal, nothing implemented. Author: main powder session (orchestrated).

Goal: move the Rust line of powder from SDL2 (crate `sdl2` 0.35.2) to SDL3, shrink the repo's
DLL footprint to one library, and improve build times. The Rust line stays the working reference
and benchmark baseline for the Blood rewrite happening in `blood/` (separate dispatch); this
migration touches only the Rust side.

## 1. Current SDL2 usage surface (verified from source, 2026-12-29)

Everything the game touches, by file:

| File | SDL2 APIs used |
|---|---|
| `src/main.rs` | `sdl2::init`, `video`, `window` (2000×1000, centered), `into_canvas().build()`, `set_draw_color/clear/present`, `texture_creator`, `create_texture(BGR888, Streaming, 500×250)`, `event_pump`, 1/100 s sleep loop |
| `src/event.rs` | `poll_iter`; `Event::Quit`, `MouseButtonDown{x,y}`, `MouseButtonUp`, `MouseMotion{x,y,mousestate}` (left-button check), `KeyDown{keycode}` / `KeyUp` → single-key vec; window-px → grid-px scaling via `GRID_WIDTH/WINDOW_WIDTH` |
| `src/render.rs` | per-frame `Vec<u8>` pixel buffer (500×250×4), `texture.update(None, &pixels, 500*4)`, `canvas.copy(texture, None, None)` |
| `src/map.rs`, `src/sim.rs`, `src/world.rs`, `src/chunk.rs` | **nothing** — sim/world logic is SDL-free |

Key handling matches on `Keycode::to_string()` strings: `"1"` (cycle type), `"Left"/"Right"/"Up"/"Down"` (camera pan).

Facts worth keeping:

- `Cargo.toml` enables sdl2 features `ttf`, `image`, `mixer` — **none are used anywhere in src/**. They pull in 15 of the repo's 19 DLLs.
- `PixelFormatEnum::BGR888` in SDL2 is an alias of `SDL_PIXELFORMAT_XBGR8888` — **32 bits per pixel** (verified in sdl2-sys bindings). The 4-byte pixel buffer and `GRID_WIDTH*4` stride are therefore correct; there is no render bug to fix, only a naming trap to avoid repeating in SDL3.
- Sim, world, chunks, camera and tests are SDL-independent and unaffected by the migration.

## 2. DLL inventory and cleanup plan

Repo-root DLLs today (19): `SDL2.dll` plus `SDL2_image/_mixer/_ttf` and their dependencies
(`libFLAC-8, libfreetype-6, libjpeg-9, libmodplug-1, libmpg123-0, libogg-0, libopus-0,
libopusfile-0, libpng16-16, libtiff-5, libvorbis-0, libvorbisfile-3, libwebp-7, zlib1`), plus
`.lib` files for linking.

- **Phase A (safe, independent of SDL3):** drop the unused `ttf/image/mixer` features from
  `Cargo.toml`, rebuild, then delete the 14 image/mixer/ttf dependency DLLs and their `.lib`s.
  Only `SDL2.dll/.lib` remain. (Deletions are git removals — done as part of whatever commit the
  owner approves; no discarding of working-tree state before then.)
- **Phase B (cutover):** after the code migration, delete `SDL2.*` and ship a single `SDL3.dll`
  (or let the crate vendor/fetch it — see §3). Decide long-term whether DLLs stay tracked in git
  or become a documented fetch/build step; recommendation: not tracked.

## 3. Target: SDL3 via the `sdl3` crate

Recon 2026-12-29: crates.io `sdl3` latest **0.24.0** (repo `vhspace/sdl3-rs`, ~463k downloads,
"Bindings to SDL3"). At implementation time: re-check the latest version, whether the crate
bundles/downloads SDL3 binaries for Windows or needs a system SDL3, and read its docs — SDL3's API
is newer than any training data, so follow the crate docs, never memory.

API mapping (each row to be verified against the crate docs during the spike):

| SDL2 (current) | SDL3 (target) |
|---|---|
| `sdl2::init` / `video` / `window(...)` | `SDL_Init` (flags) / `SDL_CreateWindow` |
| `window.into_canvas().build()` (software canvas) | SDL3 renderer: `SDL_CreateRenderer` (or software path if crate exposes one) — verify |
| `create_texture(BGR888=XBGR8888, Streaming, w, h)` | `SDL_CreateTexture(renderer, format, access, w, h)` with the 32-bit XBGR/BGRX-equivalent format — pick the explicit 32-bit name; SDL3 does not repeat SDL2's "BGR888 is 32-bit" alias |
| `texture.update(None, &pixels, stride)` | `SDL_UpdateTexture` (same stride semantics) |
| `canvas.copy` + `canvas.present` | `SDL_RenderTexture`/`SDL_RenderCopy` + `SDL_RenderPresent` |
| `Event::Quit / MouseButtonDown / MouseButtonUp / MouseMotion / KeyDown / KeyUp` | SDL3 event queue with typed events (union/struct variants in the crate) — map 1:1 |
| left-button check on `MouseMotion` | SDL3 mouse state / motion event flags — verify |
| `Keycode::to_string()` string matching | match on SDL3 key constants directly (strictly better than strings; fixes the fragile `"1"`/arrow matching) |
| `set_draw_color/clear` (one-off initial black frame) | `SDL_SetRenderDrawColor` + `SDL_RenderClear` |

Unchanged: game loop shape, input→world mapping, render pixel layout, all sim/world/chunk code and tests.

## 4. Build-time plan (independent of SDL3)

- Rust on this PC moved to **1.101.0** today: the next build recompiles everything once. Expect
  that first build to be slow; it is not a regression.
- `[profile.release]`: try `codegen-units = 1` and `lto = "thin"`; measure build time vs runtime
  on this PC (quiet window needed for anything relied on — requested through the coordinator with
  the number of minutes; ordinary builds/tests run anytime within the 6-job cap).
- Dependencies: remove `itertools` (cargo already warns it is unused). Keep `num/num-derive/num-traits`
  for now (FromPrimitive is used); replacing it with hand-written impls is a later optional step.
- Measure clean-build times in a scratch `CARGO_TARGET_DIR` so the shared `target/` is not disturbed.

## 5. Phased plan

1. **Spike (gate):** minimal program using the `sdl3` crate on this PC: window + 500×250 streaming
   texture + update/present loop + one key/mouse event. Verify it builds and runs, confirm the DLL
   story (vendored vs system), measure clean build time. If the crate blocks on Windows, stop and
   report before any cutover work.
2. **Phase A cleanup** (can run parallel to the spike): drop unused features, remove 14 DLLs.
3. **Cutover:** migrate `main.rs` bootstrap, `event.rs`, `render.rs`; fix key matching to constants;
   pixel format set explicitly to the 32-bit equivalent.
4. **Verify:** `cargo build --release -j 6`, `cargo test --release -j 6` (8 tests lib + 8 bin),
   owner playtest of the window (the spike and cutover workers may open the window briefly with
   screenshots, then close it).
5. **Build tuning + report:** profile/dependency changes with measured before/after.

## 6. Risks and dependencies

- **Commit approval pending:** the migration touches `main.rs`, `event.rs`, `render.rs`,
  `Cargo.toml` — all carrying the owner's uncommitted chunked-world changes. The coordinator has
  asked the owner whether everything may be committed to a branch first (asked in both chats,
  unanswered as of 2026-12-29). Cutover work should start only after that answer, so workers have
  a stable base; Phase A feature removal and the spike can proceed meanwhile if kept in scratch.
- ** sdl3 crate maturity on Windows:** gated by the spike (§5.1).
- **API drift:** SDL3 is newer than training data; every mapping row above is "verify at
  implementation", per crate docs.
- **Parallel Blood track:** `blood/` is disjoint from these files; no coordination needed beyond
  not committing either line without the owner.

## 7. Open questions

1. Owner: approve committing all uncommitted changes (incl. untracked `src/chunk.rs`,
   `src/lib.rs`, `src/world.rs`, the two chunked-world docs, and optionally `automode.md` /
   `.claude/settings.json`) to a branch (suggested `wip/chunked-world`, no push)? — pending in both chats.
2. Owner: DLLs tracked in git long-term, or fetched/vendored by the build?
3. Coordinator: quiet-window minutes for build-time/speed measurements when needed.