//! The space backdrop: a starfield, the sun, a ringed gas giant and a small
//! moon, all riding with the camera so they sit at "infinity".

use crate::noise::{Rng, unit, hash32};
use glam::{Quat, Vec3, Vec4};
use kit_ecs::{Entity, World};
use kit_gamesys::{Light, LightKind, MeshKind, Model, ShadowCaster};
use kit_scene::{GlobalTransform, Transform};

pub struct Backdrop {
    pub root: Entity,
    sun: Entity,
    halo: Entity,
}

const STAR_DISTANCE: f32 = 2600.0;

fn sun_direction(world: &World) -> Vec3 {
    // Toward the sun: against the first directional light's beam.
    world
        .storage::<Light>()
        .and_then(|lights| {
            lights.iter().find(|(_, l)| l.kind == LightKind::Directional).and_then(|(e, _)| {
                let g = world.get::<GlobalTransform>(e)?;
                Some(-(g.0.to_scale_rotation_translation().1 * Vec3::NEG_Z))
            })
        })
        .unwrap_or(Vec3::new(0.4, 0.6, 0.3))
        .normalize()
}

impl Backdrop {
    pub fn spawn(world: &mut World, seed: u32, stars: u32) -> Self {
        let root = kit_scene::spawn_node(world, "Space backdrop", Transform::IDENTITY);
        let quiet = ShadowCaster { cast: false, receive: false, ..Default::default() };
        let add = |world: &mut World, name: &str, t: Transform, model: Model| {
            let e = kit_scene::spawn_node(world, name, t);
            world.insert(e, model);
            world.insert(e, quiet);
            kit_scene::set_parent(world, e, root);
            e
        };
        let mut rng = Rng::new(seed ^ 0x57a2);
        for i in 0..stars {
            // Uniform directions on the sphere.
            let z = rng.range(-1.0, 1.0);
            let a = rng.range(0.0, std::f32::consts::TAU);
            let r = (1.0 - z * z).sqrt();
            let dir = Vec3::new(r * a.cos(), z, r * a.sin());
            let bright = rng.next_f32().powf(3.0);
            let size = 2.0 + bright * 9.0;
            let tint = match hash32(i ^ seed) % 6 {
                0 => Vec4::new(0.72, 0.8, 1.0, 1.0),
                1 => Vec4::new(1.0, 0.86, 0.7, 1.0),
                2 => Vec4::new(0.86, 0.78, 1.0, 1.0),
                _ => Vec4::new(1.0, 1.0, 1.0, 1.0),
            };
            let fade = 0.45 + 0.55 * unit(hash32(i.wrapping_mul(7919) ^ seed));
            add(
                world,
                "Star",
                Transform::from_xyz(dir.x, dir.y, dir.z).with_scale(Vec3::splat(size)),
                Model { mesh: MeshKind::Sphere, color: tint * Vec4::new(fade, fade, fade, 1.0), unlit: true, ..Default::default() },
            );
        }
        for star in kit_scene::children(world, root) {
            if let Some(mut t) = world.get_mut::<Transform>(star) {
                t.translation *= STAR_DISTANCE;
            }
        }
        let sun = add(
            world,
            "Sun",
            Transform::IDENTITY.with_scale(Vec3::splat(150.0)),
            Model { mesh: MeshKind::Sphere, color: Vec4::new(1.0, 0.93, 0.78, 1.0), unlit: true, ..Default::default() },
        );
        let halo = add(
            world,
            "Sun halo",
            Transform::IDENTITY.with_scale(Vec3::splat(330.0)),
            Model { mesh: MeshKind::Sphere, color: Vec4::new(1.0, 0.75, 0.45, 0.16), unlit: true, ..Default::default() },
        );
        // The gas giant hangs low on the horizon, lit by the sun.
        let giant_dir = Vec3::new(-0.7, 0.22, -0.68).normalize();
        let giant_at = giant_dir * 2200.0;
        add(
            world,
            "Gas giant",
            Transform::from_xyz(giant_at.x, giant_at.y, giant_at.z).with_scale(Vec3::splat(560.0)),
            Model { mesh: MeshKind::Sphere, color: Vec4::new(0.86, 0.62, 0.52, 1.0), ..Default::default() },
        );
        add(
            world,
            "Gas giant band",
            Transform::from_xyz(giant_at.x, giant_at.y + 30.0, giant_at.z).with_scale(Vec3::new(564.0, 80.0, 564.0)),
            Model { mesh: MeshKind::Sphere, color: Vec4::new(0.62, 0.42, 0.5, 1.0), ..Default::default() },
        );
        add(
            world,
            "Gas giant rings",
            Transform::from_xyz(giant_at.x, giant_at.y, giant_at.z)
                .with_rotation(Quat::from_rotation_z(0.38) * Quat::from_rotation_x(0.22))
                .with_scale(Vec3::new(1450.0, 12.0, 1450.0)),
            Model { mesh: MeshKind::Torus, color: Vec4::new(0.88, 0.8, 0.7, 0.5), ..Default::default() },
        );
        let moon_dir = Vec3::new(0.7, 0.42, -0.58).normalize() * 2300.0;
        add(
            world,
            "Moon",
            Transform::from_xyz(moon_dir.x, moon_dir.y, moon_dir.z).with_scale(Vec3::splat(110.0)),
            Model { mesh: MeshKind::Sphere, color: Vec4::new(0.7, 0.72, 0.78, 1.0), ..Default::default() },
        );
        Self { root, sun, halo }
    }

    /// Keep the backdrop centered on the camera.
    pub fn follow(&self, world: &mut World, camera: Vec3) {
        let sun = sun_direction(world) * 2300.0;
        if let Some(mut t) = world.get_mut::<Transform>(self.root) {
            t.translation = camera;
        }
        for e in [self.sun, self.halo] {
            if let Some(mut t) = world.get_mut::<Transform>(e) {
                t.translation = sun;
            }
        }
    }

    pub fn despawn(self, world: &mut World) {
        kit_scene::despawn_recursive(world, self.root);
    }
}
