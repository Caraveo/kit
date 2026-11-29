//! # kit_voxel
//!
//! Block worlds for Kit. Put a `voxel_world` component on any object in a
//! scene and, in play mode, this module streams a procedural asteroid field
//! of 16³ block chunks around the player, meshes them (visible faces, baked
//! ambient occlusion) through the renderer's colored-mesh path, and drives
//! the active camera as a first-person explorer who can mine and build.
//!
//! ```json
//! "voxel_world": { "seed": 1337, "view_distance": 9, "asteroids": 64 }
//! ```
//!
//! An optional `voxel_player` component on the camera tunes the controller
//! (`sensitivity`, `reach`, `walk_speed`, `gravity`, `jump_speed`,
//! `jetpack`).
//!
//! Generated terrain is a pure function of the seed; player edits are kept
//! as a separate log ([`world::VoxelWorld::edits`]) with a digest
//! ([`world::VoxelWorld::content_hash`]) — the "seed + diff" model Kit's
//! Realtime multiplayer uses for shared worlds.

pub mod blocks;
pub mod chunk;
pub mod worldgen;
pub mod noise;
pub mod player;
pub mod sky;
pub mod world;

use glam::Vec3;
use kit_core::{App, Module, Stage, Time};
use kit_ecs::{Entity, World};
use kit_gamesys::ExtraData;
use kit_scene::Transform;

pub use world::VoxelWorld;

/// Where the block grid's origin is in the scene (the `voxel_world` object's
/// position).
#[derive(Clone, Copy, Debug, Default)]
pub struct WorldOrigin(pub Vec3);

#[derive(Clone, Debug, PartialEq)]
struct Settings {
    world: worldgen::WorldSettings,
    view_distance: i32,
    stars: u32,
    backdrop: bool,
    /// Where the explorer starts; the landing pad when unset.
    spawn: Option<Vec3>,
}

fn number(fields: &serde_json::Map<String, serde_json::Value>, key: &str, default: f64, min: f64, max: f64) -> f64 {
    fields.get(key).and_then(|v| v.as_f64()).filter(|v| v.is_finite()).unwrap_or(default).clamp(min, max)
}

fn read_world(value: &serde_json::Value) -> Option<Settings> {
    let f = value.as_object()?;
    let d = worldgen::WorldSettings::default();
    Some(Settings {
        world: worldgen::WorldSettings {
            seed: number(f, "seed", d.seed as f64, 0.0, u32::MAX as f64) as u32,
            haven_radius: number(f, "haven_radius", d.haven_radius as f64, 16.0, 160.0) as f32,
            asteroids: number(f, "asteroids", d.asteroids as f64, 0.0, 400.0) as u32,
            field_radius: number(f, "field_radius", d.field_radius as f64, 64.0, 1200.0) as f32,
        },
        view_distance: number(f, "view_distance", 9.0, 2.0, 24.0) as i32,
        stars: number(f, "stars", 700.0, 0.0, 4000.0) as u32,
        backdrop: f.get("backdrop").and_then(|v| v.as_bool()).unwrap_or(true),
        spawn: f.get("spawn").and_then(|v| v.as_array()).and_then(|a| {
            let n: Vec<f32> = a.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect();
            (n.len() == 3 && n.iter().all(|x| x.is_finite())).then(|| Vec3::new(n[0], n[1], n[2]))
        }),
    })
}

fn read_player(value: Option<&serde_json::Value>) -> player::PlayerSettings {
    let d = player::PlayerSettings::default();
    let Some(f) = value.and_then(|v| v.as_object()) else { return d };
    player::PlayerSettings {
        sensitivity: number(f, "sensitivity", d.sensitivity as f64, 0.0001, 0.02) as f32,
        reach: number(f, "reach", d.reach as f64, 1.0, 32.0) as f32,
        walk_speed: number(f, "walk_speed", d.walk_speed as f64, 0.5, 40.0) as f32,
        gravity: number(f, "gravity", d.gravity as f64, 0.0, 60.0) as f32,
        jump_speed: number(f, "jump_speed", d.jump_speed as f64, 0.0, 40.0) as f32,
        jetpack: f.get("jetpack").and_then(|v| v.as_bool()).unwrap_or(d.jetpack),
    }
}

