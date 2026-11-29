//! Shadow-volume construction: the reference (CPU) version of the GPU
//! extrusion in `extrude.wgsl`. Both follow the same rules, so the CPU
//! version is the specification the tests check — closedness, containment
//! and vertex budgets — and the fallback for debugging.
//!
//! A shadow volume is the sum of one closed prism per casting triangle:
//! the triangle (front cap), its copy pushed away from the light (back cap)
//! and a side quad per edge. Side quads shared by two casting triangles
//! cancel, so only silhouette edges are emitted. Because every prism is
//! closed, the stencil count at a pixel is the number of prisms containing
//! it — non-zero exactly where some triangle blocks the light.
//!
//! * **Closed** mode (closed meshes): only light-facing triangles cast.
//! * **Two-sided** mode (open or inconsistent meshes, double-sided
//!   materials): every triangle casts, flipped to face the light.

use crate::adjacency::{Adjacency, NO_FACE};
use glam::{Mat4, Vec3, Vec4};

/// Where the light is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LightSource {
    /// Light travelling along `direction` (parallel extrusion).
    Directional { direction: Vec3 },
    /// Light emitted from `position` (radial extrusion; point and spot).
    Point { position: Vec3 },
}

impl LightSource {
    /// Direction from `p` towards the light (not normalized).
    pub fn to_light(&self, p: Vec3) -> Vec3 {
        match *self {
            LightSource::Directional { direction } => -direction,
            LightSource::Point { position } => position - p,
        }
    }

    /// Extrusion direction at `p`, away from the light (normalized).
    pub fn away(&self, p: Vec3) -> Vec3 {
        (-self.to_light(p)).normalize_or_zero()
    }

    pub fn is_directional(&self) -> bool {
        matches!(self, LightSource::Directional { .. })
    }
}

/// How a caster's volume is built.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtrudeParams {
    /// Volume length; 0 or less extrudes to infinity (homogeneous w = 0).
    pub extrusion: f32,
    /// World-space push away from the light, against self-shadowing.
    pub bias: f32,
    /// Every triangle casts (open meshes, double-sided materials).
    pub two_sided: bool,
    /// Emit front and back caps (needed by Z-fail; Z-pass skips them).
    pub caps: bool,
}

impl ExtrudeParams {
    pub fn infinite(&self) -> bool {
        self.extrusion <= 0.0
    }
}

/// Output of [`extrude`]: triangle-list vertices (homogeneous, world space)
/// plus the silhouette for debugging.
#[derive(Clone, Debug, Default)]
pub struct VolumeMesh {
    pub vertices: Vec<Vec4>,
    pub silhouette: Vec<[Vec3; 2]>,
    pub front_caps: u32,
    pub back_caps: u32,
    pub sides: u32,
}

/// Is face `f` lit (facing the light)? Uses the centroid for point lights so
/// the triangle pass and both edge passes agree bit-for-bit.
pub fn face_lit(world: &[Vec3], tri: [u32; 3], light: &LightSource) -> bool {
    let [a, b, c] = tri.map(|i| world[i as usize]);
    let n = (b - a).cross(c - a);
    let centroid = (a + b + c) * (1.0 / 3.0);
    n.dot(light.to_light(centroid)) > 0.0
}

fn near(p: Vec3, light: &LightSource, params: &ExtrudeParams) -> Vec4 {
    (p + light.away(p) * params.bias).extend(1.0)
}

fn far(p: Vec3, light: &LightSource, params: &ExtrudeParams) -> Vec4 {
    let away = light.away(p);
    if params.infinite() { away.extend(0.0) } else { (p + away * (params.extrusion + params.bias)).extend(1.0) }
}

fn side(out: &mut VolumeMesh, a: Vec3, b: Vec3, light: &LightSource, params: &ExtrudeParams) {
    let (na, nb, fa, fb) =
        (near(a, light, params), near(b, light, params), far(a, light, params), far(b, light, params));
    if light.is_directional() && params.infinite() {
        // Both far points are the same point at infinity: one triangle.
        out.vertices.extend_from_slice(&[na, fa, nb]);
    } else {
        out.vertices.extend_from_slice(&[na, fa, fb, na, fb, nb]);
    }
    out.sides += 1;
}

