//! The procedural asteroid field: a large floating home rock ("Haven") with a
//! landing pad, craters, caves, ore and alien flora, surrounded by rocky,
//! icy, metallic and hollow crystal-geode asteroids and one frozen moonlet.
//!
//! Generation is a pure function of the seed and a chunk position, so it can
//! run on worker threads and every client produces the same world.

use crate::blocks::*;
use crate::chunk::{CHUNK, ChunkData, index};
use crate::noise::{Rng, fbm, hash3, perlin, unit};
use glam::{IVec3, Vec2, Vec3};

/// Height of the landing pad's deck on Haven.
pub const PAD_Y: i32 = 4;
const PAD_HALF: i32 = 6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RockKind {
    Rocky,
    Icy,
    Metallic,
    Geode,
}

#[derive(Clone, Debug)]
pub struct Rock {
    pub center: Vec3,
    pub radius: f32,
    pub kind: RockKind,
    pub seed: u32,
}

#[derive(Clone, Debug)]
struct Crater {
    at: Vec2,
    radius: f32,
}

/// Settings read from the scene's `voxel_world` component.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldSettings {
    pub seed: u32,
    /// Radius of the home rock, in blocks.
    pub haven_radius: f32,
    /// Number of asteroids around it.
    pub asteroids: u32,
    /// How far out the field reaches, in blocks.
    pub field_radius: f32,
}

impl Default for WorldSettings {
    fn default() -> Self {
        Self { seed: 1337, haven_radius: 56.0, asteroids: 64, field_radius: 240.0 }
    }
}

pub struct Generator {
    pub settings: WorldSettings,
    pub rocks: Vec<Rock>,
    craters: Vec<Crater>,
    haven_depth: f32,
}

impl Generator {
    pub fn new(settings: WorldSettings) -> Self {
        let seed = settings.seed;
        let r = settings.haven_radius;
        let mut rng = Rng::new(seed);
        let mut craters = Vec::new();
        for _ in 0..(r * 0.22) as usize {
            let angle = rng.range(0.0, std::f32::consts::TAU);
            let dist = rng.range(r * 0.25, r * 0.8);
            craters.push(Crater { at: Vec2::from_angle(angle) * dist, radius: rng.range(4.0, 10.0) });
        }
        let haven_depth = r * 0.75;
        let mut rocks: Vec<Rock> = Vec::new();
        let fits = |rocks: &[Rock], c: Vec3, rad: f32| {
            let haven = Vec3::new(c.x, c.y.clamp(-haven_depth, 16.0), c.z);
            (c.distance(Vec3::ZERO) > r * 1.25 + rad || (c.y - haven.y).abs() > rad + 8.0)
                && Vec2::new(c.x, c.z).length() > r * 1.15 + rad
                && rocks.iter().all(|o| o.center.distance(c) > o.radius * 1.3 + rad + 6.0)
        };
        // The frozen moonlet, always present.
        let moon_dir = Vec2::from_angle(rng.range(0.0, std::f32::consts::TAU));
        let moon = Vec3::new(moon_dir.x * r * 2.6, 28.0, moon_dir.y * r * 2.6);
        rocks.push(Rock { center: moon, radius: 22.0, kind: RockKind::Icy, seed: hash3(seed, 9, 9, 9) });
        // Stepping stones close to Haven, then the wider field.
        let mut tries = 0;
        while rocks.len() < settings.asteroids as usize + 1 && tries < settings.asteroids * 40 {
            tries += 1;
            let near = rocks.len() < 10;
            let (lo, hi) = if near { (r * 1.3, r * 1.9) } else { (r * 1.4, settings.field_radius.max(r * 1.6)) };
            let angle = rng.range(0.0, std::f32::consts::TAU);
            let dist = rng.range(lo, hi);
            let height = if near { rng.range(-12.0, 22.0) } else { rng.range(-60.0, 70.0) };
            let rad = if near { rng.range(4.0, 8.0) } else { rng.range(4.0, 15.0) };
            let c = Vec3::new(angle.cos() * dist, height, angle.sin() * dist);
            if !fits(&rocks, c, rad) {
                continue;
            }
            let kind = match rng.next_f32() {
                x if x < 0.48 => RockKind::Rocky,
                x if x < 0.68 => RockKind::Icy,
                x if x < 0.86 => RockKind::Metallic,
                _ => RockKind::Geode,
            };
            let kind = if kind == RockKind::Geode && rad < 7.0 { RockKind::Rocky } else { kind };
            rocks.push(Rock { center: c, radius: rad, kind, seed: hash3(seed, rocks.len() as i32, 1, 2) });
        }
        Self { settings, rocks, craters, haven_depth }
    }

