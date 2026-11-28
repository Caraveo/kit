# Shaders Circuit

Shaders is under development and has no published release. The editor crate
exports `kit_circuit_editor_main_v1` for KIT's native helper process. The host
verifies the package signature and asks for consent before loading it. The
prompt does not authenticate publisher identity; verify the key fingerprint
independently. Cross-platform release builds are not available yet.

When the Shaders Circuit is installed and enabled, the main KIT editor will
expose a **Shaders** button at the bottom right. It will activate the Circuit's
editor.

With the Circuit installed and enabled, select an object and choose
**Add component → Circuits → Grass**. Adjust rows, columns and spacing in its
inspector, including Grass length to change blade height. Longer grass sways
more in the wind, with a capped sway angle and gusts that change direction. On a model, grass is scattered over all sides of its mesh; Rows
and Columns control minimum density, and Spacing controls density (up to
256 clumps). On terrain, grass covers the full top surface and follows its
height and slope; Spacing controls density up to 16384 clumps, so large terrains
may be sparse. Desktop Vulkan places and animates terrain grass on the GPU in
one instanced draw, with longer blades curving more. Model and flat-field grass
still use CPU placement and X scripts and sway as straight cards. The grass
follows object transforms, but not model vertex
animation or deformations. Without a model or terrain, it creates a flat
field. It appears when Play starts and uses the Circuit's packaged shader and
X scripts without replacing the object's own script. Disabling or uninstalling
the Circuit hides the component and stops it on the next play session, while
preserving its scene data.

For a lake, add **Circuits → Water** to an object and position it at the
waterline. Width and Depth set the rectangular surface size; the object's
transform also scales and rotates it. Wave height, Wave speed and Opacity are
editable. On desktop Vulkan, the surface appears in Play with GPU-generated
waves, translucent turquoise color and sun glints. Compatible adjacent water
surfaces are instanced. Broad swells animate the surface, with soft sun glints.
The Shore length, Shore strength and Shore color controls adjust animated
shallow water and foam against visible opaque terrain and meshes. Shore length
is a depth-based fade distance, not a physical wave simulation; transparent
objects do not create shorelines. Reflections are an approximation, not reflections of
the scene; refraction, underwater caustics and water physics
are not implemented. Web rendering is not supported yet.

The Circuit contains an early Diagram-like shader graph editor. Run it from a
source checkout with:

```
cargo run -p kit_shaders_editor --bin kit-shaders-editor
```

Add Color, Float, Add, and Multiply nodes; drag or click output and input pins
to connect them. Move nodes by their titles, select a node to edit it or set it
as the output, and use the mouse wheel and middle drag to zoom and pan. The
editor can save and reopen graphs, undo and redo changes, compile, inspect the
generated WGSL, and export the last successfully compiled SPIR-V. The Code tab
can open, edit, save, and compile WGSL source; **Graph to Code** copies a valid
graph's generated source into that tab without replacing unsaved source.
The editor uses KIT's theme, including the active light or dark setting when
launched from KIT.

The graph has a live GPU-rendered, flat fragment preview. Code mode previews
the last compiled WGSL fragment when it has an `fs_main` entry point returning
`@location(0) vec4<f32>`, with an optional `@location(2) vec2<f32>` mesh UV
input and no resource bindings. This is not a
mesh, lighting, texture, or material preview.

In Code mode, sign in to Rex in the main KIT editor, then connect and describe
a shader. Project files are not sent. Rex's WGSL must pass the same
compiler validation and is applied only when you choose to use it; unsaved
source is not replaced.

## Graph compiler

`kit_shaders_compiler` compiles a version 1 JSON graph to a WGSL fragment
shader and SPIR-V, without a GPU or network connection. Nodes have unique
numeric IDs. The output must be a color node or a color-valued expression.
The current operations are `float`, `color`, `add`, and `multiply`; arithmetic
inputs must have the same type.

```json
{
  "version": 1,
  "nodes": [
    { "id": 1, "operation": { "kind": "color", "value": [0.2, 0.6, 0.3, 1.0] }, "pos": [100.0, 80.0] }
  ],
  "output": 1
}
```

Compilation validates every node, including disconnected nodes, and emits
only the output's dependencies. Generated source and node-to-line mappings
are returned with the binary.

To use a compiled graph on a desktop model, export the SPIR-V into the project,
select the model in KIT, and enter its project-relative `.spv` path in the
Model inspector's Shader field. Desktop Vulkan validates the asset and uses
it as an unlit fragment shader without requiring the Circuit at runtime.
Invalid or missing assets fall back to the built-in material. These shaders
currently support only mesh UV input, with no texture bindings, lighting, or material parameters;
the model's color and texture are not applied. The web player does not yet
execute custom material shaders.

For offline compilation from a source checkout, run
`cargo run -p kit_shaders_compiler --bin kit-shaders -- compile-graph graph.json output.spv`.
Use `compile-source` instead of `compile-graph` for WGSL source.

See `examples/grass` for a UV-based cutout shader and X-scripted wind.
The host currently opens a separate native editor window rather than an
embedded KIT workspace. Shader stages beyond fragment graphs, material
parameters, scene/material previews, and desktop GPU
compatibility are not implemented or validated yet.
