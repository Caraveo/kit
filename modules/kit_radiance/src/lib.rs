//! Ray-tracing interfaces shared by the renderer and engine.
//!
//! This crate deliberately owns the hardware-ray-tracing boundary.  The
//! existing renderer can continue using its raster path on devices without
//! `VK_KHR_acceleration_structure` and `VK_KHR_ray_tracing_pipeline`.

use anyhow::{Result, bail};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec4};
use kit_ecs::{Entity, World};
use kit_gamesys::{LightKind, Model, Terrain};
use kit_graphics::{Buffer, Gfx, MemoryLocation, ash, vk};
use kit_scene::GlobalTransform;
use std::mem::size_of;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub hardware_pipeline: bool,
    pub acceleration_structure: bool,
    pub buffer_device_address: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterReflection {
    pub enabled: bool,
    pub max_distance: f32,
    pub roughness: f32,
    pub intensity: f32,
}

impl Default for WaterReflection {
    fn default() -> Self {
        Self { enabled: true, max_distance: 250.0, roughness: 0.08, intensity: 1.0 }
    }
}

/// Geometry categories that the eventual TLAS builder must include.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeometryKind {
    Terrain,
    Character,
    Building,
    Environment,
}

/// CPU-side description of the scene consumed by the optional RT backend.
/// Keeping this independent of Vulkan lets the renderer safely decide whether
/// a complete GPU scene can be built, instead of dispatching an empty pass.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneGeometry {
    pub entity: Entity,
    pub kind: GeometryKind,
    pub transform: Mat4,
    pub material: Vec4,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneLight {
    pub entity: Entity,
    pub kind: LightKind,
    pub position: Vec3,
    pub direction: Vec3,
    pub color: Vec3,
    pub range: f32,
    pub cast_rays: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub geometry: Vec<SceneGeometry>,
    pub lights: Vec<SceneLight>,
    pub environment: Vec4,
}

impl Scene {
    pub fn ray_lights(&self) -> impl Iterator<Item = &SceneLight> {
        self.lights.iter().filter(|light| light.cast_rays && light.color.max_element() > 0.0)
    }

    pub fn ready_for_hardware(&self) -> bool {
        !self.geometry.is_empty()
    }
}

/// Extract the world resources needed to build RT acceleration structures.
/// This deliberately uses the same active/disabled filtering as the raster
/// renderer and never includes transparent water as an occluder.
pub fn extract_scene(world: &World, environment: Vec4) -> Scene {
    let mut geometry = Vec::new();
    if let Some(models) = world.storage::<Model>() {
        for (entity, model) in models.iter() {
            if !model.visible
                || model.color.w <= 0.0
                || !kit_scene::is_active(world, entity)
                || kit_gamesys::feature_disabled(world, entity, "Model")
            {
                continue;
            }
            let transform = world.get::<GlobalTransform>(entity).map(|g| g.0).unwrap_or(Mat4::IDENTITY);
            if transform.is_finite() && transform.determinant().abs() > 1e-10 {
                geometry.push(SceneGeometry {
                    entity,
                    kind: if model.mesh_asset.is_empty() { GeometryKind::Environment } else { GeometryKind::Building },
                    transform,
                    material: model.color,
                });
            }
        }
    }
    if let Some(terrains) = world.storage::<Terrain>() {
        for (entity, terrain) in terrains.iter() {
            if !kit_scene::is_active(world, entity)
                || kit_gamesys::feature_disabled(world, entity, "Terrain")
                || terrain.resolution < 2
            {
                continue;
            }
            let transform = world.get::<GlobalTransform>(entity).map(|g| g.0).unwrap_or(Mat4::IDENTITY);
            if transform.is_finite() && transform.determinant().abs() > 1e-10 {
                geometry.push(SceneGeometry { entity, kind: GeometryKind::Terrain, transform, material: Vec4::ONE });
            }
        }
    }
    let lights = kit_light_scene(world);
    Scene { geometry, lights, environment }
}

