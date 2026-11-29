//! Shadow technique benchmark and snapshots: renders a large scene (terrain,
//! hundreds of casters, a sun and point lights) offscreen with each shadow
//! technique, reports whole-frame GPU time (timestamps) and CPU time, and
//! saves a PNG per technique.
//!
//! `cargo run --release -p kit_render --example shadow_bench -- [out_dir] [--frames N] [--grid N] [--uniform]`
//! (`--uniform`: no non-uniform scaling of the casters)

use glam::{Quat, Vec3, Vec4};
use kit_ecs::{Entity, World};
use kit_gamesys::{
    Light, LightKind, MeshKind, Model, SceneShadowTechnique, ShadowDebug, ShadowSettings, ShadowTechnique, SoftShadow,
    Terrain,
};
use kit_graphics::{Gfx, Image, vk};
use kit_render::{Renderer, Target, View};
use kit_scene::Transform;
use std::time::Instant;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

fn arg<T: std::str::FromStr>(name: &str, default: T) -> T {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(default)
}

struct Scene {
    world: World,
    movers: Vec<Entity>,
    lights: Vec<Entity>,
}

fn build(grid: i32, uniform: bool) -> Scene {
    let mut world = World::new();
    let mut terrain = Terrain::flat(96.0, 129);
    terrain.generate(11, 3.0, 0.5);
    let t = kit_scene::spawn_node(&mut world, "Terrain", Transform::from_xyz(0.0, -1.5, 0.0));
    world.insert(t, terrain);
    let mut movers = Vec::new();
    let mut n = 0;
    for z in -grid..grid {
        for x in -grid..grid {
            let mesh = MeshKind::ALL[(n % 7) as usize];
            n += 1;
            if matches!(mesh, MeshKind::Plane | MeshKind::Quad) {
                continue;
            }
            let height = if uniform { 1.0 } else { 0.6 + ((x * 7 + z * 13).rem_euclid(5)) as f32 * 0.5 };
            let mut tr = Transform::from_xyz(x as f32 * 2.2, height * 0.5 + 0.5, z as f32 * 2.2)
                .with_scale(Vec3::new(1.0, height, 1.0));
            tr.rotation = Quat::from_rotation_y((x * 3 + z) as f32 * 0.37);
            let e = kit_scene::spawn_node(&mut world, mesh.label(), tr);
            let tint =
                Vec4::new(0.6 + (x.rem_euclid(3)) as f32 * 0.12, 0.62, 0.7 + (z.rem_euclid(3)) as f32 * 0.1, 1.0);
            world.insert(e, Model { mesh, color: tint, ..Default::default() });
            if (x + z).rem_euclid(4) == 0 {
                movers.push(e);
            }
        }
    }
    let mut lights = Vec::new();
    let sun = kit_scene::spawn_node(
        &mut world,
        "Sun",
        Transform {
            rotation: Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::new(0.5, -0.8, 0.35).normalize()),
            ..Transform::IDENTITY
        },
    );
    world.insert(sun, Light { intensity: 1.1, ..Default::default() });
    lights.push(sun);
    for (i, at) in
        [Vec3::new(-6.0, 3.5, 4.0), Vec3::new(5.0, 3.0, -3.0), Vec3::new(0.0, 4.0, 9.0)].into_iter().enumerate()
    {
        let e = kit_scene::spawn_node(&mut world, "Lamp", Transform::from_xyz(at.x, at.y, at.z));
        let color = [Vec3::new(1.0, 0.6, 0.3), Vec3::new(0.4, 0.7, 1.0), Vec3::new(0.9, 0.4, 1.0)][i];
        world.insert(e, Light { kind: LightKind::Point, range: 12.0, color, intensity: 1.6, ..Default::default() });
        lights.push(e);
    }
    kit_scene::propagate_transforms(&mut world);
    Scene { world, movers, lights }
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    Disabled,
    ShadowMap,
    Volume,
    VolumeMoving,
    VolumeSoft,
    VolumeDebug,
}

