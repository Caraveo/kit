//! Stencil shadow volumes in the Vulkan renderer: the glue between the
//! renderer's meshes and `kit_shadow` (caster geometry and adjacency, the
//! depth prepass, recording, statistics).

use super::{GpuMesh, Renderer, UBO_STRIDE};
use crate::draw::{self, Geometry};
use crate::{View, terrain_mesh};
use anyhow::Result;
use glam::{Mat4, Vec3};
use kit_ecs::World;
use kit_gamesys::{LightKind, Terrain};
use kit_graphics::{Gfx, PipelineDesc, VertexLayout, vk};
use kit_resource::Resources;
use kit_shadow::vulkan::{CasterDraw, MASK_FORMAT, ViewInput, VolumeShadows};
use kit_shadow::{Caster, PlanLight, PlanView, ShadowStats};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// UBO slots: camera, shadow map, then the shadow-volume prepass.
const PREPASS_SLOT_OFFSET: usize = 2 * super::FRAMES * super::MAX_VIEWS_PER_FRAME;

fn key(parts: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

fn volume_lights(world: &World) -> (Vec<kit_light::SceneLight>, Option<usize>) {
    let lights = kit_light::active_lights(world);
    let primary = kit_light::directional(&lights);
    (lights, primary)
}

impl Renderer {
    /// Statistics of the shadow-volume system for the last rendered view
    /// (`None` until a light uses volume shadows).
    pub fn shadow_stats(&self) -> Option<ShadowStats> {
        let volume = self.volume.as_ref()?;
        let mut stats = volume.stats();
        stats.fallback_transparent += self.volume_fallbacks.0;
        stats.fallback_alpha_tested += self.volume_fallbacks.1;
        Some(stats)
    }

    /// Whether shadow volumes run on this device (after a light asked for them).
    pub fn shadow_volumes_available(&self) -> bool {
        self.volume.is_some()
    }

    /// Build this frame's caster list and make sure every caster's
    /// adjacency is on the GPU. Runs outside command recording.
    pub(super) fn prepare_volume_shadows(&mut self, gfx: &Gfx, world: &World, resources: Option<&Resources>) {
        self.volume_casters.clear();
        let (lights, _) = volume_lights(world);
        let wanted: Vec<&kit_light::SceneLight> = lights.iter().filter(|l| l.volume_shadows()).collect();
        if wanted.is_empty() || self.volume_unavailable {
            return;
        }
        let settings = kit_gamesys::shadow::shadow_settings(world);
        // Recreate when the vertex budget changes.
        if self
            .volume
            .as_ref()
            .is_some_and(|v| v.vertex_capacity() != (settings.vertex_budget as u64).clamp(1 << 16, 1 << 26))
        {
            gfx.wait_idle();
            if let Some(mut old) = self.volume.take() {
                old.destroy(gfx);
            }
        }
        if self.volume.is_none() {
            match VolumeShadows::new(gfx, &settings) {
                Ok(v) => self.volume = Some(v),
                Err(e) => {
                    log::error!("stencil shadow volumes unavailable: {e:#}");
                    if let Some(mut console) = world.try_resource_mut::<kit_core::Console>() {
                        console.error("render", format!("Volumetric shadows unavailable on this GPU: {e:#}"));
                    }
                    self.volume_unavailable = true;
                    return;
                }
            }
        }
        if let Err(e) = self.ensure_prepass_pipelines(gfx) {
            log::error!("shadow volume prepass: {e:#}");
            self.volume_unavailable = true;
            return;
        }
        let stride = wanted.iter().map(|l| kit_shadow::terrain_stride(l.shadow.quality)).min().unwrap_or(1);
        let list = draw::shadow_casters(world, |asset| resources.and_then(|r| self.imported(r, asset)));
        self.volume_fallbacks = (list.transparent, list.alpha_tested);
        let mut volume = self.volume.take().unwrap();
        let deformed = world.try_resource::<draw::Deformed>();

        for item in &list.items {
            let (mesh, geometry_key, content_extra): (&GpuMesh, u64, u64) = match &item.geometry {
                Geometry::Builtin(kind) => {
                    let Some(mesh) = self.meshes.get(kind) else { continue };
                    (mesh, key(("builtin", *kind as u8, item.first, item.count)), 0)
                }
                Geometry::Imported(asset) => {
                    let Some(path) = resources.and_then(|r| r.resolve(asset).ok()) else { continue };
                    let Some(Some(imported)) = self.imported_meshes.get(&path) else { continue };
                    let buffer = vk::Handle::as_raw(imported.mesh.vertices.buffer);
                    (&imported.mesh, key(("imported", &path, item.first, item.count, buffer)), buffer)
                }
                Geometry::Deformed(e) => {
                    let Some((_, mesh, _)) = self.deformed.get(e) else { continue };
                    // Topology is stable across deformation revisions.
                    (mesh, key(("deformed", e.to_bits(), mesh.vertices_count, item.first, item.count)), 0)
                }
                Geometry::Water => continue,
            };
            let positions_for = |positions: Vec<Vec3>| {
                let end = item.count.map_or(positions.len() as u32, |c| item.first + c);
                let indices: Vec<u32> = (item.first..end).collect();
                (positions, indices)
            };
            let info = match &item.geometry {
                Geometry::Builtin(kind) => volume.ensure_geometry(gfx, geometry_key, || {
                    let data = crate::meshes::build(*kind);
                    let positions = data.vertices.iter().map(|v| Vec3::from(v.pos)).collect();
                    let end = item.count.map_or(data.indices.len() as u32, |c| item.first + c);
                    let indices = data.indices.get(item.first as usize..end as usize)?.to_vec();
                    Some((positions, indices))
                }),
                Geometry::Imported(asset) => {
                    let path = resources.and_then(|r| r.resolve(asset).ok());
                    let imported = path.and_then(|p| self.imported_meshes.get(&p)).and_then(|m| m.as_ref());
                    volume.ensure_geometry(gfx, geometry_key, || {
                        let imported = imported?;
                        let end = item.count.map_or(imported.shadow_indices.len() as u32, |c| item.first + c);
                        let indices = imported.shadow_indices.get(item.first as usize..end as usize)?.to_vec();
                        Some((imported.shadow_positions.clone(), indices))
                    })
                }
                Geometry::Deformed(e) => volume.ensure_geometry(gfx, geometry_key, || {
                    let mesh = deformed.as_ref()?.meshes.get(e)?;
                    Some(positions_for(mesh.vertices.iter().map(|v| Vec3::from(v.pos)).collect()))
                }),
                Geometry::Water => None,
            };
            let Some(info) = info else { continue };
            // Deformed meshes move inside their bounds: measure them each frame.
            let local_bounds = match &item.geometry {
                Geometry::Deformed(e) => deformed
                    .as_ref()
                    .and_then(|d| d.meshes.get(e))
                    .map(|m| {
                        m.vertices.iter().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), v| {
                            (lo.min(Vec3::from(v.pos)), hi.max(Vec3::from(v.pos)))
                        })
                    })
                    .unwrap_or(info.bounds),
                _ => info.bounds,
            };
            self.volume_casters.push(CasterDraw {
                caster: Caster {
                    entity: item.entity,
                    geometry: geometry_key,
                    content: key((item.content, content_extra, vk::Handle::as_raw(mesh.vertices.buffer))),
                    model: item.model,
                    local_bounds,
                    triangles: info.triangles,
                    edges: info.edges,
                    closed: info.closed,
                    double_sided: item.double_sided,
                    layers: item.layers,
                    dynamic: item.dynamic,
                },
                vertex_buffer: mesh.vertices.buffer,
                vertex_buffer_size: mesh.vertices.size,
                vertex_stride: if item.colored { 11 } else { 8 },
            });
        }

        for &(entity, model, layers) in &list.terrains {
            let Some((fingerprint, mesh)) = self.terrains.get(&entity) else { continue };
            let Some(terrain) = world.get::<Terrain>(entity) else { continue };
            let resolution = terrain.resolution;
            let geometry_key = key(("terrain", entity.to_bits(), *fingerprint, stride));
            let info = volume.ensure_geometry(gfx, geometry_key, || {
                let (vertices, _) = terrain_mesh(&terrain);
                let positions = vertices.iter().map(|v| Vec3::from(v.pos)).collect();
                Some((positions, kit_shadow::terrain_lod_indices(resolution, stride)))
            });
            let Some(info) = info else { continue };
            self.volume_casters.push(CasterDraw {
                caster: Caster {
                    entity,
                    geometry: geometry_key,
                    content: key((*fingerprint, vk::Handle::as_raw(mesh.vertices.buffer))),
                    model,
                    local_bounds: info.bounds,
                    triangles: info.triangles,
                    edges: info.edges,
                    // A heightfield lit from above: light-facing triangles
                    // and the border are exact (the open underside is never lit).
                    closed: true,
                    double_sided: false,
                    layers,
                    dynamic: false,
                },
                vertex_buffer: mesh.vertices.buffer,
                vertex_buffer_size: mesh.vertices.size,
                vertex_stride: (std::mem::size_of::<crate::TerrainVertex>() / 4) as u32,
            });
        }
        volume.collect_garbage(gfx);
        self.volume = Some(volume);
    }

    fn ensure_prepass_pipelines(&mut self, gfx: &Gfx) -> Result<()> {
        if self.prepass_pipelines.is_some() {
            return Ok(());
        }
        let depth_format = self.volume.as_ref().map(|v| v.depth_format()).unwrap();
        let vertex = VertexLayout {
            stride: std::mem::size_of::<crate::Vertex>() as u32,
            attributes: vec![
                (0, vk::Format::R32G32B32_SFLOAT, 0),
                (1, vk::Format::R32G32B32_SFLOAT, 12),
                (2, vk::Format::R32G32_SFLOAT, 24),
            ],
        };
        let terrain_vertex = VertexLayout {
            stride: std::mem::size_of::<crate::TerrainVertex>() as u32,
            attributes: vec![
                (0, vk::Format::R32G32B32_SFLOAT, 0),
                (1, vk::Format::R32G32B32_SFLOAT, 12),
                (2, vk::Format::R32G32_SFLOAT, 24),
                (3, vk::Format::R32G32B32_SFLOAT, 32),
            ],
        };
        let base = |vs, fs, vertex, cull| PipelineDesc {
            shader: &self.shader,
            vs_entry: vs,
            fs_entry: fs,
            layout: self.layout,
            vertex: Some(vertex),
            topology: vk::PrimitiveTopology::TRIANGLE_LIST,
            cull,
            polygon: vk::PolygonMode::FILL,
            depth_test: true,
            depth_write: true,
            blend: kit_graphics::Blend::None,
            color_format: MASK_FORMAT,
            depth_format: Some(depth_format),
            samples: vk::SampleCountFlags::TYPE_1,
        };
        // Same culling as the forward pass: meshes discard back faces in the
        // shader, terrain culls them.
        let mesh = kit_graphics::create_pipeline(
            gfx,
            &base(c"vs_mesh", c"fs_volume_prepass", vertex, vk::CullModeFlags::NONE),
        )?;
        let terrain = match kit_graphics::create_pipeline(
            gfx,
            &base(c"vs_terrain", c"fs_volume_prepass_terrain", terrain_vertex, vk::CullModeFlags::BACK),
        ) {
            Ok(p) => p,
            Err(e) => {
                unsafe { gfx.device.destroy_pipeline(mesh, None) };
                return Err(e);
            }
        };
        self.prepass_pipelines = Some((mesh, terrain));
        Ok(())
    }

    /// Generate volumes, run the prepass and write the shadow mask for this
    /// view (sets `volume_frame`, or clears it when no light uses volumes).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_volume_shadows(
        &mut self,
        gfx: &Gfx,
        cmd: vk::CommandBuffer,
        frame_index: usize,
        slot: usize,
        extent: vk::Extent2D,
        view: &View,
        world: &World,
    ) -> Result<()> {
        self.volume_frame = None;
        if !view.lighting || self.volume.is_none() || slot >= PREPASS_SLOT_OFFSET / 2 {
            return Ok(());
        }
        let (lights, primary) = volume_lights(world);
        let plan_lights: Vec<PlanLight> = lights
            .iter()
            .enumerate()
            .filter(|(_, l)| l.volume_shadows())
            .map(|(i, l)| PlanLight {
                entity: l.entity,
                light: kit_shadow::cull::CullLight {
                    kind: l.kind,
                    position: l.position,
                    direction: l.direction,
                    range: l.range,
                    cone_angle: l.cone_angle,
                },
                shadow: l.shadow,
                brightness: l.color.max_element(),
                primary: Some(i) == primary && l.kind == LightKind::Directional,
            })
            .collect();
        if plan_lights.is_empty() {
            return Ok(());
        }
        let settings = kit_gamesys::shadow::shadow_settings(world);
        let perspective = kit_shadow::cull::is_perspective(&view.proj);
        let ortho_extrusion = if perspective { 0.0 } else { 2.0 / view.proj.z_axis.z.abs().max(1e-6) };
        let input = ViewInput {
            plan: PlanView {
                view_proj: view.view_proj(),
                camera_pos: view.camera_pos,
                perspective,
                reversed_z: false,
                ortho_extrusion,
                width: extent.width,
                height: extent.height,
            },
            proj: view.proj,
            view: view.view,
            frame_index,
        };

        // The prepass draws what the forward pass draws as opaque.
        let resources = world.try_resource::<Resources>();
        let list = draw::draw_list(world, view, |asset| resources.as_ref().and_then(|r| self.imported(r, asset)));
        let mut uniforms = draw::frame_uniforms(world, view);
        let ubo_offset = ((slot + PREPASS_SLOT_OFFSET) as u64 * UBO_STRIDE) as usize;
        let (mesh_pipeline, terrain_pipeline) = self.prepass_pipelines.unwrap();
        let casters = std::mem::take(&mut self.volume_casters);
        let mut volume = self.volume.take().unwrap();
        let result = {
            let this = &mut *self;
            let mut prepass = |cmd: vk::CommandBuffer, view_proj: Mat4| -> u32 {
                uniforms.view_proj = view_proj.to_cols_array_2d();
                this.ubo.write(ubo_offset, std::slice::from_ref(&uniforms));
                let device = &gfx.device;
                let mut draws = 0;
                let push = |p: &crate::draw::DrawUniforms| unsafe {
                    device.cmd_push_constants(
                        cmd,
                        this.layout,
                        vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                        0,
                        bytemuck::bytes_of(p),
                    );
                };
                unsafe {
                    device.cmd_bind_descriptor_sets(
                        cmd,
                        vk::PipelineBindPoint::GRAPHICS,
                        this.layout,
                        0,
                        &[this.ubo_set, this.white.set],
                        &[ubo_offset as u32],
                    );
                    device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, mesh_pipeline);
                    for item in list.opaque.iter().filter(|i| i.pass != draw::Pass::Colored) {
                        let mesh = match &item.geometry {
                            Geometry::Builtin(kind) => this.meshes.get(kind),
                            Geometry::Imported(asset) => resources
                                .as_ref()
                                .and_then(|r| r.resolve(asset).ok())
                                .and_then(|p| this.imported_meshes.get(&p)?.as_ref().map(|m| &m.mesh)),
                            Geometry::Deformed(e) => this.deformed.get(e).map(|(_, m, _)| m),
                            Geometry::Water => None,
                        };
                        let Some(mesh) = mesh else { continue };
                        device.cmd_bind_descriptor_sets(
                            cmd,
                            vk::PipelineBindPoint::GRAPHICS,
                            this.layout,
                            1,
                            &[this.texture(&item.texture)],
                            &[],
                        );
                        device.cmd_bind_vertex_buffers(cmd, 0, &[mesh.vertices.buffer], &[0]);
                        device.cmd_bind_index_buffer(cmd, mesh.indices.buffer, 0, vk::IndexType::UINT32);
                        push(&item.uniforms);
                        device.cmd_draw_indexed(cmd, item.count.unwrap_or(mesh.count), 1, item.first, 0, 0);
                        draws += 1;
                    }
                    device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, terrain_pipeline);
                    for item in list.opaque.iter().filter(|i| i.pass == draw::Pass::Colored) {
                        let Geometry::Deformed(e) = &item.geometry else { continue };
                        let Some((_, mesh, _)) = this.deformed.get(e) else { continue };
                        device.cmd_bind_vertex_buffers(cmd, 0, &[mesh.vertices.buffer], &[0]);
                        device.cmd_bind_index_buffer(cmd, mesh.indices.buffer, 0, vk::IndexType::UINT32);
                        push(&item.uniforms);
                        device.cmd_draw_indexed(cmd, item.count.unwrap_or(mesh.count), 1, item.first, 0, 0);
                        draws += 1;
                    }
                    for t in &list.terrains {
                        let Some((_, mesh)) = this.terrains.get(&t.entity) else { continue };
                        device.cmd_bind_vertex_buffers(cmd, 0, &[mesh.vertices.buffer], &[0]);
                        device.cmd_bind_index_buffer(cmd, mesh.indices.buffer, 0, vk::IndexType::UINT32);
                        push(&t.uniforms);
                        device.cmd_draw_indexed(cmd, mesh.count, 1, 0, 0, 0);
                        draws += 1;
                    }
                }
                draws
            };
            volume.record(gfx, cmd, &input, &plan_lights, &casters, &settings, &mut prepass)
        };
        self.volume = Some(volume);
        self.volume_casters = casters;
        self.volume_frame = result?;
        Ok(())
    }
}
