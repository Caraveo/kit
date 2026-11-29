//! Builds `examples/shadow-volumes/main.kscene`, the stencil shadow-volume
//! test scene: moving sun, orbiting and static point lights, sweeping
//! spotlights, walking articulated figures, rotating geometry, buildings
//! (house, tower, arcade, pergola), terrain, an open sign (two-sided
//! volumes), a glass pane (transparent fallback) and a camera that flies in
//! and out of shadow volumes.
//!
//! `cargo run -p kit_shadow --example shadow_demo_scene [-- path/to/main.kscene]`

use glam::{Quat, Vec3, Vec4};
use kit_ecs::{Entity, World};
use kit_gamesys::{
    Camera, FieldValue, Light, LightKind, MeshKind, Model, SceneShadowTechnique, Script, ShadowCaster, ShadowSettings,
    ShadowTechnique, SoftShadow, Terrain,
};
use kit_scene::Transform;

fn node(w: &mut World, name: &str, parent: Option<Entity>, t: Transform) -> Entity {
    let e = kit_scene::spawn_node(w, name, t);
    if let Some(p) = parent {
        kit_scene::set_parent(w, e, p);
    }
    e
}

fn block(
    w: &mut World,
    name: &str,
    parent: Option<Entity>,
    mesh: MeshKind,
    at: Vec3,
    size: Vec3,
    color: Vec4,
) -> Entity {
    let e = node(w, name, parent, Transform { translation: at, scale: size, ..Transform::IDENTITY });
    w.insert(e, Model { mesh, color, ..Default::default() });
    e
}

fn script(w: &mut World, e: Entity, path: &str, values: &[(&str, f64)]) {
    let mut s = Script::new(path);
    for (k, v) in values {
        s.values.insert((*k).into(), FieldValue::Float(*v));
    }
    w.insert(e, s);
}

fn light(kind: LightKind, color: Vec3, intensity: f32, range: f32) -> Light {
    let mut l = Light { kind, color, intensity, range, cone_angle: 50.0, ..Default::default() };
    // Volumes come from the scene default; set explicitly so the scene also
    // reads well without the settings object.
    l.shadow.technique = ShadowTechnique::Volume;
    l
}

