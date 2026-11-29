//! Runs every shadow-volume feature under the Vulkan validation layers and
//! checks it adds no validation errors (its own test binary, so the log
//! capture sees only this test). Skipped without Vulkan or the layer.

use glam::{Quat, Vec3, Vec4};
use kit_ecs::World;
use kit_gamesys::{Light, LightKind, MeshKind, Model, ShadowDebug, ShadowTechnique, SoftShadow, Terrain};
use kit_graphics::{Gfx, Image, vk};
use kit_render::{Renderer, Target, View};
use kit_scene::Transform;
use std::sync::Mutex;

static ERRORS: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }
    fn log(&self, record: &log::Record) {
        let text = record.args().to_string();
        if record.level() == log::Level::Error && text.starts_with("vulkan:") {
            ERRORS.lock().unwrap().push(text);
        }
    }
    fn flush(&self) {}
}

fn scene() -> World {
    let mut w = World::new();
    let mut terrain = Terrain::flat(24.0, 33);
    terrain.generate(7, 1.5, 0.5);
    let t = kit_scene::spawn_node(&mut w, "Terrain", Transform::from_xyz(0.0, -0.5, 0.0));
    w.insert(t, terrain);
    for (i, mesh) in MeshKind::ALL.into_iter().enumerate() {
        let x = i as f32 * 1.8 - 5.4;
        let mut tr = Transform::from_xyz(x, 1.2, 0.0);
        tr.rotation = Quat::from_rotation_y(i as f32 * 0.4) * Quat::from_rotation_x(0.3);
        let e = kit_scene::spawn_node(&mut w, mesh.label(), tr);
        w.insert(e, Model { mesh, color: Vec4::ONE, ..Default::default() });
    }
    let lights = [
        (LightKind::Directional, Vec3::ZERO, Vec3::new(0.4, -1.0, 0.3)),
        (LightKind::Point, Vec3::new(-2.0, 3.0, 1.0), Vec3::NEG_Y),
        (LightKind::Spot, Vec3::new(3.0, 4.0, 2.0), Vec3::new(-0.3, -1.0, -0.2)),
    ];
    for (k, (kind, at, dir)) in lights.into_iter().enumerate() {
        let e = kit_scene::spawn_node(
            &mut w,
            "Light",
            Transform {
                translation: at,
                rotation: Quat::from_rotation_arc(Vec3::NEG_Z, dir.normalize()),
                ..Transform::IDENTITY
            },
        );
        let mut light = Light { kind, range: 12.0, cone_angle: 70.0, ..Default::default() };
        light.shadow.technique = ShadowTechnique::Volume;
        if k == 1 {
            light.shadow.soft = SoftShadow { enabled: true, light_size: 0.6, samples: 3 };
        }
        w.insert(e, light);
    }
    kit_scene::propagate_transforms(&mut w);
    w
}

