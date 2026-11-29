//! The Vulkan backend: GPU extrusion, stencil volume rendering, the shadow
//! mask and debug drawing. Owned by `kit_render::Renderer`; see the crate
//! docs for the per-view pipeline.
//!
//! Synchronization: everything runs on the renderer's single queue, in the
//! frame's command buffer. Generated volumes live in one pooled device
//! buffer; ranges are reused across views and frames, so each generation
//! starts with a barrier ordering it after earlier indirect/vertex reads
//! (write-after-read), and ends with one making its writes visible to the
//! indirect draws. Host-written data (jobs, debug lines) is per frame in
//! flight; readbacks (stats, timestamps) are read when that frame slot comes
//! around again, so the CPU never waits on the GPU.

use crate::adjacency::{Adjacency, AdjacencyReport};
use crate::plan::{self, Caster, Plan, PlanLight, PlanView};
use crate::stats::ShadowStats;
use anyhow::{Context, Result, anyhow};
use glam::{Mat4, Vec3, Vec4};
use kit_ecs::Entity;
use kit_gamesys::{LightKind, ShadowDebug, ShadowSettings};
use kit_graphics::{Buffer, Gfx, Image, MemoryLocation, ShaderModule, vk};
use std::collections::HashMap;

/// The shadow mask: one channel per volume light, 1 = lit.
pub const MASK_FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;
const FRAMES: usize = kit_graphics::FRAMES_IN_FLIGHT;
/// Indirect draw commands (two per volume set, two for debug lists).
const MAX_COMMANDS: u32 = 2048;
const DEBUG_LINES_COMMAND: u32 = 0;
const DEBUG_TRIANGLES_COMMAND: u32 = 1;
/// Vertices per GPU debug list.
const DEBUG_CAPACITY: u32 = 1 << 18;
/// CPU debug line vertices per frame (bounds, light influence).
const CPU_LINE_CAPACITY: usize = 1 << 16;
/// Frames a caster must stay still before its volume is cached.
const SETTLE_FRAMES: u64 = 30;
/// Unused cached sets are evicted after this many frames.
const CACHE_FRAMES: u64 = 120;
/// Unused adjacency is freed after this many frames.
const GEOMETRY_FRAMES: u64 = 600;
const WORKGROUP: u32 = 64;
/// Allocation table: 4-word header, then per command capacity, first
/// vertex, counted vertices, unused.
const ALLOC_BYTES: u64 = 16 + MAX_COMMANDS as u64 * 16;
/// Views per frame whose counters are read back.
const READBACK_VIEWS: usize = 4;
const MODE_COUNT: u32 = 0;
const MODE_WRITE: u32 = 1;

/// One compute job (`Job` in extrude.wgsl).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuJob {
    pub model: [[f32; 4]; 4],
    pub light: [f32; 4],
    pub params: [f32; 4],
    pub counts: [u32; 4],
    pub output: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ComputePush {
    job: u32,
    debug_lines_command: u32,
    debug_triangles_command: u32,
    debug_capacity: u32,
    mode: u32,
    count: u32,
    pad: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DrawPush {
    view_proj: [[f32; 4]; 4],
    color: [f32; 4],
}

const FLAG_TWO_SIDED: u32 = 1;
const FLAG_CAPS: u32 = 2;
const FLAG_DEBUG_SILHOUETTE: u32 = 4;
const FLAG_DEBUG_FRONT: u32 = 8;
const FLAG_DEBUG_BACK: u32 = 16;
const FLAG_DEBUG_EXTRUSION: u32 = 32;

/// Facts about a cached caster geometry.
#[derive(Clone, Copy, Debug)]
pub struct GeometryInfo {
    pub triangles: u32,
    pub edges: u32,
    pub closed: bool,
    pub bounds: (Vec3, Vec3),
    pub report: AdjacencyReport,
}

struct GeometryGpu {
    info: GeometryInfo,
    triangles: Buffer,
    edges: Buffer,
    last_used: u64,
}

/// A caster ready to extrude: the planner's view plus its GPU vertices.
#[derive(Clone, Copy, Debug)]
pub struct CasterDraw {
    pub caster: Caster,
    pub vertex_buffer: vk::Buffer,
    pub vertex_buffer_size: u64,
    /// Floats per vertex (position is the first three).
    pub vertex_stride: u32,
}

/// The view to shadow.
#[derive(Clone, Copy, Debug)]
pub struct ViewInput {
    pub plan: PlanView,
    /// The camera's projection (made infinite for perspective cameras).
    pub proj: Mat4,
    pub view: Mat4,
    pub frame_index: usize,
}

/// What the forward pass needs.
#[derive(Clone, Debug)]
pub struct VolumeFrame {
    pub mask_view: vk::ImageView,
    /// Unique id of the mask image (changes when it is recreated).
    pub mask_id: u64,
    /// Volume lights and their mask channel.
    pub channels: Vec<(Entity, u32)>,
    /// Volume lights that did not get a channel (no direct shadows this view).
    pub overflow: Vec<Entity>,
    /// The infinite-far projection used for the prepass.
    pub view_proj: Mat4,
}

#[derive(Clone, Copy, Debug, Default)]
struct Range {
    start: u64,
    len: u64,
}

/// First-fit allocator over the vertex pool.
#[derive(Debug, Default)]
struct RangeAlloc {
    free: Vec<Range>,
}

impl RangeAlloc {
    fn new(capacity: u64) -> Self {
        Self { free: vec![Range { start: 0, len: capacity }] }
    }

    fn alloc(&mut self, len: u64) -> Option<Range> {
        if len == 0 {
            return Some(Range::default());
        }
        let i = self.free.iter().position(|r| r.len >= len)?;
        let r = self.free[i];
        if r.len == len {
            self.free.remove(i);
        } else {
            self.free[i] = Range { start: r.start + len, len: r.len - len };
        }
        Some(Range { start: r.start, len })
    }

    fn release(&mut self, range: Range) {
        if range.len == 0 {
            return;
        }
        let at = self.free.partition_point(|r| r.start < range.start);
        self.free.insert(at, range);
        // Merge with the next, then the previous neighbor.
        if at + 1 < self.free.len() && self.free[at].start + self.free[at].len == self.free[at + 1].start {
            self.free[at].len += self.free[at + 1].len;
            self.free.remove(at + 1);
        }
        if at > 0 && self.free[at - 1].start + self.free[at - 1].len == self.free[at].start {
            self.free[at - 1].len += self.free[at].len;
            self.free.remove(at);
        }
    }
}

/// A generated volume set (static and cached, or per-view dynamic).
#[derive(Clone, Copy, Debug)]
struct SetGpu {
    /// Persistent ranges (empty for per-view arena sets, placed by the GPU).
    zpass: Range,
    zfail: Range,
    zpass_command: u32,
    zfail_command: u32,
    zpass_used: bool,
    zfail_used: bool,
    last_used: u64,
}

struct Targets {
    /// Unique per created target, so users can key descriptors by it.
    id: u64,
    extent: vk::Extent2D,
    depth: Image,
    mask: Image,
    mask_set: vk::DescriptorSet,
}

#[derive(Default)]
struct FrameRes {
    descriptor_pool: vk::DescriptorPool,
    /// Job chunks written this frame (kept alive until the slot is reused).
    jobs: Vec<(Buffer, usize)>,
    lines: Option<Buffer>,
    lines_used: usize,
    /// Allocation tables of the frame's first views (counts, capacities).
    readback: Option<Buffer>,
    /// (view, command) drawn in the frame's first view, for triangle stats.
    counted: Vec<(usize, u32)>,
    /// (view, set key, z-pass command, z-fail command): static sets whose
    /// exact size is learned from the readback.
    learn: Vec<(usize, u64, u32, u32)>,
    views: usize,
    queries_written: bool,
}

struct DebugPipelines {
    lines: vk::Pipeline,
    triangles: vk::Pipeline,
    volume: vk::Pipeline,
    volume_wire: Option<vk::Pipeline>,
    stencil: vk::Pipeline,
}

/// What the debug pass draws for the last recorded view.
#[derive(Default)]
struct DebugFrame {
    mask_set: vk::DescriptorSet,
    volumes: Vec<(u32, bool, Vec4)>,
    gpu_lists: bool,
    cpu_lines: Option<(vk::Buffer, u32, u32)>,
    stencil_channels: Vec<u32>,
}

/// Stencil shadow volumes on the GPU.
pub struct VolumeShadows {
    depth_format: vk::Format,
    depth_clamp: bool,
    wireframe: bool,
    compute_module: ShaderModule,
    graphics_module: ShaderModule,
    compute_set0: vk::DescriptorSetLayout,
    compute_set1: vk::DescriptorSetLayout,
    compute_layout: vk::PipelineLayout,
    compute_pipeline: vk::Pipeline,
    allocate_pipeline: vk::Pipeline,
    graphics_set: vk::DescriptorSetLayout,
    graphics_layout: vk::PipelineLayout,
    zfail_pipeline: vk::Pipeline,
    zpass_pipeline: vk::Pipeline,
    mask_pipelines: [vk::Pipeline; 4],
    debug_pipelines: HashMap<(vk::Format, vk::SampleCountFlags), DebugPipelines>,
    pool: Buffer,
    pool_capacity: u64,
    /// Persistent ranges for cached sets: the first half of the pool.
    alloc: RangeAlloc,
    /// The per-view arena (GPU-allocated): the second half.
    arena: Range,
    alloc_table: Buffer,
    /// Exact vertex counts of static sets (z-pass, z-fail, last used).
    known_counts: HashMap<u64, (u32, u32, u64)>,
    arena_overflow: u32,
    args: Buffer,
    debug: Buffer,
    free_commands: Vec<u32>,
    cached: HashMap<u64, SetGpu>,
    geometries: HashMap<u64, Option<GeometryGpu>>,
    retired: Vec<(u64, Buffer)>,
    targets: Vec<Targets>,
    persistent_pool: vk::DescriptorPool,
    frames: Vec<FrameRes>,
    query_pool: Option<vk::QueryPool>,
    timestamp_period: f32,
    /// Per caster: transform bits, frame it last changed (0 = never), frame last seen.
    transforms: HashMap<Entity, ([u32; 16], u64, u64)>,
    frame_counter: u64,
    last_frame_index: usize,
    view_in_frame: u32,
    stats: ShadowStats,
    triangles_read: u64,
    gpu_time_ms: f32,
    debug_frame: DebugFrame,
    reversed_z: bool,
    next_target_id: u64,
}

fn storage_bindings(count: u32) -> Vec<vk::DescriptorSetLayoutBinding<'static>> {
    (0..count)
        .map(|i| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(i)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
        })
        .collect()
}

