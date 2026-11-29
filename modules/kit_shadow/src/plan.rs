//! Per-view planning (CPU only): which lights get shadow volumes, which
//! casters each one uses, which need Z-fail, how casters are split into
//! cached static sets and per-frame dynamic sets, and how much GPU output
//! each set may need. The Vulkan backend executes a [`Plan`]; tests check it
//! without a GPU.

use crate::cull::{self, CullLight, Frustum};
use crate::stats::ShadowStats;
use crate::volume::{self, LightSource};
use glam::{Mat4, Vec3};
use kit_ecs::Entity;
use kit_gamesys::{LightKind, LightShadow, ShadowQuality, ShadowSettings};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// Shadow-mask channels: one light per RGBA channel.
pub const MAX_VOLUME_LIGHTS: usize = 4;
/// Area-light samples per light at most.
pub const MAX_SOFT_SAMPLES: u32 = 8;

/// A shadow caster for this frame (one mesh range of one object).
#[derive(Clone, Copy, Debug)]
pub struct Caster {
    pub entity: Entity,
    /// Adjacency cache key (topology).
    pub geometry: u64,
    /// Changes whenever the vertex contents change (re-upload, deformation
    /// revision, animation frame).
    pub content: u64,
    pub model: Mat4,
    pub local_bounds: (Vec3, Vec3),
    pub triangles: u32,
    pub edges: u32,
    /// Closed mesh: only light-facing triangles need to cast.
    pub closed: bool,
    /// Material is double-sided (forces two-sided extrusion).
    pub double_sided: bool,
    /// Shadow layers it casts on (0 = casts nothing).
    pub layers: u32,
    /// Animated, skinned or CPU-deformed: never cached.
    pub dynamic: bool,
}

impl Caster {
    pub fn two_sided(&self) -> bool {
        self.double_sided || !self.closed
    }
}

/// A light that resolved to the Volume technique.
#[derive(Clone, Copy, Debug)]
pub struct PlanLight {
    pub entity: Entity,
    pub light: CullLight,
    pub shadow: LightShadow,
    /// Brightness (max color channel × intensity), for prioritizing.
    pub brightness: f32,
    /// The scene's primary directional light (always first).
    pub primary: bool,
}

/// The camera.
#[derive(Clone, Copy, Debug)]
pub struct PlanView {
    pub view_proj: Mat4,
    pub camera_pos: Vec3,
    pub perspective: bool,
    pub reversed_z: bool,
    /// Extrusion length for orthographic cameras (no infinite projection).
    pub ortho_extrusion: f32,
    pub width: u32,
    pub height: u32,
}

/// One caster's job inside a set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    /// Index into the caster list given to [`plan`].
    pub caster: usize,
    pub zfail: bool,
    pub two_sided: bool,
}

/// A batch of casters whose volumes are generated and drawn together.
#[derive(Clone, Debug, Default)]
pub struct SetPlan {
    /// Cache identity: equal keys produce identical volumes.
    pub key: u64,
    pub jobs: Vec<Job>,
    /// Output reserved for the Z-pass and Z-fail halves (vertices).
    pub zpass_vertices: u64,
    pub zfail_vertices: u64,
    /// Reuse across frames while the key stays the same.
    pub cacheable: bool,
}

impl SetPlan {
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }
}

/// One area-light sample of a light (one sample when shadows are hard).
#[derive(Clone, Debug)]
pub struct SamplePlan {
    pub source: LightSource,
    pub statics: SetPlan,
    pub dynamics: SetPlan,
    /// Mask darkening this sample applies (intensity / samples).
    pub weight: f32,
}

#[derive(Clone, Debug)]
pub struct LightPlan {
    pub entity: Entity,
    pub channel: u32,
    pub light: CullLight,
    pub shadow: LightShadow,
    /// Pixel rectangle the light can affect; `None` = whole view.
    pub scissor: Option<(i32, i32, u32, u32)>,
    pub extrusion: f32,
    pub bias: f32,
    pub samples: Vec<SamplePlan>,
    /// Casters this light uses (after culling), for debug bounds.
    pub casters: Vec<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub lights: Vec<LightPlan>,
    /// Volume lights beyond the channel budget (rendered without direct shadows).
    pub overflow_lights: Vec<Entity>,
}

