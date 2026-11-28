//! Placement and linked sculpting for adjacent terrain tiles.

use std::collections::{HashMap, HashSet};

use kit::ecs::{Entity, World};
use kit::gamesys::{ExtraData, SculptTool, Terrain};
use kit::math::{Mat4, Vec2, Vec3};
use kit::scene::{GlobalTransform, Transform};

const KEY: &str = "terrain_stitch_group";
const SIDES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

#[derive(Clone)]
pub struct Placement {
    pub transform: Transform,
    pub terrain: Terrain,
    neighbors: Vec<Entity>,
}

impl Placement {
    pub fn draw_ghost(&self, painter: &egui::Painter, rect: egui::Rect, view: &kit::render::View) {
        let terrain = &self.terrain;
        let matrix = self.transform.matrix();
        let last = terrain.resolution - 1;
        let steps = 12.min(last);
        let project = |x: u32, z: u32| {
            let world = matrix.transform_point3(terrain.vertex(x * last / steps, z * last / steps));
            crate::canvas::to_screen(view.view_proj(), rect, world)
        };
        let fill = egui::Color32::from_rgba_unmultiplied(187, 162, 255, 45);
        let stroke = egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(187, 162, 255, 140));
        for z in 0..steps {
            for x in 0..steps {
                if let [Some(a), Some(b), Some(c), Some(d)] =
                    [project(x, z), project(x + 1, z), project(x + 1, z + 1), project(x, z + 1)]
                {
                    painter.add(egui::Shape::convex_polygon(vec![a, b, c, d], fill, stroke));
                }
            }
        }
    }
}

fn group(world: &World, e: Entity) -> Option<String> {
    world.get::<ExtraData>(e)?.0.get(KEY)?.as_str().map(str::to_owned)
}

pub fn linked(world: &World, e: Entity) -> bool {
    let Some(g) = group(world, e) else { return false };
    world
        .query::<(Terrain, ExtraData)>()
        .into_iter()
        .any(|other| other != e && group(world, other).as_deref() == Some(&g))
}

pub fn same_group(world: &World, a: Entity, b: Entity) -> bool {
    group(world, a).is_some_and(|g| group(world, b).as_deref() == Some(&g))
}

fn set_group(world: &mut World, e: Entity, group: &str) {
    let mut extra = world.get_cloned::<ExtraData>(e).unwrap_or_default();
    extra.0.insert(KEY.into(), group.into());
    world.insert(e, extra);
}

fn compatible(a: Mat4, b: Mat4) -> bool {
    (0..3).all(|i| (a.col(i).truncate() - b.col(i).truncate()).length() <= 1e-4)
}

fn valid_transform(m: Mat4) -> bool {
    if !m.is_finite() || m.determinant().abs() < 1e-8 {
        return false;
    }
    let rebuilt = Transform::from_matrix(m).matrix();
    (0..4).all(|i| (rebuilt.col(i) - m.col(i)).length() < 1e-3)
}

fn sample_edge(t: &Terrain, dx: i32, dz: i32, i: u32) -> f32 {
    let last = t.resolution - 1;
    match (dx, dz) {
        (1, 0) => t.sample(last, i),
        (-1, 0) => t.sample(0, i),
        (0, 1) => t.sample(i, last),
        (0, -1) => t.sample(i, 0),
        _ => unreachable!(),
    }
}

fn edge_index(t: &Terrain, dx: i32, dz: i32, i: u32) -> usize {
    let last = t.resolution - 1;
    let (x, z) = match (dx, dz) {
        (1, 0) => (last, i),
        (-1, 0) => (0, i),
        (0, 1) => (i, last),
        (0, -1) => (i, 0),
        _ => unreachable!(),
    };
    (z * t.resolution + x) as usize
}

