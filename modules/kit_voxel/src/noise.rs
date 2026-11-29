//! Deterministic hashing and gradient noise. Everything is a pure function of
//! the world seed, so any client can regenerate the same world ("seed + diff").

use glam::Vec3;

/// 32-bit integer hash (lowbias32).
#[inline]
pub fn hash32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[inline]
pub fn hash3(seed: u32, x: i32, y: i32, z: i32) -> u32 {
    let h = hash32(seed ^ (x as u32).wrapping_mul(0x8da6_b343));
    let h = hash32(h ^ (y as u32).wrapping_mul(0xd816_3841));
    hash32(h ^ (z as u32).wrapping_mul(0xcb1a_b31f))
}

/// Uniform float in [0, 1) from a hash.
#[inline]
pub fn unit(h: u32) -> f32 {
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// A small seeded random stream (for laying out the asteroid field).
pub struct Rng(u32);

impl Rng {
    pub fn new(seed: u32) -> Self {
        Self(hash32(seed ^ 0x9e37_79b9))
    }
    pub fn next_f32(&mut self) -> f32 {
        self.0 = hash32(self.0.wrapping_add(0x6d2b_79f5));
        unit(self.0)
    }
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

#[inline]
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn grad(seed: u32, x: i32, y: i32, z: i32, d: Vec3) -> f32 {
    // 12 cube-edge gradients.
    match hash3(seed, x, y, z) % 12 {
        0 => d.x + d.y,
        1 => -d.x + d.y,
        2 => d.x - d.y,
        3 => -d.x - d.y,
        4 => d.x + d.z,
        5 => -d.x + d.z,
        6 => d.x - d.z,
        7 => -d.x - d.z,
        8 => d.y + d.z,
        9 => -d.y + d.z,
        10 => d.y - d.z,
        _ => -d.y - d.z,
    }
}

/// 3D gradient (Perlin) noise, roughly in [-1, 1].
pub fn perlin(seed: u32, p: Vec3) -> f32 {
    let f = p.floor();
    let (x, y, z) = (f.x as i32, f.y as i32, f.z as i32);
    let d = p - f;
    let (u, v, w) = (fade(d.x), fade(d.y), fade(d.z));
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let g = |i: i32, j: i32, k: i32| grad(seed, x + i, y + j, z + k, d - Vec3::new(i as f32, j as f32, k as f32));
    lerp(
        lerp(lerp(g(0, 0, 0), g(1, 0, 0), u), lerp(g(0, 1, 0), g(1, 1, 0), u), v),
        lerp(lerp(g(0, 0, 1), g(1, 0, 1), u), lerp(g(0, 1, 1), g(1, 1, 1), u), v),
        w,
    )
}

/// Fractal sum of `octaves` layers of [`perlin`], normalized to about [-1, 1].
pub fn fbm(seed: u32, p: Vec3, octaves: u32) -> f32 {
    let (mut sum, mut amp, mut freq, mut norm) = (0.0, 1.0, 1.0, 0.0);
    for o in 0..octaves {
        sum += perlin(seed.wrapping_add(o * 1013), p * freq) * amp;
        norm += amp;
        amp *= 0.5;
        freq *= 2.03;
    }
    sum / norm
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_deterministic_and_bounded() {
        for i in 0..500 {
            let p = Vec3::new(i as f32 * 0.37, i as f32 * -0.11, i as f32 * 0.73);
            let a = fbm(7, p, 4);
            assert_eq!(a, fbm(7, p, 4));
            assert!(a.abs() <= 1.2, "{a}");
        }
        assert_ne!(perlin(1, Vec3::splat(0.5)), perlin(2, Vec3::splat(0.5)));
    }
}
