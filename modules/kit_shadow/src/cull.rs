//! View-dependent decisions for shadow volumes: projections, culling,
//! Z-pass/Z-fail selection, light scissor rectangles and area-light samples.
//!
//! Conventions: Vulkan clip space (y down, depth 0..1), right-handed view
//! space. Standard depth (near = 0) unless `reversed_z` is passed.

use crate::volume::LightSource;
use glam::{Mat4, Vec3, Vec4, Vec4Swizzles};
use kit_gamesys::LightKind;

/// Keeps points at infinity strictly inside the far plane on 24-bit and
/// 32-bit float depth buffers.
pub const INFINITE_EPSILON: f32 = 1.0e-6;

/// Is `proj` a perspective projection (w depends on z)?
pub fn is_perspective(proj: &Mat4) -> bool {
    proj.z_axis.w != 0.0 && proj.w_axis.w == 0.0
}

/// The same perspective projection with its far plane at infinity, so
/// homogeneous points with w = 0 (infinitely extruded volume vertices) land
/// just inside the depth range instead of being clipped. `None` for
/// orthographic projections, which use finite extrusion.
///
/// Standard depth: depth(d) = (1 - ε)(1 - n/d), points at infinity → 1 - ε.
/// Reversed Z: depth(d) = ε + (1 - ε)·n/d, points at infinity → ε.
pub fn infinite_projection(proj: &Mat4, reversed_z: bool) -> Option<Mat4> {
    if !is_perspective(proj) {
        return None;
    }
    let (a, b) = (proj.z_axis.z, proj.w_axis.z);
    let mut out = *proj;
    if reversed_z {
        // Finite reversed: a = n/(f-n), b = nf/(f-n) → near = b / (a + 1).
        let near = b / (a + 1.0);
        if !near.is_finite() || near <= 0.0 {
            return None;
        }
        out.z_axis.z = -INFINITE_EPSILON;
        out.w_axis.z = near * (1.0 - INFINITE_EPSILON);
    } else {
        // Finite standard: a = f/(n-f), b = nf/(n-f) → near = b / a.
        if a == 0.0 {
            return None;
        }
        let near = b / a;
        if !near.is_finite() || near <= 0.0 {
            return None;
        }
        out.z_axis.z = -(1.0 - INFINITE_EPSILON);
        out.w_axis.z = -near * (1.0 - INFINITE_EPSILON);
    }
    Some(out)
}

/// A plane `n·p + d = 0` with `n·p + d >= 0` inside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub normal: Vec3,
    pub d: f32,
}

impl Plane {
    fn from_vec4(v: Vec4) -> Self {
        let length = v.xyz().length().max(1e-20);
        Self { normal: v.xyz() / length, d: v.w / length }
    }

    /// Plane through `a`, `b`, `c` oriented so `inside` is on the positive
    /// side; `None` when degenerate.
    fn through(a: Vec3, b: Vec3, c: Vec3, inside: Vec3) -> Option<Self> {
        let n = (b - a).cross(c - a);
        let length = n.length();
        if length < 1e-8 || !length.is_finite() {
            return None;
        }
        let mut plane = Self { normal: n / length, d: -(n / length).dot(a) };
        if plane.distance(inside) < 0.0 {
            plane = Self { normal: -plane.normal, d: -plane.d };
        }
        Some(plane)
    }

    pub fn distance(&self, p: Vec3) -> f32 {
        self.normal.dot(p) + self.d
    }
}

/// View frustum planes (Vulkan depth range 0..1, either depth direction).
#[derive(Clone, Copy, Debug)]
pub struct Frustum {
    pub planes: [Plane; 6],
}

impl Frustum {
    pub fn from_matrix(m: &Mat4) -> Self {
        let r = [m.row(0), m.row(1), m.row(2), m.row(3)];
        Self {
            planes: [
                Plane::from_vec4(r[3] + r[0]),
                Plane::from_vec4(r[3] - r[0]),
                Plane::from_vec4(r[3] + r[1]),
                Plane::from_vec4(r[3] - r[1]),
                Plane::from_vec4(r[2]),
                Plane::from_vec4(r[3] - r[2]),
            ],
        }
    }

    pub fn sphere_visible(&self, center: Vec3, radius: f32) -> bool {
        self.planes.iter().all(|p| p.distance(center) >= -radius)
    }

    /// Conservative test of the convex hull of two spheres (a swept caster:
    /// its shadow volume is contained in it).
    pub fn swept_visible(&self, a: Vec3, ra: f32, b: Vec3, rb: f32) -> bool {
        self.planes.iter().all(|p| p.distance(a) >= -ra || p.distance(b) >= -rb)
    }
}

/// A light as the culling code sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CullLight {
    pub kind: LightKind,
    pub position: Vec3,
    pub direction: Vec3,
    pub range: f32,
    pub cone_angle: f32,
}

