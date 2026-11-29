//! First-person explorer: walk, jump and jetpack in low gravity, mine and
//! place blocks, with a small in-view HUD (crosshair, hotbar, fuel) made of
//! camera-attached models.

use crate::blocks::*;
use crate::world::VoxelWorld;
use glam::{EulerRot, IVec3, Quat, Vec3, Vec4};
use kit_ecs::{Entity, World};
use kit_gamesys::{MeshKind, Model, ShadowCaster};
use kit_input::Input;
use kit_scene::Transform;

const HALF_WIDTH: f32 = 0.3;
const HEIGHT: f32 = 1.8;
const EYE: f32 = 1.62;
/// HUD depth in front of the eye (inside the player's box, so walls never
/// cover it), and the scale that maps a 0.5-unit layout down to it.
const HUD_DEPTH: f32 = 0.12;
const HUD_K: f32 = HUD_DEPTH / 0.5;

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerSettings {
    pub sensitivity: f32,
    pub reach: f32,
    pub walk_speed: f32,
    pub gravity: f32,
    pub jump_speed: f32,
    pub jetpack: bool,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self { sensitivity: 0.0022, reach: 6.0, walk_speed: 4.8, gravity: 13.0, jump_speed: 7.2, jetpack: true }
    }
}

struct Hud {
    crosshair: [Entity; 2],
    slots: [Entity; 9],
    swatches: [Entity; 9],
    fuel: Entity,
    held: Entity,
    highlight: Entity,
}

struct Debris {
    entity: Entity,
    velocity: Vec3,
    life: f32,
}

pub struct Player {
    pub camera: Entity,
    pub settings: PlayerSettings,
    /// Feet position, in world-local block units.
    pub position: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub grounded: bool,
    pub flying: bool,
    pub fuel: f32,
    pub selected: usize,
    since_jump: f32,
    mining: Option<(IVec3, f32)>,
    place_cooldown: f32,
    swing: f32,
    hud: Option<Hud>,
    debris: Vec<Debris>,
    spawn: Vec3,
}

const FUEL_MAX: f32 = 2.6;

impl Player {
    pub fn new(world: &World, camera: Entity, settings: PlayerSettings, spawn: Vec3) -> Self {
        // Keep the scene camera's heading.
        let (yaw, pitch) = world
            .get::<Transform>(camera)
            .map(|t| {
                let f = t.forward();
                (-f.x.atan2(-f.z), f.y.clamp(-1.0, 1.0).asin())
            })
            .unwrap_or((0.0, 0.0));
        Self {
            camera,
            settings,
            position: spawn,
            velocity: Vec3::ZERO,
            yaw,
            pitch: pitch.clamp(-1.2, 1.2),
            grounded: false,
            flying: false,
            fuel: FUEL_MAX,
            selected: 0,
            since_jump: 1.0,
            mining: None,
            place_cooldown: 0.0,
            swing: 0.0,
            hud: None,
            debris: Vec::new(),
            spawn,
        }
    }

