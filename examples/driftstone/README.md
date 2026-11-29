# Driftstone

A block-building survival sandbox set in an asteroid field. You start on the
landing pad of **Haven**, a floating home rock. Mine it, build on it, and
jetpack out to the asteroids around it.

```sh
cargo run --locked -p kit-player -- examples/driftstone
```

## Controls

| Input | Action |
| --- | --- |
| Click | Capture the mouse (Escape releases it) |
| Mouse / arrow keys | Look |
| W A S D | Move · Shift sprints |
| Space | Jump · hold in the air for the jetpack |
| F | Toggle flight (Space up, Ctrl or C down) |
| Hold left mouse | Mine the targeted block (harder blocks take longer) |
| Right mouse | Place the selected block (hold to keep placing) |
| Middle mouse | Pick the targeted block into your hand |
| 1–9 / scroll wheel | Choose a block |
| R | Return to the landing pad |

The bar along the bottom is your hotbar: Regolith, Basalt, Ice, Hull Plate,
Dark Hull, Lamp, Void Crystal, Star Moss and Glowcap. When the orange bar
above it shows, you are using jetpack fuel. Fuel refills while you stand on
something.

## What's out there

- **Haven** has dusty highlands, Star Moss meadows, craters, and
  spore-stalk groves with glowing caps. Below the surface are cave tunnels,
  iron, cobalt and gold veins, and a magma core.
- **The outpost** is the landing pad, a beacon mast, and a lit habitat you
  can walk into.
- **About 60 asteroids**: rocky ones, icy ones laced with crystal, metal-rich
  ore bodies, and hollow geodes lined with Void Crystal. Break into a geode
  to see it lit from inside.
- **A frozen moonlet** hangs off one side of Haven.
- **The sky** holds a starfield, the sun, a ringed gas giant and a distant
  moon.

## How it's built

The world comes from the engine's `kit_voxel` module. The scene turns it on
with a `voxel_world` component on the *Asteroid field* object:

```json
"voxel_world": { "seed": 1337, "view_distance": 9, "haven_radius": 56,
                 "asteroids": 64, "field_radius": 240, "stars": 700 }
```

Change `seed` to get a different field. An optional `"spawn": [x, y, z]`
sets the start point. The camera's `voxel_player` component tunes the
controller: `sensitivity`, `reach`, `walk_speed`, `gravity`, `jump_speed`
and `jetpack`.

Chunks are 16³ blocks. Worker threads generate them around you, and the main
thread meshes them, drawing only the visible faces and baking ambient
occlusion into the vertices. The world itself is a pure function of the
seed. Your edits are stored as a separate log with a content hash. This is
the same "seed + diff" model Kit Realtime uses for shared worlds.
