//! The surface of `Water`: a grid that is dense at the camera, drawn over the
//! finished opaque scene, whose color and depth its shader reads.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use glam::{DVec2, DVec4, IVec2, Vec2, Vec2Swizzles, Vec3, Vec3Swizzles, Vec4};
use limb_assets::{EnvironmentMapData, Handle};
use limb_core::{Aabb, Frustum};
use limb_scene::{Scene, WAVES, WaterBody, Wave, Waves};

use crate::pbr::{DEPTH, Frame, HDR, RenderError, StorageBuffer, ViewportCamera};

macro_rules! water_shader {
    ($depth:literal) => {
        concat!(
            include_str!("shaders/skinning.wgsl"),
            "\n",
            include_str!("shaders/fog.wgsl"),
            "\n",
            include_str!("shaders/pbr.wgsl"),
            "\n",
            $depth,
            "\n",
            include_str!("shaders/water.wgsl")
        )
    };
}

/// The depth of a multisampled scene has another type in WGSL.
const SHADER_1X: &str = water_shader!(
    "@group(1) @binding(21) var scene_depth: texture_depth_2d;
fn depth_at(pixel: vec2<i32>) -> f32 { return textureLoad(scene_depth, pixel, 0); }
fn depths_at(pixel: vec2<i32>) -> vec2<f32> { return vec2<f32>(depth_at(pixel)); }"
);
const SHADER_4X: &str = water_shader!(
    "@group(1) @binding(21) var scene_depth: texture_depth_multisampled_2d;
fn depth_at(pixel: vec2<i32>) -> f32 { return textureLoad(scene_depth, pixel, 0); }
fn depths_at(pixel: vec2<i32>) -> vec2<f32> {
    let depths = vec4<f32>(
        textureLoad(scene_depth, pixel, 0), textureLoad(scene_depth, pixel, 1),
        textureLoad(scene_depth, pixel, 2), textureLoad(scene_depth, pixel, 3),
    );
    let nearest = min(min(depths.x, depths.y), min(depths.z, depths.w));
    return vec2<f32>(nearest, dot(depths, vec4<f32>(0.25)));
}"
);

/// Cells along one side of a patch, which is what one instance draws.
const CELLS: i64 = 4;
const PATCH_VERTICES: u32 = (CELLS * CELLS * 6) as u32;
/// A patch is used up to this many of its own sizes away; farther ones are
/// twice as large. The shader has the same number in cells. More would make
/// thin triangles in the distance, and their edges are slow to draw.
const REACH: f64 = 10.0;
/// The order in which a patch draws its cells: the farthest first. The surface
/// writes no depth, because its shader reads the depth of the scene.
const FROM_HIGH_X: i32 = 1 << 5;
const FROM_HIGH_Z: i32 = 1 << 6;
const SWAP_HALVES: i32 = 1 << 7;
/// Meters of one cell of the noise in each layer of ripples, and its turn from
/// the direction of the waves in degrees. The last one is for the foam.
const RIPPLES: [[f64; 2]; 4] = [[1.9, 28.0], [0.71, -41.0], [0.27, 75.0], [0.45, 180.0]];
/// Exposed light that an eye under water sees at the least, blue as at night.
/// The eye gets used to the dark: a swimmer still tells the surface from the
/// bottom.
const LEAST_LIGHT: Vec3 = Vec3::new(0.35, 0.6, 0.77);
/// How many times more light than in the air such an eye takes in at the most.
/// It is for all it sees, or the light water would hide what is dark. Enough
/// for the night of a day cycle that nobody has changed.
const WIDEST_EYE: f32 = 8.0;
/// Texels along a side of the tiled noise of the ripples, and its cells.
const NOISE_SIZE: u32 = 256;
const NOISE_CELLS: u32 = 32;

/// Everything about one water that its shader needs. Places are relative to
/// the eye, which keeps them exact far from the origin of the world.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct WaterData {
    /// Vector, phase at the eye, amplitude.
    waves: [[f32; 4]; WAVES],
    /// Light of the sky on the surface, and the strength of the ripples.
    sky_light: [f32; 4],
    /// The same of the sun, and the width of the foam.
    sun_light: [f32; 4],
    /// Color of deep water; 1 if the eye is under the surface.
    color: [f32; 4],
    /// What the water swallows per meter, and where nothing is left.
    extinction: [f32; 4],
    /// Smallest and largest X and Z.
    bounds: [f32; 4],
    /// The eye in the noise of four layers.
    ripples: [[f32; 4]; 2],
    /// Calm level, size of the smallest cell, and the eye within that cell.
    grid: [f32; 4],
    /// How a depth of the scene becomes a distance along the view, and the
    /// pixels of the picture.
    depth: [f32; 4],
    /// Up to 256 bytes: the largest step between uniforms that a GPU may want.
    spare: [[f32; 4]; 3],
}