    fn rotation(&self) -> Quat {
        Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, 0.0)
    }

    pub fn eye(&self) -> Vec3 {
        self.position + Vec3::Y * EYE
    }

    fn collides(&self, voxels: &VoxelWorld, pos: Vec3) -> Option<(IVec3, IVec3)> {
        let lo = (pos - Vec3::new(HALF_WIDTH, 0.0, HALF_WIDTH)).floor().as_ivec3();
        let hi = (pos + Vec3::new(HALF_WIDTH, HEIGHT, HALF_WIDTH) - 1e-4).floor().as_ivec3();
        for y in lo.y..=hi.y {
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    // Unloaded chunks are solid, so nobody falls through them.
                    if voxels.block(IVec3::new(x, y, z)).is_none_or(solid) {
                        return Some((lo, hi));
                    }
                }
            }
        }
        None
    }

    fn move_axis(&mut self, voxels: &VoxelWorld, axis: usize, delta: f32) {
        if delta == 0.0 {
            return;
        }
        let mut next = self.position;
        next[axis] += delta;
        if self.collides(voxels, next).is_none() {
            self.position = next;
            return;
        }
        // Slide up to the face of the block we ran into.
        let extent_lo = if axis == 1 { 0.0 } else { HALF_WIDTH };
        let extent_hi = if axis == 1 { HEIGHT } else { HALF_WIDTH };
        let snapped = if delta > 0.0 {
            ((self.position[axis] + extent_hi + delta).floor() - extent_hi) - 1e-3
        } else {
            ((self.position[axis] - extent_lo + delta).floor() + 1.0 + extent_lo) + 1e-3
        };
        let mut candidate = self.position;
        candidate[axis] = if delta > 0.0 { snapped.max(self.position[axis]) } else { snapped.min(self.position[axis]) };
        if self.collides(voxels, candidate).is_none() {
            self.position = candidate;
        }
        if axis == 1 && delta < 0.0 {
            self.grounded = true;
        }
        self.velocity[axis] = 0.0;
    }

    pub fn update(&mut self, world: &mut World, voxels: &mut VoxelWorld, dt: f32, void_floor: f32) {
        let dt = dt.min(0.05);
        self.ensure_hud(world);
        let (mut locked, look, wish, jump_pressed, jump_down, down, sprint, toggles) = {
            let input = world.resource::<Input>();
            let look = input.mouse_delta;
            let wish = Vec3::new(
                input.axis("a", "d") + input.analog("leftx"),
                0.0,
                input.axis("s", "w") + input.analog("lefty"),
            );
            let toggles = (
                input.pressed("f"),
                input.pressed("escape"),
                (1..=9).find(|n| input.pressed(&n.to_string())),
                input.scroll,
                input.pressed("r"),
            );
            (
                input.mouse_locked,
                look,
                wish,
                input.pressed("space") || input.pressed("pada"),
                input.down("space") || input.down("pada"),
                input.down("ctrl") || input.down("c"),
                input.down("shift"),
                toggles,
            )
        };
        let (fly_toggle, escape, slot, scroll, respawn) = toggles;
        let (click_left, hold_left, hold_right, click_right, click_middle, arrows, pad_look) = {
            let input = world.resource::<Input>();
            (
                input.pressed("mouseleft"),
                input.down("mouseleft") || input.analog("righttrigger") > 0.5,
                input.down("mouseright"),
                input.pressed("mouseright"),
                input.pressed("mousemiddle"),
                glam::Vec2::new(input.axis("left", "right"), input.axis("down", "up")),
                glam::Vec2::new(input.analog("rightx"), input.analog("righty")),
            )
        };
        // Pointer capture: click to grab the mouse, Escape to let it go.
        let mut consumed_click = false;
        if escape && locked {
            world.resource_mut::<Input>().mouse_locked = false;
            locked = false;
        } else if click_left && !locked {
            world.resource_mut::<Input>().mouse_locked = true;
            locked = true;
            consumed_click = true;
        }
        if locked {
            self.yaw -= look.x * self.settings.sensitivity;
            self.pitch -= look.y * self.settings.sensitivity;
        }
        let turn = (arrows + pad_look) * 2.4 * dt;
        self.yaw -= turn.x;
        self.pitch += turn.y;
        self.pitch = self.pitch.clamp(-1.55, 1.55);

        if fly_toggle {
            self.flying = !self.flying;
            self.velocity = Vec3::ZERO;
        }
        if let Some(n) = slot {
            self.selected = n - 1;
        }
        if scroll != 0.0 {
            self.selected = (self.selected as i32 - scroll.signum() as i32).rem_euclid(HOTBAR.len() as i32) as usize;
        }
        if respawn || self.position.y < void_floor {
            self.position = self.spawn;
            self.velocity = Vec3::ZERO;
        }

        // Movement in the plane we're facing.
        let heading = Quat::from_rotation_y(self.yaw);
        let mut wish = heading * Vec3::new(wish.x, 0.0, -wish.z);
        if wish.length_squared() > 1.0 {
            wish = wish.normalize();
        }
        let speed = self.settings.walk_speed * if sprint { 1.65 } else { 1.0 } * if self.flying { 2.2 } else { 1.0 };
        let control = if self.grounded || self.flying { 14.0 } else { 3.0 };
        let target = wish * speed;
        let blend = (control * dt).min(1.0);
        self.velocity.x += (target.x - self.velocity.x) * blend;
        self.velocity.z += (target.z - self.velocity.z) * blend;

        self.since_jump += dt;
        if self.flying {
            let vertical = (jump_down as i32 - down as i32) as f32 * speed;
            self.velocity.y += (vertical - self.velocity.y) * blend;
        } else {
            self.velocity.y -= self.settings.gravity * dt;
            if jump_pressed && self.grounded {
                self.velocity.y = self.settings.jump_speed;
                self.since_jump = 0.0;
            } else if jump_down && !self.grounded && self.settings.jetpack && self.fuel > 0.0 && self.since_jump > 0.22 {
                // Jetpack: thrust beats gravity, capped climb rate.
                self.velocity.y = (self.velocity.y + (self.settings.gravity + 16.0) * dt).min(6.5);
                self.fuel = (self.fuel - dt).max(0.0);
            }
            self.velocity.y = self.velocity.y.max(-40.0);
        }
        if self.grounded || self.flying {
            self.fuel = (self.fuel + dt * 1.1).min(FUEL_MAX);
        }

        // Swept, axis-by-axis collision in small steps.
        let travel = self.velocity * dt;
        let steps = (travel.abs().max_element() / 0.4).ceil().max(1.0) as i32;
        self.grounded = false;
        for _ in 0..steps {
            let step = travel / steps as f32;
            self.move_axis(voxels, 1, step.y);
            self.move_axis(voxels, 0, step.x);
            self.move_axis(voxels, 2, step.z);
        }

        // Aim, mine and build.
        let eye = self.eye();
        let forward = self.rotation() * Vec3::NEG_Z;
        let target = voxels.raycast(eye, forward, self.settings.reach);
        self.place_cooldown -= dt;
        self.swing = (self.swing - dt * 4.0).max(0.0);
        match target {
            Some((cell, _)) if locked && hold_left && !consumed_click => {
                let block = voxels.block(cell).unwrap_or(AIR);
                let hardness = info_of(block).hardness.max(0.05);
                let progress = match self.mining {
                    Some((at, p)) if at == cell => p + dt / hardness,
                    _ => dt / hardness,
                };
                self.swing = self.swing.max(0.6);
                if progress >= 1.0 {
                    if voxels.set_block(cell, AIR) {
                        self.burst(world, voxels.owner, cell, block);
                    }
                    self.mining = None;
                } else {
                    self.mining = Some((cell, progress));
                }
            }
            _ => self.mining = None,
        }
        if let Some((cell, normal)) = target.filter(|_| locked) {
            if click_middle {
                if let Some(i) = voxels.block(cell).and_then(|b| HOTBAR.iter().position(|h| *h == b)) {
                    self.selected = i;
                }
            }
            if click_right || (hold_right && self.place_cooldown <= 0.0) {
                let at = cell + normal;
                let box_lo = (self.position - Vec3::new(HALF_WIDTH, 0.0, HALF_WIDTH)).floor().as_ivec3();
                let box_hi = (self.position + Vec3::new(HALF_WIDTH, HEIGHT, HALF_WIDTH)).floor().as_ivec3();
                let inside = at.cmpge(box_lo).all() && at.cmple(box_hi).all();
                if normal != IVec3::ZERO && !inside && voxels.block(at) == Some(AIR) {
                    voxels.set_block(at, HOTBAR[self.selected]);
                    self.swing = 1.0;
                }
                self.place_cooldown = 0.22;
            }
        }

        self.write_camera(world);
        self.update_hud(world, voxels.owner, target.map(|t| t.0));
        self.update_debris(world, dt);
    }

    fn write_camera(&self, world: &mut World) {
        let rotation = self.rotation();
        if let Some(mut t) = world.get_mut::<Transform>(self.camera) {
            t.translation = self.eye() + world_offset(world, self);
            t.rotation = rotation;
        }
    }

    fn ensure_hud(&mut self, world: &mut World) {
        if self.hud.as_ref().is_some_and(|h| world.is_alive(h.held)) {
            return;
        }
        let cam = self.camera;
        let quiet = ShadowCaster { cast: false, receive: false, ..Default::default() };
        let add = |world: &mut World, name: &str, parent: Option<Entity>, model: Model| {
            let e = kit_scene::spawn_node(world, name, Transform::IDENTITY);
            world.insert(e, model);
            world.insert(e, quiet);
            if let Some(p) = parent {
                kit_scene::set_parent(world, e, p);
            }
            e
        };
        let flat = |color: Vec4| Model { mesh: MeshKind::Cube, color, unlit: true, ..Default::default() };
        let crosshair = [
            add(world, "HUD crosshair", Some(cam), flat(Vec4::new(1.0, 1.0, 1.0, 0.85))),
            add(world, "HUD crosshair", Some(cam), flat(Vec4::new(1.0, 1.0, 1.0, 0.85))),
        ];
        let slots = std::array::from_fn(|_| add(world, "HUD slot", Some(cam), flat(Vec4::new(0.06, 0.06, 0.09, 0.55))));
        let swatches = std::array::from_fn(|i| {
            let c = info_of(HOTBAR[i]).color;
            add(world, "HUD block", Some(cam), flat(Vec4::new(c[0], c[1], c[2], 1.0)))
        });
        let fuel = add(world, "HUD fuel", Some(cam), flat(Vec4::new(1.0, 0.62, 0.25, 0.9)));
        let held = add(world, "Held block", Some(cam), Model { mesh: MeshKind::Cube, ..Default::default() });
        let highlight = add(
            world,
            "Block highlight",
            None,
            Model { mesh: MeshKind::Cube, color: Vec4::new(0.76, 0.66, 1.0, 0.16), unlit: true, ..Default::default() },
        );
        self.hud = Some(Hud { crosshair, slots, swatches, fuel, held, highlight });
    }

    fn update_hud(&self, world: &mut World, owner: Entity, target: Option<IVec3>) {
        let Some(hud) = &self.hud else { return };
        let set = |world: &mut World, e: Entity, pos: Vec3, scale: Vec3, rot: Quat| {
            if let Some(mut t) = world.get_mut::<Transform>(e) {
                t.translation = pos;
                t.scale = scale;
                t.rotation = rot;
            }
        };
        let k = HUD_K;
        let z = -HUD_DEPTH;
        set(world, hud.crosshair[0], Vec3::new(0.0, 0.0, z), Vec3::new(0.014, 0.0018, 0.0005) * k, Quat::IDENTITY);
        set(world, hud.crosshair[1], Vec3::new(0.0, 0.0, z), Vec3::new(0.0018, 0.014, 0.0005) * k, Quat::IDENTITY);
        for i in 0..9 {
            let chosen = i == self.selected;
            let x = (i as f32 - 4.0) * 0.034 * k;
            let y = (-0.19 + if chosen { 0.006 } else { 0.0 }) * k;
            let size = if chosen { 0.032 } else { 0.028 } * k;
            set(world, hud.slots[i], Vec3::new(x, y, z - 0.0004), Vec3::new(size, size, 0.0002), Quat::IDENTITY);
            if let Some(mut m) = world.get_mut::<Model>(hud.slots[i]) {
                m.color = if chosen { Vec4::new(0.76, 0.66, 1.0, 0.9) } else { Vec4::new(0.06, 0.06, 0.09, 0.55) };
            }
            let inner = size * 0.62;
            set(world, hud.swatches[i], Vec3::new(x, y, z), Vec3::new(inner, inner, 0.0002), Quat::IDENTITY);
        }
        let fuel = self.fuel / FUEL_MAX;
        let show = fuel < 0.999;
        let width = 0.3 * fuel * k;
        set(
            world,
            hud.fuel,
            Vec3::new((-0.15 * k) + width * 0.5, -0.165 * k, z),
            if show { Vec3::new(width.max(1e-4), 0.004 * k, 0.0002) } else { Vec3::ZERO },
            Quat::IDENTITY,
        );
        // The block in hand, swinging when used.
        let bob = (self.velocity.x.hypot(self.velocity.z) > 0.5 && self.grounded) as u32 as f32;
        let t = world.try_resource::<kit_core::Time>().map_or(0.0, |t| t.elapsed as f32);
        let held_pos = Vec3::new(0.27, -0.21 + (t * 9.0).sin().abs() * 0.01 * bob, -0.5) * k;
        let swing = Quat::from_rotation_x(-self.swing * 0.9);
        set(
            world,
            hud.held,
            held_pos,
            Vec3::splat(0.085 * k),
            swing * Quat::from_euler(EulerRot::YXZ, 0.75, 0.35, 0.0),
        );
        if let Some(mut m) = world.get_mut::<Model>(hud.held) {
            let c = info_of(HOTBAR[self.selected]).color;
            m.color = Vec4::new(c[0], c[1], c[2], 1.0);
            m.unlit = info_of(HOTBAR[self.selected]).glow > 0.0;
        }
        // Outline the targeted block; it brightens as mining progresses.
        let progress = self.mining.map_or(0.0, |(_, p)| p);
        let offset = world_offset(world, self);
        match target {
            Some(cell) => {
                let _ = owner;
                set(world, hud.highlight, cell.as_vec3() + 0.5 + offset, Vec3::splat(1.02 - progress * 0.1), Quat::IDENTITY);
                if let Some(mut m) = world.get_mut::<Model>(hud.highlight) {
                    m.visible = true;
                    m.color = Vec4::new(0.76 + progress * 0.24, 0.66 + progress * 0.2, 1.0, 0.14 + progress * 0.4);
                }
            }
            None => {
                if let Some(mut m) = world.get_mut::<Model>(hud.highlight) {
                    m.visible = false;
                }
            }
        }
    }

    fn burst(&mut self, world: &mut World, _owner: Entity, cell: IVec3, block: Block) {
        let c = info_of(block).color;
        let offset = world_offset(world, self);
        let seed = (cell.x * 73 + cell.y * 19 + cell.z * 7) as u32;
        for i in 0..8u32 {
            let h = |k: u32| crate::noise::unit(crate::noise::hash32(seed.wrapping_mul(31).wrapping_add(i * 7 + k)));
            let jitter = Vec3::new(h(1) - 0.5, h(2) - 0.5, h(3) - 0.5);
            let e = kit_scene::spawn_node(
                world,
                "Debris",
                Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::splat(0.12 + h(4) * 0.1)),
            );
            if let Some(mut t) = world.get_mut::<Transform>(e) {
                t.translation = cell.as_vec3() + 0.5 + jitter * 0.6 + offset;
            }
            world.insert(
                e,
                Model {
                    mesh: MeshKind::Cube,
                    color: Vec4::new(c[0], c[1], c[2], 1.0),
                    unlit: info_of(block).glow > 0.0,
                    ..Default::default()
                },
            );
            world.insert(e, ShadowCaster { cast: false, receive: true, ..Default::default() });
            self.debris.push(Debris { entity: e, velocity: jitter * 5.0 + Vec3::Y * 2.5, life: 0.7 + h(5) * 0.4 });
        }
    }

    fn update_debris(&mut self, world: &mut World, dt: f32) {
        let gravity = self.settings.gravity * 0.6;
        self.debris.retain_mut(|d| {
            d.life -= dt;
            if d.life <= 0.0 {
                kit_scene::despawn_recursive(world, d.entity);
                return false;
            }
            d.velocity.y -= gravity * dt;
            if let Some(mut t) = world.get_mut::<Transform>(d.entity) {
                t.translation += d.velocity * dt;
                t.scale *= 1.0 - dt * 1.2;
                t.rotation *= Quat::from_rotation_y(dt * 6.0);
            }
            true
        });
    }

    /// Remove everything the player spawned.
    pub fn despawn(&mut self, world: &mut World) {
        if let Some(hud) = self.hud.take() {
            for e in hud.crosshair.into_iter().chain(hud.slots).chain(hud.swatches) {
                kit_scene::despawn_recursive(world, e);
            }
            for e in [hud.fuel, hud.held, hud.highlight] {
                kit_scene::despawn_recursive(world, e);
            }
        }
        for d in self.debris.drain(..) {
            kit_scene::despawn_recursive(world, d.entity);
        }
    }
}

/// Where the voxel world's origin sits in the scene.
fn world_offset(world: &World, _player: &Player) -> Vec3 {
    world.try_resource::<crate::WorldOrigin>().map_or(Vec3::ZERO, |o| o.0)
}
