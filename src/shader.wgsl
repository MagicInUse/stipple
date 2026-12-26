// Three steps per frame:
//   1. fs_warp     bends and fades the previous picture (and feeds fire and haze)
//   2. fs_stroke   draws this frame's lines and dots on top, keeping the brighter value
//   3. fs_present  colours the result for the screen and adds the crisp spectrum bars

struct Look {
    zoom: f32, rotate: f32, swirl: f32, decay: f32,
    drift: vec2f, warp: f32, warp_scale: f32,
    fade: f32, blur: f32, rise: f32, fuel: f32,
    palette_mix: f32, palette_bands: f32, gain: f32, fold: f32,
    bars: f32, cycling: f32, vignette: f32, hole: f32,
    across: f32, bar_mix: f32, bar_across: f32, pad: f32,
    palette: array<vec4f, 5>,
    bar_low: vec4f,
    bar_high: vec4f,
    bar_peak: vec4f,
}

struct Frame {
    size: vec2f, time: f32, dt: f32,
    bass: f32, mid: f32, treble: f32, volume: f32,
    beat: f32, flow: f32, bar_count: f32, brightness: f32,
    fold_count: f32, cycle: f32, pad0: f32, pad1: f32,
    look: Look,
}

@group(0) @binding(0) var<uniform> f: Frame;
@group(0) @binding(1) var sound: texture_2d<f32>;
@group(0) @binding(2) var picture: texture_2d<f32>;
@group(0) @binding(3) var smooth_sampler: sampler;

const SPECTRUM = 0;
const PEAKS = 1;

struct Screen {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vs_screen(@builtin(vertex_index) i: u32) -> Screen {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Screen(vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0), uv);
}

fn aspect() -> f32 { return f.size.x / f.size.y; }

// Centre is 0, y runs -1..1 upwards, x is stretched by the aspect ratio.
fn to_plane(uv: vec2f) -> vec2f { return (uv * 2.0 - 1.0) * vec2f(aspect(), -1.0); }
fn to_uv(p: vec2f) -> vec2f { return p * vec2f(1.0 / aspect(), -1.0) * 0.5 + 0.5; }

fn sound_at(x: f32, row: i32) -> f32 {
    let at = clamp(x, 0.0, 1.0) * 511.0;
    let i = i32(at);
    let a = textureLoad(sound, vec2i(i, row), 0).r;
    let b = textureLoad(sound, vec2i(min(i + 1, 511), row), 0).r;
    return mix(a, b, fract(at));
}

fn turn(p: vec2f, angle: f32) -> vec2f {
    let c = cos(angle);
    let s = sin(angle);
    return vec2f(c * p.x - s * p.y, s * p.x + c * p.y);
}

// A repeatable random number in 0..1 for a point: mixes the bits of both coordinates.
fn hash(p: vec2f) -> f32 {
    let b = bitcast<vec2u>(p);
    var h = b.x * 0x9e3779b1u + (b.y ^ (b.y >> 15u)) * 0x85ebca6bu;
    h = (h ^ (h >> 16u)) * 0x45d9f3bu;
    h = (h ^ (h >> 16u)) * 0x45d9f3bu;
    h = h ^ (h >> 16u);
    return f32(h >> 8u) / 16777216.0;
}

fn noise(p: vec2f) -> f32 {
    let i = floor(p);
    let t = fract(p);
    let u = t * t * (3.0 - 2.0 * t);
    return mix(
        mix(hash(i), hash(i + vec2f(1.0, 0.0)), u.x),
        mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), u.x),
        u.y,
    );
}

fn before(p: vec2f) -> vec3f {
    let uv = to_uv(p);
    let edge = smoothstep(vec2f(0.0), vec2f(0.004), uv) * smoothstep(vec2f(0.0), vec2f(0.004), 1.0 - uv);
    return textureSampleLevel(picture, smooth_sampler, uv, 0.0).rgb * edge.x * edge.y;
}

