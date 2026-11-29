# KIT ENGINE — KIT Intelligence & Universal MCP Integration

**Repository:** https://github.com/caraveo/kit  
**Product:** KIT Intelligence  
**Protocol:** Model Context Protocol (MCP)  
**Distribution:** the MCP Circuit (`kit.mcp`), installed per project  
**Engine Interface:** KIT Automation API  
**Execution Interface:** KIT CLI

## 1. Primary Objective

Transform KIT into an AI-native game engine that allows external artificial intelligence agents to create, modify, inspect, test, debug, optimize, and export complete video games.

Developers must be able to use their preferred AI development environment, including:

- OpenAI Codex
- GitHub Copilot
- Claude Code
- Gemini CLI
- Grok through compatible clients or adapters
- OpenCode
- Cursor
- Other MCP-compatible agents
- Future AI development platforms

Implement a standardized, model-independent interface.

KIT must not require developers to use a specific AI provider, model, subscription, or inference service.

The developer brings their own intelligence. KIT provides the capabilities.

KIT Intelligence is delivered as the **MCP Circuit** (`kit.mcp`): an optional Circuit that developers install per project through the Circuit Manager. Kit itself does not ship, build or start an MCP server. The engine-level piece is the KIT Automation API, which the editor and CLI share and which the MCP Circuit's server calls.

### MCP is a Circuit

- Kit's packages never include `kit-mcp`. The server program is the MCP Circuit's own signed native entry for each platform, downloaded with a Kit (REX) sign-in like every Circuit.
- The editor runs the server only when the open project has the MCP Circuit installed and enabled, and MCP is enabled in Project Settings. It verifies the Circuit's signed package before running it, exactly like other native Circuits.
- Without the Circuit (or with it disabled, or without a server for this computer), nothing runs and no MCP error is shown. MCP settings appear only once the Circuit is installed.
- Checking for the Circuit is cheap and event-driven (project, `circuits.lock` or settings changes), never a per-frame disk read or restart loop.
- Installing, updating, disabling or removing the MCP Circuit is non-destructive to the project, like every Circuit.

## 2. Mandatory Architectural Rules

Before implementing anything, inspect the entire existing KIT repository.

Understand:

- Engine architecture.
- Editor architecture.
- Rendering pipeline.
- Scene management.
- Entity component system.
- Asset management.
- Scripting system.
- Physics.
- Serialization.
- Circuit architecture.
- Build system.
- Project management.
- Runtime execution.
- Existing command-line functionality.

Preserve everything that currently works.

Do not replace the native engine.

Do not introduce Unity, Unreal Engine, Godot, or another external game engine.

Do not introduce proprietary AI dependencies.

Do not require an embedded LLM.

Do not require an external inference server.

Do not require cloud infrastructure.

Do not unnecessarily refactor unrelated functionality.

Build reusable infrastructure that follows KIT's existing programming languages, architecture, naming conventions, and design principles.

## 3. System Architecture

Implement the following logical layers:

```text
External AI Agents
        |
        v
KIT MCP Server  (MCP Circuit, installed per project)
        |
        v
KIT Automation API
        |
        +-- KIT Editor
        +-- KIT CLI
        +-- Scene Management
        +-- Entity Component System
        +-- Asset Management
        +-- Scripting
        +-- Physics
        +-- Rendering
        +-- Circuit Manager
        +-- Testing
        +-- Game Export
        |
        v
KIT Native Engine
```

The Automation API must be the shared execution foundation.

MCP, CLI, and editor operations should reuse the same underlying engine functionality.

Avoid implementing separate versions of scene manipulation, asset importing, component creation, or project management for each interface.

## 4. KIT MCP Server

Implement a standards-compliant Model Context Protocol server.

Use the current official MCP specification and an appropriate SDK compatible with KIT's architecture.

Support:

- MCP initialization.
- Protocol version negotiation.
- Capability negotiation.
- Tool discovery.
- Tool execution.
- Structured tool inputs.
- Structured tool outputs.
- Resources.
- Resource templates.
- Reusable prompts.
- Error reporting.
- Cancellation.
- Progress notifications.
- Tool availability updates.

Start with local STDIO transport.

Reserve stdout exclusively for MCP protocol messages. Send diagnostic logging to stderr or KIT's logging system.

Design the architecture to support authenticated Streamable HTTP transport in the future.

Do not expose a public network listener by default.

The MCP server must communicate with real KIT engine functionality.

Do not implement mock tools that only return simulated success messages.

## 5. KIT Automation API

