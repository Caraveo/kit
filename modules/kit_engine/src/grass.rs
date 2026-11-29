//! Runtime bridge for the Shaders Circuit's Grass component.

use std::collections::HashMap;

use anyhow::Context;
use kit_core::{App, Console, Module, Stage};
use kit_ecs::{Entity, World};
use kit_gamesys::{ExtraData, FieldValue, MeshKind, Model, Script, Terrain};
use kit_resource::Resources;
use kit_scene::{GlobalTransform, Transform};

const FIELD_SCRIPT: &str = "circuits/kit.shader/grass/GrassField.kx";
const LEGACY_FIELD_SCRIPT: &str = "circuits/kit.shader/grass/GrassField.x";
const LEGACY_WIND: &str = "circuits/kit.shader/grass/GrassWind.x";
const CLUMP: &str = "circuits/kit.shader/grass/GrassClump.kfab";
const WIND: &str = "circuits/kit.shader/grass/GrassWind.kx";
const SHADER: &str = "circuits/kit.shader/grass/grass.spv";

#[derive(Clone, Copy, PartialEq)]
struct Settings {
    rows: i64,
    columns: i64,
    spacing: f64,
    length: f64,
}

impl Settings {
    fn read(value: &serde_json::Value) -> Option<Self> {
        let fields = value.as_object()?;
        let count = |key: &str| fields.get(key).and_then(|v| v.as_i64()).unwrap_or(8).clamp(1, 16);
        let spacing = fields.get("spacing").and_then(|v| v.as_f64()).unwrap_or(0.8).clamp(0.1, 10.0);
        let length = fields.get("length").and_then(|v| v.as_f64()).unwrap_or(1.0).clamp(0.1, 5.0);
        Some(Self { rows: count("rows"), columns: count("columns"), spacing, length })
    }

    fn script(self, path: &str) -> Script {
        let mut script = Script::new(path);
        script.values.insert("Rows".into(), FieldValue::Int(self.rows));
        script.values.insert("Columns".into(), FieldValue::Int(self.columns));
        script.values.insert("Spacing".into(), FieldValue::Float(self.spacing));
        script.values.insert("Length".into(), FieldValue::Float(self.length));
        script
    }
}

#[derive(Default)]
struct GrassRuntime {
    enabled: Option<bool>,
    played: bool,
    controllers: HashMap<Entity, (Entity, Settings, Surface)>,
}

struct GrassController;

#[derive(Clone)]
enum Surface {
    Field,
    Mesh { kind: MeshKind, asset: String, metric: [f32; 6] },
    Terrain { fingerprint: u64, metric: [f32; 6] },
}

impl Surface {
    fn on(world: &World, owner: Entity) -> Self {
        if let Some(terrain) = world.get::<Terrain>(owner) {
            return Self::Terrain {
                fingerprint: terrain.fingerprint(),
                metric: crate::grass_surface::metric(
                    world.get::<GlobalTransform>(owner).map(|g| g.0).unwrap_or(glam::Mat4::IDENTITY),
                ),
            };
        }
        match world.get::<Model>(owner) {
            Some(model) => Self::Mesh {
                kind: model.mesh,
                asset: model.mesh_asset.clone(),
                metric: crate::grass_surface::metric(
                    world.get::<GlobalTransform>(owner).map(|g| g.0).unwrap_or(glam::Mat4::IDENTITY),
                ),
            },
            None => Self::Field,
        }
    }

    fn matches(&self, other: &Self) -> bool {
        let same_metric = |a: &[f32; 6], b: &[f32; 6]| {
            a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1e-4 * a.abs().max(b.abs()).max(1.0))
        };
        match (self, other) {
            (Self::Field, Self::Field) => true,
            (Self::Mesh { kind: a, asset: b, metric: c }, Self::Mesh { kind: x, asset: y, metric: z }) => {
                a == x && b == y && same_metric(c, z)
            }
            (Self::Terrain { fingerprint: a, metric: b }, Self::Terrain { fingerprint: x, metric: y }) => {
                a == x && same_metric(b, y)
            }
            _ => false,
        }
    }
}

