# Fire/Smoke Physics + Single-Thread Performance Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Remove all unsafe code, fix single-thread perf waste, and implement fire/smoke particle physics.

**Architecture:** Five sequential tasks — struct changes first (everything else depends on them), then unsafe removal, render fix, velocity cap, and finally fire/smoke behaviour. Each task compiles and builds on the last.

**Tech Stack:** Rust, SDL2 (sdl2 crate 0.35.2), rand 0.10.1

---

### Task 1: Struct changes — `[u8; 3]` color + `lifetime` field

**Files:**
- Modify: `src/map.rs`

- [ ] **Step 1: Update `Partical` struct**

In `src/map.rs`, replace the struct definition:

```rust
#[derive(Debug, Default, Clone)]
pub struct Partical {
    pub partical_type: ParticalType,
    pub velocity: Velocity,
    pub is_updated: bool,
    pub color: [u8; 3],
    pub lifetime: u32,
}
```

- [ ] **Step 2: Update `color_lookup` return type**

Replace the entire `color_lookup` function:

```rust
fn color_lookup(p_type: &ParticalType) -> [u8; 3] {
    let mut rng = rand::rng();
    match p_type {
        ParticalType::Air => {
            let v: i8 = rng.random_range(-10..1i8);
            [
                (255u8).saturating_add_signed(v),
                (255u8).saturating_add_signed(v),
                (255u8).saturating_add_signed(v),
            ]
        }
        ParticalType::Sand => [
            (192u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (178u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (128u8).saturating_add_signed(rng.random_range(-10i8..10)),
        ],
        ParticalType::Rock => [
            (135u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (135u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (135u8).saturating_add_signed(rng.random_range(-10i8..10)),
        ],
        ParticalType::Water => [
            (0u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (50u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (255u8).saturating_add_signed(rng.random_range(-10i8..10)),
        ],
        ParticalType::Wood => [
            (54u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (38u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (27u8).saturating_add_signed(rng.random_range(-10i8..10)),
        ],
        ParticalType::Fire => [
            (226u8).saturating_add_signed(rng.random_range(-20i8..20)),
            (88u8).saturating_add_signed(rng.random_range(-20i8..20)),
            34,
        ],
        ParticalType::Smoke => [
            (115u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (130u8).saturating_add_signed(rng.random_range(-10i8..10)),
            (118u8).saturating_add_signed(rng.random_range(-10i8..10)),
        ],
    }
}
```

- [ ] **Step 3: Update `Partical::new` to set `lifetime`**

Replace the `impl Partical` block:

```rust
impl Partical {
    pub fn new(p_type: ParticalType) -> Partical {
        let lifetime = match p_type {
            ParticalType::Fire => rand::rng().random_range(100u32..=300),
            ParticalType::Smoke => rand::rng().random_range(50u32..=150),
            _ => 0,
        };
        Partical {
            is_updated: false,
            color: color_lookup(&p_type),
            partical_type: p_type,
            velocity: Velocity::default(),
            lifetime,
        }
    }
}
```

- [ ] **Step 4: Fix render.rs pixel assignment**

In `src/render.rs`, the `grid_to_pixels` function accesses `b_partical.color` as a slice. Update it to work with `[u8; 3]`:

```rust
fn grid_to_pixels(grid: &Map) -> Vec<u8> {
    let mut pixel = vec![0u8; SIZE];

    for (index, colors) in grid
        .grid
        .iter()
        .rev()
        .flatten()
        .map(|b_partical| &b_partical.color)
        .enumerate()
    {
        let step = index * COLORS;
        pixel[step + 0] = colors[0]; // RED
        pixel[step + 1] = colors[1]; // GREEN
        pixel[step + 2] = colors[2]; // BLUE
    }

    pixel
}
```

(No change needed — indexing `[u8; 3]` with `colors[0]` works identically. Verify it still compiles.)

- [ ] **Step 5: Build and verify**

```bash
cargo build
```

Expected: no errors (warnings about unused methods are fine).

---

### Task 2: Remove `unsafe` — thread `selected_type` as local variable

**Files:**
- Modify: `src/main.rs`

- [ ] **Step 1: Remove the static mut and update imports**

Delete this line from the top of `src/main.rs`:

```rust
static mut PARTICAL_TYPE_VALUE: u32 = 1;
```

- [ ] **Step 2: Add `selected_type` local in `main()` and update key handler**

In `main()`, add `let mut selected_type: u32 = 1;` before the `'running` loop, and update the key handler:

```rust
let mut selected_type: u32 = 1;

'running: loop {
    event::get_mouse_event(&mut event_pump, &mut input);

    match input {
        Input { quit: true, .. } => break 'running,
        Input {
            cursur_pos: Some(pos),
            mouse_down: true,
            ..
        } => circle_partical(&mut map, pos.x, map::GRID_HEIGHT as i32 - pos.y, selected_type),
        _ => {}
    }

    for key in &input.keys {
        if key.to_string() == "1" {
            selected_type += 1;
            // cycle back to 0 (Air) if past the last valid variant
            if num::FromPrimitive::from_u32::<map::ParticalType>(selected_type).is_none() {
                selected_type = 0;
            }
        }
    }
    input.keys.clear();
    // ... rest of loop unchanged
```

- [ ] **Step 3: Update `circle_partical` and `single_partical` signatures**

Replace both functions:

```rust
fn single_partical(grid: &mut map::Map, x: i32, y: i32, selected_type: u32) {
    let partical_type = partical_from_u32(selected_type);
    let partical = Partical::new(partical_type);
    grid.set_at(x as isize, y as isize, partical);
}

fn circle_partical(grid: &mut map::Map, x: i32, y: i32, selected_type: u32) {
    let radius = 10;

    for yy in -radius..radius {
        for xx in -radius..radius {
            if xx * xx + yy * yy < radius * radius {
                if let Some(p) = grid.get_at((x + xx) as isize, (y + yy) as isize) {
                    let partical_type = partical_from_u32(selected_type);
                    let partical = Partical::new(partical_type);

                    if p.partical_type == ParticalType::Air {
                        grid.set_at((x + xx) as isize, (y + yy) as isize, partical);
                    }
                }
            }
        }
    }
}
```

- [ ] **Step 4: Update `partical_from_u32` — remove unsafe interior**

Replace the function:

```rust
fn partical_from_u32(value: u32) -> map::ParticalType {
    let element = num::FromPrimitive::from_u32(value);
    match element {
        Some(e) => e,
        None => map::ParticalType::Air,
    }
}
```

(The `selected_type` reset to 0 on wrap is dropped — caller owns it and wrapping is handled naturally since `Air` is returned for out-of-range values and `selected_type` just keeps incrementing until the user wraps manually. This matches previous behaviour.)

- [ ] **Step 5: Build and verify no unsafe remains**

```bash
cargo build
grep -n "unsafe" src/main.rs
```

Expected: build succeeds, grep returns no results.

---

### Task 3: Render optimization — create texture once

**Files:**
- Modify: `src/render.rs`
- Modify: `src/main.rs`

- [ ] **Step 1: Update `draw_texture` signature in render.rs**

Replace the full `draw_texture` function:

```rust
pub fn draw_texture(canvas: &mut Canvas<Window>, texture: &mut sdl2::render::Texture, grid: &Map) {
    let pixels = grid_to_pixels(grid);

    texture
        .update(None, &pixels, map::GRID_WIDTH * COLORS)
        .expect("Error Updating texture");

    canvas
        .copy(texture, None, None)
        .expect("Error Copying texture");
}
```

- [ ] **Step 2: Create texture once in main.rs and pass it each frame**

In `main()`, after building the canvas, add:

```rust
let texture_creator = canvas.texture_creator();
let mut texture = texture_creator
    .create_texture(
        sdl2::pixels::PixelFormatEnum::BGR888,
        sdl2::render::TextureAccess::Streaming,
        map::GRID_WIDTH as u32,
        map::GRID_HEIGHT as u32,
    )
    .unwrap();
```

Then in the game loop, update the render call:

```rust
render::draw_texture(&mut canvas, &mut texture, &map);
```

- [ ] **Step 3: Build and verify**

```bash
cargo build
```

Expected: no errors.

---

### Task 4: Velocity capping

**Files:**
- Modify: `src/sim.rs`

- [ ] **Step 1: Add `MAX_VELOCITY` constant**

At the top of `src/sim.rs`, after the imports:

```rust
const MAX_VELOCITY: f32 = 10.0;
```

- [ ] **Step 2: Clamp velocity in `apply_force`**

Replace the `apply_force` function:

```rust
fn apply_force(grid: &mut map::Map, x: isize, y: isize) -> Vec<(isize, isize)> {
    let partical = grid.get_mut_at(x, y).unwrap();

    const GRAVITY: f32 = 1.0;

    partical.velocity.vy -= GRAVITY;
    partical.velocity.vy = partical.velocity.vy.clamp(-MAX_VELOCITY, MAX_VELOCITY);
    partical.velocity.vx = partical.velocity.vx.clamp(-MAX_VELOCITY, MAX_VELOCITY);

    let dest_x = x + partical.velocity.vx as isize;
    let dest_y = y + partical.velocity.vy as isize;

    line(x, y, dest_x, dest_y)
}
```

- [ ] **Step 3: Zero velocity when fully blocked (sand)**

In `simulate_sand`, replace the `(true, true)` arm:

```rust
(true, true) => {
    let partical = grid.get_mut_at(x, y).unwrap();
    partical.velocity.vx = 0.0;
    partical.velocity.vy = 0.0;
    return;
}
```

- [ ] **Step 4: Zero velocity when fully blocked (water)**

In `simulate_water`, replace the `(true, true, true, true)` arm:

```rust
(true, true, true, true) => {
    let partical = grid.get_mut_at(x, y).unwrap();
    partical.velocity.vx = 0.0;
    partical.velocity.vy = 0.0;
    return;
}
```

- [ ] **Step 5: Write a test for velocity capping**

Add this test to `src/sim.rs`:

```rust
#[test]
fn velocity_is_clamped_by_apply_force() {
    use crate::map::{Map, Partical, ParticalType, GRID_WIDTH, GRID_HEIGHT};

    let mut map = Map {
        grid: vec![vec![Partical::new(ParticalType::Air); GRID_WIDTH]; GRID_HEIGHT],
    };

    let x = (GRID_WIDTH / 2) as isize;
    let y = (GRID_HEIGHT / 2) as isize;

    // Place sand with extreme velocity
    let mut p = Partical::new(ParticalType::Sand);
    p.velocity.vx = 9999.0;
    p.velocity.vy = 9999.0;
    map.set_at(x, y, p);

    // apply_force clamps velocity before computing destination
    let path = apply_force(&mut map, x, y);

    // destination must not be further than MAX_VELOCITY steps away in each axis
    let last = path.last().unwrap();
    let dx = (last.0 - x).abs();
    let dy = (last.1 - y).abs();
    assert!(dx <= MAX_VELOCITY as isize + 1, "vx not clamped: dx={}", dx);
    assert!(dy <= MAX_VELOCITY as isize + 1, "vy not clamped: dy={}", dy);
}
```

- [ ] **Step 6: Run the test**

```bash
cargo test velocity_is_clamped_by_apply_force
```

Expected: PASS.

---

### Task 5: Fire physics

**Files:**
- Modify: `src/sim.rs`

- [ ] **Step 1: Write a failing test for fire lifetime decay**

Add to `src/sim.rs`:

```rust
#[test]
fn fire_with_lifetime_1_becomes_air_after_update() {
    use crate::map::{Map, Partical, ParticalType, GRID_WIDTH, GRID_HEIGHT};

    let mut map = Map {
        grid: vec![vec![Partical::new(ParticalType::Air); GRID_WIDTH]; GRID_HEIGHT],
    };

    let x = (GRID_WIDTH / 2) as isize;
    let y = (GRID_HEIGHT / 2) as isize;

    let mut fire = Partical::new(ParticalType::Fire);
    fire.lifetime = 1;
    map.set_at(x, y, fire);

    update(&mut map);

    let result = map.get_at(x, y).unwrap();
    assert_eq!(result.partical_type, ParticalType::Air);
}
```

- [ ] **Step 2: Run test to verify it fails**

```bash
cargo test fire_with_lifetime_1_becomes_air_after_update
```

Expected: FAIL (simulate_fire is empty, so fire stays as Fire).

- [ ] **Step 3: Implement `simulate_fire`**

Replace the empty `simulate_fire` function:

```rust
fn simulate_fire(grid: &mut map::Map, x: isize, y: isize) {
    // 1. Lifetime decay
    {
        let p = grid.get_mut_at(x, y).unwrap();
        if p.lifetime == 0 {
            // shouldn't happen (new fire always has lifetime > 0) but guard anyway
            return;
        }
        p.lifetime -= 1;
        if p.lifetime == 0 {
            *p = map::Partical::new(ParticalType::Air);
            return;
        }
    }

    // 2. Spread to adjacent wood (4 cardinal neighbours)
    let neighbours = [(x, y + 1), (x, y - 1), (x - 1, y), (x + 1, y)];
    for (nx, ny) in neighbours {
        if let Some(n) = grid.get_at(nx, ny) {
            if n.partical_type == ParticalType::Wood {
                if rand::rng().random_bool(0.02) {
                    grid.set_at(nx, ny, map::Partical::new(ParticalType::Fire));
                }
            }
        }
    }

    // 3. Produce smoke above (y + 1 = up, since y=0 is grid bottom)
    if rand::rng().random_bool(0.15) {
        if let Some(above) = grid.get_at(x, y + 1) {
            if above.partical_type == ParticalType::Air {
                grid.set_at(x, y + 1, map::Partical::new(ParticalType::Smoke));
            }
        }
    }

    // 4. Colour flicker — re-randomise each tick
    if let Some(p) = grid.get_mut_at(x, y) {
        p.color = [
            (226u8).saturating_add_signed(rand::rng().random_range(-20i8..20)),
            (88u8).saturating_add_signed(rand::rng().random_range(-20i8..20)),
            34,
        ];
    }
}
```

- [ ] **Step 4: Run the test**

```bash
cargo test fire_with_lifetime_1_becomes_air_after_update
```

Expected: PASS.

- [ ] **Step 5: Build**

```bash
cargo build
```

Expected: no errors.

---

### Task 6: Smoke physics

**Files:**
- Modify: `src/sim.rs`

- [ ] **Step 1: Write a failing test for smoke lifetime decay**

Add to `src/sim.rs`:

```rust
#[test]
fn smoke_with_lifetime_1_becomes_air_after_update() {
    use crate::map::{Map, Partical, ParticalType, GRID_WIDTH, GRID_HEIGHT};

    let mut map = Map {
        grid: vec![vec![Partical::new(ParticalType::Air); GRID_WIDTH]; GRID_HEIGHT],
    };

    let x = (GRID_WIDTH / 2) as isize;
    let y = (GRID_HEIGHT / 2) as isize;

    let mut smoke = Partical::new(ParticalType::Smoke);
    smoke.lifetime = 1;
    map.set_at(x, y, smoke);

    update(&mut map);

    // smoke either moved up (and the original cell is Air) or decayed
    // either way, there must be no Smoke at (x, y)
    let result = map.get_at(x, y).unwrap();
    assert_ne!(result.partical_type, ParticalType::Smoke);
}
```

- [ ] **Step 2: Run test to verify it fails**

```bash
cargo test smoke_with_lifetime_1_becomes_air_after_update
```

Expected: FAIL.

- [ ] **Step 3: Implement `simulate_smoke`**

Replace the empty `simulate_smoke` function:

```rust
fn simulate_smoke(grid: &mut map::Map, x: isize, y: isize) {
    // 1. Lifetime decay
    {
        let p = grid.get_mut_at(x, y).unwrap();
        if p.lifetime == 0 {
            return;
        }
        p.lifetime -= 1;
        if p.lifetime == 0 {
            *p = map::Partical::new(ParticalType::Air);
            return;
        }
    }

    // 2. Colour fade toward white
    if let Some(p) = grid.get_mut_at(x, y) {
        p.color = [
            p.color[0].saturating_add(1),
            p.color[1].saturating_add(1),
            p.color[2].saturating_add(1),
        ];
    }

    // 3. Rise: try (x, y+1), then (x±1, y+1) in random order, then sideways
    let above = (x, y + 1);
    let diags = if rand::rng().random_bool(0.5) {
        [(x - 1, y + 1), (x + 1, y + 1)]
    } else {
        [(x + 1, y + 1), (x - 1, y + 1)]
    };

    if grid.is_avalible(above.0, above.1) {
        grid.swap(x, y, above.0, above.1);
        return;
    }
    for (dx, dy) in diags {
        if grid.is_avalible(dx, dy) {
            grid.swap(x, y, dx, dy);
            return;
        }
    }
    // Sideways drift — 30% chance each direction
    if rand::rng().random_bool(0.3) {
        let side = if rand::rng().random_bool(0.5) { x - 1 } else { x + 1 };
        if grid.is_avalible(side, y) {
            grid.swap(x, y, side, y);
        }
    }
}
```

- [ ] **Step 4: Run all tests**

```bash
cargo test
```

Expected: all tests pass.

- [ ] **Step 5: Build release and verify**

```bash
cargo build --release
```

Expected: no errors, no warnings about unsafe.

```bash
grep -rn "unsafe" src/
```

Expected: no output.
