//! Chunk storage and meshing: visible faces only, with baked ambient
//! occlusion and per-block color variation in the vertex colors.

use crate::blocks::*;
use crate::noise::{hash3, unit};
use glam::IVec3;
use kit_render::Vertex;

pub const CHUNK: usize = 16;
pub type ChunkData = [Block; CHUNK * CHUNK * CHUNK];

/// Chunk plus a one-block border from its neighbors.
pub const PAD: usize = CHUNK + 2;
pub type Padded = [Block; PAD * PAD * PAD];

#[inline]
pub fn index(x: usize, y: usize, z: usize) -> usize {
    x + z * CHUNK + y * CHUNK * CHUNK
}

#[inline]
pub fn padded_index(x: i32, y: i32, z: i32) -> usize {
    (x + 1) as usize + (z + 1) as usize * PAD + (y + 1) as usize * PAD * PAD
}

/// Vertices (triangle soup, chunk-local) and their linear colors.
#[derive(Default)]
pub struct ChunkMesh {
    pub vertices: Vec<Vertex>,
    pub colors: Vec<[f32; 3]>,
}

const AO: [f32; 4] = [0.42, 0.62, 0.82, 1.0];

/// Mesh one chunk from its padded block grid. `origin` (in blocks) seeds the
/// color variation so neighbors match across borders.
pub fn mesh(blocks: &Padded, origin: IVec3) -> ChunkMesh {
    let mut out = ChunkMesh::default();
    let at = |x: i32, y: i32, z: i32| blocks[padded_index(x, y, z)];
    let mut linear = [[0.0f32; 3]; COUNT];
    for (i, b) in BLOCKS.iter().enumerate() {
        linear[i] = b.color.map(srgb_to_linear);
    }
    for y in 0..CHUNK as i32 {
        for z in 0..CHUNK as i32 {
            for x in 0..CHUNK as i32 {
                let block = at(x, y, z);
                if !solid(block) {
                    continue;
                }
                let info = info_of(block);
                let world = origin + IVec3::new(x, y, z);
                let jitter = 1.0 + (unit(hash3(0x51ab, world.x, world.y, world.z)) - 0.5) * 2.0 * info.speckle;
                let base = linear[block as usize].map(|c| c * jitter * info.glow.max(1.0));
                for axis in 0..3 {
                    for sign in [1i32, -1] {
                        let mut n = [0i32; 3];
                        n[axis] = sign;
                        let p = [x, y, z];
                        if solid(at(p[0] + n[0], p[1] + n[1], p[2] + n[2])) {
                            continue;
                        }
                        face(&mut out, &at, p, axis, sign, base, info.glow > 0.0);
                    }
                }
            }
        }
    }
    out
}

fn face(
    out: &mut ChunkMesh,
    at: &impl Fn(i32, i32, i32) -> Block,
    p: [i32; 3],
    axis: usize,
    sign: i32,
    base: [f32; 3],
    glows: bool,
) {
    let u = (axis + 1) % 3;
    let v = (axis + 2) % 3;
    let mut normal = [0.0f32; 3];
    normal[axis] = sign as f32;
    // Corners in (u, v), counter-clockwise from outside.
    let corners: [(i32, i32); 4] =
        if sign > 0 { [(0, 0), (1, 0), (1, 1), (0, 1)] } else { [(0, 0), (0, 1), (1, 1), (1, 0)] };
    let mut pos = [[0.0f32; 3]; 4];
    let mut ao = [3usize; 4];
    for (i, (cu, cv)) in corners.iter().enumerate() {
        let mut c = [p[0] as f32, p[1] as f32, p[2] as f32];
        c[axis] += if sign > 0 { 1.0 } else { 0.0 };
        c[u] += *cu as f32;
        c[v] += *cv as f32;
        pos[i] = c;
        if !glows {
            let mut q = p;
            q[axis] += sign;
            let probe = |du: i32, dv: i32| {
                let mut r = q;
                r[u] += du;
                r[v] += dv;
                solid(at(r[0], r[1], r[2])) as usize
            };
            let (du, dv) = (cu * 2 - 1, cv * 2 - 1);
            let (s1, s2, cr) = (probe(du, 0), probe(0, dv), probe(du, dv));
            ao[i] = if s1 == 1 && s2 == 1 { 0 } else { 3 - (s1 + s2 + cr) };
        }
    }
    // Split along the diagonal that keeps occlusion gradients smooth.
    let order: [usize; 6] =
        if ao[0] + ao[2] >= ao[1] + ao[3] { [0, 1, 2, 0, 2, 3] } else { [1, 2, 3, 1, 3, 0] };
    for i in order {
        out.vertices.push(Vertex { pos: pos[i], normal, uv: [0.0, 0.0] });
        let shade = AO[ao[i]];
        out.colors.push(base.map(|c| c * shade));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_block_has_six_faces_and_buried_faces_are_culled() {
        let mut grid: Padded = [AIR; PAD * PAD * PAD];
        grid[padded_index(4, 4, 4)] = BASALT;
        let m = mesh(&grid, IVec3::ZERO);
        assert_eq!(m.vertices.len(), 36);
        assert_eq!(m.colors.len(), 36);
        grid[padded_index(5, 4, 4)] = BASALT;
        assert_eq!(mesh(&grid, IVec3::ZERO).vertices.len(), 60);
    }

    #[test]
    fn faces_wind_counter_clockwise_outward() {
        let mut grid: Padded = [AIR; PAD * PAD * PAD];
        grid[padded_index(0, 0, 0)] = REGOLITH;
        let m = mesh(&grid, IVec3::ZERO);
        for tri in m.vertices.chunks(3) {
            let a = glam::Vec3::from(tri[0].pos);
            let b = glam::Vec3::from(tri[1].pos);
            let c = glam::Vec3::from(tri[2].pos);
            let n = (b - a).cross(c - a).normalize();
            assert!(n.dot(glam::Vec3::from(tri[0].normal)) > 0.99);
        }
    }
}