/// Extrude the volume of one caster. `local` are the mesh's positions
/// (indexed like the vertex buffer), `model` its transform.
pub fn extrude(
    local: &[Vec3],
    model: Mat4,
    adj: &Adjacency,
    light: &LightSource,
    params: &ExtrudeParams,
) -> VolumeMesh {
    let world: Vec<Vec3> = local.iter().map(|p| model.transform_point3(*p)).collect();
    let mut out = VolumeMesh::default();
    let lit: Vec<bool> = adj.triangles.iter().map(|t| face_lit(&world, *t, light)).collect();
    for (tri, &is_lit) in adj.triangles.iter().zip(&lit) {
        let [a, mut b, mut c] = tri.map(|i| world[i as usize]);
        if !is_lit {
            if !params.two_sided {
                continue;
            }
            std::mem::swap(&mut b, &mut c);
        }
        if params.caps {
            out.vertices.extend_from_slice(&[near(a, light, params), near(b, light, params), near(c, light, params)]);
            out.front_caps += 1;
            if !(light.is_directional() && params.infinite()) {
                out.vertices.extend_from_slice(&[far(a, light, params), far(c, light, params), far(b, light, params)]);
                out.back_caps += 1;
            }
        }
    }
    for e in &adj.edges {
        let (v0, v1) = (world[e.v0 as usize], world[e.v1 as usize]);
        let l0 = lit[e.f0 as usize];
        let has1 = e.f1 != NO_FACE;
        let l1 = has1 && lit[e.f1 as usize];
        if params.two_sided {
            let (a, b) = if l0 { (v0, v1) } else { (v1, v0) };
            if !has1 {
                side(&mut out, a, b, light, params);
                out.silhouette.push([a, b]);
            } else if l0 != l1 {
                // Both faces' prisms own this side, in the same direction.
                side(&mut out, a, b, light, params);
                side(&mut out, a, b, light, params);
                out.silhouette.push([a, b]);
            }
        } else if !has1 {
            if l0 {
                side(&mut out, v0, v1, light, params);
                out.silhouette.push([v0, v1]);
            }
        } else if l0 && !l1 {
            side(&mut out, v0, v1, light, params);
            out.silhouette.push([v0, v1]);
        } else if l1 && !l0 {
            side(&mut out, v1, v0, light, params);
            out.silhouette.push([v1, v0]);
        }
    }
    out
}

/// Upper bound of the vertices [`extrude`] (and the GPU) can emit for a
/// caster, used to reserve output space so the GPU can never overflow.
pub fn max_vertices(triangles: u32, edges: u32, two_sided: bool, caps: bool, directional_infinite: bool) -> u64 {
    let caps = if caps { triangles as u64 * if directional_infinite { 3 } else { 6 } } else { 0 };
    let per_side = if directional_infinite { 3 } else { 6 };
    caps + edges as u64 * per_side * if two_sided { 2 } else { 1 }
}

/// Generalized winding number of a closed triangle soup around `p`: the
/// number of volumes containing `p` (0 outside). Homogeneous vertices with
/// w = 0 are taken as points `far` units away in their direction.
pub fn winding_number(vertices: &[Vec4], p: Vec3, far: f32) -> f32 {
    let point = |v: Vec4| if v.w == 0.0 { p + v.truncate().normalize_or_zero() * far } else { v.truncate() / v.w };
    let mut total = 0.0f64;
    for tri in vertices.chunks_exact(3) {
        let a = (point(tri[0]) - p).as_dvec3();
        let b = (point(tri[1]) - p).as_dvec3();
        let c = (point(tri[2]) - p).as_dvec3();
        let (la, lb, lc) = (a.length(), b.length(), c.length());
        let numerator = a.dot(b.cross(c));
        let denominator = la * lb * lc + a.dot(b) * lc + b.dot(c) * la + c.dot(a) * lb;
        total += 2.0 * numerator.atan2(denominator);
    }
    (total / (4.0 * std::f64::consts::PI)) as f32
}

