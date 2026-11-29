//! Shader compilation (WGSL → SPIR-V via naga) and graphics pipelines.

use crate::{Gfx, vk};
use anyhow::{Result, anyhow};

/// A compiled shader module. All entry points of the WGSL source live in it.
pub struct ShaderModule {
    pub module: vk::ShaderModule,
}

impl ShaderModule {
    pub fn destroy(&mut self, gfx: &Gfx) {
        unsafe { gfx.device.destroy_shader_module(self.module, None) };
        self.module = vk::ShaderModule::null();
    }
}

/// Validate and compile WGSL source to SPIR-V without requiring a GPU.
///
/// Push constants are declared as `var<immediate> pc: MyStruct;`.
/// Projection matrices are expected to be Vulkan-style (Y down), so no
/// coordinate flip is applied.
pub fn compile_wgsl_spirv(source: &str, label: &str) -> Result<Vec<u32>> {
    let module =
        naga::front::wgsl::parse_str(source).map_err(|e| anyhow!("shader {label}: {}", e.emit_to_string(source)))?;
    let capabilities = naga::valid::Capabilities::IMMEDIATES
        | if source.contains("enable wgpu_ray_tracing_pipeline;") {
            naga::valid::Capabilities::RAY_TRACING_PIPELINE
        } else {
            naga::valid::Capabilities::empty()
        }
        | if source.contains("enable wgpu_ray_query;") {
            naga::valid::Capabilities::RAY_QUERY
        } else {
            naga::valid::Capabilities::empty()
        };
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), capabilities)
        .validate(&module)
        .map_err(|e| anyhow!("shader {label}: {}", e.emit_to_string(source)))?;
    let mut options = naga::back::spv::Options::default();
    options.lang_version = (1, 3);
    options.flags.remove(naga::back::spv::WriterFlags::ADJUST_COORDINATE_SPACE);
    naga::back::spv::write_vec(&module, &info, &options, None)
        .map_err(|e| anyhow!("shader {label}: SPIR-V generation failed: {e}"))
}

/// Validate a resource-free fragment shader asset and re-emit its SPIR-V.
/// The restricted interface allows it to share the built-in mesh vertex stage.
pub fn validate_material_fragment(bytes: &[u8]) -> Result<Vec<u32>> {
    anyhow::ensure!(bytes.len() <= 4 * 1024 * 1024, "material shader exceeds the size limit");
    let module = naga::front::spv::parse_u8_slice(bytes, &naga::front::spv::Options::default())
        .map_err(|error| anyhow!("invalid SPIR-V: {error}"))?;
    let entry = module
        .entry_points
        .iter()
        .find(|e| e.name == "fs_main" && e.stage == naga::ShaderStage::Fragment)
        .ok_or_else(|| anyhow!("material shader needs a fragment entry point named fs_main"))?;
    for arg in &entry.function.arguments {
        anyhow::ensure!(
            matches!(arg.binding, Some(naga::Binding::Location { location: 2, .. }))
                && matches!(
                    module.types[arg.ty].inner,
                    naga::TypeInner::Vector {
                        size: naga::VectorSize::Bi,
                        scalar: naga::Scalar { kind: naga::ScalarKind::Float, width: 4 }
                    }
                ),
            "material shader inputs must be mesh UV at location 2 (vec2<f32>)"
        );
    }
    anyhow::ensure!(
        module.global_variables.iter().all(|(_, v)| v.binding.is_none()),
        "material resources are not supported"
    );
    let result = entry.function.result.as_ref().ok_or_else(|| anyhow!("material shader needs a color output"))?;
    anyhow::ensure!(
        matches!(result.binding, Some(naga::Binding::Location { location: 0, .. }))
            && matches!(
                module.types[result.ty].inner,
                naga::TypeInner::Vector {
                    size: naga::VectorSize::Quad,
                    scalar: naga::Scalar { kind: naga::ScalarKind::Float, width: 4 }
                }
            ),
        "material shader needs a vec4<f32> color at location 0"
    );
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
        .validate(&module)
        .map_err(|error| anyhow!("invalid material shader: {error}"))?;
    let mut options = naga::back::spv::Options::default();
    options.lang_version = (1, 3);
    options.flags.remove(naga::back::spv::WriterFlags::ADJUST_COORDINATE_SPACE);
    naga::back::spv::write_vec(&module, &info, &options, None)
        .map_err(|error| anyhow!("material SPIR-V generation failed: {error}"))
}

/// Compile WGSL source to a Vulkan shader module.
pub fn compile_wgsl(gfx: &Gfx, source: &str, label: &str) -> Result<ShaderModule> {
    let words = compile_wgsl_spirv(source, label)?;
    let vk_module =
        unsafe { gfx.device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)? };
    Ok(ShaderModule { module: vk_module })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    /// Opaque, no blending.
    None,
    /// Premultiplied-style "over" blending with straight alpha.
    Alpha,
    /// "Over" blending for colors that are already premultiplied by alpha (UI).
    Premultiplied,
}

