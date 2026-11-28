//! Proves the Vulkan backend can sample the scene's depth with MSAA on
//! (post-processing's Focus, Ambient and "Objects inside" volumes rely on it).
//! Skipped when no Vulkan device is available.

use glam::{Vec3, Vec4};
use kit_ecs::World;
use kit_gamesys::{MeshKind, Model};
use kit_graphics::{Gfx, Image, vk};
use kit_render::{Renderer, Target, View};
use kit_scene::Transform;

fn wall_world() -> World {
    let mut w = World::new();
    let e = kit_scene::spawn_node(
        &mut w,
        "Wall",
        Transform { translation: Vec3::new(0.0, 0.0, -5.0), scale: Vec3::new(40.0, 40.0, 0.1), ..Transform::IDENTITY },
    );
    w.insert(e, Model { mesh: MeshKind::Cube, color: Vec4::ONE, ..Default::default() });
    kit_scene::propagate_transforms(&mut w);
    w
}

fn view(orthographic: bool) -> View {
    let mut v = View::fallback(1.0);
    v.view = glam::camera::rh::view::look_at_mat4(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
    v.camera_pos = Vec3::ZERO;
    v.proj = if orthographic {
        glam::camera::rh::proj::vulkan::orthographic(-5.0, 5.0, -5.0, 5.0, 0.1, 100.0)
    } else {
        glam::camera::rh::proj::vulkan::perspective(60f32.to_radians(), 1.0, 0.1, 100.0)
    };
    v
}

#[test]
fn msaa_depth_is_sampleable_in_post() {
    let Ok(gfx) = Gfx::new(None, "kit post depth test") else {
        eprintln!("no Vulkan device: skipped");
        return;
    };
    println!("GPU {} with {:?} MSAA", gfx.device_name, gfx.caps.msaa);
    let mut renderer = Renderer::new(&gfx).unwrap();
    let world = wall_world();
    let extent = vk::Extent2D { width: 64, height: 64 };
    let format = vk::Format::R8G8B8A8_UNORM;
    for orthographic in [false, true] {
        let mut image = Image::new(
            &gfx,
            extent,
            format,
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
            vk::SampleCountFlags::TYPE_1,
            "depth test target",
        )
        .unwrap();
        let target = Target { image: image.image, view: image.view, extent, format };
        let v = view(orthographic);
        let mut result = Ok(());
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
            result = renderer.render_debug_depth(&gfx, cmd, &target, &v, &world, 10.0);
        })
        .unwrap();
        result.unwrap();
        let pixels = image.read_back(&gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).unwrap();
        for (x, y) in [(32, 32), (5, 5), (60, 10), (10, 58)] {
            let i = (y * 64 + x) * 4;
            // The wall's front face is 4.95 units away; written as 4.95/10.
            let depth = pixels[i] as f32 / 255.0 * 10.0;
            assert!(
                (depth - 4.95).abs() < 0.1,
                "{} camera, pixel ({x},{y}): depth {depth} (rgba {:?})",
                if orthographic { "orthographic" } else { "perspective" },
                &pixels[i..i + 4]
            );
        }

        image.destroy(&gfx);
    }
    renderer.destroy(&gfx);
}