impl CullLight {
    pub fn source(&self) -> LightSource {
        match self.kind {
            LightKind::Directional => LightSource::Directional { direction: self.direction },
            _ => LightSource::Point { position: self.position },
        }
    }
}

/// Can a caster bounded by the sphere (`center`, `radius`) block any light
/// that reaches lit pixels? Point lights only shadow inside their range; spot
/// lights only inside their cone.
pub fn caster_in_light(light: &CullLight, center: Vec3, radius: f32) -> bool {
    match light.kind {
        LightKind::Directional => true,
        LightKind::Point => center.distance(light.position) <= light.range + radius,
        LightKind::Spot => {
            let to = center - light.position;
            let distance = to.length();
            if distance > light.range + radius {
                return false;
            }
            if distance <= radius {
                return true;
            }
            // Sphere vs cone: angle to the axis minus the sphere's angular radius.
            let half = (light.cone_angle.to_radians() * 0.5).min(std::f32::consts::FRAC_PI_2);
            let cos_axis = (to / distance).dot(light.direction).clamp(-1.0, 1.0);
            let angular_radius = (radius / distance).clamp(-1.0, 1.0).asin();
            cos_axis.acos() - angular_radius <= half
        }
    }
}

/// The sphere bounding the far end of a caster's volume `length` units away
/// from the caster (the swept test's second sphere).
pub fn volume_far_sphere(light: &LightSource, center: Vec3, radius: f32, length: f32) -> (Vec3, f32) {
    match *light {
        LightSource::Directional { direction } => (center + direction.normalize_or_zero() * length, radius),
        LightSource::Point { position } => {
            let distance = center.distance(position);
            let away = (center - position).normalize_or(Vec3::Y);
            if distance <= radius {
                // The light is inside the caster's bounds: the volume can go anywhere.
                return (center, f32::INFINITY);
            }
            (center + away * length, radius * (distance + length) / (distance - radius).max(1e-4))
        }
    }
}

/// World-space corners of the near plane of `view_proj`.
pub fn near_quad(inv_view_proj: &Mat4, reversed_z: bool) -> [Vec3; 4] {
    let z = if reversed_z { 1.0 } else { 0.0 };
    [Vec3::new(-1., -1., z), Vec3::new(1., -1., z), Vec3::new(1., 1., z), Vec3::new(-1., 1., z)].map(|ndc| {
        let h = *inv_view_proj * ndc.extend(1.0);
        h.xyz() / h.w
    })
}

/// Does the caster sphere possibly put the camera's near plane inside its
/// shadow volume? Then its volume must use Z-fail (with caps); otherwise
/// the cheaper Z-pass is exact. Conservative: unsure means `true`.
///
/// The region that can shadow the near quad is the convex hull of the quad
/// and the light (point lights), or the quad swept towards the light
/// (directional). The caster must intersect it.
pub fn needs_zfail(near: &[Vec3; 4], light: &LightSource, center: Vec3, radius: f32, bias: f32) -> bool {
    let radius = radius + bias.abs() + 1e-3;
    let quad_center = (near[0] + near[1] + near[2] + near[3]) * 0.25;
    let mut planes: Vec<Plane> = Vec::with_capacity(5);
    match *light {
        LightSource::Point { position } => {
            let inside = (quad_center * 4.0 + position) * 0.2;
            for k in 0..4 {
                match Plane::through(position, near[k], near[(k + 1) % 4], inside) {
                    Some(p) => planes.push(p),
                    None => return true,
                }
            }
            match Plane::through(near[0], near[1], near[2], position) {
                Some(p) => planes.push(p),
                None => return true,
            }
            // Cap at the apex: nothing behind the light can shadow the quad.
            let axis = (quad_center - position).normalize_or_zero();
            if axis != Vec3::ZERO && near.iter().all(|c| (*c - position).dot(axis) > 0.0) {
                planes.push(Plane { normal: axis, d: -axis.dot(position) });
            }
        }
        LightSource::Directional { direction } => {
            let towards = -direction.normalize_or_zero();
            if towards == Vec3::ZERO {
                return true;
            }
            let inside = quad_center + towards;
            for k in 0..4 {
                // Skipping a degenerate plane only enlarges the region.
                if let Some(p) = Plane::through(near[k], near[(k + 1) % 4], near[k] + towards, inside) {
                    planes.push(p);
                }
            }
            if let Some(p) = Plane::through(near[0], near[1], near[2], inside) {
                if p.normal.dot(towards).abs() > 1e-4 {
                    planes.push(p);
                }
            }
        }
    }
    planes.iter().all(|p| p.distance(center) >= -radius)
}

