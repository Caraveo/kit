# Sky Circuit

Add the **Sky** component to an object and enable `kit_sky` in the project.
The component is serialized as ordinary Circuit `ExtraData`, so projects
continue to load and save when the Circuit is removed or disabled.

Rendering is a depth-safe fullscreen background and does not replace the
renderer or camera projection. Unsupported backends simply retain the normal
clear color.