/// Build a candidate without mutating the scene; all touching edges must match.
fn candidate(world: &World, source: Entity, dx: i32, dz: i32, seed: u32) -> Option<Placement> {
    let source_t = world.get_cloned::<Terrain>(source)?;
    if source_t.resolution < 2 || source_t.heights.len() != source_t.resolution as usize * source_t.resolution as usize
    {
        return None;
    }
    let source_m = world.get::<GlobalTransform>(source)?.0;
    if !valid_transform(source_m) || !source_t.size.is_finite() || source_t.size <= 0.0 {
        return None;
    }
    let matrix =
        source_m * Mat4::from_translation(Vec3::new(dx as f32 * source_t.size, 0.0, dz as f32 * source_t.size));
    let inv = matrix.inverse();
    let half = source_t.size * 0.5;
    let tolerance = source_t.size * 1e-4 + 1e-4;
    let mut neighbors = Vec::new();
    let mut edges = Vec::new();
    for (e, t) in world.storage::<Terrain>()?.iter() {
        let Some(g) = world.get::<GlobalTransform>(e) else { continue };
        let rel = inv * g.0;
        if !rel.is_finite() || !t.size.is_finite() || t.size <= 0.0 {
            continue;
        }
        let h = t.size * 0.5;
        let corners = [Vec3::new(-h, 0.0, -h), Vec3::new(h, 0.0, -h), Vec3::new(-h, 0.0, h), Vec3::new(h, 0.0, h)]
            .map(|p| rel.transform_point3(p));
        let min_x = corners.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
        let max_x = corners.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
        let min_z = corners.iter().map(|p| p.z).fold(f32::INFINITY, f32::min);
        let max_z = corners.iter().map(|p| p.z).fold(f32::NEG_INFINITY, f32::max);
        let overlap_x = half.min(max_x) - (-half).max(min_x);
        let overlap_z = half.min(max_z) - (-half).max(min_z);
        if overlap_x > tolerance && overlap_z > tolerance {
            return None;
        }
        let touches =
            overlap_x >= -tolerance && overlap_z >= -tolerance && (overlap_x > tolerance || overlap_z > tolerance);
        if !touches {
            continue;
        }
        let center = rel.w_axis.truncate();
        let side = SIDES.into_iter().find(|(x, z)| {
            (center.x - *x as f32 * source_t.size).abs() <= tolerance
                && (center.z - *z as f32 * source_t.size).abs() <= tolerance
                && center.y.abs() <= tolerance
        });
        if !compatible(matrix, g.0)
            || (t.size - source_t.size).abs() > tolerance
            || t.resolution != source_t.resolution
            || t.heights.len() != source_t.heights.len()
            || side.is_none()
        {
            return None;
        }
        let (sx, sz) = side.unwrap();
        neighbors.push(e);
        edges.push((sx, sz, t.clone()));
    }
    if !neighbors.contains(&source) {
        return None;
    }
    let mut terrain = source_t.clone();
    generate_hills(&mut terrain, matrix, seed, 6.0, 0.5);
    blend_edges(&mut terrain, edges)?;
    Some(Placement { transform: Transform::from_matrix(matrix), terrain, neighbors })
}

fn generate_hills(terrain: &mut Terrain, matrix: Mat4, seed: u32, height: f32, roughness: f32) {
    let offset = -matrix.inverse().transform_point3(Vec3::ZERO);
    terrain.generate_at(seed, height, roughness, Vec2::new(offset.x, offset.z));
}

fn blend_edges(terrain: &mut Terrain, mut edges: Vec<(i32, i32, Terrain)>) -> Option<()> {
    let n = terrain.resolution;
    edges.sort_by_key(|(x, z, _)| (*x, *z));
    let mut written = HashMap::<usize, f32>::new();
    for (sx, sz, neighbor) in edges {
        for i in 0..n {
            let index = edge_index(terrain, sx, sz, i);
            let height = sample_edge(&neighbor, -sx, -sz, i);
            if !height.is_finite() || written.get(&index).is_some_and(|h| *h != height) {
                return None;
            }
            written.insert(index, height);
            let correction = height - terrain.heights[index];
            // Fade the seam correction to zero before the far half of the tile.
            for step in 1..n.div_ceil(2) {
                let f = 2.0 * step as f32 / (n - 1) as f32;
                let weight = 1.0 - f * f * (3.0 - 2.0 * f);
                let interior = index as i64 - step as i64 * (sx as i64 + sz as i64 * n as i64);
                terrain.heights[interior as usize] += correction * weight;
            }
            terrain.heights[index] = height;
        }
    }
    Some(())
}