/// Pixel rectangle `(x, y, width, height)` covering a point or spot light's
/// range sphere, or `None` when it covers the whole view (or is off-screen,
/// in which case `Some` with zero size is returned).
pub fn light_scissor(view_proj: &Mat4, light: &CullLight, width: u32, height: u32) -> Option<(i32, i32, u32, u32)> {
    if light.kind == LightKind::Directional {
        return None;
    }
    let r = light.range;
    let mut lo = glam::Vec2::splat(f32::MAX);
    let mut hi = glam::Vec2::splat(f32::MIN);
    for k in 0..8 {
        let corner = light.position
            + Vec3::new(
                if k & 1 == 0 { -r } else { r },
                if k & 2 == 0 { -r } else { r },
                if k & 4 == 0 { -r } else { r },
            );
        let clip = *view_proj * corner.extend(1.0);
        if clip.w <= 1e-4 {
            // Part of the range is behind the camera: no safe bound.
            return None;
        }
        let ndc = clip.xy() / clip.w;
        lo = lo.min(ndc);
        hi = hi.max(ndc);
    }
    let lo = lo.clamp(glam::Vec2::splat(-1.0), glam::Vec2::ONE);
    let hi = hi.clamp(glam::Vec2::splat(-1.0), glam::Vec2::ONE);
    let to_px = |v: glam::Vec2| ((v.x * 0.5 + 0.5) * width as f32, (v.y * 0.5 + 0.5) * height as f32);
    let (x0, y0) = to_px(lo);
    let (x1, y1) = to_px(hi);
    let (x0, y0) = (x0.floor().max(0.0) as i32, y0.floor().max(0.0) as i32);
    let (x1, y1) = (x1.ceil().min(width as f32) as i32, y1.ceil().min(height as f32) as i32);
    Some((x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32))
}

/// Light position (or direction) for area-light sample `index` of `count`:
/// a Vogel (golden-angle) disc of diameter `size` perpendicular to the light.
/// Directional lights treat `size` as an angular diameter in degrees.
pub fn area_sample(light: &CullLight, size: f32, index: u32, count: u32) -> CullLight {
    if count <= 1 || size <= 0.0 {
        return *light;
    }
    let axis = match light.kind {
        LightKind::Directional | LightKind::Spot => light.direction.normalize_or(Vec3::NEG_Y),
        LightKind::Point => Vec3::Y,
    };
    let (u, v) = axis.any_orthonormal_pair();
    let t = ((index as f32 + 0.5) / count as f32).sqrt();
    let angle = index as f32 * 2.399_963;
    let offset = (u * angle.cos() + v * angle.sin()) * t;
    let mut out = *light;
    match light.kind {
        LightKind::Directional => {
            let tangent = (size.to_radians() * 0.5).tan();
            out.direction = (axis + offset * tangent).normalize();
        }
        _ => out.position = light.position + offset * size * 0.5,
    }
    out
}

