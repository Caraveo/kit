# Changelog

## v0.1.5: Talent Store Circuit

- Added the installable Talent Store Circuit SDK and REX dashboard entry point.
- Kept Talent validation, licensing, protected storage and DRM in private `kit-ai`.

## v0.1.4: Hook Manager, Steam, a refined interface and Driftstone

- Synchronized the Kit engine and all seven official Circuits at version 0.1.4; the Hook Manager Circuit (`kit.hook-manager`) joins the synchronized set.
- Every object has an Enabled box (on by default) and every component a Disabled box (off by default) in the inspector, with right-click Enable/Disable in the hierarchy and on component titles. Both are saved with scenes (only when switched off, so existing scenes are unchanged), covered by undo, and honored by every system: rendering and picking, lights, cameras, audio, paths, post volumes, diagrams, scripts, colliders and physics, particles, fog, rigs, shadows, interfaces and Circuit components.
- Hook Manager foundation: platform Hooks moved to `hook/<platform>`; the Hook SDK parses `hook.toml` directly and defines config schemas (forms Kit draws natively) and a staged export protocol with readiness checks; Hook packages are verified (checksum and Hook-specific signatures, required for exporters) and installed atomically per user; `kit-circuit` gains `hook-pack`, `hook-verify`, `hook-install` and `hook-uninstall`; the Export wizard reloads installed Hooks and only runs external exporters in projects that enable the Hook Manager.
- Added the `kit_voxel` module and two examples: Driftstone (a block-building survival sandbox in an asteroid field) and Kit Showcase.
- MCP is now only a Circuit: Kit's packages no longer include `kit-mcp`, and the editor runs the server only from a project's installed, enabled MCP Circuit, without errors when it isn't installed. The MCP check no longer reads the disk every frame.
- Removed the Open example feature; Kit's packages no longer bundle the example project.
- Fixed water sampling an unwritten ray-traced reflection image, which could drop its green channel (and made the shoreline render test fail).
- Steam Hook (`hook/steam`), Kit's first installable platform Hook: a Steam export window with settings drawn from the Hook, readiness checks (App ID, depots, branch rules, SteamCMD sign-in, store artwork against Valve's published sizes, and everything that must be finished in Steamworks), SteamPipe build scripts, preview builds that upload nothing, and authorized uploads through your own SteamCMD that report success only with Steam's build ID. Kit never sees your Steam password.
- Hook Manager: Project → Hook Manager is the one place to install, update and remove platform Hooks; the Circuit has no settings. The Circuit API serves Hooks under `/hook` (catalog, releases, settings schemas and validation, downloads, and mirrored export jobs), and Hooks are released from `hook/<id>/v*` tags.
- Refined light and dark themes: Inter for the interface and JetBrains Mono for code (bundled, SIL OFL), new neutral palettes with the purple accent checked for contrast, a shared spacing and radius scale, 28–36 px controls, lighter shadows and no artificial letter spacing.
- Shaders: the Circuit now ships its native shader graph editor for Windows, macOS and Linux, signed; the Shaders button appears only when the installed Circuit includes it, and opens it after you agree to run its native code. Circuit releases build native code for every platform, and `kit-circuit install` can install local native builds.
- Circuits and Hooks are now signed by Kit's publisher key.
- Project Check foundation (`kit_preflight`): projects that declare required Kit versions or Circuits are checked before they open; projects without requirements open as before.
- Localization foundation (`kit_localization`): translation catalogs with stable message IDs for the editor and games.

## v0.1.3: Volumetric shadows and release fixes

- Synchronized the Kit engine and all six official Circuits at version 0.1.3.
- Fixed the Kit release pipeline: Shaders Circuit test fixtures now follow the manifest version, so engine releases publish again.

