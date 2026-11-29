//! What to draw, independent of the GPU API: the per-frame uniforms and a
//! draw list (models, imported meshes, terrain, sprites) in the order the
//! renderer must issue them. The Vulkan renderer and the web player
//! (WebGPU) both consume this, so they draw the same thing.

use crate::meshes::MeshData;
use crate::model_asset::{self, Material, ModelAsset};
use crate::{GridPlane, SkyFrame, View, is_model_bundle, srgb_to_linear};
use anyhow::{Context, Result};
use glam::{Mat4, Vec3, Vec4};
use kit_ecs::{Entity, World};
use kit_gamesys::{MeshKind, Model, Sprite, Terrain};
use kit_resource::Resources;
use kit_scene::GlobalTransform;
use std::collections::HashMap;
use std::path::Path;

/// Per-frame shader uniforms (`Frame` in shaders.wgsl).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FrameUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 4],
    pub light_dir: [f32; 4],
    pub light_color: [f32; 4],
    pub params: [f32; 4],
    pub inv_view_proj: [[f32; 4]; 4],
    pub lights: [[[f32; 4]; 4]; kit_light::MAX_LIGHTS],
    pub shadow_view_proj: [[f32; 4]; 4],
    pub sky_top: [f32; 4],
    pub sky_horizon: [f32; 4],
    pub sky_bottom: [f32; 4],
    pub sky_sun: [f32; 4],
    /// x: primary light casts rays, y: ray-query visibility is usable,
    /// z: Radiant Shadow bias, w: Radiant Shadow strength.
    pub ray_flags: [f32; 4],
    /// x: primary light casts volumetric shadows.
    pub volumetric_flags: [f32; 4],
    /// Stencil shadow volumes: x mask valid, y primary light's mask channel
    /// (-1 none), z primary light's receiver layers. Extra lights carry
    /// their channel and receiver layers in `lights[i][3][2..4]`.
    pub volume: [f32; 4],
}

/// Per-draw shader data (`Push` in shaders.wgsl).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct DrawUniforms {
    pub model: [[f32; 4]; 4],
    pub color: [f32; 4],
    pub extra: [f32; 4],
    pub surface: [f32; 4],
    pub emission: [f32; 4],
}

pub fn frame_uniforms(world: &World, view: &View) -> FrameUniforms {
    use kit_gamesys::LightKind;
    let lights = kit_light::active_lights(world);
    let primary = kit_light::primary(&lights);
    let primary_index = kit_light::directional(&lights);
    let mut gpu_lights = [[[0.0; 4]; 4]; kit_light::MAX_LIGHTS];
    for (slot, (_, light)) in
        gpu_lights.iter_mut().zip(lights.iter().enumerate().filter(|(i, _)| Some(*i) != primary_index))
    {
        let (kind, outer) = match light.kind {
            LightKind::Directional => (1.0, 0.0),
            LightKind::Point => (2.0, 0.0),
            LightKind::Spot => (3.0, (light.cone_angle.to_radians() * 0.5).cos()),
        };
        *slot = [
            light.position.extend(light.range).into(),
            light.direction.extend(outer).into(),
            light.color.extend(kind + if light.cast_rays { 0.5 } else { 0.0 }).into(),
            [light.shadow_bias, light.shadow_strength, -1.0, 0.0],
        ];
    }
    let sky = world.try_resource::<SkyFrame>().map(|sky| *sky).unwrap_or_default();
    FrameUniforms {
        view_proj: view.view_proj().to_cols_array_2d(),
        camera_pos: view.camera_pos.extend(1.0).into(),
        light_dir: primary.direction.extend(0.0).into(),
        light_color: primary.color.extend(1.0).into(),
        params: [
            view.lighting as u32 as f32,
            view.time,
            if view.grid == Some(GridPlane::XY) { 1.0 } else { 0.0 },
            view.grid_fade,
        ],
        inv_view_proj: view.view_proj().inverse().to_cols_array_2d(),
        lights: gpu_lights,
        shadow_view_proj: Mat4::ZERO.to_cols_array_2d(),
        sky_top: sky.top.extend(sky.enabled as u32 as f32).into(),
        sky_horizon: sky.horizon.extend(sky.stars).into(),
        sky_bottom: sky.bottom.extend(sky.intensity).into(),
        sky_sun: sky.sun_direction.extend(sky.mode as f32).into(),
        ray_flags: [
            primary_index.map(|i| lights[i].cast_rays).unwrap_or(false) as u32 as f32,
            0.0,
            primary_index.map(|i| lights[i].shadow_bias).unwrap_or(0.02),
            primary_index.map(|i| lights[i].shadow_strength).unwrap_or(1.0),
        ],
        volumetric_flags: [primary_index
            .map(|i| lights[i].cast_volumetric_shadows)
            .unwrap_or(false) as u32 as f32,
            primary_index.map(|i| lights[i].volumetric_shadow_strength).unwrap_or(1.0),
            0.0,
            0.0],
        volume: [0.0, -1.0, 0.0, 0.0],
    }
}

