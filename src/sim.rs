use rand::RngExt;

use crate::map::{self, ParticalType};

const MAX_VELOCITY: f32 = 10.0;

// Bresenham's line algorithm - only integer arithmetic
fn line(x0: isize, y0: isize, x1: isize, y1: isize) -> Vec<(isize, isize)> {
    let mut result = Vec::with_capacity(16);

    let dx = (x1 - x0).abs();
    let dy = (y1 - y0).abs();

    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };

    let mut x = x0;
    let mut y = y0;
    let mut err = dx - dy;

    while x != x1 || y != y1 {
        result.push((x, y));
        let e2 = 2 * err;

        if e2 > -dy {
            err -= dy;
            x += sx;
        }

        if e2 < dx {
            err += dx;
            y += sy;
        }
    }

    result.push((x1, y1));
    result
}

// Takes the grid and a position then returns a list of points that
// that partical will travel if not interrupted.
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

fn simulate_sand(grid: &mut map::Map, x: isize, y: isize) {
    let is_occupied_down = !grid.is_avalible(x, y - 1);
    let is_occupied_down_left = !grid.is_avalible(x - 1, y - 1);
    let is_occupied_down_right = !grid.is_avalible(x + 1, y - 1);

    // dbg!(is_grounded, is_occupied_left, is_occupied_right);

    let partical = grid.get_mut_at(x, y).unwrap();

    if is_occupied_down {
        partical.velocity.vy = 0.0;

        match (is_occupied_down_left, is_occupied_down_right) {
            (true, false) => {
                partical.velocity.vx += 1.0 * rand::rng().random_range(1..=3) as f32;
            }
            (false, true) => {
                partical.velocity.vx += -1.0 * rand::rng().random_range(1..=3) as f32;
            }
            (false, false) => {
                if rand::rng().random_bool(0.5) {
                    partical.velocity.vx += 1.0;
                } else {
                    partical.velocity.vx += -1.0;
                }
            }
            (true, true) => {
                partical.velocity.vx = 0.0;
                partical.velocity.vy = 0.0;
                return;
            }
        };
    }

    for window in apply_force(grid, x, y).windows(2) {
        let (x1, y1) = (window[0].0, window[0].1);
        let (x2, y2) = (window[1].0, window[1].1);

        if let Some(p1) = grid.get_at(x1, y1) {
            if p1.partical_type != ParticalType::Sand {
                continue;
            }
        } else {
            continue;
        }

        if let Some(p2) = grid.get_at(x2, y2) {
            if p2.partical_type != ParticalType::Air {
                continue;
            }
        } else {
            continue;
        }

        if grid.swap_checked(x1, y1, x2, y2).is_some() {
            // successfull swap and continue to next swap test
            continue;
        } else {
            return;
        };
    }
}

fn simulate_water(grid: &mut map::Map, x: isize, y: isize) {
    let is_occupied_down = !grid.is_avalible(x, y - 1);
    let is_occupied_down_left = !grid.is_avalible(x - 1, y - 1);
    let is_occupied_down_right = !grid.is_avalible(x + 1, y - 1);

    let is_occupied_left = !grid.is_avalible(x - 1, y);
    let is_occupied_right = !grid.is_avalible(x + 1, y);

    // dbg!(is_grounded, is_occupied_left, is_occupied_right);

    let partical = grid.get_mut_at(x, y).unwrap();

    if is_occupied_down {
        partical.velocity.vy = 0.0;

        match (
            is_occupied_left,
            is_occupied_down_left,
            is_occupied_down_right,
            is_occupied_right,
        ) {
            (false, true, true, false) => {
                if partical.velocity.vx == 0.0 {

                    if rand::rng().random_bool(0.5) {
                        partical.velocity.vx += 1.0;
                    } else {
                        partical.velocity.vx += -1.0;
                    }
                }  
            }

            (false, true, true, true) => {
                partical.velocity.vx += -1.0 * rand::rng().random_range(1..=2) as f32;
            }
            (true, true, true, false) => {
                partical.velocity.vx += 1.0 * rand::rng().random_range(1..=2) as f32;
            }

            (_, false, false, _) => {
                if rand::rng().random_bool(0.5) {
                    partical.velocity.vx += 1.0;
                } else {
                    partical.velocity.vx += -1.0;
                }
            }
            (_, true, false, _) => {
                partical.velocity.vx = 1.0 * rand::rng().random_range(1..=2) as f32;
            }
            (_, false, true, _) => {
                partical.velocity.vx = -1.0 * rand::rng().random_range(1..=2) as f32;
            }


            (true, true, true, true) => {
                partical.velocity.vx = 0.0;
                partical.velocity.vy = 0.0;
                return;
            }
        };
    }

    for window in apply_force(grid, x, y).windows(2) {
        let (x1, y1) = (window[0].0, window[0].1);
        let (x2, y2) = (window[1].0, window[1].1);

        if let Some(p1) = grid.get_at(x1, y1) {
            if p1.partical_type != ParticalType::Water {
                continue;
            }
        } else {
            continue;
        }

        if let Some(p2) = grid.get_at(x2, y2) {
            if p2.partical_type != ParticalType::Air {
                continue;
            }
        } else {
            continue;
        }

        if grid.swap_checked(x1, y1, x2, y2).is_some() {
            // successfull swap and continue to next swap test
            continue;
        } else {
            return;
        };
    }
}