/// Vertex buffer layout: one interleaved binding.
#[derive(Clone, Debug, Default)]
pub struct VertexLayout {
    pub stride: u32,
    /// (location, format, offset)
    pub attributes: Vec<(u32, vk::Format, u32)>,
}

/// Everything needed to build a graphics pipeline for dynamic rendering.
pub struct PipelineDesc<'a> {
    pub shader: &'a ShaderModule,
    pub vs_entry: &'a std::ffi::CStr,
    pub fs_entry: &'a std::ffi::CStr,
    pub layout: vk::PipelineLayout,
    /// `None` for pipelines that generate vertices in the shader (fullscreen passes).
    pub vertex: Option<VertexLayout>,
    pub topology: vk::PrimitiveTopology,
    pub cull: vk::CullModeFlags,
    pub polygon: vk::PolygonMode,
    pub depth_test: bool,
    pub depth_write: bool,
    pub blend: Blend,
    pub color_format: vk::Format,
    pub depth_format: Option<vk::Format>,
    pub samples: vk::SampleCountFlags,
}

pub fn create_pipeline(gfx: &Gfx, d: &PipelineDesc) -> Result<vk::Pipeline> {
    create_pipeline_with_fragment(gfx, d, d.shader)
}

/// Build a pipeline with separate vertex and fragment modules.
pub fn create_pipeline_with_fragment(gfx: &Gfx, d: &PipelineDesc, fragment: &ShaderModule) -> Result<vk::Pipeline> {
    create_pipeline_inner(gfx, d, fragment, None)
}

/// Build a pipeline with an additional per-instance vertex buffer at binding 1.
pub fn create_instanced_pipeline(
    gfx: &Gfx,
    d: &PipelineDesc,
    fragment: &ShaderModule,
    instance: &VertexLayout,
) -> Result<vk::Pipeline> {
    create_pipeline_inner(gfx, d, fragment, Some(instance))
}

fn create_pipeline_inner(
    gfx: &Gfx,
    d: &PipelineDesc,
    fragment: &ShaderModule,
    instance: Option<&VertexLayout>,
) -> Result<vk::Pipeline> {
    let stages = [
        vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::VERTEX)
            .module(d.shader.module)
            .name(d.vs_entry),
        vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::FRAGMENT)
            .module(fragment.module)
            .name(d.fs_entry),
    ];
    let (mut bindings, mut attributes): (Vec<_>, Vec<_>) = match &d.vertex {
        Some(v) => (
            vec![
                vk::VertexInputBindingDescription::default()
                    .binding(0)
                    .stride(v.stride)
                    .input_rate(vk::VertexInputRate::VERTEX),
            ],
            v.attributes
                .iter()
                .map(|(loc, fmt, off)| {
                    vk::VertexInputAttributeDescription::default().location(*loc).binding(0).format(*fmt).offset(*off)
                })
                .collect(),
        ),
        None => (Vec::new(), Vec::new()),
    };
    if let Some(instance) = instance {
        bindings.push(
            vk::VertexInputBindingDescription::default()
                .binding(1)
                .stride(instance.stride)
                .input_rate(vk::VertexInputRate::INSTANCE),
        );
        attributes.extend(instance.attributes.iter().map(|(loc, fmt, off)| {
            vk::VertexInputAttributeDescription::default().location(*loc).binding(1).format(*fmt).offset(*off)
        }));
    }
    let vertex_input = vk::PipelineVertexInputStateCreateInfo::default()
        .vertex_binding_descriptions(&bindings)
        .vertex_attribute_descriptions(&attributes);
    let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(d.topology);
    let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
    let raster = vk::PipelineRasterizationStateCreateInfo::default()
        .polygon_mode(d.polygon)
        .cull_mode(d.cull)
        .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
        .line_width(1.0);
    let multisample = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(d.samples);
    let depth = vk::PipelineDepthStencilStateCreateInfo::default()
        .depth_test_enable(d.depth_test)
        .depth_write_enable(d.depth_write)
        .depth_compare_op(vk::CompareOp::LESS_OR_EQUAL);
    let attachment = match d.blend {
        Blend::None => vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)
            .blend_enable(false),
        Blend::Alpha => vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .alpha_blend_op(vk::BlendOp::ADD),
        Blend::Premultiplied => vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::ONE)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .alpha_blend_op(vk::BlendOp::ADD),
    };
    let attachments = [attachment];
    let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachments);
    let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
    let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
    let color_formats = [d.color_format];
    let mut rendering = vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&color_formats);
    if let Some(df) = d.depth_format {
        rendering = rendering.depth_attachment_format(df);
    }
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
        .layout(d.layout)
        .push_next(&mut rendering);
    let pipelines = unsafe {
        gfx.device
            .create_graphics_pipelines(vk::PipelineCache::null(), &[info], None)
            .map_err(|(_, e)| anyhow!("creating pipeline: {e}"))?
    };
    Ok(pipelines[0])
}

