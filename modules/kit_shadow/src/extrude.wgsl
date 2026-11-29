// Kit shadow volumes: GPU silhouette detection and extrusion.
//
// One dispatch per caster job; one thread per triangle (caps) and per edge
// (silhouette sides). Mirrors `volume::extrude` exactly — see volume.rs for
// the rules. Output is a triangle list of homogeneous world positions
// (w = 0 for points at infinity).
//
// Exact allocation, entirely on the GPU, in three passes per view:
// 1. count (MODE_COUNT): jobs only add their vertex counts to their set's
//    indirect command;
// 2. cs_allocate: each set gets exactly that many vertices from the view's
//    arena (or nothing, if the arena is full — never a partial volume);
// 3. write (MODE_WRITE): jobs append their vertices into the set's range.
// Cached sets whose exact size is already known skip 1 and 2: the CPU
// writes their range directly.

struct Job {
    model: mat4x4<f32>,
    // xyz: position (point/spot) or travel direction (directional); w: 1 point, 0 directional.
    light: vec4<f32>,
    // x: extrusion length (<= 0: infinite), y: bias, z: debug ray length.
    params: vec4<f32>,
    // x: vertex stride (floats), y: triangles, z: edges, w: flags.
    counts: vec4<u32>,
    // z: indirect command (x, y, w: unused by the shader).
    output: vec4<u32>,
};

const FLAG_TWO_SIDED: u32 = 1u;
const FLAG_CAPS: u32 = 2u;
const FLAG_DEBUG_SILHOUETTE: u32 = 4u;
const FLAG_DEBUG_FRONT: u32 = 8u;
const FLAG_DEBUG_BACK: u32 = 16u;
const FLAG_DEBUG_EXTRUSION: u32 = 32u;
const NO_FACE: u32 = 0xFFFFFFFFu;

@group(0) @binding(0) var<storage, read> jobs: array<Job>;
@group(0) @binding(1) var<storage, read_write> out_vertices: array<vec4<f32>>;
// VkDrawIndirectCommand x N: vertexCount, instanceCount, firstVertex, firstInstance.
@group(0) @binding(2) var<storage, read_write> args: array<atomic<u32>>;
// Debug primitives: position, color pairs (lines in the first half, triangles in the second).
@group(0) @binding(3) var<storage, read_write> debug_vertices: array<vec4<f32>>;
// [0] arena top, [1] arena end, [2] sets that did not fit, [3] unused,
// then 4 words per command: capacity (vertices), first vertex, counted
// vertices (read back to size cached sets exactly), unused.
@group(0) @binding(4) var<storage, read_write> alloc: array<atomic<u32>>;

const MODE_COUNT: u32 = 0u;
const MODE_WRITE: u32 = 1u;

@group(1) @binding(0) var<storage, read> vertex_data: array<f32>;
@group(1) @binding(1) var<storage, read> triangles: array<u32>;
@group(1) @binding(2) var<storage, read> edges: array<vec4<u32>>;

struct Push {
    job: u32,
    // Indirect commands of the debug line and triangle lists.
    debug_lines_command: u32,
    debug_triangles_command: u32,
    // Vertices per debug list.
    debug_capacity: u32,
    mode: u32,
    // cs_allocate: number of commands, listed in jobs[job..job + count].output.z.
    count: u32,
    pad0: u32,
    pad1: u32,
};
var<immediate> pc: Push;

fn world_position(job: Job, vertex: u32) -> vec3<f32> {
    let base = vertex * job.counts.x;
    let local = vec3<f32>(vertex_data[base], vertex_data[base + 1u], vertex_data[base + 2u]);
    return (job.model * vec4<f32>(local, 1.0)).xyz;
}

fn to_light(job: Job, p: vec3<f32>) -> vec3<f32> {
    if (job.light.w > 0.5) {
        return job.light.xyz - p;
    }
    return -job.light.xyz;
}

fn away(job: Job, p: vec3<f32>) -> vec3<f32> {
    let d = -to_light(job, p);
    let l = length(d);
    if (l <= 0.0) {
        return vec3<f32>(0.0);
    }
    return d / l;
}