/// A square of the surface: its corner in cells from the cell of the eye, and
/// the power of two of its cells with the drawing order.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub(crate) struct Patch {
    corner: [i32; 2],
    level_order: i32,
}

/// One water of this frame, seen from the eye.
struct Shown {
    body: WaterBody,
    waves: Waves,
    /// Height of the eye over the surface, which goes on beyond the edges.
    eye_above: f32,
    distance: f32,
    patches: Range<u32>,
}

#[derive(Default)]
pub(crate) struct WaterRender {
    shown: Vec<Shown>,
    data: Vec<WaterData>,
    patches: Vec<Patch>,
    eye: Vec3,
    gpu: Option<WaterGpu>,
    /// Light from above in a map of the surroundings that was asked for last.
    sky: Option<(Handle<EnvironmentMapData>, Vec3)>,
}

struct WaterGpu {
    samples: u32,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    data: StorageBuffer,
    patches: StorageBuffer,
    ripples: wgpu::TextureView,
    ripple_sampler: wgpu::Sampler,
}

/// What the shader reads of the frame. The group is made anew with its buffers.
pub(crate) struct WaterTarget {
    pub(crate) color: wgpu::TextureView,
    group: Option<wgpu::BindGroup>,
}

impl WaterTarget {
    pub(crate) fn new(color: wgpu::TextureView) -> Self {
        Self { color, group: None }
    }
}

impl WaterRender {
    /// Find the water of the scene and lay the grid over what the camera sees
    /// of it. Without water nothing else happens in the frame.
    pub(crate) fn collect(
        &mut self,
        scene: &Scene,
        camera: ViewportCamera,
        frustum: Option<&Frustum>,
    ) {
        self.shown.clear();
        self.patches.clear();
        self.eye = camera.position;
        let eye = camera.position;
        scene.visit_waters(|body| {
            let waves = body.waves_at(eye.x, eye.z);
            let half = body.water.size * 0.5;
            let out = ((eye.xz() - body.origin.xz()).abs() - half).max(Vec2::ZERO);
            self.shown.push(Shown {
                body,
                waves,
                eye_above: eye.y - body.origin.y - waves.height(Vec2::ZERO),
                distance: out.extend(eye.y - body.origin.y).length(),
                patches: 0..0,
            });
        });
        self.shown
            .sort_unstable_by(|a, b| b.distance.total_cmp(&a.distance));
        for shown in &mut self.shown {
            let first = self.patches.len() as u32;
            Grid::new(shown, eye, frustum).cover(&mut self.patches);
            shown.patches = first..self.patches.len() as u32;
        }
    }

    pub(crate) fn any(&self) -> bool {
        !self.shown.is_empty()
    }

    /// Whether a part of a surface may be on the screen.
    pub(crate) fn visible(&self) -> bool {
        !self.patches.is_empty()
    }

    /// The water around the eye, the one with the highest surface.
    fn around_eye(&self) -> Option<&Shown> {
        self.shown
            .iter()
            .filter(|shown| {
                shown.eye_above < 0.0
                    && self.eye.y > shown.body.bottom()
                    && shown.body.covers(self.eye.x, self.eye.z)
            })
            .min_by(|a, b| a.eye_above.total_cmp(&b.eye_above))
    }

    /// Whether the way from the eye to a point goes through a surface. What is
    /// there and is translucent is drawn before the water.
    pub(crate) fn hides(&self, point: Vec3) -> bool {
        if self.patches.is_empty() {
            return false;
        }
        self.shown.iter().any(|shown| {
            let offset = point - self.eye;
            let above = point.y - shown.body.origin.y - shown.waves.height(offset.xz());
            if (above > 0.0) == (shown.eye_above > 0.0) {
                return false;
            }
            let crossing = self.eye + offset * (shown.eye_above / (shown.eye_above - above));
            shown.body.covers(crossing.x, crossing.z)
        })
    }

    /// The editor's grid lies at zero height.
    pub(crate) fn hides_ground(&self) -> bool {
        self.visible()
            && self.shown.iter().any(|shown| {
                let level = shown.body.origin.y;
                (shown.eye_above > 0.0 && level >= 0.0) || (shown.eye_above < 0.0 && level < 0.0)
            })
    }

