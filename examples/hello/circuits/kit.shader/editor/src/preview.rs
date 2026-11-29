//! GPU preview of a resource-free fragment shader.

use eframe::{egui, egui_wgpu, wgpu};
use std::sync::{Arc, Mutex};

const VERTEX: &str = r#"
@vertex
fn preview_vertex(@builtin(vertex_index) i: u32) -> PreviewVertex {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: PreviewVertex;
    out.position = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(p.x, 1.0 - p.y);
    return out;
}
struct PreviewVertex {
    @builtin(position) position: vec4<f32>,
    @location(2) uv: vec2<f32>,
}
"#;

#[derive(Default)]
pub struct Preview {
    source: Option<String>,
    format: Option<wgpu::TextureFormat>,
    message: String,
    gpu_error: Arc<Mutex<Option<String>>>,
}

fn validate(source: &str) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    let entry = module
        .entry_points
        .iter()
        .find(|e| e.name == "fs_main" && e.stage == naga::ShaderStage::Fragment)
        .ok_or("Preview requires a fragment entry point named fs_main")?;
    if module.global_variables.iter().any(|(_, v)| v.binding.is_some()) {
        return Err("Preview does not support resource bindings".into());
    }
    for arg in &entry.function.arguments {
        if !matches!(arg.binding, Some(naga::Binding::Location { location: 2, .. }))
            || !matches!(
                module.types[arg.ty].inner,
                naga::TypeInner::Vector {
                    size: naga::VectorSize::Bi,
                    scalar: naga::Scalar { kind: naga::ScalarKind::Float, width: 4 }
                }
            )
        {
            return Err("Preview supports only mesh UV input at location 2 (vec2<f32>)".into());
        }
    }
    let result = entry.function.result.as_ref().ok_or("Preview requires a color output")?;
    if !matches!(result.binding, Some(naga::Binding::Location { location: 0, .. }))
        || !matches!(
            module.types[result.ty].inner,
            naga::TypeInner::Vector {
                size: naga::VectorSize::Quad,
                scalar: naga::Scalar { kind: naga::ScalarKind::Float, width: 4 }
            }
        )
    {
        return Err("Preview requires a vec4<f32> color at location 0".into());
    }
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
        .validate(&module)
        .map_err(|e| e.emit_to_string(source))?;
    Ok(())
}

struct Pipeline {
    source: String,
    format: wgpu::TextureFormat,
    pipeline: Option<wgpu::RenderPipeline>,
}

struct Paint {
    source: String,
    format: wgpu::TextureFormat,
    error: Arc<Mutex<Option<String>>>,
    ctx: egui::Context,
}

impl egui_wgpu::CallbackTrait for Paint {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if resources.get::<Pipeline>().is_some_and(|p| p.source == self.source && p.format == self.format) {
            return Vec::new();
        }
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let vertex = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shader preview vertex"),
            source: wgpu::ShaderSource::Wgsl(VERTEX.into()),
        });
        let fragment = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shader preview fragment"),
            source: wgpu::ShaderSource::Wgsl(self.source.clone().into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shader preview"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &vertex,
                entry_point: Some("preview_vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &fragment,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: self.format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let error = pollster::block_on(scope.pop()).map(|e| e.to_string());
        *self.error.lock().unwrap() = error.clone();
        resources.insert(Pipeline {
            source: self.source.clone(),
            format: self.format,
            pipeline: error.is_none().then_some(pipeline),
        });
        self.ctx.request_repaint();
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(pipeline) = resources.get::<Pipeline>().and_then(|p| p.pipeline.as_ref()) {
            pass.set_pipeline(pipeline);
            pass.draw(0..3, 0..1);
        }
    }
}

impl Preview {
    pub fn configure(&mut self, creation: &eframe::CreationContext<'_>) {
        self.format = creation.wgpu_render_state.as_ref().map(|state| state.target_format);
    }

    pub fn set_error(&mut self, message: String) {
        self.source = None;
        self.message = message;
        *self.gpu_error.lock().unwrap() = None;
    }

    pub fn set_source(&mut self, source: &str) {
        match validate(source) {
            Ok(()) => {
                self.source = Some(source.into());
                self.message = "GPU preview of last compiled fragment (UV input; no material bindings)".into();
            }
            Err(error) => self.set_error(error),
        }
    }

    pub fn show(&self, ui: &mut egui::Ui) {
        ui.strong("Preview");
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 150.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 5.0, crate::kit_theme::STAGE_BG());
        if let (Some(source), Some(format)) = (&self.source, self.format) {
            ui.painter().add(egui_wgpu::Callback::new_paint_callback(
                rect,
                Paint { source: source.clone(), format, error: self.gpu_error.clone(), ctx: ui.ctx().clone() },
            ));
        }
        ui.small(&self.message);
        if let Some(error) = &*self.gpu_error.lock().unwrap() {
            ui.colored_label(crate::kit_theme::ERROR(), format!("GPU preview failed: {error}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui_wgpu::CallbackTrait;

    #[test]
    fn accepts_only_compatible_fragment_shaders() {
        assert!(validate(crate::DEFAULT_CODE).is_ok());
        assert!(validate("@compute @workgroup_size(1) fn main() {}").is_err());
        assert!(validate("@fragment fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> { return vec4<f32>(uv, 0.0, 1.0); }").is_err());
        assert!(validate("@fragment fn fs_main(@location(2) uv: vec2<f32>) -> @location(0) vec4<f32> { return vec4<f32>(uv, 0.0, 1.0); }").is_ok());
        assert!(validate(include_str!("../../../../examples/grass/shaders/grass.wgsl")).is_ok());
        assert!(validate("not wgsl").is_err());
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn renders_graph_output_on_gpu() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let mut resources = egui_wgpu::CallbackResources::default();
        let error = Arc::new(Mutex::new(None));
        let paint = Paint {
            source: crate::DEFAULT_CODE.into(),
            format: wgpu::TextureFormat::Rgba8Unorm,
            error: error.clone(),
            ctx: egui::Context::default(),
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        paint.prepare(
            &device,
            &queue,
            &egui_wgpu::ScreenDescriptor { size_in_pixels: [1, 1], pixels_per_point: 1.0 },
            &mut encoder,
            &mut resources,
        );
        assert!(error.lock().unwrap().is_none());
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1.0, 1.0));
            paint.paint(
                egui::PaintCallbackInfo {
                    viewport: rect,
                    clip_rect: rect,
                    pixels_per_point: 1.0,
                    screen_size_px: [1, 1],
                },
                &mut pass,
                &resources,
            );
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: Some(1) },
            },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
            tx.send(result).unwrap();
        });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        rx.recv().unwrap().unwrap();
        let bytes = buffer.slice(..).get_mapped_range().unwrap();
        assert!((bytes[0] as i32 - 51).abs() <= 1, "{:?}", &bytes[..4]);
        assert!((bytes[1] as i32 - 153).abs() <= 1, "{:?}", &bytes[..4]);
        assert!((bytes[2] as i32 - 77).abs() <= 1, "{:?}", &bytes[..4]);
        drop(bytes);
        buffer.unmap();
        let grass = Paint {
            source: include_str!("../../../../examples/grass/shaders/grass.wgsl").into(),
            format: paint.format,
            error: error.clone(),
            ctx: egui::Context::default(),
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        grass.prepare(
            &device,
            &queue,
            &egui_wgpu::ScreenDescriptor { size_in_pixels: [1, 1], pixels_per_point: 1.0 },
            &mut encoder,
            &mut resources,
        );
        let gpu_error = error.lock().unwrap().clone();
        assert!(gpu_error.is_none(), "{gpu_error:?}");
    }
}
