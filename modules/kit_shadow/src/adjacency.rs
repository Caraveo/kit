//! Triangle adjacency for shadow-volume extrusion.
//!
//! Kit's imported meshes are triangle soups (every corner its own vertex)
//! and built-in meshes split vertices along UV seams, so adjacency is built
//! on *welded* positions: corners that share a position share an edge. The
//! triangles and edges keep the original vertex-buffer indices, so the GPU
//! reads positions straight from the buffer the renderer draws — skinned or
//! CPU-deformed meshes follow their deformation without rebuilding.
//!
//! Robustness rules (each counted in [`AdjacencyReport`]):
//! - degenerate triangles (repeated welded corners or zero area) are dropped;
//! - an edge used by exactly two faces in opposite directions is manifold;
//! - an edge used by one face, by two faces in the *same* direction
//!   (inconsistent winding) or by more than two faces is split into one open
//!   edge per face. The extruder treats an open edge as a silhouette of its
//!   face, which keeps every volume closed (each face's prism is closed on
//!   its own), so no input can produce a leaking volume.

use glam::Vec3;
use std::collections::HashMap;

/// Uses of one undirected welded edge: (face, a < b in the face's winding,
/// vertex-buffer indices of the edge in that winding).
type EdgeUses = Vec<(u32, bool, u32, u32)>;

/// Marks a missing neighbor in [`Edge::f1`].
pub const NO_FACE: u32 = u32::MAX;

/// An edge between faces. `v0 → v1` is the edge's direction in face `f0`'s
/// winding; `f1` (if any) traverses it `v1 → v0`. Vertex numbers are
/// vertex-buffer indices; face numbers index [`Adjacency::triangles`].
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Edge {
    pub v0: u32,
    pub v1: u32,
    pub f0: u32,
    pub f1: u32,
}

/// What [`Adjacency::build`] found in the input.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AdjacencyReport {
    pub input_triangles: u32,
    pub degenerate_triangles: u32,
    /// Edges with a single face.
    pub open_edges: u32,
    /// Edge uses beyond two faces, split into open edges.
    pub nonmanifold_edges: u32,
    /// Face pairs sharing an edge in the same direction (flipped winding).
    pub flipped_pairs: u32,
    pub welded_vertices: u32,
}

impl AdjacencyReport {
    /// A closed, consistently wound 2-manifold: only light-facing faces need
    /// to cast (the cheap "closed" extrusion mode is exact).
    pub fn closed(&self) -> bool {
        self.open_edges == 0 && self.nonmanifold_edges == 0 && self.flipped_pairs == 0
    }
}

/// Adjacency of one mesh range.
#[derive(Clone, Debug, Default)]
pub struct Adjacency {
    /// Non-degenerate triangles, as vertex-buffer indices.
    pub triangles: Vec<[u32; 3]>,
    pub edges: Vec<Edge>,
    pub report: AdjacencyReport,
    /// Local-space bounds of the used vertices.
    pub bounds: (Vec3, Vec3),
}