/// Point the shader at the shadow-mask channels of volume-shadowed lights
/// (`channels`: light entity → channel). Uses the same light order as
/// [`frame_uniforms`].
pub fn apply_volume_channels(uniforms: &mut FrameUniforms, world: &World, channels: &[(Entity, u32)]) {
    let lights = kit_light::active_lights(world);
    let primary_index = kit_light::directional(&lights);
    let channel_of = |e: Entity| channels.iter().find(|(le, _)| *le == e).map(|(_, c)| *c);
    uniforms.volume = [1.0, -1.0, 0.0, 0.0];
    if let Some(i) = primary_index {
        if let Some(c) = channel_of(lights[i].entity) {
            uniforms.volume[1] = c as f32;
            uniforms.volume[2] = lights[i].shadow.receiver_layers as f32;
        }
    }
    for (slot, light) in
        uniforms.lights.iter_mut().zip(lights.iter().enumerate().filter(|(i, _)| Some(*i) != primary_index).map(|(_, l)| l))
    {
        if let Some(c) = channel_of(light.entity) {
            slot[3][2] = c as f32;
            slot[3][3] = light.shadow.receiver_layers as f32;
        }
    }
}

/// Shadow layers an entity receives on, as the shader reads them
/// (`Push.surface.w` of lit meshes and terrain).
fn receiver_layers(world: &World, e: Entity) -> f32 {
    kit_gamesys::shadow::shadow_caster(world, e).receiver_layers() as f32
}

/// A range of an imported mesh drawn with one material.
#[derive(Clone, Copy, Debug)]
pub struct MeshPart {
    pub material: usize,
    pub first: u32,
    pub count: u32,
}

/// An imported model (`.kmodel` bundle or `.obj`) loaded on the CPU.
pub struct ImportedGeometry {
    /// Vertices and indices; the GPU renderer may drop these after uploading.
    pub data: MeshData,
    pub asset: Option<ModelAsset>,
    /// Per animation frame: the parts to draw.
    pub frames: Vec<Vec<MeshPart>>,
}