    /// Fill in what the shader needs once the light of the frame is known. An
    /// eye under water sees that water instead of the fog of the scene.
    pub(crate) fn light(
        &mut self,
        frame: &mut Frame,
        camera: ViewportCamera,
        (handle, map): (Handle<EnvironmentMapData>, &EnvironmentMapData),
        size: [u32; 2],
        underwater: bool,
    ) {
        self.data.clear();
        if self.shown.is_empty() {
            return;
        }
        let from_above = match self.sky {
            Some((known, light)) if known == handle => light,
            _ => {
                let light = light_from_above(map);
                self.sky = Some((handle, light));
                light
            }
        };
        let around = self.around_eye().filter(|_| underwater);
        let around = around.map(|shown| (shown.body.water, -shown.eye_above));
        let mut light = frame.light_on_water(from_above);
        if around.is_some() {
            let gain = LEAST_LIGHT.max_element() / (light[0] + light[1]).max_element();
            let gain = gain.clamp(1.0, WIDEST_EYE);
            frame.expose_more(gain);
            light = light.map(|light| light * gain);
        }
        let [sky, sun] = light;
        let depth = depth_terms(camera, size);
        for shown in &self.shown {
            self.data
                .push(WaterData::new(shown, self.eye, [sky, sun], depth));
        }
        if let Some((water, depth)) = around {
            let color = water.color * (sky + sun).max(LEAST_LIGHT);
            frame.fill_with_water(color, visible_density(water.clarity), depth);
        }
    }

    /// Make the pipeline as soon as a scene has water, not when it is seen.
    pub(crate) fn prepare(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        [frame, ibl]: [&wgpu::BindGroupLayout; 2],
        samples: u32,
        target: &mut WaterTarget,
        depth: &wgpu::TextureView,
    ) -> Result<(), RenderError> {
        if self.gpu.as_ref().is_none_or(|gpu| gpu.samples != samples) {
            self.gpu = Some(WaterGpu::new((device, queue), [frame, ibl], samples));
            target.group = None;
        }
        let gpu = self.gpu.as_mut().expect("the water pipeline was just made");
        if self.patches.is_empty() {
            return Ok(());
        }
        let grew = gpu.data.ensure_capacity(device, self.data.len())?
            | gpu.patches.ensure_capacity(device, self.patches.len())?;
        if grew {
            target.group = None;
        }
        queue.write_buffer(&gpu.data.gpu, 0, bytemuck::cast_slice(&self.data));
        queue.write_buffer(&gpu.patches.gpu, 0, bytemuck::cast_slice(&self.patches));
        if target.group.is_none() {
            target.group = Some(gpu.group(device, &target.color, depth));
        }
        Ok(())
    }

    pub(crate) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &wgpu::BindGroup,
        target: &WaterTarget,
        ibl: &wgpu::BindGroup,
    ) -> usize {
        let (Some(gpu), Some(group)) = (&self.gpu, &target.group) else {
            return 0;
        };
        pass.set_pipeline(&gpu.pipeline);
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(2, ibl, &[]);
        pass.set_vertex_buffer(0, gpu.patches.gpu.slice(..));
        let mut calls = 0;
        for (index, shown) in (0..).zip(&self.shown) {
            if !shown.patches.is_empty() {
                pass.set_bind_group(1, group, &[index * size_of::<WaterData>() as u32]);
                pass.draw(0..PATCH_VERTICES, shown.patches.clone());
                calls += 1;
            }
        }
        calls
    }

    /// Handles of another AssetServer may be equal to those of this one.
    pub(crate) fn clear(&mut self) {
        self.sky = None;
    }
}

/// Five percent of the light is left at the distance that `clarity` names.
fn visible_density(clarity: f32) -> f32 {
    3.0 / clarity
}

/// Light on a level surface from the upper half of a map, divided by pi like
/// the baked diffuse map.
fn light_from_above(map: &EnvironmentMapData) -> Vec3 {
    let [width, height] = map.size().map(|side| side as usize);
    let (mut sum, mut total) = (Vec3::ZERO, 0.0);
    for (row, pixels) in map
        .pixels()
        .chunks_exact(width)
        .take(height.div_ceil(2))
        .enumerate()
    {
        let angle = (row as f32 + 0.5) / height as f32 * std::f32::consts::PI;
        let weight = (angle.sin() * angle.cos()).max(0.0);
        let light: Vec3 = pixels
            .iter()
            .map(|&pixel| Vec4::from(pixel).truncate())
            .sum();
        sum += light * (weight / width as f32);
        total += weight;
    }
    if total > 0.0 { sum / total } else { Vec3::ZERO }
}

