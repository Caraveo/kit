[![Kit Game Engine](docs/kit-banner.webp)](https://kitgameengine.win)

# Kit

**Tell stories. Craft your game. Enslave AI.**

Kit is a free, open-source, native 2D and 3D game engine written in Rust. Create interactive worlds, design gameplay, animate characters, and develop games alongside artificial intelligence.

Kit runs on Linux, Windows, and macOS, with Vulkan rendering on desktop and WebGPU in the browser.

[Download](https://github.com/Caraveo/kit/releases/latest) · [Website](https://kitgameengine.win) · [Documentation](documentation/src/content/docs) · [Changelog](CHANGELOG.md)

![Kit Editor](docs/images/editor.webp)

## Architecture

Kit is organized around three architectural foundations: **Modules, Circuits, and Hooks.**

```mermaid
flowchart TD
    KIT[Kit Game Engine]

    KIT --> M[Modules: Engine Systems]
    KIT --> C[Circuits: Engine Extensions]
    KIT --> H[Hooks: Game Platforms]

    M --> R[Rendering]
    M --> P[Physics]
    M --> A[Audio]
    M --> S[Scripting]
    M --> AN[Animation]

    C --> MP[Multiplayer]
    C --> CI[Cinematics]
    C --> SH[Shaders]
    C --> SK[Sky]
    C --> MCP[MCP]

    H --> GP[Platform Integrations]
```

### Modules: Engine Systems

Modules form the foundation of Kit. They provide rendering, physics, audio, scripting, animation, scene management, and other essential engine systems.

Each module serves a dedicated purpose within the engine, allowing developers to improve individual systems while maintaining a shared runtime.

[Explore Modules](modules/)

### Circuits: Engine Extensions

Circuits expand the capabilities of Kit through installable, project-specific extensions.

The Circuit Manager allows developers to install, update, disable, and manage extensions independently of the core engine.

Kit's Circuits include:

| Circuit | Purpose |
| --- | --- |
| [Multiplayer](circuit/multiplayer) | Realtime connected worlds and shared game state. |
| [Cinematics](circuit/cinematics) | Cutscenes, camera sequences, and storytelling. |
| [Shaders](circuit/shaders) | Water, grass, and custom visual effects. |
| [Sky](circuit/sky) | Procedural skies, stars, and time of day. |
| [MCP](circuit/mcp) | Engine automation through compatible AI agents. |

Developers can create and distribute their own Circuits.

[Develop a Circuit](circuit/README.md)

### Hooks: Game Platforms

Hooks represent Kit's architecture for connecting games to gaming platforms and their surrounding ecosystems.

They establish a dedicated layer for platform-specific integrations, keeping platform requirements separate from foundational engine systems and project extensions.

Each platform lives in its own folder under `hook/` (for example `hook/steam`), and the Hook Manager Circuit installs and manages them.

[Explore Hooks](hook/)

---

## Create Your Game

Kit brings world building, gameplay programming, animation, and testing into a unified creative environment.

### Canvas

Draw movement directly inside the viewport. Create paths for characters, objects, and cameras without writing movement scripts.

![Canvas](docs/images/canvas.webp)

### Diagrams

Build gameplay visually by connecting events and actions.

Diagrams allow developers to create interactive behavior without writing code. They also communicate with Kit's scripting language, allowing visual and traditional programming to work together.

```mermaid
flowchart LR
    E[On Trigger Enter] --> T[Set Tint]
    T --> M[Move Over Time]
```

![Visual Programming](docs/images/diagram.webp)

### x: Native Scripting

x is Kit's native scripting language, designed for readable gameplay programming and direct interaction with engine systems.

Scripts can expose editable properties in the inspector, communicate with other objects, and interact with Diagrams.

![Script Editor](docs/images/script-editor.webp)

[Learn x](docs/x.md)

### Play

Press F5 to experience your game directly inside the editor.

Switch between Scene View and Game View while testing gameplay, inspecting objects, and exploring your world.

![Play Mode](docs/images/play.webp)

---

## Rendering

Kit uses native Vulkan rendering on desktop and WebGPU for browser-based games.

Create environments with lighting, materials, terrain, particles, fog, atmospheric effects, and custom shaders.

**Radiance** introduces optional Vulkan ray-traced water reflections on supported hardware, with a raster fallback.

The Shaders and Sky Circuits extend the rendering experience with animated water, GPU-driven grass, procedural skies, and atmospheric controls.

---

## Rigg: Character Animation

Rigg introduces a different approach to character animation through volumetric rigging.

Instead of relying exclusively on traditional skeletons, Rigg uses shapes to influence and deform character geometry.

Create poses, animate characters, and develop reusable animation clips directly inside Kit.

![Rigg Character Animation](docs/releases/v0.0.4-rigg-animation.webp)

[Explore Rigg](documentation/src/content/docs/editor/rigg.md)

---

## Super Multiplayer

Create connected game experiences through the Multiplayer Circuit.

Kit's realtime infrastructure synchronizes players, objects, and shared game state while clients handle rendering and simulation.

```mermaid
flowchart TD
    W[Game World]

    W --> S1[Scene A]
    W --> S2[Scene B]

    S1 --> I1[Instance 1]
    S1 --> I2[Instance 2]
    S2 --> I3[Instance 1]

    I1 --> P1[Players]
    I2 --> P2[Players]
    I3 --> P3[Players]
```

Multiplayer supports scene-based rooms, automatic instances, shared state, procedural worlds, and realtime synchronization.

Developers can integrate multiplayer without writing or operating their own game servers.

[Explore Multiplayer](circuit/multiplayer)

---

## Artificial Intelligence

Kit brings artificial intelligence into the game development experience through Rex and the MCP Circuit.

### Rex

Rex is Kit's integrated AI companion.

Generate scripts, create Diagrams, understand errors, explore ideas, and learn game development directly inside the editor.

![Rex Fetch](docs/images/rex-fetch.webp)

<table>
    <tr>
        <td>
            <img src="docs/images/rex-dig.webp" alt="Rex Dig">
        </td>
        <td>
            <img src="docs/images/rex-sniff.webp" alt="Rex Sniff">
        </td>
    </tr>
</table>

[Meet Rex](documentation/src/content/docs/editor/rex.md)

### MCP: AI-Powered Game Development

The MCP Circuit exposes structured development tools to compatible external AI agents.

Developers can use tools such as Codex, Copilot, Claude, Gemini, and Grok through compatible MCP integrations.

```mermaid
flowchart TD
    D[Developer]
    AI[External AI Agents]

    D --> E[Kit Editor]
    D --> R[Rex]

    AI --> MCP[MCP Circuit]

    E --> P[Game Project]
    R --> P
    MCP --> P

    P --> S[Scenes]
    P --> C[Components]
    P --> A[Assets]
    P --> X[x Scripts]
    P --> V[Diagrams]
```

The MCP Circuit provides tools for project management, scenes, entities, components, assets, scripts, Circuits, checkpoints, and project validation.

[Explore MCP](circuit/mcp)

---

## Build Once. Play Everywhere.

Create games within Kit and export them for desktop or the browser.

```mermaid
flowchart TD
    E[Kit Editor] --> P[Game Project]
    P --> R[Kit Runtime]

    R --> V[Vulkan]
    R --> W[WebGPU]

    V --> L[Linux]
    V --> WIN[Windows]
    V --> MAC[macOS]

    W --> B[Web Browser]

    P --> H[Hooks: Game Platforms]
```

Desktop exports include the standalone game player. Browser exports can be distributed through compatible static web hosting.

[Export Guide](documentation/src/content/docs/editor/export.md)

---

## Getting Started

Download Kit, open an example or create a new project, and start building.

- [Download Kit](https://github.com/Caraveo/kit/releases/latest)
- [Create Your First Game](documentation/src/content/docs/getting-started/first-game.mdx)
- [Explore Examples](examples/)
- [Build From Source](documentation/src/content/docs/engine/build-from-source.md)
- [Engine Architecture](documentation/src/content/docs/engine/architecture.md)

## Repository

| Directory | Purpose |
| --- | --- |
| `kit/` | Core engine |
| `modules/` | Foundational engine systems |
| `circuit/` | Engine extensions |
| `editor/` | Game development environment |
| `player/` | Standalone game runtime |
| `web/` | Browser runtime |
| `examples/` | Example games and projects |
| `documentation/` | Developer documentation |
| `packaging/` | Distribution and release tools |

## Contributing

Kit welcomes developers, artists, researchers, and creators.

Improve engine Modules, develop Circuits, contribute platform Hooks, create examples, or help expand the documentation.

[Report an Issue](https://github.com/Caraveo/kit/issues) · [Source Code](https://github.com/Caraveo/kit)

## License

Kit's engine, editor, and runtime are available under the [MIT License](LICENSE).

Create and distribute your games without engine royalties. Include the required license notice when distributing the Kit runtime.

The Kit name and logo are protected under the [Branding Guidelines](BRANDING.md).

---

**KIT GAME ENGINE**

*Tell stories. Craft your game. Enslave AI.*