impl ImportedGeometry {
    pub fn load(resources: &Resources, path: &str) -> Result<Self> {
        let mut data = MeshData::default();
        let mut frames = Vec::new();
        let asset = if is_model_bundle(Path::new(path)) {
            let asset = ModelAsset::load(resources, path)?;
            let mut geometry = HashMap::new();
            for frame in &asset.frames {
                let mut parts = Vec::new();
                for (material, file) in frame.iter().enumerate() {
                    let Some(file) = file else { continue };
                    let (first, count) = if let Some(&range) = geometry.get(file) {
                        range
                    } else {
                        let vertices = model_asset::read_frame_vertices(resources, path, file)?;
                        let first = u32::try_from(data.indices.len())?;
                        let count = u32::try_from(vertices.len())?;
                        let end = first.checked_add(count).context("imported mesh exceeds index limits")?;
                        data.vertices.extend(vertices);
                        data.indices.extend(first..end);
                        geometry.insert(file, (first, count));
                        (first, count)
                    };
                    parts.push(MeshPart { material, first, count });
                }
                frames.push(parts);
            }
            Some(asset)
        } else {
            data = crate::obj::parse_obj(&resources.read_text(path)?).with_context(|| format!("loading {path}"))?;
            frames.push(vec![MeshPart { material: 0, first: 0, count: u32::try_from(data.indices.len())? }]);
            None
        };
        anyhow::ensure!(!data.indices.is_empty(), "imported model has no geometry");
        Ok(Self { data, asset, frames })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Geometry {
    Builtin(MeshKind),
    /// GPU-generated lake surface; currently rendered on Vulkan only.
    Water,
    /// An imported model, by its project path.
    Imported(String),
    /// A mesh deformed on the CPU for this entity (see [`Deformed`]).
    Deformed(Entity),
}

/// A mesh a module deformed on the CPU (e.g. a volume rig), drawn instead of
/// the model's imported mesh. Triangle soup: vertices 0..n are the corners.
#[derive(Clone, Debug, Default)]
pub struct DeformedMesh {
    /// Bumped whenever `vertices` (or `colors`) change, so renderers re-upload.
    pub revision: u64,
    pub vertices: Vec<crate::Vertex>,
    /// Per-material ranges, as in the imported model's frame.
    pub parts: Vec<MeshPart>,
    /// Per-vertex colors: when set, the mesh is drawn as a lit colored surface
    /// instead of with its materials (influence previews).
    pub colors: Option<Vec<[f32; 3]>>,
}

impl DeformedMesh {
    /// Vertices in the colored (terrain) layout, when `colors` is set.
    pub fn colored_vertices(&self) -> Option<Vec<crate::TerrainVertex>> {
        let colors = self.colors.as_ref()?;
        Some(
            self.vertices
                .iter()
                .zip(colors)
                .map(|(v, c)| crate::TerrainVertex { pos: v.pos, normal: v.normal, uv: v.uv, color: *c })
                .collect(),
        )
    }
}

/// Deformed meshes by entity (a world resource; modules fill it).
#[derive(Default)]
pub struct Deformed {
    pub meshes: std::collections::HashMap<Entity, DeformedMesh>,
}

/// An editor helper shape, drawn see-through over the scene.
#[derive(Clone, Debug)]
pub struct Overlay {
    pub mesh: MeshKind,
    pub transform: Mat4,
    /// sRGB color with alpha.
    pub color: Vec4,
}

/// Which pipeline a draw uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pass {
    /// Lit mesh, depth-written (wireframe when the view asks for it).
    Opaque,
    /// Lit mesh, alpha-blended, no depth write.
    Blended,
    /// Unlit sprite, alpha-blended.
    Sprite,
    /// Lit surface with per-vertex colors (terrain shader; influence previews).
    Colored,
}

#[derive(Clone, Debug)]
pub struct DrawItem {
    pub geometry: Geometry,
    /// Index range; `count == None` draws the whole mesh.
    pub first: u32,
    pub count: Option<u32>,
    pub pass: Pass,
    /// Texture path; empty = plain white.
    pub texture: String,
    /// Compiled fragment shader asset; empty uses the built-in material.
    pub fragment_shader: String,
    pub uniforms: DrawUniforms,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BatchKey {
    geometry: Geometry,
    first: u32,
    count: Option<u32>,
    pass: Pass,
    texture: String,
    fragment_shader: String,
}

impl From<&DrawItem> for BatchKey {
    fn from(item: &DrawItem) -> Self {
        Self {
            geometry: item.geometry.clone(),
            first: item.first,
            count: item.count,
            pass: item.pass,
            texture: item.texture.clone(),
            fragment_shader: item.fragment_shader.clone(),
        }
    }
}

pub struct DrawBatch {
    pub item: DrawItem,
    pub first_instance: u32,
    pub instance_count: u32,
}

/// Group compatible opaque items; blended items are grouped only when adjacent.
pub fn batches(items: &[DrawItem], reorder: bool) -> (Vec<DrawBatch>, Vec<DrawUniforms>) {
    let mut groups: Vec<(DrawItem, Vec<DrawUniforms>)> = Vec::new();
    let mut indices = HashMap::new();
    for item in items {
        let key = BatchKey::from(item);
        let index = if reorder {
            indices.get(&key).copied()
        } else {
            groups.last().filter(|(last, _)| BatchKey::from(last) == key).map(|_| groups.len() - 1)
        };
        if let Some(index) = index {
            groups[index].1.push(item.uniforms);
        } else {
            if reorder {
                indices.insert(key, groups.len());
            }
            groups.push((item.clone(), vec![item.uniforms]));
        }
    }
    let mut batches = Vec::with_capacity(groups.len());
    let mut instances = Vec::with_capacity(items.len());
    for (item, uniforms) in groups {
        let first_instance = instances.len() as u32;
        let instance_count = uniforms.len() as u32;
        instances.extend(uniforms);
        batches.push(DrawBatch { item, first_instance, instance_count });
    }
    (batches, instances)
}

#[derive(Clone, Debug)]
pub struct TerrainDraw {
    pub entity: Entity,
    pub uniforms: DrawUniforms,
}

/// Everything to draw this frame, in order: opaque models, terrain, then
/// (after the grid) blended models and sprites back to front.
#[derive(Default)]
pub struct DrawList {
    pub opaque: Vec<DrawItem>,
    pub terrains: Vec<TerrainDraw>,
    pub blended: Vec<DrawItem>,
}

fn uniforms(model: Mat4, color: Vec4, extra: [f32; 4], surface: [f32; 4], emission: [f32; 4]) -> DrawUniforms {
    DrawUniforms { model: model.to_cols_array_2d(), color: color.into(), extra, surface, emission }
}

/// Build the draw list. `imported` looks up a loaded imported model by its
/// project path (models that aren't loaded yet are skipped).
pub fn draw_list<'a>(world: &World, view: &View, imported: impl Fn(&str) -> Option<&'a ImportedGeometry>) -> DrawList {
    let mut list = DrawList::default();
    let mut blended: Vec<(f32, DrawItem)> = Vec::new();
    let elapsed = world.try_resource::<kit_core::Time>().map_or(0.0, |time| time.elapsed);
    let deformed = world.try_resource::<Deformed>();
    let deformed = deformed.as_deref();
    if let Some(models) = world.storage::<Model>() {
        for (e, model) in models.iter().filter(|(e, model)| model.visible && kit_gamesys::component_enabled(world, *e, "Model")) {
            let Some(transform) = world.get::<GlobalTransform>(e).map(|g| g.0) else { continue };
            let selected = view.selected.contains(&e) as u32 as f32;
            let ghost = view.ghosts.contains(&e);
            let receive = receiver_layers(world, e);
            let mut part = |geometry: Geometry, first, count, material: Option<&Material>| {
                let mut color = srgb_to_linear(model.color);
                let mut texture = model.texture.clone();
                let mut unlit = model.unlit;
                if ghost {
                    color.w *= 0.32;
                }
                let mut blend = color.w < 0.999;
                let mut cutoff = 0.0;
                let mut double_sided = view.wireframe;
                if let Some(material) = material {
                    color *= Vec4::from_array(material.color);
                    if model.texture.is_empty() {
                        if let Some(name) = &material.texture {
                            texture = model_asset::sibling(&model.mesh_asset, name);
                        }
                    }
                    unlit |= material.unlit;
                    blend |= material.blended;
                    cutoff = material.cutoff;
                    double_sided |= material.double_sided;
                }
                let item = DrawItem {
                    geometry,
                    first,
                    count,
                    pass: Pass::Opaque,
                    texture,
                    fragment_shader: model.fragment_shader.clone(),
                    uniforms: uniforms(
                        transform,
                        color,
                        [-(double_sided as u32 as f32), -cutoff, selected, unlit as u32 as f32],
                        material.map_or([0.0, 0.0, 0.0, receive], |m| [m.roughness, m.metallic, 1.0, receive]),
                        material.map_or([0.0; 4], |m| [m.emission[0], m.emission[1], m.emission[2], 0.0]),
                    ),
                };
                if blend && !view.wireframe {
                    // Transparent surfaces would read the shadow mask of
                    // what is behind them: they do not receive volumes.
                    let mut item = DrawItem { pass: Pass::Blended, ..item };
                    item.uniforms.surface[3] = 0.0;
                    blended.push(((view.view * transform.w_axis).z, item));
                } else {
                    list.opaque.push(item);
                }
            };
            if let Some(mesh) = deformed.and_then(|d| d.meshes.get(&e)) {
                if mesh.colors.is_some() {
                    list.opaque.push(DrawItem {
                        geometry: Geometry::Deformed(e),
                        first: 0,
                        count: None,
                        pass: Pass::Colored,
                        texture: String::new(),
                        fragment_shader: String::new(),
                        uniforms: uniforms(transform, Vec4::ONE, [0.0, 0.0, selected, 0.0], [0.0, 0.0, 0.0, receive], [0.0; 4]),
                    });
                } else {
                    let asset = imported(&model.mesh_asset).and_then(|g| g.asset.as_ref());
                    for range in &mesh.parts {
                        let material = asset.and_then(|a| a.materials.get(range.material));
                        part(Geometry::Deformed(e), range.first, Some(range.count), material);
                    }
                }
            } else if model.mesh_asset.is_empty() {
                part(Geometry::Builtin(model.mesh), 0, None, None);
            } else if let Some(geometry) = imported(&model.mesh_asset) {
                let frame = geometry.asset.as_ref().filter(|_| model.animation_enabled).map_or(0, |asset| {
                    match model.clock {
                        // Started by a script (Model.Play): its own clock, speed already applied.
                        Some(clock) => asset.frame(&model.animation, clock, 1.0, model.animation_loop),
                        None => asset.frame(&model.animation, elapsed, model.animation_speed, model.animation_loop),
                    }
                });
                for range in &geometry.frames[frame] {
                    let material = geometry.asset.as_ref().map(|asset| &asset.materials[range.material]);
                    part(Geometry::Imported(model.mesh_asset.clone()), range.first, Some(range.count), material);
                }
            }
        }
    }
    if let Some(terrains) = world.storage::<Terrain>() {
        for (e, _) in terrains.iter().filter(|(e, _)| kit_gamesys::component_enabled(world, *e, "Terrain")) {
            let Some(g) = world.get::<GlobalTransform>(e).map(|g| g.0) else { continue };
            let sel = view.selected.contains(&e) as u32 as f32;
            list.terrains.push(TerrainDraw {
                entity: e,
                uniforms: uniforms(g, Vec4::ONE, [0.0, 0.0, sel, 0.0], [0.0, 0.0, 0.0, receiver_layers(world, e)], [0.0; 4]),
            });
        }
    }
    if let Some(sprites) = world.storage::<Sprite>() {
        for (e, sprite) in sprites.iter().filter(|(e, sprite)| sprite.visible && kit_gamesys::component_enabled(world, *e, "Sprite")) {
            let Some(g) = world.get::<GlobalTransform>(e) else { continue };
            let selected = view.selected.contains(&e) as u32 as f32;
            let item = DrawItem {
                geometry: Geometry::Builtin(MeshKind::Quad),
                first: 0,
                count: None,
                pass: Pass::Sprite,
                texture: sprite.texture.clone(),
                fragment_shader: String::new(),
                uniforms: uniforms(
                    g.0 * Mat4::from_scale(sprite.size.extend(1.0)),
                    srgb_to_linear(sprite.color),
                    [sprite.flip_x as u32 as f32, sprite.flip_y as u32 as f32, selected, 1.0],
                    [0.0; 4],
                    [0.0; 4],
                ),
            };
            blended.push(((view.view * g.0.w_axis).z, item));
        }
    }
    if let Some(waters) = world.storage::<crate::Water>() {
        for (e, water) in waters.iter().filter(|(e, _)| kit_scene::is_active(world, *e)) {
            let Some(g) = world.get::<GlobalTransform>(e) else { continue };
            let transform = g.0 * Mat4::from_scale(Vec3::new(water.width, 1.0, water.depth));
            if !transform.is_finite() || transform.determinant().abs() <= 1e-10 || water.opacity <= 0.0 {
                continue;
            }
            blended.push((
                (view.view * transform.w_axis).z,
                DrawItem {
                    geometry: Geometry::Water,
                    first: 0,
                    count: None,
                    pass: Pass::Blended,
                    texture: String::new(),
                    fragment_shader: String::new(),
                    uniforms: uniforms(
                        transform,
                        Vec4::new(0.0, 0.0, 0.0, water.opacity),
                        [0.0; 4],
                        [water.wave_height, water.wave_speed, water.shore_width, water.shore_strength],
                        // rgb: shoreline color. a: ray-traced reflection flag, set
                        // by the renderer only when it traced reflections this
                        // frame; otherwise the shader would read an unwritten
                        // radiance image (stale memory, e.g. a lost green channel).
                        srgb_to_linear(Vec4::from_array([
                            water.shore_color[0],
                            water.shore_color[1],
                            water.shore_color[2],
                            0.0,
                        ]))
                        .to_array(),
                    ),
                },
            ));
        }
    }
    fog_items(world, view, &mut blended);
    particle_items(world, view, &mut blended);
    blended.sort_by(|a, b| a.0.total_cmp(&b.0));
    list.blended = blended.into_iter().map(|(_, item)| item).collect();
    // Editor helpers last, so they show through the (ghosted) scene.
    for o in &view.overlay {
        list.blended.push(DrawItem {
            geometry: Geometry::Builtin(o.mesh),
            first: 0,
            count: None,
            pass: Pass::Blended,
            texture: String::new(),
            fragment_shader: String::new(),
            uniforms: uniforms(o.transform, srgb_to_linear(o.color), [-1.0, 0.0, 0.0, 1.0], [0.0; 4], [0.0; 4]),
        });
    }
    list
}

/// One opaque mesh range that may cast stencil shadow volumes.
#[derive(Clone, Debug)]
pub struct ShadowCasterItem {
    pub entity: Entity,
    pub geometry: Geometry,
    pub first: u32,
    /// `None`: the whole mesh.
    pub count: Option<u32>,
    pub model: Mat4,
    /// Double-sided material: every triangle casts.
    pub double_sided: bool,
    /// Animated (frame-swapping) or CPU-deformed: regenerated every frame.
    pub dynamic: bool,
    /// Changes when the vertex contents change (animation frame, deformation revision).
    pub content: u64,
    /// Deformed meshes in the colored (terrain) vertex layout.
    pub colored: bool,
    pub layers: u32,
}

/// Everything that may cast shadow volumes, plus what was left out and why.
#[derive(Clone, Debug, Default)]
pub struct ShadowCasterList {
    pub items: Vec<ShadowCasterItem>,
    /// Terrains with their transform and caster layers.
    pub terrains: Vec<(Entity, Mat4, u32)>,
    /// Blended (transparent) parts: they keep the other shadow techniques.
    pub transparent: u32,
    /// Alpha-tested parts (cutout foliage): a closed volume of the card would
    /// shadow the holes too, so they do not cast volumes.
    pub alpha_tested: u32,
}

/// Collect shadow-volume casters: the opaque parts the draw list would
/// draw (same visibility, animation frame and deformation rules), view
/// independent.
pub fn shadow_casters<'a>(world: &World, imported: impl Fn(&str) -> Option<&'a ImportedGeometry>) -> ShadowCasterList {
    let mut out = ShadowCasterList::default();
    let elapsed = world.try_resource::<kit_core::Time>().map_or(0.0, |time| time.elapsed);
    let deformed = world.try_resource::<Deformed>();
    let deformed = deformed.as_deref();
    if let Some(models) = world.storage::<Model>() {
        for (e, model) in models.iter().filter(|(e, model)| model.visible && kit_gamesys::component_enabled(world, *e, "Model")) {
            let caster = kit_gamesys::shadow::shadow_caster(world, e);
            let layers = caster.caster_layers();
            if layers == 0 {
                continue;
            }
            let Some(model_matrix) = world.get::<GlobalTransform>(e).map(|g| g.0) else { continue };
            if !model_matrix.is_finite() || model_matrix.determinant().abs() <= 1e-12 {
                continue;
            }
            let mut push = |geometry: Geometry,
                            first: u32,
                            count: Option<u32>,
                            material: Option<&Material>,
                            dynamic: bool,
                            content: u64,
                            colored: bool| {
                let alpha = srgb_to_linear(model.color).w * material.map_or(1.0, |m| m.color[3]);
                if alpha < 0.999 || material.is_some_and(|m| m.blended) {
                    out.transparent += 1;
                    return;
                }
                if material.is_some_and(|m| m.cutoff > 0.0) {
                    out.alpha_tested += 1;
                    return;
                }
                out.items.push(ShadowCasterItem {
                    entity: e,
                    geometry,
                    first,
                    count,
                    model: model_matrix,
                    double_sided: material.is_some_and(|m| m.double_sided),
                    dynamic,
                    content,
                    colored,
                    layers,
                });
            };
            if let Some(mesh) = deformed.and_then(|d| d.meshes.get(&e)) {
                if mesh.colors.is_some() {
                    push(Geometry::Deformed(e), 0, None, None, true, mesh.revision, true);
                } else {
                    let asset = imported(&model.mesh_asset).and_then(|g| g.asset.as_ref());
                    for range in &mesh.parts {
                        let material = asset.and_then(|a| a.materials.get(range.material));
                        push(Geometry::Deformed(e), range.first, Some(range.count), material, true, mesh.revision, false);
                    }
                }
            } else if model.mesh_asset.is_empty() {
                push(Geometry::Builtin(model.mesh), 0, None, None, false, 0, false);
            } else if let Some(geometry) = imported(&model.mesh_asset) {
                let animated = model.animation_enabled && geometry.frames.len() > 1;
                let frame = geometry.asset.as_ref().filter(|_| model.animation_enabled).map_or(0, |asset| match model.clock {
                    Some(clock) => asset.frame(&model.animation, clock, 1.0, model.animation_loop),
                    None => asset.frame(&model.animation, elapsed, model.animation_speed, model.animation_loop),
                });
                for range in &geometry.frames[frame] {
                    let material = geometry.asset.as_ref().map(|asset| &asset.materials[range.material]);
                    push(
                        Geometry::Imported(model.mesh_asset.clone()),
                        range.first,
                        Some(range.count),
                        material,
                        animated,
                        frame as u64,
                        false,
                    );
                }
            }
        }
    }
    if let Some(terrains) = world.storage::<Terrain>() {
        for (e, _) in terrains.iter().filter(|(e, _)| kit_gamesys::component_enabled(world, *e, "Terrain")) {
            let layers = kit_gamesys::shadow::shadow_caster(world, e).caster_layers();
            let Some(g) = world.get::<GlobalTransform>(e).map(|g| g.0) else { continue };
            if layers != 0 && g.is_finite() {
                out.terrains.push((e, g, layers));
            }
        }
    }
    out
}