    fn haven_min(&self) -> Vec3 {
        let r = self.settings.haven_radius * 1.3;
        Vec3::new(-r, -self.haven_depth - 8.0, -r)
    }
    fn haven_max(&self) -> Vec3 {
        let r = self.settings.haven_radius * 1.3;
        Vec3::new(r, 32.0, r)
    }

    /// Whether anything at all can be inside this chunk.
    pub fn may_contain(&self, chunk: IVec3) -> bool {
        let (lo, hi) = chunk_bounds(chunk);
        overlaps(lo, hi, self.haven_min(), self.haven_max())
            || self.rocks.iter().any(|rock| sphere_overlaps(lo, hi, rock.center, rock.radius * 1.35 + 1.0))
    }

    /// Chunk range that can hold blocks (for loading bounds).
    pub fn extent(&self) -> (IVec3, IVec3) {
        let mut lo = self.haven_min();
        let mut hi = self.haven_max();
        for rock in &self.rocks {
            lo = lo.min(rock.center - rock.radius * 1.4);
            hi = hi.max(rock.center + rock.radius * 1.4);
        }
        (to_chunk(lo), to_chunk(hi))
    }

    /// Haven's surface height at a column, before caves and structures.
    pub fn haven_surface(&self, x: f32, z: f32) -> f32 {
        let seed = self.settings.seed;
        let p = Vec3::new(x, 0.0, z);
        let mut h = 2.0 + fbm(seed ^ 0xa11, p * 0.018, 4) * 9.0 + fbm(seed ^ 0xb22, p * 0.07, 2) * 1.6;
        for crater in &self.craters {
            let d = Vec2::new(x, z).distance(crater.at) / crater.radius;
            if d < 1.0 {
                h -= (1.0 - d * d) * crater.radius * 0.45;
            } else if d < 1.45 {
                let t = (d - 1.0) / 0.45;
                h += (1.0 - t) * (t * 4.0).min(1.0) * crater.radius * 0.12;
            }
        }
        // Flat ground around the landing pad.
        let d = Vec2::new(x, z).length();
        let flat = ((d - 11.0) / 9.0).clamp(0.0, 1.0);
        let flat = flat * flat * (3.0 - 2.0 * flat);
        h * flat + PAD_Y as f32 * (1.0 - flat)
    }

    /// Haven's outline radius in a direction, and its underside at a column.
    fn haven_shape(&self, x: f32, z: f32) -> (f32, f32) {
        let seed = self.settings.seed;
        let r = self.settings.haven_radius;
        let dir = Vec2::new(x, z).normalize_or_zero();
        let edge = r * (1.0 + fbm(seed ^ 0xc33, Vec3::new(dir.x, dir.y, 0.0) * 1.7, 3) * 0.22);
        let d = (Vec2::new(x, z).length() / edge).min(1.0);
        let bottom = -self.haven_depth * (1.0 - d * d).powf(0.6)
            - fbm(seed ^ 0xd44, Vec3::new(x, 0.0, z) * 0.06, 3) * 6.0
            - 2.0;
        (edge, bottom)
    }

    pub fn generate(&self, chunk: IVec3) -> Option<Box<ChunkData>> {
        if !self.may_contain(chunk) {
            return None;
        }
        let mut data: Box<ChunkData> = Box::new([AIR; CHUNK * CHUNK * CHUNK]);
        let origin = chunk * CHUNK as i32;
        let (lo, hi) = chunk_bounds(chunk);
        let mut any = false;
        if overlaps(lo, hi, self.haven_min(), self.haven_max()) {
            any |= self.fill_haven(origin, &mut data);
        }
        for rock in &self.rocks {
            if sphere_overlaps(lo, hi, rock.center, rock.radius * 1.35 + 1.0) {
                any |= fill_rock(self.settings.seed, rock, origin, &mut data);
            }
        }
        any.then_some(data)
    }