fn kit_light_scene(world: &World) -> Vec<SceneLight> {
    let Some(lights) = world.storage::<kit_gamesys::Light>() else { return Vec::new() };
    lights
        .iter()
        .filter_map(|(entity, light)| {
            if !kit_scene::is_active(world, entity) || kit_gamesys::feature_disabled(world, entity, "Light") {
                return None;
            }
            let transform = world.get::<GlobalTransform>(entity).map(|g| g.0).unwrap_or(Mat4::IDENTITY);
            Some(SceneLight {
                entity,
                kind: light.kind,
                position: transform.w_axis.truncate(),
                direction: transform.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z),
                color: light.color * light.intensity.max(0.0),
                range: light.range.max(0.1),
                cast_rays: light.cast_rays,
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderPath {
    HardwareRayTracing,
    RasterFallback,
}

pub fn select_render_path(capabilities: Capabilities, scene: Option<&Scene>, resources_ready: bool) -> RenderPath {
    if capabilities.hardware_pipeline
        && capabilities.acceleration_structure
        && capabilities.buffer_device_address
        && resources_ready
        && scene.is_some_and(Scene::ready_for_hardware)
    {
        RenderPath::HardwareRayTracing
    } else {
        RenderPath::RasterFallback
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The Vulkan device can create ray-tracing pipelines and acceleration
    /// structures.  Scene resource construction is intentionally explicit and
    /// is not silently substituted with a raster approximation.
    HardwareSupported,
    /// The current device must use the renderer's raster fallback.
    RasterFallback,
}

pub struct Backend {
    capabilities: Capabilities,
    status: Status,
}

pub struct WaterShaders {
    pub raygen: Vec<u32>,
    pub miss: Vec<u32>,
    pub closest_hit: Vec<u32>,
}

pub const WATER_REFLECTION_SET: u32 = 0;
pub const WATER_REFLECTION_TLAS_BINDING: u32 = 0;
pub const WATER_REFLECTION_PARAMS_BINDING: u32 = 1;
pub const WATER_REFLECTION_OUTPUT_BINDING: u32 = 2;
pub const WATER_REFLECTION_MATERIALS_BINDING: u32 = 3;
pub const WATER_REFLECTION_ENVIRONMENT_BINDING: u32 = 4;
pub const WATER_REFLECTION_LIGHTS_BINDING: u32 = 5;
pub const WATER_RADIANCE_FORMAT: vk::Format = vk::Format::R16G16B16A16_SFLOAT;

/// Non-owning output contract between the optional RT dispatch and a water
/// composite pass. The dispatch writes `GENERAL`; the caller transitions it
/// to `SHADER_READ_ONLY_OPTIMAL` before sampling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaterRadianceTarget {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub extent: vk::Extent2D,
}

/// Uniform contract for the in-repository water raygen shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct WaterReflectionParams {
    pub camera_pos: [f32; 4],
    pub water_origin: [f32; 4],
    pub water_normal: [f32; 4],
    pub viewport: [f32; 4],
    pub inv_view_proj: [[f32; 4]; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct WaterMaterial {
    pub radiance: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct WaterEnvironment {
    pub radiance: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct WaterLight {
    pub position_range: [f32; 4],
    pub direction_kind: [f32; 4],
    pub color: [f32; 4],
}

/// Compile the in-repository water RT shader trio to SPIR-V.
pub fn compile_water_shaders() -> Result<WaterShaders> {
    Ok(WaterShaders {
        raygen: kit_graphics::compile_wgsl_spirv(include_str!("shaders/water_raygen.wgsl"), "kit ray water raygen")?,
        miss: kit_graphics::compile_wgsl_spirv(include_str!("shaders/water_miss.wgsl"), "kit ray water miss")?,
        closest_hit: kit_graphics::compile_wgsl_spirv(
            include_str!("shaders/water_closest_hit.wgsl"),
            "kit ray water closest-hit",
        )?,
    })
}

/// GPU triangle data used to construct one bottom-level acceleration structure.
#[derive(Clone, Copy, Debug)]
pub struct TriangleGeometry {
    pub vertex_address: vk::DeviceAddress,
    pub vertex_stride: vk::DeviceSize,
    pub max_vertex: u32,
    pub index_address: vk::DeviceAddress,
    pub primitive_count: u32,
}

impl TriangleGeometry {
    pub fn from_buffers(
        gfx: &Gfx,
        vertices: &Buffer,
        vertex_stride: vk::DeviceSize,
        max_vertex: u32,
        indices: &Buffer,
        primitive_count: u32,
    ) -> Self {
        Self {
            vertex_address: vertices.device_address(gfx),
            vertex_stride,
            max_vertex,
            index_address: indices.device_address(gfx),
            primitive_count,
        }
    }
}

/// A built BLAS, including its backing storage and device address.
pub struct BottomLevel {
    storage: Buffer,
    handle: vk::AccelerationStructureKHR,
    address: vk::DeviceAddress,
}

impl BottomLevel {
    pub fn handle(&self) -> vk::AccelerationStructureKHR {
        self.handle
    }

    pub fn address(&self) -> vk::DeviceAddress {
        self.address
    }
}

/// A built TLAS and the instance buffer it references.
pub struct TopLevel {
    storage: Buffer,
    instances: Buffer,
    handle: vk::AccelerationStructureKHR,
    address: vk::DeviceAddress,
}

/// A Vulkan ray-tracing pipeline with one raygen, miss, and closest-hit
/// shader group. Shader modules are supplied as caller-provided SPIR-V because the
/// current WGSL/Naga path does not expose ray-tracing shader stages.
pub struct Pipeline {
    loader: ash::khr::ray_tracing_pipeline::Device,
    device: ash::Device,
    pipeline: vk::Pipeline,
    layout: vk::PipelineLayout,
    shader_modules: Vec<vk::ShaderModule>,
    sbt: Buffer,
    raygen: vk::StridedDeviceAddressRegionKHR,
    miss: vk::StridedDeviceAddressRegionKHR,
    hit: vk::StridedDeviceAddressRegionKHR,
}

impl Pipeline {
    pub fn water(gfx: &Gfx, descriptor_set_layouts: &[vk::DescriptorSetLayout]) -> Result<Self> {
        let shaders = compile_water_shaders()?;
        Self::from_spirv(gfx, descriptor_set_layouts, &shaders.raygen, &shaders.miss, &shaders.closest_hit)
    }

    pub fn from_spirv(
        gfx: &Gfx,
        descriptor_set_layouts: &[vk::DescriptorSetLayout],
        raygen_spirv: &[u32],
        miss_spirv: &[u32],
        closest_hit_spirv: &[u32],
    ) -> Result<Self> {
        if !gfx.caps.ray_tracing {
            bail!("ray-tracing extensions and features are unavailable")
        }
        if gfx.caps.ray_tracing_max_recursion_depth == 0 || gfx.caps.ray_tracing_shader_group_handle_size == 0 {
            bail!("ray-tracing pipeline properties are unavailable")
        }
        for (name, code) in [("raygen", raygen_spirv), ("miss", miss_spirv), ("closest-hit", closest_hit_spirv)] {
            if code.is_empty() || code[0] != 0x0723_0203 {
                bail!("{name} shader is not SPIR-V")
            }
            if code.windows(2).any(|words| words[0] == 17 && words[1] == 2) && !gfx.caps.geometry_shader {
                bail!("{name} shader requires the geometryShader feature")
            }
        }
        let device = gfx.device.clone();
        let mut shader_modules = Vec::with_capacity(3);
        for code in [raygen_spirv, miss_spirv, closest_hit_spirv] {
            shader_modules
                .push(unsafe { device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(code), None)? });
        }
        let layout = unsafe {
            device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().set_layouts(descriptor_set_layouts),
                None,
            )?
        };
        let entry = c"main";
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::RAYGEN_KHR)
                .module(shader_modules[0])
                .name(entry),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::MISS_KHR)
                .module(shader_modules[1])
                .name(entry),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::CLOSEST_HIT_KHR)
                .module(shader_modules[2])
                .name(entry),
        ];
        let groups = [
            vk::RayTracingShaderGroupCreateInfoKHR::default()
                .ty(vk::RayTracingShaderGroupTypeKHR::GENERAL)
                .general_shader(0)
                .closest_hit_shader(vk::SHADER_UNUSED_KHR)
                .any_hit_shader(vk::SHADER_UNUSED_KHR)
                .intersection_shader(vk::SHADER_UNUSED_KHR),
            vk::RayTracingShaderGroupCreateInfoKHR::default()
                .ty(vk::RayTracingShaderGroupTypeKHR::GENERAL)
                .general_shader(1)
                .closest_hit_shader(vk::SHADER_UNUSED_KHR)
                .any_hit_shader(vk::SHADER_UNUSED_KHR)
                .intersection_shader(vk::SHADER_UNUSED_KHR),
            vk::RayTracingShaderGroupCreateInfoKHR::default()
                .ty(vk::RayTracingShaderGroupTypeKHR::TRIANGLES_HIT_GROUP)
                .general_shader(vk::SHADER_UNUSED_KHR)
                .closest_hit_shader(2)
                .any_hit_shader(vk::SHADER_UNUSED_KHR)
                .intersection_shader(vk::SHADER_UNUSED_KHR),
        ];
        let loader = ash::khr::ray_tracing_pipeline::Device::new(&gfx.instance, &gfx.device);
        let create = vk::RayTracingPipelineCreateInfoKHR::default()
            .stages(&stages)
            .groups(&groups)
            .max_pipeline_ray_recursion_depth(1.min(gfx.caps.ray_tracing_max_recursion_depth))
            .layout(layout);
        let pipeline = match unsafe {
            loader.create_ray_tracing_pipelines(
                vk::DeferredOperationKHR::null(),
                vk::PipelineCache::null(),
                &[create],
                None,
            )
        } {
            Ok(mut pipelines) => pipelines.pop().expect("one RT pipeline was requested"),
            Err((_, error)) => {
                unsafe {
                    device.destroy_pipeline_layout(layout, None);
                    for module in shader_modules {
                        device.destroy_shader_module(module, None);
                    }
                }
                return Err(anyhow::anyhow!("creating ray-tracing pipeline: {error}"));
            }
        };

        let handle_size = gfx.caps.ray_tracing_shader_group_handle_size as u64;
        let handle_alignment = gfx.caps.ray_tracing_shader_group_handle_alignment as u64;
        let base_alignment = gfx.caps.ray_tracing_shader_group_base_alignment as u64;
        let stride = aligned_size(handle_size, handle_alignment);
        let miss_offset = aligned_size(stride, base_alignment);
        let hit_offset = aligned_size(miss_offset + stride, base_alignment);
        let sbt_size = hit_offset + stride;
        let handles =
            unsafe { loader.get_ray_tracing_shader_group_handles(pipeline, 0, 3, (handle_size * 3) as usize)? };
        let mut sbt = Buffer::new(
            gfx,
            sbt_size,
            vk::BufferUsageFlags::SHADER_BINDING_TABLE_KHR | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
            MemoryLocation::CpuToGpu,
            "ray shader binding table",
        )?;
        for (index, offset) in [0, miss_offset, hit_offset].into_iter().enumerate() {
            sbt.write_bytes(
                offset as usize,
                &handles[index * handle_size as usize..(index + 1) * handle_size as usize],
            );
        }
        let sbt_address = sbt.device_address(gfx);
        if sbt_address % base_alignment != 0 {
            unsafe {
                device.destroy_pipeline(pipeline, None);
                device.destroy_pipeline_layout(layout, None);
                for module in shader_modules.drain(..) {
                    device.destroy_shader_module(module, None);
                }
            }
            sbt.destroy(gfx);
            bail!("ray SBT allocation is not base-aligned")
        }
        Ok(Self {
            loader,
            device,
            pipeline,
            layout,
            shader_modules,
            sbt,
            raygen: vk::StridedDeviceAddressRegionKHR { device_address: sbt_address, stride, size: stride },
            miss: vk::StridedDeviceAddressRegionKHR { device_address: sbt_address + miss_offset, stride, size: stride },
            hit: vk::StridedDeviceAddressRegionKHR { device_address: sbt_address + hit_offset, stride, size: stride },
        })
    }

    /// Record a ray dispatch. Descriptor set contents are shader-defined and
    /// must include a TLAS binding when the supplied shaders use one.
    pub fn dispatch(
        &self,
        cmd: vk::CommandBuffer,
        descriptor_sets: &[vk::DescriptorSet],
        width: u32,
        height: u32,
    ) -> Result<()> {
        if descriptor_sets.is_empty() || width == 0 || height == 0 {
            bail!("ray dispatch has incomplete descriptors or extent")
        }
        unsafe {
            self.device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::RAY_TRACING_KHR, self.pipeline);
            self.device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::RAY_TRACING_KHR,
                self.layout,
                0,
                descriptor_sets,
                &[],
            );
            self.loader.cmd_trace_rays(cmd, &self.raygen, &self.miss, &self.hit, &Default::default(), width, height, 1);
        }
        Ok(())
    }

    pub fn destroy(&mut self, gfx: &Gfx) {
        self.sbt.destroy(gfx);
        unsafe {
            self.device.destroy_pipeline(self.pipeline, None);
            self.device.destroy_pipeline_layout(self.layout, None);
            for module in self.shader_modules.drain(..) {
                self.device.destroy_shader_module(module, None);
            }
        }
        self.pipeline = vk::Pipeline::null();
        self.layout = vk::PipelineLayout::null();
    }
}