fn near_point(job: Job, p: vec3<f32>) -> vec4<f32> {
    return vec4<f32>(p + away(job, p) * job.params.y, 1.0);
}

fn far_point(job: Job, p: vec3<f32>) -> vec4<f32> {
    if (job.params.x <= 0.0) {
        return vec4<f32>(away(job, p), 0.0);
    }
    return vec4<f32>(p + away(job, p) * (job.params.x + job.params.y), 1.0);
}

fn directional_infinite(job: Job) -> bool {
    return job.light.w < 0.5 && job.params.x <= 0.0;
}

fn face(job: Job, f: u32) -> array<vec3<f32>, 3> {
    return array<vec3<f32>, 3>(
        world_position(job, triangles[f * 3u]),
        world_position(job, triangles[f * 3u + 1u]),
        world_position(job, triangles[f * 3u + 2u]),
    );
}

fn face_lit(job: Job, f: u32) -> bool {
    let p = face(job, f);
    let n = cross(p[1] - p[0], p[2] - p[0]);
    let centroid = (p[0] + p[1] + p[2]) * (1.0 / 3.0);
    return dot(n, to_light(job, centroid)) > 0.0;
}

// Reserve `count` output vertices; returns the first index, or NO_FACE
// when counting (or if the set's exact range would overflow, which a
// deterministic recount cannot do — the check is a safety net).
fn reserve(job: Job, count: u32) -> u32 {
    let command = job.output.z;
    let at = atomicAdd(&args[command * 4u], count);
    if (pc.mode == MODE_COUNT) {
        return NO_FACE;
    }
    let capacity = atomicLoad(&alloc[4u + command * 4u]);
    if (at + count > capacity) {
        atomicSub(&args[command * 4u], count);
        return NO_FACE;
    }
    return atomicLoad(&alloc[4u + command * 4u + 1u]) + at;
}

fn reserve_debug(command: u32, count: u32) -> u32 {
    if (pc.mode == MODE_COUNT) {
        return NO_FACE;
    }
    let at = atomicAdd(&args[command * 4u], count);
    if (at + count > pc.debug_capacity) {
        atomicSub(&args[command * 4u], count);
        return NO_FACE;
    }
    // firstVertex of the debug command is the list's base.
    return atomicLoad(&args[command * 4u + 2u]) + at;
}

fn debug_vertex(at: u32, p: vec3<f32>, color: vec4<f32>) {
    debug_vertices[at * 2u] = vec4<f32>(p, 1.0);
    debug_vertices[at * 2u + 1u] = color;
}

fn debug_line(a: vec3<f32>, b: vec3<f32>, color: vec4<f32>) {
    let at = reserve_debug(pc.debug_lines_command, 2u);
    if (at != NO_FACE) {
        debug_vertex(at, a, color);
        debug_vertex(at + 1u, b, color);
    }
}

fn emit_side(job: Job, a: vec3<f32>, b: vec3<f32>) {
    let na = near_point(job, a);
    let nb = near_point(job, b);
    let fa = far_point(job, a);
    let fb = far_point(job, b);
    if (directional_infinite(job)) {
        let at = reserve(job, 3u);
        if (at == NO_FACE) { return; }
        out_vertices[at] = na;
        out_vertices[at + 1u] = fa;
        out_vertices[at + 2u] = nb;
    } else {
        let at = reserve(job, 6u);
        if (at == NO_FACE) { return; }
        out_vertices[at] = na;
        out_vertices[at + 1u] = fa;
        out_vertices[at + 2u] = fb;
        out_vertices[at + 3u] = na;
        out_vertices[at + 4u] = fb;
        out_vertices[at + 5u] = nb;
    }
}

fn silhouette(job: Job, a: vec3<f32>, b: vec3<f32>, twice: bool) {
    emit_side(job, a, b);
    if (twice) {
        emit_side(job, a, b);
    }
    let flags = job.counts.w;
    if ((flags & FLAG_DEBUG_SILHOUETTE) != 0u) {
        debug_line(a, b, vec4<f32>(1.0, 0.85, 0.2, 1.0));
    }
    if ((flags & FLAG_DEBUG_EXTRUSION) != 0u) {
        let length = job.params.z;
        debug_line(a, a + away(job, a) * length, vec4<f32>(0.45, 0.75, 1.0, 0.8));
        debug_line(b, b + away(job, b) * length, vec4<f32>(0.45, 0.75, 1.0, 0.8));
    }
}

