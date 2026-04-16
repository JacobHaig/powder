# Design: Fire/Smoke Physics + Single-Thread Performance

**Date:** 2026-04-15
**Scope:** Phase 1 of 2 (Phase 2 = rayon multi-core parallelism)

## Goals

1. Remove all `unsafe` code
2. Single-thread performance wins (texture, memory, velocity)
3. Implement fire and smoke particle physics

---

## Section 1: Unsafe Removal + Struct Changes

### Unsafe removal

`static mut PARTICAL_TYPE_VALUE: u32` in `main.rs` becomes a plain local `u32` in `main()`. It is passed as a parameter to `circle_partical` and `partical_from_u32`. No atomics needed — only ever touched on the main thread.

### Partical struct

```rust
pub struct Partical {
    pub partical_type: ParticalType,
    pub velocity: Velocity,
    pub is_updated: bool,
    pub color: [u8; 3],    // was Vec<u8> — eliminates 125k heap allocations
    pub lifetime: u32,     // 0 = immortal; >0 decrements each tick until Air
}
```

`color_lookup` returns `[u8; 3]` instead of `Vec<u8>`.

Initial lifetimes (randomised within range):
- Fire: 100–300 ticks
- Smoke: 50–150 ticks
- All other types: 0 (immortal)

---

## Section 2: Render Optimization

Create the SDL2 texture once in `main()` and pass `&mut Texture` into `draw_texture` each frame instead of recreating it.

Change texture access from `Target` to `Streaming` — `Streaming` is designed for textures updated every frame via `update()`.

```rust
// main() — once at startup
let texture_creator = canvas.texture_creator();
let mut texture = texture_creator.create_texture(
    PixelFormatEnum::BGR888,
    TextureAccess::Streaming,
    GRID_WIDTH as u32,
    GRID_HEIGHT as u32,
).unwrap();

// signature change
pub fn draw_texture(canvas: &mut Canvas<Window>, texture: &mut Texture, grid: &Map)
```

---

## Section 3: Velocity Capping

Add a `MAX_VELOCITY: f32 = 10.0` constant. After applying gravity in `apply_force`, clamp both axes:

```rust
partical.velocity.vy = partical.velocity.vy.clamp(-MAX_VELOCITY, MAX_VELOCITY);
partical.velocity.vx = partical.velocity.vx.clamp(-MAX_VELOCITY, MAX_VELOCITY);
```

When a particle is fully blocked on all sides (the `(true, true)` match arm), zero out velocity entirely instead of just returning — prevents invisible speed buildup in settled particles.

---

## Section 4: Fire Physics

`simulate_fire(grid, x, y)` logic per tick:

1. **Lifetime decay** — decrement `lifetime`. If it reaches 0, set cell to `Air` and return.
2. **Spread** — for each of the 4 cardinal neighbors: if `Wood`, with probability 2%, convert to `Fire` (fresh random lifetime 100–300).
3. **Smoke production** — if the cell at `y + 1` (above, since y=0 is grid bottom) is `Air`, with probability 15%, place a `Smoke` particle there (random lifetime 50–150).
4. **Color flicker** — re-randomize color each tick (±20 on R and G channels, base `[226, 88, 34]`) for a visual flicker effect.

---

## Section 5: Smoke Physics

`simulate_smoke(grid, x, y)` logic per tick:

1. **Lifetime decay** — decrement `lifetime`. If it reaches 0, set cell to `Air` and return.
2. **Rise** — attempt to move into `y + 1` (above). If blocked, try `(x-1, y+1)` or `(x+1, y+1)` (random order). If all three are blocked, try `(x-1, y)` or `(x+1, y)` with 30% probability each.
3. **Color fade** — nudge each RGB channel 1 unit toward 255 (white) each tick so smoke visually fades as it ages.

---

## Out of Scope (Phase 2)

- Rayon multi-core parallelism
- Checkerboard or chunk-based parallel update strategy
- New particle types