/// Small casters at this fraction of their camera distance or less are
/// skipped (caster level of detail by quality).
fn min_angular_size(quality: ShadowQuality) -> f32 {
    match quality {
        ShadowQuality::Low => 0.012,
        ShadowQuality::Medium => 0.004,
        ShadowQuality::High => 0.0,
    }
}

/// Terrain caster sample stride for a quality.
pub fn terrain_stride(quality: ShadowQuality) -> u32 {
    match quality {
        ShadowQuality::Low => 4,
        ShadowQuality::Medium => 2,
        ShadowQuality::High => 1,
    }
}

fn hash_f32s<H: Hasher>(h: &mut H, values: &[f32]) {
    for v in values {
        v.to_bits().hash(h);
    }
}

/// Choose lights and casters for a view.
pub fn plan(
    view: &PlanView,
    lights: &[PlanLight],
    casters: &[Caster],
    settings: &ShadowSettings,
    moving: impl Fn(Entity) -> bool,
    stats: &mut ShadowStats,
) -> Plan {
    let frustum = Frustum::from_matrix(&view.view_proj);
    let near = cull::near_quad(&view.view_proj.inverse(), view.reversed_z);
    let mut out = Plan::default();

    // Lights: the primary sun first, then the brightest lights whose range
    // is visible.
    let mut candidates: Vec<(f32, &PlanLight)> = lights
        .iter()
        .filter(|l| match l.light.kind {
            LightKind::Directional => true,
            _ => frustum.sphere_visible(l.light.position, l.light.range),
        })
        .map(|l| {
            let distance = match l.light.kind {
                LightKind::Directional => 0.0,
                _ => (view.camera_pos.distance(l.light.position) - l.light.range).max(0.0),
            };
            let score = if l.primary { f32::MAX } else { l.brightness / (1.0 + distance * 0.1) };
            (score, l)
        })
        .collect();
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    let budget = (settings.max_volume_lights as usize).clamp(1, MAX_VOLUME_LIGHTS);
    for (_, l) in candidates.iter().skip(budget) {
        out.overflow_lights.push(l.entity);
    }

    for (channel, (_, pl)) in candidates.iter().take(budget).enumerate() {
        let shadow = pl.shadow;
        let infinite = view.perspective && shadow.extrusion_distance <= 0.0;
        let extrusion = if infinite {
            0.0
        } else if shadow.extrusion_distance > 0.0 {
            shadow.extrusion_distance
        } else {
            view.ortho_extrusion.max(1.0)
        };
        let bias = shadow.volume_bias.clamp(0.0, 1.0);
        let sample_count = if shadow.soft.enabled && shadow.soft.light_size > 0.0 {
            shadow.soft.samples.clamp(2, MAX_SOFT_SAMPLES)
        } else {
            1
        };
        let min_size = min_angular_size(shadow.quality);
        let cache = shadow.static_caching;

        // Light-level culling (shared by every sample).
        let mut used: Vec<(usize, Vec3, f32, f32)> = Vec::new();
        for (index, c) in casters.iter().enumerate() {
            if c.layers & shadow.caster_layers == 0 || c.triangles == 0 {
                stats.culled_layers += 1;
                continue;
            }
            if c.dynamic && !shadow.dynamic_updates {
                stats.culled_dynamic += 1;
                continue;
            }
            let (center, radius) = cull::bounding_sphere(c.local_bounds, &c.model);
            if !center.is_finite() || !radius.is_finite() {
                stats.fallback_invalid += 1;
                continue;
            }
            // Generous for soft lights: every sample stays within the disc.
            let reach = radius + if sample_count > 1 { shadow.soft.light_size } else { 0.0 };
            if !cull::caster_in_light(&pl.light, center, reach) {
                stats.culled_light += 1;
                continue;
            }
            let distance = view.camera_pos.distance(center);
            if shadow.max_distance > 0.0 && distance - radius > shadow.max_distance {
                stats.culled_distance += 1;
                continue;
            }
            if min_size > 0.0 && radius < distance * min_size {
                stats.culled_lod += 1;
                continue;
            }
            let dynamic = c.dynamic || moving(c.entity) || !cache;
            if dynamic {
                let length = if infinite { 1.0e5 } else { extrusion };
                let (far, far_radius) = cull::volume_far_sphere(&pl.light.source(), center, reach, length);
                if far_radius.is_finite() && !frustum.swept_visible(center, reach, far, far_radius) {
                    stats.culled_frustum += 1;
                    continue;
                }
            }
            used.push((index, center, radius, distance));
        }
        used.sort_by(|a, b| a.3.total_cmp(&b.3));
        let caster_budget = settings.caster_budget.max(1) as usize;
        if used.len() > caster_budget {
            stats.fallback_budget += (used.len() - caster_budget) as u32;
            used.truncate(caster_budget);
        }

        let mut samples = Vec::with_capacity(sample_count as usize);
        for s in 0..sample_count {
            let sampled = cull::area_sample(&pl.light, shadow.soft.light_size, s, sample_count);
            let source = sampled.source();
            let directional_infinite = source.is_directional() && infinite;
            let mut statics = SetPlan { cacheable: true, ..Default::default() };
            let mut dynamics = SetPlan::default();
            let mut static_hash = DefaultHasher::new();
            let mut dynamic_hash = DefaultHasher::new();
            for h in [&mut static_hash, &mut dynamic_hash] {
                hash_f32s(h, &sampled.position.to_array());
                hash_f32s(h, &sampled.direction.to_array());
                hash_f32s(h, &[extrusion, bias]);
                (sampled.kind as u8).hash(h);
            }
            for &(index, center, radius, _) in &used {
                let c = &casters[index];
                let zfail = cull::needs_zfail(&near, &source, center, radius, bias);
                let job = Job { caster: index, zfail, two_sided: c.two_sided() };
                let worst = volume::max_vertices(c.triangles, c.edges, job.two_sided, zfail, directional_infinite);
                let is_static = !(c.dynamic || moving(c.entity) || !cache);
                let (set, hasher) =
                    if is_static { (&mut statics, &mut static_hash) } else { (&mut dynamics, &mut dynamic_hash) };
                if zfail {
                    set.zfail_vertices += worst;
                } else {
                    set.zpass_vertices += worst;
                }
                set.jobs.push(job);
                c.entity.hash(hasher);
                c.geometry.hash(hasher);
                c.content.hash(hasher);
                hash_f32s(hasher, &c.model.to_cols_array());
                (zfail, job.two_sided).hash(hasher);
            }
            statics.key = static_hash.finish();
            dynamics.key = dynamic_hash.finish();
            samples.push(SamplePlan {
                source,
                statics,
                dynamics,
                weight: shadow.intensity.clamp(0.0, 1.0) / sample_count as f32,
            });
        }
        stats.casters += used.len() as u32;
        out.lights.push(LightPlan {
            entity: pl.entity,
            channel: channel as u32,
            light: pl.light,
            shadow,
            scissor: cull::light_scissor(&view.view_proj, &pl.light, view.width, view.height),
            extrusion,
            bias,
            samples,
            casters: used.iter().map(|u| u.0).collect(),
        });
    }
    stats.volume_lights = out.lights.len() as u32;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kit_ecs::World;

    fn entities(n: usize) -> Vec<Entity> {
        let mut w = World::new();
        (0..n).map(|_| w.spawn()).collect()
    }

    fn view() -> PlanView {
        let v = glam::camera::rh::view::look_at_mat4(Vec3::new(0., 3., 10.), Vec3::ZERO, Vec3::Y);
        let p = glam::camera::rh::proj::vulkan::perspective(60f32.to_radians(), 1.0, 0.1, 200.0);
        PlanView {
            view_proj: p * v,
            camera_pos: Vec3::new(0., 3., 10.),
            perspective: true,
            reversed_z: false,
            ortho_extrusion: 100.0,
            width: 800,
            height: 800,
        }
    }

    fn caster(e: Entity, at: Vec3, dynamic: bool) -> Caster {
        Caster {
            entity: e,
            geometry: 1,
            content: 1,
            model: Mat4::from_translation(at),
            local_bounds: (Vec3::splat(-0.5), Vec3::splat(0.5)),
            triangles: 12,
            edges: 18,
            closed: true,
            double_sided: false,
            layers: 1,
            dynamic,
        }
    }

    fn sun(e: Entity) -> PlanLight {
        PlanLight {
            entity: e,
            light: CullLight {
                kind: LightKind::Directional,
                position: Vec3::ZERO,
                direction: Vec3::new(0.2, -1.0, 0.1).normalize(),
                range: 10.0,
                cone_angle: 45.0,
            },
            shadow: LightShadow::default(),
            brightness: 1.0,
            primary: true,
        }
    }

    #[test]
    fn static_keys_are_stable_and_dynamic_casters_are_split() {
        let e = entities(4);
        let casters = [caster(e[1], Vec3::ZERO, false), caster(e[2], Vec3::X * 3.0, true)];
        let lights = [sun(e[0])];
        let mut stats = ShadowStats::default();
        let a = plan(&view(), &lights, &casters, &ShadowSettings::default(), |_| false, &mut stats);
        let b = plan(&view(), &lights, &casters, &ShadowSettings::default(), |_| false, &mut stats);
        let (sa, sb) = (&a.lights[0].samples[0], &b.lights[0].samples[0]);
        assert_eq!(sa.statics.jobs.len(), 1);
        assert_eq!(sa.dynamics.jobs.len(), 1);
        assert_eq!(sa.statics.key, sb.statics.key);
        // Moving the static caster changes its set's key.
        let mut moved = casters;
        moved[0].model = Mat4::from_translation(Vec3::Y * 0.01);
        let c = plan(&view(), &lights, &moved, &ShadowSettings::default(), |_| false, &mut stats);
        assert_ne!(c.lights[0].samples[0].statics.key, sa.statics.key);
        // A recently moved caster is treated as dynamic.
        let d = plan(&view(), &lights, &casters, &ShadowSettings::default(), |en| en == e[1], &mut stats);
        assert_eq!(d.lights[0].samples[0].statics.jobs.len(), 0);
    }

    #[test]
    fn lights_are_budgeted_to_mask_channels() {
        let e = entities(8);
        let mut lights = vec![sun(e[0])];
        for (k, &entity) in e.iter().enumerate().take(7).skip(1) {
            let mut l = sun(entity);
            l.primary = false;
            l.light.kind = LightKind::Point;
            l.light.position = Vec3::new(k as f32 - 3.0, 1.0, 0.0);
            l.brightness = k as f32;
            lights.push(l);
        }
        let mut stats = ShadowStats::default();
        let p = plan(&view(), &lights, &[], &ShadowSettings::default(), |_| false, &mut stats);
        assert_eq!(p.lights.len(), MAX_VOLUME_LIGHTS);
        assert_eq!(p.lights[0].entity, e[0], "the sun keeps channel 0");
        assert_eq!(p.overflow_lights.len(), 3);
        assert_eq!(p.lights.iter().map(|l| l.channel).collect::<Vec<_>>(), [0, 1, 2, 3]);
    }

    #[test]
    fn layers_distance_range_and_dynamic_updates_cull() {
        let e = entities(6);
        let mut lamp = sun(e[0]);
        lamp.light.kind = LightKind::Point;
        lamp.light.position = Vec3::new(0., 2., 0.);
        lamp.light.range = 5.0;
        lamp.shadow.max_distance = 30.0;
        lamp.shadow.caster_layers = 0b10;
        lamp.shadow.dynamic_updates = false;
        let mut on_layer = caster(e[1], Vec3::ZERO, false);
        on_layer.layers = 0b10;
        let off_layer = caster(e[2], Vec3::X, false);
        let mut far_away = on_layer;
        far_away.entity = e[3];
        far_away.model = Mat4::from_translation(Vec3::new(50., 0., 0.));
        let mut animated = on_layer;
        animated.entity = e[4];
        animated.dynamic = true;
        let mut stats = ShadowStats::default();
        let p = plan(
            &view(),
            &[lamp],
            &[on_layer, off_layer, far_away, animated],
            &ShadowSettings::default(),
            |_| false,
            &mut stats,
        );
        assert_eq!(p.lights[0].casters, vec![0]);
        assert_eq!((stats.culled_layers, stats.culled_light, stats.culled_dynamic), (1, 1, 1));
    }

    #[test]
    fn soft_shadows_plan_weighted_samples() {
        let e = entities(2);
        let mut l = sun(e[0]);
        l.shadow.soft = kit_gamesys::SoftShadow { enabled: true, light_size: 2.0, samples: 4 };
        l.shadow.intensity = 0.8;
        let mut stats = ShadowStats::default();
        let p =
            plan(&view(), &[l], &[caster(e[1], Vec3::ZERO, false)], &ShadowSettings::default(), |_| false, &mut stats);
        let samples = &p.lights[0].samples;
        assert_eq!(samples.len(), 4);
        assert!((samples.iter().map(|s| s.weight).sum::<f32>() - 0.8).abs() < 1e-6);
        assert_ne!(samples[0].statics.key, samples[1].statics.key);
    }
}
