//! Ray-tracing interfaces shared by the renderer and engine.
//!
//! This crate deliberately owns the hardware-ray-tracing boundary.  The
//! existing renderer can continue using its raster path on devices without
//! `VK_KHR_acceleration_structure` and `VK_KHR_ray_tracing_pipeline`.

use anyhow::{Result, bail};
use kit_graphics::Gfx;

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
