//! Distribute grass over a model's local-space triangle surfaces.

use anyhow::{ensure, Context, Result};
use glam::{Mat4, Quat, Vec3};
use kit_gamesys::{Model, Terrain};
use kit_render::MeshData;
use kit_resource::Resources;
use kit_scene::Transform;

const MAX_CLUMPS: usize = 256;
const MAX_TERRAIN_CLUMPS: usize = 4096;

fn triangles(mesh: &MeshData) -> impl Iterator<Item = [Vec3; 3]> + '_ {
    mesh.indices.chunks_exact(3).filter_map(|indices| {
        Some([
            Vec3::from_array(mesh.vertices.get(indices[0] as usize)?.pos),
            Vec3::from_array(mesh.vertices.get(indices[1] as usize)?.pos),
            Vec3::from_array(mesh.vertices.get(indices[2] as usize)?.pos),
        ])
    })
}

fn geometry(res: &Resources, model: &Model) -> Result<Vec<[Vec3; 3]>> {
    if model.mesh_asset.is_empty() {
        return Ok(triangles(&kit_render::build_mesh(model.mesh)).collect());
    }
    if !kit_render::is_model_bundle(std::path::Path::new(&model.mesh_asset)) {
        let mesh = kit_render::parse_obj(&res.read_text(&model.mesh_asset)?)?;
        return Ok(triangles(&mesh).collect());
    }
    let asset = kit_render::model_asset::ModelAsset::load(res, &model.mesh_asset)?;
    let frame = if model.animation_enabled {
        asset.frame(&model.animation, model.clock.unwrap_or(0.0), model.animation_speed, model.animation_loop)
    } else {
        0
    };
    let mut result = Vec::new();
    for file in asset.frames.get(frame).context("missing model frame")?.iter().flatten() {
        let vertices = kit_render::model_asset::read_frame_vertices(res, &model.mesh_asset, file)?;
        result.extend(
            vertices
                .chunks_exact(3)
                .map(|v| [Vec3::from_array(v[0].pos), Vec3::from_array(v[1].pos), Vec3::from_array(v[2].pos)]),
        );
    }
    Ok(result)
}

fn radical_inverse(mut index: usize, base: usize) -> f32 {
    let mut scale = 1.0 / base as f32;
    let mut result = 0.0;
    while index > 0 {
        result += (index % base) as f32 * scale;
        index /= base;
        scale /= base as f32;
    }
    result
}

fn placement(world: Mat4, inverse: Mat4, position: Vec3, local_normal: Vec3, yaw: f32, size: f32) -> Transform {
    let normal = inverse.transpose().transform_vector3(local_normal).normalize_or_zero();
    let local_up = inverse.transform_vector3(normal).normalize_or_zero();
    let rotation = Quat::from_rotation_arc(Vec3::Y, local_up) * Quat::from_rotation_y(yaw);
    let axis_scale = |axis| world.transform_vector3(rotation * axis).length().max(1e-6);
    let scale = Vec3::new(1.0 / axis_scale(Vec3::X), 1.0 / axis_scale(Vec3::Y), 1.0 / axis_scale(Vec3::Z)) * size;
    Transform { translation: position, rotation, scale }
}

