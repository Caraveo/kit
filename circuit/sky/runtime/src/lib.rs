//! Optional Sky Circuit runtime. It is inert unless `kit_sky` is enabled.

use glam::Vec3;
use kit_core::{App, Module, Stage, Time};
use kit_ecs::{Entity, World};
use kit_gamesys::ExtraData;
use kit_render::SkyFrame;
use serde::Deserialize;

pub const CIRCUIT_ID: &str = "kit_sky";
pub const COMPONENT: &str = "sky";

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Sky {
    pub mode: String,
    pub top: String,
    pub horizon: String,
    pub bottom: String,
    pub time_of_day: f32,
    pub day_speed: f32,
    pub stars: f32,
    pub intensity: f32,
}

impl Default for Sky {
    fn default() -> Self {
        Self {
            mode: "procedural".into(),
            top: "#14346e".into(),
            horizon: "#9bb9e8".into(),
            bottom: "#080d1b".into(),
            time_of_day: 0.35,
            day_speed: 0.0,
            stars: 0.35,
            intensity: 1.0,
        }
    }
}

pub struct SkyModule;

impl Module for SkyModule {
    fn name(&self) -> &'static str {
        "sky"
    }
    fn dependencies(&self) -> &'static [&'static str] {
        &["gamesys"]
    }
    fn build(&self, app: &mut App) {
        app.world.insert_resource(SkyState::default());
        app.world.insert_resource(SkyFrame::default());
        app.add_play_system(Stage::PostUpdate, "sky_update", update);
        app.add_system(Stage::Last, "sky_disable", disable_when_stopped);
    }
}

#[derive(Default)]
struct SkyState {
    enabled: Option<bool>,
}

fn enabled_in_lock(text: &str) -> bool {
    let Ok(v) = text.parse::<toml::Table>() else { return false };
    v.get("circuit").and_then(|v| v.as_array()).is_some_and(|list| {
        list.iter().any(|c| {
            c.get("id").and_then(|v| v.as_str()) == Some(CIRCUIT_ID)
                && c.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true)
        })
    })
}

fn read<T: for<'de> Deserialize<'de>>(world: &World, e: Entity) -> Option<T> {
    // A disabled object or Sky component is ignored.
    if !kit_gamesys::component_enabled(world, e, COMPONENT) {
        return None;
    }
    world.get::<ExtraData>(e)?.0.get(COMPONENT).cloned().and_then(|v| serde_json::from_value(v).ok())
}

fn color(s: &str) -> Vec3 {
    let h = s.trim().trim_start_matches('#');
    let n = u32::from_str_radix(h, 16).unwrap_or(0);
    Vec3::new(((n >> 16) & 255) as f32, ((n >> 8) & 255) as f32, (n & 255) as f32) / 255.0
}

fn update(world: &mut World) {
    let cached_enabled = world.resource::<SkyState>().enabled;
    let enabled = match cached_enabled {
        Some(value) => value,
        None => {
            let value = world
                .resource::<kit_resource::Resources>()
                .read_text("circuits.lock")
                .ok()
                .is_some_and(|text| enabled_in_lock(&text));
            world.resource_mut::<SkyState>().enabled = Some(value);
            value
        }
    };
    if !enabled {
        return;
    }
    let Some((_, mut sky)) =
        world.query::<(ExtraData,)>().into_iter().filter_map(|e| read::<Sky>(world, e).map(|s| (e, s))).next()
    else {
        world.resource_mut::<SkyFrame>().enabled = false;
        return;
    };
    let dt = world.resource::<Time>().delta;
    sky.time_of_day = (sky.time_of_day + sky.day_speed * dt / 86400.0).rem_euclid(1.0);
    let angle = sky.time_of_day * std::f32::consts::TAU;
    let calculated_sun = Vec3::new(angle.cos(), angle.sin(), 0.25).normalize_or(Vec3::Y);
    let lights = kit_light::active_lights(world);
    let primary = kit_light::primary(&lights);
    let sun = if primary.color.length_squared() > 0.0 {
        -primary.direction.normalize_or(-calculated_sun)
    } else {
        calculated_sun
    };
    let mode = match sky.mode.as_str() {
        "space" => 2,
        "gradient" => 1,
        _ => 0,
    };
    *world.resource_mut::<SkyFrame>() = SkyFrame {
        enabled: true,
        top: color(&sky.top),
        horizon: color(&sky.horizon),
        bottom: color(&sky.bottom),
        sun_direction: sun,
        sun_color: if primary.color.length_squared() > 0.0 { primary.color } else { Vec3::ONE },
        stars: if mode == 1 { 0.0 } else { sky.stars },
        intensity: sky.intensity.max(0.0),
        mode,
    };
}

fn disable_when_stopped(world: &mut World) {
    if world.resource::<Time>().delta <= 0.0 {
        world.resource_mut::<SkyFrame>().enabled = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lock_is_strictly_opt_in() {
        assert!(!enabled_in_lock(""));
        assert!(enabled_in_lock("[[circuit]]\nid='kit_sky'\nenabled=true"));
        assert!(!enabled_in_lock("[[circuit]]\nid='kit_sky'\nenabled=false"));
    }
}
