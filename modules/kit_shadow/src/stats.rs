//! Shadow-volume statistics for the editor and profiling.

/// What the volume shadow system did for the last rendered view.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShadowStats {
    /// Lights rendered with shadow volumes.
    pub volume_lights: u32,
    /// Caster uses across lights (one caster lit by two lights counts twice).
    pub casters: u32,
    /// Volume sets drawn (static + dynamic, per light sample).
    pub active_volumes: u32,
    /// Sets regenerated on the GPU this view.
    pub regenerated_sets: u32,
    /// Static sets reused from the cache.
    pub cached_sets: u32,
    /// Compute dispatches (one per regenerated caster job).
    pub dispatches: u32,
    /// Shadow-volume triangles generated, read back from the GPU counters
    /// a few frames later (no stall).
    pub triangles: u64,
    /// Draw calls of the shadow stage (prepass, volumes, mask, debug).
    pub draw_calls: u32,
    /// GPU memory held by the system (buffers, targets, adjacency).
    pub gpu_memory_bytes: u64,
    /// GPU time of the whole shadow stage, from timestamps (ms; 0 when the
    /// device has no timestamp support or results are not available yet).
    pub gpu_time_ms: f32,
    pub culled_layers: u32,
    pub culled_light: u32,
    pub culled_distance: u32,
    pub culled_frustum: u32,
    pub culled_lod: u32,
    pub culled_dynamic: u32,
    /// Blended (transparent) parts: no volumes, they keep other techniques.
    pub fallback_transparent: u32,
    /// Alpha-tested parts (foliage cards): no volumes, cutouts would cast
    /// solid quads.
    pub fallback_alpha_tested: u32,
    /// Casters dropped by the caster or vertex budget.
    pub fallback_budget: u32,
    /// Casters with no usable geometry (all degenerate, non-finite).
    pub fallback_invalid: u32,
    /// Volume lights beyond the channel budget, rendered without direct shadows.
    pub overflow_lights: u32,
}

impl ShadowStats {
    /// One-line summary for overlays and logs.
    pub fn summary(&self) -> String {
        format!(
            "{} lights · {} casters · {} volumes ({} cached) · {} tris · {} draws · {:.2} ms · {:.1} MB",
            self.volume_lights,
            self.casters,
            self.active_volumes,
            self.cached_sets,
            self.triangles,
            self.draw_calls,
            self.gpu_time_ms,
            self.gpu_memory_bytes as f64 / (1024.0 * 1024.0)
        )
    }
}