#[test]
fn compiled_material_shader_renders_without_the_editor_circuit() {
    let Ok(gfx) = Gfx::new(None, "kit material shader test") else {
        eprintln!("no Vulkan device: skipped");
        return;
    };
    let words = kit_graphics::compile_wgsl_spirv(
        "@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 0.0, 0.0, 1.0); }",
        "test material",
    )
    .unwrap();
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let mut world = wall_world();
    let entity = kit_scene::find_by_name(&world, "Wall").unwrap();
    world.get_mut::<Model>(entity).unwrap().fragment_shader = "materials/red.spv".into();
    world.insert_resource(kit_resource::Resources::in_memory(
        [("materials/red.spv".into(), bytes)].into_iter().collect(),
    ));
    let mut renderer = Renderer::new(&gfx).unwrap();
    renderer.prepare(&gfx, &world);
    let extent = vk::Extent2D { width: 64, height: 64 };
    let format = vk::Format::R8G8B8A8_UNORM;
    let mut image = Image::new(
        &gfx,
        extent,
        format,
        vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
        vk::SampleCountFlags::TYPE_1,
        "material shader target",
    )
    .unwrap();
    let target = Target { image: image.image, view: image.view, extent, format };
    let mut v = view(false);
    v.backdrop = false;
    v.grid = None;
    v.post = false;
    let mut result = Ok(());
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
        result = renderer.render(&gfx, cmd, 0, &target, &v, &world);
    })
    .unwrap();
    result.as_ref().unwrap();
    let pixels = image.read_back(&gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).unwrap();
    let color = &pixels[(32 * 64 + 32) * 4..][..4];
    assert!(color[0] > 240 && color[1] < 5 && color[2] < 5, "{color:?}");
    let green = kit_graphics::compile_wgsl_spirv(
        "@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(0.0, 1.0, 0.0, 1.0); }",
        "replacement material",
    )
    .unwrap();
    world.insert_resource(kit_resource::Resources::in_memory(
        [("materials/red.spv".into(), green.iter().flat_map(|word| word.to_le_bytes()).collect())]
            .into_iter()
            .collect(),
    ));
    renderer.prepare(&gfx, &world);
    gfx.one_shot(|cmd| {
        result = renderer.render(&gfx, cmd, 1, &target, &v, &world);
    })
    .unwrap();
    result.as_ref().unwrap();
    let pixels = image.read_back(&gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).unwrap();
    let color = &pixels[(32 * 64 + 32) * 4..][..4];
    assert!(color[0] < 5 && color[1] > 240 && color[2] < 5, "{color:?}");

    world.insert_resource(kit_resource::Resources::in_memory(
        [("materials/red.spv".into(), b"invalid".to_vec())].into_iter().collect(),
    ));
    renderer.prepare(&gfx, &world);
    gfx.one_shot(|cmd| {
        result = renderer.render(&gfx, cmd, 0, &target, &v, &world);
    })
    .unwrap();
    result.unwrap();
    let pixels = image.read_back(&gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).unwrap();
    let color = &pixels[(32 * 64 + 32) * 4..][..4];
    assert!(color[0] > 5 && color[2] > 5, "invalid shader should use the built-in material: {color:?}");
    image.destroy(&gfx);
    renderer.destroy(&gfx);
}