- Added the `kit_shadow` module: geometric stencil shadow volumes rendered with Z-fail (Carmack's reverse) and Z-pass where equivalent, for directional, point and spot lights, without ray-tracing hardware.
- GPU compute silhouette extraction from cached mesh adjacency; exact GPU-side allocation; cached static volumes; frustum, light-range, distance and size culling; light scissors; budgets; two-sided extrusion for open meshes; safe handling of non-manifold, degenerate and invalid geometry.
- Shadow technique per light (Scene default, Disabled, Shadow Mapping, Volumetric, Ray-Traced) and per scene (Shadow Settings component); existing scenes keep their classic per-light behavior.
- Per-object Cast/Receive and 16 shadow layers; optional soft shadows by area-light sampling; debug views for volumes, silhouettes, facing, extrusion, stencil coverage, bounds and light influence; statistics in the editor footer.
- Script API: `Light.ShadowTechnique`, `SetShadowTechnique`, `ShadowIntensity`, `SoftShadows`, `CastShadows`.
- New example `examples/shadow-volumes` and benchmark `cargo run --release -p kit_render --example shadow_bench`.

## v0.1.2: Synchronized Kit and Circuit release

- Synchronized the Kit engine and all six official Circuits at version 0.1.2.
- Updated the Circuit registry release metadata and public website links.
- Refreshed the Hello example lockfile and installed Circuit packages.

## v0.1.1: Circuit reliability and documentation

- Repaired the example project's six installed Circuits and removed a stale session-local shader source.
- Updated the README with the Modules, Circuits, Hooks, x scripting, Diagrams, MCP, and platform architecture.

## v0.1.0: Windows build and launcher fixes

- Fixed Windows DirectX 12 dependency resolution by aligning `gpu-allocator` with the Windows 0.62 bindings used by `wgpu`.
- Made launcher release activation compile on Windows by using platform-specific directory links.

## v0.0.8: Sky, Radiance, and AI automation

### Sky Circuit

- Added the official `kit_sky` Circuit with procedural, gradient, and space sky modes.
- Added time-of-day progression, procedural stars, configurable sun controls, presets, and perspective/orthographic-safe fullscreen rendering.
- Sky remains optional and is loaded only when the project enables the Circuit.

### Radiance water rendering

- Added the optional `kit_radiance` native module for Vulkan ray-traced water reflections.
- Added acceleration-structure provisioning, ray-generation/miss/closest-hit shaders, light ray controls, capability detection, and a safe raster fallback.

### KIT MCP Automation API

- Added the official `kit.mcp` Circuit and local framed JSON-RPC STDIO server.
- Added project, scene, entity, component, asset, script, Circuit, validation, checkpoint, and capability tools.
- Added machine-readable x scripting and Diagram guidance through `script.get_api`, `guide.getting_started`, and `kit://engine/scripting`.
- Added local and registry Circuit installation tools with project-bound path validation.
- Added conditional MCP settings to Project Settings when `kit.mcp` is installed.

### Reliability and editor

- Added per-system panic reporting to the editor Console and safe Play-mode recovery.
- Added stricter optional-Circuit loading and retained native scene data for unknown Circuit components.

## v0.0.7: Water, GPU grass, and stitched terrain

### Shaders Circuit

- **Water** creates animated, translucent surfaces for lakes and other bodies of water. Adjust wave height and speed, opacity, and the color, length, and strength of shoreline foam where water meets opaque terrain and meshes. Water rendering is available on desktop Vulkan.
- **Grass** can cover terrain, models, and empty objects. On desktop Vulkan, terrain grass is placed and animated on the GPU. Longer blades bend more in the wind. Model and field grass use x scripts. Open the [Grass example](https://github.com/Caraveo/kit/tree/v0.0.7/examples/grass) to try it.
- The early visual shader editor includes a GPU preview and desktop Vulkan material shaders.

### Terrain and rendering

- **Add Stitched Terrain** from the Scene View context menu. Snap a new tile to a free edge and sculpt across the shared boundary.
- Vulkan batches compatible draws with instancing, including compatible water surfaces. Transparent draws retain their order.

### Editor and publishing

- Open scripts in asset previews, inspect Fabs in 3D, and filter project search by result type.
- New cameras start at the current editor view. Detached editor popup windows improve access to tools.
- The Publish Circuit supports desktop platforms and expanded Kit Store listing details.

## v0.0.6: Cinematics, Particles, Fog and a much bigger x

### Cinematics (new, as a Circuit)
- **Project → Circuit Manager → Cinematics**. Put a **Cinematic** on an Empty and a **Cinematic Shot** on each camera inside it. The shots play in Hierarchy order.
- Shots **cut** or **blend**. A blend glides position, direction and zoom from exactly what was on screen, even from the game's own camera.
- **Camera moves are drawn in Canvas:** a shot camera follows its sketched path during its shot. Shots can also look at an object, zoom, shake and show a caption.
- Letterbox bars, fades in and out, a skip key and looping, then the game's camera comes back.
- Start one on load, with `Cinematic.Play("Intro")` from x, or from a diagram (`PlayCinematic`). Diagrams hear `CinematicStarted` and `CinematicFinished`.
- **🎬 Cinematic menu** at the right of the Game View / Scene View / Preview row: play, skip or stop, make a new cinematic, and add a shot from the current Scene View.

### Particles (new)
- **+ Add component → Particle Emitter:** continuous streams and bursts, with direction, spread, speed, gravity, size, color and an optional texture. Particles fade out over their life.
- Camera-facing, so they work with 3D and 2D cameras, on desktop and the web. Without a texture, each particle is a soft round dot.
- Emitters **preview live in the editor**. In Play they start fresh, follow game time (pausing freezes them) and are capped at 1,024 per emitter and 16,384 in all.

### Fog (new)
- Add a **Fog Emitter** to create drifting clouds. Try the **Kit Fog** and **Volumetric Fog** example projects.

### x scripting
- **Spawning:** `INVOKE` (inside this object) and `INSTANTIATE` (top level) create shapes, models, Fabs or copies.
- **Features:** `GetFeature`, `AddFeature`, `RemoveFeature`, `HasFeature`, `BeActive` / `IsActive` and `.Enabled` work on any object's scripts and engine parts. Scripts call each other's methods and fields.
- **Lifecycle:** every `Init` runs before any `Update`. New: `FixedUpdate`, `LateUpdate`, `OnClick`, and `OnCollision(other, hit)` with point, normal and strength.
- **Time:** `Time.After`, `Time.Every` and `Time.Cancel`, plus coroutines with `Time.Start` and `WAIT`.
- **Math:** a `Rotation` module (`Blend`, `LookToward`, `TurnToward`, `AroundAxis`…), `Math.Blend` / `MoveToward` / `Smooth` / `Remap` / `Noise` / `Seed`, and `Transform.ToWorld` / `ToLocal`.
- **Physics:** `FindNear`, `SweepSphere`, collision layers, and switching body kind and mass.
- **Also:** animation control (`Model.Play`), cameras (`ScreenToRay`, `MakeActive`), mouse lock, rebindable input actions, touch, tags, `Save`, `Debug` lines, and changing the on-screen interface (`Interface.SetText`, `Show`, `Hide`).
- **Diagrams and scripts talk both ways:** a **Run Script** node runs a script function and gets its result, and `Diagram.Emit` sends events to diagrams.

### Fabs (new)
- Right-click an object → **Save as Fab**. Place it from **Assets → Fabs**, or spawn it with `INSTANTIATE("Name")`.

### Editor
- Selecting in the Hierarchy frames the object while playing in Scene View.
- Recent projects show the project's name; hover for the path.
- Tags in the Inspector.

### Hello Kit
- **Crystal Run** (Assets → Scenes → demo): a Cinematics intro, then free flight through a procedural asteroid field, collecting crystals against the clock.

## v0.0.5: Super Multiplayer and Circuits

The easiest multiplayer in game development: install it, tick **Realtime Sync** on your player, and press Play. No game server to write or run.

### Super Multiplayer (new, as a Circuit)
- **Project → Circuit Manager → Multiplayer → Install**, then **Project → Multiplayer…** for your environment and world.
- **+ Add component → Circuits → Realtime Sync** on anything players should share. **One per player** for player characters: each game controls its own and sees everyone else's copy. Shared objects (a ball, a door) belong to whoever got there first, and the next player takes over when they leave.
- **👥 +1 player** next to Play opens another game window that joins the same world.
- **Worlds and rooms:** each scene is a room, a full room opens a new instance automatically (up to 300 players per room by default), and parties stay together.
- **Fast and small:** a moving player is about 22 bytes; nearby players stream at full rate and distant ones less often; in crowds each player sees the closest 64. Rendering, terrain and physics shapes stay local. Physics is best effort: everyone else follows the owner.
- **Seed + diff worlds:** a world seed plus a world hash that changes with each modification. Latecomers rebuild the world locally and fetch only what changed.
- **Shared state** with revisions, presence, and reconnects that keep your objects. Players don't need accounts.
- **Your Kit account → Circuits → Multiplayer:** projects, backend keys, live scopes and state, worlds, usage, diagnostics, settings, billing, and deleting a project.
- **Plans** measured in Sync Time (player time, data and busy rooms): Starter $5, Indie $19, Studio $99, Enterprise by contact. See [pricing](https://login.kitgameengine.win/pricing#multiplayer).

### Circuits (new)
- Installable extensions that connect a project to services: **Project → Circuit Manager** with Available, Installed and Updates tabs, release history, and install, update, downgrade, disable and uninstall.
- Every download is checked before it's unpacked, a failed install changes nothing, and installs never touch your scenes or scripts. `circuits.lock` pins exact versions.
- Circuits can add components and their own Project menu item. Anyone can make one: see `circuit/README.md`.

### Editor
- **Scene View**, between Game View and Preview: the editor's free camera, selection and gizmos, also while the game runs. Play switches to Game View and Stop returns to Scene View.
- **Preview:** look at images, models, sounds, videos and text in the center view without changing the scene.

### Engine
- **`Scene.Load("scenes/level2")`**, `Scene.LoadAdditive`, `Scene.Unload` and `Scene.Current` switch scenes while the game runs. A scene that's missing or broken leaves the current one running.

### Downloads

| Platform | File |
|---|---|
| Mac (Apple Silicon and Intel) | Coming soon: the Mac builds are being signed. Until then, use [v0.0.4 for Mac](https://github.com/caraveo/kit/releases/tag/v0.0.4). |
| Windows 10/11 (x64) | `kit-0.0.5-windows-x86_64.zip` |
| Windows 11 (ARM64) | `kit-0.0.5-windows-arm64.zip` |
| Ubuntu / Debian (x64) | `kit_0.0.5_amd64.deb` |
| Ubuntu / Debian (ARM64) | `kit_0.0.5_arm64.deb` |
| Linux (x64, any distribution) | `kit-0.0.5-linux-x86_64.tar.gz` |
| Linux (ARM64, any distribution) | `kit-0.0.5-linux-aarch64.tar.gz` |

## v0.0.4: Rex and Rigg

Two big additions: **Rex**, an AI companion inside the editor, and **Rigg**, which lets you pose and animate characters with simple shapes, no bones.

![Rigg's weight view: a character's rig volumes shown inside the model, colored by influence](https://raw.githubusercontent.com/caraveo/kit/v0.0.4/docs/releases/v0.0.4-rigg-weights.webp)

### Rex, your AI companion (new)
Press **8** (or **Rex** in the viewport bar). Sign in once with a code shown in the editor; a free Kit account comes with monthly credits.
- **Fetch** writes x gameplay scripts. Kit checks each one with its own parser, and **Add to (object)** saves it and attaches it to the selected object in one click.
- **Dig** builds **Diagrams** (Kit's visual blueprints for game logic). They're validated before use and shown as a summary card; **Use on (object)** attaches the Diagram and opens it in the Diagram view.
- **Sniff** explains errors and helps track down bugs. Errors in the console get an **Ask Rex** button.
- Also: **Buddy** (questions), **Zoomies** (game ideas), **Sit & Learn** (step-by-step lessons).
- **Share scene** gives Rex a summary of your scene, the selected object's script and recent errors, so answers fit your game.

### Rigg: character rigs without bones (new)
![Rig mode with the Animation timeline: volumes inside a character and keys for a Wave clip](https://raw.githubusercontent.com/caraveo/kit/v0.0.4/docs/releases/v0.0.4-rigg-animation.webp)
- Select a model and press **9** for **Rig mode**. **Humanoid preset** adds about 30 volumes (spheres for joints, capsules for limbs, a box for the chest) fitted to the model.
- **Fit** places volumes without bending the mesh; **Pose** bends the mesh with them. **Weights** colors the mesh by influence. **Mirror L↔R** copies a side.
- **Rig Volume** settings: shape, radius/length/size, influence and falloff. **Preserve volume** keeps limbs from thinning in bends and twists.
- **Poses**: save and apply named poses; **Reset pose** returns to rest.
- **Animation timeline**: clips (Idle, Walk…), keys, auto-key, scrubbing and preview. **Play on start** plays a clip in the game.
- Rigs are saved in the scene and work in every export, including web. Animated models keep their true rest pose when imported, so they can be rigged too.

### Editor
- **Diagrams:** clicking a Diagram in Assets opens it in the Diagram view.
- **Assets:** rename with right-click → **Rename…** or **F2**; scenes, Diagrams and scripts that use the file are updated automatically. The list shows file names only.
- **Views:** Project → View shows or hides each panel, and Default restores the layout. **Rebindable controls** in Project Settings. A **New Project wizard** with six templates.
- **Viewport:** drag to pan, right-drag (or Shift-drag) to orbit; W/S zoom and A/D pan; keys 1–9 toggle the viewport bar and modes.
- Console starts collapsed with a badge for new errors; the inspector scroll bar no longer covers buttons.

### Fixes
- **Mac (Intel):** the v0.0.3 Intel package bundled an Apple Silicon-only MoltenVK, so Kit couldn't start on Intel Macs. Both Mac packages now include Khronos's universal MoltenVK.
- Inspecting a rig volume no longer rounds its values and marks the scene as edited.
- A spinning rigged model no longer re-deforms its mesh every frame.
- Audio tests no longer fail randomly when run in parallel.

### Known limitations
- Scripts and Diagrams can't start or switch rig clips yet; only **Play on start** plays one.
- Rig deformation runs on the CPU; on the web, a character whose pose is changing re-sends its mesh each frame (fine for typical characters, heavy for very dense meshes).
- Rex needs an internet connection and a Kit account.
- The Mac apps aren't notarized: open them the first time with right-click → **Open**.

### Downloads
| System | File |
|---|---|
| Mac (Apple Silicon) | `kit-0.0.4-macos-arm64.dmg` |
| Mac (Intel) | `kit-0.0.4-macos-x86_64.dmg` |
| Windows 10/11 (x64) | `kit-0.0.4-windows-x86_64.zip` |
| Windows 11 (ARM64) | `kit-0.0.4-windows-arm64.zip` |
| Ubuntu / Debian (x64) | `kit_0.0.4_amd64.deb` |
| Ubuntu / Debian (ARM64) | `kit_0.0.4_arm64.deb` |
| Linux (x64, any distribution) | `kit-0.0.4-linux-x86_64.tar.gz` |
| Linux (ARM64, any distribution) | `kit-0.0.4-linux-aarch64.tar.gz` |

Every package includes the editor, the game players for Linux, Windows, Mac and the web, and the Hello Kit example.

## v0.0.3 — Kit logo and editor polish

- Updated the Kit app icon on Ubuntu, macOS, and Windows. The new artwork also appears in the editor header and dock, the welcome screen, and web export loading screens.
- Editor views have clean headers without close buttons.
- Website download buttons open the latest Kit release.

![Kit v0.0.3 editor showing the updated logo and view headers](https://raw.githubusercontent.com/caraveo/kit/v0.0.3/docs/releases/v0.0.3.png)

## v0.0.2: Diagrams and Effects

### Major features
- **Diagrams (visual logic):**
  - Blueprint-style graphs that run directly on the engine, with no code generated.
  - Press **7** for the Diagram view: add nodes from a searchable picker, drag wires between typed pins, select a wire and press Del to remove it, set values inline, and undo or redo.
  - **Nodes:**
    - Events: On Start, On Interact, On Trigger Enter/Exit, On Timer, custom events.
    - Objects: position, rotation, scale, Move Over Time, visibility.
    - Appearance and physics: tint, gravity scale, scene gravity, impulse, velocity.
    - Data and logic: datasets, constants, variables, Compare, Branch, Sequence, Delay, math, logic, conversions.
    - Integration: sounds, events, script fields.
  - **Checks:** each problem is flagged on its node and pin before running.
  - **Runtime:** deterministic frame order, a per-frame node budget against runaway loops, and live highlighting and pin values while playing.
  - Runs in the editor, the desktop player and the web player (`kit_diagram`).
- **Game Data:** datasets with typed fields and rows, plus constants, saved in `game.kdata` and referenced by stable IDs (`kit_gamedata`).
- **Effects (post-processing volumes):**
  - Box or sphere volumes with bloom, color grading, exposure, fog, depth of field, vignette, sharpening and more.
  - Each volume affects the camera inside it or the objects inside it. Overlapping volumes blend by priority and soft edges.
  - Identical on Vulkan and WebGPU, with a Volumes preview (**6**) and the `examples/volumes` project (`kit_post`).
- **Protected exports:**
  - Standard, Signed, or Signed + Encrypted.
  - Uses Ed25519 signatures and XChaCha20-Poly1305 encryption, and a pinned publisher key in each player.
  - A changed or re-signed game refuses to start (`kit_export_security`).

### x scripting
- Fields are private by default. `PUBLIC` shows a field in the inspector (read-only) and `EDIT` makes it editable per object; edited values are saved in the scene and applied before `Init`.
- Diagrams read `PUBLIC` fields and set `EDIT` fields.

### Editor
- **Shortcuts:**
  - <kbd>1</kbd>–<kbd>7</kbd> toggle the viewport bar: wireframe, lighting, grid, colliders, canvas, volumes, diagram.
  - <kbd>W</kbd>/<kbd>S</kbd> zoom, and <kbd>A</kbd>/<kbd>D</kbd> pan (<kbd>Q</kbd>/<kbd>E</kbd> down/up, <kbd>Shift</kbd> faster).
- **Import files…** and drag-and-drop for every kind of file Kit uses: sounds, sprites, 3D models, scripts, scenes and diagrams. Sprites and sounds dropped on the viewport become objects.
- **Export:**
  - Exports go to `~/KitBuilds/<project>/<platform>` by default.
  - Exports are written atomically.
  - A stale player is detected and rebuilt.
- **Inspector and console:**
  - The console starts collapsed, with a badge for new errors.
  - The inspector scroll bar appears after a short delay and no longer covers buttons.
- New app icon.

### Bug fixes
- The asset list no longer shows copies from exported games inside the project (Scenes showed 6 instead of 2).
- Long model names no longer overflow the inspector and object list.
- Fixed hierarchy drag-to-reparent, which could swallow other drags.
- Light mode now uses a light viewport background and no longer shows a stray dark line between panels.
- Exports no longer include the export folder itself.
- Mac exports made on Linux now include MoltenVK.


## v0.0.1 — first release

The first public build of Kit: a modular 2D/3D game engine in Rust with a
Vulkan renderer, an editor, and the **x** scripting language.

### Engine modules
- **kit_ecs**: generational entities, sparse-set component storage, resources, tuple queries.
- **kit_core**: `App`, the `Module` trait, ordered stages, play/edit run modes, time, console.
- **kit_scene**: scene graph with transforms, parent/child hierarchy and transform propagation.
- **kit_input**: keyboard and mouse state with pressed/released edges and axes.
- **kit_resource**: `kit.project` files, resource paths, text and image loading.
- **kit_gamesys**: Camera (perspective or 2D orthographic), Model (built-in meshes), Sprite, Light and Script components, plus `.kscene` scene files.
- **kit_graphics**: Vulkan 1.3 (dynamic rendering), swapchain, GPU memory, and WGSL shaders compiled at runtime.
- **kit_render**: lit 3D models, alpha-blended 2D sprites, 4× MSAA, textures with hot reload, the editor grid and gradient backdrop, and picking.
- **kit_x**: the x language, with a lexer, parser and interpreter. It supports classes, `RIDE` inheritance, methods, strict types, `GRAB`/`LOOP`/`IF`, multiple returns, `TAKE` for modules and other files, and a built-in `Math` module.
- **kit_script**: x scripts on entities with `Init`/`Update`/`Final` and collision hooks, script hot reload, and the `Transform`, `Input`, `Time`, `Entity`, `Scene`, `Sprite`, `Model`, `Physics`, `Path`, `Terrain`, `Audio` and `Log` modules.
- **kit_audio**: Audio Source components and script sounds (WAV, MP3, Ogg Vorbis, FLAC, AAC). 3D sounds fade with distance (Natural, Linear or Smooth falloff) and pan left/right. On Linux it uses the system's sound with no extra packages.
- **kit_collider**: collision shapes (box, sphere, capsule, cylinder), contact and trigger events, ray casts. Built on Rapier.
- **kit_physics**: rigid bodies (dynamic, kinematic, static), gravity, mass, damping, forces and impulses, 2D plane lock, CCD.
- **kit_path**: follows paths sketched in Canvas mode, best effort, respecting colliders and physics.
- **Terrain** (in kit_gamesys/kit_render/kit_collider): height grids with generation, sculpting, slope/height coloring and heightfield colliders.
- **kit_engine**: the windowed runtime.
- **Imported 3D models**: OBJ, glTF/GLB, FBX, USDZ and STL (converted with Blender), with materials, textures and animation clips.

### Tools
- **kit-editor**: terrain sculpting, camera/light gizmos with a live camera preview, glide-to-frame on hierarchy select, Canvas mode for sketching movement paths, collider outlines, Collider/Rigid Body/Path inspectors, hierarchy with drag-and-drop reparenting, inspector, Vulkan viewport (orbit, pan, zoom, 2D/3D, wireframe, lighting, grid), click to select, undo/redo, play mode with live script fields, console, x code editor with syntax highlighting, asset list, new/open project, and an export command that writes a runnable game folder.
- **kit-editor**, newer features: move arrows and rotation rings, sound drag-and-drop (Assets → Sounds), 3D model import, light and dark themes, and the **Export wizard**.
- **Export wizard and Hooks**: each platform is a hook (`hooks/<platform>`). Kit exports Linux, Windows, Mac and **Web** builds. The web build runs in the browser on WebGPU, with the same engine, shaders and mixer as desktop. Licensed platforms (Switch, PlayStation, Xbox, Steam) show **Request access**, and installed hooks can add exporters.
- **kit-player**: runs a project or an exported game. Every Kit package includes the Linux, Windows, Mac and web players, so any editor can export for any of them.
- An example project, **Hello Kit**.

### Downloads
| System | File |
|---|---|
| Mac (Apple Silicon) | `kit-0.0.1-macos-arm64.dmg` |
| Mac (Intel) | `kit-0.0.1-macos-x86_64.dmg` |
| Windows 10/11 (x64) | `kit-0.0.1-windows-x86_64.zip` |
| Ubuntu / Debian (x64) | `kit_0.0.1_amd64.deb` (`sudo apt install ./kit_0.0.1_amd64.deb`) |
| Linux (x64, any distribution) | `kit-0.0.1-linux-x86_64.tar.gz` |

Kit needs a GPU with Vulkan 1.3 (on Macs, MoltenVK is included). The Mac apps aren't notarized, so open them the first time with right-click → **Open**.