impl Adjacency {
    /// Build adjacency for `indices` (a triangle list into `positions`).
    /// Out-of-range indices and a trailing partial triangle are ignored.
    pub fn build(positions: &[Vec3], indices: &[u32]) -> Self {
        let mut report = AdjacencyReport { input_triangles: (indices.len() / 3) as u32, ..Default::default() };
        let used = || indices.iter().filter_map(|&i| positions.get(i as usize)).filter(|p| p.is_finite());
        let (lo, hi) =
            used().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
        if lo.x > hi.x {
            report.degenerate_triangles = report.input_triangles;
            return Self { report, ..Default::default() };
        }
        let extent = (hi - lo).max_element().max(1e-6);
        // Weld tolerance relative to the mesh size: removes seam splits
        // without merging genuinely distinct features.
        let cell = extent * 1e-6;
        let area_epsilon = (extent * 1e-7).powi(2);
        let mut weld: HashMap<[i64; 3], u32> = HashMap::new();
        let mut canonical = |p: Vec3| -> u32 {
            let key = [(p.x / cell).round() as i64, (p.y / cell).round() as i64, (p.z / cell).round() as i64];
            let next = weld.len() as u32;
            *weld.entry(key).or_insert(next)
        };

        let mut triangles = Vec::with_capacity(indices.len() / 3);
        let mut welded = Vec::with_capacity(indices.len() / 3);
        for tri in indices.chunks_exact(3) {
            let Some(p) = tri
                .iter()
                .map(|&i| positions.get(i as usize).copied().filter(|p| p.is_finite()))
                .collect::<Option<Vec<_>>>()
            else {
                report.degenerate_triangles += 1;
                continue;
            };
            let w = [canonical(p[0]), canonical(p[1]), canonical(p[2])];
            let area2 = (p[1] - p[0]).cross(p[2] - p[0]).length_squared();
            if w[0] == w[1] || w[1] == w[2] || w[0] == w[2] || area2 <= area_epsilon {
                report.degenerate_triangles += 1;
                continue;
            }
            triangles.push([tri[0], tri[1], tri[2]]);
            welded.push(w);
        }
        report.welded_vertices = weld.len() as u32;

        // Undirected welded edge -> uses (face, directed welded (a, b), buffer (va, vb)).
        let mut uses: HashMap<(u32, u32), EdgeUses> = HashMap::with_capacity(triangles.len() * 2);
        for (face, (tri, w)) in triangles.iter().zip(&welded).enumerate() {
            for k in 0..3 {
                let (a, b) = (w[k], w[(k + 1) % 3]);
                let key = (a.min(b), a.max(b));
                uses.entry(key).or_default().push((face as u32, a < b, tri[k], tri[(k + 1) % 3]));
            }
        }
        let mut edges = Vec::with_capacity(uses.len());
        let mut keys: Vec<_> = uses.keys().copied().collect();
        // Deterministic output regardless of hash order.
        keys.sort_unstable();
        for key in keys {
            let list = &uses[&key];
            let open = |(face, _, va, vb): (u32, bool, u32, u32)| Edge { v0: va, v1: vb, f0: face, f1: NO_FACE };
            match list.as_slice() {
                [only] => {
                    report.open_edges += 1;
                    edges.push(open(*only));
                }
                [a, b] if a.1 != b.1 => edges.push(Edge { v0: a.2, v1: a.3, f0: a.0, f1: b.0 }),
                [a, b] => {
                    report.flipped_pairs += 1;
                    report.open_edges += 2;
                    edges.push(open(*a));
                    edges.push(open(*b));
                }
                many => {
                    report.nonmanifold_edges += many.len() as u32 - 2;
                    report.open_edges += many.len() as u32;
                    edges.extend(many.iter().copied().map(open));
                }
            }
        }
        Self { triangles, edges, report, bounds: (lo, hi) }
    }

    pub fn is_closed(&self) -> bool {
        self.report.closed()
    }

    /// Bytes the GPU copy uses (triangles + edges).
    pub fn gpu_bytes(&self) -> u64 {
        (self.triangles.len() * 12 + self.edges.len() * 16) as u64
    }
}