#[test]
fn terrain_grass_placement_and_wind_render_on_vulkan() {
    let Ok(gfx) = Gfx::new(None, "terrain grass test") else {
        eprintln!("no Vulkan device: skipped");
        return;
    };
    let words = kit_graphics::compile_wgsl_spirv(
        "@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 0.0, 0.0, 1.0); }",
        "grass test",
    )
    .unwrap();
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut world = World::new();
    world.insert_resource(kit_resource::Resources::in_memory([("grass.spv".into(), bytes)].into_iter().collect()));
    let terrain = kit_scene::spawn_node(&mut world, "Terrain", Transform::IDENTITY);
    world.insert(terrain, kit_gamesys::Terrain::flat(0.1, 2));
    let grass = kit_scene::spawn_node(&mut world, "Grass", Transform::IDENTITY);
    world.insert(grass, kit_render::TerrainGrass { terrain, spacing: 1.0, length: 1.0, shader: "grass.spv".into() });
    kit_scene::propagate_transforms(&mut world);
    let mut renderer = Renderer::new(&gfx).unwrap();
    let extent = vk::Extent2D { width: 128, height: 128 };
    let format = vk::Format::R8G8B8A8_UNORM;
    let mut image = Image::new(
        &gfx,
        extent,
        format,
        vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
        vk::SampleCountFlags::TYPE_1,
        "terrain grass target",
    )
    .unwrap();
    let target = Target { image: image.image, view: image.view, extent, format };
    let mut v = view(true);
    v.view = glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 0.5, 5.0), Vec3::new(0.0, 0.5, 0.0), Vec3::Y);
    v.proj = glam::camera::rh::proj::vulkan::orthographic(-1.5, 1.5, -1.5, 1.5, 0.1, 20.0);
    v.post = false;
    let render = |renderer: &mut Renderer, world: &World, v: &View| {
        renderer.prepare(&gfx, world);
        let mut result = Ok(());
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
            result = renderer.render(&gfx, cmd, 0, &target, v, world);
        })
        .unwrap();
        result.unwrap();
        image.read_back(&gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).unwrap()
    };
    let first = render(&mut renderer, &world, &v);
    assert!(first.chunks_exact(4).any(|p| p[0] > 240 && p[1] < 5), "grass should render");
    v.time = 1.0;
    let windy = render(&mut renderer, &world, &v);
    assert_ne!(first, windy, "wind should move vertices");
    world.get_mut::<kit_gamesys::Terrain>(terrain).unwrap().heights.fill(0.5);
    let raised = render(&mut renderer, &world, &v);
    let average_y = |pixels: &[u8]| {
        let rows: Vec<_> =
            pixels.chunks_exact(4).enumerate().filter(|(_, p)| p[0] > 240 && p[1] < 5).map(|(i, _)| i / 128).collect();
        assert!(!rows.is_empty());
        rows.iter().sum::<usize>() as f32 / rows.len() as f32
    };
    assert!((average_y(&raised) - average_y(&windy)).abs() > 10.0, "grass should follow terrain height");
    world.insert_resource(kit_resource::Resources::in_memory(
        [("grass.spv".into(), include_bytes!("../../../circuit/shaders/grass/grass.spv").to_vec())]
            .into_iter()
            .collect(),
    ));
    let real_grass = render(&mut renderer, &world, &v);
    assert!(
        real_grass
            .chunks_exact(4)
            .any(|p| u16::from(p[1]) > u16::from(p[0]) * 2 && u16::from(p[1]) > u16::from(p[2]) * 2),
        "grass material should render"
    );
    world.get_mut::<kit_gamesys::Terrain>(terrain).unwrap().size = 64.0;
    world.get_mut::<kit_render::TerrainGrass>(grass).unwrap().spacing = 0.1;
    assert_eq!(
        kit_render::terrain_grass_grid(&world.get::<kit_gamesys::Terrain>(terrain).unwrap(), glam::Mat4::IDENTITY, 0.1),
        Some((128, 128))
    );
    let field = render(&mut renderer, &world, &v);
    assert!(field.chunks_exact(4).any(|p| u16::from(p[1]) > u16::from(p[0]) * 2));
    image.destroy(&gfx);
    renderer.destroy(&gfx);
}

#[test]
fn lake_water_is_translucent_animated_and_instanced_on_vulkan() {
    let Ok(gfx) = Gfx::new(None, "lake water test") else {
        eprintln!("no Vulkan device: skipped");
        return;
    };
    let mut world = World::new();
    let mut entities = Vec::new();
    for (x, opacity) in [(-2.5, 0.4), (2.5, 0.8)] {
        let entity = kit_scene::spawn_node(&mut world, "Lake", Transform::from_xyz(x, 0.0, 0.0));
        world.insert(
            entity,
            kit_render::Water {
                width: 4.0,
                depth: 4.0,
                wave_height: 0.15,
                wave_speed: 1.0,
                opacity,
                shore_width: 1.0,
                shore_strength: 0.8,
                shore_color: [1.0; 3],
            },
        );
        entities.push(entity);
    }
    kit_scene::propagate_transforms(&mut world);
    let mut v = view(true);
    v.view = glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 10.0, 0.0), Vec3::ZERO, Vec3::NEG_Z);
    v.camera_pos = Vec3::new(0.0, 10.0, 0.0);
    v.proj = glam::camera::rh::proj::vulkan::orthographic(-6.0, 6.0, -6.0, 6.0, 0.1, 30.0);
    v.clear = Vec4::new(1.0, 0.0, 0.0, 1.0);
    v.post = false;
    let list = kit_render::draw::draw_list(&world, &v, |_| None);
    let (batches, _) = kit_render::draw::batches(&list.blended, false);
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].instance_count, 2);

    let mut renderer = Renderer::new(&gfx).unwrap();
    let extent = vk::Extent2D { width: 64, height: 64 };
    let format = vk::Format::R8G8B8A8_UNORM;
    let mut image = Image::new(
        &gfx,
        extent,
        format,
        vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
        vk::SampleCountFlags::TYPE_1,
        "lake water target",
    )
    .unwrap();
    let target = Target { image: image.image, view: image.view, extent, format };
    let render = |renderer: &mut Renderer, world: &World, v: &View| {
        renderer.prepare(&gfx, world);
        let mut result = Ok(());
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
            result = renderer.render(&gfx, cmd, 0, &target, v, world);
        })
        .unwrap();
        result.unwrap();
        image.read_back(&gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).unwrap()
    };
    let first = render(&mut renderer, &world, &v);
    let left = &first[(32 * 64 + 19) * 4..][..4];
    let right = &first[(32 * 64 + 45) * 4..][..4];
    assert!(left[0] < 255 && right[0] < 255 && left[1] > 0 && right[2] > 0, "{left:?} {right:?}");
    let second = world.remove::<kit_render::Water>(entities[1]).unwrap();
    let single = render(&mut renderer, &world, &v);
    assert_eq!(left, &single[(32 * 64 + 19) * 4..][..4], "instanced lake must match a single draw");
    world.insert(entities[1], second);
    let first_water = world.remove::<kit_render::Water>(entities[0]).unwrap();
    let single = render(&mut renderer, &world, &v);
    assert_eq!(right, &single[(32 * 64 + 45) * 4..][..4], "per-instance settings must be preserved");
    world.insert(entities[0], first_water);
    v.time = 1.0;
    let animated = render(&mut renderer, &world, &v);
    assert_ne!(first, animated, "water waves should animate on the GPU");
    for entity in entities {
        world.get_mut::<kit_render::Water>(entity).unwrap().wave_speed = 0.0;
    }
    let still = render(&mut renderer, &world, &v);
    v.time = 3.0;
    assert_eq!(still, render(&mut renderer, &world, &v), "zero speed should freeze the water");
    image.destroy(&gfx);
    renderer.destroy(&gfx);
}

