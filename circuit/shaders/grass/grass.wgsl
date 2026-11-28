fn blade(uv: vec2<f32>, root: f32, lean: f32, height: f32, width: f32, tint: f32) -> vec4<f32> {
    let t = (1.0 - uv.y) / height;
    if (t < 0.0 || t >= 1.0) {
        return vec4<f32>(0.0);
    }

    let center = root + lean * t * t;
    let half_width = width * pow(1.0 - t, 0.7);
    let across = abs(uv.x - center) / max(half_width, 0.0001);
    if (across > 1.0) {
        return vec4<f32>(0.0);
    }

    let shadow = vec3<f32>(0.025, 0.105, 0.018);
    let leaf = vec3<f32>(0.10, 0.34, 0.035);
    let sunlight = vec3<f32>(0.43, 0.67, 0.13);
    var color = mix(shadow, leaf, smoothstep(0.0, 0.55, t));
    color = mix(color, sunlight, smoothstep(0.45, 1.0, t) * 0.72);
    let ridge = 1.0 - smoothstep(0.0, 0.8, across);
    color *= (0.75 + 0.25 * ridge) * tint;
    return vec4<f32>(color, 1.0);
}

@fragment
fn fs_main(@location(2) uv: vec2<f32>) -> @location(0) vec4<f32> {
    var color = vec4<f32>(0.0);
    var leaf = blade(uv, 0.30, -0.20, 0.70, 0.060, 0.90);
    if (leaf.a > 0.0) { color = leaf; }
    leaf = blade(uv, 0.69, 0.20, 0.72, 0.065, 0.82);
    if (leaf.a > 0.0) { color = leaf; }
    leaf = blade(uv, 0.41, -0.12, 0.88, 0.065, 0.86);
    if (leaf.a > 0.0) { color = leaf; }
    leaf = blade(uv, 0.59, 0.14, 0.94, 0.064, 0.96);
    if (leaf.a > 0.0) { color = leaf; }
    leaf = blade(uv, 0.22, -0.10, 0.48, 0.055, 1.00);
    if (leaf.a > 0.0) { color = leaf; }
    leaf = blade(uv, 0.78, 0.11, 0.55, 0.055, 1.04);
    if (leaf.a > 0.0) { color = leaf; }
    leaf = blade(uv, 0.50, -0.025, 0.99, 0.075, 1.08);
    if (leaf.a > 0.0) { color = leaf; }
    if (color.a == 0.0) {
        discard;
    }
    return color;
}