/// A world-space bounding sphere from local bounds and a transform.
pub fn bounding_sphere(bounds: (Vec3, Vec3), model: &Mat4) -> (Vec3, f32) {
    let (lo, hi) = bounds;
    let center = model.transform_point3((lo + hi) * 0.5);
    let half = (hi - lo) * 0.5;
    let scale =
        model.x_axis.truncate().length().max(model.y_axis.truncate().length()).max(model.z_axis.truncate().length());
    (center, half.length() * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn perspective() -> Mat4 {
        glam::camera::rh::proj::vulkan::perspective(60f32.to_radians(), 1.5, 0.1, 100.0)
    }

    #[test]
    fn infinite_projection_matches_near_and_keeps_infinity_inside() {
        let proj = perspective();
        let inf = infinite_projection(&proj, false).unwrap();
        let depth = |m: &Mat4, d: f32| {
            let c = *m * Vec4::new(0.0, 0.0, -d, 1.0);
            c.z / c.w
        };
        assert!(depth(&inf, 0.1).abs() < 1e-5);
        assert!(depth(&inf, 1.0) < depth(&inf, 10.0) && depth(&inf, 10.0) < depth(&inf, 1e6));
        let at_infinity = inf * Vec4::new(0.3, -0.2, -1.0, 0.0);
        let z = at_infinity.z / at_infinity.w;
        assert!(z < 1.0 && z > 0.999, "{z}");
        assert!(depth(&inf, 1e7) <= z);
        // x and y are unchanged.
        let p = Vec4::new(1.0, 2.0, -5.0, 1.0);
        assert_eq!((proj * p).xy(), (inf * p).xy());
        assert!(
            infinite_projection(&glam::camera::rh::proj::vulkan::orthographic(-1., 1., -1., 1., 0.1, 10.), false)
                .is_none()
        );
    }

    #[test]
    fn reversed_z_infinite_projection() {
        // Reversed-Z finite projection: depth(near) = 1, depth(far) = 0.
        let (n, f) = (0.1f32, 100.0f32);
        let mut proj = perspective();
        proj.z_axis.z = n / (f - n);
        proj.w_axis.z = n * f / (f - n);
        let inf = infinite_projection(&proj, true).unwrap();
        let depth = |d: f32| {
            let c = inf * Vec4::new(0.0, 0.0, -d, 1.0);
            c.z / c.w
        };
        assert!((depth(n) - 1.0).abs() < 1e-4, "{}", depth(n));
        assert!(depth(10.0) > depth(1e5));
        let c = inf * Vec4::new(0.0, 0.0, -1.0, 0.0);
        assert!(c.z / c.w > 0.0 && c.z / c.w < 1e-5);
    }

    #[test]
    fn frustum_and_swept_culling() {
        let view = glam::camera::rh::view::look_at_mat4(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
        let f = Frustum::from_matrix(&(perspective() * view));
        assert!(f.sphere_visible(Vec3::new(0., 0., -10.), 1.0));
        assert!(!f.sphere_visible(Vec3::new(0., 0., 10.), 1.0));
        // Behind the camera, but its shadow sweeps into view.
        assert!(f.swept_visible(Vec3::new(0., 0., 10.), 1.0, Vec3::new(0., 0., -50.), 1.0));
        assert!(!f.swept_visible(Vec3::new(0., 0., 10.), 1.0, Vec3::new(0., 0., 50.), 1.0));
    }

    #[test]
    fn zfail_only_when_the_camera_may_be_in_shadow() {
        let view = glam::camera::rh::view::look_at_mat4(Vec3::new(0., 1., 0.), Vec3::new(0., 1., -1.), Vec3::Y);
        let near = near_quad(&(perspective() * view).inverse(), false);
        let sun = LightSource::Directional { direction: Vec3::NEG_Y };
        // A roof straight above the camera: the camera is in its shadow.
        assert!(needs_zfail(&near, &sun, Vec3::new(0., 5., 0.), 1.0, 0.0));
        // A rock off to the side, below the camera: cannot shadow the eye.
        assert!(!needs_zfail(&near, &sun, Vec3::new(10., 0., -10.), 1.0, 0.0));
        let lamp = LightSource::Point { position: Vec3::new(0., 4., 0.) };
        assert!(needs_zfail(&near, &lamp, Vec3::new(0., 2.5, 0.), 0.5, 0.0));
        assert!(!needs_zfail(&near, &lamp, Vec3::new(0., 6., 0.), 0.5, 0.0), "behind the lamp");
        assert!(!needs_zfail(&near, &lamp, Vec3::new(5., 0., 5.), 0.5, 0.0));
    }

    #[test]
    fn spot_cone_and_point_range_culling() {
        let spot = CullLight {
            kind: LightKind::Spot,
            position: Vec3::ZERO,
            direction: Vec3::NEG_Y,
            range: 10.0,
            cone_angle: 40.0,
        };
        assert!(caster_in_light(&spot, Vec3::new(0., -5., 0.), 0.5));
        assert!(!caster_in_light(&spot, Vec3::new(5., -1., 0.), 0.5));
        assert!(!caster_in_light(&spot, Vec3::new(0., -12., 0.), 0.5));
        let point = CullLight { kind: LightKind::Point, ..spot };
        assert!(caster_in_light(&point, Vec3::new(5., -1., 0.), 0.5));
        assert!(!caster_in_light(&point, Vec3::new(20., 0., 0.), 0.5));
    }

    #[test]
    fn scissor_bounds_the_light_range() {
        let view = glam::camera::rh::view::look_at_mat4(Vec3::new(0., 0., 10.), Vec3::ZERO, Vec3::Y);
        let vp = perspective() * view;
        let light = CullLight {
            kind: LightKind::Point,
            position: Vec3::ZERO,
            direction: Vec3::NEG_Y,
            range: 1.0,
            cone_angle: 45.0,
        };
        let (x, y, w, h) = light_scissor(&vp, &light, 1500, 1000).unwrap();
        assert!(w > 0 && h > 0 && w < 1500 && h < 1000);
        assert!(x > 0 && y > 0);
        let close = CullLight { position: Vec3::new(0., 0., 9.5), ..light };
        assert!(light_scissor(&vp, &close, 1500, 1000).is_none(), "range reaches behind the camera");
    }

    #[test]
    fn area_samples_stay_on_the_disc() {
        let light = CullLight {
            kind: LightKind::Point,
            position: Vec3::ONE,
            direction: Vec3::NEG_Y,
            range: 5.0,
            cone_angle: 45.0,
        };
        for k in 0..8 {
            let s = area_sample(&light, 2.0, k, 8);
            assert!(s.position.distance(light.position) <= 1.0 + 1e-5);
            assert!((s.position.y - 1.0).abs() < 1e-5);
        }
        assert_eq!(area_sample(&light, 2.0, 0, 1), light);
    }
}