Create a stable, versioned Automation API that exposes engine operations to external development tools.

The API must provide:

- Typed command registration.
- Input validation.
- Output schemas.
- Capability discovery.
- Permission validation.
- Project context.
- Scene context.
- Transaction management.
- Undo and redo.
- Error handling.
- Operation cancellation.
- Progress reporting.
- Asynchronous execution.
- Engine thread synchronization.

Use stable identifiers for projects, scenes, entities, components, assets, and operations.

Do not require agents to identify entities exclusively by display names.

All mutations must use existing engine APIs and respect engine ownership, synchronization, and resource lifetimes.

## 6. Project Management Tools

Expose MCP tools equivalent to:

- `project.create`
- `project.open`
- `project.inspect`
- `project.save`
- `project.validate`
- `project.get_settings`
- `project.set_settings`
- `project.get_structure`
- `project.get_dependencies`
- `project.get_capabilities`
- `project.create_checkpoint`
- `project.restore_checkpoint`

Agents must be able to create a game project from an empty directory or modify an existing project.

Expose the actual project structure, available features, installed Circuits, engine version, and supported platforms.

Never allow project operations to silently overwrite unrelated projects.

## 7. Scene Management Tools

Expose:

- `scene.create`
- `scene.open`
- `scene.list`
- `scene.save`
- `scene.inspect`
- `scene.duplicate`
- `scene.rename`
- `scene.validate`
- `scene.get_hierarchy`
- `scene.get_statistics`
- `scene.set_active`
- `scene.delete`

Agents must be able to understand and construct complete scenes.

Return structured scene hierarchies containing entity identifiers, parent-child relationships, components, transforms, and asset references.

Support incremental inspection and pagination for large scenes.

Do not require agents to load the entire game world into their context for every operation.

## 8. Entity and Component Tools

Expose:

- `entity.create`
- `entity.spawn`
- `entity.inspect`
- `entity.find`
- `entity.rename`
- `entity.duplicate`
- `entity.delete`
- `entity.set_parent`
- `entity.set_enabled`
- `entity.set_transform`
- `entity.get_bounds`
- `component.list_available`
- `component.describe`
- `component.add`
- `component.remove`
- `component.inspect`
- `component.get_properties`
- `component.set_property`
- `component.set_properties`
- `component.validate`

Agents must be able to discover all registered component types dynamically.

For each component, expose:

- Name.
- Description.
- Property names.
- Property types.
- Default values.
- Valid ranges.
- Enumerations.
- Required dependencies.
- Read-only properties.
- Serialization requirements.

Never require an AI agent to guess valid component names or properties.

Support batch operations for efficiently constructing large environments.

## 9. Asset Management Tools

Expose:

- `asset.list`
- `asset.search`
- `asset.inspect`
- `asset.import`
- `asset.reimport`
- `asset.rename`
- `asset.move`
- `asset.delete`
- `asset.validate`
- `asset.get_dependencies`
- `asset.get_preview`
- `asset.get_metadata`

Support all asset formats currently supported by KIT.

Expose relevant information for:

- 3D models.
- Meshes.
- Textures.
- Materials.
- Animations.
- Audio.
- Fonts.
- Shaders.
- Prefabs.
- Scenes.

Allow agents to import externally generated assets through the normal KIT asset pipeline.

Do not require a specific AI asset generation provider.

Respect project directory boundaries and asset ownership.

## 10. Material and Shader Tools

Expose:

- `material.create`
- `material.inspect`
- `material.assign`
- `material.set_property`
- `material.set_texture`
- `material.list`
- `shader.list`
- `shader.inspect`
- `shader.create`
- `shader.compile`
- `shader.validate`
- `shader.get_errors`

Allow agents to discover supported material properties and shader interfaces.

Support KIT's native Vulkan rendering architecture.

Return actionable shader compilation diagnostics.

Allow agents to modify materials, compile shaders, inspect rendered results, and correct visual problems.

Never silently substitute unsupported shader functionality.

## 11. Animation Tools

Expose supported animation functionality through tools equivalent to:

- `animation.list`
- `animation.inspect`
- `animation.create`
- `animation.assign`
- `animation.set_keyframe`
- `animation.remove_keyframe`
- `animation.set_transition`
- `animation.preview`
- `animation.validate`
- `skeleton.inspect`

Allow agents to inspect skeleton hierarchies, animation clips, animation states, transitions, and supported animation properties.

Expose actual engine capabilities.

Do not fabricate animation systems that KIT does not currently support.

## 12. Physics Tools