#[test]
fn lake_shoreline_responds_to_terrain_and_mesh_depth() {
    let _ = env_logger::builder().is_test(true).try_init();
    let Ok(mut gfx) = Gfx::new(None, "shoreline test") else {
        eprintln!("no Vulkan device: skipped");
        return;
    };
    for (samples, perspective) in [
        (gfx.caps.msaa, false),
        (gfx.caps.msaa, true),
        (vk::SampleCountFlags::TYPE_1, false),
        (vk::SampleCountFlags::TYPE_1, true),
    ] {
        gfx.caps.msaa = samples;
        let mut world = World::new();
        let lake = kit_scene::spawn_node(&mut world, "Lake", Transform::IDENTITY);
        world.insert(
            lake,
            kit_render::Water {
                width: 10.0,
                depth: 10.0,
                wave_height: 0.0,
                wave_speed: 0.0,
                opacity: 1.0,
                shore_width: 1.0,
                shore_strength: 1.0,
                shore_color: [1.0, 0.0, 0.0],
            },
        );
        let terrain = kit_scene::spawn_node(&mut world, "Terrain", Transform::from_xyz(-2.0, -0.1, 0.0));
        world.insert(terrain, kit_gamesys::Terrain::flat(2.0, 3));
        let cube = kit_scene::spawn_node(&mut world, "Rock", Transform::from_xyz(2.0, -0.6, 0.0));
        world.insert(cube, Model { mesh: MeshKind::Cube, ..Default::default() });
        kit_scene::propagate_transforms(&mut world);

        let mut v = view(true);
        v.view = glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 10.0, 0.0), Vec3::ZERO, Vec3::NEG_Z);
        v.camera_pos = Vec3::new(0.0, 10.0, 0.0);
        v.proj = if perspective {
            glam::camera::rh::proj::vulkan::perspective(2.0 * 0.6_f32.atan(), 1.0, 0.1, 30.0)
        } else {
            glam::camera::rh::proj::vulkan::orthographic(-6.0, 6.0, -6.0, 6.0, 0.1, 30.0)
        };
        v.post = false;
        let mut renderer = Renderer::new(&gfx).unwrap();
        let extent = vk::Extent2D { width: 96, height: 96 };
        let format = vk::Format::R8G8B8A8_UNORM;
        let mut image = Image::new(
            &gfx,
            extent,
            format,
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
            vk::SampleCountFlags::TYPE_1,
            "shoreline target",
        )
        .unwrap();
        let target = Target { image: image.image, view: image.view, extent, format };
        let render = |renderer: &mut Renderer, world: &World| {
            renderer.prepare(&gfx, world);
            let mut result = Ok(());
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
                result = renderer.render(&gfx, cmd, 0, &target, &v, world);
            })
            .unwrap();
            result.unwrap();
            image.read_back(&gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).unwrap()
        };
        let shore = render(&mut renderer, &world);
        world.get_mut::<kit_render::Water>(lake).unwrap().shore_strength = 0.0;
        let plain = render(&mut renderer, &world);
        for (name, x) in [("terrain", 32), ("mesh", 64)] {
            let at = (48 * 96 + x) * 4;
            let (a, b) = (&shore[at..at + 4], &plain[at..at + 4]);
            assert!(a[0] > b[0] + 20 && a[1] < b[1], "{name}: shore {a:?}, plain {b:?}");
        }
        let outside = (48 * 96 + 48) * 4;
        assert_eq!(&shore[outside..outside + 4], &plain[outside..outside + 4], "no effect without geometry");
        world.get_mut::<kit_render::Water>(lake).unwrap().shore_strength = 1.0;
        world.get_mut::<kit_render::Water>(lake).unwrap().shore_color = [0.0, 1.0, 0.0];
        let green = render(&mut renderer, &world);
        for x in [32, 64] {
            let at = (48 * 96 + x) * 4;
            assert!(green[at + 1] > shore[at + 1] && green[at] < shore[at], "color should affect shoreline");
        }
        world.get_mut::<kit_render::Water>(lake).unwrap().shore_width = 0.0;
        assert_eq!(plain, render(&mut renderer, &world), "zero width disables shoreline");
        world.get_mut::<kit_render::Water>(lake).unwrap().shore_width = 1.0;
        world.get_mut::<Transform>(cube).unwrap().translation.y = 0.2;
        kit_scene::propagate_transforms(&mut world);
        let above = render(&mut renderer, &world);
        world.get_mut::<kit_render::Water>(lake).unwrap().shore_strength = 0.0;
        let above_plain = render(&mut renderer, &world);
        let at = (48 * 96 + 64) * 4;
        assert_eq!(&above[at..at + 4], &above_plain[at..at + 4], "rock above water must occlude the surface");
        let mut result = Ok(());
        gfx.one_shot(|cmd| {
            result = renderer.render_debug_depth(&gfx, cmd, &target, &v, &world, 20.0);
        })
        .unwrap();
        result.unwrap();
        let depth = image.read_back(&gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).unwrap();
        let terrain_depth = depth[(48 * 96 + 32) * 4] as f32 / 255.0 * 20.0;
        assert!((terrain_depth - 10.1).abs() < 0.2, "post-processing must see terrain depth: {terrain_depth}");
        image.destroy(&gfx);
        renderer.destroy(&gfx);
    }
}