/// The distance along the view for a depth `d` is `x / (y - d)`.
fn depth_terms(camera: ViewportCamera, [width, height]: [u32; 2]) -> [f32; 4] {
    let row = |index| camera.view_projection.row(index).as_dvec4();
    let (z, w) = (row(2), row(3));
    let eye = DVec4::from((camera.position.as_dvec3(), 1.0));
    let slope = z.truncate().dot(w.truncate()) / w.truncate().length_squared();
    let start = slope * w.dot(eye) - z.dot(eye);
    [start as f32, slope as f32, width as f32, height as f32]
}

impl WaterData {
    fn new(shown: &Shown, eye: Vec3, [sky, sun]: [Vec3; 2], depth: [f32; 4]) -> Self {
        let water = &shown.body.water;
        let origin = shown.body.origin - eye;
        let half = water.size * 0.5;
        let (low, high) = (origin.xz() - half, origin.xz() + half);
        let cell = smallest_cell(&shown.waves);
        let within = eye.xz().as_dvec2().rem_euclid(DVec2::splat(cell));
        // The color of the water is what it swallows least of.
        let hue = water.color / water.color.max_element().max(1e-6);
        let swallowed = (Vec3::splat(1.35) - hue * 0.5) * visible_density(water.clarity);
        let ripples = RIPPLES.map(|[size, turn]| {
            let angle = (f64::from(water.wave_direction) + turn).to_radians();
            let speed = (9.81 * size / std::f64::consts::TAU).sqrt() * 0.6;
            let way = DVec2::new(angle.sin(), -angle.cos()) * speed + water.flow.as_dvec2();
            let place = (eye.xz().as_dvec2() - way * shown.body.time) / size;
            let tiles = place / f64::from(NOISE_CELLS);
            tiles.rem_euclid(DVec2::ONE).as_vec2()
        });
        Self {
            waves: shown
                .waves
                .0
                .map(|wave| [wave.vector.x, wave.vector.y, wave.phase, wave.amplitude]),
            sky_light: sky.extend(water.ripples).to_array(),
            sun_light: sun.extend(water.foam).to_array(),
            color: water
                .color
                .extend(f32::from(shown.eye_above < 0.0))
                .to_array(),
            extinction: swallowed.extend(8.0 / swallowed.min_element()).to_array(),
            bounds: [low.x, low.y, high.x, high.y],
            ripples: [
                [ripples[0].x, ripples[0].y, ripples[1].x, ripples[1].y],
                [ripples[2].x, ripples[2].y, ripples[3].x, ripples[3].y],
            ],
            grid: [origin.y, cell as f32, within.x as f32, within.y as f32],
            depth,
            spare: [[0.0; 4]; 3],
        }
    }
}

/// Meters of one cell at the camera, a power of two so that places of the grid
/// have no rounding in them. Its triangles are at most `ERROR` meters from the
/// formula: a chord of a sine is off by an eighth of its curvature.
fn smallest_cell(waves: &Waves) -> f64 {
    const ERROR: f32 = 0.008;
    let bend = |wave: &Wave| wave.amplitude * wave.vector.length_squared();
    let curvature: f32 = waves.0.iter().map(bend).sum();
    // The longest side of a triangle is the diagonal of a cell.
    let cell = (4.0 * ERROR / curvature.max(1e-6)).sqrt();
    f64::from(cell).log2().floor().exp2().clamp(1.0 / 32.0, 8.0)
}

/// A quadtree over one water. It is tied to the world, not to the water or the
/// camera: the grid does not swim, and neighbors have the same vertices.
struct Grid<'a> {
    low: DVec2,
    high: DVec2,
    eye: DVec2,
    /// Height of the eye over the calm level.
    above: f64,
    /// Lowest and highest point of the waves.
    heights: [f32; 2],
    cell: f64,
    /// The cell of the eye.
    anchor: [i64; 2],
    frustum: Option<&'a Frustum>,
}