pub struct GrassModule;

impl Module for GrassModule {
    fn name(&self) -> &'static str {
        "shader_grass"
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &["gamesys", "scene"]
    }

    fn build(&self, app: &mut App) {
        app.world.insert_resource(GrassRuntime::default());
        app.add_play_system(Stage::PreUpdate, "shader_grass", update);
        app.add_system(Stage::Last, "shader_grass_stop", stop);
    }
}

pub(crate) fn shader_circuit_enabled(res: &Resources) -> bool {
    let lock = res.read_text("circuits.lock").ok().and_then(|s| s.parse::<toml::Table>().ok());
    let active = lock.as_ref().and_then(|l| l.get("circuit")).and_then(|c| c.as_array()).and_then(|list| {
        list.iter().find(|c| {
            c.get("id").and_then(|v| v.as_str()) == Some("kit.shader")
                && c.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true)
        })
    });
    let manifest = res.read_text("circuits/kit.shader/circuit.toml").ok().and_then(|s| s.parse::<toml::Table>().ok());
    let circuit = manifest.as_ref().and_then(|m| m.get("circuit"));
    active.is_some_and(|entry| {
        circuit.and_then(|c| c.get("id")).and_then(|id| id.as_str()) == Some("kit.shader")
            && entry
                .get("version")
                .and_then(|v| v.as_str())
                .is_some_and(|version| circuit.and_then(|c| c.get("version")).and_then(|v| v.as_str()) == Some(version))
    })
}

fn enabled(res: &Resources) -> bool {
    shader_circuit_enabled(res)
        && res.exists(CLUMP)
        && res.exists(SHADER)
        && (res.exists(FIELD_SCRIPT) || res.exists(LEGACY_FIELD_SCRIPT))
        && (res.exists(WIND) || res.exists(LEGACY_WIND))
}

fn remove_controller(world: &mut World, controller: Entity) {
    if world.is_alive(controller) && world.has::<GrassController>(controller) {
        kit_scene::despawn_recursive(world, controller);
    }
}

fn populate_surface(
    world: &mut World,
    owner: Entity,
    controller: Entity,
    settings: Settings,
    surface: &Surface,
) -> anyhow::Result<()> {
    let resources = world.try_resource::<Resources>().context("no project resources")?.clone();
    let matrix = world.get::<GlobalTransform>(owner).map(|g| g.0).unwrap_or(glam::Mat4::IDENTITY);
    let placements = match surface {
        Surface::Mesh { .. } => crate::grass_surface::placements(
            &resources,
            &*world.get::<Model>(owner).context("no model")?,
            matrix,
            settings.spacing as f32,
            (settings.rows * settings.columns * 3) as usize,
        )?,
        Surface::Terrain { .. } | Surface::Field => unreachable!(),
    };
    let fab = kit_gamesys::SceneFile::from_json(&resources.read_text(CLUMP)?)?;
    let roots: Vec<_> = fab.entities.iter().enumerate().filter(|(_, e)| e.parent.is_none()).collect();
    anyhow::ensure!(roots.len() == 1, "grass clump needs exactly one root");
    let root_index = roots[0].0;
    let stride =
        fab.entities.iter().map(|e| e.id).max().unwrap_or(0).checked_add(1).context("grass clump id overflow")?;
    let mut scene = kit_gamesys::SceneFile::default();
    for (i, mut placement) in placements.into_iter().enumerate() {
        placement.scale.y *= settings.length as f32;
        let offset = stride.checked_mul(i as u32).context("grass clump ids overflow")?;
        for (index, entity) in fab.entities.iter().enumerate() {
            let mut entity = entity.clone();
            entity.id = entity.id.checked_add(offset).context("grass clump id overflow")?;
            entity.parent =
                entity.parent.map(|p| p.checked_add(offset).context("grass parent id overflow")).transpose()?;
            if index == root_index {
                entity.transform = placement;
            }
            scene.entities.push(entity);
        }
    }
    let spawned = kit_gamesys::load_scene(world, &scene)?;
    for group in spawned.chunks_exact(fab.entities.len()) {
        kit_scene::set_parent(world, group[root_index], controller);
        world.remove::<kit_scene::RootOrder>(group[root_index]);
    }
    Ok(())
}