Expose:

- `physics.inspect`
- `physics.add_collider`
- `physics.add_rigidbody`
- `physics.set_properties`
- `physics.raycast`
- `physics.overlap_query`
- `physics.get_contacts`
- `physics.get_collisions`
- `physics.validate`
- `physics.capture_debug_view`

Agents must be able to identify:

- Missing colliders.
- Incorrect collision layers.
- Floating objects.
- Intersecting geometry.
- Invalid rigidbody configurations.
- Movement and collision problems.

Integrate with KIT's existing physics implementation.

## 13. Game Logic and Scripting

Expose:

- `script.list`
- `script.inspect`
- `script.create`
- `script.attach`
- `script.detach`
- `script.compile`
- `script.validate`
- `script.get_errors`
- `script.get_api`
- `script.get_events`

Provide machine-readable documentation for KIT's scripting API.

Expose:

- Lifecycle events.
- Input events.
- Collision events.
- Entity operations.
- Component access.
- Scene transitions.
- Animation interfaces.
- Audio interfaces.
- Runtime events.
- Installed Circuit interfaces.

Agents should be able to generate valid game logic using KIT's actual scripting capabilities.

Support compiler diagnostics containing file paths, line numbers, error descriptions, and relevant context.

Never invent unsupported scripting functions.

## 14. Circuit Integration

Integrate KIT MCP with the existing Circuit architecture.

Expose:

- `circuit.list`
- `circuit.search`
- `circuit.inspect`
- `circuit.install`
- `circuit.enable`
- `circuit.disable`
- `circuit.update`
- `circuit.remove`
- `circuit.get_dependencies`
- `circuit.get_capabilities`
- `circuit.get_tools`

Each installed Circuit should optionally register its own automation tools through a versioned registration interface.

For example, when the Sky Circuit is installed, agents should automatically discover tools equivalent to:

- `sky.set_type`
- `sky.apply_preset`
- `sky.set_time`
- `sky.set_cloud_coverage`
- `sky.set_weather`
- `sky.set_sun_direction`
- `sky.inspect`

The MCP server must dynamically discover registered Circuit tools.

Do not hardcode every Circuit into the MCP server.

When a Circuit is installed, enabled, disabled, or removed, update tool availability and notify compatible MCP clients.

Validate Circuit tool schemas and permissions.

Prevent tool naming collisions.

Do not execute tools belonging to inactive or incompatible Circuits.

Do not redesign the existing Circuit architecture unnecessarily.

## 15. Visual Intelligence — Critical Requirement

AI agents must be able to see the games they create.

Implement visual inspection tools:

- `viewport.capture`
- `viewport.capture_camera`
- `viewport.get_camera`
- `viewport.set_camera`
- `viewport.focus_entity`
- `viewport.set_render_mode`
- `viewport.capture_depth`
- `viewport.capture_normals`
- `viewport.capture_wireframe`
- `viewport.capture_collision_debug`

Support configurable screenshot resolution.

Return actual rendered images using MCP-compatible image content.

Where appropriate, also support saving screenshots to a project-scoped output directory.

Allow agents to inspect:

- Entire scenes.
- Individual entities.
- Materials.
- Character models.
- Animation poses.
- Lighting.
- Shadows.
- Terrain.
- Sky.
- Water.
- User interfaces.
- Collision geometry.

The agent should be able to capture a scene, analyze its appearance using its own vision capabilities, modify the scene, and capture the updated result.

Do not implement an embedded vision model.

The external AI agent provides visual reasoning.

## 16. Gameplay Testing and Control

Implement controlled runtime interaction.

Expose:

- `runtime.start`
- `runtime.stop`
- `runtime.pause`
- `runtime.resume`
- `runtime.step`
- `runtime.get_state`
- `runtime.get_logs`
- `runtime.get_errors`
- `runtime.get_statistics`
- `runtime.capture_frame`
- `runtime.reset`

Expose simulated gameplay input:

- `input.press`
- `input.release`
- `input.move_mouse`
- `input.set_axis`
- `input.execute_sequence`

Support:

- Keyboard input.
- Mouse input.
- Gamepad input.
- Configurable input sequences.
- Frame-based execution.
- Time-based execution.

Input simulation must target the KIT game runtime, not the developer's operating system.

Allow agents to test movement, jumping, combat, interactions, inventory, menus, scene transitions, and other implemented gameplay systems.

Support deterministic test execution where the engine permits it.

Keep editor state separate from runtime state.

Runtime mutations must not silently modify the saved development scene.

