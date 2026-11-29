//! Stencil shadow volumes, end to end on the GPU: renders small scenes
//! offscreen and checks which ground pixels lose direct light.
//! Skipped when no Vulkan device (or no depth/stencil format) is available.

use glam::{Mat4, Quat, Vec3, Vec4};
use kit_ecs::{Entity, World};
use kit_gamesys::{Light, LightKind, MeshKind, Model, ShadowCaster, ShadowTechnique};
use kit_graphics::{Gfx, Image, vk};
use kit_render::{Renderer, Target, View};
use kit_scene::Transform;

const SIZE: u32 = 160;

struct Scene {
    world: World,
    lights: Vec<Entity>,
    ground: Entity,
    caster: Entity,
}

fn ground_and_cube(cube_at: Vec3) -> Scene {
    let mut world = World::new();
    let ground = kit_scene::spawn_node(
        &mut world,
        "Ground",
        Transform { translation: Vec3::new(0.0, -0.1, 0.0), scale: Vec3::new(30.0, 0.2, 30.0), ..Transform::IDENTITY },
    );
    world.insert(ground, Model { mesh: MeshKind::Cube, color: Vec4::ONE, ..Default::default() });
    let caster = kit_scene::spawn_node(&mut world, "Cube", Transform::from_xyz(cube_at.x, cube_at.y, cube_at.z));
    world.insert(caster, Model { mesh: MeshKind::Cube, color: Vec4::ONE, ..Default::default() });
    Scene { world, lights: Vec::new(), ground, caster }
}

/// A light whose −Z axis points along `direction`.
fn add_light(scene: &mut Scene, kind: LightKind, at: Vec3, direction: Vec3, range: f32) -> Entity {
    let rotation = Quat::from_rotation_arc(Vec3::NEG_Z, direction.normalize());
    let e = kit_scene::spawn_node(
        &mut scene.world,
        "Light",
        Transform { translation: at, rotation, ..Transform::IDENTITY },
    );
    let mut light = Light { kind, range, cone_angle: 60.0, color: Vec3::ONE, intensity: 1.0, ..Default::default() };
    light.shadow.technique = ShadowTechnique::Volume;
    scene.world.insert(e, light);
    scene.lights.push(e);
    e
}

fn set_technique(scene: &mut Scene, technique: ShadowTechnique) {
    for &e in &scene.lights {
        scene.world.get_mut::<Light>(e).unwrap().shadow.technique = technique;
    }
}

fn camera(eye: Vec3, at: Vec3) -> View {
    let mut v = View::fallback(1.0);
    v.view = glam::camera::rh::view::look_at_mat4(eye, at, Vec3::Y);
    v.camera_pos = eye;
    v.proj = glam::camera::rh::proj::vulkan::perspective(60f32.to_radians(), 1.0, 0.05, 200.0);
    v.post = false;
    v.backdrop = false;
    v.grid = None;
    v
}

struct Gpu {
    gfx: Gfx,
    renderer: Renderer,
    image: Image,
}

impl Gpu {
    fn new() -> Option<Self> {
        let gfx = Gfx::new(None, "kit shadow volume test").ok()?;
        if gfx.caps.depth_stencil_format.is_none() {
            eprintln!("no depth/stencil format: skipped");
            return None;
        }
        let renderer = Renderer::new(&gfx).unwrap();
        let image = Image::new(
            &gfx,
            vk::Extent2D { width: SIZE, height: SIZE },
            vk::Format::R8G8B8A8_UNORM,
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
            vk::SampleCountFlags::TYPE_1,
            "shadow volume test target",
        )
        .unwrap();
        Some(Self { gfx, renderer, image })
    }