impl TopLevel {
    pub fn handle(&self) -> vk::AccelerationStructureKHR {
        self.handle
    }

    pub fn address(&self) -> vk::DeviceAddress {
        self.address
    }
}

/// Minimal ash-backed BLAS/TLAS builder. It only owns acceleration-structure
/// resources; shader pipelines and reflection composition remain separate.
pub struct AccelerationStructures {
    loader: ash::khr::acceleration_structure::Device,
    blases: Vec<BottomLevel>,
    tlas: Option<TopLevel>,
}

fn aligned_size(size: u64, alignment: u64) -> u64 {
    let alignment = alignment.max(1);
    size.max(4).div_ceil(alignment) * alignment
}

impl AccelerationStructures {
    pub fn new(gfx: &Gfx) -> Result<Self> {
        if !gfx.caps.ray_tracing {
            bail!("ray-tracing extensions and features are unavailable")
        }
        Ok(Self {
            loader: ash::khr::acceleration_structure::Device::new(&gfx.instance, &gfx.device),
            blases: Vec::new(),
            tlas: None,
        })
    }

    pub fn blases(&self) -> &[BottomLevel] {
        &self.blases
    }

    pub fn tlas(&self) -> Option<&TopLevel> {
        self.tlas.as_ref()
    }

    /// Build one BLAS per geometry input using device-local storage and a
    /// device-local scratch buffer. The command is submitted synchronously,
    /// matching kit_graphics' existing upload convention.
    pub fn build_blases(&mut self, gfx: &Gfx, geometries: &[TriangleGeometry]) -> Result<()> {
        if geometries.is_empty() {
            return Ok(());
        }
        self.destroy(gfx);
        for (index, geometry) in geometries.iter().enumerate() {
            if geometry.primitive_count == 0 || geometry.vertex_stride == 0 {
                bail!("ray BLAS {index} has incomplete geometry")
            }
            let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
                .vertex_format(vk::Format::R32G32B32_SFLOAT)
                .vertex_data(vk::DeviceOrHostAddressConstKHR { device_address: geometry.vertex_address })
                .vertex_stride(geometry.vertex_stride)
                .max_vertex(geometry.max_vertex)
                .index_type(vk::IndexType::UINT32)
                .index_data(vk::DeviceOrHostAddressConstKHR { device_address: geometry.index_address });
            let vk_geometry = vk::AccelerationStructureGeometryKHR::default()
                .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
                .geometry(vk::AccelerationStructureGeometryDataKHR { triangles })
                .flags(vk::GeometryFlagsKHR::OPAQUE);
            let build = vk::AccelerationStructureBuildGeometryInfoKHR::default()
                .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL)
                .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE)
                .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
                .geometries(std::slice::from_ref(&vk_geometry));
            let mut size = vk::AccelerationStructureBuildSizesInfoKHR::default();
            unsafe {
                self.loader.get_acceleration_structure_build_sizes(
                    vk::AccelerationStructureBuildTypeKHR::DEVICE,
                    &build,
                    std::slice::from_ref(&geometry.primitive_count),
                    &mut size,
                );
            }
            let scratch_size = aligned_size(size.build_scratch_size, gfx.caps.ray_tracing_scratch_alignment);
            let mut scratch = Buffer::new_dedicated(
                gfx,
                scratch_size,
                vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
                MemoryLocation::GpuOnly,
                "ray BLAS scratch",
            )?;
            let scratch_address = scratch.device_address(gfx);
            if scratch_address % gfx.caps.ray_tracing_scratch_alignment != 0 {
                scratch.destroy(gfx);
                bail!("ray BLAS scratch allocation is not correctly aligned")
            }
            let mut storage = match Buffer::new(
                gfx,
                size.acceleration_structure_size,
                vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
                MemoryLocation::GpuOnly,
                "ray BLAS storage",
            ) {
                Ok(storage) => storage,
                Err(error) => {
                    scratch.destroy(gfx);
                    return Err(error);
                }
            };
            let handle = match unsafe {
                self.loader.create_acceleration_structure(
                    &vk::AccelerationStructureCreateInfoKHR::default()
                        .buffer(storage.buffer)
                        .size(size.acceleration_structure_size)
                        .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL),
                    None,
                )
            } {
                Ok(handle) => handle,
                Err(error) => {
                    scratch.destroy(gfx);
                    storage.destroy(gfx);
                    return Err(error.into());
                }
            };
            let build = build
                .dst_acceleration_structure(handle)
                .scratch_data(vk::DeviceOrHostAddressKHR { device_address: scratch_address });
            let range = [vk::AccelerationStructureBuildRangeInfoKHR::default()
                .primitive_count(geometry.primitive_count)
                .primitive_offset(0)
                .first_vertex(0)
                .transform_offset(0)];
            let result = gfx.one_shot(|cmd| unsafe {
                self.loader.cmd_build_acceleration_structures(cmd, std::slice::from_ref(&build), &[&range]);
            });
            scratch.destroy(gfx);
            if let Err(error) = result {
                unsafe { self.loader.destroy_acceleration_structure(handle, None) };
                storage.destroy(gfx);
                return Err(error);
            }
            let address = unsafe {
                self.loader.get_acceleration_structure_device_address(
                    &vk::AccelerationStructureDeviceAddressInfoKHR::default().acceleration_structure(handle),
                )
            };
            self.blases.push(BottomLevel { storage, handle, address });
        }
        Ok(())
    }

    /// Build a TLAS from the currently built BLASes. `transforms` are Vulkan
    /// 3x4 row-major matrices, one per BLAS.
    pub fn build_tlas(&mut self, gfx: &Gfx, transforms: &[[[f32; 4]; 3]]) -> Result<()> {
        if transforms.len() != self.blases.len() {
            bail!("TLAS transform count must match BLAS count")
        }
        if transforms.is_empty() {
            return Ok(());
        }
        if let Some(old) = self.tlas.take() {
            unsafe { self.loader.destroy_acceleration_structure(old.handle, None) };
            let mut storage = old.storage;
            let mut instances = old.instances;
            storage.destroy(gfx);
            instances.destroy(gfx);
        }
        let instances_size = size_of::<vk::AccelerationStructureInstanceKHR>() * transforms.len();
        let mut instance_buffer = Buffer::new(
            gfx,
            instances_size as u64,
            vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR
                | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
            MemoryLocation::CpuToGpu,
            "ray TLAS instances",
        )?;
        let instances: Vec<_> = transforms
            .iter()
            .enumerate()
            .map(|(index, transform)| {
                let matrix = [
                    transform[0][0],
                    transform[0][1],
                    transform[0][2],
                    transform[0][3],
                    transform[1][0],
                    transform[1][1],
                    transform[1][2],
                    transform[1][3],
                    transform[2][0],
                    transform[2][1],
                    transform[2][2],
                    transform[2][3],
                ];
                vk::AccelerationStructureInstanceKHR {
                    transform: vk::TransformMatrixKHR { matrix },
                    instance_custom_index_and_mask: vk::Packed24_8::new(index as u32, 0xff),
                    instance_shader_binding_table_record_offset_and_flags: vk::Packed24_8::new(
                        0,
                        vk::GeometryInstanceFlagsKHR::TRIANGLE_FACING_CULL_DISABLE.as_raw() as u8,
                    ),
                    acceleration_structure_reference: vk::AccelerationStructureReferenceKHR {
                        device_handle: self.blases[index].address,
                    },
                }
            })
            .collect();
        let bytes = unsafe {
            std::slice::from_raw_parts(
                instances.as_ptr().cast::<u8>(),
                instances.len() * size_of::<vk::AccelerationStructureInstanceKHR>(),
            )
        };
        instance_buffer.write_bytes(0, bytes);
        let instance_address = instance_buffer.device_address(gfx);
        let geometry = vk::AccelerationStructureGeometryKHR::default()
            .geometry_type(vk::GeometryTypeKHR::INSTANCES)
            .geometry(vk::AccelerationStructureGeometryDataKHR {
                instances: vk::AccelerationStructureGeometryInstancesDataKHR::default()
                    .array_of_pointers(false)
                    .data(vk::DeviceOrHostAddressConstKHR { device_address: instance_address }),
            });
        let build = vk::AccelerationStructureBuildGeometryInfoKHR::default()
            .ty(vk::AccelerationStructureTypeKHR::TOP_LEVEL)
            .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE)
            .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
            .geometries(std::slice::from_ref(&geometry));
        let mut size = vk::AccelerationStructureBuildSizesInfoKHR::default();
        unsafe {
            self.loader.get_acceleration_structure_build_sizes(
                vk::AccelerationStructureBuildTypeKHR::DEVICE,
                &build,
                &[instances.len() as u32],
                &mut size,
            );
        }
        let scratch_size = aligned_size(size.build_scratch_size, gfx.caps.ray_tracing_scratch_alignment);
        let mut scratch = Buffer::new_dedicated(
            gfx,
            scratch_size,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
            MemoryLocation::GpuOnly,
            "ray TLAS scratch",
        )?;
        let storage = Buffer::new(
            gfx,
            size.acceleration_structure_size,
            vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
            MemoryLocation::GpuOnly,
            "ray TLAS storage",
        )?;
        let handle = unsafe {
            self.loader.create_acceleration_structure(
                &vk::AccelerationStructureCreateInfoKHR::default()
                    .buffer(storage.buffer)
                    .size(size.acceleration_structure_size)
                    .ty(vk::AccelerationStructureTypeKHR::TOP_LEVEL),
                None,
            )?
        };
        let scratch_address = scratch.device_address(gfx);
        if scratch_address % gfx.caps.ray_tracing_scratch_alignment != 0 {
            unsafe { self.loader.destroy_acceleration_structure(handle, None) };
            scratch.destroy(gfx);
            let mut storage = storage;
            storage.destroy(gfx);
            instance_buffer.destroy(gfx);
            bail!("ray TLAS scratch allocation is not correctly aligned")
        }
        let build = build
            .dst_acceleration_structure(handle)
            .scratch_data(vk::DeviceOrHostAddressKHR { device_address: scratch_address });
        let range = [vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(instances.len() as u32)];
        gfx.one_shot(|cmd| unsafe {
            self.loader.cmd_build_acceleration_structures(cmd, std::slice::from_ref(&build), &[&range]);
        })?;
        let address = unsafe {
            self.loader.get_acceleration_structure_device_address(
                &vk::AccelerationStructureDeviceAddressInfoKHR::default().acceleration_structure(handle),
            )
        };
        scratch.destroy(gfx);
        self.tlas = Some(TopLevel { storage, instances: instance_buffer, handle, address });
        Ok(())
    }

    pub fn destroy(&mut self, gfx: &Gfx) {
        for blas in self.blases.drain(..) {
            unsafe { self.loader.destroy_acceleration_structure(blas.handle, None) };
            let mut storage = blas.storage;
            storage.destroy(gfx);
        }
        if let Some(tlas) = self.tlas.take() {
            unsafe { self.loader.destroy_acceleration_structure(tlas.handle, None) };
            let mut storage = tlas.storage;
            let mut instances = tlas.instances;
            storage.destroy(gfx);
            instances.destroy(gfx);
        }
    }
}