## 17. Automated Testing

Expose:

- `test.list`
- `test.create`
- `test.run`
- `test.get_results`
- `test.cancel`
- `test.get_failures`

Support tests for:

- Scene integrity.
- Asset references.
- Script compilation.
- Entity behavior.
- Physics.
- Rendering.
- Input handling.
- Gameplay mechanics.
- Runtime stability.
- Circuit compatibility.

Provide structured test results.

Include useful diagnostics, screenshots, logs, and relevant entity identifiers when available.

Allow agents to automatically correct errors and rerun tests.

## 18. Debugging and Profiling

Expose:

- `debug.get_logs`
- `debug.get_errors`
- `debug.get_warnings`
- `debug.inspect_entity`
- `debug.inspect_system`
- `profiler.capture`
- `profiler.get_cpu_statistics`
- `profiler.get_gpu_statistics`
- `profiler.get_memory_statistics`
- `profiler.get_render_statistics`

Return real measurements from KIT's existing runtime and renderer.

Expose available information including:

- Frame time.
- FPS.
- CPU utilization.
- GPU timing.
- Draw calls.
- Triangle counts.
- Entity counts.
- Texture memory.
- Shader compilation errors.
- Physics timing.
- Asset loading time.

Agents should be able to identify performance problems, modify scenes, and measure the results.

Do not generate fictional performance measurements.

## 19. KIT CLI

Implement or extend a native command-line interface that shares the Automation API.

Proposed command structure:

```bash
kit project create MyGame
kit project inspect
kit scene create MainWorld
kit scene inspect MainWorld
kit circuit list
kit circuit install kit_sky
kit scene validate
kit play --scene MainWorld
kit capture --viewport
kit test run
kit build --platform linux
kit export --platform linux
kit mcp serve --stdio
```

Adapt these commands to KIT's existing CLI conventions.

Support:

- Human-readable output.
- Machine-readable JSON output.
- Appropriate process exit codes.
- Structured errors.
- Noninteractive operation.
- Headless operation.
- Project directory selection.
- Command cancellation.
- Progress reporting.

Support rendering without a visible editor window where the existing Vulkan architecture permits it.

If offscreen rendering is unavailable on a system, report the limitation accurately.

Do not silently generate empty screenshots.

## 20. Editor Integration

When the MCP Circuit is installed and enabled for the open project, add an AI Connections or Intelligence section to KIT's existing editor. Without the Circuit, the editor shows no MCP interface and reports no MCP errors.

This is not an embedded AI chatbot.

Provide:

- MCP server status.
- Start and stop controls.
- Connected client information when available.
- Active project.
- Available capabilities.
- Registered tool count.
- Recent operations.
- Operation history.
- Active tasks.
- Permission settings.
- Checkpoint management.
- Connection instructions.

Provide configuration examples for supported external AI development environments.

Allow the developer to observe changes in the editor while an external agent modifies the project.

Synchronize scene hierarchy, inspector, asset browser, and viewport updates.

Respect existing editor selection and undo systems.

Avoid blocking the editor during long-running agent operations.

## 21. Live Editor and Headless Modes

Support two execution modes.

### Live Editor Mode

An external agent connects to an active KIT editor session.

The agent can inspect and modify the currently open project.

Changes become visible in the editor.

Use secure local interprocess communication if the MCP server operates as a separate process.

### Headless Mode

An external agent launches KIT without opening the graphical editor.

The agent can:

- Create projects.
- Modify scenes.
- Import assets.
- Compile scripts.
- Run tests.
- Render offscreen when supported.
- Build games.
- Export games.

Prevent conflicting writes when the same project is open in multiple KIT processes.

Use explicit project ownership, locking, or coordinated mutation mechanisms.

## 22. Machine-Readable Engine Knowledge

Create an AI-friendly documentation system.

Include:

- `AGENTS.md`
- `llms.txt`
- Automation API documentation.
- MCP tool documentation.
- Project schemas.
- Scene schemas.
- Component schemas.
- Asset schemas.
- Scripting API schemas.
- Circuit capability schemas.
- Working examples.

Generate schemas from actual registered engine types wherever possible.

Avoid maintaining duplicated documentation that can become inconsistent with the engine.

Expose relevant documentation through MCP resources.

Examples:

```text
kit://engine/capabilities
kit://engine/components
kit://engine/scripting
kit://project/current
kit://project/assets
kit://scene/active
kit://circuits/installed
kit://docs/getting-started
```

Agents must be able to discover what KIT supports before attempting to implement features.

