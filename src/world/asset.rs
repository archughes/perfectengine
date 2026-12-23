//! Surfel assets: 16-byte packed surfels organised into a cluster LOD tree.
//!
//! Every node owns at most [`CLUSTER_SIZE`] surfels. Leaves hold source surfels;
//! each parent holds an area-preserving merge of its children's surfels. Because
//! surfels carry no connectivity, any cut through the tree is a valid rendering
//! of the asset: there are no cracks to stitch and no shared edges to lock,
//! which is what makes mesh cluster LOD hard and this one short.

use crate::geometry::implicit::Vec3;
use crate::graphics::surfel_renderer::RenderSurfel;
use super::noise::Rng;

/// Surfels per cluster. Matches the splat shader's workgroup size.
pub const CLUSTER_SIZE: usize = 64;
/// Children per interior node.
const BRANCHING: usize = 4;

/// Shading classes understood by the world shaders.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Material {
    Solid = 0,
    Bark = 1,
    /// Deciduous leaf: follows the season (colour and leaf drop).
    Leaf = 2,
    /// Evergreen foliage.
    Needle = 3,
    Rock = 4,
    Petal = 5,
    /// Self-lit, e.g. lanterns and fireflies.
    Glow = 6,
    /// Satin metal that mirrors the sky. 7 and 8 are terrain and grass.
    Metal = 9,
    /// Woven cloth, or hair: soft sheen, some light through it.
    Silk = 10,
    /// Bright emission, visible in daylight.
    Plasma = 11,
    /// Puffs of vapour that turn towards the eye; see `clouds.rs`.
    Cloud = 12,
    /// Ground of the moon, lit by the sun wherever that is; see `heavens.rs`.
    Moon = 14,
    /// A point of light a few pixels wide, however far away.
    Star = 15,
}

/// Coverage mask evaluated inside a surfel's ellipse when it is large on screen.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Disc = 0,
    Leaf = 1,
    NeedleSpray = 2,
    Blade = 3,
    /// Lets part of the light through; resolved over several frames.
    Sheer = 4,
}

impl Shape {
    /// Fraction of the bounding ellipse the mask covers.
    fn coverage(self) -> f32 {
        match self {
            Self::Disc | Self::Sheer => 1.0,
            Self::Leaf => 0.72,
            Self::NeedleSpray => 0.55,
            Self::Blade => 0.7,
        }
    }
}

/// Authoring-side surfel. `radius` is the semi-axis along `tangent`;
/// `radius * aspect` is the semi-axis across it.
#[derive(Clone, Copy, Debug)]
pub struct SourceSurfel {
    pub position: Vec3,
    pub normal: Vec3,
    pub tangent: Vec3,
    pub radius: f32,
    pub aspect: f32,
    pub color: [f32; 3],
    pub material: Material,
    pub shape: Shape,
    /// Part of a closed opaque surface, so back-facing copies may be culled.
    pub closed: bool,
    /// Wind response: 0 is rigid, 1 is a free leaf tip.
    pub flex: f32,
    /// Baked ambient visibility.
    pub ao: f32,
}

impl SourceSurfel {
    pub fn disc(position: Vec3, normal: Vec3, radius: f32, color: [f32; 3], material: Material) -> Self {
        Self {
            position,
            normal,
            tangent: normal.any_perpendicular(),
            radius,
            aspect: 1.0,
            color,
            material,
            shape: Shape::Disc,
            closed: true,
            flex: 0.0,
            ao: 1.0,
        }
    }

    pub fn area(&self) -> f32 {
        std::f32::consts::PI * self.radius * self.radius * self.aspect * self.shape.coverage()
    }
}

/// GPU surfel record. See `scene.wesl` for the matching decoder.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PackedSurfel(pub [u32; 4]);

unsafe impl bytemuck::Zeroable for PackedSurfel {}
unsafe impl bytemuck::Pod for PackedSurfel {}

/// GPU cluster record (48 bytes, three vec4s).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClusterNode {
    pub center: [f32; 3],
    pub bound_radius: f32,
    pub origin: [f32; 3],
    pub extent: f32,
    pub surfel_offset: u32,
    /// Bits 0..8 surfel count, 8..16 child count, 16..24 largest wind flex.
    pub counts: u32,
    pub child_offset: u32,
    /// RMS surfel radius, the quantity LOD selection projects to the screen.
    pub lod_radius: f32,
}

unsafe impl bytemuck::Zeroable for ClusterNode {}
unsafe impl bytemuck::Pod for ClusterNode {}

