# Tidal Beacon

A coastal shader showcase for desktop Kit. Open this folder in the editor and
press Play, or run this from the repository root:

```sh
cargo run --locked -p kit-player -- examples/tidal-beacon
```

A looping, four-shot flythrough starts automatically. Press Escape to skip it
and return to the overlook camera.

- **Grass** covers the sculpted island and bends in the wind.
- **Water** has animated waves and foam along the shoreline.
- **Custom material** wraps the beacon lens in amber Fresnel rings. Its editable
  source and compiled desktop material are in `shaders/`.
- **Sky and lighting** frame the island with a procedural sky, warm directional
  light, and a global color-grading and bloom volume.
- **Cinematics** blends the overlook, shoreline, lantern gallery, and ocean
  reveal cameras.

The project bundles the Circuit manifests and the grass runtime assets. Use a
desktop Vulkan build for the full effect.
