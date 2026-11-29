# Shadow Volumes

The test and demonstration scene for Kit's stencil shadow volumes
(`kit_shadow`). Every light uses the **Volumetric** technique (set by the
*Shadow Settings* object).

- **Sun** on a slowly turning pivot (moving directional light, parallel extrusion).
- **Indoor lamp** inside the house: light leaves only through the door and windows.
- **Orbiting lamps** (red and blue point lights, radial extrusion) with overlapping volumes.
- **Spotlights** on poles: one sweeps, one is soft (area light, 4 samples).
- **Walkers**: articulated figures with swinging limbs on circular paths.
- **Rotating geometry**: a tumbling torus and cube.
- **Buildings**: a gabled house, a tower, an arcade and a pergola whose slats cast striped, overlapping shadows.
- **Terrain** with hills around a flat plaza.
- A **sign** (an open quad: two-sided volumes) and a **glass pane** (transparent: no volume).
- The **camera** tours the plaza and flies under the arcade roof — inside its
  shadow volume, where Z-fail keeps shadows correct — and back out.

Open it in the editor, or run it: `cargo run -p kit-player -- examples/shadow-volumes`.
Select a light and set **Shadows → Debug** to see its volumes.

Regenerate `main.kscene` with `cargo run -p kit_shadow --example shadow_demo_scene`.
