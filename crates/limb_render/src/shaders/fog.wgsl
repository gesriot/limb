fn fog_opacity(distance: f32, density: f32, start: f32) -> f32 {
    return 1.0 - exp(-density * max(distance - start, 0.0));
}

// How much of the way from the eye to a point the fog fills. An eye under
// water sees that water as fog up to its surface: frame.fog_start.y is one, and
// frame.fog_start.z is the height of the surface over the eye.
fn fogged_part(rise: f32) -> f32 {
    if frame.fog_start.y > 0.0 && rise > frame.fog_start.z {
        return frame.fog_start.z / rise;
    }
    return 1.0;
}

// The built-in sky is painted for the day; a night with a DayCycle is bluer.
fn sky_tint() -> vec3<f32> {
    return mix(vec3<f32>(0.53, 0.65, 1.0), vec3<f32>(1.0), frame.environment.z);
}