#[test]
fn compatible_models_render_as_instances_with_distinct_transforms_and_colors() {
    let Ok(gfx) = Gfx::new(None, "instanced models") else {
        eprintln!("no Vulkan device: skipped");
        return;
    };
    let mut world = World::new();
    for (x, color) in [(-2.0, Vec4::new(1.0, 0.0, 0.0, 1.0)), (2.0, Vec4::new(0.0, 0.0, 1.0, 1.0))] {
        let entity = kit_scene::spawn_node(&mut world, "Cube", Transform::from_xyz(x, 0.0, -5.0));
        world.insert(entity, Model { mesh: MeshKind::Cube, color, unlit: true, ..Default::default() });
    }
    kit_scene::propagate_transforms(&mut world);
    let v = view(true);
    let list = kit_render::draw::draw_list(&world, &v, |_| None);
    let (batches, _) = kit_render::draw::batches(&list.opaque, true);
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].instance_count, 2);
    let mut renderer = Renderer::new(&gfx).unwrap();
    let extent = vk::Extent2D { width: 64, height: 64 };
    let format = vk::Format::R8G8B8A8_UNORM;
    let mut image = Image::new(
        &gfx,
        extent,
        format,
        vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
        vk::SampleCountFlags::TYPE_1,
        "instanced test",
    )
    .unwrap();
    let target = Target { image: image.image, view: image.view, extent, format };
    let render = |renderer: &mut Renderer, world: &World| {
        renderer.prepare(&gfx, world);
        let mut result = Ok(());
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
            result = renderer.render(&gfx, cmd, 0, &target, &v, world);
        })
        .unwrap();
        result.unwrap();
        image.read_back(&gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).unwrap()
    };
    let pixels = render(&mut renderer, &world);
    let left = &pixels[(32 * 64 + 19) * 4..][..4];
    let right = &pixels[(32 * 64 + 45) * 4..][..4];
    assert!(left[0] > 240 && left[2] < 5, "{left:?}");
    assert!(right[2] > 240 && right[0] < 5, "{right:?}");
    let words = kit_graphics::compile_wgsl_spirv(
        "@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(0.0, 1.0, 0.0, 1.0); }",
        "instanced",
    )
    .unwrap();
    world.insert_resource(kit_resource::Resources::in_memory(
        [("green.spv".into(), words.iter().flat_map(|w| w.to_le_bytes()).collect())].into_iter().collect(),
    ));
    for entity in world.query::<(Model,)>() {
        world.get_mut::<Model>(entity).unwrap().fragment_shader = "green.spv".into();
    }
    let pixels = render(&mut renderer, &world);
    for x in [19, 45] {
        let pixel = &pixels[(32 * 64 + x) * 4..][..4];
        assert!(pixel[1] > 240 && pixel[0] < 5, "{pixel:?}");
    }
    let entities = world.query::<(Model,)>();
    for (i, entity) in entities.iter().enumerate() {
        let mut model = world.get_mut::<Model>(*entity).unwrap();
        model.mesh = MeshKind::Quad;
        model.fragment_shader.clear();
        model.color = if i == 0 { Vec4::new(1.0, 0.0, 0.0, 0.5) } else { Vec4::new(0.0, 0.0, 1.0, 0.5) };
        drop(model);
        world.get_mut::<Transform>(*entity).unwrap().translation =
            Vec3::new(0.0, 0.0, if i == 0 { -6.0 } else { -5.0 });
    }
    kit_scene::propagate_transforms(&mut world);
    let batched = render(&mut renderer, &world);
    world.get_mut::<Model>(entities[1]).unwrap().texture = "absent.png".into();
    let separate = render(&mut renderer, &world);
    let index = (32 * 64 + 32) * 4;
    assert_eq!(&batched[index..index + 4], &separate[index..index + 4], "blending must preserve order");
    assert!(batched[index + 2] > batched[index], "near blue quad must draw last");
    image.destroy(&gfx);
    renderer.destroy(&gfx);
}

