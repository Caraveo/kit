//! Shadow configuration shared by every renderer: per-light settings
//! ([`LightShadow`], stored on [`Light`](crate::Light)), per-object caster and
//! receiver flags ([`ShadowCaster`]) and scene-wide defaults
//! ([`ShadowSettings`]). Everything here is plain serialized data, so scene
//! files, Fabs, undo/redo and scripts all see it; `kit_shadow` and the
//! renderers decide what it means on the GPU.

use serde::{Deserialize, Serialize};

/// Layer bit every object is on unless a [`ShadowCaster`] says otherwise.
pub const DEFAULT_SHADOW_LAYER: u32 = 1;
/// Shadow layers are 16 bits wide so they round-trip exactly through the
/// float-encoded per-draw data the shaders receive.
pub const ALL_SHADOW_LAYERS: u32 = 0xFFFF;

/// How a light's direct-light shadows are computed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowTechnique {
    /// Use the scene's [`ShadowSettings::technique`].
    #[default]
    Inherit,
    /// The light casts no shadows.
    Disabled,
    /// The renderer's depth shadow map (directional and spot lights).
    ShadowMap,
    /// Geometric stencil shadow volumes (Z-fail): exact hard shadows from
    /// every light kind, no shadow-map resolution limits.
    Volume,
    /// Hardware ray-query visibility when the GPU supports it; otherwise the
    /// shadow map.
    RayTraced,
}

impl ShadowTechnique {
    pub const ALL: [ShadowTechnique; 5] = [
        ShadowTechnique::Inherit,
        ShadowTechnique::Disabled,
        ShadowTechnique::ShadowMap,
        ShadowTechnique::Volume,
        ShadowTechnique::RayTraced,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ShadowTechnique::Inherit => "Scene default",
            ShadowTechnique::Disabled => "Disabled",
            ShadowTechnique::ShadowMap => "Shadow Mapping",
            ShadowTechnique::Volume => "Volumetric (stencil volumes)",
            ShadowTechnique::RayTraced => "Ray-Traced (Radiant)",
        }
    }

    /// Parse the names scripts use (`"Volume"`, `"ShadowMap"`, ...).
    pub fn parse(name: &str) -> Option<Self> {
        let key: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        Some(match key.as_str() {
            "inherit" | "default" | "scenedefault" => ShadowTechnique::Inherit,
            "disabled" | "none" | "off" => ShadowTechnique::Disabled,
            "shadowmap" | "shadowmapping" | "map" => ShadowTechnique::ShadowMap,
            "volume" | "volumes" | "volumetric" | "stencil" | "shadowvolume" => ShadowTechnique::Volume,
            "raytraced" | "ray" | "rays" | "radiant" => ShadowTechnique::RayTraced,
            _ => return None,
        })
    }

    pub fn script_name(self) -> &'static str {
        match self {
            ShadowTechnique::Inherit => "Inherit",
            ShadowTechnique::Disabled => "Disabled",
            ShadowTechnique::ShadowMap => "ShadowMap",
            ShadowTechnique::Volume => "Volume",
            ShadowTechnique::RayTraced => "RayTraced",
        }
    }
}

/// The scene-wide default technique.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneShadowTechnique {
    /// Each light's own `cast_shadows` / `cast_rays` switches, as in earlier
    /// Kit versions (shadow map plus optional Radiant Shadow).
    #[default]
    PerLight,
    Disabled,
    ShadowMap,
    Volume,
    RayTraced,
}

impl SceneShadowTechnique {
    pub const ALL: [SceneShadowTechnique; 5] = [
        SceneShadowTechnique::PerLight,
        SceneShadowTechnique::Disabled,
        SceneShadowTechnique::ShadowMap,
        SceneShadowTechnique::Volume,
        SceneShadowTechnique::RayTraced,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SceneShadowTechnique::PerLight => "Per light (classic)",
            SceneShadowTechnique::Disabled => "Disabled",
            SceneShadowTechnique::ShadowMap => "Shadow Mapping",
            SceneShadowTechnique::Volume => "Volumetric (stencil volumes)",
            SceneShadowTechnique::RayTraced => "Ray-Traced (Radiant)",
        }
    }
}

/// Trades shadow-volume cost for accuracy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowQuality {
    /// Coarse terrain casters (every 4th sample) and aggressive small-caster culling.
    Low,
    /// Every 2nd terrain sample; small distant casters are skipped.
    Medium,
    /// Full-resolution casters.
    #[default]
    High,
}