impl ClusterNode {
    pub fn surfel_count(&self) -> usize {
        (self.counts & 0xff) as usize
    }

    pub fn child_count(&self) -> usize {
        ((self.counts >> 8) & 0xff) as usize
    }
}

/// A complete surfel asset. Node 0 is the root; offsets are asset-relative.
#[derive(Clone, Debug, Default)]
pub struct SurfelAsset {
    pub name: String,
    pub nodes: Vec<ClusterNode>,
    pub surfels: Vec<PackedSurfel>,
    pub source_count: usize,
    pub depth: usize,
}

const RADIUS_LOG_MIN: f32 = -12.0;
const RADIUS_LOG_RANGE: f32 = 20.0;

fn unorm(value: f32, max: f32) -> u32 {
    (value.clamp(0.0, 1.0) * max + 0.5) as u32
}

fn oct_encode(n: Vec3) -> (f32, f32) {
    let sum = n.x.abs() + n.y.abs() + n.z.abs();
    let (x, z) = (n.x / sum, n.z / sum);
    if n.y >= 0.0 {
        (x, z)
    } else {
        (
            (1.0 - z.abs()) * if x >= 0.0 { 1.0 } else { -1.0 },
            (1.0 - x.abs()) * if z >= 0.0 { 1.0 } else { -1.0 },
        )
    }
}

fn oct_decode(x: f32, z: f32) -> Vec3 {
    let y = 1.0 - x.abs() - z.abs();
    let t = (-y).max(0.0);
    Vec3::new(
        x - t * if x >= 0.0 { 1.0 } else { -1.0 },
        y,
        z - t * if z >= 0.0 { 1.0 } else { -1.0 },
    )
    .normalized_or(Vec3::new(0.0, 1.0, 0.0))
}

/// Reference frame the packed tangent angle is measured in. Built from the
/// *decoded* normal so encoder and shader agree exactly.
fn tangent_frame(n: Vec3) -> (Vec3, Vec3) {
    let sign = if n.y >= 0.0 { 1.0 } else { -1.0 };
    let a = -1.0 / (sign + n.y);
    let b = n.x * n.z * a;
    (
        Vec3::new(1.0 + sign * n.x * n.x * a, -sign * n.x, sign * b),
        Vec3::new(b, -n.z, sign + n.z * n.z * a),
    )
}

impl PackedSurfel {
    fn encode(surfel: &SourceSurfel, origin: Vec3, extent: f32) -> Self {
        let local = (surfel.position - origin) / extent.max(1.0e-9);
        let (ox, oz) = oct_encode(surfel.normal);
        let (qx, qz) = (unorm(ox * 0.5 + 0.5, 255.0), unorm(oz * 0.5 + 0.5, 255.0));
        let decoded = oct_decode(qx as f32 / 127.5 - 1.0, qz as f32 / 127.5 - 1.0);
        let (frame_u, frame_v) = tangent_frame(decoded);
        let angle = surfel.tangent.dot(frame_v).atan2(surfel.tangent.dot(frame_u));
        // Ellipses are symmetric under a half turn, but leaves and blades are not.
        let turn = (angle / std::f32::consts::TAU).rem_euclid(1.0);
        let radius = (surfel.radius.max(1.0e-4).log2() - RADIUS_LOG_MIN) / RADIUS_LOG_RANGE;
        // Square-root coding spends RGB565's few bits where eyes need them.
        let color = surfel.color.map(|c| c.clamp(0.0, 1.0).sqrt());
        let rgb565 = unorm(color[0], 31.0) << 11 | unorm(color[1], 63.0) << 5 | unorm(color[2], 31.0);
        let kind = surfel.material as u32
            | (surfel.shape as u32) << 4
            | (surfel.closed as u32) << 7;
        Self([
            unorm(local.x, 65535.0) | unorm(local.y, 65535.0) << 16,
            unorm(local.z, 65535.0) | qx << 16 | qz << 24,
            rgb565 | unorm(radius, 255.0) << 16 | unorm(surfel.aspect, 255.0) << 24,
            ((turn * 256.0) as u32 & 0xff)
                | kind << 8
                | unorm(surfel.flex, 255.0) << 16
                | unorm(surfel.ao, 255.0) << 24,
        ])
    }