@compute @workgroup_size(64)
fn cs_extrude(@builtin(global_invocation_id) id: vec3<u32>) {
    let job = jobs[pc.job];
    let tri_count = job.counts.y;
    let edge_count = job.counts.z;
    let flags = job.counts.w;
    let i = id.x;
    let two_sided = (flags & FLAG_TWO_SIDED) != 0u;
    if (i < tri_count) {
        let p = face(job, i);
        let lit = face_lit(job, i);
        var a = p[0];
        var b = p[1];
        var c = p[2];
        if ((flags & (FLAG_DEBUG_FRONT | FLAG_DEBUG_BACK)) != 0u) {
            let show = select((flags & FLAG_DEBUG_BACK) != 0u, (flags & FLAG_DEBUG_FRONT) != 0u, lit);
            if (show) {
                let at = reserve_debug(pc.debug_triangles_command, 3u);
                if (at != NO_FACE) {
                    let color = select(vec4<f32>(0.35, 0.45, 1.0, 0.45), vec4<f32>(1.0, 0.7, 0.25, 0.45), lit);
                    debug_vertex(at, a, color);
                    debug_vertex(at + 1u, b, color);
                    debug_vertex(at + 2u, c, color);
                }
            }
        }
        if (!lit) {
            if (!two_sided) { return; }
            let t = b;
            b = c;
            c = t;
        }
        if ((flags & FLAG_CAPS) != 0u) {
            let back = !directional_infinite(job);
            let at = reserve(job, select(3u, 6u, back));
            if (at == NO_FACE) { return; }
            out_vertices[at] = near_point(job, a);
            out_vertices[at + 1u] = near_point(job, b);
            out_vertices[at + 2u] = near_point(job, c);
            if (back) {
                out_vertices[at + 3u] = far_point(job, a);
                out_vertices[at + 4u] = far_point(job, c);
                out_vertices[at + 5u] = far_point(job, b);
            }
        }
        return;
    }
    let k = i - tri_count;
    if (k >= edge_count) {
        return;
    }
    let e = edges[k];
    let v0 = world_position(job, e.x);
    let v1 = world_position(job, e.y);
    let l0 = face_lit(job, e.z);
    let has1 = e.w != NO_FACE;
    var l1 = false;
    if (has1) {
        l1 = face_lit(job, e.w);
    }
    if (two_sided) {
        var a = v0;
        var b = v1;
        if (!l0) {
            a = v1;
            b = v0;
        }
        if (!has1) {
            silhouette(job, a, b, false);
        } else if (l0 != l1) {
            // Both faces' prisms own this side, in the same direction.
            silhouette(job, a, b, true);
        }
    } else if (!has1) {
        if (l0) { silhouette(job, v0, v1, false); }
    } else if (l0 && !l1) {
        silhouette(job, v0, v1, false);
    } else if (l1 && !l0) {
        silhouette(job, v1, v0, false);
    }
}

// Give each listed set exactly the vertices its count pass found, from the
// view's arena, and point its indirect draw there.
@compute @workgroup_size(64)
fn cs_allocate(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= pc.count) {
        return;
    }
    let command = jobs[pc.job + id.x].output.z;
    let count = atomicLoad(&args[command * 4u]);
    var base = 0u;
    var capacity = 0u;
    if (count > 0u) {
        let at = atomicAdd(&alloc[0], count);
        if (at + count <= atomicLoad(&alloc[1])) {
            base = at;
            capacity = count;
        } else {
            atomicAdd(&alloc[2], 1u);
        }
    }
    atomicStore(&alloc[4u + command * 4u], capacity);
    atomicStore(&alloc[4u + command * 4u + 1u], base);
    atomicStore(&alloc[4u + command * 4u + 2u], count);
    atomicStore(&args[command * 4u], 0u);
    atomicStore(&args[command * 4u + 2u], base);
}