/// Everything the module created for the running world.
pub struct VoxelRuntime {
    owner: Entity,
    settings: Settings,
    pub world: VoxelWorld,
    pub player: Option<player::Player>,
    backdrop: Option<sky::Backdrop>,
    void_floor: f32,
}

#[derive(Default)]
struct VoxelState {
    runtime: Option<VoxelRuntime>,
    played: bool,
}

pub struct VoxelModule;

impl Module for VoxelModule {
    fn name(&self) -> &'static str {
        "voxel"
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &["scene", "input", "gamesys"]
    }

    fn build(&self, app: &mut App) {
        app.world.insert_resource(VoxelState::default());
        app.add_play_system(Stage::Update, "voxel_world", update);
        app.add_system(Stage::Last, "voxel_stop", stop);
    }
}

fn find_owner(world: &World) -> Option<(Entity, Settings)> {
    world
        .query::<(ExtraData, Transform)>()
        .into_iter()
        .filter(|e| kit_gamesys::component_enabled(world, *e, "voxel_world"))
        .find_map(|e| Some((e, read_world(world.get::<ExtraData>(e)?.0.get("voxel_world")?)?)))
}

fn find_camera(world: &World) -> Option<(Entity, player::PlayerSettings)> {
    let tagged = world.query::<(ExtraData, Transform)>().into_iter().find_map(|e| {
        let extra = world.get::<ExtraData>(e)?;
        let value = extra.0.get("voxel_player")?;
        Some((e, read_player(Some(value))))
    });
    tagged.or_else(|| kit_gamesys::active_camera(world).map(|e| (e, read_player(None))))
}

fn start(world: &mut World, owner: Entity, settings: Settings) -> VoxelRuntime {
    let origin = world.get::<Transform>(owner).map_or(Vec3::ZERO, |t| t.translation);
    world.insert_resource(WorldOrigin(origin));
    let generator = worldgen::Generator::new(settings.world.clone());
    let spawn = settings.spawn.unwrap_or_else(|| generator.spawn_point());
    let void_floor = (generator.extent().0.y * chunk::CHUNK as i32) as f32 - 48.0;
    let mut voxels = VoxelWorld::new(generator, settings.view_distance, owner, true);
    // The ground under the player is ready before the first frame.
    voxels.load_now(world, spawn, 2);
    let player = find_camera(world).map(|(camera, s)| player::Player::new(world, camera, s, spawn));
    let backdrop = settings.backdrop.then(|| sky::Backdrop::spawn(world, settings.world.seed, settings.stars));
    log::info!(
        "voxel world: seed {}, {} asteroids — click to look, WASD move, Space jump/jetpack, F fly, LMB mine, RMB place, 1-9 blocks",
        settings.world.seed,
        voxels.generator.rocks.len()
    );
    VoxelRuntime { owner, settings, world: voxels, player, backdrop, void_floor }
}

fn update(world: &mut World) {
    let Some(mut state) = world.remove_resource::<VoxelState>() else { return };
    state.played = true;
    let wanted = find_owner(world);
    let restart = match (&state.runtime, &wanted) {
        (Some(rt), Some((owner, settings))) => rt.owner != *owner || rt.settings != *settings,
        (Some(_), None) => true,
        (None, Some(_)) => true,
        (None, None) => false,
    };
    if restart {
        if let Some(rt) = state.runtime.take() {
            teardown(world, rt);
        }
        if let Some((owner, settings)) = wanted {
            state.runtime = Some(start(world, owner, settings));
        }
    }
    if let Some(rt) = state.runtime.as_mut() {
        let dt = world.try_resource::<Time>().map_or(1.0 / 60.0, |t| t.delta);
        let origin = world.try_resource::<WorldOrigin>().map_or(Vec3::ZERO, |o| o.0);
        let focus = match rt.player.as_mut() {
            Some(p) if world.is_alive(p.camera) => {
                p.update(world, &mut rt.world, dt, rt.void_floor);
                p.position
            }
            _ => world
                .get::<kit_scene::GlobalTransform>(kit_gamesys::active_camera(world).unwrap_or(rt.owner))
                .map_or(Vec3::ZERO, |g| g.translation() - origin),
        };
        rt.world.update(world, focus);
        if let Some(backdrop) = &rt.backdrop {
            let eye = rt.player.as_ref().map_or(focus, |p| p.eye()) + origin;
            backdrop.follow(world, eye);
        }
    }
    world.insert_resource(state);
}