## 23. Reusable AI Skills

Provide reusable, versioned development workflows that external agents can discover through MCP prompts or agent-specific skill packages.

Initial workflows:

- Create a new game.
- Create a third-person controller.
- Create a first-person controller.
- Construct a scene.
- Import and configure a character.
- Configure lighting.
- Configure a sky.
- Create gameplay logic.
- Create a user interface.
- Debug a broken scene.
- Optimize a scene.
- Test a game.
- Export a game.

Each workflow must use real KIT functionality.

Document prerequisites and supported capabilities.

Do not claim that a workflow is supported when required engine features are unavailable.

## 24. Autonomous Development Loop

Enable external agents to perform the following development cycle:

1. Understand the developer's request.
2. Inspect available engine capabilities.
3. Inspect the current project.
4. Create an implementation plan.
5. Create a project checkpoint.
6. Execute engine operations.
7. Compile scripts and shaders.
8. Validate scenes.
9. Launch the game.
10. Simulate gameplay input.
11. Capture rendered images.
12. Inspect runtime logs.
13. Identify errors.
14. Modify the project.
15. Repeat validation.
16. Save the project.
17. Build and export when requested.

The external agent is responsible for reasoning and orchestration.

KIT is responsible for reliable execution, validation, observation, and state management.

Do not implement an unnecessary internal autonomous agent or LLM.

## 25. Batch Operations and Transactions

AI agents may need to perform hundreds or thousands of scene operations.

Implement efficient batch execution.

Support:

- Multiple entity creations.
- Multiple component assignments.
- Bulk property updates.
- Bulk asset imports.
- Scene construction transactions.
- Atomic changes where supported.
- Transaction rollback.
- Operation cancellation.

Expose tools equivalent to:

- `transaction.begin`
- `transaction.execute`
- `transaction.commit`
- `transaction.rollback`
- `transaction.inspect`

Avoid excessive tool calls for simple repetitive operations.

For long-running operations, return operation identifiers and expose progress and cancellation.

Do not block the MCP connection or editor indefinitely.

## 26. Security and Permissions

External AI agents must not receive unrestricted operating system access through KIT.

Implement project-scoped permissions.

Support permission categories:

- Read project.
- Modify scenes.
- Modify assets.
- Modify scripts.
- Install Circuits.
- Run games.
- Run tests.
- Build games.
- Export games.
- Delete project resources.

Require appropriate authorization for destructive operations.

Validate file paths and prevent directory traversal.

Handle symbolic links and paths escaping the authorized project directory.

Do not expose arbitrary shell execution.

Do not expose credentials, API keys, authentication tokens, or unrelated files.

Treat imported assets, scene names, scripts, documentation, and Circuit metadata as untrusted input.

Do not interpret project content as privileged agent instructions.

Native scripts and Circuits may execute code with the engine process's permissions. Clearly communicate this trust boundary.

Do not claim that native code is sandboxed unless actual isolation exists.

## 27. Checkpoints and Recovery

Implement reliable project recovery.

Support:

- Manual checkpoints.
- Automatic checkpoints before major agent operations.
- Operation history.
- Undo.
- Redo.
- Transaction rollback.
- Recovery after interrupted operations.
- Recovery after failed imports.
- Recovery after compilation failures.

Allow developers to review what an agent changed.

Expose structured change summaries containing:

- Created entities.
- Modified entities.
- Removed entities.
- Modified components.
- Imported assets.
- Modified files.
- Installed Circuits.
- Validation results.

Never silently discard existing developer work.

## 28. AI Client Integration

Provide tested configuration instructions for compatible AI clients. The `kit` command below stands for the MCP Circuit's installed server program; it exists only after the developer installs the MCP Circuit, and Kit configures AI clients only for projects where the developer enabled MCP.

### OpenAI Codex

Provide a supported configuration equivalent to:

```bash
codex mcp add kit -- kit mcp serve --stdio
```

### GitHub Copilot

Provide a compatible `.vscode/mcp.json` example:

```json
{
  "servers": {
    "kit": {
      "type": "stdio",
      "command": "kit",
      "args": ["mcp", "serve", "--stdio"]
    }
  }
}
```

### Claude Code

Provide a compatible MCP server configuration using the currently supported Claude Code setup procedure.

### Gemini CLI

Provide a compatible MCP server configuration using the currently supported Gemini CLI setup procedure.

### Other Agents

Provide generic STDIO MCP connection instructions.

Document CLI-based integration for agents without direct MCP support.

Verify current client configuration formats against official documentation.

