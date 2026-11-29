//! The live block world: streamed chunks, edits, raycasts and meshing.
//!
//! Chunks are generated on worker threads around the player and meshed on
//! the main thread once their neighbors exist. Edits are kept separately
//! from generated data ("seed + diff"), so unloading a chunk never loses
//! what the player built, and the edit log is all another client needs to
//! reproduce the world.

use crate::blocks::*;
use crate::chunk::{self, CHUNK, ChunkData, PAD, Padded};
use crate::worldgen::{Generator, to_chunk};
use glam::{IVec3, Vec3};
use kit_ecs::{Entity, World};
use kit_render::draw::{Deformed, DeformedMesh, MeshPart};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Slot {
    /// `None` for an all-vacuum chunk.
    pub data: Option<Box<ChunkData>>,
    pub entity: Option<Entity>,
    pub dirty: bool,
    pub urgent: bool,
}

type Job = IVec3;
type Done = (IVec3, Option<Box<ChunkData>>);

struct Workers {
    jobs: Option<Sender<Job>>,
    done: Receiver<Done>,
    in_flight: usize,
    capacity: usize,
}

impl Workers {
    fn new(generator: Arc<Generator>) -> Self {
        let (jobs, job_rx) = channel::<Job>();
        let (done_tx, done) = channel::<Done>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let count = std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(1).clamp(1, 6));
        for i in 0..count {
            let job_rx = job_rx.clone();
            let done_tx = done_tx.clone();
            let generator = generator.clone();
            let spawned = std::thread::Builder::new().name(format!("kit-voxel-{i}")).spawn(move || {
                loop {
                    let job = match job_rx.lock() {
                        Ok(rx) => rx.recv(),
                        Err(_) => return,
                    };
                    let Ok(chunk) = job else { return };
                    if done_tx.send((chunk, generator.generate(chunk))).is_err() {
                        return;
                    }
                }
            });
            if let Err(err) = spawned {
                log::warn!("voxel worker {i}: {err}");
            }
        }
        Self { jobs: Some(jobs), done, in_flight: 0, capacity: count * 3 }
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        // Closing the job channel lets the threads finish.
        self.jobs.take();
    }
}

pub struct VoxelWorld {
    pub generator: Arc<Generator>,
    pub chunks: HashMap<IVec3, Slot>,
    pub edits: HashMap<IVec3, Block>,
    pending: HashSet<IVec3>,
    workers: Option<Workers>,
    /// Chunks within this many chunks of the player stay loaded.
    pub view_distance: i32,
    extent: (IVec3, IVec3),
    wanted: Vec<IVec3>,
    wanted_center: Option<IVec3>,
    revision: u64,
    /// Entity chunks are parented to.
    pub owner: Entity,
}

impl VoxelWorld {
    pub fn new(generator: Generator, view_distance: i32, owner: Entity, threaded: bool) -> Self {
        let generator = Arc::new(generator);
        let extent = generator.extent();
        Self {
            workers: threaded.then(|| Workers::new(generator.clone())),
            generator,
            chunks: HashMap::new(),
            edits: HashMap::new(),
            pending: HashSet::new(),
            view_distance,
            extent,
            wanted: Vec::new(),
            wanted_center: None,
            revision: 0,
            owner,
        }
    }

    fn in_extent(&self, c: IVec3) -> bool {
        c.cmpge(self.extent.0).all() && c.cmple(self.extent.1).all()
    }

    /// The block at a position, or `None` while its chunk is still loading.
    pub fn block(&self, p: IVec3) -> Option<Block> {
        let c = p.div_euclid(IVec3::splat(CHUNK as i32));
        match self.chunks.get(&c) {
            Some(slot) => Some(slot.data.as_ref().map_or(AIR, |d| {
                let l = p.rem_euclid(IVec3::splat(CHUNK as i32));
                d[chunk::index(l.x as usize, l.y as usize, l.z as usize)]
            })),
            None if !self.in_extent(c) => Some(AIR),
            None => None,
        }
    }