pub fn placements(res: &Resources, model: &Model, world: Mat4, spacing: f32, minimum: usize) -> Result<Vec<Transform>> {
    ensure!(world.is_finite() && world.determinant().abs() > 1e-10, "model transform has zero or invalid scale");
    let inverse = world.inverse();
    let mut total = 0.0_f64;
    let mut surfaces = Vec::new();
    for points in geometry(res, model)? {
        let e1 = points[1] - points[0];
        let e2 = points[2] - points[0];
        let local_normal = e1.cross(e2).normalize_or_zero();
        let world_cross = world.transform_vector3(e1).cross(world.transform_vector3(e2));
        let area = world_cross.length() as f64 * 0.5;
        if area.is_finite() && area > 1e-10 && local_normal != Vec3::ZERO {
            total += area;
            surfaces.push((total, points, local_normal));
        }
    }
    ensure!(total.is_finite() && total > 0.0, "model has no usable surface triangles");
    let count = ((total / f64::from(spacing * spacing)).ceil() as usize).max(minimum).clamp(1, MAX_CLUMPS);
    let size = ((total / 64.0).sqrt() as f32 / 0.8).min(1.0);
    let mut placements = Vec::with_capacity(count);
    let mut face = 0;
    for i in 0..count {
        let area = total * (i as f64 + 0.5) / count as f64;
        while face + 1 < surfaces.len() && surfaces[face].0 < area {
            face += 1;
        }
        let (_, points, normal) = surfaces[face];
        let u = radical_inverse(i + 1, 2).sqrt();
        let v = radical_inverse(i + 1, 3);
        let position = points[0] * (1.0 - u) + points[1] * (u * (1.0 - v)) + points[2] * (u * v);
        placements.push(placement(
            world,
            inverse,
            position,
            normal,
            radical_inverse(i + 1, 5) * std::f32::consts::TAU,
            size,
        ));
    }
    Ok(placements)
}

pub fn terrain_placements(terrain: &Terrain, world: Mat4, spacing: f32) -> Result<Vec<Transform>> {
    ensure!(world.is_finite() && world.determinant().abs() > 1e-10, "terrain transform has zero or invalid scale");
    ensure!(terrain.size.is_finite() && terrain.size > 0.0 && terrain.resolution >= 2, "invalid terrain");
    ensure!(
        terrain.heights.len() >= (terrain.resolution as usize).saturating_mul(terrain.resolution as usize),
        "invalid terrain height grid"
    );
    let inverse = world.inverse();
    let width = world.transform_vector3(Vec3::X).length() * terrain.size;
    let depth = world.transform_vector3(Vec3::Z).length() * terrain.size;
    let desired_x = (width / spacing).ceil().max(1.0);
    let desired_z = (depth / spacing).ceil().max(1.0);
    let factor = ((desired_x as f64 * desired_z as f64) / MAX_TERRAIN_CLUMPS as f64).sqrt().max(1.0);
    let columns = ((desired_x as f64 / factor).floor() as usize).clamp(1, MAX_TERRAIN_CLUMPS);
    let rows = ((desired_z as f64 / factor).floor() as usize).clamp(1, MAX_TERRAIN_CLUMPS / columns);
    let mut result = Vec::with_capacity(rows * columns);
    let grid_max = (terrain.resolution - 1) as f32;
    for z in 0..rows {
        for x in 0..columns {
            let i = z * columns + x;
            let fx = (x as f32 + 0.25 + radical_inverse(i + 1, 2) * 0.5) / columns as f32 * grid_max;
            let fz = (z as f32 + 0.25 + radical_inverse(i + 1, 3) * 0.5) / rows as f32 * grid_max;
            let gx = (fx.floor() as u32).min(terrain.resolution - 2);
            let gz = (fz.floor() as u32).min(terrain.resolution - 2);
            let (tx, tz) = (fx - gx as f32, fz - gz as f32);
            let a = terrain.vertex(gx, gz);
            let b = terrain.vertex(gx + 1, gz);
            let c = terrain.vertex(gx, gz + 1);
            let d = terrain.vertex(gx + 1, gz + 1);
            let (position, normal) = if tx + tz <= 1.0 {
                (a + (b - a) * tx + (c - a) * tz, (c - a).cross(b - a).normalize_or_zero())
            } else {
                (d + (c - d) * (1.0 - tx) + (b - d) * (1.0 - tz), (c - b).cross(d - b).normalize_or_zero())
            };
            result.push(placement(
                world,
                inverse,
                position,
                normal,
                radical_inverse(i + 1, 5) * std::f32::consts::TAU,
                1.0,
            ));
        }
    }
    Ok(result)
}