    fn render(&mut self, world: &mut World, view: &View) -> Vec<u8> {
        kit_scene::propagate_transforms(world);
        // Several frames: the volume cache, readbacks and frame slots all cycle.
        let mut pixels = Vec::new();
        for frame in 0..3 {
            self.renderer.prepare(&self.gfx, world);
            let target = Target {
                image: self.image.image,
                view: self.image.view,
                extent: vk::Extent2D { width: SIZE, height: SIZE },
                format: vk::Format::R8G8B8A8_UNORM,
            };
            let mut result = Ok(());
            let (gfx, renderer, image) = (&self.gfx, &mut self.renderer, &self.image);
            gfx.one_shot(|cmd| {
                gfx.image_barrier(
                    cmd,
                    image.image,
                    vk::ImageAspectFlags::COLOR,
                    vk::ImageLayout::UNDEFINED,
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                    (vk::PipelineStageFlags::TOP_OF_PIPE, vk::AccessFlags::empty()),
                    (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
                );
                result = renderer.render(gfx, cmd, frame, &target, view, world);
            })
            .unwrap();
            result.unwrap();
            pixels = self.image.read_back(&self.gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).unwrap();
        }
        pixels
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        self.renderer.destroy(&self.gfx);
        self.image.destroy(&self.gfx);
    }
}

/// Brightness of the pixel showing world point `p`.
fn at(pixels: &[u8], view: &View, p: Vec3) -> f32 {
    let clip = view.view_proj() * p.extend(1.0);
    let ndc = clip.truncate() / clip.w;
    let x = ((ndc.x * 0.5 + 0.5) * SIZE as f32) as usize;
    let y = ((ndc.y * 0.5 + 0.5) * SIZE as f32) as usize;
    assert!(x < SIZE as usize && y < SIZE as usize, "{p} is off-screen");
    let i = (y * SIZE as usize + x) * 4;
    (pixels[i] as f32 + pixels[i + 1] as f32 + pixels[i + 2] as f32) / 3.0
}

#[test]
fn directional_volumes_shadow_only_occluded_ground() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut scene = ground_and_cube(Vec3::new(0.0, 1.0, 0.0));
    add_light(&mut scene, LightKind::Directional, Vec3::ZERO, Vec3::new(1.0, -1.0, 0.0), 10.0);
    let view = camera(Vec3::new(-1.0, 7.0, 7.0), Vec3::new(0.5, 0.0, 0.0));
    let shadowed = Vec3::new(1.6, 0.0, 0.0);
    let lit = Vec3::new(-3.0, 0.0, 1.0);
    let with = gpu.render(&mut scene.world, &view);
    set_technique(&mut scene, ShadowTechnique::Disabled);
    let without = gpu.render(&mut scene.world, &view);
    let stats = gpu.renderer.shadow_stats().unwrap();
    println!("{}", stats.summary());
    assert!(at(&with, &view, shadowed) + 25.0 < at(&without, &view, shadowed), "shadowed ground is darker");
    assert!((at(&with, &view, lit) - at(&without, &view, lit)).abs() <= 1.0, "lit ground is unchanged");
    // Ambient survives inside the shadow.
    assert!(at(&with, &view, shadowed) > 3.0, "ambient light remains");
}

#[test]
fn camera_inside_a_shadow_volume_uses_zfail() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut scene = ground_and_cube(Vec3::new(0.0, 3.0, 0.0));
    // A wide roof over the camera.
    *scene.world.get_mut::<Transform>(scene.caster).unwrap() =
        Transform { translation: Vec3::new(0.0, 3.0, 0.0), scale: Vec3::new(8.0, 0.2, 8.0), ..Transform::IDENTITY };
    add_light(&mut scene, LightKind::Directional, Vec3::ZERO, Vec3::new(0.05, -1.0, 0.02), 10.0);
    let view = camera(Vec3::new(0.0, 1.2, 1.5), Vec3::new(0.0, 0.0, -2.0));
    let under_roof = Vec3::new(0.0, 0.0, -1.5);
    let with = gpu.render(&mut scene.world, &view);
    set_technique(&mut scene, ShadowTechnique::Disabled);
    let without = gpu.render(&mut scene.world, &view);
    assert!(at(&with, &view, under_roof) + 25.0 < at(&without, &view, under_roof), "ground under the roof is shadowed");
}

#[test]
fn point_and_spot_lights_extrude_radially() {
    let Some(mut gpu) = Gpu::new() else { return };
    for kind in [LightKind::Point, LightKind::Spot] {
        let mut scene = ground_and_cube(Vec3::new(0.0, 1.0, 0.0));
        let from = Vec3::new(-2.0, 3.0, 0.0);
        add_light(&mut scene, kind, from, Vec3::new(0.5, -1.0, 0.0), 14.0);
        let view = camera(Vec3::new(0.0, 6.0, 8.0), Vec3::new(1.0, 0.0, 0.0));
        // The ray from the light through the cube center meets the ground at x = 1.
        let shadowed = Vec3::new(1.3, 0.0, 0.0);
        let lit = Vec3::new(-2.0, 0.0, 2.0);
        let with = gpu.render(&mut scene.world, &view);
        set_technique(&mut scene, ShadowTechnique::Disabled);
        let without = gpu.render(&mut scene.world, &view);
        assert!(at(&with, &view, shadowed) + 15.0 < at(&without, &view, shadowed), "{kind:?}: shadowed");
        assert!((at(&with, &view, lit) - at(&without, &view, lit)).abs() <= 1.0, "{kind:?}: lit unchanged");
    }
}