/// Choose an unoccupied edge close to the pointer ray.
pub fn placement_at(world: &World, ray: &kit::render::pick::Ray) -> Option<Placement> {
    let terrains = world.storage::<Terrain>()?;
    let mut choices = Vec::new();
    for (e, t) in terrains.iter() {
        if !kit::scene::is_active(world, e) {
            continue;
        }
        let Some(g) = world.get::<GlobalTransform>(e) else { continue };
        if !valid_transform(g.0) || !t.size.is_finite() || t.size <= 0.0 {
            continue;
        }
        let up = g.0.y_axis.truncate().normalize_or_zero();
        let Some(hit) = crate::canvas::hit_plane(ray, (g.0.w_axis.truncate(), up)) else { continue };
        let local = g.0.inverse().transform_point3(hit);
        for (dx, dz) in SIDES {
            let distance = Vec2::new(local.x - dx as f32 * t.size, local.z - dz as f32 * t.size).length();
            if distance <= t.size * 0.8 {
                choices.push((distance / t.size, e, dx, dz));
            }
        }
    }
    drop(terrains);
    choices.sort_by(|a, b| a.0.total_cmp(&b.0));
    choices.into_iter().find_map(|(_, e, x, z)| candidate(world, e, x, z, 1))
}

pub fn place(ed: &mut crate::state::Editor, placement: Placement) -> Entity {
    let groups: HashSet<_> = placement.neighbors.iter().filter_map(|e| group(ed.world(), *e)).collect();
    let name = groups.iter().min().cloned().unwrap_or_else(|| {
        let used: HashSet<_> =
            ed.world().query::<(ExtraData,)>().into_iter().filter_map(|e| group(ed.world(), e)).collect();
        (1..).map(|i| format!("terrain-{i}")).find(|g| !used.contains(g)).unwrap()
    });
    let merge: Vec<_> = ed
        .world()
        .query::<(ExtraData,)>()
        .into_iter()
        .filter(|e| group(ed.world(), *e).is_some_and(|g| groups.contains(&g)))
        .collect();
    for e in placement.neighbors.iter().copied().chain(merge) {
        set_group(&mut ed.app.world, e, &name);
    }
    let e = ed.spawn(crate::state::Preset::Empty, None);
    *ed.app.world.get_mut::<kit::scene::Name>(e).unwrap() = kit::scene::Name("Stitched Terrain".into());
    *ed.app.world.get_mut::<Transform>(e).unwrap() = placement.transform;
    ed.app.world.insert(e, placement.terrain);
    set_group(&mut ed.app.world, e, &name);
    kit::scene::propagate_transforms(&mut ed.app.world);
    e
}

struct Tile {
    entity: Entity,
    x: i64,
    z: i64,
    terrain: Terrain,
}