/// Live fog clouds as soft, camera-facing layers.
fn fog_items(world: &World, view: &View, blended: &mut Vec<(f32, DrawItem)>) {
    let (Some(states), Some(emitters)) = (world.storage::<kit_fog::FogState>(), world.storage::<kit_fog::FogEmitter>())
    else {
        return;
    };
    let (_, face, _) = view.view.inverse().to_scale_rotation_translation();
    for (e, state) in states.iter() {
        let Some(emitter) = emitters.get(e) else { continue };
        if state.clouds.is_empty() || !kit_gamesys::component_enabled(world, e, "Fog") {
            continue;
        }
        let mut color = srgb_to_linear(emitter.color);
        let density = emitter.density.clamp(0.0, 4.0);
        color.w *= density;
        let round = if emitter.texture.trim().is_empty() { 1.0 } else { 0.0 };
        let emission =
            if emitter.kind == kit_fog::FogKind::Radiance { color.truncate() * (density * 1.5) } else { Vec3::ZERO };
        let alpha_scale = match emitter.kind {
            kit_fog::FogKind::Ghost => 0.65,
            kit_fog::FogKind::Smog => 0.8,
            _ => 1.0,
        };
        for cloud in &state.clouds {
            let alpha = color.w * cloud.opacity() * alpha_scale;
            if alpha <= 0.002 {
                continue;
            }
            let model = Mat4::from_scale_rotation_translation(
                Vec3::splat(cloud.size * cloud.surface_scale),
                face,
                cloud.position,
            );
            blended.push((
                (view.view * cloud.position.extend(1.0)).z,
                DrawItem {
                    geometry: Geometry::Builtin(MeshKind::Quad),
                    first: 0,
                    count: None,
                    pass: Pass::Sprite,
                    texture: emitter.texture.clone(),
                    fragment_shader: String::new(),
                    uniforms: uniforms(
                        model,
                        color.truncate().extend(alpha),
                        [0.0, 0.0, 0.0, 1.0],
                        [
                            round,
                            1.0,
                            emitter.shadow_samples.clamp(1, 16) as f32,
                            emitter.shadow_softness.clamp(0.0, 3.0),
                        ],
                        emission.extend(1.0).into(),
                    ),
                },
            ));
        }
    }
}

