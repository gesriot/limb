// The surface of water over the finished opaque scene. The host adds
// scene_depth, depth_at and depths_at, which depend on multisampling.
struct WaterData {
    // Vector, phase at the eye, amplitude.
    waves: array<vec4<f32>, 4>,
    // Exposed light of the sky on the surface; w: strength of the ripples.
    sky_light: vec4<f32>,
    // The same of the sun without shadow; w: width of the foam in meters.
    sun_light: vec4<f32>,
    // Color of deep water; w: 1 if the eye is under the surface.
    color: vec4<f32>,
    // What is swallowed per meter; w: meters after which nothing is left.
    extinction: vec4<f32>,
    // Smallest and largest X and Z from the eye.
    bounds: vec4<f32>,
    // The eye in the noise of layers 0 and 1, then 2 and 3.
    ripples: array<vec4<f32>, 2>,
    // Calm level from the eye, smallest cell, and the eye within that cell.
    grid: vec4<f32>,
    // The distance along the view for a depth d is x / (y - d); zw: pixels.
    depth: vec4<f32>,
    spare: array<vec4<f32>, 3>,
}

@group(1) @binding(18) var<uniform> water: WaterData;
@group(1) @binding(19) var scene_color: texture_2d<f32>;
// Slopes of tiled noise along X and Z, and its value.
@group(1) @binding(20) var ripple_noise: texture_2d<f32>;
@group(1) @binding(22) var ripple_sampler: sampler;

// Reflected at a right angle.
const WATER_F0: f32 = 0.02;
// Of a calm patch without ripples, so that the sun is a small bright spot.
const WATER_ALPHA: f32 = 0.012;
// How many of its cells away a patch stays in use: 10 of its sizes.
const PATCH_REACH: f32 = 40.0;

struct WaterVertex {
    @builtin(position) clip: vec4<f32>,
    // From the eye.
    @location(0) offset: vec3<f32>,
}

// A patch: its corner in smallest cells from the cell of the eye, and the
// power of two of its own cells with the order in which it draws them.
@vertex
fn vs_water(@builtin(vertex_index) vertex: u32, @location(0) patch_corner: vec3<i32>) -> WaterVertex {
    let corner = patch_corner.xy;
    let level_order = patch_corner.z;
    let scale = 1i << u32(level_order & 31);

    // The farthest cells and the farther half of each cell come first.
    let cell = i32(vertex / 6u);
    let x = select(cell & 3, 3 - (cell & 3), (level_order & 32) != 0);
    let z = select(cell >> 2u, 3 - (cell >> 2u), (level_order & 64) != 0);
    let point = vertex % 3u;
    let near_x = ((vertex % 6u) >= 3u) != ((level_order & 128) != 0);
    // Both halves share the diagonal from the low to the high corner.
    let step_x = select(i32(point == 1u), i32(point != 0u), near_x);
    let step_z = select(i32(point != 0u), i32(point == 2u), near_x);
    let inner = vec2<i32>(x + step_x, z + step_z);

    let level = water.grid.x;
    let size = water.grid.y;
    let within = water.grid.zw;
    let bounds = water.bounds;
    // Toward the end of its reach a patch turns into the next, coarser one:
    // every second vertex moves to its neighbor. Whole numbers of cells times
    // a power of two are exact, so shared vertices are equal bit by bit.
    let place = corner + inner * scale;
    let flat_place = vec2<f32>(place) * size - within;
    let away = length(vec3<f32>(flat_place.x, level, flat_place.y));
    let turn = clamp((away / (PATCH_REACH * size * f32(scale)) - 0.7) * 4.0, 0.0, 1.0);
    let moved = vec2<f32>(place) - vec2<f32>((inner & vec2<i32>(1)) * scale) * turn;
    let xz = clamp(moved * size - within, bounds.xy, bounds.zw);

    // A wave flattens before the grid gets too coarse for it.
    let coarse = length(vec3<f32>(xz.x, level, xz.y)) * (2.0 / PATCH_REACH);
    var height = level;
    for (var index = 0; index < 4; index += 1) {
        let wave = water.waves[index];
        let wave_length = 2.0 * PI / max(length(wave.xy), 1e-6);
        let kept = 1.0 - smoothstep(0.25, 0.5, coarse / wave_length);
        height += wave.w * kept * sin(dot(wave.xy, xz) + wave.z);
    }
    let offset = vec3<f32>(xz.x, height, xz.y);
    return WaterVertex(
        frame.view_projection * vec4<f32>(frame.eye_exposure.xyz + offset, 1.0), offset,
    );
}