    /// Reference decoder used by tests; mirrors `decode_surfel` in `scene.wesl`.
    pub fn decode(&self, node: &ClusterNode) -> (Vec3, Vec3, Vec3, f32) {
        let [a, b, c, d] = self.0;
        let origin = Vec3::new(node.origin[0], node.origin[1], node.origin[2]);
        let q = Vec3::new((a & 0xffff) as f32, (a >> 16) as f32, (b & 0xffff) as f32) / 65535.0;
        let normal = oct_decode(
            ((b >> 16) & 0xff) as f32 / 127.5 - 1.0,
            (b >> 24) as f32 / 127.5 - 1.0,
        );
        let (u, v) = tangent_frame(normal);
        let angle = (d & 0xff) as f32 / 256.0 * std::f32::consts::TAU;
        let radius = (((c >> 16) & 0xff) as f32 / 255.0 * RADIUS_LOG_RANGE + RADIUS_LOG_MIN).exp2();
        (origin + q * node.extent, normal, u * angle.cos() + v * angle.sin(), radius)
    }
}

struct Built {
    node: ClusterNode,
    surfels: Vec<SourceSurfel>,
}

/// Partitions `items` into `parts` runs of `chunk` elements (the last may be
/// short) by recursively splitting along the longest axis of the bounds.
fn split_spatially(items: &mut [SourceSurfel], chunk: usize, parts: usize, out: &mut Vec<usize>) {
    if parts <= 1 || items.len() <= chunk {
        out.push(items.len());
        return;
    }
    let (mut low, mut high) = (items[0].position, items[0].position);
    for item in items.iter() {
        low = low.min(item.position);
        high = high.max(item.position);
    }
    let size = high - low;
    let axis: fn(&SourceSurfel) -> f32 = if size.x >= size.y && size.x >= size.z {
        |s| s.position.x
    } else if size.y >= size.z {
        |s| s.position.y
    } else {
        |s| s.position.z
    };
    let left_parts = parts.div_ceil(2);
    let middle = (left_parts * chunk).min(items.len());
    if middle < items.len() {
        items.select_nth_unstable_by(middle, |a, b| axis(a).total_cmp(&axis(b)));
    }
    let (left, right) = items.split_at_mut(middle);
    split_spatially(left, chunk, left_parts, out);
    if !right.is_empty() {
        split_spatially(right, chunk, parts - left_parts, out);
    }
}

/// Collapses a neighbourhood into one disc with the same total area.
fn merge(group: &[SourceSurfel]) -> SourceSurfel {
    if let [single] = group {
        return *single;
    }
    let mut total = 0.0;
    let (mut position, mut normal, mut color) = (Vec3::ZERO, Vec3::ZERO, [0.0; 3]);
    let (mut flex, mut ao) = (0.0, 0.0);
    let mut dominant = &group[0];
    let mut material_area = [0.0f32; 16];
    for surfel in group {
        let area = surfel.area();
        total += area;
        position = position + surfel.position * area;
        normal = normal + surfel.normal * area;
        for (sum, value) in color.iter_mut().zip(surfel.color) {
            *sum += value * area;
        }
        flex += surfel.flex * area;
        ao += surfel.ao * area;
        material_area[surfel.material as usize] += area;
        if area > dominant.area() {
            dominant = surfel;
        }
    }
    let inverse = 1.0 / total.max(1.0e-12);
    let coherence = normal.length() * inverse;
    // Averaging the normals of disordered foliage would flatten its shading into
    // a uniform sheen, so incoherent groups keep one real member's orientation.
    let normal = if coherence > 0.75 {
        normal.normalized_or(dominant.normal)
    } else {
        dominant.normal
    };
    // Streaks of cloud stay streaks.
    let streak = dominant.material == Material::Cloud && dominant.aspect < 0.5;
    let (tangent, aspect) = if streak { (dominant.tangent, dominant.aspect) } else { (normal.any_perpendicular(), 1.0) };
    let material = group
        .iter()
        .max_by(|a, b| {
            material_area[a.material as usize].total_cmp(&material_area[b.material as usize])
        })
        .map_or(dominant.material, |surfel| surfel.material);
    SourceSurfel {
        position: position * inverse,
        normal,
        tangent,
        radius: (total / (std::f32::consts::PI * aspect)).sqrt(),
        aspect,
        color: color.map(|c| c * inverse),
        material,
        // Leaves blur into discs, but gauze must stay see-through.
        shape: if dominant.shape == Shape::Sheer { Shape::Sheer } else { Shape::Disc },
        closed: coherence > 0.75 && group.iter().all(|surfel| surfel.closed),
        flex: flex * inverse,
        ao: ao * inverse,
    }
}

