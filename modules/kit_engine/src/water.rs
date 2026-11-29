//! Play-only runtime bridge for the Shaders Circuit's Water component.

use std::collections::HashSet;

use kit_core::{App, Module, Stage};
use kit_ecs::{Entity, World};
use kit_gamesys::ExtraData;
use kit_resource::Resources;
use kit_scene::Transform;

#[derive(Default)]
struct WaterRuntime {
    enabled: Option<bool>,
    played: bool,
    owners: HashSet<Entity>,
}

pub struct WaterModule;

impl Module for WaterModule {
    fn name(&self) -> &'static str {
        "shader_water"
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &["gamesys", "scene"]
    }

    fn build(&self, app: &mut App) {
        app.world.insert_resource(WaterRuntime::default());
        app.add_play_system(Stage::PreUpdate, "shader_water", update);
        app.add_system(Stage::Last, "shader_water_stop", stop);
    }
}

fn read(value: &serde_json::Value) -> Option<kit_render::Water> {
    let fields = value.as_object()?;
    let number = |key: &str, default: f64, min: f64, max: f64| {
        fields.get(key).and_then(|v| v.as_f64()).filter(|v| v.is_finite()).unwrap_or(default).clamp(min, max) as f32
    };
    let shore_color = fields
        .get("shore_color")
        .and_then(|v| v.as_str())
        .and_then(|s| s.strip_prefix('#'))
        .filter(|s| s.len() == 6 && s.is_ascii())
        .and_then(|s| u32::from_str_radix(s, 16).ok())
        .map(|rgb| [((rgb >> 16) & 255) as f32 / 255.0, ((rgb >> 8) & 255) as f32 / 255.0, (rgb & 255) as f32 / 255.0])
        .unwrap_or([0.85, 1.0, 0.95]);
    Some(kit_render::Water {
        width: number("width", 10.0, 0.1, 1000.0),
        depth: number("depth", 10.0, 0.1, 1000.0),
        wave_height: number("wave_height", 0.15, 0.0, 2.0),
        wave_speed: number("wave_speed", 1.0, 0.0, 5.0),
        opacity: number("opacity", 0.75, 0.0, 1.0),
        shore_width: number("shore_width", 1.0, 0.0, 20.0),
        shore_strength: number("shore_strength", 0.8, 0.0, 1.0),
        shore_color,
    })
}

fn update(world: &mut World) {
    let Some(mut runtime) = world.remove_resource::<WaterRuntime>() else { return };
    runtime.played = true;
    let enabled = *runtime.enabled.get_or_insert_with(|| {
        world.try_resource::<Resources>().is_some_and(|res| crate::grass::shader_circuit_enabled(&res))
    });
    let wanted: Vec<_> = if enabled {
        world
            .query::<(ExtraData, Transform)>()
            .into_iter()
            .filter(|e| kit_gamesys::component_enabled(world, *e, "water"))
            .filter_map(|e| Some((e, read(world.get::<ExtraData>(e)?.0.get("water")?)?)))
            .collect()
    } else {
        Vec::new()
    };
    let owners: HashSet<_> = wanted.iter().map(|(e, _)| *e).collect();
    for owner in runtime.owners.difference(&owners) {
        world.remove::<kit_render::Water>(*owner);
    }
    for (owner, water) in wanted {
        world.insert(owner, water);
    }
    runtime.owners = owners;
    world.insert_resource(runtime);
}

fn stop(world: &mut World) {
    let Some(mut runtime) = world.remove_resource::<WaterRuntime>() else { return };
    if std::mem::take(&mut runtime.played) {
        world.insert_resource(runtime);
    } else {
        clear(world, runtime);
    }
}

fn clear(world: &mut World, runtime: WaterRuntime) {
    for owner in runtime.owners {
        world.remove::<kit_render::Water>(owner);
    }
    world.insert_resource(WaterRuntime::default());
}

pub fn reset(world: &mut World) {
    if let Some(runtime) = world.remove_resource::<WaterRuntime>() {
        clear(world, runtime);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(enabled: bool) -> (App, Entity) {
        let mut app = App::new();
        app.add_module(kit_resource::ResourceModule { root: ".".into() })
            .add_module(kit_scene::SceneModule)
            .add_module(kit_gamesys::GameSysModule)
            .add_module(WaterModule);
        let lock = format!(
            "version = 1\n[[circuit]]\nid = 'kit.shader'\nversion = '{}'\nenabled = {enabled}\n",
            crate::grass::tests::shader_circuit_version()
        );
        app.world.insert_resource(Resources::in_memory(
            [
                ("circuits.lock".into(), lock.into_bytes()),
                (
                    "circuits/kit.shader/circuit.toml".into(),
                    include_bytes!("../../../circuit/shaders/circuit.toml").to_vec(),
                ),
            ]
            .into_iter()
            .collect(),
        ));
        let owner = kit_scene::spawn_node(&mut app.world, "Lake", Transform::IDENTITY);
        let mut extra = ExtraData::default();
        extra.0.insert("water".into(), serde_json::json!({}));
        app.world.insert(owner, extra);
        (app, owner)
    }

    #[test]
    fn water_follows_component_changes_and_cleans_up() {
        let (mut app, owner) = app(true);
        app.update(0.1);
        assert_eq!(app.world.get::<kit_render::Water>(owner).unwrap().width, 10.0);
        app.world.get_mut::<ExtraData>(owner).unwrap().0.get_mut("water").unwrap()["wave_height"] = 0.5.into();
        app.world.get_mut::<ExtraData>(owner).unwrap().0.get_mut("water").unwrap()["shore_width"] = 2.0.into();
        app.world.get_mut::<ExtraData>(owner).unwrap().0.get_mut("water").unwrap()["shore_strength"] = 0.25.into();
        app.world.get_mut::<ExtraData>(owner).unwrap().0.get_mut("water").unwrap()["shore_color"] = "#ff0080".into();
        app.update(0.1);
        let water = app.world.get::<kit_render::Water>(owner).unwrap();
        assert_eq!(water.wave_height, 0.5);
        assert_eq!(water.shore_width, 2.0);
        assert_eq!(water.shore_strength, 0.25);
        assert_eq!(water.shore_color, [1.0, 0.0, 128.0 / 255.0]);
        drop(water);
        app.world.get_mut::<ExtraData>(owner).unwrap().0.remove("water");
        app.update(0.1);
        assert!(app.world.get::<kit_render::Water>(owner).is_none());
        app.world.get_mut::<ExtraData>(owner).unwrap().0.insert("water".into(), serde_json::json!({}));
        app.update(0.1);
        reset(&mut app.world);
        assert!(app.world.get::<kit_render::Water>(owner).is_none());
    }

    #[test]
    fn disabled_circuit_has_no_water() {
        let (mut app, owner) = app(false);
        app.update(0.1);
        assert!(app.world.get::<kit_render::Water>(owner).is_none());
    }
}
