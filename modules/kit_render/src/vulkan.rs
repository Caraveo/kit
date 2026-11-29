//! The Vulkan renderer (desktop): draws the [`draw`](crate::draw) list with kit_graphics.

use crate::draw::{self, DrawUniforms, Geometry, ImportedGeometry, Pass};
use crate::meshes;
use crate::{SHADER_SRC, TerrainVertex, Vertex, View, srgb_to_linear, terrain_mesh};
use anyhow::Result;
use kit_ecs::{Entity, World};
use kit_gamesys::{MeshKind, Terrain};
use kit_graphics::{
    Blend, Buffer, DEPTH_FORMAT, Gfx, Image, MemoryLocation, PipelineDesc, ShaderModule, VertexLayout, vk,
};
use kit_resource::Resources;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

#[path = "vulkan_post.rs"]
mod post;
#[path = "vulkan_ui.rs"]
mod ui;
#[path = "vulkan_shadow.rs"]
mod volume_shadow;

const MAX_VIEWS_PER_FRAME: usize = 4;
const FRAMES: usize = kit_graphics::FRAMES_IN_FLIGHT;
const UBO_STRIDE: u64 = (std::mem::size_of::<draw::FrameUniforms>() as u64).div_ceil(256) * 256;
const MAX_TEXTURES: u32 = 512;

fn instance_layout() -> VertexLayout {
    VertexLayout {
        stride: std::mem::size_of::<DrawUniforms>() as u32,
        attributes: (0..8).map(|i| (3 + i, vk::Format::R32G32B32A32_SFLOAT, i * 16)).collect(),
    }
}

fn geometry_buffer_usage(gfx: &Gfx, usage: vk::BufferUsageFlags) -> vk::BufferUsageFlags {
    // Storage: shadow-volume extrusion reads positions straight from mesh buffers.
    let usage = usage | vk::BufferUsageFlags::STORAGE_BUFFER;
    if gfx.caps.ray_tracing {
        usage
            | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS
            | vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR
    } else {
        usage
    }
}

/// The image the renderer draws into. It must be in `COLOR_ATTACHMENT_OPTIMAL`
/// and stays in that layout.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub extent: vk::Extent2D,
    pub format: vk::Format,
}

struct GpuMesh {
    vertices: Buffer,
    indices: Buffer,
    count: u32,
    vertices_count: u32,
}

struct ImportedMesh {
    mesh: GpuMesh,
    geometry: ImportedGeometry,
    /// CPU positions and indices kept for shadow-volume adjacency.
    shadow_positions: Vec<glam::Vec3>,
    shadow_indices: Vec<u32>,
}

impl ImportedMesh {
    fn load(gfx: &Gfx, resources: &Resources, path: &str) -> Result<Self> {
        let mut geometry = ImportedGeometry::load(resources, path)?;
        let data = std::mem::take(&mut geometry.data);
        let mut vertices = Buffer::with_data(
            gfx,
            geometry_buffer_usage(gfx, vk::BufferUsageFlags::VERTEX_BUFFER),
            &data.vertices,
            "imported mesh",
        )?;
        let indices = match Buffer::with_data(
            gfx,
            geometry_buffer_usage(gfx, vk::BufferUsageFlags::INDEX_BUFFER),
            &data.indices,
            "imported mesh",
        ) {
            Ok(indices) => indices,
            Err(error) => {
                vertices.destroy(gfx);
                return Err(error);
            }
        };
        let mesh =
            GpuMesh { vertices, indices, count: data.indices.len() as u32, vertices_count: data.vertices.len() as u32 };
        let shadow_positions = data.vertices.iter().map(|v| glam::Vec3::from(v.pos)).collect();
        Ok(Self { mesh, geometry, shadow_positions, shadow_indices: data.indices })
    }
}

struct Texture {
    image: Image,
    set: vk::DescriptorSet,
    modified: Option<SystemTime>,
}

struct MaterialShader {
    modified: Option<SystemTime>,
    shader: Option<ShaderModule>,
    pipelines: HashMap<vk::Format, Option<(vk::Pipeline, vk::Pipeline)>>,
    instanced_pipelines: HashMap<vk::Format, Option<(vk::Pipeline, vk::Pipeline)>>,
    terrain_grass_pipelines: HashMap<vk::Format, Option<vk::Pipeline>>,
}

impl MaterialShader {
    fn destroy(&mut self, gfx: &Gfx) {
        unsafe {
            for (opaque, blended) in self.pipelines.drain().filter_map(|(_, pipelines)| pipelines) {
                gfx.device.destroy_pipeline(opaque, None);
                gfx.device.destroy_pipeline(blended, None);
            }
            for (opaque, blended) in self.instanced_pipelines.drain().filter_map(|(_, pipelines)| pipelines) {
                gfx.device.destroy_pipeline(opaque, None);
                gfx.device.destroy_pipeline(blended, None);
            }
            for pipeline in self.terrain_grass_pipelines.drain().filter_map(|(_, pipeline)| pipeline) {
                gfx.device.destroy_pipeline(pipeline, None);
            }
        }
        if let Some(mut shader) = self.shader.take() {
            shader.destroy(gfx);
        }
    }
}

struct GrassHeights {
    fingerprint: u64,
    buffer: Buffer,
    set: vk::DescriptorSet,
}

struct Pipelines {
    terrain: vk::Pipeline,
    terrain_wire: Option<vk::Pipeline>,
    mesh: vk::Pipeline,
    shadow_mesh: vk::Pipeline,
    shadow_terrain: vk::Pipeline,
    mesh_blend: vk::Pipeline,
    mesh_instanced: vk::Pipeline,
    mesh_blend_instanced: vk::Pipeline,
    wire_instanced: Option<vk::Pipeline>,
    sprite_instanced: vk::Pipeline,
    wire: Option<vk::Pipeline>,
    sprite: vk::Pipeline,
    grid: vk::Pipeline,
    backdrop: vk::Pipeline,
    water: vk::Pipeline,
    water_instanced: vk::Pipeline,
}

struct Attachments {
    format: vk::Format,
    extent: vk::Extent2D,
    store_color: bool,
    color: Option<Image>,
    depth: Image,
    radiance: Option<Image>,
    water_set: vk::DescriptorSet,
    water_radiance_view: vk::ImageView,
    /// Copies of `water_set` whose binding 2 is a shadow mask, by mask id
    /// (`water_set` itself binds the white texture). Never updated in place.
    mask_sets: Vec<(u64, vk::DescriptorSet)>,
}

#[derive(Clone, Copy)]
struct ShadowView {
    matrix: glam::Mat4,
    /// 1 is the primary sun, 2 and up reference additional lights.
    light: u32,
}

pub struct Renderer {
    /// Hardware RT capability boundary. The renderer provisions the optional
    /// scene, descriptor, target, and SBT resources; raster remains the fallback.
    ray: kit_radiance::Backend,
    water_rt: Option<kit_radiance::Pipeline>,
    water_rt_sets: Vec<vk::DescriptorSet>,
    water_radiance_target: Option<kit_radiance::WaterRadianceTarget>,
    water_radiance_initialized: bool,
    /// CPU scene snapshot used to decide whether an RT dispatch is complete.
    /// GPU resources are optional; raster remains the safe default.
    ray_scene: Option<kit_radiance::Scene>,
    ray_acceleration: Option<kit_radiance::AccelerationStructures>,
    ray_scene_ready: bool,
    ray_layout: Option<vk::DescriptorSetLayout>,
    ray_set: Option<vk::DescriptorSet>,
    ray_params: Option<Buffer>,
    ray_materials: Option<Buffer>,
    ray_environment: Option<Buffer>,
    ray_lights: Option<Buffer>,
    /// Post-processing resources (created the first time a volume is active).
    post: Option<post::PostGpu>,
    shadow: Option<post::ShadowGpu>,
    /// Interface drawing (created the first time a game shows one).
    ui: Option<ui::UiGpu>,
    /// Stencil shadow volumes (created when a light first uses them).
    volume: Option<kit_shadow::vulkan::VolumeShadows>,
    /// Creating the volume system failed on this device (not retried).
    volume_unavailable: bool,
    /// This frame's shadow-volume casters (built in `prepare`).
    volume_casters: Vec<kit_shadow::vulkan::CasterDraw>,
    volume_fallbacks: (u32, u32),
    /// The shadow mask of the view being drawn.
    volume_frame: Option<kit_shadow::vulkan::VolumeFrame>,
    /// Depth prepass pipelines for shadow volumes (mesh, terrain layout).
    prepass_pipelines: Option<(vk::Pipeline, vk::Pipeline)>,
    shader: ShaderModule,
    set0_layout: vk::DescriptorSetLayout,
    set1_layout: vk::DescriptorSetLayout,
    water_layout: vk::DescriptorSetLayout,
    grass_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    pool: vk::DescriptorPool,
    sampler: vk::Sampler,
    ubo: Buffer,
    ubo_set: vk::DescriptorSet,
    instance_buffers: Vec<Option<Buffer>>,
    pipelines: HashMap<vk::Format, Pipelines>,
    meshes: HashMap<MeshKind, GpuMesh>,
    imported_meshes: HashMap<PathBuf, Option<ImportedMesh>>,
    texture_root: Option<PathBuf>,
    material_shaders: HashMap<String, MaterialShader>,
    material_root: Option<Resources>,
    last_material_check: Instant,
    /// Terrain meshes per entity, with the fingerprint they were built from.
    terrains: HashMap<Entity, (u64, GpuMesh)>,
    grass_heights: HashMap<Entity, GrassHeights>,
    /// CPU-deformed meshes per entity (revision, mesh, colored layout).
    deformed: HashMap<Entity, (u64, GpuMesh, bool)>,
    /// Replaced meshes, destroyed once the frames using them have finished.
    retired: Vec<(u64, GpuMesh)>,
    /// `prepare` calls so far (one per frame).
    prepared: u64,
    white: Texture,
    textures: HashMap<String, Texture>,
    failed_textures: HashMap<String, Option<SystemTime>>,
    /// MSAA/depth attachments per (format, size): the main view and previews.
    attachments: Vec<Attachments>,
    samples: vk::SampleCountFlags,
    last_frame: usize,
    view_slot: usize,
    last_reload_check: Instant,
}

impl Renderer {
    /// Whether this renderer's Vulkan device can host a hardware RT pass.
    ///
    /// The raster water path remains authoritative until kit_radiance owns scene
    /// acceleration structures and shader binding tables.
    pub fn ray_tracing_available(&self) -> bool {
        self.ray.status() == kit_radiance::Status::HardwareSupported
    }

    /// Opt in to the radiance water dispatch. Descriptor sets must follow the
    /// `kit_radiance` water contract and include a TLAS plus storage output.
    /// Leaving this unconfigured preserves the raster-only path.
    pub fn enable_water_ray_pipeline(
        &mut self,
        gfx: &Gfx,
        descriptor_set_layouts: &[vk::DescriptorSetLayout],
    ) -> Result<()> {
        self.water_rt = Some(kit_radiance::Pipeline::water(gfx, descriptor_set_layouts)?);
        Ok(())
    }

