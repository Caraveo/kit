//! Ray-tracing interfaces shared by the renderer and engine.
//!
//! This crate deliberately owns the hardware-ray-tracing boundary.  The
//! existing renderer can continue using its raster path on devices without
//! `VK_KHR_acceleration_structure` and `VK_KHR_ray_tracing_pipeline`.

use anyhow::{Result, bail};
use kit_graphics::{Buffer, Gfx, MemoryLocation, ash, vk};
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
        let vk_geometries: Vec<_> = geometries
            .iter()
            .map(|g| {
                let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
                    .vertex_format(vk::Format::R32G32B32_SFLOAT)
                    .vertex_data(vk::DeviceOrHostAddressConstKHR { device_address: g.vertex_address })
                    .vertex_stride(g.vertex_stride)
                    .max_vertex(g.max_vertex)
                    .index_type(vk::IndexType::UINT32)
                    .index_data(vk::DeviceOrHostAddressConstKHR { device_address: g.index_address });
                vk::AccelerationStructureGeometryKHR::default()
                    .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
                    .geometry(vk::AccelerationStructureGeometryDataKHR { triangles })
                    .flags(vk::GeometryFlagsKHR::OPAQUE)
            })
            .collect();
        let counts: Vec<u32> = geometries.iter().map(|g| g.primitive_count).collect();
        let mut infos = Vec::with_capacity(vk_geometries.len());
        let mut sizes = Vec::with_capacity(vk_geometries.len());
        for (geometry, count) in vk_geometries.iter().zip(&counts) {
            let build = vk::AccelerationStructureBuildGeometryInfoKHR::default()
                .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL)
                .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE)
                .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
                .geometries(std::slice::from_ref(geometry));
            let mut size = vk::AccelerationStructureBuildSizesInfoKHR::default();
            unsafe {
                self.loader.get_acceleration_structure_build_sizes(
                    vk::AccelerationStructureBuildTypeKHR::DEVICE,
                    &build,
                    std::slice::from_ref(count),
                    &mut size,
                );
            }
            infos.push(build);
            sizes.push(size);
        }
        let scratch_size = sizes.iter().map(|s| s.build_scratch_size).max().unwrap_or(4);
        let scratch_size = aligned_size(scratch_size, gfx.caps.ray_tracing_scratch_alignment);
        let mut scratch = Buffer::new(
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
        let mut ranges = Vec::with_capacity(infos.len());
        let mut builds = Vec::with_capacity(infos.len());
        for (mut info, size) in infos.into_iter().zip(sizes) {
            let storage = Buffer::new(
                gfx,
                size.acceleration_structure_size,
                vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR
                    | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
                MemoryLocation::GpuOnly,
                "ray BLAS storage",
            )?;
            let handle = unsafe {
                self.loader.create_acceleration_structure(
                    &vk::AccelerationStructureCreateInfoKHR::default()
                        .buffer(storage.buffer)
                        .size(size.acceleration_structure_size)
                        .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL),
                    None,
                )?
            };
            info = info
                .dst_acceleration_structure(handle)
                .scratch_data(vk::DeviceOrHostAddressKHR { device_address: scratch_address });
            ranges.push([vk::AccelerationStructureBuildRangeInfoKHR::default()
                .primitive_count(counts[builds.len()])
                .primitive_offset(0)
                .first_vertex(0)
                .transform_offset(0)]);
            builds.push((info, storage, handle));
        }
        let build_infos: Vec<_> = builds.iter().map(|(info, _, _)| *info).collect();
        let range_refs: Vec<&[vk::AccelerationStructureBuildRangeInfoKHR]> =
            ranges.iter().map(|range| range.as_slice()).collect();
        gfx.one_shot(|cmd| unsafe {
            self.loader.cmd_build_acceleration_structures(cmd, &build_infos, &range_refs);
        })?;
        for (_, storage, handle) in builds {
            let address = unsafe {
                self.loader.get_acceleration_structure_device_address(
                    &vk::AccelerationStructureDeviceAddressInfoKHR::default().acceleration_structure(handle),
                )
            };
            self.blases.push(BottomLevel { storage, handle, address });
        }
        scratch.destroy(gfx);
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
            std::slice::from_raw_parts(instances.as_ptr().cast::<u8>(), instances.len() * size_of::<vk::AccelerationStructureInstanceKHR>())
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
        let mut scratch = Buffer::new(
            gfx,
            scratch_size,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
            MemoryLocation::GpuOnly,
            "ray TLAS scratch",
        )?;
        let storage = Buffer::new(
            gfx,
            size.acceleration_structure_size,
            vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR
                | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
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

    #[test]
    fn default_water_reflection_is_stable() {
        assert_eq!(WaterReflection::default().roughness, 0.08);
    }
}