    /// Change a block. Returns false while its chunk is not loaded.
    pub fn set_block(&mut self, p: IVec3, block: Block) -> bool {
        let size = IVec3::splat(CHUNK as i32);
        let c = p.div_euclid(size);
        let Some(slot) = self.chunks.get_mut(&c) else { return false };
        let l = p.rem_euclid(size);
        let data = slot.data.get_or_insert_with(|| Box::new([AIR; CHUNK * CHUNK * CHUNK]));
        data[chunk::index(l.x as usize, l.y as usize, l.z as usize)] = block;
        self.edits.insert(p, block);
        // This chunk and any neighbor whose border (and occlusion) sees `p`.
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let d = IVec3::new(dx, dy, dz);
                    let touches = (0..3).all(|i| match d[i] {
                        -1 => l[i] == 0,
                        1 => l[i] == CHUNK as i32 - 1,
                        _ => true,
                    });
                    if touches {
                        if let Some(n) = self.chunks.get_mut(&(c + d)) {
                            n.dirty = true;
                            n.urgent = true;
                        }
                    }
                }
            }
        }
        true
    }

    /// A stable digest of the edit log: the "updated seed" late joiners check.
    pub fn content_hash(&self) -> u64 {
        let mut edits: Vec<_> = self.edits.iter().collect();
        edits.sort_by_key(|(p, _)| (p.x, p.y, p.z));
        let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ self.generator.settings.seed as u64;
        for (p, b) in edits {
            for v in [p.x as u32, p.y as u32, p.z as u32, *b as u32] {
                h = (h ^ v as u64).wrapping_mul(0x100_0000_01b3);
            }
        }
        h
    }

    fn accept(&mut self, c: IVec3, mut data: Option<Box<ChunkData>>) {
        let origin = c * CHUNK as i32;
        for (p, b) in self.edits.iter().filter(|(p, _)| p.div_euclid(IVec3::splat(CHUNK as i32)) == c) {
            let l = *p - origin;
            let d = data.get_or_insert_with(|| Box::new([AIR; CHUNK * CHUNK * CHUNK]));
            d[chunk::index(l.x as usize, l.y as usize, l.z as usize)] = *b;
        }
        let has_blocks = data.is_some();
        self.chunks.insert(c, Slot { data, entity: None, dirty: has_blocks, urgent: false });
        // Neighbors waiting on this one can mesh now (and fill their borders).
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if let Some(n) = self.chunks.get_mut(&(c + IVec3::new(dx, dy, dz))) {
                        if n.data.is_some() {
                            n.dirty = true;
                        }
                    }
                }
            }
        }
    }

    fn wanted_around(&mut self, center: IVec3) -> &[IVec3] {
        if self.wanted_center != Some(center) {
            let r = self.view_distance;
            let mut list = Vec::new();
            for z in -r..=r {
                for y in -r..=r {
                    for x in -r..=r {
                        let d = IVec3::new(x, y, z);
                        if d.length_squared() <= r * r && self.in_extent(center + d) {
                            list.push(center + d);
                        }
                    }
                }
            }
            list.sort_by_key(|c| (*c - center).length_squared());
            self.wanted = list;
            self.wanted_center = Some(center);
        }
        &self.wanted
    }

    /// Generate everything near `at` right now (startup and screenshots).
    pub fn load_now(&mut self, world: &mut World, at: Vec3, radius: i32) {
        let center = to_chunk(at);
        for z in -radius - 1..=radius + 1 {
            for y in -radius - 1..=radius + 1 {
                for x in -radius - 1..=radius + 1 {
                    let c = center + IVec3::new(x, y, z);
                    if !self.chunks.contains_key(&c) && self.in_extent(c) {
                        let data = self.generator.generate(c);
                        self.accept(c, data);
                    }
                }
            }
        }
        self.mesh_dirty(world, at, usize::MAX, f32::INFINITY);
    }

    /// Stream chunks in and out around `at` and mesh what is ready.
    pub fn update(&mut self, world: &mut World, at: Vec3) {
        if let Some(workers) = self.workers.as_mut() {
            let done: Vec<Done> = workers.done.try_iter().collect();
            workers.in_flight -= done.len().min(workers.in_flight);
            for (c, data) in done {
                self.pending.remove(&c);
                self.accept(c, data);
            }
        }
        let center = to_chunk(at);
        let wanted = self.wanted_around(center).to_vec();
        let mut sync_budget = if self.workers.is_none() { 6 } else { 0 };
        for c in wanted {
            if self.chunks.contains_key(&c) || self.pending.contains(&c) {
                continue;
            }
            if !self.generator.may_contain(c) {
                self.accept(c, None);
                continue;
            }
            if let Some(workers) = self.workers.as_mut() {
                if workers.in_flight >= workers.capacity {
                    continue;
                }
                if workers.jobs.as_ref().is_some_and(|jobs| jobs.send(c).is_ok()) {
                    workers.in_flight += 1;
                    self.pending.insert(c);
                }
            } else if sync_budget > 0 {
                sync_budget -= 1;
                let data = self.generator.generate(c);
                self.accept(c, data);
            }
        }
        // Unload what is far behind.
        let keep = (self.view_distance + 2).pow(2);
        let far: Vec<IVec3> =
            self.chunks.keys().filter(|c| (**c - center).length_squared() > keep).copied().collect();
        for c in far {
            if let Some(slot) = self.chunks.remove(&c) {
                if let Some(e) = slot.entity {
                    drop_chunk_entity(world, e);
                }
            }
        }
        self.mesh_dirty(world, at, 10, 5.0);
    }

    fn neighbors_ready(&self, c: IVec3) -> bool {
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let n = c + IVec3::new(dx, dy, dz);
                    if !self.chunks.contains_key(&n) && self.in_extent(n) {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn padded(&self, c: IVec3) -> Box<Padded> {
        let mut grid: Box<Padded> = Box::new([AIR; PAD * PAD * PAD]);
        let n = CHUNK as i32;
        let mut near: [Option<&ChunkData>; 27] = [None; 27];
        for dz in -1..=1i32 {
            for dy in -1..=1i32 {
                for dx in -1..=1i32 {
                    let i = ((dx + 1) + (dy + 1) * 3 + (dz + 1) * 9) as usize;
                    near[i] = self.chunks.get(&(c + IVec3::new(dx, dy, dz))).and_then(|s| s.data.as_deref());
                }
            }
        }
        for y in -1..=n {
            for z in -1..=n {
                for x in -1..=n {
                    let side = |v: i32| if v < 0 { 0 } else if v >= n { 2 } else { 1 };
                    let i = side(x) + side(y) * 3 + side(z) * 9;
                    if let Some(d) = near[i as usize] {
                        let l = IVec3::new(x, y, z).rem_euclid(IVec3::splat(n));
                        grid[chunk::padded_index(x, y, z)] = d[chunk::index(l.x as usize, l.y as usize, l.z as usize)];
                    }
                }
            }
        }
        grid
    }

    fn mesh_dirty(&mut self, world: &mut World, at: Vec3, max: usize, budget_ms: f32) {
        let center = at / CHUNK as f32;
        let mut ready: Vec<(bool, f32, IVec3)> = self
            .chunks
            .iter()
            .filter(|(_, s)| s.dirty)
            .map(|(c, s)| (!s.urgent, (c.as_vec3() + 0.5).distance_squared(center), *c))
            .filter(|(_, _, c)| self.neighbors_ready(*c))
            .collect();
        ready.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let start = std::time::Instant::now();
        for (count, (deferrable, _, c)) in ready.into_iter().enumerate() {
            let over = count >= max || start.elapsed().as_secs_f32() * 1000.0 > budget_ms;
            // Edited chunks (sorted first) always remesh this frame.
            if over && deferrable {
                break;
            }
            self.mesh_chunk(world, c);
        }
    }

    fn mesh_chunk(&mut self, world: &mut World, c: IVec3) {
        let origin = c * CHUNK as i32;
        let built = match self.chunks.get(&c).and_then(|s| s.data.as_ref()) {
            Some(_) => chunk::mesh(&self.padded(c), origin),
            None => chunk::ChunkMesh::default(),
        };
        self.revision += 1;
        let revision = self.revision;
        let owner = self.owner;
        let Some(slot) = self.chunks.get_mut(&c) else { return };
        slot.dirty = false;
        slot.urgent = false;
        if built.vertices.is_empty() {
            if let Some(e) = slot.entity.take() {
                drop_chunk_entity(world, e);
            }
            return;
        }
        let entity = *slot.entity.get_or_insert_with(|| spawn_chunk_entity(world, owner, c));
        let count = built.vertices.len() as u32;
        world.resource_or_default::<Deformed>().meshes.insert(
            entity,
            DeformedMesh {
                revision,
                vertices: built.vertices,
                parts: vec![MeshPart { material: 0, first: 0, count }],
                colors: Some(built.colors),
            },
        );
    }

    /// Remove every chunk entity (the world is being torn down).
    pub fn despawn_all(&mut self, world: &mut World) {
        for (_, slot) in self.chunks.drain() {
            if let Some(e) = slot.entity {
                drop_chunk_entity(world, e);
            }
        }
    }

    /// Step through blocks along a ray (Amanatides–Woo). Returns the first
    /// solid block and the face normal it was entered through.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max: f32) -> Option<(IVec3, IVec3)> {
        let dir = dir.normalize_or_zero();
        if dir == Vec3::ZERO {
            return None;
        }
        let mut cell = origin.floor().as_ivec3();
        let step = dir.signum().as_ivec3();
        let next = |o: f32, d: f32, c: i32| {
            if d > 0.0 {
                (c as f32 + 1.0 - o) / d
            } else if d < 0.0 {
                (o - c as f32) / -d
            } else {
                f32::INFINITY
            }
        };
        let mut t_max = Vec3::new(next(origin.x, dir.x, cell.x), next(origin.y, dir.y, cell.y), next(origin.z, dir.z, cell.z));
        let t_delta = Vec3::new(1.0 / dir.x.abs(), 1.0 / dir.y.abs(), 1.0 / dir.z.abs());
        let mut normal = IVec3::ZERO;
        let mut t = 0.0;
        while t <= max {
            if self.block(cell).is_some_and(solid) {
                return Some((cell, normal));
            }
            let axis = if t_max.x < t_max.y && t_max.x < t_max.z {
                0
            } else if t_max.y < t_max.z {
                1
            } else {
                2
            };
            t = t_max[axis];
            t_max[axis] += t_delta[axis];
            cell[axis] += step[axis];
            normal = IVec3::ZERO;
            normal[axis] = -step[axis];
        }
        None
    }
}