/// Every directed edge of a closed triangle soup has a matching reverse
/// edge (multiset equality). Returns the number of unmatched edges.
pub fn unmatched_edges(vertices: &[Vec4]) -> usize {
    use std::collections::HashMap;
    let key = |v: Vec4| v.to_array().map(f32::to_bits);
    let mut count: HashMap<([u32; 4], [u32; 4]), i64> = HashMap::new();
    for tri in vertices.chunks_exact(3) {
        for k in 0..3 {
            let (a, b) = (key(tri[k]), key(tri[(k + 1) % 3]));
            if a == b {
                continue;
            }
            *count.entry((a, b)).or_default() += 1;
            *count.entry((b, a)).or_default() -= 1;
        }
    }
    // Each unmatched directed edge contributes +1 and -1 entries.
    count.values().map(|v| v.unsigned_abs() as usize).sum::<usize>() / 2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> (Vec<Vec3>, Adjacency) {
        let (p, i) = crate::adjacency::tests_support::cube_soup();
        let adj = Adjacency::build(&p, &i);
        (p, adj)
    }

    fn params(two_sided: bool, caps: bool, extrusion: f32) -> ExtrudeParams {
        ExtrudeParams { extrusion, bias: 0.0, two_sided, caps }
    }

    #[test]
    fn cube_volume_is_closed_for_every_light_kind() {
        let (p, adj) = cube();
        let lights = [
            LightSource::Directional { direction: Vec3::new(0.3, -1.0, 0.2).normalize() },
            LightSource::Point { position: Vec3::new(1.5, 3.0, -0.7) },
        ];
        for light in lights {
            for extrusion in [0.0, 20.0] {
                let v = extrude(&p, Mat4::IDENTITY, &adj, &light, &params(false, true, extrusion));
                assert_eq!(unmatched_edges(&v.vertices), 0, "{light:?} extrusion {extrusion}");
                assert!(
                    v.vertices.len() as u64
                        <= max_vertices(12, 18, false, true, light.is_directional() && extrusion <= 0.0)
                );
                assert!(!v.silhouette.is_empty());
            }
        }
    }

    #[test]
    fn points_behind_the_caster_are_inside_exactly_once() {
        let (p, adj) = cube();
        let model = Mat4::from_translation(Vec3::new(0.0, 2.0, 0.0));
        let light = LightSource::Point { position: Vec3::new(0.0, 6.0, 0.0) };
        let v = extrude(&p, model, &adj, &light, &params(false, true, 50.0));
        let inside = winding_number(&v.vertices, Vec3::new(0.0, 0.0, 0.0), 1e4);
        let outside = winding_number(&v.vertices, Vec3::new(3.0, 0.0, 0.0), 1e4);
        let lit_side = winding_number(&v.vertices, Vec3::new(0.0, 3.0, 0.0), 1e4);
        assert!((inside.abs() - 1.0).abs() < 1e-3, "inside {inside}");
        assert!(outside.abs() < 1e-3, "outside {outside}");
        assert!(lit_side.abs() < 1e-3, "between light and caster {lit_side}");
    }

    #[test]
    fn open_quad_casts_in_two_sided_mode_from_either_side() {
        let p = vec![Vec3::new(-1., 0., -1.), Vec3::new(1., 0., -1.), Vec3::new(1., 0., 1.), Vec3::new(-1., 0., 1.)];
        // Faces up (+Y) with this winding? (b-a)x(c-a) = (2,0,0)x(2,0,2) = (0,-4,0): faces down.
        let adj = Adjacency::build(&p, &[0, 1, 2, 0, 2, 3]);
        assert!(!adj.is_closed());
        let below = Vec3::new(0.0, -2.0, 0.0);
        for light_y in [5.0f32, -5.0] {
            let light = LightSource::Point { position: Vec3::new(0.0, light_y, 0.0) };
            let v = extrude(&p, Mat4::IDENTITY, &adj, &light, &params(true, true, 100.0));
            assert_eq!(unmatched_edges(&v.vertices), 0);
            let behind = if light_y > 0.0 { below } else { -below };
            assert!((winding_number(&v.vertices, behind, 1e4).abs() - 1.0).abs() < 1e-3);
            assert!(winding_number(&v.vertices, -behind, 1e4).abs() < 1e-3);
        }
        // Closed mode would miss the shadow when the quad faces away.
        let light = LightSource::Point { position: Vec3::new(0.0, 5.0, 0.0) };
        let v = extrude(&p, Mat4::IDENTITY, &adj, &light, &params(false, true, 100.0));
        assert!(winding_number(&v.vertices, below, 1e4).abs() < 1e-3);
    }

    #[test]
    fn zpass_volumes_skip_caps() {
        let (p, adj) = cube();
        let light = LightSource::Directional { direction: Vec3::NEG_Y };
        let v = extrude(&p, Mat4::IDENTITY, &adj, &light, &params(false, false, 0.0));
        assert_eq!(v.front_caps + v.back_caps, 0);
        assert_eq!(v.sides, 4, "a cube lit from above has a four-edge silhouette");
        assert_eq!(v.vertices.len(), 12, "infinite directional sides are single triangles");
    }

    #[test]
    fn bias_moves_the_front_cap_away_from_the_light() {
        let (p, adj) = cube();
        let light = LightSource::Directional { direction: Vec3::NEG_Y };
        let v = extrude(&p, Mat4::IDENTITY, &adj, &light, &ExtrudeParams { bias: 0.05, ..params(false, true, 0.0) });
        assert!(v.vertices[..3].iter().all(|v| (v.y - 0.45).abs() < 1e-6), "{:?}", &v.vertices[..3]);
    }

    #[test]
    fn non_manifold_input_still_yields_closed_volumes() {
        let fins = vec![Vec3::ZERO, Vec3::Y, Vec3::X, Vec3::Z, Vec3::NEG_X];
        let adj = Adjacency::build(&fins, &[0, 1, 2, 1, 0, 3, 0, 1, 4]);
        let light = LightSource::Point { position: Vec3::new(0.3, 0.5, 4.0) };
        let v = extrude(&fins, Mat4::IDENTITY, &adj, &light, &params(true, true, 10.0));
        assert_eq!(unmatched_edges(&v.vertices), 0);
    }
}