#[test]
fn grass_material_draws_blades_and_discards_gaps() {
    let Ok(gfx) = Gfx::new(None, "kit grass shader test") else {
        eprintln!("no Vulkan device: skipped");
        return;
    };
    let source = include_str!("../../../examples/grass/shaders/grass.wgsl");
    let compiled = kit_graphics::compile_wgsl_spirv(source, "grass").unwrap();
    let bytes: Vec<u8> = compiled.iter().flat_map(|word| word.to_le_bytes()).collect();
    assert_eq!(bytes, include_bytes!("../../../examples/grass/shaders/grass.spv"));
    kit_graphics::validate_material_fragment(&bytes).unwrap();
    let mut world = World::new();
    let e = kit_scene::spawn_node(
        &mut world,
        "Grass card",
        Transform::from_xyz(0.0, 0.0, -5.0).with_scale(Vec3::splat(8.0)),
    );
    world.insert(e, Model { mesh: MeshKind::Quad, fragment_shader: "grass.spv".into(), ..Default::default() });
    kit_scene::propagate_transforms(&mut world);
    world.insert_resource(kit_resource::Resources::in_memory([("grass.spv".into(), bytes)].into_iter().collect()));
    let mut renderer = Renderer::new(&gfx).unwrap();
    renderer.prepare(&gfx, &world);
    let extent = vk::Extent2D { width: 64, height: 64 };
    let format = vk::Format::R8G8B8A8_UNORM;
    let mut image = Image::new(
        &gfx,
        extent,
        format,
        vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
        vk::SampleCountFlags::TYPE_1,
        "grass shader target",
    )
    .unwrap();
    let target = Target { image: image.image, view: image.view, extent, format };
    let mut v = view(true);
    v.backdrop = false;
    v.grid = None;
    v.post = false;
    let mut result = Ok(());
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
        result = renderer.render(&gfx, cmd, 0, &target, &v, &world);
    })
    .unwrap();
    result.unwrap();
    let pixels = image.read_back(&gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).unwrap();
    let row: Vec<_> = (10..54).map(|x| &pixels[(32 * 64 + x) * 4..][..3]).collect();
    assert!(row.iter().any(|c| u16::from(c[1]) > u16::from(c[0]) * 2 && c[1] > 30), "{row:?}");
    assert!(
        row.iter().any(|c| u16::from(c[1]) <= u16::from(c[0]) * 2),
        "grass gaps must reveal the background: {row:?}"
    );
    let greens: Vec<_> =
        pixels.chunks_exact(4).filter(|c| u16::from(c[1]) > u16::from(c[0]) * 2 && c[1] > 15).map(|c| c[1]).collect();
    assert!(greens.iter().max().unwrap() - greens.iter().min().unwrap() > 25, "grass needs varied shading");
    image.destroy(&gfx);
    renderer.destroy(&gfx);
}

