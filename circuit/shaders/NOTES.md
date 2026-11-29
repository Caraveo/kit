# Shaders 0.1.5

- Repackaged for the Kit 0.1.5 release.
- Ships the native shader graph editor for Windows, macOS and Linux, signed
  by Kit. The Shaders button appears when it's installed and opens it after
  you agree to run its native code.
- Water and grass on disabled objects, or switched off with the inspector's
  Disabled box, are removed until switched back on.
- Fixed water sampling an unwritten reflection image (it could lose its green
  tint on some GPUs).

This platform-independent release contains the Water and Grass components,
their assets, scripts, and shader compiler resources. The optional native graph
editor is not included until signed platform libraries are available.