// Meters of one cell of the noise in each layer, and cells of one tile of it.
const RIPPLE_SIZES: vec4<f32> = vec4<f32>(1.9, 0.71, 0.27, 0.45);
const RIPPLE_TILE: f32 = 32.0;
// The noise is stored as parts of its largest slope.
const RIPPLE_SLOPES: vec3<f32> = 2.5 * vec3<f32>(0.11, 0.13, 0.12);

// Slopes of the surface along X and Z. What is too small for a pixel is not
// drawn as dots but makes the surface rougher: its variance is in z.
fn water_slope(xz: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec3<f32> {
    // All four waves at once.
    let waves = transpose(mat4x4<f32>(water.waves[0], water.waves[1], water.waves[2], water.waves[3]));
    let steep_x = waves[0] * waves[3];
    let steep_z = waves[1] * waves[3];
    let blur = abs(waves[0] * dx.x + waves[1] * dx.y) + abs(waves[0] * dy.x + waves[1] * dy.y);
    let kept = 1.0 / (1.0 + 0.4 * blur * blur);
    let rise = cos(waves[0] * xz.x + waves[1] * xz.y + waves[2]) * kept;
    var slope = vec2<f32>(dot(steep_x, rise), dot(steep_z, rise));
    var lost = dot(steep_x * steep_x + steep_z * steep_z, 0.5 - 0.5 * kept * kept);
    let steep = RIPPLE_SLOPES * water.sky_light.w;
    let sizes = 1.0 / (RIPPLE_SIZES * RIPPLE_TILE);
    // The mip levels take out what is smaller than a pixel.
    slope += steep.x * textureSample(ripple_noise, ripple_sampler, water.ripples[0].xy + xz * sizes.x).xy;
    slope += steep.y * textureSample(ripple_noise, ripple_sampler, water.ripples[0].zw + xz * sizes.y).xy;
    slope += steep.z * textureSample(ripple_noise, ripple_sampler, water.ripples[1].xy + xz * sizes.z).xy;
    let widest = max(max(abs(dx.x), abs(dx.y)), max(abs(dy.x), abs(dy.y)));
    let gone = smoothstep(vec3<f32>(0.15), vec3<f32>(0.9), widest / RIPPLE_SIZES.xyz);
    // The slope of the noise varies by about a quarter of the largest one.
    lost += dot(steep * steep, gone) * 0.11;
    return vec3<f32>(slope, lost);
}

// One tap is enough on a surface that moves. The slope bends the edge.
fn water_shadow(offset: vec3<f32>, slope: vec2<f32>) -> f32 {
    let count = frame.shadow_options.x;
    let along = dot(offset, frame.shadow_view_forward.xyz);
    let past = vec3<u32>(vec3<f32>(along) > frame.shadow_cascade_end.xyz);
    let layer = past.x + past.y + past.z;
    if layer >= count || along < frame.shadow_view_forward.w || (frame.shadow_options.z & (1u << layer)) == 0u {
        return 1.0;
    }
    let bent = frame.eye_exposure.xyz + offset + vec3<f32>(slope.x, 0.0, slope.y) * 0.3;
    let clip = (frame.shadow_view_projections[layer] * vec4<f32>(bent, 1.0)).xyz;
    let bias = frame.shadow_bias[layer].x * frame.shadow_bias[layer].y;
    let lit = textureSampleCompareLevel(
        shadow_map, shadow_sampler, vec2<f32>(0.5 + 0.5 * clip.x, 0.5 - 0.5 * clip.y), i32(layer),
        clamp(clip.z - 1.5 * bias, 0.0, 1.0),
    );
    // Like on other surfaces, the shadow ends softly at its distance.
    let faded = smoothstep(frame.shadow_blend_start[count - 1u], frame.shadow_cascade_end[count - 1u], along);
    return mix(1.0, lit, frame.sun_direction.w * (1.0 - faded));
}

// The mirror image of a light, broken by the roughness.
fn glint(normal: vec3<f32>, view: vec3<f32>, light: vec3<f32>, alpha2: f32) -> f32 {
    let middle = normalize(view + light);
    let facing = dot(normal, middle);
    let spread = facing * facing * (alpha2 - 1.0) + 1.0;
    let turn = max(dot(light, middle), 0.03);
    let past = 1.0 - turn;
    let past2 = past * past;
    let mirrored = WATER_F0 + (1.0 - WATER_F0) * past2 * past2 * past;
    return mirrored * alpha2 / (4.0 * PI * spread * spread * turn * turn) * max(dot(normal, light), 0.0);
}

// How far behind the surface a pixel of the scene is, as a part of the
// distance to the surface. Negative if something in the pixel is before it.
fn way_behind(place: vec2<f32>, surface_depth: f32, inverse_w: f32, limit: f32) -> f32 {
    let pixel = vec2<i32>(clamp(place, vec2<f32>(0.0), water.depth.zw - 0.5));
    // The nearest and the mean depth in the pixel.
    let depths = depths_at(pixel);
    if depths.x < surface_depth {
        return -1.0;
    }
    return clamp(water.depth.x * inverse_w / (water.depth.y - depths.y) - 1.0, 0.0, limit);
}

@fragment
fn fs_water(fragment: WaterVertex) -> @location(0) vec4<f32> {
    let offset = fragment.offset;
    let away = length(offset);
    let view = -offset / away;
    let dx = dpdx(offset);
    let dy = dpdy(offset);
    let exposure = frame.eye_exposure.w;
    let from_below = water.color.w > 0.5;

    let rough_slope = water_slope(offset.xz, dx.xz, dy.xz);
    let slope = rough_slope.xy;
    let up = normalize(vec3<f32>(-slope.x, 1.0, -slope.y));
    // Behind a crest a slope may point away from the eye that still sees a bit
    // of it. Turn it back, or it would be a dark line without any reflection.
    let toward_eye = select(view, -view, from_below);
    let normal = normalize(up + toward_eye * max(0.03 - dot(up, toward_eye), 0.0));

    let sun_visibility = water_shadow(offset, slope);
    let light_in = water.sky_light.rgb + water.sun_light.rgb * sun_visibility;
    let glow = water.color.rgb * light_in;

    // What is behind this very pixel says how deep the water is here. The
    // surface reaches a little before and behind the center of the pixel.
    let surface_depth = fragment.clip.z - 0.5 * fwidth(fragment.clip.z);
    let m = frame.view_projection;
    let inverse_w = 1.0 / max(dot(vec3<f32>(m[0].w, m[1].w, m[2].w), offset), 1e-6);
    let limit = water.extinction.w / away;
    let own_depth = depth_at(vec2<i32>(fragment.clip.xy));
    let own_way = clamp(water.depth.x / (water.depth.y - own_depth) * inverse_w - 1.0, 0.0, limit);
    let bottom = offset * own_way;
    let bottom_plane = cross(dx + dpdx(bottom), dy + dpdy(bottom));

    // The slope of the surface moves what is behind it, more if it is deeper.
    let size = water.depth.zw;
    let push = slope * (-0.3 * min(own_way * away, 3.0));
    let toward = vec2<f32>(m[0].x * push.x + m[2].x * push.y, -m[0].y * push.x - m[2].y * push.y)
        * (0.5 * inverse_w / (1.0 + own_way)) * size;
    let shift = toward * min(1.0, 0.05 * size.y / max(length(toward), 1e-4));
    var place = fragment.clip.xy + shift;
    var seen_way = way_behind(place, surface_depth, inverse_w, limit);
    if seen_way < 0.0 {
        // A thing before the water leaves no trace in it: look beside it.
        place = fragment.clip.xy;
        seen_way = way_behind(place, surface_depth, inverse_w, limit);
        for (var index = 0; index < 8 && seen_way < 0.0; index += 1) {
            let sign = f32(index & 1) * 2.0 - 1.0;
            let step = sign * f32(1 + (index >> 2u));
            place = fragment.clip.xy + select(vec2<f32>(step, 0.0), vec2<f32>(0.0, step), (index & 2) != 0);
            seen_way = way_behind(place, surface_depth, inverse_w, limit);
        }
    }
    let seen = select(
        vec3<f32>(0.0), textureSampleLevel(scene_color, ibl_sampler, place / size, 0.0).rgb, seen_way >= 0.0,
    );
    if from_below {
        return vec4<f32>(water_from_below(normal, view, glow, seen), 1.0);
    }

    let way = select(limit, seen_way, seen_way >= 0.0) * away;
    let steepness = max(view.y, 0.0);
    // The light goes down through the water and comes back up to the eye.
    let through = exp(-water.extinction.rgb * way);
    let left = through * exp(-water.extinction.rgb * (0.4 * way * steepness));

    var foam = 0.0;
    let foam_width = water.sun_light.w;
    let own_fall = own_way * away * steepness;
    if own_fall < foam_width && own_depth >= surface_depth {
        // From the depth and the slope of the bottom: how far the shore is.
        // On a post or a wall only a thin line of it is drawn.
        let flat_part = length(bottom_plane.xz) / max(abs(bottom_plane.y), 1e-9);
        let shore = own_fall * max(1.0 / max(flat_part, 1e-3), 4.0);
        foam = shore_foam(offset.xz, 1.0 - shore / foam_width, max(length(dx.xz), length(dy.xz)));
    }

    let alpha2 = min(WATER_ALPHA * WATER_ALPHA + rough_slope.z, 1.0);
    let roughness = sqrt(sqrt(alpha2));
    let table = textureSampleLevel(
        brdf_lut, ibl_sampler, vec2<f32>(max(dot(normal, view), 0.02), roughness), 0.0,
    ).rg;
    let mirror = (WATER_F0 * table.x + table.y) * (1.0 - foam);
    let clear = (1.0 - mirror) * (1.0 - foam);
    let bounce = reflect(-view, normal);
    // A ray that goes down meets another wave and leaves it upward.
    let ray = vec3<f32>(bounce.x, abs(bounce.y) + 0.01, bounce.z);
    var sky = textureSampleLevel(specular_ibl, ibl_sampler, ray, roughness * frame.environment.y).rgb;
    if frame.environment.w > 0.0 {
        sky *= sky_tint();
    }
    let to_sun = normalize_or_zero(-frame.sun_direction.xyz);
    var glints = frame.sun_illuminance.rgb * (sun_visibility * glint(normal, view, to_sun, alpha2));
    let lights = point_lights_at(frame.eye_exposure.xyz + offset);
    for (var index = 0u; index < lights; index += 1u) {
        let point = points[index];
        let delta = point.position_range.xyz - frame.eye_exposure.xyz - offset;
        let distance2 = max(dot(delta, delta), 1e-8);
        let range = point.position_range.w;
        if distance2 < range * range {
            // Fades like in shade.
            let ratio2 = distance2 / (range * range);
            let window = 1.0 - ratio2 * ratio2;
            glints += point.intensity.rgb
                * (window * window / distance2 * glint(normal, view, delta / sqrt(distance2), alpha2));
        }
    }
    let shine = (sky * (frame.environment.x * mirror) + glints) * exposure;
    var own_light = min(shine, vec3<f32>(HALF_MAX)) + light_in * (0.8 * foam) + glow * (1.0 - through) * clear;
    var behind = seen * left * clear;

    let density = frame.fog_color_density.w;
    if density > 0.0 {
        // What is behind is fogged already, for the whole way to it.
        let haze = frame.fog_color_density.rgb;
        let here = fog_opacity(away, density, frame.fog_start.x);
        let there = fog_opacity(away + way, density, frame.fog_start.x);
        let bare = max(seen - haze * there, vec3<f32>(0.0)) * exp(min(density * way, 20.0));
        behind = bare * left * clear;
        own_light = own_light * (1.0 - here) + haze * here;
    }
    var color = own_light + behind;
    // No hard line where the water ends on the ground.
    let soft = own_way * away * 20.0;
    if soft < 1.0 && own_depth >= surface_depth {
        color = mix(textureLoad(scene_color, vec2<i32>(fragment.clip.xy), 0).rgb, color, smoothstep(0.0, 1.0, soft));
    }
    return vec4<f32>(color, 1.0);
}

// Broken lines that run ashore, denser the closer the shore is.
fn shore_foam(xz: vec2<f32>, nearness: f32, footprint: f32) -> f32 {
    let place = water.ripples[1].zw + xz / (RIPPLE_SIZES.w * RIPPLE_TILE);
    let coarse = textureSampleLevel(ripple_noise, ripple_sampler, place, 0.0).z;
    let fine = textureSampleLevel(ripple_noise, ripple_sampler, place * 2.0 + coarse * 0.05, 0.0).z;
    let pattern = 0.5 + coarse * 0.7 + fine * 0.5;
    let edge = clamp(nearness, 0.0, 1.0);
    let drawn = smoothstep(1.0 - edge, 1.25 - edge * 0.7, pattern);
    // Far away only the average is left.
    let even = edge * edge * 0.6;
    return clamp(mix(drawn, even, smoothstep(0.3, 1.0, footprint / RIPPLE_SIZES.w)), 0.0, 0.9);
}

// From the water one sees the outside only in a round window overhead; beyond
// it the surface mirrors the water. What is outside is fogged up to the surface.
fn water_from_below(normal: vec3<f32>, view: vec3<f32>, glow: vec3<f32>, outside: vec3<f32>) -> vec3<f32> {
    let cosine = clamp(-dot(normal, view), 0.0, 1.0);
    let bent = 1.0 - 1.77 * (1.0 - cosine * cosine);
    let steep = 1.0 - sqrt(max(bent, 0.0));
    let steep2 = steep * steep;
    let mirror = WATER_F0 + (1.0 - WATER_F0) * steep2 * steep2 * steep;
    var deep = glow;
    if frame.fog_start.y > 0.0 {
        deep = frame.fog_color_density.rgb;
    }
    // Slopes toward the light from above show the waves beyond the window.
    let shade = 0.85 + 0.6 * clamp(cosine, 0.0, 0.5);
    return mix(outside, deep * shade, mirror);
}