fn simulate_smoke(grid: &mut map::Map, x: isize, y: isize) {
    // 1. Lifetime decay
    {
        let p = grid.get_mut_at(x, y).unwrap();
        if p.lifetime == 0 {
            *p = map::Partical::new(ParticalType::Air);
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
        grid.swap_checked(x, y, above.0, above.1);
        return;
    }
    for (dx, dy) in diags {
        if grid.is_avalible(dx, dy) {
            grid.swap_checked(x, y, dx, dy);
            return;
        }
    }
    // Sideways drift — 30% chance each direction
    if rand::rng().random_bool(0.3) {
        let side = if rand::rng().random_bool(0.5) { x - 1 } else { x + 1 };
        if grid.is_avalible(side, y) {
            grid.swap_checked(x, y, side, y);
        }
    }
}

fn simulate_fire(grid: &mut map::Map, x: isize, y: isize) {
    // 1. Lifetime decay
    {
        let p = grid.get_mut_at(x, y).unwrap();
        if p.lifetime == 0 {
            *p = map::Partical::new(ParticalType::Air);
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
        let is_wood = grid.get_at(nx, ny)
            .map(|n| n.partical_type == ParticalType::Wood)
            .unwrap_or(false);
        if is_wood && rand::rng().random_bool(0.02) {
            grid.set_at(nx, ny, map::Partical::new(ParticalType::Fire));
        }
    }

    // 3. Produce smoke above (y + 1 = up, since y=0 is grid bottom)
    let above_is_air = grid.get_at(x, y + 1)
        .map(|a| a.partical_type == ParticalType::Air)
        .unwrap_or(false);
    if above_is_air && rand::rng().random_bool(0.15) {
        let mut smoke = map::Partical::new(ParticalType::Smoke);
        smoke.is_updated = true;
        grid.set_at(x, y + 1, smoke);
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

pub fn get_neighbors(width: isize, height: isize, include_center: bool) -> Vec<(isize, isize)> {
    let size = height * width - include_center as isize;
    let mut neighbors: Vec<(isize, isize)> = Vec::with_capacity(size as usize);

    for x in -width..=width {
        for y in -height..=height {
            if x == y {
                continue;
            }
            neighbors.push((x, y));
        }
    }
    neighbors
}

pub fn update(grid: &mut map::Map) {
    // grid.grid.iter().rev().flatten()
    for y in 0..map::GRID_HEIGHT {
        for x in 0..map::GRID_WIDTH {
            if let Some(partical) = grid.get_mut_at(x as isize, y as isize) {
                if partical.is_updated {
                    continue;
                }

                partical.is_updated = true;

                match partical.partical_type {
                    map::ParticalType::Air => {}
                    map::ParticalType::Sand => simulate_sand(grid, x as isize, y as isize),
                    map::ParticalType::Rock => {}
                    map::ParticalType::Water => simulate_water(grid, x as isize, y as isize),
                    map::ParticalType::Wood => {}
                    map::ParticalType::Fire => simulate_fire(grid, x as isize, y as isize),
                    map::ParticalType::Smoke => simulate_smoke(grid, x as isize, y as isize),
                };
            }
        }
    }

    for p in grid.grid.iter_mut().flatten() {
        p.is_updated = false;
    }
}

// fn bi_directional_range(range: std::ops::Range<isize>) -> impl Iterator<Item = isize> {

//     let step = if range.start > range.end { -1 } else { 1 };
//     (0..=(range.end - range.start).abs() as usize)
//         .map(move |i| range.start + (i as isize) * step)
// }

trait BiDirectionalRange {
    fn bi_directional_range(self) -> Box<dyn Iterator<Item = isize>>;
}

impl BiDirectionalRange for std::ops::Range<isize> {
    fn bi_directional_range(self) -> Box<dyn Iterator<Item = isize>> {
        let step = if self.start > self.end { -1 } else { 1 };
        Box::new(
            (0..=(self.end - self.start).unsigned_abs())
                .map(move |i| self.start + (i as isize) * step),
        )
    }
}

#[test]
fn bi_directional_range_test() {
    let test: Vec<isize> = (10..5).bi_directional_range().collect();
    let exp = [10, 9, 8, 7, 6, 5];
    assert_eq!(test, exp);

    let test: Vec<isize> = (10..5).collect();
    let exp = [];
    assert_eq!(test, exp);
}

#[test]
fn line_test_vertical_down() {
    let test = line(0, 1, 0, -5);
    let exp = vec![(0, 1), (0, 0), (0, -1), (0, -2), (0, -3), (0, -4), (0, -5)];
    assert_eq!(test, exp);
}
#[test]
fn line_test_vertical_up() {
    let test = line(0, -1, 0, 3);
    let exp = vec![(0, -1), (0, 0), (0, 1), (0, 2), (0, 3)];
    assert_eq!(test, exp);
}
#[test]
fn line_test_right_up() {
    let test = line(0, -1, 2, 3);
    let exp = vec![(0, -1), (0, 0), (1, 1), (1, 2), (2, 3)];
    assert_eq!(test, exp);
}

#[test]
fn line_test_left_down() {
    let test = line(0, -1, -5, -3);
    let exp = vec![(0, -1), (-1, -1), (-2, -2), (-3, -2), (-4, -3), (-5, -3)];
    assert_eq!(test, exp);
}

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

    // lifetime hit 0 → converted to Air before movement code runs
    let result = map.get_at(x, y).unwrap();
    assert_eq!(result.partical_type, ParticalType::Air);
}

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
    assert!(dx <= MAX_VELOCITY as isize, "vx not clamped: dx={}", dx);
    assert!(dy <= MAX_VELOCITY as isize, "vy not clamped: dy={}", dy);
}