impl<'a> Grid<'a> {
    fn new(shown: &Shown, eye: Vec3, frustum: Option<&'a Frustum>) -> Self {
        let body = &shown.body;
        let center = body.origin.xz().as_dvec2();
        let half = body.water.size.as_dvec2() * 0.5;
        let cell = smallest_cell(&shown.waves);
        let flat = eye.xz().as_dvec2();
        let waves = body.water.wave_height * 0.5;
        Self {
            low: center - half,
            high: center + half,
            eye: flat,
            above: f64::from(eye.y - body.origin.y),
            heights: [body.origin.y - waves, body.origin.y + waves],
            cell,
            anchor: (flat / cell).floor().as_i64vec2().to_array(),
            frustum,
        }
    }

    fn side(&self, level: u32) -> f64 {
        self.cell * (CELLS << level) as f64
    }

    fn cover(&self, patches: &mut Vec<Patch>) {
        let mut level = 0;
        while self.side(level) < (self.high - self.low).max_element() {
            level += 1;
        }
        // The water now touches at most two nodes along each side.
        let first = (self.low / self.side(level)).floor().as_i64vec2();
        self.four(level, first.to_array(), patches);
    }

    /// Four nodes with a common corner, the farthest first.
    fn four(&self, level: u32, [x, z]: [i64; 2], patches: &mut Vec<Patch>) {
        let side = self.side(level);
        let order = |eye: f64, first: i64| {
            if eye > (first + 1) as f64 * side {
                [first, first + 1]
            } else {
                [first + 1, first]
            }
        };
        for z in order(self.eye.y, z) {
            for x in order(self.eye.x, x) {
                self.node(level, [x, z], patches);
            }
        }
    }

    fn node(&self, level: u32, index: [i64; 2], patches: &mut Vec<Patch>) {
        let side = self.side(level);
        let from = DVec2::new(index[0] as f64, index[1] as f64) * side;
        let to = from + side;
        let (low, high) = (from.max(self.low), to.min(self.high));
        if low.cmpge(high).any() {
            return;
        }
        let corner = |place: DVec2, y: f32| Vec3::new(place.x as f32, y, place.y as f32);
        if let Some(frustum) = self.frustum
            && let Some(bounds) =
                Aabb::new(corner(low, self.heights[0]), corner(high, self.heights[1]))
            && !frustum.intersects_aabb(bounds)
        {
            return;
        }
        // The whole node counts, not only its part in the water: neighbors
        // that share it then choose alike.
        let away = (from - self.eye).max(self.eye - to).max(DVec2::ZERO);
        let distance = away.extend(self.above).length();
        if level > 0 && distance <= REACH * self.side(level - 1) {
            self.four(level - 1, index.map(|index| index * 2), patches);
            return;
        }
        let toward = self.eye - (from + to) * 0.5;
        let order = (i32::from(toward.x < 0.0) * FROM_HIGH_X)
            | (i32::from(toward.y < 0.0) * FROM_HIGH_Z)
            | (i32::from(toward.y > toward.x) * SWAP_HALVES);
        let step = CELLS << level;
        patches.push(Patch {
            corner: [
                (index[0] * step - self.anchor[0]) as i32,
                (index[1] * step - self.anchor[1]) as i32,
            ],
            level_order: level as i32 | order,
        });
    }
}

impl WaterGpu {
    fn new(
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        [frame, ibl]: [&wgpu::BindGroupLayout; 2],
        samples: u32,
    ) -> Self {
        use wgpu::ShaderStages as Stages;
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let picture = |sample_type, multisampled| wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled,
        };
        let color = wgpu::TextureSampleType::Float { filterable: true };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("water bindings"),
            entries: &[
                entry(
                    18,
                    Stages::VERTEX_FRAGMENT,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(size_of::<WaterData>() as u64),
                    },
                ),
                entry(19, Stages::FRAGMENT, picture(color, false)),
                entry(20, Stages::FRAGMENT, picture(color, false)),
                entry(
                    21,
                    Stages::FRAGMENT,
                    picture(wgpu::TextureSampleType::Depth, samples != 1),
                ),
                entry(
                    22,
                    Stages::FRAGMENT,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("water pipeline layout"),
            bind_group_layouts: &[Some(frame), Some(&layout), Some(ibl)],
            immediate_size: 0,
        });
        let source = if samples == 1 { SHADER_1X } else { SHADER_4X };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("water"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("water"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_water"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Patch>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Sint32x3],
                })],
            },
            // The surface is seen from both sides.
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_water"),
                compilation_options: Default::default(),
                targets: &[Some(HDR.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            samples,
            layout,
            pipeline,
            data: StorageBuffer::with_usage(
                device,
                size_of::<WaterData>() as u64,
                "waters",
                wgpu::BufferUsages::UNIFORM,
            ),
            patches: StorageBuffer::with_usage(
                device,
                size_of::<Patch>() as u64,
                "water patches",
                wgpu::BufferUsages::VERTEX,
            ),
            ripples: ripple_texture(device, queue),
            ripple_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("water ripples"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp: 4,
                ..Default::default()
            }),
        }
    }

    fn group(
        &self,
        device: &wgpu::Device,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("water and the scene behind it"),
            layout: &self.layout,
            entries: &[
                entry(
                    18,
                    wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.data.gpu,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<WaterData>() as u64),
                    }),
                ),
                entry(19, wgpu::BindingResource::TextureView(color)),
                entry(20, wgpu::BindingResource::TextureView(&self.ripples)),
                entry(21, wgpu::BindingResource::TextureView(depth)),
                entry(22, wgpu::BindingResource::Sampler(&self.ripple_sampler)),
            ],
        })
    }
}