fn update(world: &mut World) {
    let Some(mut runtime) = world.remove_resource::<GrassRuntime>() else { return };
    runtime.played = true;
    let enabled =
        *runtime.enabled.get_or_insert_with(|| world.try_resource::<Resources>().is_some_and(|res| enabled(&res)));
    let wanted: HashMap<Entity, (Settings, Surface)> = if enabled {
        world
            .query::<(ExtraData,)>()
            .into_iter()
            .filter(|e| kit_gamesys::component_enabled(world, *e, "grass"))
            .filter_map(|e| {
                let extra = world.get::<ExtraData>(e)?;
                Some((e, (Settings::read(extra.0.get("grass")?)?, Surface::on(world, e))))
            })
            .collect()
    } else {
        HashMap::new()
    };
    runtime.controllers.retain(|owner, (controller, settings, surface)| {
        if wanted.get(owner).is_some_and(|(next, new_surface)| next == settings && surface.matches(new_surface))
            && world.is_alive(*controller)
            && world.has::<GrassController>(*controller)
        {
            true
        } else {
            remove_controller(world, *controller);
            false
        }
    });
    for (owner, (settings, surface)) in wanted {
        if runtime.controllers.contains_key(&owner) || !world.has::<Transform>(owner) {
            continue;
        }
        let controller = kit_scene::spawn_node(world, "Grass (runtime)", Transform::IDENTITY);
        world.insert(controller, GrassController);
        kit_scene::set_parent(world, controller, owner);
        match surface {
            Surface::Field => {
                let field_script = if world.try_resource::<Resources>().is_some_and(|res| res.exists(FIELD_SCRIPT)) {
                    FIELD_SCRIPT
                } else {
                    LEGACY_FIELD_SCRIPT
                };
                world.insert(controller, settings.script(field_script));
            }
            Surface::Terrain { .. } => {
                world.insert(
                    controller,
                    kit_render::TerrainGrass {
                        terrain: owner,
                        spacing: settings.spacing as f32,
                        length: settings.length as f32,
                        shader: SHADER.into(),
                    },
                );
            }
            Surface::Mesh { .. } => {
                if let Err(error) = populate_surface(world, owner, controller, settings, &surface) {
                    world
                        .resource_mut::<Console>()
                        .warn("grass", format!("Cannot cover surface with grass: {error:#}"));
                }
            }
        }
        runtime.controllers.insert(owner, (controller, settings, surface));
    }
    world.insert_resource(runtime);
}

fn stop(world: &mut World) {
    let Some(mut runtime) = world.remove_resource::<GrassRuntime>() else { return };
    if std::mem::take(&mut runtime.played) {
        world.insert_resource(runtime);
        return;
    }
    clear(world, runtime);
}

fn clear(world: &mut World, runtime: GrassRuntime) {
    for (_, (controller, _, _)) in runtime.controllers {
        remove_controller(world, controller);
    }
    world.insert_resource(GrassRuntime::default());
}