impl ShadowQuality {
    pub const ALL: [ShadowQuality; 3] = [ShadowQuality::Low, ShadowQuality::Medium, ShadowQuality::High];

    pub fn label(self) -> &'static str {
        match self {
            ShadowQuality::Low => "Low",
            ShadowQuality::Medium => "Medium",
            ShadowQuality::High => "High",
        }
    }
}

/// Editor visualizations of a light's shadow volumes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowDebug {
    #[default]
    Off,
    /// The closed volumes as see-through geometry.
    Volumes,
    /// The volumes as wireframe (see-through when the GPU lacks line fill).
    Wireframe,
    /// Silhouette edges relative to the light.
    Silhouettes,
    /// Caster triangles facing the light.
    FrontFaces,
    /// Caster triangles facing away from the light.
    BackFaces,
    /// Extrusion rays from the silhouette away from the light.
    Extrusion,
    /// Pixels the stencil test found inside a volume.
    Stencil,
    /// Bounding boxes of the casters this light uses.
    Bounds,
    /// The light's range sphere or cone.
    Influence,
}

impl ShadowDebug {
    pub const ALL: [ShadowDebug; 10] = [
        ShadowDebug::Off,
        ShadowDebug::Volumes,
        ShadowDebug::Wireframe,
        ShadowDebug::Silhouettes,
        ShadowDebug::FrontFaces,
        ShadowDebug::BackFaces,
        ShadowDebug::Extrusion,
        ShadowDebug::Stencil,
        ShadowDebug::Bounds,
        ShadowDebug::Influence,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ShadowDebug::Off => "Off",
            ShadowDebug::Volumes => "Shadow volumes",
            ShadowDebug::Wireframe => "Volume wireframe",
            ShadowDebug::Silhouettes => "Silhouette edges",
            ShadowDebug::FrontFaces => "Light-facing triangles",
            ShadowDebug::BackFaces => "Back-facing triangles",
            ShadowDebug::Extrusion => "Extrusion",
            ShadowDebug::Stencil => "Stencil coverage",
            ShadowDebug::Bounds => "Caster bounds",
            ShadowDebug::Influence => "Light influence",
        }
    }
}

/// Optional softening of shadow-volume edges by sampling an area light: the
/// volumes are rendered from several points on a disc of `light_size`
/// around the light and the stencil coverage of each sample is averaged in
/// the shadow mask. The penumbra widens with distance from the caster, so
/// contact hardening comes for free. Off (hard shadows) by default.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoftShadow {
    pub enabled: bool,
    /// Diameter of the emitting disc in world units (point and spot
    /// lights), or its angular diameter in degrees (directional lights).
    pub light_size: f32,
    /// Light positions sampled per frame (2..=8).
    pub samples: u32,
}

impl Default for SoftShadow {
    fn default() -> Self {
        Self { enabled: false, light_size: 0.25, samples: 4 }
    }
}

/// Per-light shadow settings (the "Shadows" part of the Light inspector).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LightShadow {
    pub technique: ShadowTechnique,
    /// 0 = shadows have no effect, 1 = shadowed pixels receive no direct light.
    pub intensity: f32,
    /// Casters farther than this from the camera are ignored (0 = no limit).
    pub max_distance: f32,
    /// Length of finite volumes; 0 extrudes to infinity (the default, exact).
    pub extrusion_distance: f32,
    pub quality: ShadowQuality,
    /// Moving, animated and deformed casters update every frame. Off: only
    /// static geometry casts this light's volumes (cheapest).
    pub dynamic_updates: bool,
    /// Keep the volumes of unchanged static casters on the GPU between
    /// frames instead of regenerating them.
    pub static_caching: bool,
    /// Objects on any of these layers cast this light's shadows.
    pub caster_layers: u32,
    /// Objects on any of these layers receive this light's shadows.
    pub receiver_layers: u32,
    /// Pushes volumes away from the light (world units) so lit surfaces never
    /// shadow themselves.
    pub volume_bias: f32,
    pub debug: ShadowDebug,
    pub soft: SoftShadow,
}