    pub fn set_water_ray_descriptors(&mut self, descriptor_sets: Vec<vk::DescriptorSet>) {
        self.water_rt_sets = descriptor_sets;
    }

    pub fn set_water_radiance_target(&mut self, target: Option<kit_radiance::WaterRadianceTarget>) {
        self.water_radiance_target = target;
        self.water_radiance_initialized = false;
    }

    pub fn new(gfx: &Gfx) -> Result<Self> {
        let device = &gfx.device;
        let mut source = if gfx.caps.msaa == vk::SampleCountFlags::TYPE_1 {
            SHADER_SRC.replace("texture_depth_multisampled_2d", "texture_depth_2d")
        } else {
            SHADER_SRC.to_owned()
        };
        if gfx.caps.ray_query {
            source = source
                .replace("/* RAY_QUERY_ENABLE */", "enable wgpu_ray_query;")
                .replace("/* RAY_QUERY_TLAS */", "@group(0) @binding(2) var scene_tlas: acceleration_structure;")
                .replace(
                    "/* RAY_QUERY_BODY */ return 1.0;",
                    r#"
    var query: ray_query;
    rayQueryInitialize(&query, scene_tlas, RayDesc(0u, 0xFFu, bias, max_distance, world + n * bias, direction));
    while (rayQueryProceed(&query)) {}
    let hit = rayQueryGetCommittedIntersection(&query);
    return select(1.0, 0.0, hit.kind != RAY_QUERY_INTERSECTION_NONE);
"#,
                );
        } else {
            source = source
                .replace("/* RAY_QUERY_ENABLE */", "")
                .replace("/* RAY_QUERY_TLAS */", "")
                .replace("/* RAY_QUERY_BODY */ return 1.0;", "return 1.0;");
        }
        source = source
            .replace("/* VOLUME_MASK_DECL */", "@group(2) @binding(2) var volume_mask_texture: texture_2d<f32>;")
            .replace(
                "/* VOLUME_MASK_BODY */ return 1.0;",
                r#"
    let size = vec2<i32>(textureDimensions(volume_mask_texture));
    if (shadow_pixel.x < 0 || shadow_pixel.x >= size.x || shadow_pixel.y >= size.y) { return 1.0; }
    let m = textureLoad(volume_mask_texture, shadow_pixel, 0);
    let c = i32(channel);
    if (c == 0) { return m.r; }
    if (c == 1) { return m.g; }
    if (c == 2) { return m.b; }
    return m.a;
"#,
            );
        let shader = kit_graphics::compile_wgsl(gfx, &source, "kit builtin")?;
        unsafe {
            let mut set0_bindings = vec![
                vk::DescriptorSetLayoutBinding::default()
                    .binding(0)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT),
                vk::DescriptorSetLayoutBinding::default()
                    .binding(1)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            ];
            if gfx.caps.ray_query {
                set0_bindings.push(
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(2)
                        .descriptor_type(vk::DescriptorType::ACCELERATION_STRUCTURE_KHR)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::FRAGMENT),
                );
            }
            let mut set0_layout_info =
                vk::DescriptorSetLayoutCreateInfo::default().bindings(&set0_bindings);
            let ray_binding_flags = [
                vk::DescriptorBindingFlags::empty(),
                vk::DescriptorBindingFlags::empty(),
                vk::DescriptorBindingFlags::PARTIALLY_BOUND,
            ];
            let mut ray_binding_flags_info =
                vk::DescriptorSetLayoutBindingFlagsCreateInfo::default().binding_flags(&ray_binding_flags);
            if gfx.caps.ray_query {
                set0_layout_info = set0_layout_info.push_next(&mut ray_binding_flags_info);
            }
            let set0_layout = device.create_descriptor_set_layout(&set0_layout_info, None)?;
            let set1_layout = device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&[
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(0)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::FRAGMENT),
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(1)
                        .descriptor_type(vk::DescriptorType::SAMPLER)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::FRAGMENT),
                ]),
                None,
            )?;
            let grass_layout = device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&[vk::DescriptorSetLayoutBinding::default()
                    .binding(0)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::VERTEX)]),
                None,
            )?;
            let water_layout = device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&[
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(0)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::FRAGMENT),
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(1)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::FRAGMENT),
                    // The stencil shadow-volume mask (kit_shadow).
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(2)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::FRAGMENT),
                ]),
                None,
            )?;
            let ray_layout = if gfx.caps.ray_tracing {
                Some(
                    device.create_descriptor_set_layout(
                        &vk::DescriptorSetLayoutCreateInfo::default().bindings(&[
                            vk::DescriptorSetLayoutBinding::default()
                                .binding(0)
                                .descriptor_type(vk::DescriptorType::ACCELERATION_STRUCTURE_KHR)
                                .descriptor_count(1)
                                .stage_flags(vk::ShaderStageFlags::RAYGEN_KHR | vk::ShaderStageFlags::CLOSEST_HIT_KHR),
                            vk::DescriptorSetLayoutBinding::default()
                                .binding(1)
                                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                                .descriptor_count(1)
                                .stage_flags(vk::ShaderStageFlags::RAYGEN_KHR),
                            vk::DescriptorSetLayoutBinding::default()
                                .binding(2)
                                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                                .descriptor_count(1)
                                .stage_flags(vk::ShaderStageFlags::RAYGEN_KHR),
                            vk::DescriptorSetLayoutBinding::default()
                                .binding(3)
                                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                                .descriptor_count(1)
                                .stage_flags(vk::ShaderStageFlags::CLOSEST_HIT_KHR),
                            vk::DescriptorSetLayoutBinding::default()
                                .binding(4)
                                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                                .descriptor_count(1)
                                .stage_flags(vk::ShaderStageFlags::MISS_KHR),
                            vk::DescriptorSetLayoutBinding::default()
                                .binding(5)
                                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                                .descriptor_count(1)
                                .stage_flags(vk::ShaderStageFlags::CLOSEST_HIT_KHR),
                        ]),
                        None,
                    )?,
                )
            } else {
                None
            };
            let layouts = [set0_layout, set1_layout, water_layout, grass_layout];
            let push = [vk::PushConstantRange::default()
                .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
                .size(std::mem::size_of::<DrawUniforms>() as u32)];
            let layout = device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts).push_constant_ranges(&push),
                None,
            )?;
            let pool = device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .flags(vk::DescriptorPoolCreateFlags::FREE_DESCRIPTOR_SET)
                    .max_sets(MAX_TEXTURES * 2 + 32)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize { ty: vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC, descriptor_count: 1 },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::SAMPLED_IMAGE,
                            descriptor_count: MAX_TEXTURES + 96,
                        },
                        vk::DescriptorPoolSize { ty: vk::DescriptorType::SAMPLER, descriptor_count: MAX_TEXTURES },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::STORAGE_BUFFER,
                            descriptor_count: MAX_TEXTURES + 2,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::ACCELERATION_STRUCTURE_KHR,
                            descriptor_count: 2,
                        },
                        vk::DescriptorPoolSize { ty: vk::DescriptorType::STORAGE_IMAGE, descriptor_count: 4 },
                        vk::DescriptorPoolSize { ty: vk::DescriptorType::UNIFORM_BUFFER, descriptor_count: 2 },
                    ]),
                None,
            )?;
            let sampler = device.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
                    .address_mode_u(vk::SamplerAddressMode::REPEAT)
                    .address_mode_v(vk::SamplerAddressMode::REPEAT)
                    .address_mode_w(vk::SamplerAddressMode::REPEAT)
                    .max_lod(vk::LOD_CLAMP_NONE),
                None,
            )?;

            // Per view slot: the camera, the shadow map and the shadow-volume prepass.
            let ubo_size = UBO_STRIDE * (3 * FRAMES * MAX_VIEWS_PER_FRAME) as u64;
            let ubo = Buffer::new(
                gfx,
                ubo_size,
                vk::BufferUsageFlags::UNIFORM_BUFFER,
                MemoryLocation::CpuToGpu,
                "frame uniforms",
            )?;
            let ubo_set = device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&[set0_layout]),
            )?[0];
            let info = [vk::DescriptorBufferInfo::default()
                .buffer(ubo.buffer)
                .offset(0)
                .range(std::mem::size_of::<draw::FrameUniforms>() as u64)];
            device.update_descriptor_sets(
                &[vk::WriteDescriptorSet::default()
                    .dst_set(ubo_set)
                    .dst_binding(0)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC)
                    .buffer_info(&info)],
                &[],
            );

            let mut meshes = HashMap::new();
            for kind in MeshKind::ALL {
                let data = meshes::build(kind);
                meshes.insert(
                    kind,
                    GpuMesh {
                        vertices: Buffer::with_data(
                            gfx,
                            geometry_buffer_usage(gfx, vk::BufferUsageFlags::VERTEX_BUFFER),
                            &data.vertices,
                            kind.label(),
                        )?,
                        indices: Buffer::with_data(
                            gfx,
                            geometry_buffer_usage(gfx, vk::BufferUsageFlags::INDEX_BUFFER),
                            &data.indices,
                            kind.label(),
                        )?,
                        count: data.indices.len() as u32,
                        vertices_count: data.vertices.len() as u32,
                    },
                );
            }

            let mut r = Self {
                ray: kit_radiance::Backend::new(gfx),
                water_rt: None,
                water_rt_sets: Vec::new(),
                water_radiance_target: None,
                water_radiance_initialized: false,
                ray_scene: None,
                ray_acceleration: None,
                ray_scene_ready: false,
                ray_layout,
                ray_set: None,
                ray_params: None,
                ray_materials: None,
                ray_environment: None,
                ray_lights: None,
                post: None,
                shadow: None,
                ui: None,
                volume: None,
                volume_unavailable: false,
                volume_casters: Vec::new(),
                volume_fallbacks: (0, 0),
                volume_frame: None,
                prepass_pipelines: None,
                shader,
                set0_layout,
                set1_layout,
                water_layout,
                grass_layout,
                layout,
                pool,
                sampler,
                ubo,
                ubo_set,
                instance_buffers: (0..FRAMES * MAX_VIEWS_PER_FRAME).map(|_| None).collect(),
                pipelines: HashMap::new(),
                meshes,
                terrains: HashMap::new(),
                grass_heights: HashMap::new(),
                deformed: HashMap::new(),
                retired: Vec::new(),
                prepared: 0,
                imported_meshes: HashMap::new(),
                texture_root: None,
                material_shaders: HashMap::new(),
                material_root: None,
                last_material_check: Instant::now(),
                white: Texture {
                    image: Image::texture_rgba8(gfx, 1, 1, &[255; 4], true, "white")?,
                    set: vk::DescriptorSet::null(),
                    modified: None,
                },
                textures: HashMap::new(),
                failed_textures: HashMap::new(),
                attachments: Vec::new(),
                samples: gfx.caps.msaa,
                last_frame: usize::MAX,
                view_slot: 0,
                last_reload_check: Instant::now(),
            };
            r.white.set = r.texture_set(gfx, r.white.image.view)?;
            if let Some(ray_layout) = r.ray_layout {
                match kit_radiance::Pipeline::water(gfx, &[ray_layout]) {
                    Ok(pipeline) => {
                        r.water_rt = Some(pipeline);
                        r.ray_set = gfx
                            .device
                            .allocate_descriptor_sets(
                                &vk::DescriptorSetAllocateInfo::default()
                                    .descriptor_pool(r.pool)
                                    .set_layouts(&[ray_layout]),
                            )
                            .ok()
                            .and_then(|sets| sets.into_iter().next());
                    }
                    Err(error) => log::warn!("water ray tracing disabled: {error:#}"),
                }
            }
            Ok(r)
        }
    }

    fn texture_set(&self, gfx: &Gfx, view: vk::ImageView) -> Result<vk::DescriptorSet> {
        unsafe {
            let set = gfx.device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default().descriptor_pool(self.pool).set_layouts(&[self.set1_layout]),
            )?[0];
            let img = [vk::DescriptorImageInfo::default()
                .image_view(view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            let smp = [vk::DescriptorImageInfo::default().sampler(self.sampler)];
            gfx.device.update_descriptor_sets(
                &[
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(0)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .image_info(&img),
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(1)
                        .descriptor_type(vk::DescriptorType::SAMPLER)
                        .image_info(&smp),
                ],
                &[],
            );
            Ok(set)
        }
    }

    fn pipelines_for(&mut self, gfx: &Gfx, format: vk::Format) -> Result<&Pipelines> {
        if !self.pipelines.contains_key(&format) {
            let vertex = VertexLayout {
                stride: std::mem::size_of::<Vertex>() as u32,
                attributes: vec![
                    (0, vk::Format::R32G32B32_SFLOAT, 0),
                    (1, vk::Format::R32G32B32_SFLOAT, 12),
                    (2, vk::Format::R32G32_SFLOAT, 24),
                ],
            };
            let base = |vs, fs| PipelineDesc {
                shader: &self.shader,
                vs_entry: vs,
                fs_entry: fs,
                layout: self.layout,
                vertex: Some(vertex.clone()),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                cull: vk::CullModeFlags::BACK,
                polygon: vk::PolygonMode::FILL,
                depth_test: true,
                depth_write: true,
                blend: Blend::None,
                color_format: format,
                depth_format: Some(DEPTH_FORMAT),
                samples: self.samples,
            };
            let mesh = kit_graphics::create_pipeline(
                gfx,
                &PipelineDesc { cull: vk::CullModeFlags::NONE, ..base(c"vs_mesh", c"fs_mesh") },
            )?;
            let shadow_mesh = kit_graphics::create_pipeline(
                gfx,
                &PipelineDesc {
                    cull: vk::CullModeFlags::NONE,
                    samples: vk::SampleCountFlags::TYPE_1,
                    ..base(c"vs_mesh", c"fs_shadow_mesh")
                },
            )?;
            let mesh_instanced = kit_graphics::create_instanced_pipeline(
                gfx,
                &PipelineDesc { cull: vk::CullModeFlags::NONE, ..base(c"vs_instanced", c"fs_mesh") },
                &self.shader,
                &instance_layout(),
            )?;
            let wire = if gfx.caps.wireframe {
                Some(kit_graphics::create_pipeline(
                    gfx,
                    &PipelineDesc {
                        polygon: vk::PolygonMode::LINE,
                        cull: vk::CullModeFlags::NONE,
                        ..base(c"vs_mesh", c"fs_mesh")
                    },
                )?)
            } else {
                None
            };
            let wire_instanced = if gfx.caps.wireframe {
                Some(kit_graphics::create_instanced_pipeline(
                    gfx,
                    &PipelineDesc {
                        polygon: vk::PolygonMode::LINE,
                        cull: vk::CullModeFlags::NONE,
                        ..base(c"vs_instanced", c"fs_mesh")
                    },
                    &self.shader,
                    &instance_layout(),
                )?)
            } else {
                None
            };
            let mesh_blend = kit_graphics::create_pipeline(
                gfx,
                &PipelineDesc {
                    cull: vk::CullModeFlags::NONE,
                    depth_write: false,
                    blend: Blend::Alpha,
                    ..base(c"vs_mesh", c"fs_mesh")
                },
            )?;
            let mesh_blend_instanced = kit_graphics::create_instanced_pipeline(
                gfx,
                &PipelineDesc {
                    cull: vk::CullModeFlags::NONE,
                    depth_write: false,
                    blend: Blend::Alpha,
                    ..base(c"vs_instanced", c"fs_mesh")
                },
                &self.shader,
                &instance_layout(),
            )?;
            let water_desc = PipelineDesc {
                vertex: None,
                cull: vk::CullModeFlags::NONE,
                depth_write: false,
                blend: Blend::Alpha,
                ..base(c"vs_water", c"fs_water")
            };
            let water = kit_graphics::create_pipeline(gfx, &water_desc)?;
            let water_instanced = kit_graphics::create_instanced_pipeline(
                gfx,
                &PipelineDesc { vs_entry: c"vs_water_instanced", ..water_desc },
                &self.shader,
                &instance_layout(),
            )?;
            let sprite = kit_graphics::create_pipeline(
                gfx,
                &PipelineDesc {
                    cull: vk::CullModeFlags::NONE,
                    depth_write: false,
                    blend: Blend::Alpha,
                    ..base(c"vs_mesh", c"fs_sprite")
                },
            )?;
            let sprite_instanced = kit_graphics::create_instanced_pipeline(
                gfx,
                &PipelineDesc {
                    cull: vk::CullModeFlags::NONE,
                    depth_write: false,
                    blend: Blend::Alpha,
                    ..base(c"vs_instanced", c"fs_sprite")
                },
                &self.shader,
                &instance_layout(),
            )?;
            let grid = kit_graphics::create_pipeline(
                gfx,
                &PipelineDesc {
                    cull: vk::CullModeFlags::NONE,
                    depth_write: false,
                    blend: Blend::Alpha,
                    ..base(c"vs_mesh", c"fs_grid")
                },
            )?;
            let backdrop = kit_graphics::create_pipeline(
                gfx,
                &PipelineDesc {
                    vertex: None,
                    cull: vk::CullModeFlags::NONE,
                    depth_test: false,
                    depth_write: false,
                    ..base(c"vs_full", c"fs_backdrop")
                },
            )?;
            let terrain_vertex = VertexLayout {
                stride: std::mem::size_of::<TerrainVertex>() as u32,
                attributes: vec![
                    (0, vk::Format::R32G32B32_SFLOAT, 0),
                    (1, vk::Format::R32G32B32_SFLOAT, 12),
                    (2, vk::Format::R32G32_SFLOAT, 24),
                    (3, vk::Format::R32G32B32_SFLOAT, 32),
                ],
            };
            let terrain = kit_graphics::create_pipeline(
                gfx,
                &PipelineDesc { vertex: Some(terrain_vertex.clone()), ..base(c"vs_terrain", c"fs_terrain") },
            )?;
            let shadow_terrain = kit_graphics::create_pipeline(
                gfx,
                &PipelineDesc {
                    vertex: Some(terrain_vertex.clone()),
                    cull: vk::CullModeFlags::NONE,
                    samples: vk::SampleCountFlags::TYPE_1,
                    ..base(c"vs_terrain", c"fs_shadow_terrain")
                },
            )?;
            let terrain_wire = if gfx.caps.wireframe {
                Some(kit_graphics::create_pipeline(
                    gfx,
                    &PipelineDesc {
                        vertex: Some(terrain_vertex),
                        polygon: vk::PolygonMode::LINE,
                        cull: vk::CullModeFlags::NONE,
                        ..base(c"vs_terrain", c"fs_terrain")
                    },
                )?)
            } else {
                None
            };
            self.pipelines.insert(
                format,
                Pipelines {
                    terrain,
                    terrain_wire,
                    mesh,
                    shadow_mesh,
                    shadow_terrain,
                    mesh_blend,
                    mesh_instanced,
                    mesh_blend_instanced,
                    wire_instanced,
                    sprite_instanced,
                    wire,
                    sprite,
                    grid,
                    backdrop,
                    water,
                    water_instanced,
                },
            );
        }
        Ok(&self.pipelines[&format])
    }

    fn ensure_attachments(
        &mut self,
        gfx: &Gfx,
        format: vk::Format,
        extent: vk::Extent2D,
        store_color: bool,
    ) -> Result<usize> {
        let external_radiance = self.water_radiance_target.filter(|target| target.extent == extent);
        let radiance_view = external_radiance.map_or(self.white.image.view, |target| target.view);
        if let Some(i) = self.attachments.iter().position(|a| {
            a.format == format
                && a.extent == extent
                && a.store_color == store_color
                && (external_radiance.is_none() || a.water_radiance_view == radiance_view)
        }) {
            return Ok(i);
        }
        // Keep a few sizes (main view + previews); drop the oldest beyond that.
        if self.attachments.len() >= 3 {
            gfx.wait_idle();
            let mut old = self.attachments.remove(0);
            if let Some(mut c) = old.color.take() {
                c.destroy(gfx);
            }
            unsafe { gfx.device.free_descriptor_sets(self.pool, &[old.water_set])? };
            for (_, set) in old.mask_sets.drain(..) {
                unsafe { gfx.device.free_descriptor_sets(self.pool, &[set])? };
            }
            old.depth.destroy(gfx);
            if let Some(mut radiance) = old.radiance.take() {
                radiance.destroy(gfx);
            }
        }
        let color = if self.samples != vk::SampleCountFlags::TYPE_1 {
            Some(Image::new(
                gfx,
                extent,
                format,
                vk::ImageUsageFlags::COLOR_ATTACHMENT
                    | if store_color {
                        vk::ImageUsageFlags::empty()
                    } else {
                        vk::ImageUsageFlags::TRANSIENT_ATTACHMENT
                    },
                self.samples,
                "msaa color",
            )?)
        } else {
            None
        };
        let depth = Image::new(
            gfx,
            extent,
            DEPTH_FORMAT,
            // Sampled: post-processing reads it (Focus, Ambient, volumes per pixel).
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT | vk::ImageUsageFlags::SAMPLED,
            self.samples,
            "depth",
        )?;
        let radiance = if external_radiance.is_none() && self.water_rt.is_some() {
            match Image::new(
                gfx,
                extent,
                kit_radiance::WATER_RADIANCE_FORMAT,
                vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::SAMPLED,
                vk::SampleCountFlags::TYPE_1,
                "water ray radiance",
            ) {
                Ok(image) => Some(image),
                Err(error) => {
                    log::warn!("water ray target unavailable: {error:#}");
                    None
                }
            }
        } else {
            None
        };
        let radiance_view = external_radiance
            .map_or_else(|| radiance.as_ref().map_or(self.white.image.view, |image| image.view), |target| target.view);
        let water_set = unsafe {
            let set = gfx.device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default().descriptor_pool(self.pool).set_layouts(&[self.water_layout]),
            )?[0];
            Self::write_water_set(gfx, set, depth.view, radiance_view, self.white.image.view);
            set
        };
        self.attachments.push(Attachments {
            format,
            extent,
            store_color,
            color,
            depth,
            radiance,
            water_set,
            water_radiance_view: radiance_view,
            mask_sets: Vec::new(),
        });
        self.water_radiance_initialized = false;
        Ok(self.attachments.len() - 1)
    }

    fn write_water_set(
        gfx: &Gfx,
        set: vk::DescriptorSet,
        depth: vk::ImageView,
        radiance: vk::ImageView,
        mask: vk::ImageView,
    ) {
        let info = [
            vk::DescriptorImageInfo::default()
                .image_view(depth)
                .image_layout(vk::ImageLayout::DEPTH_STENCIL_READ_ONLY_OPTIMAL),
            vk::DescriptorImageInfo::default().image_view(radiance).image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL),
            vk::DescriptorImageInfo::default().image_view(mask).image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL),
        ];
        let writes: Vec<_> = (0..3)
            .map(|i| {
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(i as u32)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .image_info(&info[i..i + 1])
            })
            .collect();
        unsafe { gfx.device.update_descriptor_sets(&writes, &[]) };
    }

    /// Set 2 for an attachment set with the current view's shadow mask.
    fn water_set_for(&mut self, gfx: &Gfx, att_index: usize) -> Result<vk::DescriptorSet> {
        let Some(frame) = self.volume_frame.as_ref() else { return Ok(self.attachments[att_index].water_set) };
        let (id, mask) = (frame.mask_id, frame.mask_view);
        if let Some((_, set)) = self.attachments[att_index].mask_sets.iter().find(|(i, _)| *i == id) {
            return Ok(*set);
        }
        let set = unsafe {
            gfx.device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default().descriptor_pool(self.pool).set_layouts(&[self.water_layout]),
            )?[0]
        };
        let att = &self.attachments[att_index];
        Self::write_water_set(gfx, set, att.depth.view, att.water_radiance_view, mask);
        let att = &mut self.attachments[att_index];
        // Masks are recreated rarely (new view sizes); keep the newest few.
        if att.mask_sets.len() >= 4 {
            let (_, old) = att.mask_sets.remove(0);
            gfx.wait_idle();
            unsafe { gfx.device.free_descriptor_sets(self.pool, &[old])? };
        }
        att.mask_sets.push((id, set));
        Ok(set)
    }

    /// Load (or hot-reload) textures referenced by the world. Call outside of
    /// command recording; uploads are synchronous.
    pub fn prepare(&mut self, gfx: &Gfx, world: &World) {
        self.ray_scene = Some(kit_radiance::extract_scene(world, glam::Vec4::ZERO));
        self.prepare_terrains(gfx, world);
        self.prepare_grass_heights(gfx, world);
        self.prepare_deformed(gfx, world);
        self.prepare_ray_acceleration(gfx, world);
        self.prepare_ray_buffers(gfx, world);
        let Some(res) = world.try_resource::<Resources>().map(|r| r.clone()) else {
            self.prepare_volume_shadows(gfx, world, None);
            self.ray_scene = None;
            self.clear_ray_buffers(gfx);
            if !self.material_shaders.is_empty() {
                gfx.wait_idle();
                for (_, mut material) in self.material_shaders.drain() {
                    material.destroy(gfx);
                }
            }
            self.material_root = None;
            return;
        };

        self.prepare_material_shaders(gfx, world, &res);
        self.prepare_imported_meshes(gfx, world, &res);
        self.prepare_volume_shadows(gfx, world, Some(&res));
        if self.texture_root.as_deref() != Some(res.root()) {
            let old = std::mem::take(&mut self.textures);
            for texture in old.into_values() {
                self.free_texture(gfx, texture);
            }
            self.failed_textures.clear();
            self.texture_root = Some(res.root().to_path_buf());
        }
        let mut wanted = draw::wanted_textures(world, |asset| self.imported(&res, asset));
        if let Some(frame) = world.try_resource::<kit_xui::runtime::UiFrame>() {
            for m in &frame.meshes {
                if let kit_xui::runtime::UiTexture::Image(path) = &m.texture {
                    if !wanted.contains(path) {
                        wanted.push(path.clone());
                    }
                }
            }
        }
        self.prepare_ui(gfx, world);

        let check = self.last_reload_check.elapsed() > Duration::from_millis(700);
        if check {
            self.last_reload_check = Instant::now();
        }
        for path in wanted {
            let modified = if check || !self.textures.contains_key(&path) { res.modified(&path) } else { None };
            if let Some(t) = self.textures.get(&path) {
                if !check || modified == t.modified {
                    continue;
                }
            } else if let Some(m) = self.failed_textures.get(&path) {
                if !check || *m == modified {
                    continue;
                }
            }
            match res.load_image(&path) {
                Ok(img) => match Image::texture_rgba8(gfx, img.width, img.height, &img.rgba, true, &path)
                    .and_then(|image| Ok(Texture { set: self.texture_set(gfx, image.view)?, image, modified }))
                {
                    Ok(tex) => {
                        if let Some(old) = self.textures.insert(path.clone(), tex) {
                            self.free_texture(gfx, old);
                        }
                        self.failed_textures.remove(&path);
                        log::info!("texture loaded: {path}");
                    }
                    Err(e) => {
                        log::error!("texture {path}: {e:#}");
                        self.failed_textures.insert(path, modified);
                    }
                },
                Err(e) => {
                    if !self.failed_textures.contains_key(&path) {
                        if let Some(mut c) = world.try_resource_mut::<kit_core::Console>() {
                            c.error("render", format!("{e:#}"));
                        }
                    }
                    self.failed_textures.insert(path, modified);
                }
            }
        }
    }

    fn prepare_ray_acceleration(&mut self, gfx: &Gfx, world: &World) {
        self.ray_scene_ready = false;
        if !(gfx.caps.ray_query || self.ray_tracing_available())
            || !self.ray_scene.as_ref().is_some_and(kit_radiance::Scene::ready_for_hardware)
        {
            return;
        }
        let mut acceleration = match kit_radiance::AccelerationStructures::new(gfx) {
            Ok(acceleration) => acceleration,
            Err(error) => {
                log::warn!("ray scene disabled: {error:#}");
                return;
            }
        };
        let mut geometries = Vec::new();
        let mut transforms = Vec::new();
        let instance_transform = |matrix: glam::Mat4| {
            let m = matrix.to_cols_array_2d();
            [
                [m[0][0], m[1][0], m[2][0], m[3][0]],
                [m[0][1], m[1][1], m[2][1], m[3][1]],
                [m[0][2], m[1][2], m[2][2], m[3][2]],
            ]
        };
        for mesh in self.meshes.values() {
            if mesh.count < 3 || mesh.vertices_count == 0 {
                continue;
            }
            geometries.push(kit_radiance::TriangleGeometry::from_buffers(
                gfx,
                &mesh.vertices,
                std::mem::size_of::<Vertex>() as u64,
                mesh.vertices_count - 1,
                &mesh.indices,
                mesh.count / 3,
            ));
            transforms.push(instance_transform(glam::Mat4::IDENTITY));
        }
        if let Some(terrains) = world.storage::<Terrain>() {
            for (entity, _) in terrains.iter().filter(|(entity, _)| kit_gamesys::component_enabled(world, *entity, "Terrain")) {
                let Some((_, mesh)) = self.terrains.get(&entity) else { continue };
                if mesh.count < 3 || mesh.vertices_count == 0 {
                    continue;
                }
                geometries.push(kit_radiance::TriangleGeometry::from_buffers(
                    gfx,
                    &mesh.vertices,
                    std::mem::size_of::<TerrainVertex>() as u64,
                    mesh.vertices_count - 1,
                    &mesh.indices,
                    mesh.count / 3,
                ));
                let transform = world.get::<kit_scene::GlobalTransform>(entity).map(|g| g.0).unwrap_or_default();
                transforms.push(instance_transform(transform));
            }
        }
        if geometries.is_empty() {
            acceleration.destroy(gfx);
            return;
        }
        if let Err(error) =
            acceleration.build_blases(gfx, &geometries).and_then(|_| acceleration.build_tlas(gfx, &transforms))
        {
            acceleration.destroy(gfx);
            log::warn!("ray scene disabled: acceleration structures could not be built: {error:#}");
            return;
        }
        if let Some(mut old) = self.ray_acceleration.take() {
            gfx.wait_idle();
            old.destroy(gfx);
        }
        self.ray_acceleration = Some(acceleration);
        self.ray_scene_ready = self.ray_acceleration.as_ref().and_then(|a| a.tlas()).is_some();
        if let Some(tlas) = self.ray_acceleration.as_ref().and_then(|a| a.tlas()) {
            self.update_graphics_tlas_descriptor(gfx, tlas.handle());
        }
    }

    fn update_graphics_tlas_descriptor(&self, gfx: &Gfx, tlas: vk::AccelerationStructureKHR) {
        if !gfx.caps.ray_query {
            return;
        }
        let set = self.ubo_set;
        let mut acceleration = vk::WriteDescriptorSetAccelerationStructureKHR::default()
            .acceleration_structures(std::slice::from_ref(&tlas));
        unsafe {
            gfx.device.update_descriptor_sets(
                &[vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(2)
                    .descriptor_type(vk::DescriptorType::ACCELERATION_STRUCTURE_KHR)
                    .push_next(&mut acceleration)],
                &[],
            );
        }
    }

    fn prepare_ray_buffers(&mut self, gfx: &Gfx, world: &World) {
        let Some(scene) = self.ray_scene.as_ref() else { return };
        if !self.ray_scene_ready
            || self.water_rt.is_none()
            || self.ray_acceleration.as_ref().and_then(|a| a.tlas()).is_none()
            || scene.ray_lights().next().is_none()
        {
            self.clear_ray_buffers(gfx);
            self.water_rt_sets.clear();
            return;
        }
        if self.ray_params.is_some() {
            return;
        }
        let result = (|| -> Result<_> {
            let params = Buffer::new(
                gfx,
                std::mem::size_of::<kit_radiance::WaterReflectionParams>() as u64,
                vk::BufferUsageFlags::UNIFORM_BUFFER,
                MemoryLocation::CpuToGpu,
                "water ray parameters",
            )?;
            let mut materials: Vec<_> = scene
                .geometry
                .iter()
                .map(|geometry| kit_radiance::WaterMaterial { radiance: geometry.material.to_array() })
                .collect();
            if materials.is_empty() {
                materials.push(kit_radiance::WaterMaterial { radiance: [1.0; 4] });
            }
            materials.resize(4096, materials[0]);
            let materials = Buffer::with_data(
                gfx,
                vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
                &materials,
                "water ray materials",
            )?;
            let environment = Buffer::new(
                gfx,
                std::mem::size_of::<kit_radiance::WaterEnvironment>() as u64,
                vk::BufferUsageFlags::UNIFORM_BUFFER,
                MemoryLocation::CpuToGpu,
                "water ray environment",
            )?;
            let lights: Vec<_> = scene
                .ray_lights()
                .map(|light| kit_radiance::WaterLight {
                    position_range: [light.position.x, light.position.y, light.position.z, light.range],
                    direction_kind: [light.direction.x, light.direction.y, light.direction.z, light.kind as u32 as f32],
                    color: [light.color.x, light.color.y, light.color.z, 1.0],
                })
                .collect();
            let lights = if lights.is_empty() {
                vec![kit_radiance::WaterLight { position_range: [0.0; 4], direction_kind: [0.0; 4], color: [0.0; 4] }]
            } else {
                lights
            };
            let lights = Buffer::with_data(
                gfx,
                vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
                &lights,
                "water ray lights",
            )?;
            Ok((params, materials, environment, lights))
        })();
        match result {
            Ok((params, materials, environment, lights)) => {
                self.ray_params = Some(params);
                self.ray_materials = Some(materials);
                self.ray_environment = Some(environment);
                self.ray_lights = Some(lights);
            }
            Err(error) => {
                log::warn!("water ray resources disabled: {error:#}");
                self.clear_ray_buffers(gfx);
                self.water_rt_sets.clear();
            }
        }
        let _ = world;
    }

    fn clear_ray_buffers(&mut self, gfx: &Gfx) {
        for buffer in
            [self.ray_params.take(), self.ray_materials.take(), self.ray_environment.take(), self.ray_lights.take()]
                .into_iter()
                .flatten()
        {
            let mut buffer = buffer;
            buffer.destroy(gfx);
        }
    }

    fn update_ray_descriptors(
        &mut self,
        gfx: &Gfx,
        extent: vk::Extent2D,
        output: vk::ImageView,
        view: &View,
        world: &World,
    ) -> bool {
        let (Some(set), Some(acceleration), Some(params), Some(materials), Some(environment), Some(lights)) = (
            self.ray_set,
            self.ray_acceleration.as_ref(),
            self.ray_params.as_mut(),
            self.ray_materials.as_ref(),
            self.ray_environment.as_mut(),
            self.ray_lights.as_ref(),
        ) else {
            self.water_rt_sets.clear();
            return false;
        };
        let Some(tlas) = acceleration.tlas() else {
            self.water_rt_sets.clear();
            return false;
        };
        let water_origin = world
            .storage::<crate::Water>()
            .and_then(|waters| waters.iter().find(|(e, _)| kit_scene::is_active(world, *e)).map(|(e, _)| e))
            .and_then(|e| world.get::<kit_scene::GlobalTransform>(e))
            .map(|transform| transform.0.w_axis.truncate())
            .unwrap_or(glam::Vec3::ZERO);
        params.write(
            0,
            &[kit_radiance::WaterReflectionParams {
                camera_pos: view.camera_pos.extend(1.0).into(),
                water_origin: water_origin.extend(1.0).into(),
                water_normal: [0.0, 1.0, 0.0, 0.0],
                viewport: [extent.width as f32, extent.height as f32, 0.0, 0.0],
                inv_view_proj: view.view_proj().inverse().to_cols_array_2d(),
            }],
        );
        environment.write(
            0,
            &[kit_radiance::WaterEnvironment {
                radiance: self.ray_scene.as_ref().map_or([0.0; 4], |s| s.environment.into()),
            }],
        );
        let tlas_handle = tlas.handle();
        let mut acceleration_info = vk::WriteDescriptorSetAccelerationStructureKHR::default()
            .acceleration_structures(std::slice::from_ref(&tlas_handle));
        let buffer_info =
            |buffer: &Buffer| vk::DescriptorBufferInfo::default().buffer(buffer.buffer).offset(0).range(buffer.size);
        let params_info = buffer_info(params);
        let material_info = buffer_info(materials);
        let environment_info = buffer_info(environment);
        let lights_info = buffer_info(lights);
        let image_info = vk::DescriptorImageInfo::default().image_view(output).image_layout(vk::ImageLayout::GENERAL);
        unsafe {
            gfx.device.update_descriptor_sets(
                &[
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(0)
                        .descriptor_type(vk::DescriptorType::ACCELERATION_STRUCTURE_KHR)
                        .push_next(&mut acceleration_info),
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(1)
                        .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                        .buffer_info(std::slice::from_ref(&params_info)),
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(2)
                        .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                        .image_info(std::slice::from_ref(&image_info)),
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(3)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(std::slice::from_ref(&material_info)),
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(4)
                        .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                        .buffer_info(std::slice::from_ref(&environment_info)),
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(5)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(std::slice::from_ref(&lights_info)),
                ],
                &[],
            );
        }
        self.water_rt_sets = vec![set];
        true
    }

    fn prepare_material_shaders(&mut self, gfx: &Gfx, world: &World, resources: &Resources) {
        let mut wanted: std::collections::HashSet<String> = world
            .storage::<kit_gamesys::Model>()
            .map(|models| {
                models
                    .iter()
                    .filter_map(|(_, m)| (!m.fragment_shader.is_empty()).then(|| m.fragment_shader.clone()))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(grass) = world.storage::<crate::TerrainGrass>() {
            wanted.extend(grass.iter().map(|(_, grass)| grass.shader.clone()).filter(|path| !path.is_empty()));
        }
        let changed_root = !self.material_root.as_ref().is_some_and(|root| root.same_source(resources));
        let stale: Vec<_> =
            self.material_shaders.keys().filter(|path| changed_root || !wanted.contains(*path)).cloned().collect();
        if !stale.is_empty() {
            gfx.wait_idle();
            for path in stale {
                if let Some(mut old) = self.material_shaders.remove(&path) {
                    old.destroy(gfx);
                }
            }
        }
        self.material_root = Some(resources.clone());
        let check = self.last_material_check.elapsed() > Duration::from_millis(700);
        if check {
            self.last_material_check = Instant::now();
        }
        for path in wanted {
            let modified = resources.modified(&path);
            if self.material_shaders.get(&path).is_some_and(|old| !check || old.modified == modified) {
                continue;
            }
            if let Some(mut old) = self.material_shaders.remove(&path) {
                gfx.wait_idle();
                old.destroy(gfx);
            }
            let result = (|| -> Result<ShaderModule> {
                let bytes = resources.read_bytes(&path)?;
                let words = kit_graphics::validate_material_fragment(&bytes)?;
                let module = unsafe {
                    gfx.device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)?
                };
                Ok(ShaderModule { module })
            })();
            let shader = match result {
                Ok(shader) => Some(shader),
                Err(error) => {
                    if let Some(mut console) = world.try_resource_mut::<kit_core::Console>() {
                        console.error("render", format!("material shader {path}: {error:#}"));
                    }
                    log::error!("material shader {path}: {error:#}");
                    None
                }
            };
            self.material_shaders.insert(
                path,
                MaterialShader {
                    modified,
                    shader,
                    pipelines: HashMap::new(),
                    instanced_pipelines: HashMap::new(),
                    terrain_grass_pipelines: HashMap::new(),
                },
            );
        }
    }

    fn prepare_material_pipelines(&mut self, gfx: &Gfx, format: vk::Format) {
        let vertex = VertexLayout {
            stride: std::mem::size_of::<Vertex>() as u32,
            attributes: vec![
                (0, vk::Format::R32G32B32_SFLOAT, 0),
                (1, vk::Format::R32G32B32_SFLOAT, 12),
                (2, vk::Format::R32G32_SFLOAT, 24),
            ],
        };
        for (path, material) in &mut self.material_shaders {
            let Some(fragment) = &material.shader else { continue };
            if material.pipelines.contains_key(&format) {
                continue;
            }
            let base = |vs_entry| PipelineDesc {
                shader: &self.shader,
                vs_entry,
                fs_entry: c"fs_main",
                layout: self.layout,
                vertex: Some(vertex.clone()),
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                cull: vk::CullModeFlags::NONE,
                polygon: vk::PolygonMode::FILL,
                depth_test: true,
                depth_write: true,
                blend: Blend::None,
                color_format: format,
                depth_format: Some(DEPTH_FORMAT),
                samples: self.samples,
            };
            let result =
                kit_graphics::create_pipeline_with_fragment(gfx, &base(c"vs_mesh"), fragment).and_then(|opaque| {
                    match kit_graphics::create_pipeline_with_fragment(
                        gfx,
                        &PipelineDesc { depth_write: false, blend: Blend::Alpha, ..base(c"vs_mesh") },
                        fragment,
                    ) {
                        Ok(blended) => Ok((opaque, blended)),
                        Err(error) => {
                            unsafe { gfx.device.destroy_pipeline(opaque, None) };
                            Err(error)
                        }
                    }
                });
            let pipelines = match result {
                Ok(pipelines) => Some(pipelines),
                Err(error) => {
                    log::error!("material shader {path}: {error:#}");
                    None
                }
            };
            material.pipelines.insert(format, pipelines);
            let result =
                kit_graphics::create_instanced_pipeline(gfx, &base(c"vs_instanced"), fragment, &instance_layout())
                    .and_then(|opaque| {
                        match kit_graphics::create_instanced_pipeline(
                            gfx,
                            &PipelineDesc { depth_write: false, blend: Blend::Alpha, ..base(c"vs_instanced") },
                            fragment,
                            &instance_layout(),
                        ) {
                            Ok(blended) => Ok((opaque, blended)),
                            Err(error) => {
                                unsafe { gfx.device.destroy_pipeline(opaque, None) };
                                Err(error)
                            }
                        }
                    });
            let pipelines = match result {
                Ok(pipelines) => Some(pipelines),
                Err(error) => {
                    log::error!("instanced material shader {path}: {error:#}");
                    None
                }
            };
            material.instanced_pipelines.insert(format, pipelines);
        }
    }

    fn prepare_terrain_grass_pipelines(&mut self, gfx: &Gfx, world: &World, format: vk::Format) {
        let Some(grasses) = world.storage::<crate::TerrainGrass>() else { return };
        for (_, grass) in grasses.iter() {
            let Some(material) = self.material_shaders.get_mut(&grass.shader) else { continue };
            let Some(fragment) = &material.shader else { continue };
            if material.terrain_grass_pipelines.contains_key(&format) {
                continue;
            }
            let desc = PipelineDesc {
                shader: &self.shader,
                vs_entry: c"vs_terrain_grass",
                fs_entry: c"fs_main",
                layout: self.layout,
                vertex: None,
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                cull: vk::CullModeFlags::NONE,
                polygon: vk::PolygonMode::FILL,
                depth_test: true,
                depth_write: true,
                blend: Blend::None,
                color_format: format,
                depth_format: Some(DEPTH_FORMAT),
                samples: self.samples,
            };
            let pipeline = match kit_graphics::create_pipeline_with_fragment(gfx, &desc, fragment) {
                Ok(pipeline) => Some(pipeline),
                Err(error) => {
                    log::error!("terrain grass shader {}: {error:#}", grass.shader);
                    None
                }
            };
            material.terrain_grass_pipelines.insert(format, pipeline);
        }
    }

    /// A loaded imported model by its project path.
    fn imported(&self, res: &Resources, asset: &str) -> Option<&ImportedGeometry> {
        let path = res.resolve(asset).ok()?;
        self.imported_meshes.get(&path)?.as_ref().map(|m| &m.geometry)
    }

    fn prepare_imported_meshes(&mut self, gfx: &Gfx, world: &World, resources: &Resources) {
        let wanted: HashMap<PathBuf, String> = draw::wanted_models(world)
            .into_iter()
            .filter_map(|asset| Some((resources.resolve(&asset).ok()?, asset)))
            .collect();
        let mut idle = false;
        self.imported_meshes.retain(|path, mesh| {
            if wanted.contains_key(path) {
                return true;
            }
            if let Some(imported) = mesh {
                if !idle {
                    gfx.wait_idle();
                    idle = true;
                }
                imported.mesh.vertices.destroy(gfx);
                imported.mesh.indices.destroy(gfx);
            }
            false
        });
        for (path, asset) in wanted {
            self.imported_meshes.entry(path.clone()).or_insert_with(|| {
                match ImportedMesh::load(gfx, resources, &asset) {
                    Ok(mesh) => Some(mesh),
                    Err(error) => {
                        if let Some(mut console) = world.try_resource_mut::<kit_core::Console>() {
                            console.error("render", format!("{}: {error:#}", path.display()));
                        }
                        None
                    }
                }
            });
        }
    }

    /// Upload CPU-deformed meshes whose revision changed. Replaced buffers are
    /// kept until the frames that might still read them are done (no stall).
    fn prepare_deformed(&mut self, gfx: &Gfx, world: &World) {
        self.prepared += 1;
        let now = self.prepared;
        // Frames in flight + a margin.
        let (old, keep): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.retired).into_iter().partition(|(at, _)| now >= at + 4);
        self.retired = keep;
        for (_, mut m) in old {
            m.vertices.destroy(gfx);
            m.indices.destroy(gfx);
        }
        let deformed = world.try_resource::<draw::Deformed>();
        let live: HashMap<Entity, u64> =
            deformed.as_ref().map(|d| d.meshes.iter().map(|(e, m)| (*e, m.revision)).collect()).unwrap_or_default();
        let gone: Vec<Entity> = self.deformed.keys().filter(|e| !live.contains_key(e)).copied().collect();
        for e in gone {
            if let Some((_, m, _)) = self.deformed.remove(&e) {
                self.retired.push((now, m));
            }
        }
        let Some(deformed) = deformed else { return };
        for (e, mesh) in &deformed.meshes {
            if self.deformed.get(e).is_some_and(|(rev, _, _)| *rev == mesh.revision) || mesh.vertices.is_empty() {
                continue;
            }
            let indices: Vec<u32> = (0..mesh.vertices.len() as u32).collect();
            let colored = mesh.colored_vertices();
            let built = (|| -> Result<GpuMesh> {
                let vertices = match &colored {
                    Some(c) => Buffer::with_data(
                        gfx,
                        geometry_buffer_usage(gfx, vk::BufferUsageFlags::VERTEX_BUFFER),
                        c,
                        "deformed",
                    )?,
                    None => Buffer::with_data(
                        gfx,
                        geometry_buffer_usage(gfx, vk::BufferUsageFlags::VERTEX_BUFFER),
                        &mesh.vertices,
                        "deformed",
                    )?,
                };
                Ok(GpuMesh {
                    vertices,
                    indices: Buffer::with_data(
                        gfx,
                        geometry_buffer_usage(gfx, vk::BufferUsageFlags::INDEX_BUFFER),
                        &indices,
                        "deformed",
                    )?,
                    count: indices.len() as u32,
                    vertices_count: mesh.vertices.len() as u32,
                })
            })();
            match built {
                Ok(m) => {
                    if let Some((_, old, _)) = self.deformed.insert(*e, (mesh.revision, m, colored.is_some())) {
                        self.retired.push((now, old));
                    }
                }
                Err(err) => log::error!("deformed mesh: {err:#}"),
            }
        }
    }

    /// Build or rebuild terrain meshes whose heights or colors changed.
    fn prepare_terrains(&mut self, gfx: &Gfx, world: &World) {
        let live: Vec<(Entity, u64)> = world
            .storage::<Terrain>()
            .map(|s| s.iter().map(|(e, t)| (e, t.fingerprint())).collect())
            .unwrap_or_default();
        let stale: Vec<Entity> = self
            .terrains
            .iter()
            .filter(|(e, (fp, _))| !live.iter().any(|(le, lfp)| le == *e && lfp == fp))
            .map(|(e, _)| *e)
            .collect();
        if !stale.is_empty() {
            gfx.wait_idle();
            for e in stale {
                if let Some((_, mut m)) = self.terrains.remove(&e) {
                    m.vertices.destroy(gfx);
                    m.indices.destroy(gfx);
                }
            }
        }
        for (e, fp) in live {
            if self.terrains.contains_key(&e) {
                continue;
            }
            let t = world.get::<Terrain>(e).unwrap();
            let data = terrain_mesh(&t);
            let mesh = (|| -> Result<GpuMesh> {
                Ok(GpuMesh {
                    vertices: Buffer::with_data(
                        gfx,
                        geometry_buffer_usage(gfx, vk::BufferUsageFlags::VERTEX_BUFFER),
                        &data.0,
                        "terrain",
                    )?,
                    indices: Buffer::with_data(
                        gfx,
                        geometry_buffer_usage(gfx, vk::BufferUsageFlags::INDEX_BUFFER),
                        &data.1,
                        "terrain",
                    )?,
                    count: data.1.len() as u32,
                    vertices_count: data.0.len() as u32,
                })
            })();
            match mesh {
                Ok(m) => {
                    self.terrains.insert(e, (fp, m));
                }
                Err(err) => log::error!("terrain mesh: {err:#}"),
            }
        }
    }

    fn prepare_grass_heights(&mut self, gfx: &Gfx, world: &World) {
        let wanted: HashMap<Entity, u64> = world
            .storage::<crate::TerrainGrass>()
            .map(|grass| {
                grass
                    .iter()
                    .filter_map(|(_, g)| world.get::<Terrain>(g.terrain).map(|t| (g.terrain, t.fingerprint())))
                    .collect()
            })
            .unwrap_or_default();
        let stale: Vec<_> = self
            .grass_heights
            .iter()
            .filter_map(|(e, h)| (wanted.get(e) != Some(&h.fingerprint)).then_some(*e))
            .collect();
        if !stale.is_empty() {
            gfx.wait_idle();
            for e in stale {
                if let Some(mut heights) = self.grass_heights.remove(&e) {
                    unsafe {
                        let _ = gfx.device.free_descriptor_sets(self.pool, &[heights.set]);
                    }
                    heights.buffer.destroy(gfx);
                }
            }
        }
        for (entity, fingerprint) in wanted {
            if self.grass_heights.contains_key(&entity) {
                continue;
            }
            let Some(terrain) = world.get::<Terrain>(entity) else { continue };
            if terrain.resolution < 2
                || terrain.heights.len() < (terrain.resolution as usize).saturating_mul(terrain.resolution as usize)
            {
                continue;
            }
            let result = (|| -> Result<GrassHeights> {
                let mut buffer =
                    Buffer::with_data(gfx, vk::BufferUsageFlags::STORAGE_BUFFER, &terrain.heights, "grass heights")?;
                let set = match unsafe {
                    gfx.device.allocate_descriptor_sets(
                        &vk::DescriptorSetAllocateInfo::default()
                            .descriptor_pool(self.pool)
                            .set_layouts(&[self.grass_layout]),
                    )
                } {
                    Ok(sets) => sets[0],
                    Err(error) => {
                        buffer.destroy(gfx);
                        return Err(error.into());
                    }
                };
                let info = [vk::DescriptorBufferInfo::default().buffer(buffer.buffer).offset(0).range(buffer.size)];
                unsafe {
                    gfx.device.update_descriptor_sets(
                        &[vk::WriteDescriptorSet::default()
                            .dst_set(set)
                            .dst_binding(0)
                            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                            .buffer_info(&info)],
                        &[],
                    );
                }
                Ok(GrassHeights { fingerprint, buffer, set })
            })();
            match result {
                Ok(heights) => {
                    self.grass_heights.insert(entity, heights);
                }
                Err(error) => log::error!("terrain grass heights: {error:#}"),
            }
        }
    }

    fn free_texture(&mut self, gfx: &Gfx, mut t: Texture) {
        gfx.wait_idle();
        unsafe {
            let _ = gfx.device.free_descriptor_sets(self.pool, &[t.set]);
        }
        t.image.destroy(gfx);
    }

    fn texture(&self, path: &str) -> vk::DescriptorSet {
        if path.is_empty() {
            return self.white.set;
        }
        self.textures.get(path).map(|t| t.set).unwrap_or(self.white.set)
    }

    /// Record drawing commands for `world` as seen by `view` into `target`.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        gfx: &Gfx,
        cmd: vk::CommandBuffer,
        frame_index: usize,
        target: &Target,
        view: &View,
        world: &World,
    ) -> Result<()> {
        if target.extent.width == 0 || target.extent.height == 0 {
            return Ok(());
        }
        // Uniform slot: one per view per frame in flight.
        if frame_index != self.last_frame {
            self.last_frame = frame_index;
            self.view_slot = 0;
        }
        let slot = (frame_index % FRAMES) * MAX_VIEWS_PER_FRAME + self.view_slot.min(MAX_VIEWS_PER_FRAME - 1);
        self.view_slot += 1;

        // Post-processing volumes: none active = the direct path, unchanged.
        let frame = if view.post {
            kit_post::frame(world, &crate::camera_info(view, false), target.extent.width, target.extent.height)
        } else {
            None
        };
        self.ensure_shadow_resources(gfx)?;
        let shadow_matrix = self.render_scene_shadow(gfx, cmd, slot, view, world)?;
        self.render_volume_shadows(gfx, cmd, frame_index, slot, target.extent, view, world)?;
        match frame {
            None => self.draw_scene(gfx, cmd, slot, target, view, world, false, shadow_matrix).map(|_| ()),
            Some(frame) => self.render_post(gfx, cmd, slot, target, view, world, &frame, shadow_matrix),
        }
    }

    /// Draw the scene into `target` (left in COLOR_ATTACHMENT_OPTIMAL).
    /// `keep_depth` stores the depth buffer for post-processing. Returns the
    /// attachment set used.
    #[allow(clippy::too_many_arguments)]
    fn draw_scene(
        &mut self,
        gfx: &Gfx,
        cmd: vk::CommandBuffer,
        slot: usize,
        target: &Target,
        view: &View,
        world: &World,
        keep_depth: bool,
        shadow_matrix: Option<ShadowView>,
    ) -> Result<usize> {
        let mut water_radiance_written = false;
        self.pipelines_for(gfx, target.format)?;
        self.prepare_material_pipelines(gfx, target.format);
        self.prepare_terrain_grass_pipelines(gfx, world, target.format);
        let resources = world.try_resource::<Resources>();
        let mut list = draw::draw_list(world, view, |asset| resources.as_ref().and_then(|r| self.imported(r, asset)));
        let has_water = list.blended.iter().any(|item| item.geometry == Geometry::Water);
        let att_index = self.ensure_attachments(gfx, target.format, target.extent, has_water)?;
        let water_radiance_enabled = has_water
            && self.ray_tracing_available()
            && self.ray_scene_ready
            && self.ray_scene.as_ref().is_some_and(kit_radiance::Scene::ready_for_hardware)
            && self.ray_scene.as_ref().is_some_and(|scene| scene.ray_lights().next().is_some())
            && self.ray_acceleration.as_ref().is_some_and(|acceleration| acceleration.tlas().is_some())
            && self.water_rt.is_some()
            && self.attachments[att_index].radiance.is_some()
            && self.update_ray_descriptors(
                gfx,
                target.extent,
                self.attachments[att_index].radiance.as_ref().map_or(vk::ImageView::null(), |image| image.view),
                view,
                world,
            );
        if water_radiance_enabled {
            for item in &mut list.blended {
                if item.geometry == Geometry::Water {
                    item.uniforms.emission[3] = 1.0;
                }
            }
        }
        let (opaque, mut instances) = draw::batches(&list.opaque, true);
        let (mut blended, blended_instances) = draw::batches(&list.blended, false);
        let blended_offset = instances.len() as u32;
        for batch in &mut blended {
            batch.first_instance += blended_offset;
        }
        instances.extend(blended_instances);
        let instance_buffer = if self.view_slot <= MAX_VIEWS_PER_FRAME && !instances.is_empty() {
            let size = (instances.len() * std::mem::size_of::<DrawUniforms>()) as u64;
            if self.instance_buffers[slot].as_ref().is_none_or(|buffer| buffer.size < size) {
                if let Some(mut old) = self.instance_buffers[slot].take() {
                    old.destroy(gfx);
                }
                self.instance_buffers[slot] = Some(Buffer::new(
                    gfx,
                    size.next_power_of_two(),
                    vk::BufferUsageFlags::VERTEX_BUFFER,
                    MemoryLocation::CpuToGpu,
                    "draw instances",
                )?);
            }
            let buffer = self.instance_buffers[slot].as_mut().unwrap();
            buffer.write(0, &instances);
            Some(buffer.buffer)
        } else {
            None
        };
        let device = &gfx.device;

        let mut uniforms = draw::frame_uniforms(world, view);
        uniforms.ray_flags[1] = if gfx.caps.ray_query && self.ray_scene_ready
        {
            1.0
        } else {
            0.0
        };
        if let Some(shadow) = shadow_matrix {
            uniforms.shadow_view_proj = shadow.matrix.to_cols_array_2d();
            uniforms.light_dir[3] = shadow.light as f32;
        }
        if let Some(frame) = &self.volume_frame {
            draw::apply_volume_channels(&mut uniforms, world, &frame.channels);
        }
        let water_set = self.water_set_for(gfx, att_index)?;
        let debug_volumes = self.volume.as_ref().is_some_and(|v| v.has_debug() && self.volume_frame.is_some());
        if debug_volumes {
            let samples = self.samples;
            if let Some(volume) = self.volume.as_mut() {
                volume.prepare_debug(gfx, target.format, DEPTH_FORMAT, samples)?;
            }
        }
        let offset = slot as u64 * UBO_STRIDE;
        self.ubo.write(offset as usize, std::slice::from_ref(&uniforms));

        let att = &self.attachments[att_index];
        let p = &self.pipelines[&target.format];
        let clear = srgb_to_linear(view.clear);

        // Attachment layouts: contents are discarded each frame.
        if let Some(c) = &att.color {
            gfx.image_barrier(
                cmd,
                c.image,
                vk::ImageAspectFlags::COLOR,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
                (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
            );
        }
        gfx.image_barrier(
            cmd,
            att.depth.image,
            vk::ImageAspectFlags::DEPTH,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
            (vk::PipelineStageFlags::LATE_FRAGMENT_TESTS, vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE),
            (
                vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
                vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
            ),
        );

        let clear_value = vk::ClearValue { color: vk::ClearColorValue { float32: clear.to_array() } };
        let mut color_att = vk::RenderingAttachmentInfo::default()
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(clear_value);
        match &att.color {
            Some(msaa) => {
                color_att = color_att
                    .image_view(msaa.view)
                    .store_op(vk::AttachmentStoreOp::DONT_CARE)
                    .resolve_mode(vk::ResolveModeFlags::AVERAGE)
                    .resolve_image_view(target.view)
                    .resolve_image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);
            }
            None => color_att = color_att.image_view(target.view),
        }
        let depth_att = vk::RenderingAttachmentInfo::default()
            .image_view(att.depth.view)
            .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(if keep_depth || has_water {
                vk::AttachmentStoreOp::STORE
            } else {
                vk::AttachmentStoreOp::DONT_CARE
            })
            .clear_value(vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth: 1.0, stencil: 0 } });
        let first_color = if has_water {
            color_att.store_op(vk::AttachmentStoreOp::STORE).resolve_mode(vk::ResolveModeFlags::NONE)
        } else {
            color_att
        };
        let colors = [first_color];
        let rendering = vk::RenderingInfo::default()
            .render_area(vk::Rect2D { offset: vk::Offset2D::default(), extent: target.extent })
            .layer_count(1)
            .color_attachments(&colors)
            .depth_attachment(&depth_att);

        let push = |p: &DrawUniforms| unsafe {
            device.cmd_push_constants(
                cmd,
                self.layout,
                vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                0,
                bytemuck::bytes_of(p),
            );
        };

        unsafe {
            device.cmd_begin_rendering(cmd, &rendering);
            device.cmd_set_viewport(
                cmd,
                0,
                &[vk::Viewport {
                    x: 0.0,
                    y: 0.0,
                    width: target.extent.width as f32,
                    height: target.extent.height as f32,
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
            device.cmd_set_scissor(cmd, 0, &[vk::Rect2D { offset: vk::Offset2D::default(), extent: target.extent }]);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.layout,
                0,
                &[self.ubo_set, self.white.set],
                &[offset as u32],
            );
            // Set 2 carries the shadow mask lit meshes read.
            device.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::GRAPHICS, self.layout, 2, &[water_set], &[]);

            if view.backdrop || world.try_resource::<crate::SkyFrame>().is_some_and(|sky| sky.enabled) {
                device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, p.backdrop);
                device.cmd_draw(cmd, 3, 1, 0, 0);
            }

            let bind_mesh = |m: &GpuMesh| {
                device.cmd_bind_vertex_buffers(cmd, 0, &[m.vertices.buffer], &[0]);
                device.cmd_bind_index_buffer(cmd, m.indices.buffer, 0, vk::IndexType::UINT32);
            };
            let bind_tex = |set: vk::DescriptorSet| {
                device.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::GRAPHICS, self.layout, 1, &[set], &[]);
            };
            let mesh_for = |geometry: &Geometry| -> Option<&GpuMesh> {
                match geometry {
                    Geometry::Builtin(kind) => self.meshes.get(kind),
                    Geometry::Imported(asset) => {
                        let path = resources.as_ref()?.resolve(asset).ok()?;
                        self.imported_meshes.get(&path)?.as_ref().map(|m| &m.mesh)
                    }
                    Geometry::Deformed(e) => self.deformed.get(e).map(|(_, m, _)| m),
                    Geometry::Water => None,
                }
            };
            let pipeline_for = |pass: Pass| match pass {
                Pass::Opaque if view.wireframe => p.wire.unwrap_or(p.mesh),
                Pass::Opaque => p.mesh,
                Pass::Blended => p.mesh_blend,
                Pass::Sprite => p.sprite,
                Pass::Colored if view.wireframe => p.terrain_wire.unwrap_or(p.terrain),
                Pass::Colored => p.terrain,
            };
            let material_pipeline = |item: &draw::DrawItem| {
                if view.wireframe {
                    return None;
                }
                let (opaque, blended) =
                    self.material_shaders.get(&item.fragment_shader)?.pipelines.get(&target.format)?.as_ref()?;
                match item.pass {
                    Pass::Opaque => Some(*opaque),
                    Pass::Blended => Some(*blended),
                    _ => None,
                }
            };
            let instanced_pipeline = |item: &draw::DrawItem| {
                if item.pass == Pass::Colored {
                    return None;
                }
                if !view.wireframe {
                    if let Some(material) = self.material_shaders.get(&item.fragment_shader) {
                        if material.pipelines.get(&target.format).and_then(|p| p.as_ref()).is_some() {
                            let (opaque, blended) = material.instanced_pipelines.get(&target.format)?.as_ref()?;
                            return match item.pass {
                                Pass::Opaque => Some(*opaque),
                                Pass::Blended => Some(*blended),
                                _ => None,
                            };
                        }
                    }
                }
                Some(match item.pass {
                    Pass::Opaque if view.wireframe => p.wire_instanced.unwrap_or(p.mesh_instanced),
                    Pass::Opaque => p.mesh_instanced,
                    Pass::Blended => p.mesh_blend_instanced,
                    Pass::Sprite => p.sprite_instanced,
                    Pass::Colored => return None,
                })
            };
            let draw = |batch: &draw::DrawBatch, current: &mut Option<vk::Pipeline>| {
                let item = &batch.item;
                if item.geometry == Geometry::Water {
                    const WATER_VERTICES: u32 = 48 * 48 * 6;
                    let start = batch.first_instance as usize;
                    if batch.instance_count > 1 {
                        if let Some(buffer) = instance_buffer {
                            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, p.water_instanced);
                            device.cmd_bind_vertex_buffers(cmd, 1, &[buffer], &[0]);
                            device.cmd_draw(cmd, WATER_VERTICES, batch.instance_count, 0, batch.first_instance);
                            *current = Some(p.water_instanced);
                            return;
                        }
                    }
                    device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, p.water);
                    for uniforms in &instances[start..start + batch.instance_count as usize] {
                        push(uniforms);
                        device.cmd_draw(cmd, WATER_VERTICES, 1, 0, 0);
                    }
                    *current = Some(p.water);
                    return;
                }
                let Some(mesh) = mesh_for(&item.geometry) else { return };
                if batch.instance_count > 1 {
                    if let (Some(buffer), Some(pipeline)) = (instance_buffer, instanced_pipeline(item)) {
                        if *current != Some(pipeline) {
                            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
                            *current = Some(pipeline);
                        }
                        bind_mesh(mesh);
                        device.cmd_bind_vertex_buffers(cmd, 1, &[buffer], &[0]);
                        bind_tex(self.texture(&item.texture));
                        device.cmd_draw_indexed(
                            cmd,
                            item.count.unwrap_or(mesh.count),
                            batch.instance_count,
                            item.first,
                            0,
                            batch.first_instance,
                        );
                        return;
                    }
                }
                let pipeline = material_pipeline(item).unwrap_or_else(|| pipeline_for(item.pass));
                if *current != Some(pipeline) {
                    device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
                    *current = Some(pipeline);
                }
                bind_mesh(mesh);
                bind_tex(self.texture(&item.texture));
                let start = batch.first_instance as usize;
                for uniforms in &instances[start..start + batch.instance_count as usize] {
                    push(uniforms);
                    device.cmd_draw_indexed(cmd, item.count.unwrap_or(mesh.count), 1, item.first, 0, 0);
                }
            };

            let mut current = None;
            for batch in &opaque {
                draw(batch, &mut current);
            }

            if !view.wireframe {
                if let Some(grass) = world.storage::<crate::TerrainGrass>() {
                    for (controller, grass) in grass.iter() {
                        if !kit_scene::is_active(world, controller) {
                            continue;
                        }
                        let Some(terrain) = world.get::<Terrain>(grass.terrain) else { continue };
                        let Some(transform) = world.get::<kit_scene::GlobalTransform>(grass.terrain).map(|g| g.0)
                        else {
                            continue;
                        };
                        let Some((columns, rows)) = crate::terrain_grass_grid(&terrain, transform, grass.spacing)
                        else {
                            continue;
                        };
                        let Some(heights) = self.grass_heights.get(&grass.terrain) else { continue };
                        let Some(pipeline) = self
                            .material_shaders
                            .get(&grass.shader)
                            .and_then(|material| material.terrain_grass_pipelines.get(&target.format))
                            .and_then(|pipeline| *pipeline)
                        else {
                            continue;
                        };
                        device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
                        device.cmd_bind_descriptor_sets(
                            cmd,
                            vk::PipelineBindPoint::GRAPHICS,
                            self.layout,
                            3,
                            &[heights.set],
                            &[],
                        );
                        push(&DrawUniforms {
                            model: transform.to_cols_array_2d(),
                            color: [1.0; 4],
                            extra: [columns as f32, rows as f32, terrain.size, terrain.resolution as f32],
                            surface: [grass.length, 0.0, 0.0, 0.0],
                            emission: [0.0; 4],
                        });
                        device.cmd_draw(cmd, 72, columns * rows, 0, 0);
                    }
                }
            }

            // Terrain.
            if !self.terrains.is_empty() {
                let pipeline = if view.wireframe { p.terrain_wire.unwrap_or(p.terrain) } else { p.terrain };
                device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
                bind_tex(self.white.set);
                for t in &list.terrains {
                    let Some((_, mesh)) = self.terrains.get(&t.entity) else { continue };
                    bind_mesh(mesh);
                    push(&t.uniforms);
                    device.cmd_draw_indexed(cmd, mesh.count, 1, 0, 0, 0);
                }
            }

            // Grid (after opaque geometry so it is hidden behind objects).
            if let Some(m) = draw::grid_transform(view) {
                device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, p.grid);
                let plane_mesh = &self.meshes[&MeshKind::Plane];
                bind_mesh(plane_mesh);
                bind_tex(self.white.set);
                push(&DrawUniforms {
                    model: m.to_cols_array_2d(),
                    color: [1.0; 4],
                    extra: [0.0; 4],
                    surface: [0.0; 4],
                    emission: [0.0; 4],
                });
                device.cmd_draw_indexed(cmd, plane_mesh.count, 1, 0, 0, 0);
            }

            if has_water {
                device.cmd_end_rendering(cmd);
                let radiance_image = self
                    .water_radiance_target
                    .filter(|r| r.extent == target.extent)
                    .map(|r| r.image)
                    .or_else(|| att.radiance.as_ref().map(|r| r.image));
                if water_radiance_enabled {
                    if let Some(pipeline) = &self.water_rt {
                        if !self.water_rt_sets.is_empty() {
                            if let Some(image) = radiance_image {
                                let old_layout = if self.water_radiance_initialized {
                                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
                                } else {
                                    vk::ImageLayout::UNDEFINED
                                };
                                gfx.image_barrier(
                                    cmd,
                                    image,
                                    vk::ImageAspectFlags::COLOR,
                                    old_layout,
                                    vk::ImageLayout::GENERAL,
                                    (
                                        if self.water_radiance_initialized {
                                            vk::PipelineStageFlags::FRAGMENT_SHADER
                                        } else {
                                            vk::PipelineStageFlags::TOP_OF_PIPE
                                        },
                                        if self.water_radiance_initialized {
                                            vk::AccessFlags::SHADER_READ
                                        } else {
                                            vk::AccessFlags::empty()
                                        },
                                    ),
                                    (vk::PipelineStageFlags::RAY_TRACING_SHADER_KHR, vk::AccessFlags::SHADER_WRITE),
                                );
                            }
                            let dispatched = pipeline
                                .dispatch(cmd, &self.water_rt_sets, target.extent.width, target.extent.height)
                                .is_ok();
                            if dispatched {
                                if let Some(image) = radiance_image {
                                    gfx.image_barrier(
                                        cmd,
                                        image,
                                        vk::ImageAspectFlags::COLOR,
                                        vk::ImageLayout::GENERAL,
                                        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                                        (vk::PipelineStageFlags::RAY_TRACING_SHADER_KHR, vk::AccessFlags::SHADER_WRITE),
                                        (vk::PipelineStageFlags::FRAGMENT_SHADER, vk::AccessFlags::SHADER_READ),
                                    );
                                    water_radiance_written = true;
                                }
                            }
                        }
                    }
                }
                let color_image = att.color.as_ref().map_or(target.image, |c| c.image);
                gfx.image_barrier(
                    cmd,
                    color_image,
                    vk::ImageAspectFlags::COLOR,
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                    (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
                    (
                        vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                        vk::AccessFlags::COLOR_ATTACHMENT_READ | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                    ),
                );
                gfx.image_barrier(
                    cmd,
                    att.depth.image,
                    vk::ImageAspectFlags::DEPTH,
                    vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
                    vk::ImageLayout::DEPTH_STENCIL_READ_ONLY_OPTIMAL,
                    (
                        vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
                        vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                    ),
                    (
                        vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS | vk::PipelineStageFlags::FRAGMENT_SHADER,
                        vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ | vk::AccessFlags::SHADER_READ,
                    ),
                );
                let color = [color_att.load_op(vk::AttachmentLoadOp::LOAD)];
                let depth = depth_att
                    .image_layout(vk::ImageLayout::DEPTH_STENCIL_READ_ONLY_OPTIMAL)
                    .load_op(vk::AttachmentLoadOp::LOAD)
                    .store_op(if keep_depth { vk::AttachmentStoreOp::STORE } else { vk::AttachmentStoreOp::DONT_CARE });
                let rendering = vk::RenderingInfo::default()
                    .render_area(vk::Rect2D { offset: vk::Offset2D::default(), extent: target.extent })
                    .layer_count(1)
                    .color_attachments(&color)
                    .depth_attachment(&depth);
                device.cmd_begin_rendering(cmd, &rendering);
                device.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.layout,
                    2,
                    &[water_set],
                    &[],
                );
            }

            // Sprites and translucent model parts, back to front.
            current = None;
            for batch in &blended {
                draw(batch, &mut current);
            }

            // Shadow-volume debug views draw last, over everything.
            if debug_volumes {
                if let Some(volume) = &self.volume {
                    volume.record_debug(gfx, cmd, target.format, self.samples, view.view_proj());
                }
            }

            device.cmd_end_rendering(cmd);
            if has_water {
                gfx.image_barrier(
                    cmd,
                    att.depth.image,
                    vk::ImageAspectFlags::DEPTH,
                    vk::ImageLayout::DEPTH_STENCIL_READ_ONLY_OPTIMAL,
                    vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
                    (
                        vk::PipelineStageFlags::FRAGMENT_SHADER | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
                        vk::AccessFlags::SHADER_READ | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ,
                    ),
                    (
                        vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
                        vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ,
                    ),
                );
            }
        }
        if water_radiance_written {
            self.water_radiance_initialized = true;
        }
        Ok(att_index)
    }

    pub fn destroy(&mut self, gfx: &Gfx) {
        gfx.wait_idle();
        if let Some(mut volume) = self.volume.take() {
            volume.destroy(gfx);
        }
        if let Some((mesh, terrain)) = self.prepass_pipelines.take() {
            unsafe {
                gfx.device.destroy_pipeline(mesh, None);
                gfx.device.destroy_pipeline(terrain, None);
            }
        }
        if let Some(mut acceleration) = self.ray_acceleration.take() {
            acceleration.destroy(gfx);
        }
        if let Some(mut pipeline) = self.water_rt.take() {
            pipeline.destroy(gfx);
        }
        for buffer in
            [self.ray_params.take(), self.ray_materials.take(), self.ray_environment.take(), self.ray_lights.take()]
                .into_iter()
                .flatten()
        {
            let mut buffer = buffer;
            buffer.destroy(gfx);
        }
        if let Some(mut post) = self.post.take() {
            post.destroy(gfx);
        }
        if let Some(mut shadow) = self.shadow.take() {
            shadow.destroy(gfx);
        }
        self.destroy_ui(gfx);
        for (_, mut material) in self.material_shaders.drain() {
            material.destroy(gfx);
        }
        unsafe {
            for (_, p) in self.pipelines.drain() {
                for pl in [
                    Some(p.terrain),
                    p.terrain_wire,
                    Some(p.mesh),
                    Some(p.shadow_mesh),
                    Some(p.shadow_terrain),
                    Some(p.mesh_blend),
                    Some(p.mesh_instanced),
                    Some(p.mesh_blend_instanced),
                    p.wire_instanced,
                    Some(p.sprite_instanced),
                    p.wire,
                    Some(p.sprite),
                    Some(p.grid),
                    Some(p.backdrop),
                    Some(p.water),
                    Some(p.water_instanced),
                ]
                .into_iter()
                .flatten()
                {
                    gfx.device.destroy_pipeline(pl, None);
                }
            }
            for (_, (_, mut m)) in self.terrains.drain() {
                m.vertices.destroy(gfx);
                m.indices.destroy(gfx);
            }
            for (_, mut heights) in self.grass_heights.drain() {
                heights.buffer.destroy(gfx);
            }
            for (_, mut m, _) in self.deformed.drain().map(|(_, v)| v) {
                m.vertices.destroy(gfx);
                m.indices.destroy(gfx);
            }
            for (_, mut m) in self.retired.drain(..) {
                m.vertices.destroy(gfx);
                m.indices.destroy(gfx);
            }
            for mut imported in self.imported_meshes.drain().filter_map(|(_, mesh)| mesh) {
                imported.mesh.vertices.destroy(gfx);
                imported.mesh.indices.destroy(gfx);
            }
            for (_, mut m) in self.meshes.drain() {
                m.vertices.destroy(gfx);
                m.indices.destroy(gfx);
            }
            for (_, mut t) in self.textures.drain() {
                t.image.destroy(gfx);
            }
            self.white.image.destroy(gfx);
            for mut a in self.attachments.drain(..) {
                if let Some(mut c) = a.color.take() {
                    c.destroy(gfx);
                }
                if let Some(mut radiance) = a.radiance.take() {
                    radiance.destroy(gfx);
                }
                a.depth.destroy(gfx);
            }
            self.ubo.destroy(gfx);
            for mut buffer in self.instance_buffers.drain(..).flatten() {
                buffer.destroy(gfx);
            }
            gfx.device.destroy_sampler(self.sampler, None);
            if let Some(layout) = self.ray_layout.take() {
                gfx.device.destroy_descriptor_set_layout(layout, None);
            }
            gfx.device.destroy_descriptor_pool(self.pool, None);
            gfx.device.destroy_pipeline_layout(self.layout, None);
            gfx.device.destroy_descriptor_set_layout(self.set0_layout, None);
            gfx.device.destroy_descriptor_set_layout(self.set1_layout, None);
            gfx.device.destroy_descriptor_set_layout(self.water_layout, None);
            gfx.device.destroy_descriptor_set_layout(self.grass_layout, None);
            self.shader.destroy(gfx);
        }
    }
}