@fragment
fn fs_warp(in: Screen) -> @location(0) vec4f {
    let k = f.look;
    let p = to_plane(in.uv);
    // All motion is written per 1/60 s and scaled, so the speed does not depend on frame rate.
    let step = f.dt * 60.0;
    let r = length(p);

    var q = turn(p, (k.rotate + k.swirl * exp(-r * r * 2.0)) * step);
    q *= pow(k.zoom, -step);
    q -= k.drift * step;
    let s = k.warp_scale;
    let t = f.flow;
    q += k.warp * step * vec2f(
        sin(q.y * s + t * 0.9) + 0.5 * sin(q.y * s * 2.3 - t * 1.3 + q.x),
        cos(q.x * s - t * 0.7) + 0.5 * cos(q.x * s * 1.9 + t * 1.1 + q.y),
    );

    // Fire and haze: heat drifts upwards through turbulence.
    if (k.rise > 0.0) {
        let n = noise(vec2f(q.x * 5.0, q.y * 3.0 - f.time * 2.2));
        let m = noise(vec2f(q.x * 13.0 + 7.0, q.y * 7.0 - f.time * 4.1));
        q.y -= k.rise * step * (0.55 + 0.9 * n);
        q.x += k.rise * step * ((n - 0.5) * 1.3 + (m - 0.5) * 1.1);
    }

    var c = before(q);
    if (k.blur > 0.0) {
        let d = 2.0 / f32(textureDimensions(picture).y) * 1.5;
        let around = before(q + vec2f(d, 0.0)) + before(q - vec2f(d, 0.0))
            + before(q + vec2f(0.0, d)) + before(q - vec2f(0.0, d));
        c = mix(c, around * 0.25, clamp(k.blur * step, 0.0, 0.9));
    }
    c = max(c * pow(k.decay, step) - k.fade * step, vec3f(0.0));

    if (k.fuel > 0.0) {
        let height = 1.0 - in.uv.y;
        let level = sound_at(0.02 + in.uv.x * 0.94, SPECTRUM);
        let flicker = 0.55 + 0.75 * noise(vec2f(in.uv.x * 46.0, f.time * 11.0));
        let flame = smoothstep(level * 0.62 + 0.015, level * 0.2, height);
        c = max(c, vec3f(k.fuel * level * 1.5 * flicker * flame));
    }
    if (k.hole > 0.0) {
        c *= mix(1.0, smoothstep(0.10, 0.2, r - 0.05 * f.beat), k.hole);
    }
    return vec4f(min(c, vec3f(8.0)), 1.0);
}

struct Stroke {
    @builtin(position) position: vec4f,
    @location(0) local: vec2f,
    @location(1) @interpolate(flat) half_length: f32,
    @location(2) color: vec3f,
}

@vertex
fn vs_stroke(
    @location(0) at: vec2f,
    @location(1) local: vec2f,
    @location(2) half_length: f32,
    @location(3) color: vec3f,
) -> Stroke {
    return Stroke(vec4f(at.x / aspect(), at.y, 0.0, 1.0), local, half_length, color);
}

// Distance to a line with round ends, in units of the line's radius.
@fragment
fn fs_stroke(in: Stroke) -> @location(0) vec4f {
    let d = length(vec2f(max(abs(in.local.x) - in.half_length, 0.0), in.local.y));
    let a = smoothstep(1.0, 0.0, d);
    return vec4f(in.color * a * (0.35 + 0.65 * a), 1.0);
}

fn palette(at: f32) -> vec3f {
    let x = fract(at) * 5.0;
    let i = i32(x);
    var stops = f.look.palette;
    let t = fract(x);
    return mix(stops[i % 5].rgb, stops[(i + 1) % 5].rgb, t * t * (3.0 - 2.0 * t));
}