/// Live particles as camera-facing quads in the shared (depth-sorted) sprite
/// list. Facing the camera's own rotation works for perspective and
/// orthographic cameras alike.
fn particle_items(world: &World, view: &View, blended: &mut Vec<(f32, DrawItem)>) {
    let (Some(states), Some(emitters)) =
        (world.storage::<kit_particles::ParticleState>(), world.storage::<kit_particles::ParticleEmitter>())
    else {
        return;
    };
    let (_, face, _) = view.view.inverse().to_scale_rotation_translation();
    for (e, state) in states.iter() {
        let Some(emitter) = emitters.get(e) else { continue };
        if state.particles.is_empty() || !kit_gamesys::component_enabled(world, e, "Particles") {
            continue;
        }
        let size = Vec3::splat(emitter.size.max(0.0));
        let color = srgb_to_linear(emitter.color);
        // No texture: a soft round dot (the shader's round flag).
        let round = if emitter.texture.trim().is_empty() { 1.0 } else { 0.0 };
        for p in &state.particles {
            let alpha = color.w * p.opacity();
            if alpha <= 0.004 {
                continue;
            }
            let model = Mat4::from_scale_rotation_translation(size, face, p.position);
            blended.push((
                (view.view * p.position.extend(1.0)).z,
                DrawItem {
                    geometry: Geometry::Builtin(MeshKind::Quad),
                    first: 0,
                    count: None,
                    pass: Pass::Sprite,
                    texture: emitter.texture.clone(),
                    fragment_shader: String::new(),
                    uniforms: uniforms(
                        model,
                        color.truncate().extend(alpha),
                        [0.0, 0.0, 0.0, 1.0],
                        [round, 0.0, 0.0, 0.0],
                        [0.0; 4],
                    ),
                },
            ));
        }
    }
}