fn teardown(world: &mut World, mut rt: VoxelRuntime) {
    rt.world.despawn_all(world);
    if let Some(mut p) = rt.player.take() {
        p.despawn(world);
    }
    if let Some(b) = rt.backdrop.take() {
        b.despawn(world);
    }
    if let Some(mut input) = world.try_resource_mut::<kit_input::Input>() {
        input.mouse_locked = false;
    }
}

fn stop(world: &mut World) {
    let Some(mut state) = world.remove_resource::<VoxelState>() else { return };
    if !std::mem::take(&mut state.played) {
        if let Some(rt) = state.runtime.take() {
            teardown(world, rt);
        }
    }
    world.insert_resource(state);
}

/// Tear down the running block world (the editor calls this when it
/// replaces the scene).
pub fn reset(world: &mut World) {
    if let Some(mut state) = world.remove_resource::<VoxelState>() {
        if let Some(rt) = state.runtime.take() {
            teardown(world, rt);
        }
        world.insert_resource(VoxelState::default());
    }
}

/// Run `f` with the live block world, if one is running (for game code and
/// other modules: read or change blocks, inspect the edit log).
pub fn with_world<R>(world: &mut World, f: impl FnOnce(&mut World, &mut VoxelWorld) -> R) -> Option<R> {
    let mut state = world.remove_resource::<VoxelState>()?;
    let result = state.runtime.as_mut().map(|rt| f(world, &mut rt.world));
    world.insert_resource(state);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> (App, Entity, Entity) {
        let mut app = App::new();
        app.add_module(kit_scene::SceneModule)
            .add_module(kit_input::InputModule)
            .add_module(kit_gamesys::GameSysModule)
            .add_module(VoxelModule);
        let owner = kit_scene::spawn_node(&mut app.world, "Asteroid field", Transform::IDENTITY);
        let mut extra = ExtraData::default();
        extra.0.insert("voxel_world".into(), serde_json::json!({ "view_distance": 3, "asteroids": 8, "stars": 10 }));
        app.world.insert(owner, extra);
        let camera = kit_scene::spawn_node(&mut app.world, "Camera", Transform::IDENTITY);
        app.world.insert(camera, kit_gamesys::Camera::default());
        (app, owner, camera)
    }

    #[test]
    fn plays_walks_mines_and_cleans_up() {
        let (mut app, _owner, camera) = app();
        for _ in 0..90 {
            app.update(1.0 / 60.0);
        }
        let eye = app.world.get::<Transform>(camera).unwrap().translation;
        // Standing on the landing pad, not falling through it.
        assert!((eye.y - (worldgen::PAD_Y as f32 + 1.0 + 1.62)).abs() < 0.05, "eye at {eye}");
        let chunks = app.world.resource::<kit_render::draw::Deformed>().meshes.len();
        assert!(chunks > 4, "chunks meshed: {chunks}");
        // Walk forward for a second.
        app.world.resource_mut::<kit_input::Input>().press("w");
        for _ in 0..60 {
            app.update(1.0 / 60.0);
        }
        app.world.resource_mut::<kit_input::Input>().release("w");
        let moved = app.world.get::<Transform>(camera).unwrap().translation;
        assert!(moved.distance(eye) > 2.0, "walked from {eye} to {moved}");
        // Mine the block under the player's feet by looking straight down.
        with_world(&mut app.world, |_, vw| {
            let below = (moved - Vec3::Y * 2.0).floor().as_ivec3();
            assert!(vw.block(below).is_some_and(blocks::solid));
            vw.set_block(below, blocks::AIR);
            assert_eq!(vw.block(below), Some(blocks::AIR));
        });
        // Leaving play mode removes every spawned entity.
        let before = app.world.entity_count();
        reset(&mut app.world);
        assert!(app.world.entity_count() < before);
        assert!(app.world.resource::<kit_render::draw::Deformed>().meshes.is_empty());
    }

    #[test]
    fn settings_are_clamped() {
        let s = read_world(&serde_json::json!({ "view_distance": 900, "seed": -4 })).unwrap();
        assert_eq!(s.view_distance, 24);
        assert_eq!(s.world.seed, 0);
    }
}