/// Remove play-only grass and reset the Circuit state before restoring a scene.
pub fn reset(world: &mut World) {
    if let Some(runtime) = world.remove_resource::<GrassRuntime>() {
        clear(world, runtime);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use kit_core::{Console, RunMode};
    use kit_scene::Children;


    /// The Shaders Circuit's version, from its manifest (fixtures follow release bumps).
    pub(crate) fn shader_circuit_version() -> String {
        include_str!("../../../circuit/shaders/circuit.toml")
            .lines()
            .find_map(|l| l.strip_prefix("version = ").map(|v| v.trim().trim_matches('"').to_owned()))
            .expect("Shaders manifest has a version")
    }

    fn resources(on: bool) -> Resources {
        let lock = format!(
            "version = 1\n[[circuit]]\nid = 'kit.shader'\nversion = '{}'\nenabled = {on}\n",
            shader_circuit_version()
        );
        let files = [
            ("circuits.lock", lock.as_bytes()),
            ("circuits/kit.shader/circuit.toml", include_bytes!("../../../circuit/shaders/circuit.toml").as_slice()),
            (FIELD_SCRIPT, include_bytes!("../../../circuit/shaders/grass/GrassField.kx").as_slice()),
            (CLUMP, include_bytes!("../../../circuit/shaders/grass/GrassClump.kfab").as_slice()),
            (WIND, include_bytes!("../../../circuit/shaders/grass/GrassWind.kx").as_slice()),
            (SHADER, include_bytes!("../../../circuit/shaders/grass/grass.spv").as_slice()),
            ("scripts/own.x", b"CREATE Own[ VOID CREATE Update(FLOAT dt)[] ]".as_slice()),
        ];
        Resources::in_memory(files.into_iter().map(|(path, bytes)| (path.into(), bytes.to_vec())).collect())
    }

    fn app(on: bool) -> (App, Entity) {
        let mut app = App::new();
        app.add_module(kit_resource::ResourceModule { root: ".".into() })
            .add_module(kit_scene::SceneModule)
            .add_module(kit_input::InputModule)
            .add_module(kit_gamesys::GameSysModule)
            .add_module(GrassModule)
            .add_module(kit_script::ScriptModule);
        app.world.insert_resource(resources(on));
        let owner = kit_scene::spawn_node(&mut app.world, "Owner", Transform::IDENTITY);
        app.world.insert(owner, Script::new("scripts/own.x"));
        let mut extra = ExtraData::default();
        extra.0.insert("grass".into(), serde_json::json!({"rows": 2, "columns": 3, "spacing": 1.0}));
        app.world.insert(owner, extra);
        (app, owner)
    }

    #[test]
    fn older_grass_circuit_still_runs_with_x_scripts() {
        let (mut app, owner) = app(true);
        let current = resources(true);
        let legacy = current
            .list_all()
            .into_iter()
            .map(|path| {
                let mut contents = current.read_bytes(&path).unwrap();
                let legacy_path = match path.as_str() {
                    FIELD_SCRIPT => LEGACY_FIELD_SCRIPT.to_owned(),
                    WIND => LEGACY_WIND.to_owned(),
                    CLUMP => {
                        contents = String::from_utf8(contents).unwrap().replace(WIND, LEGACY_WIND).into_bytes();
                        path
                    }
                    _ => path,
                };
                (legacy_path, contents)
            })
            .collect();
        app.world.insert_resource(Resources::in_memory(legacy));
        app.update(0.1);
        let controller = app.world.get::<Children>(owner).unwrap().0[0];
        assert_eq!(app.world.get::<Script>(controller).unwrap().path, LEGACY_FIELD_SCRIPT);
        assert_eq!(app.world.get::<Children>(controller).unwrap().0.len(), 6);
        assert!(app.world.resource::<Console>().lines().is_empty());
    }

    #[test]
    fn component_runs_scripts_without_replacing_owner_and_cleans_up() {
        let (mut app, owner) = app(true);
        app.update(0.1);
        let controller = app.world.get::<Children>(owner).unwrap().0[0];
        assert_eq!(app.world.get::<Children>(controller).unwrap().0.len(), 6);
        assert_eq!(app.world.get::<Script>(owner).unwrap().path, "scripts/own.x");
        let clump = app.world.get::<Children>(controller).unwrap().0[0];
        let card = app.world.get::<Children>(clump).unwrap().0[0];
        assert_eq!(app.world.get::<kit_gamesys::Model>(card).unwrap().fragment_shader, SHADER);
        app.update(0.1);
        let before = app.world.get::<Transform>(clump).unwrap().rotation;
        app.update(0.25);
        assert_ne!(before, app.world.get::<Transform>(clump).unwrap().rotation);
        assert!(app.world.resource::<Console>().lines().is_empty());

        app.world.get_mut::<ExtraData>(owner).unwrap().0.get_mut("grass").unwrap()["rows"] = 1.into();
        app.update(0.1);
        assert!(!app.world.is_alive(controller));
        let replacement = app.world.get::<Children>(owner).unwrap().0[0];
        assert_eq!(app.world.get::<Children>(replacement).unwrap().0.len(), 3);
        app.world.get_mut::<ExtraData>(owner).unwrap().0.remove("grass");
        app.update(0.1);
        assert!(!app.world.is_alive(replacement));
        assert!(app.world.get::<Children>(owner).is_none());
    }

    #[test]
    fn model_grass_covers_mesh_and_updates_when_scale_changes() {
        let (mut app, owner) = app(true);
        app.world.insert(owner, Model { mesh: MeshKind::Cube, ..Default::default() });
        app.world.get_mut::<Transform>(owner).unwrap().scale = glam::Vec3::new(4.0, 2.0, 3.0);
        kit_scene::propagate_transforms(&mut app.world);
        app.update(0.1);
        let controller = app.world.get::<Children>(owner).unwrap().0[0];
        let clumps = app.world.get::<Children>(controller).unwrap().0.clone();
        assert!(clumps.len() > 40 && clumps.len() < 256, "{}", clumps.len());
        let mut faces = [false; 6];
        for clump in clumps {
            let p = app.world.get::<Transform>(clump).unwrap().translation;
            for axis in 0..3 {
                if (p[axis] - 0.5).abs() < 1e-5 {
                    faces[axis * 2] = true;
                }
                if (p[axis] + 0.5).abs() < 1e-5 {
                    faces[axis * 2 + 1] = true;
                }
            }
        }
        assert!(faces.into_iter().all(|face| face), "{faces:?}");
        app.world.get_mut::<Transform>(owner).unwrap().scale *= 2.0;
        kit_scene::propagate_transforms(&mut app.world);
        app.update(0.1);
        assert!(!app.world.is_alive(controller));
        let replacement = app.world.get::<Children>(owner).unwrap().0[0];
        assert!(app.world.get::<Children>(replacement).unwrap().0.len() > 100);
        assert!(app.world.resource::<Console>().lines().is_empty());
    }

    #[test]
    fn grass_length_changes_blade_height_for_fields_and_models() {
        for mesh in [false, true] {
            let (mut app, owner) = app(true);
            if mesh {
                app.world.insert(owner, Model { mesh: MeshKind::Sphere, ..Default::default() });
            }
            app.update(0.1);
            let controller = app.world.get::<Children>(owner).unwrap().0[0];
            let clump = app.world.get::<Children>(controller).unwrap().0[0];
            let before = *app.world.get::<Transform>(clump).unwrap();
            app.world.get_mut::<ExtraData>(owner).unwrap().0.get_mut("grass").unwrap()["length"] =
                serde_json::json!(2.0);
            app.update(0.1);
            let controller = app.world.get::<Children>(owner).unwrap().0[0];
            let clump = app.world.get::<Children>(controller).unwrap().0[0];
            let after = *app.world.get::<Transform>(clump).unwrap();
            assert!((after.scale.y - before.scale.y * 2.0).abs() < 1e-5);
            assert!((after.scale.x - before.scale.x).abs() < 1e-5);
            assert!((after.scale.z - before.scale.z).abs() < 1e-5);
            assert!((after.translation - before.translation).length() < 1e-5);
            assert!(app.world.resource::<Console>().lines().is_empty());
        }
    }

    #[test]
    fn terrain_grass_covers_and_updates_the_surface() {
        let (mut app, owner) = app(true);
        let mut terrain = Terrain::flat(8.0, 3);
        terrain.heights.fill(2.0);
        app.world.insert(owner, terrain);
        app.world.insert(owner, Model { mesh: MeshKind::Cube, ..Default::default() });
        app.update(0.1);
        let controller = app.world.get::<Children>(owner).unwrap().0[0];
        let grass = app.world.get::<kit_render::TerrainGrass>(controller).unwrap();
        assert_eq!(grass.terrain, owner);
        assert_eq!(grass.spacing, 1.0);
        assert_eq!(grass.length, 1.0);
        assert!(app.world.get::<Children>(controller).is_none());
        drop(grass);
        app.world.get_mut::<Terrain>(owner).unwrap().heights.fill(3.0);
        app.world.get_mut::<ExtraData>(owner).unwrap().0.get_mut("grass").unwrap()["length"] = 2.0.into();
        app.update(0.1);
        assert!(!app.world.is_alive(controller));
        let replacement = app.world.get::<Children>(owner).unwrap().0[0];
        let grass = app.world.get::<kit_render::TerrainGrass>(replacement).unwrap();
        assert_eq!(grass.length, 2.0);
        assert!(app.world.resource::<Console>().lines().is_empty());
    }

    #[test]
    fn default_terrain_grass_spawns_and_cleans_up() {
        let (mut app, owner) = app(true);
        app.world.insert(owner, Terrain::default());
        app.update(0.1);
        let controller = app.world.get::<Children>(owner).unwrap().0[0];
        assert!(app.world.get::<kit_render::TerrainGrass>(controller).is_some());
        assert!(app.world.get::<Children>(controller).is_none());
        app.update(0.1);
        assert!(app.world.resource::<Console>().lines().is_empty());
        reset(&mut app.world);
        assert!(!app.world.is_alive(controller));
    }

    #[test]
    fn longer_grass_sways_more_on_each_surface() {
        for surface in 0..2 {
            let mut sway = Vec::new();
            for length in [1.0, 2.0] {
                let (mut app, owner) = app(true);
                app.world.get_mut::<Transform>(owner).unwrap().scale = glam::Vec3::new(2.0, 1.0, 0.5);
                match surface {
                    1 => {
                        app.world.insert(owner, Model { mesh: MeshKind::Cube, ..Default::default() });
                    }
                    _ => {}
                }
                app.world.get_mut::<ExtraData>(owner).unwrap().0.get_mut("grass").unwrap()["length"] = length.into();
                kit_scene::propagate_transforms(&mut app.world);
                app.update(0.1);
                let controller = app.world.get::<Children>(owner).unwrap().0[0];
                let clump = app.world.get::<Children>(controller).unwrap().0[0];
                let base = app.world.get::<Transform>(clump).unwrap().rotation;
                app.update(0.1);
                let animated = app.world.get::<Transform>(clump).unwrap().rotation;
                sway.push(base.angle_between(animated));
                assert!(app.world.resource::<Console>().lines().is_empty());
            }
            assert!(sway[0] > 0.001 && sway[1] > sway[0] * 1.5, "surface {surface}: {sway:?}");
        }
    }

    #[test]
    fn disabled_missing_and_stopped_circuits_do_not_spawn() {
        let (mut disabled, owner) = app(false);
        disabled.update(0.1);
        assert!(disabled.world.get::<Children>(owner).is_none());

        let (mut missing, owner) = app(true);
        missing.world.insert_resource(Resources::in_memory(HashMap::new()));
        missing.update(0.1);
        assert!(missing.world.get::<Children>(owner).is_none());

        let (mut stopped, owner) = app(true);
        stopped.update(0.1);
        assert!(stopped.world.get::<Children>(owner).is_some());
        stopped.mode = RunMode::Edit;
        stopped.update(0.1);
        assert!(stopped.world.get::<Children>(owner).is_none());
        stopped.mode = RunMode::Play;
        stopped.world.insert_resource(resources(false));
        stopped.update(0.1);
        assert!(stopped.world.get::<Children>(owner).is_none());
    }
}
