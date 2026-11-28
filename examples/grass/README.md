# Grass example

Open `examples/grass` in the local KIT editor and press Play. `GrassField.kx`
instantiates crossed-card clumps; `GrassWind.kx` sways each clump from its
base. Edit the field's properties in the inspector, and change the wind
defaults in `GrassWind.kx` or inspect a clump while playing.

The cards use `shaders/grass.spv`, compiled from `shaders/grass.wgsl` with the
Shaders Circuit. Open the WGSL in its Code tab, then compile and export SPIR-V
to the same path after editing it. From a source checkout, alternatively run:

```
cargo run -p kit_shaders_compiler --bin kit-shaders -- compile-source examples/grass/shaders/grass.wgsl examples/grass/shaders/grass.spv
```

This is a desktop Vulkan example: the shader uses mesh UVs and a cutout, and
the X script animates whole clumps, not individual vertices. It does not use
lighting, textures, instancing, or web custom shaders.
