//! Shared scene-light extraction for Kit renderers.

use glam::Vec3;
use kit_ecs::World;
use kit_gamesys::{Light, LightKind};
use kit_scene::GlobalTransform;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectionalLight {
    pub direction: Vec3,
    pub color: Vec3,
}

impl Default for DirectionalLight {
    fn default() -> Self {
        Self { direction: Vec3::new(-0.45, -0.8, -0.4).normalize(), color: Vec3::splat(1.05) }
    }
}

/// Maximum number of additional lights evaluated per shaded pixel.
pub const MAX_LIGHTS: usize = 8;

#[derive(Clone, Copy, Debug)]
pub struct SceneLight {
    pub kind: LightKind,
    pub position: Vec3,
    pub direction: Vec3,
    pub color: Vec3,
    pub range: f32,
    pub cone_angle: f32,
    pub cast_shadows: bool,
    pub cast_rays: bool,
}

pub fn active_lights(world: &World) -> Vec<SceneLight> {
    let Some(lights) = world.storage::<Light>() else { return Vec::new() };
    lights
        .iter()
        .filter_map(|(entity, light)| {
            if !kit_scene::is_active(world, entity) || kit_gamesys::feature_disabled(world, entity, "Light") {
                return None;
            }
            let transform = world.get::<GlobalTransform>(entity).map(|t| t.0).unwrap_or_default();
            Some(SceneLight {
                kind: light.kind,
                position: transform.w_axis.truncate(),
                direction: transform.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z),
                color: light.color * light.intensity.max(0.0),
                range: light.range.max(0.1),
                cone_angle: light.cone_angle.clamp(1.0, 170.0),
                cast_shadows: light.cast_shadows,
                cast_rays: light.cast_rays,
            })
        })
        .collect()
}

/// The principal directional light, used by the renderer, water and fog.
pub fn directional(lights: &[SceneLight]) -> Option<usize> {
    lights
        .iter()
        .position(|l| l.kind == LightKind::Directional && l.cast_shadows && l.color.max_element() > 0.0)
        .or_else(|| lights.iter().position(|l| l.kind == LightKind::Directional))
}

pub fn extract(world: &World) -> DirectionalLight {
    let lights = active_lights(world);
    primary(&lights)
}

pub fn primary(lights: &[SceneLight]) -> DirectionalLight {
    if let Some(i) = directional(lights) {
        let light = lights[i];
        DirectionalLight { direction: light.direction, color: light.color }
    } else if lights.is_empty() {
        DirectionalLight::default()
    } else {
        DirectionalLight { color: Vec3::ZERO, ..Default::default() }
    }
}

pub const SHADOW_MAP_SIZE: u32 = 2048;

/// Renderer-owned directional shadow-map configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShadowMapSettings {
    pub size: u32,
}

impl Default for ShadowMapSettings {
    fn default() -> Self {
        Self { size: SHADOW_MAP_SIZE }
    }
}