    fn fill_haven(&self, origin: IVec3, data: &mut ChunkData) -> bool {
        let seed = self.settings.seed;
        let mut any = false;
        let core = Vec3::new(0.0, -self.haven_depth * 0.4, 0.0);
        for lz in 0..CHUNK as i32 {
            for lx in 0..CHUNK as i32 {
                let (x, z) = (origin.x + lx, origin.z + lz);
                let (fx, fz) = (x as f32 + 0.5, z as f32 + 0.5);
                let (edge, bottom) = self.haven_shape(fx, fz);
                let d = Vec2::new(fx, fz).length();
                if d >= edge {
                    continue;
                }
                // The rim slumps down so the island has a rounded shoulder.
                let rim = ((d / edge - 0.82) / 0.18).clamp(0.0, 1.0);
                let top = self.haven_surface(fx, fz) - rim * rim * 7.0;
                let top_i = top.floor() as i32;
                let mossy = fbm(seed ^ 0xe55, Vec3::new(fx, 0.0, fz) * 0.025, 2) > 0.18;
                for ly in 0..CHUNK as i32 {
                    let y = origin.y + ly;
                    let fy = y as f32 + 0.5;
                    if y > top_i || fy < bottom {
                        continue;
                    }
                    let p = Vec3::new(fx, fy, fz);
                    let depth = top_i - y;
                    // Spaghetti caves under the crust.
                    if depth > 3 && fy > bottom + 3.0 {
                        let a = perlin(seed ^ 0x1c1, p * 0.045);
                        let b = perlin(seed ^ 0x2c2, p * 0.045);
                        if a.abs() < 0.075 && b.abs() < 0.075 {
                            continue;
                        }
                    }
                    let block = if p.distance(core) < 7.0 + perlin(seed ^ 0x3c3, p * 0.2) * 2.0 {
                        MAGMA
                    } else if depth == 0 {
                        if mossy { MOSS } else { DUST }
                    } else if depth < 4 {
                        REGOLITH
                    } else {
                        ore(seed, p, BASALT, depth as f32 / 10.0)
                    };
                    data[index(lx as usize, ly as usize, lz as usize)] = block;
                    any = true;
                }
            }
        }
        // Column features (flora, crystals) may spill one block sideways, so
        // look one column past the chunk on each side.
        for z in origin.z - 2..origin.z + CHUNK as i32 + 2 {
            for x in origin.x - 2..origin.x + CHUNK as i32 + 2 {
                any |= self.haven_feature(x, z, origin, data);
            }
        }
        any |= self.outpost(origin, data);
        any
    }

    fn haven_feature(&self, x: i32, z: i32, origin: IVec3, data: &mut ChunkData) -> bool {
        let seed = self.settings.seed;
        let roll = unit(hash3(seed ^ 0xf00d, x, 0, z));
        if roll > 0.03 {
            return false;
        }
        let (fx, fz) = (x as f32 + 0.5, z as f32 + 0.5);
        let d = Vec2::new(fx, fz).length();
        if d < 14.0 {
            return false;
        }
        let (edge, _) = self.haven_shape(fx, fz);
        if d > edge * 0.8 {
            return false;
        }
        let top = self.haven_surface(fx, fz).floor() as i32;
        let mossy = fbm(seed ^ 0xe55, Vec3::new(fx, 0.0, fz) * 0.025, 2) > 0.18;
        let mut any = false;
        let mut put = |bx: i32, by: i32, bz: i32, block: Block, data: &mut ChunkData| {
            let l = IVec3::new(bx, by, bz) - origin;
            if l.min_element() >= 0 && l.max_element() < CHUNK as i32 {
                data[index(l.x as usize, l.y as usize, l.z as usize)] = block;
                any = true;
            }
        };
        let h = hash3(seed ^ 0xbeef, x, 1, z);
        if mossy && roll < 0.018 {
            // Spore stalk with a glowing cap.
            let height = 3 + (h % 4) as i32;
            for y in 1..=height {
                put(x, top + y, z, STALK, data);
            }
            let cap = top + height + 1;
            for dz in -1..=1 {
                for dx in -1..=1 {
                    put(x + dx, cap, z + dz, GLOWCAP, data);
                }
            }
            put(x, cap + 1, z, GLOWCAP, data);
        } else if !mossy && roll < 0.006 {
            // A cluster of void crystal.
            let height = 2 + (h % 3) as i32;
            for y in 1..=height {
                put(x, top + y, z, CRYSTAL, data);
            }
            put(x + 1, top + 1, z, CRYSTAL, data);
            put(x, top + 1, z - 1, CRYSTAL, data);
        }
        any
    }