impl SurfelAsset {
    /// Builds the cluster hierarchy. Returns an empty asset for empty input.
    pub fn build(name: &str, mut source: Vec<SourceSurfel>) -> Self {
        source.retain(|s| {
            s.radius > 0.0
                && s.radius.is_finite()
                && s.position.dot(s.position).is_finite()
                && s.normal.normalized().is_some()
        });
        let mut asset = Self {
            name: name.to_owned(),
            source_count: source.len(),
            // Reserve the root slot so node 0 is always the entry point.
            nodes: vec![ClusterNode::default()],
            ..Self::default()
        };
        if source.is_empty() {
            return asset;
        }
        let mut root = asset.build_node(&mut source, 1);
        // Far instances draw only a prefix of the root cluster. A shuffled
        // order makes every prefix an unbiased subsample of the whole shape.
        let mut rng = Rng::new(source.len() as u64);
        for index in (1..root.surfels.len()).rev() {
            root.surfels.swap(index, rng.index(index + 1));
        }
        asset.emit(&mut root);
        asset.nodes[0] = root.node;
        asset
    }

    fn build_node(&mut self, source: &mut [SourceSurfel], depth: usize) -> Built {
        self.depth = self.depth.max(depth);
        let (mut low, mut high) = (source[0].position, source[0].position);
        for surfel in source.iter() {
            low = low.min(surfel.position);
            high = high.max(surfel.position);
        }
        let center = (low + high) * 0.5;
        let flex = source.iter().map(|s| s.flex).fold(0.0, f32::max);
        let mut bound_radius = source
            .iter()
            .map(|s| (s.position - center).length() + s.radius)
            .fold(0.0, f32::max);

        let (surfels, child_offset, child_count) = if source.len() <= CLUSTER_SIZE {
            (source.to_vec(), 0, 0)
        } else {
            // Children take power-of-four multiples of the cluster size, so all
            // leaves except the last are exactly full.
            let mut chunk = CLUSTER_SIZE;
            while chunk * BRANCHING < source.len() {
                chunk *= BRANCHING;
            }
            let mut sizes = Vec::with_capacity(BRANCHING);
            split_spatially(source, chunk, source.len().div_ceil(chunk), &mut sizes);
            let mut children = Vec::with_capacity(sizes.len());
            let mut rest = source;
            for size in sizes {
                let (part, tail) = rest.split_at_mut(size);
                children.push(self.build_node(part, depth + 1));
                rest = tail;
            }
            let mut pool: Vec<SourceSurfel> =
                children.iter().flat_map(|child| child.surfels.iter().copied()).collect();
            for child in &mut children {
                Self::spread_out(&mut child.surfels, child.node.lod_radius);
                self.emit(child);
            }
            let child_offset = self.nodes.len() as u32;
            self.nodes.extend(children.iter().map(|child| child.node));

            let group = pool.len().div_ceil(CLUSTER_SIZE);
            let mut groups = Vec::with_capacity(CLUSTER_SIZE);
            let group_count = pool.len().div_ceil(group);
            split_spatially(&mut pool, group, group_count, &mut groups);
            let mut merged = Vec::with_capacity(groups.len());
            let mut start = 0;
            for size in groups {
                merged.push(merge(&pool[start..start + size]));
                start += size;
            }
            (merged, child_offset, children.len() as u32)
        };

        let (mut origin, mut far) = (surfels[0].position, surfels[0].position);
        let mut square_sum = 0.0;
        for surfel in &surfels {
            origin = origin.min(surfel.position);
            far = far.max(surfel.position);
            square_sum += surfel.radius * surfel.radius * surfel.aspect;
            bound_radius = bound_radius.max((surfel.position - center).length() + surfel.radius);
        }
        let size = far - origin;
        Built {
            node: ClusterNode {
                center: [center.x, center.y, center.z],
                bound_radius,
                origin: [origin.x, origin.y, origin.z],
                extent: size.x.max(size.y).max(size.z).max(1.0e-6),
                surfel_offset: 0,
                // Rounded up: wind must never carry a surfel out of its bound.
                counts: surfels.len() as u32 | child_count << 8 | ((flex * 255.0).ceil() as u32).min(255) << 16,
                child_offset,
                lod_radius: (square_sum / surfels.len() as f32).sqrt(),
            },
            surfels,
        }
    }