fn render(gfx: &Gfx, renderer: &mut Renderer, world: &World, view: &View, frames: usize, msaa_target: &Image) {
    let extent = msaa_target.extent;
    let target = Target { image: msaa_target.image, view: msaa_target.view, extent, format: msaa_target.format };
    for frame in 0..frames {
        renderer.prepare(gfx, world);
        let mut result = Ok(());
        gfx.one_shot(|cmd| {
            gfx.image_barrier(
                cmd,
                target.image,
                vk::ImageAspectFlags::COLOR,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                (vk::PipelineStageFlags::TOP_OF_PIPE, vk::AccessFlags::empty()),
                (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
            );
            // Two views per frame (main view and a preview), like the editor.
            result = renderer.render(gfx, cmd, frame, &target, view, world).and_then(|_| {
                let mut preview = view.clone();
                preview.post = true;
                renderer.render(gfx, cmd, frame, &target, &preview, world)
            });
        })
        .unwrap();
        result.unwrap();
    }
}

#[test]
fn shadow_volumes_are_validation_clean() {
    let _ = log::set_logger(&Capture).map(|()| log::set_max_level(log::LevelFilter::Warn));
    // SAFETY: set before any other thread in this test binary reads the environment.
    unsafe { std::env::set_var("KIT_VALIDATION", "1") };
    let Ok(gfx) = Gfx::new(None, "kit shadow validation") else {
        eprintln!("no Vulkan device: skipped");
        return;
    };
    if gfx.caps.depth_stencil_format.is_none() {
        return;
    }
    let mut image = Image::new(
        &gfx,
        vk::Extent2D { width: 200, height: 120 },
        vk::Format::R8G8B8A8_UNORM,
        vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
        vk::SampleCountFlags::TYPE_1,
        "validation target",
    )
    .unwrap();
    let mut world = scene();
    let mut view = View::fallback(200.0 / 120.0);
    view.view = glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 5.0, 9.0), Vec3::ZERO, Vec3::Y);
    view.camera_pos = Vec3::new(0.0, 5.0, 9.0);

    let set_all = |world: &mut World, technique: ShadowTechnique, debug: ShadowDebug| {
        let lights: Vec<_> = world.storage::<Light>().unwrap().iter().map(|(e, _)| e).collect();
        for e in lights {
            let mut l = world.get_mut::<Light>(e).unwrap();
            l.shadow.technique = technique;
            l.shadow.debug = debug;
        }
    };

    // Baseline: the same scene without volumes.
    let mut renderer = Renderer::new(&gfx).unwrap();
    set_all(&mut world, ShadowTechnique::Disabled, ShadowDebug::Off);
    render(&gfx, &mut renderer, &world, &view, 3, &image);
    let baseline = ERRORS.lock().unwrap().len();

    for debug in ShadowDebug::ALL {
        set_all(&mut world, ShadowTechnique::Volume, debug);
        render(&gfx, &mut renderer, &world, &view, 4, &image);
    }
    // Camera inside the volumes, orthographic camera, moving casters.
    let mut inside = view.clone();
    inside.view = glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 0.3, 0.5), Vec3::new(1.0, 0.0, -3.0), Vec3::Y);
    inside.camera_pos = Vec3::new(0.0, 0.3, 0.5);
    render(&gfx, &mut renderer, &world, &inside, 3, &image);
    let mut ortho = view.clone();
    ortho.proj = glam::camera::rh::proj::vulkan::orthographic(-8.0, 8.0, -5.0, 5.0, 0.1, 60.0);
    render(&gfx, &mut renderer, &world, &ortho, 3, &image);
    for step in 0..4 {
        let cube = kit_scene::find_by_name(&world, "Cube").unwrap();
        world.get_mut::<Transform>(cube).unwrap().rotation = Quat::from_rotation_y(step as f32 * 0.7);
        kit_scene::propagate_transforms(&mut world);
        render(&gfx, &mut renderer, &world, &view, 1, &image);
    }
    let stats = renderer.shadow_stats().expect("volumes ran");
    println!("{}", stats.summary());
    renderer.destroy(&gfx);
    image.destroy(&gfx);
    drop(gfx);

    let errors = ERRORS.lock().unwrap();
    // Identify errors by VUID: the renderer has known pre-existing ones
    // (ray-tracing descriptors), which the baseline already reports.
    let vuid = |e: &str| {
        e.split("VUID-")
            .nth(1)
            .map(|v| v.split(|c: char| c == ')' || c.is_whitespace()).next().unwrap_or("").to_string())
    };
    let known: Vec<Option<String>> = errors[..baseline].iter().map(|e| vuid(e)).collect();
    let added: Vec<&String> = errors[baseline..]
        .iter()
        .filter(|e| !e.contains("duplicate_message_limit") && !known.contains(&vuid(e)))
        .collect();
    for e in &added {
        eprintln!("{e}");
    }
    assert!(added.is_empty(), "{} new validation errors with shadow volumes", added.len());
}