/// Triangle indices for a terrain grid of `resolution`² vertices sampled
/// every `stride` vertices (caster level of detail). Matches the winding of
/// `kit_render::terrain_mesh` (counter-clockwise seen from above).
pub fn terrain_lod_indices(resolution: u32, stride: u32) -> Vec<u32> {
    if resolution < 2 {
        return Vec::new();
    }
    let stride = stride.max(1);
    let mut samples: Vec<u32> = (0..resolution).step_by(stride as usize).collect();
    if *samples.last().unwrap() != resolution - 1 {
        samples.push(resolution - 1);
    }
    let mut out = Vec::with_capacity(samples.len() * samples.len() * 6);
    for zw in samples.windows(2) {
        for xw in samples.windows(2) {
            let a = zw[0] * resolution + xw[0];
            let b = zw[0] * resolution + xw[1];
            let c = zw[1] * resolution + xw[0];
            let d = zw[1] * resolution + xw[1];
            out.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests_support {
    use glam::Vec3;

    /// A unit cube as a triangle soup (every corner duplicated), outward CCW.
    pub fn cube_soup() -> (Vec<Vec3>, Vec<u32>) {
        let faces: [[Vec3; 4]; 6] = [
            [Vec3::new(-1., -1., 1.), Vec3::new(1., -1., 1.), Vec3::new(1., 1., 1.), Vec3::new(-1., 1., 1.)],
            [Vec3::new(1., -1., -1.), Vec3::new(-1., -1., -1.), Vec3::new(-1., 1., -1.), Vec3::new(1., 1., -1.)],
            [Vec3::new(1., -1., 1.), Vec3::new(1., -1., -1.), Vec3::new(1., 1., -1.), Vec3::new(1., 1., 1.)],
            [Vec3::new(-1., -1., -1.), Vec3::new(-1., -1., 1.), Vec3::new(-1., 1., 1.), Vec3::new(-1., 1., -1.)],
            [Vec3::new(-1., 1., 1.), Vec3::new(1., 1., 1.), Vec3::new(1., 1., -1.), Vec3::new(-1., 1., -1.)],
            [Vec3::new(-1., -1., -1.), Vec3::new(1., -1., -1.), Vec3::new(1., -1., 1.), Vec3::new(-1., -1., 1.)],
        ];
        let mut positions = Vec::new();
        for f in faces {
            for k in [0, 1, 2, 0, 2, 3] {
                positions.push(f[k] * 0.5);
            }
        }
        let indices = (0..positions.len() as u32).collect();
        (positions, indices)
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::cube_soup;
    use super::*;

    #[test]
    fn welded_cube_soup_is_closed() {
        let (p, i) = cube_soup();
        let adj = Adjacency::build(&p, &i);
        assert_eq!(adj.triangles.len(), 12);
        assert_eq!(adj.edges.len(), 18);
        assert_eq!(adj.report.welded_vertices, 8);
        assert!(adj.is_closed(), "{:?}", adj.report);
        assert!(adj.edges.iter().all(|e| e.f1 != NO_FACE));
    }

    #[test]
    fn open_degenerate_flipped_and_nonmanifold_input_is_reported() {
        // A single quad: four open edges, one shared diagonal.
        let p = vec![Vec3::ZERO, Vec3::X, Vec3::new(1., 1., 0.), Vec3::Y];
        let quad = Adjacency::build(&p, &[0, 1, 2, 0, 2, 3]);
        assert_eq!(quad.report.open_edges, 4);
        assert!(!quad.is_closed());
        // Degenerate (repeated corner, collinear) and out-of-range triangles.
        let degenerate = Adjacency::build(&[Vec3::ZERO, Vec3::X, Vec3::X * 2.0], &[0, 1, 1, 0, 1, 2, 0, 1, 9]);
        assert_eq!(degenerate.report.degenerate_triangles, 3);
        assert!(degenerate.triangles.is_empty());
        // Second triangle wound the same way along the shared edge.
        let flipped = Adjacency::build(&p, &[0, 1, 2, 0, 3, 2]);
        assert_eq!(flipped.report.flipped_pairs, 1);
        // Three fins sharing one edge.
        let fins = vec![Vec3::ZERO, Vec3::Y, Vec3::X, Vec3::Z, Vec3::NEG_X];
        let nm = Adjacency::build(&fins, &[0, 1, 2, 1, 0, 3, 0, 1, 4]);
        assert_eq!(nm.report.nonmanifold_edges, 1);
        assert!(!nm.is_closed());
    }

    #[test]
    fn non_finite_input_is_safe() {
        let p = vec![Vec3::NAN, Vec3::X, Vec3::Y, Vec3::ZERO];
        let adj = Adjacency::build(&p, &[0, 1, 2, 3, 1, 2]);
        assert_eq!(adj.triangles.len(), 1);
        assert_eq!(adj.report.degenerate_triangles, 1);
        assert!(Adjacency::build(&[], &[0, 1, 2]).triangles.is_empty());
    }

    #[test]
    fn terrain_lod_grid_keeps_the_border_and_winding() {
        let full = terrain_lod_indices(5, 1);
        assert_eq!(full.len(), 4 * 4 * 6);
        let coarse = terrain_lod_indices(5, 2);
        assert_eq!(coarse.len(), 2 * 2 * 6);
        assert!(coarse.contains(&24) && coarse.contains(&0) && coarse.contains(&4) && coarse.contains(&20));
        // Odd remainder still reaches the last row and column.
        assert!(terrain_lod_indices(6, 4).contains(&35));
    }
}