/// The grid plane's transform for a view (drawn with the built-in Plane mesh).
pub fn grid_transform(view: &View) -> Option<Mat4> {
    let size = view.grid_fade * 2.5;
    Some(match view.grid? {
        GridPlane::XZ => {
            Mat4::from_translation(Vec3::new(view.camera_pos.x.round(), 0.0, view.camera_pos.z.round()))
                * Mat4::from_scale(Vec3::new(size, 1.0, size))
        }
        GridPlane::XY => {
            Mat4::from_translation(Vec3::new(view.camera_pos.x.round(), view.camera_pos.y.round(), -0.001))
                * Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
                * Mat4::from_scale(Vec3::new(size, 1.0, size))
        }
    })
}

/// Project paths of imported models the world uses.
pub fn wanted_models(world: &World) -> Vec<String> {
    let mut out: Vec<String> = world
        .storage::<Model>()
        .map(|models| models.iter().map(|(_, m)| m.mesh_asset.clone()).filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    out.sort();
    out.dedup();
    out
}

/// Textures the world uses (model, material and sprite textures).
pub fn wanted_textures<'a>(world: &World, imported: impl Fn(&str) -> Option<&'a ImportedGeometry>) -> Vec<String> {
    let mut wanted: Vec<String> = Vec::new();
    if let Some(models) = world.storage::<Model>() {
        for (_, model) in models.iter() {
            if !model.texture.is_empty() {
                wanted.push(model.texture.clone());
            }
            if let Some(asset) = imported(&model.mesh_asset).and_then(|g| g.asset.as_ref()) {
                wanted.extend(
                    asset
                        .materials
                        .iter()
                        .filter_map(|m| m.texture.as_ref())
                        .map(|texture| model_asset::sibling(&model.mesh_asset, texture)),
                );
            }
        }
    }
    if let Some(sprites) = world.storage::<Sprite>() {
        wanted.extend(sprites.iter().map(|(_, s)| s.texture.clone()));
    }
    if let Some(emitters) = world.storage::<kit_particles::ParticleEmitter>() {
        wanted.extend(emitters.iter().map(|(_, p)| p.texture.clone()));
    }
    if let Some(emitters) = world.storage::<kit_fog::FogEmitter>() {
        wanted.extend(emitters.iter().map(|(_, fog)| fog.texture.clone()));
    }
    wanted.retain(|t| !t.trim().is_empty());
    wanted.sort();
    wanted.dedup();
    wanted
}

