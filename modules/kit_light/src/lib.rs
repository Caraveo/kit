//! Shared scene-light extraction for Kit renderers.

use glam::Vec3;
use kit_ecs::{Entity, World};
use kit_gamesys::{Light, LightKind, LightShadow, SceneShadowTechnique, ShadowSettings, ShadowTechnique};
use kit_scene::GlobalTransform;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectionalLight {
    pub direction: Vec3,
    pub color: Vec3,
    pub cast_volumetric_shadows: bool,
    pub shadow_strength: f32,
    pub volumetric_shadow_strength: f32,
}

impl Default for DirectionalLight {
    fn default() -> Self {
        Self {
            direction: Vec3::new(-0.45, -0.8, -0.4).normalize(),
            color: Vec3::splat(1.05),
            cast_volumetric_shadows: false,
            shadow_strength: 1.0,
            volumetric_shadow_strength: 1.0,
        }
    }
}

/// Maximum number of additional lights evaluated per shaded pixel.
pub const MAX_LIGHTS: usize = 8;

/// The shadow technique a light actually uses this frame, after the scene
/// default and per-light override are applied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ResolvedShadow {
    #[default]
    None,
    /// The classic per-light switches (`cast_shadows` shadow map and/or
    /// `cast_rays` Radiant Shadow).
    Classic,
    ShadowMap,
    Volume,
    RayTraced,
}

/// Apply the scene default to a light's technique and return what it uses
/// plus the effective classic switches (`cast_shadows`, `cast_rays`).
///
/// A volume-shadowed light keeps its shadow map only when it also shadows
/// volumetric fog, which samples that map.
pub fn resolve_shadow(light: &Light, settings: &ShadowSettings) -> (ResolvedShadow, bool, bool) {
    let technique = match light.shadow.technique {
        ShadowTechnique::Inherit => match settings.technique {
            SceneShadowTechnique::PerLight => return (ResolvedShadow::Classic, light.cast_shadows, light.cast_rays),
            SceneShadowTechnique::Disabled => ShadowTechnique::Disabled,
            SceneShadowTechnique::ShadowMap => ShadowTechnique::ShadowMap,
            SceneShadowTechnique::Volume => ShadowTechnique::Volume,
            SceneShadowTechnique::RayTraced => ShadowTechnique::RayTraced,
        },
        other => other,
    };
    match technique {
        ShadowTechnique::Disabled | ShadowTechnique::Inherit => (ResolvedShadow::None, false, false),
        _ if !light.cast_shadows => (ResolvedShadow::None, false, false),
        ShadowTechnique::ShadowMap => (ResolvedShadow::ShadowMap, true, false),
        ShadowTechnique::RayTraced => (ResolvedShadow::RayTraced, true, true),
        ShadowTechnique::Volume => (ResolvedShadow::Volume, light.cast_volumetric_shadows, false),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SceneLight {
    pub entity: Entity,
    pub kind: LightKind,
    pub position: Vec3,
    pub direction: Vec3,
    pub color: Vec3,
    pub range: f32,
    pub cone_angle: f32,
    pub cast_shadows: bool,
    pub cast_rays: bool,
    pub cast_volumetric_shadows: bool,
    pub shadow_bias: f32,
    pub shadow_strength: f32,
    pub volumetric_shadow_strength: f32,
    pub technique: ResolvedShadow,
    pub shadow: LightShadow,
}

impl SceneLight {
    /// Whether this light's direct shadows come from stencil shadow volumes.
    pub fn volume_shadows(&self) -> bool {
        self.technique == ResolvedShadow::Volume && self.color.max_element() > 0.0
    }
}

pub fn active_lights(world: &World) -> Vec<SceneLight> {
    let Some(lights) = world.storage::<Light>() else { return Vec::new() };
    let settings = kit_gamesys::shadow::shadow_settings(world);
    lights
        .iter()
        .filter_map(|(entity, light)| {
            if !kit_scene::is_active(world, entity) || kit_gamesys::feature_disabled(world, entity, "Light") {
                return None;
            }
            let transform = world.get::<GlobalTransform>(entity).map(|t| t.0).unwrap_or_default();
            let (technique, cast_shadows, cast_rays) = resolve_shadow(light, &settings);
            Some(SceneLight {
                entity,
                kind: light.kind,
                position: transform.w_axis.truncate(),
                direction: transform.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z),
                color: light.color * light.intensity.max(0.0),
                range: light.range.max(0.1),
                cone_angle: light.cone_angle.clamp(1.0, 170.0),
                cast_shadows,
                cast_rays,
                cast_volumetric_shadows: light.cast_volumetric_shadows,
                shadow_bias: light.shadow_bias.clamp(0.001, 0.5),
                shadow_strength: light.shadow_strength.clamp(0.0, 4.0),
                volumetric_shadow_strength: light.volumetric_shadow_strength.clamp(0.0, 8.0),
                technique,
                shadow: light.shadow,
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
        DirectionalLight {
            direction: light.direction,
            color: light.color,
            cast_volumetric_shadows: light.cast_volumetric_shadows,
            shadow_strength: light.shadow_strength,
            volumetric_shadow_strength: light.volumetric_shadow_strength,
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_lights_keep_their_switches() {
        let light = Light { cast_shadows: false, cast_rays: true, ..Default::default() };
        assert_eq!(resolve_shadow(&light, &ShadowSettings::default()), (ResolvedShadow::Classic, false, true));
    }

    #[test]
    fn overrides_and_scene_defaults_resolve() {
        let mut light = Light::default();
        let volume_scene = ShadowSettings { technique: SceneShadowTechnique::Volume, ..Default::default() };
        assert_eq!(resolve_shadow(&light, &volume_scene).0, ResolvedShadow::Volume);
        // A volume light drops its shadow map unless fog needs it.
        assert!(!resolve_shadow(&light, &volume_scene).1);
        light.cast_volumetric_shadows = true;
        assert!(resolve_shadow(&light, &volume_scene).1);
        light.shadow.technique = ShadowTechnique::ShadowMap;
        assert_eq!(resolve_shadow(&light, &volume_scene), (ResolvedShadow::ShadowMap, true, false));
        light.shadow.technique = ShadowTechnique::Disabled;
        assert_eq!(resolve_shadow(&light, &volume_scene), (ResolvedShadow::None, false, false));
        light.shadow.technique = ShadowTechnique::Volume;
        light.cast_shadows = false;
        assert_eq!(resolve_shadow(&light, &ShadowSettings::default()).0, ResolvedShadow::None);
    }
}
