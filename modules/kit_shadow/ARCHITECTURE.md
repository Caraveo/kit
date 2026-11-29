# kit_shadow — stencil shadow volumes

Exact, resolution-independent hard shadows for Kit's native Vulkan renderer,
from directional, point and spot lights, built from scene geometry and
rendered with the **Z-fail** algorithm (Carmack's reverse), using **Z-pass**
where it is provably equivalent. No ray-tracing hardware is required.

This is *not* volumetric lighting: it shadows surfaces. Fog shadows stay with
the shadow map (`Light::cast_volumetric_shadows`).

## Where it sits

| Layer | Crate / file | Role |
|---|---|---|
| Data | `kit_gamesys::shadow` | `LightShadow` (on `Light`), `ShadowCaster` (per object), `ShadowSettings` (scene default), enums. Serialized in `.kscene`, so undo/redo, Fabs and duplication work unchanged. |
| Resolution | `kit_light::resolve_shadow` | Scene default + per-light override → `ResolvedShadow` and the effective classic `cast_shadows` / `cast_rays` switches. |
| CPU core | `kit_shadow::{adjacency, volume, cull, plan, stats}` | Adjacency, the reference extruder, culling/Z-fail/scissor/infinite projection, per-view planning, statistics. No GPU needed; unit-tested. |
| GPU | `kit_shadow::vulkan` + `extrude.wgsl`, `volume.wgsl` | Compute extrusion, pooled output, stencil pipelines, shadow mask, debug views, timestamps. |
| Renderer glue | `kit_render/src/vulkan_shadow.rs` | Caster geometry and adjacency sources, the depth prepass, recording, stats. |
| Shading | `kit_render/src/shaders.wgsl` | `volume_visibility()` scales only the light's direct term by its mask channel. |
| Editor | `editor/src/ui.rs` | Light inspector "Shadows", per-object "Shadows", "Shadow Settings" component, footer stats. |
| Scripts | `kit_script` | `Light.ShadowTechnique`, `SetShadowTechnique`, `ShadowIntensity`, `SoftShadows`, `CastShadows`. |

## Techniques

`ShadowTechnique` per light: `Inherit` (scene default), `Disabled`,
`ShadowMap`, `Volume`, `RayTraced`. `SceneShadowTechnique` adds `PerLight`,
the default, which keeps each light's classic `cast_shadows` / `cast_rays`
switches exactly as before — existing scenes render identically.

Kit has no cascaded shadow maps, so "Cascaded Shadow Mapping" is not offered;
`ShadowMap` is the existing single map. `RayTraced` is the existing Radiant
Shadow path (ray queries) and falls back to the shadow map without hardware
support.

## Frame pipeline (per view)

```
prepare (outside recording)          render(view)
---------------------------          ------------------------------------------
shadow_casters(world)                plan: lights → mask channels (≤ 4),
ensure adjacency (CPU, cached)             casters culled, Z-pass/Z-fail,
                                           static / dynamic sets, keys
                                     generate (compute, only uncached sets):
                                       count → allocate → write
                                     prepass: opaque depth, infinite far plane
                                     per light, per area sample:
                                       clear stencil (scissor)
                                       draw volumes (Z-pass, Z-fail pipelines)
                                       mask: channel −= weight where stencil ≠ 0
                                     forward pass reads mask (set 2, binding 2)
```

1. **Casters** (`draw::shadow_casters`) mirror the draw list's opaque parts:
   same visibility, animation frame and deformation. Transparent parts and
   alpha-tested parts are excluded (see *Fallbacks*).
2. **Adjacency** is built once per geometry on welded positions and keeps
   vertex-buffer indices, so the compute shader reads positions straight from
   the buffers the renderer draws: skinned and CPU-deformed meshes follow
   their deformation without rebuilding (only a topology change rebuilds).
3. **Planning** (`plan::plan`) picks the primary sun first, then the
   brightest volume lights whose range is visible, one RGBA8 mask channel each
   (`ShadowSettings::max_volume_lights`, ≤ 4). Casters are culled by layers,
   light range and spot cone, `max_distance`, quality-based small-caster LOD
   and — for uncached casters — the view frustum (swept caster bounds).
4. **Z-pass vs Z-fail** per caster: Z-fail (caps required) only when the
   caster may put the near plane in shadow — tested against the hull of the
   near quad and the light (point) or the near quad swept towards the light
   (directional). Conservative: unsure means Z-fail. Both kinds are summed in
   the same stencil buffer with consistent signs, which is valid per volume.
5. **Generation** (compute, `extrude.wgsl`): one thread per triangle (caps)
   and per edge (silhouette sides). Exact allocation without a CPU stall:
   a *count* pass totals each set, `cs_allocate` carves exactly that many
   vertices from the view's arena (all or nothing — never a partial volume),
   and the *write* pass emits. Static sets learn their exact size from a
   readback when their frame slot comes around, then are written once into a
   persistent exactly-sized range and reused while their key is unchanged.
6. **Prepass**: the renderer draws opaque receivers (same back-face and
   alpha-cutoff rules as the forward pass) into kit_shadow's single-sample
   depth/stencil target with an **infinite-far** projection, so volume
   vertices at infinity (w = 0) land just inside the depth range.
7. **Stencil**: per light sample, volumes are drawn with color and depth
   writes off. Z-fail: back faces +1, front faces −1 on depth fail. Z-pass:
   front +1, back −1 on depth pass. Wrap operations, 8-bit stencil.
8. **Mask**: a full-screen pass, stencil test `≠ 0`, subtracts
   `intensity / samples` from the light's channel (reverse-subtract blend).
   The stencil is cleared (inside the light's scissor) between samples.
9. **Shading**: `shade()` multiplies only that light's direct term by its
   channel. Ambient, emission and other lights are untouched. Receivers opt
   out with `ShadowCaster::receive` or by layers (`receiver_layers`).

## Geometry rules

A volume is the sum of one closed prism per casting triangle (front cap,
back cap, a side per edge); shared sides cancel, so only silhouette edges are
emitted. Every prism is closed, so the stencil count is the number of prisms
containing a pixel — non-zero exactly where a triangle blocks the light.

* **Closed meshes** (welded 2-manifold, consistent winding): only
  light-facing triangles cast.
* **Open / non-manifold / inconsistently wound meshes** and double-sided
  materials: *two-sided* extrusion — every triangle casts, flipped to face the
  light. Exact for any input.
* **Terrain** is a heightfield lit from above: closed mode with its border as
  open edges; quality picks a coarser caster grid (stride 1/2/4).
* **Degenerate** triangles (repeated welded corners, zero area, non-finite
  positions, out-of-range indices) are dropped; meshes with nothing left do
  not cast (`fallback_invalid`).
* **Extrusion**: infinite for perspective cameras (`extrusion_distance` 0);
  finite otherwise, and always finite for orthographic cameras. Directional
  infinite sides collapse to triangles (all far points coincide) and need no
  back cap. Depth clamp is enabled when the GPU supports it.
* **Bias** (`volume_bias`) pushes volumes away from the light so lit
  surfaces never shadow themselves.

## Projection, clipping and depth conventions

`cull::infinite_projection` derives the infinite-far matrix from the camera's
own projection (standard or reversed Z: the backend's compare ops and clear
value follow `reversed_z`). Kit's renderer uses standard Vulkan depth (0..1,
near = 0). Z-fail is immune to the near plane clipping volumes; the far plane
is pushed to infinity, so nothing is lost there. The prepass and volumes share
one projection, so depth tests between them are consistent; the forward pass
looks the mask up per pixel and never compares depths with it.

## Depth/stencil format

`kit_graphics::Capabilities::depth_stencil_format` picks the first optimal-
tiling attachment format of `D32_SFLOAT_S8_UINT` (AMD, NVIDIA), then
`D24_UNORM_S8_UINT` (Intel, NVIDIA), then `D16_UNORM_S8_UINT`. The renderer's
own depth buffer stays `D32_SFLOAT`: shadow volumes use a separate
single-sample target, so MSAA, post-processing and water depth sampling are
unchanged.

## Synchronization

One queue, the frame's command buffer. Generation begins with a barrier
ordering it after earlier indirect/vertex/transfer reads of reused pool ranges
(write-after-read), resets counters with `vkCmdUpdateBuffer`, and separates
count → allocate → write with compute barriers; a final barrier makes writes
visible to indirect draws and the readback copy. The mask is transitioned
`UNDEFINED → COLOR_ATTACHMENT → SHADER_READ_ONLY` each view. Host-written data
(jobs, debug lines) is per frame in flight; readbacks (sizes, triangle counts,
timestamps) are read when that slot is reused, after its fence, so the CPU
never waits. The renderer binds a per-mask copy of descriptor set 2, so no
descriptor set is ever updated while in use.

## Performance features

GPU compute silhouette extraction; cached adjacency; cached static volumes
(regenerated only when caster transform, content, light, Z-fail choice or
settings change); moving casters become static again after 30 still frames;
exact GPU-side allocation; one indirect draw per set (batched); light-range
and spot-cone culling; frustum culling of uncached casters; distance culling;
small-caster LOD and terrain caster LOD by quality; light scissor rectangles
for point and spot lights; vertex budget (`vertex_budget`) and per-light
caster budget (`caster_budget`); pooled buffers; no CPU–GPU synchronization.

## Soft shadows (optional)

`SoftShadow` renders the volumes from 2–8 points on a disc of `light_size`
(Vogel distribution; an angular diameter for directional lights) and averages
their coverage in the mask — physically motivated area-light penumbrae with
contact hardening, not a blur. Cost scales with the sample count.
*Penumbra wedges* would be the next step for large light sizes at a fixed
cost; the per-sample structure (`SamplePlan`) is where a wedge pass would
plug in.

## Debug views (`LightShadow::debug`)

Volumes (see-through), Wireframe, Silhouette edges, Light-facing triangles,
Back-facing triangles, Extrusion rays (written by the compute shader), Stencil
coverage (mask overlay), Caster bounds and Light influence (CPU lines). All
draw in the scene viewport, in the editor and the player.

## Statistics (`Renderer::shadow_stats`)

Volume lights, casters, active/cached/regenerated volume sets, dispatches,
generated triangles, draw calls, GPU memory, GPU time (timestamps), and
counts for every culling reason and fallback. Shown in the editor footer.

## Fallbacks and unsupported cases

| Case | Behavior |
|---|---|
| Transparent (blended) parts | Cast no volumes and receive none (they would read the shadow of what is behind them). Other techniques still apply. |
| Alpha-tested parts (foliage cards) | Cast no volumes (a card's volume would shadow its holes). Receive normally. |
| Open / broken meshes | Two-sided extrusion (exact, more geometry). |
| No depth/stencil format | Volume lights render unshadowed; an error is logged once. |
| More volume lights than channels (> 4) | Extra lights render without direct shadows (`overflow_lights`). |
| Budget exceeded | Whole sets are skipped, never partial volumes (`fallback_budget`). |
| Sprites, particles, water, grass | Not casters. |
| Web (WebGPU) player | Volume lights render unshadowed (the shader keeps a no-op mask). |
| Orthographic cameras | Finite extrusion (`extrusion_distance`, or twice the depth range). |

## Known limitations

* Hard edges follow mesh facets; on curved casters the self-shadow terminator
  is faded over the first 0.3 of N·L to hide facet steps.
* Kit transforms normals with the model matrix (not its inverse transpose),
  so non-uniformly scaled meshes shade with skewed normals; their facet
  terminators can show steps. This predates kit_shadow.
* Fill-rate heavy for large screen-covering volumes; light scissors help
  point and spot lights, directional lights cover the view.
* Stencil counts wrap at 256 overlapping prisms per pixel (practically
  unreachable thanks to silhouette cancellation).

## Validation

* Unit tests (no GPU): adjacency (welding, open, flipped, non-manifold,
  degenerate, non-finite), closedness of every volume kind (`unmatched_edges`),
  containment by generalized winding number, caps, bias, projections
  (standard and reversed Z), frustum/swept culling, Z-fail selection, spot
  cone, scissors, area samples, planning (cache keys, splits, budgets,
  layers, soft weights), allocator, serialization, script API.
* GPU tests (`kit_render/tests/shadow_volumes.rs`): directional, point and
  spot shadows; camera inside a volume (Z-fail); overlapping lights;
  receive/layer settings; caching and moving casters; soft penumbrae;
  deformed meshes.
* `kit_render/tests/shadow_validation.rs`: every light kind, soft shadows,
  every debug view, a camera inside volumes, an orthographic camera, moving
  casters and two views per frame under the validation layers — no new
  errors, also with synchronization validation
  (`VK_LAYER_ENABLES=VK_VALIDATION_FEATURE_ENABLE_SYNCHRONIZATION_VALIDATION_EXT`).
* Benchmark: `cargo run --release -p kit_render --example shadow_bench`.
* Demo: `examples/shadow-volumes` (generated by
  `cargo run -p kit_shadow --example shadow_demo_scene`).