struct GraphicsDesc<'a> {
    vs: &'a std::ffi::CStr,
    fs: Option<&'a std::ffi::CStr>,
    /// (stride, attributes (location, offset)).
    vertex: Option<(u32, &'a [(u32, u32)])>,
    topology: vk::PrimitiveTopology,
    polygon: vk::PolygonMode,
    depth_test: bool,
    depth_compare: vk::CompareOp,
    stencil: Option<(vk::StencilOpState, vk::StencilOpState)>,
    blend: Option<vk::PipelineColorBlendAttachmentState>,
    color_format: vk::Format,
    depth_format: vk::Format,
    stencil_format: vk::Format,
    samples: vk::SampleCountFlags,
    depth_clamp: bool,
}

impl VolumeShadows {
    /// Create the system, or explain why the device cannot run it (no
    /// depth/stencil attachment format).
    pub fn new(gfx: &Gfx, settings: &ShadowSettings) -> Result<Self> {
        let depth_format =
            gfx.caps.depth_stencil_format.ok_or_else(|| anyhow!("no depth/stencil attachment format on this GPU"))?;
        let device = &gfx.device;
        let compute_module = kit_graphics::compile_wgsl(gfx, crate::EXTRUDE_WGSL, "kit_shadow extrude")?;
        let graphics_module = kit_graphics::compile_wgsl(gfx, crate::VOLUME_WGSL, "kit_shadow volume")?;
        unsafe {
            let compute_set0 = device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&storage_bindings(5)),
                None,
            )?;
            let compute_set1 = device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&storage_bindings(3)),
                None,
            )?;
            let compute_push = [vk::PushConstantRange::default()
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
                .size(std::mem::size_of::<ComputePush>() as u32)];
            let compute_layout = device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&[compute_set0, compute_set1])
                    .push_constant_ranges(&compute_push),
                None,
            )?;
            let compute = |entry: &std::ffi::CStr| {
                device
                    .create_compute_pipelines(
                        vk::PipelineCache::null(),
                        &[vk::ComputePipelineCreateInfo::default()
                            .stage(
                                vk::PipelineShaderStageCreateInfo::default()
                                    .stage(vk::ShaderStageFlags::COMPUTE)
                                    .module(compute_module.module)
                                    .name(entry),
                            )
                            .layout(compute_layout)],
                        None,
                    )
                    .map_err(|(_, e)| anyhow!("shadow compute pipeline: {e}"))
                    .map(|p| p[0])
            };
            let compute_pipeline = compute(c"cs_extrude")?;
            let allocate_pipeline = compute(c"cs_allocate")?;
            let graphics_set = device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&[vk::DescriptorSetLayoutBinding::default()
                    .binding(0)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::FRAGMENT)]),
                None,
            )?;
            let graphics_push = [vk::PushConstantRange::default()
                .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
                .size(std::mem::size_of::<DrawPush>() as u32)];
            let graphics_layout = device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&[graphics_set])
                    .push_constant_ranges(&graphics_push),
                None,
            )?;

            let persistent_pool = device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .flags(vk::DescriptorPoolCreateFlags::FREE_DESCRIPTOR_SET)
                    .max_sets(8)
                    .pool_sizes(&[vk::DescriptorPoolSize {
                        ty: vk::DescriptorType::SAMPLED_IMAGE,
                        descriptor_count: 8,
                    }]),
                None,
            )?;
            let mut frames = Vec::with_capacity(FRAMES);
            for _ in 0..FRAMES {
                frames.push(FrameRes {
                    descriptor_pool: device.create_descriptor_pool(
                        &vk::DescriptorPoolCreateInfo::default().max_sets(1024).pool_sizes(&[vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::STORAGE_BUFFER,
                            descriptor_count: 1024 * 5,
                        }]),
                        None,
                    )?,
                    readback: Some(Buffer::new(
                        gfx,
                        ALLOC_BYTES * READBACK_VIEWS as u64,
                        vk::BufferUsageFlags::TRANSFER_DST,
                        MemoryLocation::GpuToCpu,
                        "shadow volume counters readback",
                    )?),
                    ..Default::default()
                });
            }
            let query_pool = if gfx.caps.timestamp_period > 0.0 {
                device
                    .create_query_pool(
                        &vk::QueryPoolCreateInfo::default()
                            .query_type(vk::QueryType::TIMESTAMP)
                            .query_count(2 * FRAMES as u32),
                        None,
                    )
                    .ok()
            } else {
                None
            };

            let pool_capacity = (settings.vertex_budget as u64).clamp(1 << 16, 1 << 26);
            let pool = Buffer::new(
                gfx,
                pool_capacity * 16,
                vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::VERTEX_BUFFER,
                MemoryLocation::GpuOnly,
                "shadow volume pool",
            )?;
            let args = Buffer::new(
                gfx,
                MAX_COMMANDS as u64 * 16,
                vk::BufferUsageFlags::STORAGE_BUFFER
                    | vk::BufferUsageFlags::INDIRECT_BUFFER
                    | vk::BufferUsageFlags::TRANSFER_DST
                    | vk::BufferUsageFlags::TRANSFER_SRC,
                MemoryLocation::GpuOnly,
                "shadow volume indirect draws",
            )?;
            let debug = Buffer::new(
                gfx,
                2 * DEBUG_CAPACITY as u64 * 32,
                vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::VERTEX_BUFFER,
                MemoryLocation::GpuOnly,
                "shadow volume debug",
            )?;
            let alloc_table = Buffer::new(
                gfx,
                ALLOC_BYTES,
                vk::BufferUsageFlags::STORAGE_BUFFER
                    | vk::BufferUsageFlags::TRANSFER_DST
                    | vk::BufferUsageFlags::TRANSFER_SRC,
                MemoryLocation::GpuOnly,
                "shadow volume allocation table",
            )?;
            // Clear the counters once so stale reads are harmless.
            gfx.one_shot(|cmd| {
                device.cmd_fill_buffer(cmd, args.buffer, 0, vk::WHOLE_SIZE, 0);
                device.cmd_fill_buffer(cmd, alloc_table.buffer, 0, vk::WHOLE_SIZE, 0);
            })?;
            let persistent = pool_capacity / 2;

            let mut shadows = Self {
                depth_format,
                depth_clamp: gfx.caps.depth_clamp,
                wireframe: gfx.caps.wireframe,
                compute_module,
                graphics_module,
                compute_set0,
                compute_set1,
                compute_layout,
                compute_pipeline,
                allocate_pipeline,
                graphics_set,
                graphics_layout,
                zfail_pipeline: vk::Pipeline::null(),
                zpass_pipeline: vk::Pipeline::null(),
                mask_pipelines: [vk::Pipeline::null(); 4],
                debug_pipelines: HashMap::new(),
                pool,
                pool_capacity,
                alloc: RangeAlloc::new(persistent),
                arena: Range { start: persistent, len: pool_capacity - persistent },
                alloc_table,
                known_counts: HashMap::new(),
                arena_overflow: 0,
                args,
                debug,
                free_commands: (2..MAX_COMMANDS).rev().collect(),
                cached: HashMap::new(),
                geometries: HashMap::new(),
                retired: Vec::new(),
                targets: Vec::new(),
                persistent_pool,
                frames,
                query_pool,
                timestamp_period: gfx.caps.timestamp_period,
                transforms: HashMap::new(),
                frame_counter: 0,
                last_frame_index: usize::MAX,
                view_in_frame: 0,
                stats: ShadowStats::default(),
                triangles_read: 0,
                gpu_time_ms: 0.0,
                debug_frame: DebugFrame::default(),
                reversed_z: false,
                next_target_id: 1,
            };
            shadows.create_volume_pipelines(gfx)?;
            log::info!(
                "shadow volumes: {:?} depth/stencil, depth clamp {}, {} MB pool",
                depth_format,
                gfx.caps.depth_clamp,
                (pool_capacity * 16) >> 20
            );
            Ok(shadows)
        }
    }

    /// Depth/stencil format of the prepass target (renderer prepass
    /// pipelines must use it with [`MASK_FORMAT`] color, one sample).
    pub fn depth_format(&self) -> vk::Format {
        self.depth_format
    }

    /// Vertices the volume pool holds (from `ShadowSettings::vertex_budget`).
    pub fn vertex_capacity(&self) -> u64 {
        self.pool_capacity
    }

    /// Statistics of the last recorded view.
    pub fn stats(&self) -> ShadowStats {
        self.stats
    }

    fn graphics_pipeline(&self, gfx: &Gfx, d: &GraphicsDesc) -> Result<vk::Pipeline> {
        let mut stages = vec![
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(self.graphics_module.module)
                .name(d.vs),
        ];
        if let Some(fs) = d.fs {
            stages.push(
                vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::FRAGMENT)
                    .module(self.graphics_module.module)
                    .name(fs),
            );
        }
        let (bindings, attributes): (Vec<_>, Vec<_>) = match d.vertex {
            Some((stride, attrs)) => (
                vec![
                    vk::VertexInputBindingDescription::default()
                        .binding(0)
                        .stride(stride)
                        .input_rate(vk::VertexInputRate::VERTEX),
                ],
                attrs
                    .iter()
                    .map(|&(location, offset)| {
                        vk::VertexInputAttributeDescription::default()
                            .location(location)
                            .binding(0)
                            .format(vk::Format::R32G32B32A32_SFLOAT)
                            .offset(offset)
                    })
                    .collect(),
            ),
            None => (Vec::new(), Vec::new()),
        };
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&bindings)
            .vertex_attribute_descriptions(&attributes);
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(d.topology);
        let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default()
            .depth_clamp_enable(d.depth_clamp)
            .polygon_mode(d.polygon)
            .cull_mode(vk::CullModeFlags::NONE)
            .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(d.samples);
        let mut depth = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(d.depth_test)
            .depth_write_enable(false)
            .depth_compare_op(d.depth_compare);
        if let Some((front, back)) = d.stencil {
            depth = depth.stencil_test_enable(true).front(front).back(back);
        }
        let attachment = d.blend.unwrap_or_else(|| {
            vk::PipelineColorBlendAttachmentState::default().color_write_mask(vk::ColorComponentFlags::empty())
        });
        let attachments = [attachment];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachments);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let color_formats = [d.color_format];
        let mut rendering = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(&color_formats)
            .depth_attachment_format(d.depth_format)
            .stencil_attachment_format(d.stencil_format);
        let info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&multisample)
            .depth_stencil_state(&depth)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(self.graphics_layout)
            .push_next(&mut rendering);
        let pipelines = unsafe {
            gfx.device
                .create_graphics_pipelines(vk::PipelineCache::null(), &[info], None)
                .map_err(|(_, e)| anyhow!("shadow pipeline: {e}"))?
        };
        Ok(pipelines[0])
    }

    fn create_volume_pipelines(&mut self, gfx: &Gfx) -> Result<()> {
        let keep = vk::StencilOp::KEEP;
        let op = |fail_depth: vk::StencilOp, pass: vk::StencilOp| {
            vk::StencilOpState::default()
                .fail_op(keep)
                .pass_op(pass)
                .depth_fail_op(fail_depth)
                .compare_op(vk::CompareOp::ALWAYS)
                .compare_mask(0xFF)
                .write_mask(0xFF)
                .reference(0)
        };
        let compare = if self.reversed_z { vk::CompareOp::GREATER } else { vk::CompareOp::LESS };
        let volume = |stencil| GraphicsDesc {
            vs: c"vs_volume",
            fs: None,
            vertex: Some((16, &[(0, 0)])),
            topology: vk::PrimitiveTopology::TRIANGLE_LIST,
            polygon: vk::PolygonMode::FILL,
            depth_test: true,
            depth_compare: compare,
            stencil: Some(stencil),
            blend: None,
            color_format: MASK_FORMAT,
            depth_format: self.depth_format,
            stencil_format: self.depth_format,
            samples: vk::SampleCountFlags::TYPE_1,
            depth_clamp: self.depth_clamp,
        };
        // Z-fail (Carmack's reverse): count volume faces *behind* the
        // receiver — back faces +1, front faces −1 on depth fail. Immune to
        // the camera being inside a volume; needs caps.
        self.zfail_pipeline = self.graphics_pipeline(
            gfx,
            &volume((op(vk::StencilOp::DECREMENT_AND_WRAP, keep), op(vk::StencilOp::INCREMENT_AND_WRAP, keep))),
        )?;
        // Z-pass: count faces in front of the receiver — front +1, back −1
        // on depth pass. Same count when the camera is outside the volume.
        self.zpass_pipeline = self.graphics_pipeline(
            gfx,
            &volume((op(keep, vk::StencilOp::INCREMENT_AND_WRAP), op(keep, vk::StencilOp::DECREMENT_AND_WRAP))),
        )?;
        let test = vk::StencilOpState::default()
            .fail_op(keep)
            .pass_op(keep)
            .depth_fail_op(keep)
            .compare_op(vk::CompareOp::NOT_EQUAL)
            .compare_mask(0xFF)
            .write_mask(0)
            .reference(0);
        let channels = [
            vk::ColorComponentFlags::R,
            vk::ColorComponentFlags::G,
            vk::ColorComponentFlags::B,
            vk::ColorComponentFlags::A,
        ];
        for (i, channel) in channels.into_iter().enumerate() {
            let blend = vk::PipelineColorBlendAttachmentState::default()
                .blend_enable(true)
                .color_write_mask(channel)
                .src_color_blend_factor(vk::BlendFactor::ONE)
                .dst_color_blend_factor(vk::BlendFactor::ONE)
                .color_blend_op(vk::BlendOp::REVERSE_SUBTRACT)
                .src_alpha_blend_factor(vk::BlendFactor::ONE)
                .dst_alpha_blend_factor(vk::BlendFactor::ONE)
                .alpha_blend_op(vk::BlendOp::REVERSE_SUBTRACT);
            self.mask_pipelines[i] = self.graphics_pipeline(
                gfx,
                &GraphicsDesc {
                    vs: c"vs_full",
                    fs: Some(c"fs_mask"),
                    vertex: None,
                    topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                    polygon: vk::PolygonMode::FILL,
                    depth_test: false,
                    depth_compare: vk::CompareOp::ALWAYS,
                    stencil: Some((test, test)),
                    blend: Some(blend),
                    color_format: MASK_FORMAT,
                    depth_format: self.depth_format,
                    stencil_format: self.depth_format,
                    samples: vk::SampleCountFlags::TYPE_1,
                    depth_clamp: false,
                },
            )?;
        }
        Ok(())
    }

    /// Create the debug pipelines for a main-pass target. Call before the
    /// render pass that calls [`record_debug`](Self::record_debug).
    pub fn prepare_debug(
        &mut self,
        gfx: &Gfx,
        color_format: vk::Format,
        depth_format: vk::Format,
        samples: vk::SampleCountFlags,
    ) -> Result<()> {
        if self.debug_pipelines.contains_key(&(color_format, samples)) {
            return Ok(());
        }
        let alpha = vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .alpha_blend_op(vk::BlendOp::ADD);
        let base = |vs, fs, vertex, topology, polygon, depth_test| GraphicsDesc {
            vs,
            fs: Some(fs),
            vertex,
            topology,
            polygon,
            depth_test,
            depth_compare: vk::CompareOp::LESS_OR_EQUAL,
            stencil: None,
            blend: Some(alpha),
            color_format,
            depth_format,
            stencil_format: vk::Format::UNDEFINED,
            samples,
            depth_clamp: self.depth_clamp,
        };
        let pair: &[(u32, u32)] = &[(0, 0), (1, 16)];
        let single: &[(u32, u32)] = &[(0, 0)];
        let fill = vk::PolygonMode::FILL;
        let triangles = vk::PrimitiveTopology::TRIANGLE_LIST;
        let pipelines = DebugPipelines {
            lines: self.graphics_pipeline(
                gfx,
                &base(c"vs_debug", c"fs_debug", Some((32, pair)), vk::PrimitiveTopology::LINE_LIST, fill, true),
            )?,
            triangles: self
                .graphics_pipeline(gfx, &base(c"vs_debug", c"fs_debug", Some((32, pair)), triangles, fill, true))?,
            volume: self.graphics_pipeline(
                gfx,
                &base(c"vs_debug_volume", c"fs_debug_volume", Some((16, single)), triangles, fill, true),
            )?,
            volume_wire: if self.wireframe {
                Some(self.graphics_pipeline(
                    gfx,
                    &base(
                        c"vs_debug_volume",
                        c"fs_debug_volume",
                        Some((16, single)),
                        triangles,
                        vk::PolygonMode::LINE,
                        true,
                    ),
                )?)
            } else {
                None
            },
            stencil: self
                .graphics_pipeline(gfx, &base(c"vs_full", c"fs_debug_stencil", None, triangles, fill, false))?,
        };
        self.debug_pipelines.insert((color_format, samples), pipelines);
        Ok(())
    }

    // ------------------------------------------------------------ geometry

    /// Adjacency of a caster geometry, building and uploading it on first
    /// use. `build` returns positions (indexed like the vertex buffer) and
    /// the triangle-list indices. `None` when the geometry is unusable.
    /// Call outside command recording (uploads are synchronous).
    pub fn ensure_geometry(
        &mut self,
        gfx: &Gfx,
        key: u64,
        build: impl FnOnce() -> Option<(Vec<Vec3>, Vec<u32>)>,
    ) -> Option<GeometryInfo> {
        let now = self.frame_counter;
        if let Some(entry) = self.geometries.get_mut(&key) {
            return entry.as_mut().map(|g| {
                g.last_used = now;
                g.info
            });
        }
        let built = build().and_then(|(positions, indices)| {
            let adjacency = Adjacency::build(&positions, &indices);
            if adjacency.triangles.is_empty() {
                log::warn!("shadow caster has no usable triangles: {:?}", adjacency.report);
                return None;
            }
            if !adjacency.is_closed() {
                log::debug!("open shadow caster, two-sided extrusion: {:?}", adjacency.report);
            }
            let upload = || -> Result<GeometryGpu> {
                let flat: Vec<u32> = adjacency.triangles.iter().flatten().copied().collect();
                let triangles =
                    Buffer::with_data(gfx, vk::BufferUsageFlags::STORAGE_BUFFER, &flat, "shadow triangles")?;
                let edges = match Buffer::with_data(
                    gfx,
                    vk::BufferUsageFlags::STORAGE_BUFFER,
                    &adjacency.edges,
                    "shadow edges",
                ) {
                    Ok(edges) => edges,
                    Err(e) => {
                        let mut triangles = triangles;
                        triangles.destroy(gfx);
                        return Err(e);
                    }
                };
                Ok(GeometryGpu {
                    info: GeometryInfo {
                        triangles: adjacency.triangles.len() as u32,
                        edges: adjacency.edges.len() as u32,
                        closed: adjacency.is_closed(),
                        bounds: adjacency.bounds,
                        report: adjacency.report,
                    },
                    triangles,
                    edges,
                    last_used: now,
                })
            };
            upload().map_err(|e| log::error!("shadow adjacency upload: {e:#}")).ok()
        });
        let info = built.as_ref().map(|g| g.info);
        self.geometries.insert(key, built);
        info
    }

    /// Free adjacency that has not been used for a while (call once per frame, outside recording).
    pub fn collect_garbage(&mut self, gfx: &Gfx) {
        let now = self.frame_counter;
        let stale: Vec<u64> = self
            .geometries
            .iter()
            .filter(|(_, g)| g.as_ref().is_none_or(|g| now > g.last_used + GEOMETRY_FRAMES))
            .map(|(k, _)| *k)
            .collect();
        for key in stale {
            if let Some(Some(g)) = self.geometries.remove(&key) {
                self.retired.push((now, g.triangles));
                self.retired.push((now, g.edges));
            }
        }
        let (old, keep): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.retired).into_iter().partition(|(at, _)| now > at + FRAMES as u64 + 1);
        self.retired = keep;
        for (_, mut b) in old {
            b.destroy(gfx);
        }
        let stale_sets: Vec<u64> =
            self.cached.iter().filter(|(_, s)| now > s.last_used + CACHE_FRAMES).map(|(k, _)| *k).collect();
        for key in stale_sets {
            if let Some(set) = self.cached.remove(&key) {
                self.release_set(set);
            }
        }
        self.known_counts.retain(|_, c| now <= c.2 + GEOMETRY_FRAMES);
        // Forget casters not seen for a while.
        self.transforms.retain(|_, t| now <= t.2 + GEOMETRY_FRAMES);
    }

    fn release_set(&mut self, set: SetGpu) {
        self.alloc.release(set.zpass);
        self.alloc.release(set.zfail);
        self.free_commands.push(set.zpass_command);
        self.free_commands.push(set.zfail_command);
    }

    /// Two indirect commands for a per-view arena set.
    fn take_commands(&mut self) -> Option<(u32, u32)> {
        if self.free_commands.len() < 2 {
            return None;
        }
        Some((self.free_commands.pop().unwrap(), self.free_commands.pop().unwrap()))
    }

    /// An exactly sized persistent set, evicting stale cached sets if needed.
    fn alloc_set(&mut self, zpass: u64, zfail: u64, protect: u64) -> Option<SetGpu> {
        loop {
            if self.free_commands.len() >= 2 {
                if let Some(zp) = self.alloc.alloc(zpass) {
                    if let Some(zf) = self.alloc.alloc(zfail) {
                        let zpass_command = self.free_commands.pop().unwrap();
                        let zfail_command = self.free_commands.pop().unwrap();
                        return Some(SetGpu {
                            zpass: zp,
                            zfail: zf,
                            zpass_command,
                            zfail_command,
                            zpass_used: zpass > 0,
                            zfail_used: zfail > 0,
                            last_used: protect,
                        });
                    }
                    self.alloc.release(zp);
                }
            }
            // Evict the least recently used cached set not needed this frame.
            let victim = self
                .cached
                .iter()
                .filter(|(_, s)| s.last_used < protect)
                .min_by_key(|(_, s)| s.last_used)
                .map(|(k, _)| *k)?;
            let set = self.cached.remove(&victim).unwrap();
            self.release_set(set);
        }
    }

    fn ensure_targets(&mut self, gfx: &Gfx, extent: vk::Extent2D) -> Result<usize> {
        if let Some(i) = self.targets.iter().position(|t| t.extent == extent) {
            return Ok(i);
        }
        // Up to one target per view of a frame, so a frame never evicts a
        // target it already recorded commands for.
        if self.targets.len() >= 4 {
            gfx.wait_idle();
            let mut old = self.targets.remove(0);
            unsafe { gfx.device.free_descriptor_sets(self.persistent_pool, &[old.mask_set])? };
            old.depth.destroy(gfx);
            old.mask.destroy(gfx);
        }
        let mut depth = Image::new(
            gfx,
            extent,
            self.depth_format,
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
            vk::SampleCountFlags::TYPE_1,
            "shadow volume depth/stencil",
        )?;
        let mask = match Image::new(
            gfx,
            extent,
            MASK_FORMAT,
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED,
            vk::SampleCountFlags::TYPE_1,
            "shadow mask",
        ) {
            Ok(mask) => mask,
            Err(e) => {
                depth.destroy(gfx);
                return Err(e);
            }
        };
        let mask_set = unsafe {
            let set = gfx.device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(self.persistent_pool)
                    .set_layouts(&[self.graphics_set]),
            )?[0];
            let image = [vk::DescriptorImageInfo::default()
                .image_view(mask.view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            gfx.device.update_descriptor_sets(
                &[vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(0)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .image_info(&image)],
                &[],
            );
            set
        };
        // Start readable so a mask is always in a defined layout.
        gfx.one_shot(|cmd| {
            gfx.image_barrier(
                cmd,
                mask.image,
                vk::ImageAspectFlags::COLOR,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                (vk::PipelineStageFlags::TOP_OF_PIPE, vk::AccessFlags::empty()),
                (vk::PipelineStageFlags::FRAGMENT_SHADER, vk::AccessFlags::SHADER_READ),
            );
        })?;
        self.next_target_id += 1;
        self.targets.push(Targets { id: self.next_target_id, extent, depth, mask, mask_set });
        Ok(self.targets.len() - 1)
    }

    fn gpu_memory(&self) -> u64 {
        let targets: u64 = self
            .targets
            .iter()
            .map(|t| {
                let pixels = t.extent.width as u64 * t.extent.height as u64;
                pixels * 4 + pixels * if self.depth_format == vk::Format::D32_SFLOAT_S8_UINT { 8 } else { 4 }
            })
            .sum();
        let geometry: u64 = self.geometries.values().flatten().map(|g| g.triangles.size + g.edges.size).sum();
        let frames: u64 = self
            .frames
            .iter()
            .map(|f| {
                f.jobs.iter().map(|(b, _)| b.size).sum::<u64>()
                    + f.lines.as_ref().map_or(0, |b| b.size)
                    + f.readback.as_ref().map_or(0, |b| b.size)
            })
            .sum();
        self.pool.size + self.args.size + self.alloc_table.size + self.debug.size + targets + geometry + frames
    }

    fn begin_frame(&mut self, gfx: &Gfx, frame_index: usize) {
        if frame_index == self.last_frame_index {
            self.view_in_frame += 1;
            return;
        }
        self.last_frame_index = frame_index;
        self.view_in_frame = 0;
        self.frame_counter += 1;
        let slot = frame_index % FRAMES;
        let frame = &mut self.frames[slot];
        // The renderer only reuses a slot after its fence: the GPU is done with it.
        unsafe {
            let _ = gfx.device.reset_descriptor_pool(frame.descriptor_pool, vk::DescriptorPoolResetFlags::empty());
        }
        if frame.jobs.len() > 1 {
            frame.jobs.sort_by_key(|(b, _)| std::cmp::Reverse(b.size));
            for (mut b, _) in frame.jobs.drain(1..) {
                b.destroy(gfx);
            }
        }
        for chunk in &mut frame.jobs {
            chunk.1 = 0;
        }
        frame.lines_used = 0;
        if let Some(readback) = frame.readback.as_ref().and_then(|b| b.mapped()) {
            let words: &[u32] = bytemuck::cast_slice(&readback[..ALLOC_BYTES as usize * READBACK_VIEWS]);
            let table = |view: usize| &words[view * ALLOC_BYTES as usize / 4..(view + 1) * ALLOC_BYTES as usize / 4];
            let entry = |view: usize, command: u32, field: usize| table(view)[4 + command as usize * 4 + field];
            if !frame.counted.is_empty() {
                let vertices: u64 = frame.counted.iter().map(|&(v, c)| entry(v, c, 0) as u64).sum();
                self.triangles_read = vertices / 3;
            }
            self.arena_overflow = (0..frame.views.min(READBACK_VIEWS)).map(|v| table(v)[2]).sum();
            let now = self.frame_counter;
            for &(view, key, zp, zf) in &frame.learn {
                self.known_counts.insert(key, (entry(view, zp, 2), entry(view, zf, 2), now));
            }
        }
        frame.counted.clear();
        frame.learn.clear();
        frame.views = 0;
        if let (Some(pool), true) = (self.query_pool, frame.queries_written) {
            let mut stamps = [0u64; 2];
            let ok = unsafe {
                gfx.device.get_query_pool_results(pool, slot as u32 * 2, &mut stamps, vk::QueryResultFlags::TYPE_64)
            };
            if ok.is_ok() && stamps[1] >= stamps[0] {
                self.gpu_time_ms = (stamps[1] - stamps[0]) as f32 * self.timestamp_period / 1.0e6;
            }
            frame.queries_written = false;
        }
    }

    fn moving(&self, e: Entity) -> bool {
        // `changed == 0`: never moved since first seen (scenes load cached).
        self.transforms
            .get(&e)
            .is_some_and(|(_, changed, _)| *changed != 0 && self.frame_counter < changed + SETTLE_FRAMES)
    }

    fn track_transforms(&mut self, casters: &[CasterDraw]) {
        let now = self.frame_counter;
        for c in casters {
            let bits = c.caster.model.to_cols_array().map(f32::to_bits);
            match self.transforms.get_mut(&c.caster.entity) {
                Some((old, changed, seen)) => {
                    *seen = now;
                    if *old != bits {
                        *old = bits;
                        *changed = now;
                    }
                }
                // First sighting counts as settled: scenes load already cached.
                None => {
                    self.transforms.insert(c.caster.entity, (bits, 0, now));
                }
            }
        }
    }

    fn write_jobs(&mut self, gfx: &Gfx, slot: usize, jobs: &[GpuJob]) -> Result<(vk::Buffer, u32)> {
        let frame = &mut self.frames[slot];
        let need = jobs.len();
        let fits = frame.jobs.last().is_some_and(|(b, used)| (b.size as usize / 128) - used >= need);
        if !fits {
            let previous = frame.jobs.last().map_or(0, |(b, _)| b.size as usize / 128);
            let count = need.max(previous * 2).max(256).next_power_of_two();
            frame.jobs.push((
                Buffer::new(
                    gfx,
                    (count * 128) as u64,
                    vk::BufferUsageFlags::STORAGE_BUFFER,
                    MemoryLocation::CpuToGpu,
                    "shadow volume jobs",
                )?,
                0,
            ));
        }
        let (buffer, used) = frame.jobs.last_mut().unwrap();
        buffer.write(*used * 128, jobs);
        let first = *used as u32;
        *used += need;
        Ok((buffer.buffer, first))
    }

    fn storage_set(
        &self,
        gfx: &Gfx,
        pool: vk::DescriptorPool,
        layout: vk::DescriptorSetLayout,
        buffers: &[(vk::Buffer, u64)],
    ) -> Result<vk::DescriptorSet> {
        unsafe {
            let set = gfx
                .device
                .allocate_descriptor_sets(
                    &vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&[layout]),
                )
                .context("shadow descriptor pool exhausted")?[0];
            let infos: Vec<[vk::DescriptorBufferInfo; 1]> = buffers
                .iter()
                .map(|&(buffer, range)| [vk::DescriptorBufferInfo::default().buffer(buffer).offset(0).range(range)])
                .collect();
            let writes: Vec<vk::WriteDescriptorSet> = infos
                .iter()
                .enumerate()
                .map(|(i, info)| {
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(i as u32)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(info)
                })
                .collect();
            gfx.device.update_descriptor_sets(&writes, &[]);
            Ok(set)
        }
    }

    fn debug_flags(debug: ShadowDebug) -> u32 {
        match debug {
            ShadowDebug::Silhouettes => FLAG_DEBUG_SILHOUETTE,
            ShadowDebug::FrontFaces => FLAG_DEBUG_FRONT,
            ShadowDebug::BackFaces => FLAG_DEBUG_BACK,
            ShadowDebug::Extrusion => FLAG_DEBUG_EXTRUSION,
            _ => 0,
        }
    }

    /// Generate (or reuse) the volumes of every planned light, render the
    /// prepass through `prepass`, accumulate stencil coverage and write the
    /// shadow mask. Returns `None` when no light uses shadow volumes.
    ///
    /// `prepass(cmd, view_proj)` must draw opaque receivers' depth with the
    /// given (infinite-far) view projection into the bound depth target
    /// (color [`MASK_FORMAT`], depth [`depth_format`](Self::depth_format),
    /// one sample, no stencil attachment) and return its draw count.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        gfx: &Gfx,
        cmd: vk::CommandBuffer,
        input: &ViewInput,
        lights: &[PlanLight],
        casters: &[CasterDraw],
        settings: &ShadowSettings,
        prepass: &mut dyn FnMut(vk::CommandBuffer, Mat4) -> u32,
    ) -> Result<Option<VolumeFrame>> {
        self.begin_frame(gfx, input.frame_index);
        let slot = input.frame_index % FRAMES;
        self.debug_frame = DebugFrame::default();
        let mut stats = ShadowStats::default();
        if self.view_in_frame == 0 {
            self.track_transforms(casters);
        }
        let planner_casters: Vec<Caster> = casters.iter().map(|c| c.caster).collect();
        let plan: Plan = {
            let moving = |e: Entity| self.moving(e);
            plan::plan(&input.plan, lights, &planner_casters, settings, moving, &mut stats)
        };
        stats.overflow_lights = plan.overflow_lights.len() as u32;
        if plan.lights.is_empty() {
            stats.gpu_memory_bytes = self.gpu_memory();
            self.stats = stats;
            return Ok(None);
        }
        let extent = vk::Extent2D { width: input.plan.width, height: input.plan.height };
        let target = self.ensure_targets(gfx, extent)?;
        let view_proj = match crate::cull::infinite_projection(&input.proj, self.reversed_z) {
            Some(inf) => inf * input.view,
            None => input.proj * input.view,
        };

        // ---- choose where every set comes from and gather jobs
        let protect = self.frame_counter;
        let view_index = self.view_in_frame as usize;
        // Arena sets: counted, allocated and written on the GPU.
        let mut arena_jobs: Vec<GpuJob> = Vec::new();
        let mut arena_commands: Vec<u32> = Vec::new();
        // Exactly sized persistent sets: written directly.
        let mut final_jobs: Vec<GpuJob> = Vec::new();
        let mut direct: Vec<(u32, u32, u32)> = Vec::new();
        let mut transient: Vec<SetGpu> = Vec::new();
        let mut learn: Vec<(usize, u64, u32, u32)> = Vec::new();
        let mut draws: Vec<Vec<Vec<SetGpu>>> = Vec::with_capacity(plan.lights.len());
        let mut any_debug_lists = false;
        for light in &plan.lights {
            let debug_flags = Self::debug_flags(light.shadow.debug);
            any_debug_lists |= debug_flags != 0;
            let light_debug_ray =
                |c: &CasterDraw| crate::cull::bounding_sphere(c.caster.local_bounds, &c.caster.model).1;
            let mut per_sample = Vec::with_capacity(light.samples.len());
            for (s, sample) in light.samples.iter().enumerate() {
                let mut sets = Vec::new();
                let light_vec = match sample.source {
                    crate::LightSource::Directional { direction } => direction.extend(0.0),
                    crate::LightSource::Point { position } => position.extend(1.0),
                };
                for set_plan in [&sample.statics, &sample.dynamics] {
                    if set_plan.is_empty() {
                        continue;
                    }
                    // Debug output comes from the first sample and is always regenerated.
                    let debug = if s == 0 { debug_flags } else { 0 };
                    let cache = set_plan.cacheable && debug == 0;
                    if cache {
                        if let Some(set) = self.cached.get_mut(&set_plan.key) {
                            set.last_used = protect;
                            stats.cached_sets += 1;
                            sets.push(*set);
                            continue;
                        }
                    }
                    let make_jobs = |zpass_command: u32, zfail_command: u32| -> Vec<GpuJob> {
                        set_plan
                            .jobs
                            .iter()
                            .map(|job| {
                                let c = &casters[job.caster];
                                let mut flags = debug;
                                if job.two_sided {
                                    flags |= FLAG_TWO_SIDED;
                                }
                                if job.zfail {
                                    flags |= FLAG_CAPS;
                                }
                                let command = if job.zfail { zfail_command } else { zpass_command };
                                GpuJob {
                                    model: c.caster.model.to_cols_array_2d(),
                                    light: light_vec.to_array(),
                                    params: [light.extrusion, light.bias, (light_debug_ray(c) * 2.0).max(1.0), 0.0],
                                    counts: [c.vertex_stride, c.caster.triangles, c.caster.edges, flags],
                                    output: [0, 0, command, job.caster as u32],
                                }
                            })
                            .collect()
                    };
                    let zpass_used = set_plan.jobs.iter().any(|j| !j.zfail);
                    let zfail_used = set_plan.jobs.iter().any(|j| j.zfail);
                    stats.regenerated_sets += 1;
                    // A static set whose exact size is known: generate it once into its own range.
                    if cache {
                        if let Some(&(zp, zf, _)) = self.known_counts.get(&set_plan.key) {
                            if let Some(set) = self.alloc_set(zp as u64, zf as u64, protect) {
                                direct.push((set.zpass_command, set.zpass.start as u32, zp));
                                direct.push((set.zfail_command, set.zfail.start as u32, zf));
                                final_jobs.extend(make_jobs(set.zpass_command, set.zfail_command));
                                self.cached.insert(set_plan.key, set);
                                sets.push(set);
                                continue;
                            }
                        }
                    }
                    let Some((zpass_command, zfail_command)) = self.take_commands() else {
                        stats.fallback_budget += set_plan.jobs.len() as u32;
                        continue;
                    };
                    arena_commands.extend([zpass_command, zfail_command]);
                    arena_jobs.extend(make_jobs(zpass_command, zfail_command));
                    if cache {
                        learn.push((view_index, set_plan.key, zpass_command, zfail_command));
                    }
                    let set = SetGpu {
                        zpass: Range::default(),
                        zfail: Range::default(),
                        zpass_command,
                        zfail_command,
                        zpass_used,
                        zfail_used,
                        last_used: protect,
                    };
                    transient.push(set);
                    sets.push(set);
                }
                per_sample.push(sets);
            }
            draws.push(per_sample);
        }
        stats.fallback_budget += self.arena_overflow;

        let device = &gfx.device;
        let pool = self.frames[slot].descriptor_pool;
        let first_view = self.view_in_frame == 0;
        if let (Some(qp), true) = (self.query_pool, first_view) {
            unsafe {
                device.cmd_reset_query_pool(cmd, qp, slot as u32 * 2, 2);
                device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, qp, slot as u32 * 2);
            }
        }

        // ---- generation: count -> allocate -> write
        if !arena_jobs.is_empty() || !final_jobs.is_empty() || any_debug_lists {
            // Jobs buffer: arena jobs, final jobs, then one entry per arena command.
            let mut all: Vec<GpuJob> =
                Vec::with_capacity(arena_jobs.len() + final_jobs.len() + arena_commands.len() + 1);
            all.extend_from_slice(&arena_jobs);
            all.extend_from_slice(&final_jobs);
            all.extend(arena_commands.iter().map(|&c| GpuJob { output: [0, 0, c, 0], ..Default::default() }));
            if all.is_empty() {
                all.push(GpuJob::default());
            }
            let (jobs_buffer, first_job) = self.write_jobs(gfx, slot, &all)?;
            let set0 = self.storage_set(
                gfx,
                pool,
                self.compute_set0,
                &[
                    (jobs_buffer, vk::WHOLE_SIZE),
                    (self.pool.buffer, vk::WHOLE_SIZE),
                    (self.args.buffer, vk::WHOLE_SIZE),
                    (self.debug.buffer, vk::WHOLE_SIZE),
                    (self.alloc_table.buffer, vk::WHOLE_SIZE),
                ],
            )?;
            let mut args_writes: Vec<(u32, [u32; 4])> = arena_commands.iter().map(|&c| (c, [0, 1, 0, 0])).collect();
            args_writes.extend(direct.iter().map(|&(c, start, _)| (c, [0, 1, start, 0])));
            if any_debug_lists {
                args_writes.push((DEBUG_LINES_COMMAND, [0, 1, 0, 0]));
                args_writes.push((DEBUG_TRIANGLES_COMMAND, [0, 1, DEBUG_CAPACITY, 0]));
            }
            let compute_barrier = || unsafe {
                let b = vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE);
                device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[b],
                    &[],
                    &[],
                );
            };
            unsafe {
                // Earlier frames/views may still read reused ranges and commands.
                let before = vk::MemoryBarrier::default()
                    .src_access_mask(
                        vk::AccessFlags::INDIRECT_COMMAND_READ
                            | vk::AccessFlags::VERTEX_ATTRIBUTE_READ
                            | vk::AccessFlags::SHADER_READ
                            | vk::AccessFlags::SHADER_WRITE
                            | vk::AccessFlags::TRANSFER_READ,
                    )
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE | vk::AccessFlags::SHADER_WRITE);
                device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::DRAW_INDIRECT
                        | vk::PipelineStageFlags::VERTEX_INPUT
                        | vk::PipelineStageFlags::COMPUTE_SHADER
                        | vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::TRANSFER | vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[before],
                    &[],
                    &[],
                );
                for (command, words) in &args_writes {
                    device.cmd_update_buffer(cmd, self.args.buffer, *command as u64 * 16, bytemuck::cast_slice(words));
                }
                let header = [self.arena.start as u32, (self.arena.start + self.arena.len) as u32, 0, 0];
                device.cmd_update_buffer(cmd, self.alloc_table.buffer, 0, bytemuck::cast_slice(&header));
                for &(command, start, capacity) in &direct {
                    let entry = [capacity, start, capacity, 0];
                    device.cmd_update_buffer(
                        cmd,
                        self.alloc_table.buffer,
                        16 + command as u64 * 16,
                        bytemuck::cast_slice(&entry),
                    );
                }
                let reset = vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE);
                device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[reset],
                    &[],
                    &[],
                );
                device.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::COMPUTE,
                    self.compute_layout,
                    0,
                    &[set0],
                    &[],
                );
            }
            let mut geometry_sets: HashMap<(u64, vk::Buffer), vk::DescriptorSet> = HashMap::new();
            let mut dispatch = |this: &Self, jobs: &[GpuJob], first: u32, mode: u32, stats: &mut ShadowStats| {
                unsafe { device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, this.compute_pipeline) };
                for (i, job) in jobs.iter().enumerate() {
                    let c = &casters[job.output[3] as usize];
                    let key = (c.caster.geometry, c.vertex_buffer);
                    let set1 = match geometry_sets.get(&key) {
                        Some(set) => *set,
                        None => {
                            let Some(Some(geometry)) = this.geometries.get(&c.caster.geometry) else { continue };
                            match this.storage_set(
                                gfx,
                                pool,
                                this.compute_set1,
                                &[
                                    (c.vertex_buffer, vk::WHOLE_SIZE),
                                    (geometry.triangles.buffer, vk::WHOLE_SIZE),
                                    (geometry.edges.buffer, vk::WHOLE_SIZE),
                                ],
                            ) {
                                Ok(set) => {
                                    geometry_sets.insert(key, set);
                                    set
                                }
                                Err(e) => {
                                    log::warn!("{e:#}");
                                    return;
                                }
                            }
                        }
                    };
                    let push = ComputePush {
                        job: first + i as u32,
                        debug_lines_command: DEBUG_LINES_COMMAND,
                        debug_triangles_command: DEBUG_TRIANGLES_COMMAND,
                        debug_capacity: DEBUG_CAPACITY,
                        mode,
                        count: 0,
                        pad: [0; 2],
                    };
                    unsafe {
                        device.cmd_bind_descriptor_sets(
                            cmd,
                            vk::PipelineBindPoint::COMPUTE,
                            this.compute_layout,
                            1,
                            &[set1],
                            &[],
                        );
                        device.cmd_push_constants(
                            cmd,
                            this.compute_layout,
                            vk::ShaderStageFlags::COMPUTE,
                            0,
                            bytemuck::bytes_of(&push),
                        );
                        device.cmd_dispatch(cmd, (job.counts[1] + job.counts[2]).div_ceil(WORKGROUP), 1, 1);
                    }
                    stats.dispatches += 1;
                }
            };
            let final_first = first_job + arena_jobs.len() as u32;
            let commands_first = final_first + final_jobs.len() as u32;
            if !arena_jobs.is_empty() {
                dispatch(self, &arena_jobs, first_job, MODE_COUNT, &mut stats);
                compute_barrier();
                let push = ComputePush {
                    job: commands_first,
                    debug_lines_command: 0,
                    debug_triangles_command: 0,
                    debug_capacity: 0,
                    mode: MODE_WRITE,
                    count: arena_commands.len() as u32,
                    pad: [0; 2],
                };
                unsafe {
                    device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.allocate_pipeline);
                    device.cmd_push_constants(
                        cmd,
                        self.compute_layout,
                        vk::ShaderStageFlags::COMPUTE,
                        0,
                        bytemuck::bytes_of(&push),
                    );
                    device.cmd_dispatch(cmd, (arena_commands.len() as u32).div_ceil(WORKGROUP), 1, 1);
                }
                compute_barrier();
                dispatch(self, &arena_jobs, first_job, MODE_WRITE, &mut stats);
            }
            if !final_jobs.is_empty() {
                dispatch(self, &final_jobs, final_first, MODE_WRITE, &mut stats);
            }
            unsafe {
                let after =
                    vk::MemoryBarrier::default().src_access_mask(vk::AccessFlags::SHADER_WRITE).dst_access_mask(
                        vk::AccessFlags::INDIRECT_COMMAND_READ
                            | vk::AccessFlags::VERTEX_ATTRIBUTE_READ
                            | vk::AccessFlags::TRANSFER_READ,
                    );
                device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::DRAW_INDIRECT
                        | vk::PipelineStageFlags::VERTEX_INPUT
                        | vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[after],
                    &[],
                    &[],
                );
            }
        }
        // Allocation tables (exact counts) of the frame's first views, read
        // back when this frame slot comes around again: no CPU stall.
        if view_index < READBACK_VIEWS {
            if let Some(readback) = &self.frames[slot].readback {
                unsafe {
                    device.cmd_copy_buffer(
                        cmd,
                        self.alloc_table.buffer,
                        readback.buffer,
                        &[vk::BufferCopy::default().dst_offset(view_index as u64 * ALLOC_BYTES).size(ALLOC_BYTES)],
                    );
                }
            }
            let frame = &mut self.frames[slot];
            frame.views = frame.views.max(view_index + 1);
            frame.learn.extend(learn);
            if first_view {
                frame.counted = draws
                    .iter()
                    .flatten()
                    .flatten()
                    .flat_map(|s| {
                        [(s.zpass_used, s.zpass_command), (s.zfail_used, s.zfail_command)]
                            .into_iter()
                            .filter(|(used, _)| *used)
                            .map(|(_, c)| (0usize, c))
                    })
                    .collect();
            }
        }

        // ---- prepass
        let t = &self.targets[target];
        let (depth_image, depth_view, mask_image, mask_view, mask_set, mask_id) =
            (t.depth.image, t.depth.view, t.mask.image, t.mask.view, t.mask_set, t.id);
        let depth_aspect = vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL;
        gfx.image_barrier(
            cmd,
            depth_image,
            depth_aspect,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            (vk::PipelineStageFlags::LATE_FRAGMENT_TESTS, vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE),
            (
                vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
                vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
            ),
        );
        gfx.image_barrier(
            cmd,
            mask_image,
            vk::ImageAspectFlags::COLOR,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            (vk::PipelineStageFlags::FRAGMENT_SHADER, vk::AccessFlags::empty()),
            (
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                vk::AccessFlags::COLOR_ATTACHMENT_READ | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
            ),
        );
        let full = vk::Rect2D { offset: vk::Offset2D::default(), extent };
        let viewport = vk::Viewport {
            x: 0.0,
            y: 0.0,
            width: extent.width as f32,
            height: extent.height as f32,
            min_depth: 0.0,
            max_depth: 1.0,
        };
        let clear_depth = if self.reversed_z { 0.0 } else { 1.0 };
        unsafe {
            let colors = [vk::RenderingAttachmentInfo::default()
                .image_view(mask_view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue { color: vk::ClearColorValue { float32: [1.0; 4] } })];
            let depth = vk::RenderingAttachmentInfo::default()
                .image_view(depth_view)
                .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue {
                    depth_stencil: vk::ClearDepthStencilValue { depth: clear_depth, stencil: 0 },
                });
            device.cmd_begin_rendering(
                cmd,
                &vk::RenderingInfo::default()
                    .render_area(full)
                    .layer_count(1)
                    .color_attachments(&colors)
                    .depth_attachment(&depth),
            );
            device.cmd_set_viewport(cmd, 0, &[viewport]);
            device.cmd_set_scissor(cmd, 0, &[full]);
            stats.draw_calls += prepass(cmd, view_proj);
            device.cmd_end_rendering(cmd);
        }
        let attachment_rw = (
            vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
                | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS
                | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ
                | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE
                | vk::AccessFlags::COLOR_ATTACHMENT_READ
                | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
        );
        unsafe {
            device.cmd_pipeline_barrier(
                cmd,
                attachment_rw.0,
                attachment_rw.0,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default().src_access_mask(attachment_rw.1).dst_access_mask(attachment_rw.1)],
                &[],
                &[],
            );
        }

        // ---- stencil volumes and mask
        unsafe {
            let colors = [vk::RenderingAttachmentInfo::default()
                .image_view(mask_view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::LOAD)
                .store_op(vk::AttachmentStoreOp::STORE)];
            let depth = vk::RenderingAttachmentInfo::default()
                .image_view(depth_view)
                .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::LOAD)
                .store_op(vk::AttachmentStoreOp::DONT_CARE);
            let stencil = vk::RenderingAttachmentInfo::default()
                .image_view(depth_view)
                .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::DONT_CARE)
                .clear_value(vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth: 0.0, stencil: 0 } });
            device.cmd_begin_rendering(
                cmd,
                &vk::RenderingInfo::default()
                    .render_area(full)
                    .layer_count(1)
                    .color_attachments(&colors)
                    .depth_attachment(&depth)
                    .stencil_attachment(&stencil),
            );
            device.cmd_set_viewport(cmd, 0, &[viewport]);
            device.cmd_bind_vertex_buffers(cmd, 0, &[self.pool.buffer], &[0]);
            let mut first = true;
            for (light, per_sample) in plan.lights.iter().zip(&draws) {
                let rect = match light.scissor {
                    Some((x, y, w, h)) => {
                        vk::Rect2D { offset: vk::Offset2D { x, y }, extent: vk::Extent2D { width: w, height: h } }
                    }
                    None => full,
                };
                if rect.extent.width == 0 || rect.extent.height == 0 {
                    continue;
                }
                device.cmd_set_scissor(cmd, 0, &[rect]);
                for (sample, sets) in light.samples.iter().zip(per_sample) {
                    if sets.is_empty() {
                        continue;
                    }
                    if !first {
                        device.cmd_clear_attachments(
                            cmd,
                            &[vk::ClearAttachment {
                                aspect_mask: vk::ImageAspectFlags::STENCIL,
                                color_attachment: 0,
                                clear_value: vk::ClearValue {
                                    depth_stencil: vk::ClearDepthStencilValue { depth: 0.0, stencil: 0 },
                                },
                            }],
                            &[vk::ClearRect { rect, base_array_layer: 0, layer_count: 1 }],
                        );
                    }
                    first = false;
                    let push = DrawPush { view_proj: view_proj.to_cols_array_2d(), color: [0.0; 4] };
                    device.cmd_push_constants(
                        cmd,
                        self.graphics_layout,
                        vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                        0,
                        bytemuck::bytes_of(&push),
                    );
                    for (pipeline, zfail) in [(self.zpass_pipeline, false), (self.zfail_pipeline, true)] {
                        let parts: Vec<u32> = sets
                            .iter()
                            .filter(|s| if zfail { s.zfail_used } else { s.zpass_used })
                            .map(|s| if zfail { s.zfail_command } else { s.zpass_command })
                            .collect();
                        if parts.is_empty() {
                            continue;
                        }
                        device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
                        for command in parts {
                            device.cmd_draw_indirect(cmd, self.args.buffer, command as u64 * 16, 1, 16);
                            stats.draw_calls += 1;
                        }
                    }
                    stats.active_volumes += sets.len() as u32;
                    let mut color = [0.0f32; 4];
                    color[light.channel as usize] = sample.weight;
                    let push = DrawPush { view_proj: view_proj.to_cols_array_2d(), color };
                    device.cmd_bind_pipeline(
                        cmd,
                        vk::PipelineBindPoint::GRAPHICS,
                        self.mask_pipelines[light.channel as usize],
                    );
                    device.cmd_push_constants(
                        cmd,
                        self.graphics_layout,
                        vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                        0,
                        bytemuck::bytes_of(&push),
                    );
                    device.cmd_draw(cmd, 3, 1, 0, 0);
                    stats.draw_calls += 1;
                }
            }
            device.cmd_end_rendering(cmd);
        }
        gfx.image_barrier(
            cmd,
            mask_image,
            vk::ImageAspectFlags::COLOR,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
            (vk::PipelineStageFlags::FRAGMENT_SHADER, vk::AccessFlags::SHADER_READ),
        );
        if let (Some(qp), true) = (self.query_pool, first_view) {
            unsafe { device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, qp, slot as u32 * 2 + 1) };
            self.frames[slot].queries_written = true;
        }

        // ---- debug visualization state
        self.prepare_debug_frame(gfx, slot, &plan, &draws, casters, mask_set, any_debug_lists)?;
        for set in transient {
            // Reused only by later recordings, which order after these draws.
            self.release_set(set);
        }

        stats.triangles = self.triangles_read;
        stats.gpu_time_ms = self.gpu_time_ms;
        stats.gpu_memory_bytes = self.gpu_memory();
        self.stats = stats;
        Ok(Some(VolumeFrame {
            mask_view,
            mask_id,
            channels: plan.lights.iter().map(|l| (l.entity, l.channel)).collect(),
            overflow: plan.overflow_lights,
            view_proj,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_debug_frame(
        &mut self,
        gfx: &Gfx,
        slot: usize,
        plan: &Plan,
        draws: &[Vec<Vec<SetGpu>>],
        casters: &[CasterDraw],
        mask_set: vk::DescriptorSet,
        gpu_lists: bool,
    ) -> Result<()> {
        let mut frame = DebugFrame { mask_set, gpu_lists, ..Default::default() };
        let mut lines: Vec<[f32; 8]> = Vec::new();
        let mut line = |a: Vec3, b: Vec3, color: Vec4| {
            if lines.len() + 2 <= CPU_LINE_CAPACITY {
                lines.push([a.x, a.y, a.z, 1.0, color.x, color.y, color.z, color.w]);
                lines.push([b.x, b.y, b.z, 1.0, color.x, color.y, color.z, color.w]);
            }
        };
        for (light, per_sample) in plan.lights.iter().zip(draws) {
            match light.shadow.debug {
                ShadowDebug::Volumes | ShadowDebug::Wireframe => {
                    let wire = light.shadow.debug == ShadowDebug::Wireframe;
                    let color = Vec4::new(0.55, 0.4, 1.0, if wire { 0.9 } else { 0.18 });
                    for set in per_sample.first().into_iter().flatten() {
                        if set.zpass_used {
                            frame.volumes.push((set.zpass_command, wire, color));
                        }
                        if set.zfail_used {
                            frame.volumes.push((set.zfail_command, wire, color));
                        }
                    }
                }
                ShadowDebug::Stencil => frame.stencil_channels.push(light.channel),
                ShadowDebug::Bounds => {
                    for &index in &light.casters {
                        let c = &casters[index].caster;
                        let (lo, hi) = c.local_bounds;
                        let corner = |k: u32| {
                            Vec3::new(
                                if k & 1 == 0 { lo.x } else { hi.x },
                                if k & 2 == 0 { lo.y } else { hi.y },
                                if k & 4 == 0 { lo.z } else { hi.z },
                            )
                        };
                        let color =
                            if c.dynamic { Vec4::new(1.0, 0.5, 0.2, 0.9) } else { Vec4::new(0.3, 1.0, 0.6, 0.9) };
                        for (a, b) in [
                            (0, 1),
                            (2, 3),
                            (4, 5),
                            (6, 7),
                            (0, 2),
                            (1, 3),
                            (4, 6),
                            (5, 7),
                            (0, 4),
                            (1, 5),
                            (2, 6),
                            (3, 7),
                        ] {
                            line(c.model.transform_point3(corner(a)), c.model.transform_point3(corner(b)), color);
                        }
                    }
                }
                ShadowDebug::Influence => {
                    let color = Vec4::new(1.0, 0.9, 0.35, 0.8);
                    let l = &light.light;
                    match l.kind {
                        LightKind::Directional => {
                            let (u, v) = l.direction.any_orthonormal_pair();
                            for k in -2..=2 {
                                let o = u * k as f32 * 2.0;
                                line(o - l.direction * 6.0 + v, o + l.direction * 6.0 + v, color);
                            }
                        }
                        LightKind::Point | LightKind::Spot => {
                            for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                                let (u, v) = axis.any_orthonormal_pair();
                                for k in 0..48 {
                                    let a0 = k as f32 / 48.0 * std::f32::consts::TAU;
                                    let a1 = (k + 1) as f32 / 48.0 * std::f32::consts::TAU;
                                    line(
                                        l.position + (u * a0.cos() + v * a0.sin()) * l.range,
                                        l.position + (u * a1.cos() + v * a1.sin()) * l.range,
                                        color,
                                    );
                                }
                            }
                            if l.kind == LightKind::Spot {
                                let half = (l.cone_angle.to_radians() * 0.5).min(1.5);
                                let (u, v) = l.direction.any_orthonormal_pair();
                                for k in 0..8 {
                                    let a = k as f32 / 8.0 * std::f32::consts::TAU;
                                    let dir = (l.direction * half.cos() + (u * a.cos() + v * a.sin()) * half.sin())
                                        .normalize();
                                    line(l.position, l.position + dir * l.range, color);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if !lines.is_empty() {
            let frame_res = &mut self.frames[slot];
            if frame_res.lines.is_none() {
                frame_res.lines = Some(Buffer::new(
                    gfx,
                    (CPU_LINE_CAPACITY * 32) as u64,
                    vk::BufferUsageFlags::VERTEX_BUFFER,
                    MemoryLocation::CpuToGpu,
                    "shadow debug lines",
                )?);
            }
            let first = frame_res.lines_used;
            let count = lines.len().min(CPU_LINE_CAPACITY - first);
            if count > 0 {
                let buffer = frame_res.lines.as_mut().unwrap();
                buffer.write(first * 32, &lines[..count]);
                frame.cpu_lines = Some((buffer.buffer, first as u32, count as u32));
                frame_res.lines_used += count;
            }
        }
        self.debug_frame = frame;
        Ok(())
    }

    /// Whether [`record_debug`](Self::record_debug) has anything to draw.
    pub fn has_debug(&self) -> bool {
        let f = &self.debug_frame;
        !f.volumes.is_empty() || f.gpu_lists || f.cpu_lines.is_some() || !f.stencil_channels.is_empty()
    }

    /// Draw the debug visualization of the last recorded view inside the
    /// main pass (after [`prepare_debug`](Self::prepare_debug)). Disturbs the
    /// caller's bound descriptor sets and push constants. Returns draw calls.
    pub fn record_debug(
        &self,
        gfx: &Gfx,
        cmd: vk::CommandBuffer,
        color_format: vk::Format,
        samples: vk::SampleCountFlags,
        view_proj: Mat4,
    ) -> u32 {
        let Some(p) = self.debug_pipelines.get(&(color_format, samples)) else { return 0 };
        let f = &self.debug_frame;
        let device = &gfx.device;
        let mut draws = 0;
        let push = |color: Vec4| DrawPush { view_proj: view_proj.to_cols_array_2d(), color: color.to_array() };
        let set_push = |data: &DrawPush| unsafe {
            device.cmd_push_constants(
                cmd,
                self.graphics_layout,
                vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                0,
                bytemuck::bytes_of(data),
            );
        };
        unsafe {
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.graphics_layout,
                0,
                &[f.mask_set],
                &[],
            );
            for &channel in &f.stencil_channels {
                let mut onehot = Vec4::ZERO;
                onehot[channel as usize] = 1.0;
                device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, p.stencil);
                set_push(&push(onehot));
                device.cmd_draw(cmd, 3, 1, 0, 0);
                draws += 1;
            }
            if !f.volumes.is_empty() {
                device.cmd_bind_vertex_buffers(cmd, 0, &[self.pool.buffer], &[0]);
                for &(command, wire, color) in &f.volumes {
                    let pipeline = if wire { p.volume_wire.unwrap_or(p.volume) } else { p.volume };
                    device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
                    set_push(&push(color));
                    device.cmd_draw_indirect(cmd, self.args.buffer, command as u64 * 16, 1, 16);
                    draws += 1;
                }
            }
            if f.gpu_lists {
                set_push(&push(Vec4::ONE));
                device.cmd_bind_vertex_buffers(cmd, 0, &[self.debug.buffer], &[0]);
                device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, p.triangles);
                device.cmd_draw_indirect(cmd, self.args.buffer, DEBUG_TRIANGLES_COMMAND as u64 * 16, 1, 16);
                device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, p.lines);
                device.cmd_draw_indirect(cmd, self.args.buffer, DEBUG_LINES_COMMAND as u64 * 16, 1, 16);
                draws += 2;
            }
            if let Some((buffer, first, count)) = f.cpu_lines {
                set_push(&push(Vec4::ONE));
                device.cmd_bind_vertex_buffers(cmd, 0, &[buffer], &[0]);
                device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, p.lines);
                device.cmd_draw(cmd, count, 1, first, 0);
                draws += 1;
            }
        }
        draws
    }

    pub fn destroy(&mut self, gfx: &Gfx) {
        gfx.wait_idle();
        let device = &gfx.device;
        unsafe {
            for p in self.debug_pipelines.drain().map(|(_, p)| p) {
                for pipeline in [Some(p.lines), Some(p.triangles), Some(p.volume), p.volume_wire, Some(p.stencil)]
                    .into_iter()
                    .flatten()
                {
                    device.destroy_pipeline(pipeline, None);
                }
            }
            for pipeline in [self.zfail_pipeline, self.zpass_pipeline, self.compute_pipeline, self.allocate_pipeline]
                .into_iter()
                .chain(self.mask_pipelines)
            {
                if pipeline != vk::Pipeline::null() {
                    device.destroy_pipeline(pipeline, None);
                }
            }
            device.destroy_pipeline_layout(self.compute_layout, None);
            device.destroy_pipeline_layout(self.graphics_layout, None);
            device.destroy_descriptor_set_layout(self.compute_set0, None);
            device.destroy_descriptor_set_layout(self.compute_set1, None);
            device.destroy_descriptor_set_layout(self.graphics_set, None);
            for frame in &mut self.frames {
                device.destroy_descriptor_pool(frame.descriptor_pool, None);
                for (mut b, _) in frame.jobs.drain(..) {
                    b.destroy(gfx);
                }
                if let Some(mut b) = frame.lines.take() {
                    b.destroy(gfx);
                }
                if let Some(mut b) = frame.readback.take() {
                    b.destroy(gfx);
                }
            }
            device.destroy_descriptor_pool(self.persistent_pool, None);
            if let Some(qp) = self.query_pool.take() {
                device.destroy_query_pool(qp, None);
            }
        }
        for mut t in self.targets.drain(..) {
            t.depth.destroy(gfx);
            t.mask.destroy(gfx);
        }
        for g in self.geometries.drain().filter_map(|(_, g)| g) {
            let (mut a, mut b) = (g.triangles, g.edges);
            a.destroy(gfx);
            b.destroy(gfx);
        }
        for (_, mut b) in self.retired.drain(..) {
            b.destroy(gfx);
        }
        self.pool.destroy(gfx);
        self.args.destroy(gfx);
        self.alloc_table.destroy(gfx);
        self.debug.destroy(gfx);
        self.compute_module.destroy(gfx);
        self.graphics_module.destroy(gfx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_allocator_reuses_and_coalesces() {
        let mut a = RangeAlloc::new(100);
        let x = a.alloc(30).unwrap();
        let y = a.alloc(30).unwrap();
        let z = a.alloc(40).unwrap();
        assert!(a.alloc(1).is_none());
        a.release(y);
        assert!(a.alloc(31).is_none());
        a.release(x);
        a.release(z);
        assert_eq!(a.free.len(), 1);
        assert_eq!(a.alloc(100).unwrap().start, 0);
        assert_eq!(a.alloc(0).unwrap().len, 0);
    }
}