// Returns premultiplied colour and coverage.
fn bars(uv: vec2f) -> vec4f {
    let k = f.look;
    let count = f.bar_count;
    let margin = 0.012;
    let x = (uv.x - margin) / (1.0 - 2.0 * margin) * count;
    if (x < 0.0 || x >= count) { return vec4f(0.0); }
    let bar = floor(x);
    let along = (x - bar) * f.size.x * (1.0 - 2.0 * margin) / count; // pixels
    let wide = f.size.x * (1.0 - 2.0 * margin) / count;
    let gap = max(1.0, round(wide * 0.2));
    let side = clamp(along - gap * 0.5 + 0.5, 0.0, 1.0) * clamp(wide - gap * 0.5 - along + 0.5, 0.0, 1.0);

    let at = (bar + 0.5) / count;
    let full = 0.93;
    let floor_y = 0.012;
    let height = 1.0 - uv.y - floor_y;
    let px = 1.0 / f.size.y;
    let cap = max(3.0 * px, 0.007);
    let level = sound_at(at, SPECTRUM) * full;
    let peak = max(sound_at(at, PEAKS) * full, cap);

    let body = side * step(0.0, height) * clamp((level - height) / px + 0.5, 0.0, 1.0);
    let lit = mix(0.82, 1.12, sin(clamp(along / wide, 0.0, 1.0) * 3.14159));
    let up = clamp(height / full, 0.0, 1.0);
    var tint = mix(k.bar_low.rgb, k.bar_high.rgb, up);
    if (k.bar_mix > 0.0) {
        // The dark end of the palette is too dark to start from.
        tint = mix(tint, palette(mix(mix(0.15, 0.8, up), at + f.cycle, k.bar_across)), k.bar_mix);
    }
    tint *= lit;
    let top = side * clamp((height - peak) / px + 0.5, 0.0, 1.0) * clamp((peak + cap - height) / px + 0.5, 0.0, 1.0);

    let cover = max(body * k.bar_low.a, top * k.bar_peak.a);
    let color = mix(tint * body * k.bar_low.a, k.bar_peak.rgb * k.bar_peak.a, top);
    return vec4f(color, cover) * k.bars;
}

@fragment
fn fs_present(in: Screen) -> @location(0) vec4f {
    let k = f.look;
    var p = to_plane(in.uv);
    let r = length(p);

    // Mirrors: every wedge shows the same slice of the picture.
    if (k.fold > 0.001) {
        let wedge = 6.28318 / f.fold_count;
        var a = atan2(p.y, p.x) + f.flow * 0.12;
        a = abs(fract(a / wedge) - 0.5) * wedge;
        p = mix(p, vec2f(cos(a), sin(a)) * r * 0.92, k.fold);
    }

    let c = textureSampleLevel(picture, smooth_sampler, to_uv(p), 0.0).rgb * k.gain;
    let v = 1.0 - exp(-max(c.r, max(c.g, c.b)));
    // Most scenes use only one of the two ways to colour, and few have bars, so each pixel skips
    // what would count for nothing.
    var color = 1.0 - exp(-c);
    if (k.palette_mix > 0.0) {
        let at = v * k.palette_bands + in.uv.x * k.across;
        let ramp = palette(mix(min(at, 0.8), at + f.cycle, k.cycling)) * smoothstep(0.02, 0.30, v) * (0.55 + 0.6 * v);
        color = mix(color, ramp, k.palette_mix);
    }

    color *= 1.0 - k.vignette * smoothstep(0.5, 1.9, r);

    if (k.bars > 0.0) {
        let b = bars(in.uv);
        color = color * (1.0 - b.a) + b.rgb;
    }

    // A touch of noise hides the steps in dark gradients.
    color += (hash(in.position.xy + fract(f.time) * 61.0) - 0.5) / 255.0;
    return vec4f(clamp(color, vec3f(0.0), vec3f(1.0)) * f.brightness, 1.0);
}