    /// The landing pad, beacon mast and small habitat at the spawn point.
    fn outpost(&self, origin: IVec3, data: &mut ChunkData) -> bool {
        let lo = IVec3::new(-PAD_HALF - 1, PAD_Y - 2, -PAD_HALF - 1);
        let hi = IVec3::new(PAD_HALF + 14, PAD_Y + 12, PAD_HALF + 1);
        let clo = origin;
        let chi = origin + CHUNK as i32 - 1;
        if hi.cmplt(clo).any() || lo.cmpgt(chi).any() {
            return false;
        }
        let mut any = false;
        for z in lo.z.max(clo.z)..=hi.z.min(chi.z) {
            for y in lo.y.max(clo.y)..=hi.y.min(chi.y) {
                for x in lo.x.max(clo.x)..=hi.x.min(chi.x) {
                    if let Some(block) = outpost_block(x, y, z) {
                        let l = IVec3::new(x, y, z) - origin;
                        data[index(l.x as usize, l.y as usize, l.z as usize)] = block;
                        any = true;
                    }
                }
            }
        }
        any
    }

    /// Where the player starts: on the pad, facing the habitat.
    pub fn spawn_point(&self) -> Vec3 {
        Vec3::new(0.5, PAD_Y as f32 + 1.0, 3.5)
    }
}

fn outpost_block(x: i32, y: i32, z: i32) -> Option<Block> {
    let on_pad = x.abs() <= PAD_HALF && z.abs() <= PAD_HALF;
    if on_pad {
        if y == PAD_Y {
            let border = x.abs() == PAD_HALF || z.abs() == PAD_HALF;
            let stripe = (x == 0 || z == 0) && !border;
            return Some(if border || stripe { HULL_DARK } else { HULL });
        }
        if y == PAD_Y - 1 || y == PAD_Y - 2 {
            return Some(BASALT);
        }
        // Beacon mast on one corner, lamps on the others.
        if x == -PAD_HALF && z == -PAD_HALF && y > PAD_Y {
            return match y - PAD_Y {
                1..=7 => Some(HULL_DARK),
                8 => Some(LAMP),
                _ => None,
            };
        }
        let corner = x.abs() == PAD_HALF && z.abs() == PAD_HALF;
        if corner && y == PAD_Y + 1 {
            return Some(LAMP);
        }
        if y > PAD_Y && y <= PAD_Y + 10 {
            return Some(AIR);
        }
        return None;
    }
    // Habitat east of the pad: a hull box with a doorway, windows of lamp light.
    let (hx0, hx1, hz0, hz1) = (PAD_HALF + 3, PAD_HALF + 11, -4, 4);
    if (hx0..=hx1).contains(&x) && (hz0..=hz1).contains(&z) {
        let ry = y - PAD_Y;
        let wall = x == hx0 || x == hx1 || z == hz0 || z == hz1;
        let corner = (x == hx0 || x == hx1) && (z == hz0 || z == hz1);
        return match ry {
            -2 | -1 => Some(BASALT),
            0 => Some(HULL_DARK),
            1..=4 if corner => Some(HULL_DARK),
            1 | 2 if x == hx0 && z.abs() <= 1 => Some(AIR), // doorway
            2 if wall && (x + z).rem_euclid(3) == 0 => Some(LAMP), // windows
            1..=4 if wall => Some(HULL),
            1..=4 => Some(if ry == 4 && x == (hx0 + hx1) / 2 && z == 0 { LAMP } else { AIR }),
            5 => Some(if (x + z).rem_euclid(2) == 0 { HULL } else { HULL_DARK }),
            6 if x == hx1 - 1 && z == hz1 - 1 => Some(HULL_DARK),
            7 if x == hx1 - 1 && z == hz1 - 1 => Some(LAMP),
            6..=8 => Some(AIR),
            _ => None,
        };
    }
    // A path from the pad to the doorway.
    if (PAD_HALF + 1..PAD_HALF + 3).contains(&x) && z.abs() <= 1 {
        return match y - PAD_Y {
            0 => Some(HULL_DARK),
            -2 | -1 => Some(BASALT),
            1..=4 => Some(AIR),
            _ => None,
        };
    }
    None
}

/// Ore veins inside stone; `richness` raises the chance of rarer ores.
fn ore(seed: u32, p: Vec3, stone: Block, richness: f32) -> Block {
    let r = richness.clamp(0.0, 1.5);
    if perlin(seed ^ 0x0e1, p * 0.16) > 0.52 - r * 0.04 {
        IRON_ORE
    } else if perlin(seed ^ 0x0e2, p * 0.2) > 0.62 - r * 0.06 {
        COBALT_ORE
    } else if perlin(seed ^ 0x0e3, p * 0.22) > 0.68 - r * 0.07 {
        GOLD_ORE
    } else {
        stone
    }
}