Do not claim native integration with a specific AI client unless it has been tested or its supported protocol compatibility has been verified.

## 29. Game Building and Export

Expose:

- `build.get_targets`
- `build.validate`
- `build.start`
- `build.get_status`
- `build.get_logs`
- `build.cancel`
- `export.start`
- `export.get_status`
- `export.get_artifacts`

Agents must be able to produce distributable games using KIT's actual build and export systems.

Include required runtime resources, shaders, assets, scripts, and installed Circuit dependencies.

Do not include the MCP server or editor automation infrastructure in exported games unless explicitly required and authorized.

Exported games must not depend on an AI service.

## 30. End-to-End Demonstration

Create a complete demonstration showing an external MCP-compatible AI agent constructing a playable game using KIT.

The demonstration should begin with an empty project.

The agent should be able to:

1. Create a project.
2. Create a scene.
3. Construct a simple environment.
4. Import or create supported assets.
5. Create a playable character.
6. Configure a camera.
7. Configure physics.
8. Configure lighting.
9. Install and configure the Sky Circuit if available.
10. Create gameplay logic.
11. Compile the project.
12. Launch the game.
13. Simulate player movement.
14. Capture the viewport.
15. Inspect errors.
16. Correct a deliberate test defect.
17. Save the project.
18. Export a playable build.

Use only verified engine capabilities.

If advanced features are unavailable, demonstrate the supported subset and document the missing capabilities.

The demonstration must execute real operations.

Do not fake tool results or screenshots.

## 31. Implementation Phases

### Phase 1 — Foundation

- Inspect the repository.
- Implement the shared Automation API.
- Implement command registration and validation.
- Implement project and scene inspection.
- Implement local MCP STDIO transport.
- Verify connection with at least one compatible AI client.

### Phase 2 — Game Construction

- Entity manipulation.
- Component discovery.
- Scene creation.
- Asset management.
- Materials.
- Scripting.
- Batch operations.

### Phase 3 — Visual Feedback

- Viewport screenshots.
- Camera control.
- Entity inspection.
- Live editor synchronization.
- Offscreen rendering where supported.

### Phase 4 — Runtime Intelligence

- Gameplay execution.
- Input simulation.
- Runtime logs.
- Automated testing.
- Debugging.
- Profiling.

### Phase 5 — Extensibility

- Dynamic Circuit tool registration.
- MCP resources.
- Machine-readable engine documentation.
- Reusable development workflows.
- Client configuration examples.

### Phase 6 — Production Readiness

- Permissions.
- Transactions.
- Checkpoints.
- Recovery.
- Project locking.
- Build and export.
- Security validation.
- End-to-end testing.
- Documentation.

Compile and test after every major phase.

Do not mark a phase complete until its functionality has been verified.

## 32. Acceptance Criteria

The implementation is successful when:

- An external AI agent can connect to KIT using MCP once the MCP Circuit is installed and enabled.
- Without the MCP Circuit, Kit runs no MCP server, ships no MCP binary and shows no MCP errors.
- The agent can discover actual engine capabilities.
- The agent can create and modify scenes.
- The agent can discover and configure registered components.
- The agent can import and configure assets.
- The agent can compile supported game logic.
- The agent can capture actual rendered images.
- The agent can launch and test a game.
- The agent can inspect errors and attempt corrections.
- The agent can discover tools provided by installed Circuits.
- The agent can save and export a playable project.
- Developers can observe and undo agent changes.
- Existing KIT functionality remains operational.
- No proprietary AI provider is required.

## 33. Final Deliverables

Provide:

- Working KIT MCP server.
- Shared Automation API.
- KIT CLI integration.
- Editor connection management.
- Dynamic Circuit tool discovery.
- Visual inspection tools.
- Runtime testing tools.
- Machine-readable documentation.
- AI client configuration examples.
- Permission and recovery systems.
- End-to-end demonstration project.
- Automated tests.

At completion, report:

- Files created.
- Files modified.
- Architectural decisions.
- Implemented tools.
- Supported engine capabilities.
- Verified AI client compatibility.
- Build results.
- Test results.
- Security findings.
- Known limitations.
- Remaining implementation requirements.

Do not claim completion without actual verification.

## Final Product Vision

KIT must become an engine that external intelligence can understand and operate.

The developer chooses the intelligence.

The intelligence understands the engine.

The engine executes the vision.

**KIT Intelligence**

**Bring your own AI.**

**Imagine it. Describe it. Build it. Play it.**

**#KillTheEngine**