#[test]
fn directional_and_spot_lights_cast_shadows_without_post_processing() {
    use kit_gamesys::{Light, LightKind, Terrain};

    let Ok(gfx) = Gfx::new(None, "kit surface shadow test") else {
        eprintln!("no Vulkan device: skipped");
        return;
    };
    let mut renderer = Renderer::new(&gfx).unwrap();
    let mut world = World::new();
    let floor = kit_scene::spawn_node(&mut world, "Floor", Transform::IDENTITY);
    world.insert(floor, Terrain::flat(12.0, 9));
    let cube = kit_scene::spawn_node(&mut world, "Caster", Transform::from_xyz(0.0, 2.0, 0.0));
    world.insert(cube, Model::default());
    let mut aim = Transform::from_xyz(-4.0, 8.0, 0.0);
    aim.look_at(Vec3::ZERO, Vec3::Z);
    let lamp = kit_scene::spawn_node(&mut world, "Lamp", aim);
    world.insert(lamp, Light::default());
    kit_scene::propagate_transforms(&mut world);

    let mut view = view(true);
    view.camera_pos = Vec3::Y * 12.0;
    view.view = glam::camera::rh::view::look_at_mat4(view.camera_pos, Vec3::ZERO, Vec3::NEG_Z);
    view.lighting = true;
    view.post = false;
    view.grid = None;
    let extent = vk::Extent2D { width: 128, height: 128 };
    let format = vk::Format::R8G8B8A8_UNORM;
    let mut image = Image::new(
        &gfx,
        extent,
        format,
        vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
        vk::SampleCountFlags::TYPE_1,
        "surface shadow target",
    )
    .unwrap();
    let target = Target { image: image.image, view: image.view, extent, format };
    let mut frame = 0;
    let mut render = |renderer: &mut Renderer, world: &World| {
        renderer.prepare(&gfx, world);
        let mut result = Ok(());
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
            result = renderer.render(&gfx, cmd, frame, &target, &view, world);
        })
        .unwrap();
        frame += 1;
        result.unwrap();
        image.read_back(&gfx, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).unwrap()
    };
    for kind in [LightKind::Directional, LightKind::Spot] {
        {
            let mut light = world.get_mut::<Light>(lamp).unwrap();
            light.kind = kind;
            light.range = 20.0;
            light.cast_shadows = false;
        }
        let lit = render(&mut renderer, &world);
        world.get_mut::<Light>(lamp).unwrap().cast_shadows = true;
        let shadowed = render(&mut renderer, &world);
        let darker_floor_pixels = (72..87)
            .flat_map(|x| (58..70).map(move |y| (y * 128 + x) * 4 + 1))
            .filter(|&i| lit[i].saturating_sub(shadowed[i]) > 30)
            .count();
        assert!(darker_floor_pixels > 8, "{kind:?} did not darken the terrain behind the cube");
    }
    world.get_mut::<Light>(lamp).unwrap().kind = LightKind::Point;
    let point = render(&mut renderer, &world);
    world.get_mut::<Light>(lamp).unwrap().intensity = 0.0;
    let ambient = render(&mut renderer, &world);
    assert!(point.chunks_exact(4).zip(ambient.chunks_exact(4)).any(|(lit, dark)| lit[1] > dark[1] + 30));
    image.destroy(&gfx);
    renderer.destroy(&gfx);
}