fn configure(scene: &mut Scene, mode: Mode) {
    let holder = scene.lights[0];
    let technique = match mode {
        Mode::Disabled => SceneShadowTechnique::Disabled,
        Mode::ShadowMap => SceneShadowTechnique::ShadowMap,
        _ => SceneShadowTechnique::Volume,
    };
    scene.world.insert(holder, ShadowSettings { technique, ..Default::default() });
    for &e in &scene.lights {
        let mut l = scene.world.get_mut::<Light>(e).unwrap();
        l.shadow.technique = ShadowTechnique::Inherit;
        l.shadow.soft = SoftShadow { enabled: matches!(mode, Mode::VolumeSoft), light_size: 0.8, samples: 4 };
        l.shadow.debug =
            if matches!(mode, Mode::VolumeDebug) && e == holder { ShadowDebug::Silhouettes } else { ShadowDebug::Off };
    }
}

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let out = std::env::args().nth(1).filter(|a| !a.starts_with("--")).unwrap_or_else(|| ".".into());
    let frames: usize = arg("--frames", 120);
    let grid: i32 = arg("--grid", 10);
    std::fs::create_dir_all(&out)?;

    let gfx = Gfx::new(None, "kit shadow bench")?;
    println!("GPU: {} · MSAA {:?} · depth/stencil {:?}", gfx.device_name, gfx.caps.msaa, gfx.caps.depth_stencil_format);
    let extent = vk::Extent2D { width: WIDTH, height: HEIGHT };
    let format = vk::Format::R8G8B8A8_SRGB;
    let mut color = Image::new(
        &gfx,
        extent,
        format,
        vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
        vk::SampleCountFlags::TYPE_1,
        "bench target",
    )?;
    let target = Target { image: color.image, view: color.view, extent, format };
    let queries = unsafe {
        gfx.device.create_query_pool(
            &vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2),
            None,
        )?
    };
    let uniform = std::env::args().any(|a| a == "--uniform");
    let mut scene = build(grid, uniform);
    let casters = scene.world.storage::<Model>().map_or(0, |m| m.len());
    println!("scene: {casters} meshes + 129² terrain, 1 sun + 3 point lights, {WIDTH}x{HEIGHT}, {frames} frames\n");
    println!("{:<16} {:>10} {:>10} {:>10}   shadow stage", "technique", "GPU ms", "CPU ms", "vs none");
    let mut baseline = 0.0;
    for mode in [Mode::Disabled, Mode::ShadowMap, Mode::Volume, Mode::VolumeMoving, Mode::VolumeSoft, Mode::VolumeDebug]
    {
        let mut renderer = Renderer::new(&gfx)?;
        configure(&mut scene, mode);
        let eye = Vec3::new(-14.0, 12.0, 20.0);
        let mut view = View::from_camera(&scene.world, WIDTH as f32 / HEIGHT as f32)
            .unwrap_or_else(|| View::fallback(WIDTH as f32 / HEIGHT as f32));
        view.view = glam::camera::rh::view::look_at_mat4(eye, Vec3::new(0.0, 0.0, 0.0), Vec3::Y);
        view.camera_pos = eye;
        view.backdrop = true;
        view.post = false;
        let (mut gpu_total, mut cpu_total, mut measured) = (0.0f64, 0.0f64, 0);
        for frame in 0..frames + 10 {
            if matches!(mode, Mode::VolumeMoving) {
                for (i, &e) in scene.movers.iter().enumerate() {
                    scene.world.get_mut::<Transform>(e).unwrap().rotation =
                        Quat::from_rotation_y(frame as f32 * 0.03 + i as f32);
                }
                kit_scene::propagate_transforms(&mut scene.world);
            }
            view.time = frame as f32 / 60.0;
            let start = Instant::now();
            renderer.prepare(&gfx, &scene.world);
            let mut result = Ok(());
            gfx.one_shot(|cmd| unsafe {
                gfx.device.cmd_reset_query_pool(cmd, queries, 0, 2);
                gfx.image_barrier(
                    cmd,
                    color.image,
                    vk::ImageAspectFlags::COLOR,
                    vk::ImageLayout::UNDEFINED,
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                    (vk::PipelineStageFlags::TOP_OF_PIPE, vk::AccessFlags::empty()),
                    (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
                );
                gfx.device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, queries, 0);
                result = renderer.render(&gfx, cmd, frame, &target, &view, &scene.world);
                gfx.device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, queries, 1);
            })?;
            result?;
            let cpu = start.elapsed().as_secs_f64() * 1000.0;
            let mut stamps = [0u64; 2];
            unsafe {
                gfx.device.get_query_pool_results(
                    queries,
                    0,
                    &mut stamps,
                    vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
                )?;
            }
            if frame >= 10 {
                gpu_total += (stamps[1] - stamps[0]) as f64 * gfx.caps.timestamp_period as f64 / 1.0e6;
                cpu_total += cpu;
                measured += 1;
            }
        }
        let gpu = gpu_total / measured as f64;
        if matches!(mode, Mode::Disabled) {
            baseline = gpu;
        }
        let stage = renderer.shadow_stats().map(|s| s.summary()).unwrap_or_else(|| "-".into());
        println!(
            "{:<16} {:>10.3} {:>10.3} {:>+9.3}   {stage}",
            format!("{mode:?}"),
            gpu,
            cpu_total / measured as f64,
            gpu - baseline
        );
        let pixels = color.read_back(&gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)?;
        image::save_buffer(
            format!("{out}/shadows_{}.png", format!("{mode:?}").to_lowercase()),
            &pixels,
            WIDTH,
            HEIGHT,
            image::ColorType::Rgba8,
        )?;
        renderer.destroy(&gfx);
    }
    unsafe { gfx.device.destroy_query_pool(queries, None) };
    color.destroy(&gfx);
    println!("\nsnapshots written to {out}/shadows_*.png");
    Ok(())
}