impl Drop for AccelerationStructures {
    fn drop(&mut self) {
        // GPU resources require a Gfx allocator and are therefore destroyed by
        // the owner while the device is alive.
    }
}

impl Backend {
    pub fn new(gfx: &Gfx) -> Self {
        let capabilities = Capabilities {
            hardware_pipeline: gfx.caps.ray_tracing,
            acceleration_structure: gfx.caps.ray_tracing,
            buffer_device_address: gfx.caps.ray_tracing,
        };
        let status = if capabilities.hardware_pipeline { Status::HardwareSupported } else { Status::RasterFallback };
        Self { capabilities, status }
    }

    pub fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    pub fn status(&self) -> Status {
        self.status
    }

    /// Validate that a hardware water pass may be requested.
    ///
    /// BLAS/TLAS construction and an SBT are still a separate renderer phase;
    /// refusing here prevents callers from accidentally treating capability
    /// detection as a completed reflection implementation.
    pub fn require_hardware(&self) -> Result<()> {
        if self.status == Status::HardwareSupported {
            Ok(())
        } else {
            bail!("Vulkan ray tracing is unavailable; use the raster water fallback")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kit_core::App;
    use kit_gamesys::{GameSysModule, Light};
    use kit_scene::{SceneModule, Transform, spawn_node};

    #[test]
    fn default_water_reflection_is_stable() {
        assert_eq!(WaterReflection::default().roughness, 0.08);
    }

    #[test]
    fn water_rt_shaders_compile_to_spirv() {
        let shaders = compile_water_shaders().expect("water RT shaders should compile");
        assert_eq!(shaders.raygen[0], 0x0723_0203);
        assert_eq!(shaders.miss[0], 0x0723_0203);
        assert_eq!(shaders.closest_hit[0], 0x0723_0203);
    }

    #[test]
    fn fallback_is_selected_for_incomplete_resources() {
        let caps = Capabilities { hardware_pipeline: true, acceleration_structure: true, buffer_device_address: true };
        assert_eq!(select_render_path(caps, None, true), RenderPath::RasterFallback);
        assert_eq!(
            select_render_path(
                caps,
                Some(&Scene { geometry: Vec::new(), lights: Vec::new(), environment: Vec4::ONE }),
                true
            ),
            RenderPath::RasterFallback
        );
        let scene = Scene {
            geometry: vec![SceneGeometry {
                entity: Entity::from_bits(1),
                kind: GeometryKind::Environment,
                transform: Mat4::IDENTITY,
                material: Vec4::ONE,
            }],
            lights: Vec::new(),
            environment: Vec4::ONE,
        };
        assert_eq!(select_render_path(caps, Some(&scene), false), RenderPath::RasterFallback);
        assert_eq!(select_render_path(caps, Some(&scene), true), RenderPath::HardwareRayTracing);
    }

    #[test]
    fn scene_extraction_filters_disabled_geometry_and_selects_ray_lights() {
        let mut app = App::new();
        app.add_module(SceneModule).add_module(GameSysModule);
        let model = spawn_node(&mut app.world, "model", Transform::IDENTITY);
        app.world.insert(model, Model::default());
        let light = spawn_node(&mut app.world, "light", Transform::IDENTITY);
        app.world.insert(light, Light { cast_rays: true, ..Light::default() });
        let scene = extract_scene(&app.world, Vec4::splat(0.2));
        assert_eq!(scene.geometry.len(), 1);
        assert_eq!(scene.ray_lights().count(), 1);
        app.world.insert(model, kit_gamesys::DisabledFeatures(vec!["Model".into()]));
        let scene = extract_scene(&app.world, Vec4::splat(0.2));
        assert!(scene.geometry.is_empty());
    }
}