#[cfg(test)]
mod builtin_shader_tests {
    use super::compile_wgsl_spirv;

    #[test]
    fn validates_compiled_material_fragment_interface() {
        let valid = compile_wgsl_spirv(
            "@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(0.5); }",
            "material",
        )
        .unwrap();
        let bytes: Vec<u8> = valid.iter().flat_map(|w| w.to_le_bytes()).collect();
        assert!(
            super::validate_material_fragment(&bytes).is_ok(),
            "{:?}",
            super::validate_material_fragment(&bytes).err()
        );
        assert!(super::validate_material_fragment(b"not spirv").is_err());
        let compute = compile_wgsl_spirv("@compute @workgroup_size(1) fn main() {}", "compute").unwrap();
        let bytes: Vec<u8> = compute.iter().flat_map(|w| w.to_le_bytes()).collect();
        assert!(super::validate_material_fragment(&bytes).is_err());
        let input = compile_wgsl_spirv(
            "@fragment fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> { return vec4<f32>(uv, 0.0, 1.0); }",
            "input",
        ).unwrap();
        let bytes: Vec<u8> = input.iter().flat_map(|w| w.to_le_bytes()).collect();
        assert!(super::validate_material_fragment(&bytes).is_err());
        let input = compile_wgsl_spirv(
            "@fragment fn fs_main(@location(2) uv: vec2<f32>) -> @location(0) vec4<f32> { return vec4<f32>(uv, 0.0, 1.0); }",
            "mesh uv",
        ).unwrap();
        let bytes: Vec<u8> = input.iter().flat_map(|w| w.to_le_bytes()).collect();
        assert!(
            super::validate_material_fragment(&bytes).is_ok(),
            "{:?}",
            super::validate_material_fragment(&bytes).err()
        );
    }

    #[test]
    fn offline_compilation_produces_deterministic_spirv() {
        let source = "@compute @workgroup_size(1) fn main() {}";
        let words = compile_wgsl_spirv(source, "compute").unwrap();
        assert_eq!(words[0], 0x0723_0203);
        assert_eq!(words, compile_wgsl_spirv(source, "compute").unwrap());
    }

    #[test]
    fn offline_compilation_reports_parse_and_validation_errors() {
        let parse = compile_wgsl_spirv("this is not wgsl", "parse-test").unwrap_err().to_string();
        assert!(parse.contains("parse-test"));
        let invalid = "@compute @workgroup_size(0) fn main() {}";
        let validation = compile_wgsl_spirv(invalid, "validation-test").unwrap_err().to_string();
        assert!(validation.contains("validation-test"));
    }

    /// Kit's built-in shader (shared by every renderer) must always compile:
    /// for Vulkan, and as the web player rewrites it for WebGPU.
    #[test]
    fn the_builtin_shader_validates_for_desktop_and_web() {
        let source = include_str!("../../kit_render/src/shaders.wgsl");
        let web = source.replace("var<immediate> pc: Push;", "@group(2) @binding(0) var<uniform> pc: Push;");
        for (label, src, caps) in [
            ("desktop", source.to_owned(), naga::valid::Capabilities::IMMEDIATES),
            ("web", web, naga::valid::Capabilities::empty()),
        ] {
            let module =
                naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{label}: {}", e.emit_to_string(&src)));
            let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), caps)
                .validate(&module)
                .unwrap_or_else(|e| panic!("{label}: {}", e.emit_to_string(&src)));
            let mut options = naga::back::spv::Options::default();
            options.lang_version = (1, 3);
            naga::back::spv::write_vec(&module, &info, &options, None).unwrap_or_else(|e| panic!("{label}: {e}"));
        }
    }

    #[test]
    fn ray_query_shader_extension_compiles() {
        let source = include_str!("../../kit_render/src/shaders.wgsl")
            .replace("/* RAY_QUERY_ENABLE */", "enable wgpu_ray_query;")
            .replace("/* RAY_QUERY_TLAS */", "@group(0) @binding(2) var scene_tlas: acceleration_structure;")
            .replace(
                "/* RAY_QUERY_BODY */ return 1.0;",
                "var query: ray_query;
                 rayQueryInitialize(&query, scene_tlas, RayDesc(0u, 0xFFu, bias, max_distance, world + n * bias, direction));
                 while (rayQueryProceed(&query)) {}
                 let hit = rayQueryGetCommittedIntersection(&query);
                 return select(1.0, 0.0, hit.kind != RAY_QUERY_INTERSECTION_NONE);",
            );
        compile_wgsl_spirv(&source, "builtin ray query").unwrap();
    }
}