fn main() -> anyhow::Result<()> {
    let out = std::env::args().nth(1).unwrap_or_else(|| "examples/shadow-volumes/main.kscene".into());
    let mut w = World::new();
    let stone = Vec4::new(0.82, 0.78, 0.72, 1.0);
    let brick = Vec4::new(0.74, 0.46, 0.40, 1.0);
    let roof = Vec4::new(0.36, 0.30, 0.42, 1.0);
    let wood = Vec4::new(0.58, 0.44, 0.32, 1.0);
    let accent = Vec4::new(0.76, 0.66, 1.0, 1.0);

    // Scene-wide shadow settings.
    let settings = node(&mut w, "Shadow Settings", None, Transform::IDENTITY);
    w.insert(settings, ShadowSettings { technique: SceneShadowTechnique::Volume, ..Default::default() });

    // Terrain: hills around a flat plaza.
    let mut terrain = Terrain::flat(80.0, 65);
    terrain.generate(5, 3.0, 0.5);
    let res = terrain.resolution as usize;
    for z in 0..res {
        for x in 0..res {
            let p = glam::Vec2::new(x as f32, z as f32) / (res - 1) as f32 * 80.0 - glam::Vec2::splat(40.0);
            let t = ((p.length() - 18.0) / 10.0).clamp(0.0, 1.0);
            let fade = t * t * (3.0 - 2.0 * t);
            terrain.heights[z * res + x] *= fade;
        }
    }
    let ground = node(&mut w, "Terrain", None, Transform::IDENTITY);
    w.insert(ground, terrain);

    // Sun on a slowly turning pivot (moving directional light).
    let sun_pivot = node(&mut w, "Sun Pivot", None, Transform::IDENTITY);
    script(&mut w, sun_pivot, "scripts/Orbit.x", &[("Speed", 6.0)]);
    let sun = node(
        &mut w,
        "Sun",
        Some(sun_pivot),
        Transform { rotation: Quat::from_rotation_x(-0.85), ..Transform::IDENTITY },
    );
    let mut sun_light = light(LightKind::Directional, Vec3::new(1.0, 0.95, 0.88), 1.0, 10.0);
    sun_light.shadow.intensity = 0.9;
    w.insert(sun, sun_light);

    // House: four walls with a door and windows, a gabled roof.
    let house = node(&mut w, "House", None, Transform::from_xyz(-7.0, 0.0, -5.0));
    for (name, at, size) in [
        ("Back wall", Vec3::new(0.0, 1.5, -3.0), Vec3::new(6.0, 3.0, 0.3)),
        ("Left wall", Vec3::new(-3.0, 1.5, 0.0), Vec3::new(0.3, 3.0, 6.0)),
        ("Right wall", Vec3::new(3.0, 1.5, 0.0), Vec3::new(0.3, 3.0, 6.0)),
        ("Front wall left", Vec3::new(-2.0, 1.5, 3.0), Vec3::new(2.0, 3.0, 0.3)),
        ("Front wall right", Vec3::new(2.0, 1.5, 3.0), Vec3::new(2.0, 3.0, 0.3)),
        ("Lintel", Vec3::new(0.0, 2.6, 3.0), Vec3::new(2.0, 0.8, 0.3)),
    ] {
        block(&mut w, name, Some(house), MeshKind::Cube, at, size, brick);
    }
    for (i, z) in [-1.5f32, 1.5].into_iter().enumerate() {
        // Window frames punched through the side walls (sill + head).
        block(
            &mut w,
            &format!("Window sill {i}"),
            Some(house),
            MeshKind::Cube,
            Vec3::new(3.0, 1.0, z),
            Vec3::new(0.4, 0.15, 1.2),
            stone,
        );
    }
    for (side, angle) in [(-1.0f32, 0.62f32), (1.0, -0.62)] {
        let slab = node(
            &mut w,
            "Roof slab",
            Some(house),
            Transform {
                translation: Vec3::new(side * 1.6, 3.95, 0.0),
                rotation: Quat::from_rotation_z(angle),
                scale: Vec3::new(3.9, 0.18, 6.8),
            },
        );
        w.insert(slab, Model { mesh: MeshKind::Cube, color: roof, ..Default::default() });
    }
    // A lamp inside the house: light spills only through the door and windows.
    let indoor = node(&mut w, "Indoor Lamp", Some(house), Transform::from_xyz(0.0, 2.2, 0.0));
    w.insert(indoor, light(LightKind::Point, Vec3::new(1.0, 0.75, 0.45), 1.6, 9.0));

    // Tower with a pyramid roof.
    let tower = node(&mut w, "Tower", None, Transform::from_xyz(8.0, 0.0, -8.0));
    block(
        &mut w,
        "Tower body",
        Some(tower),
        MeshKind::Cylinder,
        Vec3::new(0.0, 3.0, 0.0),
        Vec3::new(2.4, 6.0, 2.4),
        stone,
    );
    block(
        &mut w,
        "Tower roof",
        Some(tower),
        MeshKind::Pyramid,
        Vec3::new(0.0, 6.8, 0.0),
        Vec3::new(3.0, 1.8, 3.0),
        roof,
    );

    // Arcade: columns and a long roof the camera flies under.
    let arcade = node(&mut w, "Arcade", None, Transform::from_xyz(9.0, 0.0, 4.0));
    for k in 0..5 {
        let z = -6.0 + k as f32 * 3.0;
        block(
            &mut w,
            &format!("Column {k}a"),
            Some(arcade),
            MeshKind::Cylinder,
            Vec3::new(-1.6, 1.6, z),
            Vec3::new(0.45, 3.2, 0.45),
            stone,
        );
        block(
            &mut w,
            &format!("Column {k}b"),
            Some(arcade),
            MeshKind::Cylinder,
            Vec3::new(1.6, 1.6, z),
            Vec3::new(0.45, 3.2, 0.45),
            stone,
        );
    }
    block(
        &mut w,
        "Arcade roof",
        Some(arcade),
        MeshKind::Cube,
        Vec3::new(0.0, 3.35, 0.0),
        Vec3::new(4.2, 0.3, 13.5),
        roof,
    );

    // Pergola: open slats cast striped, overlapping shadows.
    let pergola = node(&mut w, "Pergola", None, Transform::from_xyz(-6.0, 0.0, 6.0));
    for (x, z) in [(-2.0f32, -2.0f32), (2.0, -2.0), (-2.0, 2.0), (2.0, 2.0)] {
        block(&mut w, "Post", Some(pergola), MeshKind::Cube, Vec3::new(x, 1.4, z), Vec3::new(0.25, 2.8, 0.25), wood);
    }
    for k in 0..9 {
        let x = -2.2 + k as f32 * 0.55;
        block(
            &mut w,
            &format!("Slat {k}"),
            Some(pergola),
            MeshKind::Cube,
            Vec3::new(x, 2.9, 0.0),
            Vec3::new(0.18, 0.18, 4.8),
            wood,
        );
    }

    // Rotating geometry on a pedestal.
    block(&mut w, "Pedestal", None, MeshKind::Cylinder, Vec3::new(0.0, 0.5, 0.0), Vec3::new(1.6, 1.0, 1.6), stone);
    let torus =
        block(&mut w, "Spinning torus", None, MeshKind::Torus, Vec3::new(0.0, 2.4, 0.0), Vec3::splat(1.8), accent);
    script(&mut w, torus, "scripts/Tumble.x", &[("Speed", 35.0)]);
    let cube = block(
        &mut w,
        "Tumbling cube",
        None,
        MeshKind::Cube,
        Vec3::new(3.0, 1.8, 2.5),
        Vec3::splat(1.0),
        Vec4::new(0.95, 0.6, 0.8, 1.0),
    );
    script(&mut w, cube, "scripts/Tumble.x", &[("Speed", 60.0)]);

    // Two walking figures on circular paths (articulated, animated limbs).
    for (i, (radius, speed, color)) in
        [(5.0f32, 14.0f64, Vec4::new(0.5, 0.7, 1.0, 1.0)), (13.0, -9.0, Vec4::new(1.0, 0.75, 0.4, 1.0))]
            .into_iter()
            .enumerate()
    {
        let pivot = node(&mut w, &format!("Walker {i} path"), None, Transform::IDENTITY);
        script(&mut w, pivot, "scripts/Orbit.x", &[("Speed", speed)]);
        let facing = if speed > 0.0 { std::f32::consts::PI } else { 0.0 };
        let root = node(
            &mut w,
            &format!("Walker {i}"),
            Some(pivot),
            Transform {
                translation: Vec3::new(radius, 0.0, 0.0),
                rotation: Quat::from_rotation_y(facing),
                ..Transform::IDENTITY
            },
        );
        block(&mut w, "Torso", Some(root), MeshKind::Cube, Vec3::new(0.0, 1.35, 0.0), Vec3::new(0.6, 0.8, 0.35), color);
        block(&mut w, "Head", Some(root), MeshKind::Sphere, Vec3::new(0.0, 2.0, 0.0), Vec3::splat(0.42), color);
        for (side, phase) in [(-1.0f32, 0.0f64), (1.0, std::f64::consts::PI)] {
            let hip = node(&mut w, "Hip", Some(root), Transform::from_xyz(side * 0.17, 0.95, 0.0));
            script(&mut w, hip, "scripts/Swing.x", &[("Amplitude", 32.0), ("Rate", 5.0), ("Phase", phase)]);
            block(
                &mut w,
                "Leg",
                Some(hip),
                MeshKind::Cylinder,
                Vec3::new(0.0, -0.45, 0.0),
                Vec3::new(0.2, 0.9, 0.2),
                color,
            );
            let shoulder = node(&mut w, "Shoulder", Some(root), Transform::from_xyz(side * 0.42, 1.65, 0.0));
            script(
                &mut w,
                shoulder,
                "scripts/Swing.x",
                &[("Amplitude", 28.0), ("Rate", 5.0), ("Phase", phase + std::f64::consts::PI)],
            );
            block(
                &mut w,
                "Arm",
                Some(shoulder),
                MeshKind::Cylinder,
                Vec3::new(0.0, -0.35, 0.0),
                Vec3::new(0.15, 0.7, 0.15),
                color,
            );
        }
    }

    // Orbiting coloured lamps (moving point lights with overlapping volumes).
    let lamps = node(&mut w, "Lamp Ring", None, Transform::from_xyz(0.0, 0.0, 0.0));
    script(&mut w, lamps, "scripts/Orbit.x", &[("Speed", -20.0)]);
    for (i, color) in [Vec3::new(1.0, 0.3, 0.35), Vec3::new(0.3, 0.6, 1.0)].into_iter().enumerate() {
        let a = i as f32 * std::f32::consts::PI;
        let lamp = node(
            &mut w,
            &format!("Orbiting Lamp {i}"),
            Some(lamps),
            Transform::from_xyz(a.cos() * 3.2, 3.2, a.sin() * 3.2),
        );
        w.insert(lamp, light(LightKind::Point, color, 1.8, 11.0));
        block(&mut w, "Bulb", Some(lamp), MeshKind::Sphere, Vec3::ZERO, Vec3::splat(0.25), color.extend(1.0));
        // The bulb must not shadow its own light.
        let bulb = kit_scene::children(&w, lamp)[0];
        w.get_mut::<Model>(bulb).unwrap().unlit = true;
        w.insert(bulb, ShadowCaster { cast: false, ..Default::default() });
    }

    // Spotlights on poles; one sweeps, one is soft (area light).
    for (i, at, yaw, sweep, color) in [
        (0, Vec3::new(-12.0, 6.0, 12.0), -45.0f64, true, Vec3::new(1.0, 0.95, 0.8)),
        (1, Vec3::new(12.0, 6.0, -1.0), 90.0, false, Vec3::new(0.7, 1.0, 0.75)),
    ] {
        block(
            &mut w,
            "Pole",
            None,
            MeshKind::Cylinder,
            Vec3::new(at.x, at.y * 0.5, at.z),
            Vec3::new(0.2, at.y, 0.2),
            stone,
        );
        let spot = node(
            &mut w,
            &format!("Spot {i}"),
            None,
            Transform {
                translation: at + Vec3::Y * 0.3,
                rotation: Quat::from_euler(glam::EulerRot::XYZ, -0.95, (yaw as f32).to_radians(), 0.0),
                ..Transform::IDENTITY
            },
        );
        let mut l = light(LightKind::Spot, color, 2.2, 26.0);
        l.cone_angle = 55.0;
        if !sweep {
            l.shadow.soft = SoftShadow { enabled: true, light_size: 0.8, samples: 4 };
        }
        w.insert(spot, l);
        if sweep {
            script(&mut w, spot, "scripts/SpotSweep.x", &[("Pitch", -55.0), ("Yaw", yaw), ("Range", 30.0)]);
        }
    }

    // An open quad (sign board): open meshes cast two-sided volumes.
    let sign = node(
        &mut w,
        "Sign",
        None,
        Transform {
            translation: Vec3::new(-2.0, 2.2, 10.0),
            rotation: Quat::from_rotation_y(0.4),
            scale: Vec3::new(3.0, 1.6, 1.0),
        },
    );
    w.insert(sign, Model { mesh: MeshKind::Quad, color: Vec4::new(0.95, 0.9, 0.55, 1.0), ..Default::default() });
    block(&mut w, "Sign post", None, MeshKind::Cylinder, Vec3::new(-2.0, 0.7, 10.0), Vec3::new(0.15, 1.4, 0.15), wood);
    // A glass pane: transparent, so it keeps other techniques and casts no volume.
    block(
        &mut w,
        "Glass pane",
        None,
        MeshKind::Cube,
        Vec3::new(4.5, 1.2, 8.0),
        Vec3::new(2.4, 2.4, 0.08),
        Vec4::new(0.6, 0.85, 1.0, 0.35),
    );

    // The camera tours the plaza, in and out of the arcade's shadow volume.
    let camera = node(&mut w, "Camera", None, Transform::from_xyz(10.0, 3.0, 0.0));
    w.insert(camera, Camera::perspective());
    script(&mut w, camera, "scripts/CameraTour.x", &[("Radius", 10.0), ("Speed", 0.12)]);

    kit_scene::propagate_transforms(&mut w);
    let file = kit_gamesys::save_scene(&w);
    std::fs::write(&out, file.to_json())?;
    println!("wrote {out}: {} entities", file.entities.len());
    Ok(())
}