/// The slopes along X and Z and the value of smooth noise that repeats after
/// `NOISE_CELLS`. A slope is a part of 2.5, which it never exceeds.
fn ripple_noise(at: Vec2) -> Vec3 {
    let gradient = |x: i32, y: i32| {
        let wrapped = IVec2::new(x, y).rem_euclid(IVec2::splat(NOISE_CELLS as i32));
        let mut bits = (wrapped.x as u32).wrapping_mul(0x5F35_6495)
            ^ (wrapped.y as u32).wrapping_mul(0xE336_35A9);
        bits = (bits ^ (bits >> 15)).wrapping_mul(0x5F35_6495);
        bits ^= bits >> 13;
        let part = |bits: u32| (bits & 0xFFFF) as f32 / 32767.5 - 1.0;
        Vec2::new(part(bits), part(bits >> 16))
    };
    let cell = at.floor();
    let f = at - cell;
    let (x, y) = (cell.x as i32, cell.y as i32);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    let corners = [(0, 0), (1, 0), (0, 1), (1, 1)];
    let [ga, gb, gc, gd] = corners.map(|(dx, dy)| gradient(x + dx, y + dy));
    let [va, vb, vc, vd] = [(ga, 0, 0), (gb, 1, 0), (gc, 0, 1), (gd, 1, 1)]
        .map(|(gradient, dx, dy)| gradient.dot(f - Vec2::new(dx as f32, dy as f32)));
    let twist = va - vb - vc + vd;
    let value = va + u.x * (vb - va) + u.y * (vc - va) + u.x * u.y * twist;
    let slope = ga
        + u.x * (gb - ga)
        + u.y * (gc - ga)
        + u.x * u.y * (ga - gb - gc + gd)
        + du * (u.yx() * twist + Vec2::new(vb, vc) - va);
    (slope / 2.5).extend(value)
}

/// Computed once instead of for every pixel: three layers of this noise would
/// take a third of the time that the whole water may take.
fn ripple_texture(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let levels = NOISE_SIZE.ilog2() + 1;
    let extent = |side| wgpu::Extent3d {
        width: side,
        height: side,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("water ripples"),
        size: extent(NOISE_SIZE),
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Snorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let texel = NOISE_CELLS as f32 / NOISE_SIZE as f32;
    let mut side = NOISE_SIZE;
    let mut noise: Vec<Vec3> = (0..side * side)
        .map(|index| ripple_noise(Vec2::new((index % side) as f32, (index / side) as f32) * texel))
        .collect();
    for level in 0..levels {
        let bytes: Vec<[i8; 4]> = noise
            .iter()
            .map(|noise| {
                let scaled = noise.clamp(Vec3::NEG_ONE, Vec3::ONE) * 127.0;
                [scaled.x as i8, scaled.y as i8, scaled.z as i8, 0]
            })
            .collect();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                mip_level: level,
                ..texture.as_image_copy()
            },
            bytemuck::cast_slice(&bytes),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(side * 4),
                rows_per_image: None,
            },
            extent(side),
        );
        let wide = side as usize;
        side = (side / 2).max(1);
        if level + 1 < levels {
            noise = (0..wide * wide / 4)
                .map(|index| {
                    let corner = index / (wide / 2) * 2 * wide + index % (wide / 2) * 2;
                    let four = [corner, corner + 1, corner + wide, corner + wide + 1];
                    four.map(|index| noise[index]).into_iter().sum::<Vec3>() * 0.25
                })
                .collect();
        }
    }
    texture.create_view(&Default::default())
}

#[cfg(test)]
mod tests;
