//! # kit_shadow
//!
//! Geometric stencil shadow volumes for Kit's native Vulkan renderer —
//! exact, resolution-independent hard shadows from directional, point and
//! spot lights, rendered with the Z-fail algorithm ("Carmack's reverse")
//! and Z-pass where it is provably equivalent. This is *not* volumetric
//! lighting: it shadows surfaces, it does not light fog.
//!
//! Pipeline per view (see `ARCHITECTURE.md` next to this crate):
//!
//! 1. **Plan** ([`plan`]): pick up to four volume lights (one shadow-mask
//!    channel each), cull casters by layer, light range/cone, distance,
//!    size and (for uncached casters) the view frustum, decide Z-pass or
//!    Z-fail per caster, and split casters into cached static sets and
//!    per-frame dynamic sets.
//! 2. **Extrude** (`extrude.wgsl`, compute): per caster, find light-facing
//!    triangles and silhouette edges from cached [`adjacency`] and append
//!    caps and sides to a pooled GPU buffer with per-set indirect draws.
//!    Static sets are only regenerated when their key changes.
//! 3. **Prepass**: the renderer draws opaque receivers' depth with an
//!    infinite-far projection into this module's depth/stencil target.
//! 4. **Stencil**: per light (and per area-light sample), volumes are drawn
//!    with color and depth writes off; back faces increment and front faces
//!    decrement on depth fail (Z-fail) or the inverse on depth pass.
//! 5. **Mask**: a full-screen pass subtracts the light's shadow intensity
//!    from its mask channel wherever the stencil count is non-zero. The
//!    forward pass multiplies only that light's direct term by the mask, so
//!    ambient and other lights are untouched.

pub mod adjacency;
pub mod cull;
pub mod plan;
pub mod stats;
pub mod volume;
#[cfg(feature = "vulkan")]
pub mod vulkan;

pub use adjacency::{Adjacency, AdjacencyReport, Edge, terrain_lod_indices};
pub use plan::{Caster, MAX_VOLUME_LIGHTS, Plan, PlanLight, PlanView, terrain_stride};
pub use stats::ShadowStats;
pub use volume::{ExtrudeParams, LightSource, VolumeMesh, extrude};

use kit_ecs::{Entity, World};
use kit_gamesys::{Light, ShadowCaster, ShadowSettings, ShadowTechnique};

/// The GPU extrusion compute shader (WGSL).
pub const EXTRUDE_WGSL: &str = include_str!("extrude.wgsl");
/// Volume, mask and debug graphics shaders (WGSL).
pub const VOLUME_WGSL: &str = include_str!("volume.wgsl");

/// Runtime API: choose a light's shadow technique. Returns `false` when the
/// entity has no light.
pub fn set_light_technique(world: &mut World, light: Entity, technique: ShadowTechnique) -> bool {
    match world.get_mut::<Light>(light) {
        Some(mut l) => {
            l.shadow.technique = technique;
            true
        }
        None => false,
    }
}

/// Runtime API: the scene-wide shadow settings, creating them on `holder`
/// if the scene has none.
pub fn scene_settings_mut(world: &mut World, holder: Entity) -> ShadowSettings {
    if world.get::<ShadowSettings>(holder).is_none() {
        let current = kit_gamesys::shadow::shadow_settings(world);
        world.insert(holder, current);
    }
    *world.get::<ShadowSettings>(holder).unwrap()
}

/// Runtime API: set whether an object casts and receives shadows.
pub fn set_caster(world: &mut World, e: Entity, cast: bool, receive: bool) {
    let current = kit_gamesys::shadow::shadow_caster(world, e);
    world.insert(e, ShadowCaster { cast, receive, ..current });
}

#[cfg(test)]
mod shader_tests {
    fn validate(source: &str, label: &str) {
        let module =
            naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{label}: {}", e.emit_to_string(source)));
        let info =
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::IMMEDIATES)
                .validate(&module)
                .unwrap_or_else(|e| panic!("{label}: {}", e.emit_to_string(source)));
        let options = naga::back::spv::Options { lang_version: (1, 3), ..Default::default() };
        naga::back::spv::write_vec(&module, &info, &options, None).unwrap_or_else(|e| panic!("{label}: {e}"));
    }

    #[test]
    fn shaders_compile_to_spirv() {
        validate(super::EXTRUDE_WGSL, "extrude");
        validate(super::VOLUME_WGSL, "volume");
    }

    #[test]
    fn gpu_job_layout_matches_the_shader() {
        // mat4 + 2 vec4 + 2 uvec4 = 128 bytes (std430).
        #[cfg(feature = "vulkan")]
        assert_eq!(std::mem::size_of::<crate::vulkan::GpuJob>(), 128);
    }
}

#[cfg(test)]
mod api_tests {
    use super::*;

    #[test]
    fn runtime_api_edits_components() {
        let mut w = World::new();
        let sun = w.spawn();
        w.insert(sun, Light::default());
        assert!(set_light_technique(&mut w, sun, ShadowTechnique::Volume));
        assert_eq!(w.get::<Light>(sun).unwrap().shadow.technique, ShadowTechnique::Volume);
        let rock = w.spawn();
        assert!(!set_light_technique(&mut w, rock, ShadowTechnique::Volume));
        set_caster(&mut w, rock, false, true);
        assert!(!w.get::<ShadowCaster>(rock).unwrap().cast);
        let settings = scene_settings_mut(&mut w, sun);
        assert_eq!(settings, ShadowSettings::default());
    }
}