fn tiles(world: &World, selected: Entity, brush: Option<(Vec3, f32)>) -> Vec<Tile> {
    let (Some(group), Some(base), Some(base_matrix)) = (
        group(world, selected),
        world.get_cloned::<Terrain>(selected),
        world.get::<GlobalTransform>(selected).map(|g| g.0),
    ) else {
        return Vec::new();
    };
    if !valid_transform(base_matrix) || base.size <= 0.0 || base.resolution < 2 {
        return Vec::new();
    }
    let mut tiles = Vec::new();
    for e in world.query::<(Terrain, GlobalTransform, ExtraData)>() {
        if self::group(world, e).as_deref() != Some(&group) {
            continue;
        }
        let (Some(t), Some(m)) = (world.get::<Terrain>(e), world.get::<GlobalTransform>(e).map(|g| g.0)) else {
            continue;
        };
        if t.resolution != base.resolution
            || (t.size - base.size).abs() > 1e-4
            || t.heights.len() != (t.resolution as usize * t.resolution as usize)
            || !compatible(base_matrix, m)
        {
            continue;
        }
        let p = base_matrix.inverse().transform_point3(m.w_axis.truncate());
        let x = (p.x / base.size).round();
        let z = (p.z / base.size).round();
        if (p.x - x * base.size).abs() > 1e-3 || (p.z - z * base.size).abs() > 1e-3 || p.y.abs() > 1e-3 {
            continue;
        }
        if let Some((hit, radius)) = brush {
            let q = m.inverse().transform_point3(hit);
            let d = Vec2::new((q.x.abs() - t.size * 0.5).max(0.0), (q.z.abs() - t.size * 0.5).max(0.0));
            if d.length() > radius + t.cell() {
                continue;
            }
        }
        tiles.push(Tile { entity: e, x: x as i64, z: z as i64, terrain: t.clone() });
    }
    tiles
}

/// Regenerate a placed tile against its neighbors' current heights.
pub fn regenerate(world: &World, e: Entity, terrain: &mut Terrain, seed: u32, height: f32, roughness: f32) {
    let neighbors = tiles(world, e, None);
    let Some(matrix) = world.get::<GlobalTransform>(e).map(|g| g.0).filter(|m| valid_transform(*m)) else {
        terrain.generate(seed, height, roughness);
        return;
    };
    let mut edges = Vec::new();
    let mut corners = Vec::new();
    let last = terrain.resolution - 1;
    for tile in neighbors.into_iter().filter(|tile| tile.entity != e) {
        if tile.x.abs() + tile.z.abs() == 1 {
            edges.push((tile.x as i32, tile.z as i32, tile.terrain));
        } else if tile.x.abs() == 1 && tile.z.abs() == 1 {
            let x = if tile.x > 0 { last } else { 0 };
            let z = if tile.z > 0 { last } else { 0 };
            corners.push(((z * terrain.resolution + x) as usize, tile.terrain.sample(last - x, last - z)));
        }
    }
    let mut generated = terrain.clone();
    generate_hills(&mut generated, matrix, seed, height, roughness);
    if blend_edges(&mut generated, edges).is_some() {
        for (index, height) in corners {
            generated.heights[index] = height;
        }
        *terrain = generated;
    }
}

fn synchronize(world: &mut World, selected: Entity, mut tiles: Vec<Tile>) {
    let mut edges: HashMap<(i64, i64), Vec<(usize, usize)>> = HashMap::new();
    for (i, tile) in tiles.iter().enumerate() {
        let n = tile.terrain.resolution;
        let last = n - 1;
        for z in 0..n {
            for x in 0..n {
                if x != 0 && z != 0 && x != last && z != last {
                    continue;
                }
                let key = (tile.x * i64::from(last) + i64::from(x), tile.z * i64::from(last) + i64::from(z));
                edges.entry(key).or_default().push((i, (z * n + x) as usize));
            }
        }
    }
    for refs in edges.values().filter(|v| v.len() > 1) {
        let chosen = refs.iter().find(|(i, _)| tiles[*i].entity == selected).copied().unwrap_or(refs[0]);
        let height = tiles[chosen.0].terrain.heights[chosen.1];
        for &(i, index) in refs {
            tiles[i].terrain.heights[index] = height;
        }
    }
    for tile in tiles {
        world.insert(tile.entity, tile.terrain);
    }
}

pub fn sync_after_change(world: &mut World, selected: Entity) {
    let tiles = tiles(world, selected, None);
    synchronize(world, selected, tiles);
}