#[test]
fn overlapping_lights_shadow_independently() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut scene = ground_and_cube(Vec3::new(0.0, 1.0, 0.0));
    add_light(&mut scene, LightKind::Directional, Vec3::ZERO, Vec3::new(1.0, -1.0, 0.0), 10.0);
    let second = add_light(&mut scene, LightKind::Point, Vec3::new(0.0, 3.0, -2.5), Vec3::NEG_Y, 20.0);
    let view = camera(Vec3::new(-1.0, 8.0, 7.0), Vec3::new(0.5, 0.0, 0.0));
    let both = gpu.render(&mut scene.world, &view);
    scene.world.get_mut::<Light>(second).unwrap().shadow.technique = ShadowTechnique::Disabled;
    let only_sun = gpu.render(&mut scene.world, &view);
    // Behind the cube from the point light (towards +z), lit by the sun.
    let lamp_shadow = Vec3::new(0.0, 0.0, 1.6);
    assert!(at(&both, &view, lamp_shadow) + 10.0 < at(&only_sun, &view, lamp_shadow), "second light's shadow");
    let sun_shadow = Vec3::new(1.6, 0.0, 0.0);
    assert!(at(&both, &view, sun_shadow) <= at(&only_sun, &view, sun_shadow) + 1.0);
    assert_eq!(gpu.renderer.shadow_stats().unwrap().volume_lights, 1);
}

#[test]
fn receive_and_layer_settings_are_respected() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut scene = ground_and_cube(Vec3::new(0.0, 1.0, 0.0));
    let sun = add_light(&mut scene, LightKind::Directional, Vec3::ZERO, Vec3::new(1.0, -1.0, 0.0), 10.0);
    let view = camera(Vec3::new(-1.0, 7.0, 7.0), Vec3::new(0.5, 0.0, 0.0));
    let shadowed = Vec3::new(1.6, 0.0, 0.0);
    let reference = gpu.render(&mut scene.world, &view);
    let ground = scene.ground;
    scene.world.insert(ground, ShadowCaster { receive: false, ..Default::default() });
    let not_receiving = gpu.render(&mut scene.world, &view);
    assert!(at(&not_receiving, &view, shadowed) > at(&reference, &view, shadowed) + 25.0, "ground ignores shadows");
    scene.world.remove::<ShadowCaster>(ground);
    let caster = scene.caster;
    scene.world.insert(caster, ShadowCaster { layers: 0b10, ..Default::default() });
    let other_layer = gpu.render(&mut scene.world, &view);
    // Default lights cast from every layer.
    assert!((at(&other_layer, &view, shadowed) - at(&reference, &view, shadowed)).abs() <= 1.0);
    scene.world.get_mut::<Light>(sun).unwrap().shadow.caster_layers = 0b01;
    let filtered = gpu.render(&mut scene.world, &view);
    assert!(at(&filtered, &view, shadowed) > at(&reference, &view, shadowed) + 25.0, "caster layer filtered out");
    scene.world.insert(caster, ShadowCaster { cast: false, ..Default::default() });
    scene.world.get_mut::<Light>(sun).unwrap().shadow.caster_layers = kit_gamesys::shadow::ALL_SHADOW_LAYERS;
    let no_cast = gpu.render(&mut scene.world, &view);
    assert!(at(&no_cast, &view, shadowed) > at(&reference, &view, shadowed) + 25.0, "cast disabled");
}