fn spawn_chunk_entity(world: &mut World, owner: Entity, c: IVec3) -> Entity {
    let origin = (c * CHUNK as i32).as_vec3();
    let e = kit_scene::spawn_node(world, &format!("Chunk {} {} {}", c.x, c.y, c.z), kit_scene::Transform::from_xyz(origin.x, origin.y, origin.z));
    world.insert(e, kit_gamesys::Model { color: glam::Vec4::ONE, ..Default::default() });
    if world.is_alive(owner) {
        kit_scene::set_parent(world, e, owner);
    }
    e
}

fn drop_chunk_entity(world: &mut World, e: Entity) {
    if let Some(mut deformed) = world.try_resource_mut::<Deformed>() {
        deformed.meshes.remove(&e);
    }
    kit_scene::despawn_recursive(world, e);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worldgen::{PAD_Y, WorldSettings};

    fn world() -> (World, VoxelWorld) {
        let mut w = World::new();
        let owner = kit_scene::spawn_node(&mut w, "owner", Default::default());
        let vw = VoxelWorld::new(Generator::new(WorldSettings::default()), 3, owner, false);
        (w, vw)
    }

    #[test]
    fn loads_meshes_edits_and_raycasts() {
        let (mut w, mut vw) = world();
        let spawn = vw.generator.spawn_point();
        vw.load_now(&mut w, spawn, 1);
        assert!(!w.resource::<Deformed>().meshes.is_empty(), "spawn area produced chunk meshes");
        let pad = IVec3::new(2, PAD_Y, 2);
        assert_eq!(vw.block(pad), Some(HULL));
        let hit = vw.raycast(Vec3::new(2.5, PAD_Y as f32 + 3.5, 2.5), Vec3::NEG_Y, 8.0);
        assert_eq!(hit, Some((pad, IVec3::Y)));
        assert!(vw.set_block(pad, AIR));
        assert_eq!(vw.block(pad), Some(AIR));
        assert_eq!(vw.edits.get(&pad), Some(&AIR));
        let before = vw.content_hash();
        vw.set_block(pad + IVec3::Y * 2, LAMP);
        assert_ne!(before, vw.content_hash());
        // Edits survive unloading and reloading.
        vw.despawn_all(&mut w);
        vw.load_now(&mut w, spawn, 1);
        assert_eq!(vw.block(pad), Some(AIR));
        assert_eq!(vw.block(pad + IVec3::Y * 2), Some(LAMP));
    }

    #[test]
    fn worker_threads_stream_chunks_in() {
        let mut w = World::new();
        let owner = kit_scene::spawn_node(&mut w, "owner", Default::default());
        let mut vw = VoxelWorld::new(Generator::new(WorldSettings::default()), 2, owner, true);
        let at = vw.generator.spawn_point();
        for _ in 0..400 {
            vw.update(&mut w, at);
            if vw.block(IVec3::new(2, PAD_Y, 2)).is_some() && vw.pending.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(vw.block(IVec3::new(2, PAD_Y, 2)), Some(HULL));
    }
}