#[cfg(test)]
mod particle_tests {
    use super::*;
    use kit_core::{App, RunMode};
    use kit_gamesys::{Camera, GameSysModule, ParticleEmitter};
    use kit_scene::{SceneModule, Transform};

    #[test]
    fn batches_compatible_items_without_reordering_transparency() {
        let item = |shader: &str, x: f32, pass| DrawItem {
            geometry: Geometry::Builtin(MeshKind::Cube),
            first: 0,
            count: None,
            pass,
            texture: String::new(),
            fragment_shader: shader.into(),
            uniforms: uniforms(Mat4::from_translation(Vec3::new(x, 0.0, 0.0)), Vec4::ONE, [0.0; 4], [0.0; 4], [0.0; 4]),
        };
        let mut opaque: Vec<_> = (0..1000).map(|i| item("a", i as f32, Pass::Opaque)).collect();
        opaque.insert(1, item("b", 9.0, Pass::Opaque));
        let (grouped, instances) = batches(&opaque, true);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].instance_count, 1000);
        assert_eq!(instances.len(), 1001);
        let transparent = [
            item("a", 0.0, Pass::Blended),
            item("b", 1.0, Pass::Blended),
            item("a", 2.0, Pass::Blended),
            item("a", 3.0, Pass::Blended),
        ];
        let (groups, instances) = batches(&transparent, false);
        assert_eq!(groups.iter().map(|b| b.instance_count).collect::<Vec<_>>(), [1, 1, 2]);
        assert_eq!(instances.iter().map(|i| i.model[3][0]).collect::<Vec<_>>(), [0.0, 1.0, 2.0, 3.0]);
    }

    fn scene(camera: Camera, cam_at: Transform) -> App {
        let mut app = App::new();
        app.add_module(SceneModule).add_module(GameSysModule).add_module(kit_particles::ParticlesModule);
        app.mode = RunMode::Play;
        let cam = kit_scene::spawn_node(&mut app.world, "Camera", cam_at);
        app.world.insert(cam, camera);
        let e = kit_scene::spawn_node(&mut app.world, "Sparks", Transform::IDENTITY);
        app.world.insert(e, ParticleEmitter { rate: 0.0, burst: 12, lifetime: 2.0, ..Default::default() });
        app.update(1.0 / 60.0);
        app.update(0.5);
        app
    }

    fn particle_draws(app: &App) -> (View, Vec<DrawItem>) {
        let view = View::from_camera(&app.world, 16.0 / 9.0).unwrap();
        let list = draw_list(&app.world, &view, |_| None);
        let quads = list.blended.into_iter().filter(|i| i.pass == Pass::Sprite && i.surface_round()).collect();
        (view, quads)
    }

    impl DrawItem {
        fn surface_round(&self) -> bool {
            self.uniforms.surface[0] > 0.5
        }
    }

    fn check_facing(view: &View, items: &[DrawItem]) {
        // The camera looks along its -Z; a facing quad's +Z points back at it.
        let cam_back = view.view.inverse().transform_vector3(Vec3::Z).normalize();
        for i in items {
            let m = Mat4::from_cols_array_2d(&i.uniforms.model);
            let normal = m.transform_vector3(Vec3::Z).normalize();
            assert!(normal.dot(cam_back) > 0.999, "faces the camera: {normal:?} vs {cam_back:?}");
            assert!(i.uniforms.color[3] > 0.0 && i.uniforms.color[3] < 1.0, "fading: {}", i.uniforms.color[3]);
        }
    }

    #[test]
    fn particles_are_camera_facing_quads_for_perspective_and_ortho_cameras() {
        // A perspective camera off to the side, looking at the emitter.
        let mut at = Transform::from_xyz(6.0, 3.0, 6.0);
        at.look_at(Vec3::ZERO, Vec3::Y);
        let app = scene(Camera::perspective(), at);
        let (view, items) = particle_draws(&app);
        assert_eq!(items.len(), 12);
        check_facing(&view, &items);
        assert_eq!(
            Mat4::from_cols_array_2d(&items[0].uniforms.model).to_scale_rotation_translation().0.x,
            ParticleEmitter::default().size
        );

        // A 2D orthographic camera.
        let app = scene(Camera::orthographic(10.0), Transform::from_xyz(0.0, 0.0, 10.0));
        let (view, items) = particle_draws(&app);
        assert_eq!(items.len(), 12);
        check_facing(&view, &items);
    }

    #[test]
    fn textured_particles_use_their_texture_and_load_it() {
        let mut app = scene(Camera::perspective(), Transform::from_xyz(0.0, 0.0, 10.0));
        let e = kit_scene::find_by_name(&app.world, "Sparks").unwrap();
        app.world.get_mut::<ParticleEmitter>(e).unwrap().texture = "sprites/spark.png".into();
        let view = View::from_camera(&app.world, 1.0).unwrap();
        let list = draw_list(&app.world, &view, |_| None);
        let textured: Vec<_> = list.blended.iter().filter(|i| i.texture == "sprites/spark.png").collect();
        assert_eq!(textured.len(), 12);
        assert!(textured.iter().all(|i| i.uniforms.surface[0] < 0.5), "a texture, not the round dot");
        assert!(wanted_textures(&app.world, |_| None).contains(&"sprites/spark.png".to_string()));
    }
}