#[test]
fn moving_casters_update_and_static_ones_are_cached() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut scene = ground_and_cube(Vec3::new(0.0, 1.0, 0.0));
    add_light(&mut scene, LightKind::Directional, Vec3::ZERO, Vec3::new(1.0, -1.0, 0.0), 10.0);
    let view = camera(Vec3::new(-1.0, 7.0, 7.0), Vec3::new(0.5, 0.0, 0.0));
    // A static set is generated per frame (exactly sized on the GPU) until
    // its size comes back from the non-blocking readback, then written once
    // into its own range and reused.
    gpu.render(&mut scene.world, &view);
    let before = gpu.render(&mut scene.world, &view);
    let stats = gpu.renderer.shadow_stats().unwrap();
    assert!(stats.cached_sets >= 1, "unchanged static scene reuses its volumes: {stats:?}");
    assert_eq!(stats.regenerated_sets, 0);
    // Move the cube 3 units along -x: its shadow moves with it.
    let caster = scene.caster;
    scene.world.get_mut::<Transform>(caster).unwrap().translation.x = -3.0;
    let after = gpu.render(&mut scene.world, &view);
    let old_shadow = Vec3::new(1.6, 0.0, 0.0);
    let new_shadow = Vec3::new(-1.4, 0.0, 0.0);
    assert!(at(&after, &view, old_shadow) > at(&before, &view, old_shadow) + 25.0, "old shadow gone");
    assert!(at(&after, &view, new_shadow) + 25.0 < at(&before, &view, new_shadow), "new shadow present");
    assert!(gpu.renderer.shadow_stats().unwrap().regenerated_sets >= 1);
}

#[test]
fn soft_shadows_produce_a_penumbra() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut scene = ground_and_cube(Vec3::new(0.0, 2.0, 0.0));
    let lamp = add_light(&mut scene, LightKind::Point, Vec3::new(0.0, 5.0, 0.0), Vec3::NEG_Y, 30.0);
    let view = camera(Vec3::new(0.0, 9.0, 6.0), Vec3::new(0.0, 0.0, 0.0));
    let hard = gpu.render(&mut scene.world, &view);
    scene.world.get_mut::<Light>(lamp).unwrap().shadow.soft =
        kit_gamesys::SoftShadow { enabled: true, light_size: 1.5, samples: 8 };
    let soft = gpu.render(&mut scene.world, &view);
    // The hard shadow's edge (umbra projected from the light) lies at x ≈ 0.83.
    let edge = Vec3::new(0.86, 0.0, 0.0);
    let center = Vec3::new(0.0, 0.0, 0.3);
    let (h, s) = (at(&hard, &view, edge), at(&soft, &view, edge));
    assert!(s < h - 3.0 || (s - h).abs() > 3.0, "penumbra changes the edge: hard {h}, soft {s}");
    assert!((at(&soft, &view, center) - at(&hard, &view, center)).abs() < 25.0, "umbra stays dark");
    let _ = Mat4::IDENTITY;
}

#[test]
fn deformed_meshes_cast_from_their_current_vertices() {
    use kit_render::draw::{Deformed, DeformedMesh, MeshPart};
    let Some(mut gpu) = Gpu::new() else { return };
    let mut scene = ground_and_cube(Vec3::new(0.0, 1.0, 0.0));
    add_light(&mut scene, LightKind::Directional, Vec3::ZERO, Vec3::new(1.0, -1.0, 0.0), 10.0);
    // The cube's model is replaced by a CPU-deformed triangle soup (the
    // path skinned and rigged characters take).
    let cube = kit_render::build_mesh(MeshKind::Cube);
    let soup = |offset: Vec3| -> Vec<kit_render::Vertex> {
        cube.indices
            .iter()
            .map(|&i| {
                let mut v = cube.vertices[i as usize];
                v.pos = (Vec3::from(v.pos) + offset).into();
                v
            })
            .collect()
    };
    let count = cube.indices.len() as u32;
    let mut deformed = Deformed::default();
    deformed.meshes.insert(
        scene.caster,
        DeformedMesh {
            revision: 1,
            vertices: soup(Vec3::ZERO),
            parts: vec![MeshPart { material: 0, first: 0, count }],
            colors: None,
        },
    );
    scene.world.insert_resource(deformed);
    let view = camera(Vec3::new(-1.0, 7.0, 7.0), Vec3::new(0.5, 0.0, 0.0));
    let before = gpu.render(&mut scene.world, &view);
    // Deform: the soup moves 3 units along -x (its transform does not).
    {
        let mut d = scene.world.resource_mut::<Deformed>();
        let mesh = d.meshes.get_mut(&scene.caster).unwrap();
        mesh.vertices = soup(Vec3::new(-3.0, 0.0, 0.0));
        mesh.revision = 2;
    }
    let after = gpu.render(&mut scene.world, &view);
    let old_shadow = Vec3::new(1.6, 0.0, 0.0);
    let new_shadow = Vec3::new(-1.4, 0.0, 0.0);
    assert!(
        at(&before, &view, old_shadow) + 25.0 < at(&after, &view, old_shadow),
        "old shadow follows the vertices away"
    );
    assert!(at(&after, &view, new_shadow) + 25.0 < at(&before, &view, new_shadow), "new shadow appears");
}