    /// Orders surfels so that every prefix covers the whole cluster evenly:
    /// each is the one farthest from all before it, larger ones first. Clusters
    /// finer than the screen needs can then be drawn in part.
    fn spread_out(surfels: &mut [SourceSurfel], radius: f32) {
        let mut gaps = [f32::MAX; CLUSTER_SIZE];
        let crease = radius * radius * 2.0;
        for placed in 0..surfels.len().saturating_sub(1) {
            let next = (placed..surfels.len())
                .max_by(|&a, &b| {
                    let score = |index: usize| gaps[index].min(1.0e12) * surfels[index].radius;
                    score(a).total_cmp(&score(b))
                })
                .unwrap_or(placed);
            surfels.swap(placed, next);
            gaps.swap(placed, next);
            let chosen = surfels[placed];
            for index in placed + 1..surfels.len() {
                let d = surfels[index].position - chosen.position;
                let gap = d.dot(d) + crease * (1.0 - surfels[index].normal.dot(chosen.normal));
                gaps[index] = gaps[index].min(gap);
            }
        }
    }

    fn emit(&mut self, built: &mut Built) {
        built.node.surfel_offset = self.surfels.len() as u32;
        let origin = Vec3::new(built.node.origin[0], built.node.origin[1], built.node.origin[2]);
        self.surfels.extend(
            built.surfels.iter().map(|s| PackedSurfel::encode(s, origin, built.node.extent)),
        );
    }

    pub fn is_empty(&self) -> bool {
        self.surfels.is_empty()
    }

    pub fn gpu_bytes(&self) -> usize {
        std::mem::size_of_val(&self.nodes[..]) + std::mem::size_of_val(&self.surfels[..])
    }

