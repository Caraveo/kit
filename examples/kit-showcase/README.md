# KIT Engine Showcase

A new, self-running showcase scene for a one-minute capture. The camera continuously tours a built scene with animated geometry, walking figures, directional/point/spot lights, terrain, stencil shadow volumes, and a particle fountain.

The scene and scripts are original copies adapted from KIT's shadow-volume demo, with a new particle fountain and camera movement tuned for a brisk tour. The Tidal Beacon project informed the warm coastal/beacon presentation, but its scene files are not copied into this project.

Run from the repository root with `cargo run -p kit-player -- examples/kit-showcase`.

## Record a 60-second take

On Linux with an X11 display and FFmpeg installed, run the player and capture the screen at 30 fps. Replace `:0.0` if your display uses another X display.

```sh
ffmpeg -y -f x11grab -framerate 30 -video_size 1920x1080 -i :0.0 -t 60 -c:v libx264 -preset veryfast -crf 18 -pix_fmt yuv420p dist/kit-showcase-60s.mp4
```

Start the capture command, then launch the player before the 60 second timer ends. For screen recording on macOS, use the system screen recorder or OBS with the same 1920x1080, 30 fps, 60 second settings.

## 60-second voiceover

Read briskly, around 155 words per minute. Pause only at the scene transitions.

**0–10 seconds** KIT is a game engine built for creating interactive worlds. This scene is alive from the moment it starts.

**10–20 seconds** The camera moves through the environment as lights sweep, orbit, and cast real-time geometric shadows across the terrain and architecture.

**20–30 seconds** Watch particles burst upward from the beacon fountain, then drift and fade under gravity.

**30–40 seconds** Rotating objects and walking figures show how scripts animate transforms continuously while the world keeps rendering.

**40–50 seconds** Directional lights, point lights, and spotlights shape the scene. The camera passes through the arcade, revealing shadows from changing viewpoints.

**50–60 seconds** KIT brings scenes, scripts, lighting, particles, terrain, and motion together in one playable project. Build your world, press play, and see it come to life.
