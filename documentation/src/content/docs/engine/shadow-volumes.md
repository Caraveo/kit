---
title: Shadow volumes
description: Exact stencil shadows from every light type, built from scene geometry.
---

Kit's **Volumetric** shadow technique builds a closed 3D *shadow volume* for each
object a light touches and counts, per pixel, how many volumes the visible
surface is inside (the Z-fail stencil algorithm). The result is a pixel-exact,
hard shadow that never shows shadow-map blur, acne or resolution limits, from
directional, point and spot lights alike. It needs Vulkan, not ray-tracing
hardware.

## Turning it on

- **One light:** select it, and under **Shadows** set **Technique** to
  *Volumetric (stencil volumes)*.
- **The whole scene:** add **Shadow Settings (scene)** to any object and set its
  **Technique** to *Volumetric*. Lights left at *Scene default* follow it; any
  light can still override it.
- **From a script:** `Light.SetShadowTechnique("Volume")`.

Without Shadow Settings, every light keeps the classic behavior (its **Cast
shadows** shadow map and **Radiant Shadow** switches), so existing scenes look
the same.

## Light settings

| Setting | |
|---|---|
| Intensity | How much direct light a shadowed pixel loses (ambient light is never shadowed). |
| Distance | Ignore casters farther than this from the camera (0 = no limit). |
| Extrusion | Volume length; 0 = infinite (exact). Orthographic cameras use a finite length. |
| Quality | *Low* and *Medium* use coarser terrain casters and skip small, distant casters. |
| Bias | Pushes volumes away from the light so lit surfaces never shadow themselves. |
| Dynamic updates | Animated, deformed and moving objects cast. Off: static geometry only. |
| Static caching | Keep unchanged volumes on the GPU between frames. |
| Casters / Receivers | Which object shadow layers cast and receive this light's shadows. |
| Soft (area light) | Render the volumes from several points of a light of the given **Size** and average them: real penumbrae that widen with distance from the caster. Costs one pass per sample. |
| Debug | Draw the volumes, their wireframe, silhouette edges, light-facing or back-facing triangles, extrusion rays, stencil coverage, caster bounds or the light's range. |

## Objects

Each model or terrain has **Cast**, **Receive** and **Layers** under
**Shadows**. Open meshes (planes, quads, broken imports) and double-sided
materials cast from both sides automatically. Skinned and deformed meshes cast
from their current shape.

Some surfaces use a fallback:

- **Transparent** materials do not cast or receive shadow volumes.
- **Alpha-tested** (cutout) materials receive but do not cast them — a card's
  volume would also shadow its holes.
- Sprites, particles, water and grass do not cast them.

## Limits

- Up to **4** lights per view use shadow volumes (one channel each in the
  shadow mask). Further volume lights render without direct shadows; raise
  priority by making a light brighter or closer.
- Shadow edges follow the mesh's facets; very low-poly curved objects show
  faceted shadows.
- The web player renders volume-shadowed lights without shadows.

The footer of the editor shows the active volumes and their GPU time; hover it
for culling and fallback counts. For the design, see
`modules/kit_shadow/ARCHITECTURE.md`.