fn fill_rock(seed: u32, rock: &Rock, origin: IVec3, data: &mut ChunkData) -> bool {
    let mut any = false;
    let s = rock.seed;
    for lz in 0..CHUNK {
        for ly in 0..CHUNK {
            for lx in 0..CHUNK {
                let p = (origin + IVec3::new(lx as i32, ly as i32, lz as i32)).as_vec3() + 0.5;
                let offset = p - rock.center;
                let dist = offset.length();
                if dist > rock.radius * 1.35 {
                    continue;
                }
                let dir = offset / dist.max(1e-4);
                let surface = rock.radius * (1.0 + fbm(s, dir * 1.8, 3) * 0.3 + perlin(s ^ 7, p * 0.2) * 0.06);
                if dist > surface {
                    continue;
                }
                let depth = surface - dist;
                let block = match rock.kind {
                    RockKind::Rocky => {
                        if depth < 1.0 {
                            DUST
                        } else if depth < 3.0 {
                            REGOLITH
                        } else if dist < rock.radius * 0.22 && rock.radius > 9.0 {
                            MAGMA
                        } else {
                            ore(seed, p, BASALT, 0.6)
                        }
                    }
                    RockKind::Icy => {
                        if depth < 1.0 {
                            FROST
                        } else if perlin(s ^ 3, p * 0.18) > 0.58 {
                            CRYSTAL
                        } else if perlin(s ^ 4, p * 0.1) > 0.35 {
                            REGOLITH
                        } else {
                            ICE
                        }
                    }
                    RockKind::Metallic => {
                        if depth < 1.0 {
                            REGOLITH
                        } else {
                            match ore(seed ^ s, p, IRON_ORE, 1.5) {
                                IRON_ORE if perlin(s ^ 5, p * 0.25) > 0.15 => BASALT,
                                b => b,
                            }
                        }
                    }
                    RockKind::Geode => {
                        if depth < 2.5 {
                            if depth < 1.0 { REGOLITH } else { BASALT }
                        } else if depth < 3.6 {
                            CRYSTAL
                        } else if depth < 4.4 && perlin(s ^ 6, p * 0.5) > 0.2 {
                            // Crystal spikes reaching into the hollow.
                            CRYSTAL
                        } else {
                            AIR
                        }
                    }
                };
                if block != AIR {
                    data[index(lx, ly, lz)] = block;
                    any = true;
                }
            }
        }
    }
    any
}

pub fn to_chunk(p: Vec3) -> IVec3 {
    (p / CHUNK as f32).floor().as_ivec3()
}

fn chunk_bounds(chunk: IVec3) -> (Vec3, Vec3) {
    let lo = (chunk * CHUNK as i32).as_vec3();
    (lo, lo + CHUNK as f32)
}

fn overlaps(alo: Vec3, ahi: Vec3, blo: Vec3, bhi: Vec3) -> bool {
    alo.cmple(bhi).all() && blo.cmple(ahi).all()
}

fn sphere_overlaps(lo: Vec3, hi: Vec3, center: Vec3, radius: f32) -> bool {
    center.clamp(lo, hi).distance_squared(center) <= radius * radius
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_world() {
        let a = Generator::new(WorldSettings::default());
        let b = Generator::new(WorldSettings::default());
        assert_eq!(a.rocks.len(), b.rocks.len());
        let c = IVec3::new(0, 0, 0);
        assert_eq!(a.generate(c).map(|d| d.to_vec()), b.generate(c).map(|d| d.to_vec()));
    }

    #[test]
    fn haven_has_a_landing_pad_and_empty_space_is_empty() {
        let g = Generator::new(WorldSettings::default());
        let chunk = g.generate(IVec3::new(0, 0, 0)).expect("spawn chunk has blocks");
        assert_eq!(chunk[index(0, PAD_Y as usize, 0)], HULL_DARK);
        assert_eq!(chunk[index(2, PAD_Y as usize, 2)], HULL);
        assert_eq!(chunk[index(2, PAD_Y as usize + 1, 2)], AIR);
        assert!(g.generate(IVec3::new(0, 40, 0)).is_none());
        assert!(g.rocks.len() > 20, "asteroid field is populated: {}", g.rocks.len());
    }
}