/// Rotation-invariant metric of a transform's linear part.
pub fn metric(m: Mat4) -> [f32; 6] {
    let x = m.x_axis.truncate();
    let y = m.y_axis.truncate();
    let z = m.z_axis.truncate();
    [x.dot(x), y.dot(y), z.dot(z), x.dot(y), x.dot(z), y.dot(z)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use kit_gamesys::MeshKind;
    use std::collections::HashMap;

    #[test]
    fn samples_mesh_surfaces_and_respects_world_scale() {
        let res = Resources::in_memory(HashMap::new());
        let model = Model { mesh: MeshKind::Cube, ..Default::default() };
        let world = Mat4::from_scale(Vec3::new(4.0, 2.0, 3.0));
        let points = placements(&res, &model, world, 0.8, 64).unwrap();
        assert_eq!(points.len(), 82);
        let expected_size = ((52.0_f32 / 64.0).sqrt() / 0.8).min(1.0);
        for p in points {
            let normal = world.transform_vector3(p.rotation * Vec3::Y).normalize();
            let position = p.translation;
            let expected = if (position.x.abs() - 0.5).abs() < 1e-5 {
                Vec3::X * position.x.signum()
            } else if (position.y.abs() - 0.5).abs() < 1e-5 {
                Vec3::Y * position.y.signum()
            } else {
                assert!((position.z.abs() - 0.5).abs() < 1e-5);
                Vec3::Z * position.z.signum()
            };
            assert!(normal.dot(expected) > 0.999, "{normal:?} {expected:?}");
            for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                assert!((world.transform_vector3(p.rotation * (p.scale * axis)).length() - expected_size).abs() < 1e-4);
            }
        }
        assert_eq!(placements(&res, &model, world, 0.1, 64).unwrap().len(), MAX_CLUMPS);
        assert!(placements(&res, &model, Mat4::from_scale(Vec3::ZERO), 0.8, 64).is_err());
    }

    #[test]
    fn samples_obj_and_all_kmodel_material_slots_from_memory() {
        let mut files = HashMap::new();
        files.insert("mesh.obj".into(), b"v 0 0 0\nv 2 0 0\nv 0 0 2\nf 1 3 2\n".to_vec());
        files.insert(
            "model/mesh.kmodel".into(),
            br#"{
          "materials":[
            {"color":[1,1,1,1],"texture":null,"roughness":1,"metallic":0,"emission":[0,0,0]},
            {"color":[1,1,1,1],"texture":null,"roughness":1,"metallic":0,"emission":[0,0,0]}
          ],
          "frames":[["a.bin","b.bin"]],
          "clips":[],
          "bounds":[[0,0,0],[12,0,2]]
        }"#
            .to_vec(),
        );
        for (file, x) in [("model/a.bin", 0.0_f32), ("model/b.bin", 10.0_f32)] {
            let mut bytes = Vec::new();
            for pos in [[x, 0.0, 0.0], [x, 0.0, 2.0], [x + 2.0, 0.0, 0.0]] {
                for value in [pos[0], pos[1], pos[2], 0.0, 1.0, 0.0, 0.0, 0.0] {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
            files.insert(file.into(), bytes);
        }
        let res = Resources::in_memory(files);
        let obj = Model { mesh_asset: "mesh.obj".into(), ..Default::default() };
        let obj_points = placements(&res, &obj, Mat4::IDENTITY, 0.5, 1).unwrap();
        assert!(obj_points.iter().all(|p| p.translation.y.abs() < 1e-6));
        let bundled = Model { mesh_asset: "model/mesh.kmodel".into(), ..Default::default() };
        let points = placements(&res, &bundled, Mat4::IDENTITY, 0.5, 1).unwrap();
        assert!(points.iter().any(|p| p.translation.x < 2.0));
        assert!(points.iter().any(|p| p.translation.x > 10.0));
    }

    #[test]
    fn sphere_is_covered_on_all_sides_with_outward_blades() {
        let res = Resources::in_memory(HashMap::new());
        let sphere = Model { mesh: MeshKind::Sphere, ..Default::default() };
        let points = placements(&res, &sphere, Mat4::IDENTITY, 0.8, 64).unwrap();
        assert_eq!(points.len(), 64);
        for axis in 0..3 {
            assert!(points.iter().any(|p| p.translation[axis] > 0.3));
            assert!(points.iter().any(|p| p.translation[axis] < -0.3));
        }
        for p in points {
            assert!((p.rotation * Vec3::Y).dot(p.translation.normalize()) > 0.95);
            assert!(p.scale.x < 0.5);
        }
    }

    #[test]
    fn outward_direction_survives_rotation_and_mirrored_nonuniform_scale() {
        let res = Resources::in_memory(HashMap::new());
        let cube = Model { mesh: MeshKind::Cube, ..Default::default() };
        let world = Mat4::from_scale_rotation_translation(
            Vec3::new(-2.0, 3.0, 0.5),
            Quat::from_rotation_x(2.0) * Quat::from_rotation_z(0.7),
            Vec3::new(1.0, 2.0, 3.0),
        );
        for p in placements(&res, &cube, world, 0.8, 64).unwrap() {
            let local = p.translation;
            let outward = if (local.x.abs() - 0.5).abs() < 1e-5 {
                Vec3::X * local.x.signum()
            } else if (local.y.abs() - 0.5).abs() < 1e-5 {
                Vec3::Y * local.y.signum()
            } else {
                Vec3::Z * local.z.signum()
            };
            let normal = world.inverse().transpose().transform_vector3(outward).normalize();
            let blade = world.transform_vector3(p.rotation * Vec3::Y).normalize();
            assert!(blade.dot(normal) > 0.999, "{blade:?} {normal:?}");
        }
    }

    #[test]
    fn terrain_covers_extent_and_follows_rendered_triangles() {
        let mut terrain = Terrain::flat(8.0, 2);
        terrain.heights = vec![0.0, 2.0, 1.0, 5.0];
        let world = Mat4::from_scale_rotation_translation(
            Vec3::new(-2.0, 3.0, 0.5),
            Quat::from_rotation_z(0.3),
            Vec3::new(1.0, 2.0, 3.0),
        );
        let points = terrain_placements(&terrain, world, 1.0).unwrap();
        assert_eq!(points.len(), 64);
        assert!(points.iter().any(|p| p.translation.x < -3.5));
        assert!(points.iter().any(|p| p.translation.x > 3.5));
        assert!(points.iter().any(|p| p.translation.z < -3.0));
        assert!(points.iter().any(|p| p.translation.z > 3.0));
        for p in points {
            let tx = (p.translation.x + 4.0) / 8.0;
            let tz = (p.translation.z + 4.0) / 8.0;
            let (height, normal) = if tx + tz <= 1.0 {
                (2.0 * tx + tz, Vec3::new(-2.0, 8.0, -1.0))
            } else {
                (5.0 - 4.0 * (1.0 - tx) - 3.0 * (1.0 - tz), Vec3::new(-4.0, 8.0, -3.0))
            };
            assert!((p.translation.y - height).abs() < 1e-5);
            let normal = world.inverse().transpose().transform_vector3(normal).normalize();
            let blade = world.transform_vector3(p.rotation * Vec3::Y).normalize();
            assert!(blade.dot(normal) > 0.999);
        }
        assert_eq!(terrain_placements(&Terrain::default(), Mat4::IDENTITY, 0.8).unwrap().len(), MAX_TERRAIN_CLUMPS);
        assert!(terrain_placements(&terrain, Mat4::from_scale(Vec3::ZERO), 1.0).is_err());
    }
}