impl Default for LightShadow {
    fn default() -> Self {
        Self {
            technique: ShadowTechnique::Inherit,
            intensity: 1.0,
            max_distance: 0.0,
            extrusion_distance: 0.0,
            quality: ShadowQuality::High,
            dynamic_updates: true,
            static_caching: true,
            caster_layers: ALL_SHADOW_LAYERS,
            receiver_layers: ALL_SHADOW_LAYERS,
            volume_bias: 0.01,
            debug: ShadowDebug::Off,
            soft: SoftShadow::default(),
        }
    }
}

/// Per-object shadow participation. Objects without one cast and receive on
/// the default layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShadowCaster {
    pub cast: bool,
    pub receive: bool,
    /// 16 layer bits (see [`ALL_SHADOW_LAYERS`]).
    pub layers: u32,
}

impl Default for ShadowCaster {
    fn default() -> Self {
        Self { cast: true, receive: true, layers: DEFAULT_SHADOW_LAYER }
    }
}

impl ShadowCaster {
    /// Layers this object receives on (0 when it receives nothing).
    pub fn receiver_layers(&self) -> u32 {
        if self.receive { self.layers & ALL_SHADOW_LAYERS } else { 0 }
    }
    pub fn caster_layers(&self) -> u32 {
        if self.cast { self.layers & ALL_SHADOW_LAYERS } else { 0 }
    }
}

/// Scene-wide shadow defaults. Put one on any object (the first active one
/// wins); without one, every light keeps its classic per-light behavior.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShadowSettings {
    pub technique: SceneShadowTechnique,
    /// Lights per view that may use shadow volumes (1..=4, one shadow-mask
    /// channel each); further volume lights render without direct shadows.
    pub max_volume_lights: u32,
    /// GPU budget for generated volume geometry, in vertices (16 bytes each).
    pub vertex_budget: u32,
    /// Casters considered per light and view, nearest first.
    pub caster_budget: u32,
}

impl Default for ShadowSettings {
    fn default() -> Self {
        Self {
            technique: SceneShadowTechnique::PerLight,
            max_volume_lights: 4,
            vertex_budget: 4 << 20,
            caster_budget: 2048,
        }
    }
}

/// The scene's shadow settings: the first active [`ShadowSettings`] in
/// hierarchy order, or the defaults.
pub fn shadow_settings(world: &kit_ecs::World) -> ShadowSettings {
    let Some(settings) = world.storage::<ShadowSettings>() else { return ShadowSettings::default() };
    for root in kit_scene::roots(world) {
        for e in kit_scene::descendants_and_self(world, root) {
            if let Some(s) = settings.get(e) {
                if crate::component_enabled(world, e, "ShadowSettings") {
                    return *s;
                }
            }
        }
    }
    ShadowSettings::default()
}

/// Shadow participation of an entity (defaults when it has no component or
/// its Shadows component is disabled).
pub fn shadow_caster(world: &kit_ecs::World, e: kit_ecs::Entity) -> ShadowCaster {
    if crate::feature_disabled(world, e, "Shadows") {
        return ShadowCaster::default();
    }
    world.get::<ShadowCaster>(e).map(|c| *c).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn technique_names_round_trip_for_scripts() {
        for t in ShadowTechnique::ALL {
            assert_eq!(ShadowTechnique::parse(t.script_name()), Some(t));
        }
        assert_eq!(ShadowTechnique::parse("shadow volume"), Some(ShadowTechnique::Volume));
        assert_eq!(ShadowTechnique::parse("nope"), None);
    }

    #[test]
    fn older_lights_deserialize_with_classic_shadow_defaults() {
        let light: crate::Light = serde_json::from_str(r#"{"kind":"point","cast_shadows":true}"#).unwrap();
        assert_eq!(light.shadow, LightShadow::default());
        assert_eq!(light.shadow.technique, ShadowTechnique::Inherit);
        let json = serde_json::to_string(&light).unwrap();
        let back: crate::Light = serde_json::from_str(&json).unwrap();
        assert_eq!(back, light);
    }

    #[test]
    fn caster_layers_respect_cast_and_receive() {
        let c = ShadowCaster { cast: false, receive: true, layers: 0b101 };
        assert_eq!(c.caster_layers(), 0);
        assert_eq!(c.receiver_layers(), 0b101);
        assert_eq!(ShadowCaster { layers: u32::MAX, ..Default::default() }.receiver_layers(), ALL_SHADOW_LAYERS);
    }
}