pub fn sculpt(
    world: &mut World,
    selected: Entity,
    hit: Vec3,
    radius: f32,
    amount: f32,
    target: f32,
    tool: SculptTool,
) -> bool {
    let mut tiles = tiles(world, selected, Some((hit, radius)));
    if tiles.is_empty() {
        return false;
    }
    for tile in &mut tiles {
        let Some(m) = world.get::<GlobalTransform>(tile.entity).map(|g| g.0) else { continue };
        let p = m.inverse().transform_point3(hit);
        tile.terrain.sculpt(tool, Vec2::new(p.x, p.z), radius, amount, target);
    }
    synchronize(world, selected, tiles);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Editor, Preset};
    use kit::math::Quat;

    fn editor() -> (Editor, Entity) {
        let mut ed = Editor::new();
        ed.new_scene("main.kscene");
        let e = ed.spawn(Preset::Terrain, None);
        ed.app.world.insert(e, Terrain::flat(8.0, 9));
        ed.track_changes(true);
        (ed, e)
    }

    fn assert_edge(world: &World, a: Entity, b: Entity, dx: i32, dz: i32) {
        let a = world.get::<Terrain>(a).unwrap();
        let b = world.get::<Terrain>(b).unwrap();
        for i in 0..a.resolution {
            assert!((sample_edge(&a, dx, dz, i) - sample_edge(&b, -dx, -dz, i)).abs() < 1e-5);
        }
    }

    #[test]
    fn placement_copies_edges_and_respects_occupied_and_transformed_tiles() {
        let (mut ed, a) = editor();
        let mut transform = Transform::from_xyz(3.0, 2.0, -4.0);
        transform.rotation = Quat::from_rotation_y(0.7);
        transform.scale = Vec3::splat(1.5);
        *ed.app.world.get_mut::<Transform>(a).unwrap() = transform;
        {
            let mut t = ed.app.world.get_mut::<Terrain>(a).unwrap();
            for z in 0..9 {
                t.heights[(z * 9 + 8) as usize] = z as f32 * 0.25;
            }
        }
        kit::scene::propagate_transforms(&mut ed.app.world);
        let ghost = candidate(ed.world(), a, 1, 0, 1).unwrap();
        let expected = transform.matrix().transform_point3(Vec3::new(8.0, 0.0, 0.0));
        assert!(ghost.transform.translation.distance(expected) < 1e-4);
        let b = place(&mut ed, ghost);
        assert_edge(ed.world(), a, b, 1, 0);
        assert!(candidate(ed.world(), a, 1, 0, 1).is_none());
        assert!(same_group(ed.world(), a, b));
    }

    #[test]
    fn stitched_tiles_generate_seeded_hills_from_a_flat_edge() {
        let (ed, a) = editor();
        let first = candidate(ed.world(), a, 1, 0, 7).unwrap().terrain;
        let repeated = candidate(ed.world(), a, 1, 0, 7).unwrap().terrain;
        let different = candidate(ed.world(), a, 1, 0, 9).unwrap().terrain;
        assert_eq!(first.heights, repeated.heights);
        assert_ne!(first.heights, different.heights);
        for z in 0..first.resolution {
            assert_eq!(first.sample(0, z), 0.0);
            assert_eq!(different.sample(0, z), 0.0);
        }
        let far_edge: Vec<_> = (0..first.resolution).map(|z| first.sample(first.resolution - 1, z)).collect();
        assert!(far_edge.windows(2).any(|h| (h[0] - h[1]).abs() > 0.01));
    }

    #[test]
    fn regenerating_an_existing_flat_tile_keeps_shared_edges() {
        let (mut ed, a) = editor();
        let mut ghost = candidate(ed.world(), a, 1, 0, 1).unwrap();
        ghost.terrain.flatten_all(0.0);
        let b = place(&mut ed, ghost);
        let source = ed.world().get_cloned::<Terrain>(a).unwrap();
        let mut terrain = ed.world().get_cloned::<Terrain>(b).unwrap();
        regenerate(ed.world(), b, &mut terrain, 17, 6.0, 0.5);
        assert!(terrain.heights.iter().any(|height| *height > 0.1));
        ed.app.world.insert(b, terrain);
        assert_edge(ed.world(), a, b, 1, 0);
        assert_eq!(ed.world().get_cloned::<Terrain>(a).unwrap(), source);
    }

    #[test]
    fn sculpting_crosses_edges_and_four_tile_corners_from_either_side() {
        let (mut ed, a) = editor();
        let ghost = candidate(ed.world(), a, 1, 0, 1).unwrap();
        let b = place(&mut ed, ghost);
        let ghost = candidate(ed.world(), a, 0, 1, 1).unwrap();
        let c = place(&mut ed, ghost);
        let ghost = candidate(ed.world(), b, 0, 1, 1).unwrap();
        let d = place(&mut ed, ghost);
        for selected in [a, d] {
            assert!(sculpt(&mut ed.app.world, selected, Vec3::new(4.0, 0.0, 4.0), 2.0, 1.0, 0.0, SculptTool::Raise));
            assert_edge(ed.world(), a, b, 1, 0);
            assert_edge(ed.world(), a, c, 0, 1);
            assert_edge(ed.world(), b, d, 0, 1);
            assert_edge(ed.world(), c, d, 1, 0);
        }
        let t = ed.world().get::<Terrain>(a).unwrap();
        assert!(t.sample(8, 8) > 1.9);
        assert!(ed.world().get::<Terrain>(d).unwrap().sample(1, 1) > 0.0);
    }

    #[test]
    fn incompatible_neighbor_and_conflicting_corners_are_rejected() {
        let (mut ed, a) = editor();
        let ghost = candidate(ed.world(), a, 1, 0, 1).unwrap();
        let b = place(&mut ed, ghost);
        let mut incompatible = ed.world().get_cloned::<Terrain>(b).unwrap();
        incompatible.resample(17);
        ed.app.world.insert(b, incompatible);
        assert!(candidate(ed.world(), a, 0, 1, 1).is_some());
        assert!(candidate(ed.world(), a, 1, 0, 1).is_none());
        let ghost = candidate(ed.world(), a, 0, 1, 1).unwrap();
        let c = place(&mut ed, ghost);
        assert!(candidate(ed.world(), c, 1, 0, 1).is_none());
        let mut t = ed.world().get_cloned::<Terrain>(b).unwrap();
        t.resample(9);
        t.heights[8 * 9] = 3.0;
        ed.app.world.insert(b, t);
        assert!(candidate(ed.world(), c, 1, 0, 1).is_none());
    }

    #[test]
    fn links_survive_scene_roundtrip_and_undo_redo() {
        let (mut ed, a) = editor();
        let ghost = candidate(ed.world(), a, 1, 0, 1).unwrap();
        place(&mut ed, ghost);
        ed.track_changes(true);
        let scene = kit::gamesys::save_scene(ed.world());
        let json = scene.to_json();
        let restored = kit::gamesys::SceneFile::from_json(&json).unwrap();
        assert_eq!(restored.to_json(), json);
        for (saved, original) in restored.entities.iter().zip(&scene.entities) {
            if let (Some(saved), Some(original)) = (&saved.terrain, &original.terrain) {
                assert!(saved.heights.iter().zip(&original.heights).all(|(a, b)| (a - b).abs() <= 0.000_501));
            }
        }
        assert_eq!(restored.entities.iter().filter(|e| e.extra.contains_key(KEY)).count(), 2);
        ed.undo();
        assert_eq!(
            kit::gamesys::save_scene(ed.world()).entities.iter().filter(|e| e.extra.contains_key(KEY)).count(),
            0
        );
        ed.redo();
        let entities = ed.world().query::<(Terrain, ExtraData)>();
        assert_eq!(entities.len(), 2);
        assert!(same_group(ed.world(), entities[0], entities[1]));
    }
}