    /// Imports geometry from the reference renderers, recentred so the asset
    /// stands on y = 0 with the requested height in metres.
    pub fn import_render_surfels(surfels: &[RenderSurfel], height: f32, material: Material) -> Vec<SourceSurfel> {
        let Some(first) = surfels.first() else {
            return Vec::new();
        };
        let to_vec = |s: &RenderSurfel| Vec3::new(s.position.x, s.position.y, s.position.z);
        let (mut low, mut high) = (to_vec(first), to_vec(first));
        for surfel in surfels {
            low = low.min(to_vec(surfel));
            high = high.max(to_vec(surfel));
        }
        let scale = height / (high.y - low.y).max(1.0e-6);
        let base = Vec3::new((low.x + high.x) * 0.5, low.y, (low.z + high.z) * 0.5);
        surfels
            .iter()
            .filter_map(|surfel| {
                let normal = Vec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z).normalized()?;
                let [r, g, b, _] = surfel.color;
                Some(SourceSurfel::disc(
                    (to_vec(surfel) - base) * scale,
                    normal,
                    surfel.radius * scale,
                    // Reference colours are display-referred; the world shades in linear light.
                    [r * r, g * g, b * b],
                    material,
                ))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sphere(count: usize) -> Vec<SourceSurfel> {
        let mut rng = Rng::new(1);
        let radius = (4.0 / count as f32).sqrt();
        (0..count)
            .map(|_| {
                let n = rng.direction();
                SourceSurfel::disc(n * 2.0, n, radius, [0.5, 0.25, 0.75], Material::Rock)
            })
            .collect()
    }

    #[test]
    fn gpu_records_have_the_shader_strides() {
        assert_eq!(std::mem::size_of::<PackedSurfel>(), 16);
        assert_eq!(std::mem::size_of::<ClusterNode>(), 48);
    }

    #[test]
    fn packing_round_trips_within_quantization_error() {
        let asset = SurfelAsset::build("s", sphere(60));
        let node = asset.nodes[0];
        assert_eq!(node.surfel_count(), 60);
        for surfel in &asset.surfels {
            let (position, normal, tangent, radius) = surfel.decode(&node);
            assert!((position.length() - 2.0).abs() < 1.0e-3);
            assert!(normal.dot(position.normalized().unwrap()) > 0.999);
            assert!(tangent.dot(normal).abs() < 1.0e-3);
            assert!((radius / (4.0f32 / 60.0).sqrt() - 1.0).abs() < 0.03);
        }
    }

    #[test]
    fn oriented_tangents_survive_packing() {
        let mut rng = Rng::new(5);
        for _ in 0..200 {
            let normal = rng.direction();
            let tangent = normal.cross(rng.direction()).normalized_or(normal.any_perpendicular());
            let mut source = SourceSurfel::disc(Vec3::ZERO, normal, 0.1, [0.5; 3], Material::Leaf);
            source.tangent = tangent;
            let asset = SurfelAsset::build("t", vec![source]);
            let (_, _, decoded, _) = asset.surfels[0].decode(&asset.nodes[0]);
            assert!(decoded.dot(tangent) > 0.99, "{tangent:?} -> {decoded:?}");
        }
    }

    #[test]
    fn every_source_surfel_lands_in_exactly_one_leaf() {
        for count in [1, 63, 64, 65, 256, 257, 5000] {
            let asset = SurfelAsset::build("s", sphere(count));
            let leaves: usize = asset.nodes.iter()
                .filter(|node| node.child_count() == 0)
                .map(ClusterNode::surfel_count)
                .sum();
            assert_eq!(leaves, count);
            assert!(asset.nodes.iter().all(|node| node.surfel_count() <= CLUSTER_SIZE));
        }
    }

    #[test]
    fn hierarchy_is_reachable_bounded_and_coarsens_upward() {
        let asset = SurfelAsset::build("s", sphere(20_000));
        let mut visited = vec![false; asset.nodes.len()];
        let mut stack = vec![0usize];
        while let Some(index) = stack.pop() {
            assert!(!std::mem::replace(&mut visited[index], true), "node shared by two parents");
            let node = asset.nodes[index];
            let center = Vec3::new(node.center[0], node.center[1], node.center[2]);
            for child in node.child_offset as usize..node.child_offset as usize + node.child_count() {
                let c = asset.nodes[child];
                assert!(c.lod_radius < node.lod_radius);
                let reach = (Vec3::new(c.center[0], c.center[1], c.center[2]) - center).length();
                assert!(reach <= node.bound_radius + 1.0e-4);
                stack.push(child);
            }
        }
        assert!(visited.into_iter().all(|seen| seen));
    }

    #[test]
    fn merging_preserves_total_area_at_every_level() {
        let source = sphere(4096);
        let expected: f32 = source.iter().map(SourceSurfel::area).sum();
        let asset = SurfelAsset::build("s", source);
        let mut level = vec![0usize];
        while !level.is_empty() {
            let area: f32 = level.iter().flat_map(|&index| {
                let node = asset.nodes[index];
                let start = node.surfel_offset as usize;
                asset.surfels[start..start + node.surfel_count()].iter()
                    .map(move |s| std::f32::consts::PI * s.decode(&node).3.powi(2))
            }).sum();
            assert!((area / expected - 1.0).abs() < 0.06, "area drifted to {}", area / expected);
            level = level.iter().flat_map(|&index| {
                let node = asset.nodes[index];
                node.child_offset as usize..node.child_offset as usize + node.child_count()
            }).collect();
        }
    }

    /// A flat 8x8 patch of equal discs one unit apart, in row order.
    fn patch() -> Vec<SourceSurfel> {
        (0..64)
            .map(|i| {
                let position = Vec3::new((i % 8) as f32, 0.0, (i / 8) as f32);
                SourceSurfel::disc(position, Vec3::new(0.0, 1.0, 0.0), 0.5, [0.5; 3], Material::Rock)
            })
            .collect()
    }

    fn cells(surfels: &[SourceSurfel]) -> Vec<(i32, i32)> {
        surfels.iter().map(|s| (s.position.x as i32, s.position.z as i32)).collect()
    }

    #[test]
    fn spreading_out_reorders_without_losing_surfels() {
        let mut spread = patch();
        SurfelAsset::spread_out(&mut spread, 0.5);
        let (mut before, mut after) = (cells(&patch()), cells(&spread));
        before.sort_unstable();
        after.sort_unstable();
        assert_eq!(before, after);
    }

    #[test]
    fn spreading_out_is_deterministic() {
        let (mut first, mut second) = (patch(), patch());
        SurfelAsset::spread_out(&mut first, 0.5);
        SurfelAsset::spread_out(&mut second, 0.5);
        assert_eq!(cells(&first), cells(&second));
    }

    #[test]
    fn spread_prefixes_cover_the_patch_evenly() {
        let widest_hole = |surfels: &[SourceSurfel]| {
            patch()
                .iter()
                .map(|p| surfels[..16].iter().map(|s| (s.position - p.position).length()).fold(f32::MAX, f32::min))
                .fold(0.0, f32::max)
        };
        let mut spread = patch();
        SurfelAsset::spread_out(&mut spread, 0.5);
        let (even, rows) = (widest_hole(&spread), widest_hole(&patch()));
        assert!(even <= 2.0, "{even}");
        assert!(rows >= 6.0, "{rows}");
    }
}
