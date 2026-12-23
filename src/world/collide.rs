//! Colliders: one shape per asset, instanced exactly like the surfels.
//!
//! Trees are tapered capsules taken from the skeleton they were skinned from,
//! boulders are radius maps measured from their own surfels, and the ruin is the
//! distance field it was sampled from. Everything answers one question, "how far
//! is this point from solid matter, and which way is out?", so walking, landing
//! on a branch and keeping the camera out of walls all share the same code.

use std::collections::HashMap;
use std::sync::Arc;

use crate::geometry::implicit::{FieldProgram, Vec3};
use super::asset::SourceSurfel;
use super::props::Crag;
use super::scatter::{rotate, unrotate, Instance};
use super::sunder::Cut;
use super::terrain::Terrain;
use super::tree::Skeleton;

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
/// Twigs thinner than this give way.
const SOLID_LIMB: f32 = 0.06;
const GRID_CELL: f32 = 8.0;

/// A capsule whose radius changes linearly along its length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limb {
    pub from: Vec3,
    pub to: Vec3,
    pub radii: (f32, f32),
    /// Sphere around everything growing out of this limb, twigs included;
    /// radius 0 for things that did not grow.
    pub burden: (Vec3, f32),
    /// Fraction of the whole tree that would come down with it.
    pub share: f32,
}

impl Limb {
    /// A plain post, not part of a tree.
    pub fn post(from: Vec3, to: Vec3, radius: f32) -> Self {
        Self { from, to, radii: (radius, radius), burden: (Vec3::ZERO, 0.0), share: 1.0 }
    }

    pub fn distance(&self, p: Vec3) -> f32 {
        let axis = self.to - self.from;
        let t = ((p - self.from).dot(axis) / axis.dot(axis).max(1.0e-9)).clamp(0.0, 1.0);
        (p - self.from - axis * t).length() - (self.radii.0 + (self.radii.1 - self.radii.0) * t)
    }
}

const STAR_COLUMNS: usize = 48;
const STAR_ROWS: usize = 24;

#[derive(Clone, Debug)]
pub enum Shape {
    Limbs(Vec<Limb>),
    /// Radius per direction (longitude by latitude) around a centre.
    Star { center: Vec3, radii: Vec<f32> },
    /// Axis-aligned boxes: centre and half extents.
    Boxes(Vec<(Vec3, Vec3)>),
    Field(FieldProgram),
    /// Bedded rock, exactly as its surfels were laid.
    Crag(Crag),
}

impl Shape {
    pub fn tree(skeleton: &Skeleton) -> Self {
        let joints = &skeleton.joints;
        // Children follow their parents, so one backward pass gathers subtrees.
        let mut low: Vec<Vec3> = joints.iter().map(|joint| joint.position).collect();
        let mut high = low.clone();
        let mut count = vec![1u32; joints.len()];
        for index in (1..joints.len()).rev() {
            let parent = joints[index].parent as usize;
            low[parent] = low[parent].min(low[index]);
            high[parent] = high[parent].max(high[index]);
            count[parent] += count[index];
        }
        Self::Limbs(
            joints
                .iter()
                .enumerate()
                .skip(1)
                .filter(|(_, joint)| joint.radius >= SOLID_LIMB && !joint.root)
                .map(|(index, joint)| {
                    let parent = &joints[joint.parent as usize];
                    Limb {
                        from: parent.position,
                        to: joint.position,
                        radii: (parent.radius, joint.radius),
                        // Leaves reach past the last joint.
                        burden: (low[index].lerp(high[index], 0.5), (high[index] - low[index]).length() * 0.5 + 0.45),
                        share: count[index] as f32 / joints.len() as f32,
                    }
                })
                .collect(),
        )
    }

    /// Measures how far the surface reaches in every direction from `center`.
    pub fn star(surfels: &[SourceSurfel], center: Vec3) -> Self {
        let mut radii = vec![0.0f32; STAR_COLUMNS * STAR_ROWS];
        for surfel in surfels {
            let d = surfel.position - center;
            let (column, row) = star_coordinates(d);
            let slot = (row as usize).min(STAR_ROWS - 1) * STAR_COLUMNS + column as usize % STAR_COLUMNS;
            radii[slot] = radii[slot].max(d.length());
        }
        // Directions no surfel fell into borrow from their neighbours.
        for _ in 0..STAR_COLUMNS {
            if radii.iter().all(|&radius| radius > 0.0) {
                break;
            }
            let before = radii.clone();
            for slot in (0..radii.len()).filter(|&slot| before[slot] == 0.0) {
                let (row, column) = (slot / STAR_COLUMNS, slot % STAR_COLUMNS);
                let known: Vec<f32> = [
                    row * STAR_COLUMNS + (column + 1) % STAR_COLUMNS,
                    row * STAR_COLUMNS + (column + STAR_COLUMNS - 1) % STAR_COLUMNS,
                    row.saturating_sub(1) * STAR_COLUMNS + column,
                    (row + 1).min(STAR_ROWS - 1) * STAR_COLUMNS + column,
                ]
                .into_iter()
                .map(|slot| before[slot])
                .filter(|&radius| radius > 0.0)
                .collect();
                if !known.is_empty() {
                    radii[slot] = known.iter().sum::<f32>() / known.len() as f32;
                }
            }
        }
        Self::Star { center, radii }
    }

    /// Signed distance in asset space; approximate, but exact at the surface.
    pub fn distance(&self, p: Vec3) -> f32 {
        match self {
            Self::Limbs(limbs) => limbs.iter().map(|limb| limb.distance(p)).fold(f32::INFINITY, f32::min),
            Self::Star { center, radii } => {
                let d = p - *center;
                let (column, row) = star_coordinates(d);
                let (u, v) = (column - 0.5 + STAR_COLUMNS as f32, (row - 0.5).clamp(0.0, STAR_ROWS as f32 - 1.0));
                let (iu, iv) = (u as usize, v as usize);
                let at = |du: usize, dv: usize| {
                    radii[(iv + dv).min(STAR_ROWS - 1) * STAR_COLUMNS + (iu + du) % STAR_COLUMNS]
                };
                let (fu, fv) = (u.fract(), v.fract());
                let low = at(0, 0) + (at(1, 0) - at(0, 0)) * fu;
                let high = at(0, 1) + (at(1, 1) - at(0, 1)) * fu;
                d.length() - (low + (high - low) * fv)
            }
            Self::Boxes(boxes) => boxes
                .iter()
                .map(|(center, half)| {
                    let q = (p - *center).abs() - *half;
                    q.max(Vec3::ZERO).length() + q.x.max(q.y).max(q.z).min(0.0)
                })
                .fold(f32::INFINITY, f32::min),
            Self::Crag(crag) => crag.distance(p),
            Self::Field(field) => field.sample(p).map_or(f32::INFINITY, |sample| sample.value),
        }
    }

    /// Bounding cylinder: horizontal reach, lowest and highest point.
    pub fn bounds(&self) -> (f32, f32, f32) {
        match self {
            Self::Limbs(limbs) => limbs.iter().fold((0.0, 0.0, 0.0), |(reach, low, high), limb| {
                let r = limb.radii.0.max(limb.radii.1);
                let flat = |p: Vec3| (p.x * p.x + p.z * p.z).sqrt() + r;
                (
                    flat(limb.from).max(flat(limb.to)).max(reach),
                    (limb.from.y.min(limb.to.y) - r).min(low),
                    (limb.from.y.max(limb.to.y) + r).max(high),
                )
            }),
            Self::Star { center, radii } => {
                let r = radii.iter().copied().fold(0.0, f32::max);
                ((center.x * center.x + center.z * center.z).sqrt() + r, center.y - r, center.y + r)
            }
            Self::Boxes(boxes) => boxes.iter().fold((0.0, 0.0, 0.0), |(reach, low, high), (center, half)| {
                let far = center.abs() + *half;
                (f32::max(reach, (far.x * far.x + far.z * far.z).sqrt()), f32::min(low, center.y - half.y), f32::max(high, center.y + half.y))
            }),
            Self::Crag(crag) => (crag.reach * 1.1, -1.2, crag.height + 0.3),
            Self::Field(_) => (6.5, -1.0, 7.0),
        }
    }

    /// Largest distance from any interior point worth sectioning.
    pub fn extent(&self) -> f32 {
        let (reach, low, high) = self.bounds();
        reach.max((high - low) * 0.6)
    }
}

/// Continuous (column, row) of a direction.
fn star_coordinates(d: Vec3) -> (f32, f32) {
    let length = d.length().max(1.0e-6);
    (
        (d.z.atan2(d.x) / std::f32::consts::TAU + 0.5) * STAR_COLUMNS as f32,
        (d.y / length).clamp(-1.0, 1.0).acos() / std::f32::consts::PI * STAR_ROWS as f32,
    )
}

#[derive(Debug)]
struct Body {
    shape: Shape,
    reach: f32,
    low: f32,
    high: f32,
}

#[derive(Clone, Copy, Debug)]
struct Item {
    position: Vec3,
    rotation: [f32; 4],
    scale: f32,
    body: u32,
    /// Index of the instance.
    id: u32,
}

/// A severed piece, once it lies still.
#[derive(Clone, Debug)]
pub struct Loose {
    pub instance: Instance,
    pub cuts: Vec<Cut>,
    pub key: usize,
    /// Pieces still in the air can be struck but not stood on.
    pub solid: bool,
}

/// A blade sweeping a fan: from `origin`, `reach` metres along every direction
/// between `forward` and `side`, turning towards +side.
#[derive(Clone, Copy, Debug)]
pub struct Blow {
    pub origin: Vec3,
    pub forward: Vec3,
    pub side: Vec3,
    pub reach: f32,
    /// The blade starts this far out; nonzero for a cut that travels.
    pub start: f32,
    /// Half the opening angle of the fan.
    pub spread: f32,
}

impl Blow {
    pub fn normal(&self) -> Vec3 {
        self.forward.cross(self.side).normalized_or(UP)
    }

    /// Direction the edge travels in at mid-swing.
    pub fn motion(&self) -> Vec3 {
        self.side
    }
}

/// Something a blow passes through.
#[derive(Clone, Debug)]
pub struct Target {
    pub instance: Instance,
    pub cuts: Vec<Cut>,
    /// Index of the scenery instance, unless `piece` is set.
    pub id: u32,
    pub piece: Option<usize>,
    pub limb: Option<usize>,
    /// Middle of the cut, in the world.
    pub hit: Vec3,
}

/// One placed shape, whether it stands where it was planted or fell there.
struct Obstacle<'a> {
    position: Vec3,
    rotation: [f32; 4],
    scale: f32,
    body: &'a Body,
    cuts: &'a [Cut],
    id: u32,
    piece: Option<&'a Loose>,
}

impl Obstacle<'_> {
    fn local(&self, p: Vec3) -> Vec3 {
        unrotate(self.rotation, p - self.position) / self.scale
    }

    /// Asset-space distance to what is left after all cuts.
    fn distance(&self, local: Vec3) -> f32 {
        self.cuts.iter().map(|cut| cut.distance(local)).fold(self.body.shape.distance(local), f32::max)
    }
}

/// Where a probe touches solid matter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    /// Unit direction out of the obstacle.
    pub normal: Vec3,
    /// How far to move along `normal` to separate.
    pub depth: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Colliders {
    bodies: Vec<Arc<Body>>,
    by_root: HashMap<u32, u32>,
    /// Sorted by grid cell; `starts[c]..starts[c + 1]` stand in cell c.
    items: Arc<Vec<Item>>,
    starts: Arc<Vec<u32>>,
    originals: Arc<Vec<Instance>>,
    side: usize,
    half: f32,
    max_reach: f32,
    /// Scenery that has been cut: what remains, or None when nothing does.
    altered: HashMap<u32, (Instance, Option<Vec<Cut>>)>,
    loose: Vec<Loose>,
}

impl Colliders {
    /// Registers (or replaces) the shape shared by all instances of `root`.
    pub fn set_shape(&mut self, root: u32, shape: Shape) {
        let (reach, low, high) = shape.bounds();
        let body = Arc::new(Body { shape, reach, low, high });
        match self.by_root.get(&root) {
            Some(&index) => self.bodies[index as usize] = body,
            None => {
                self.by_root.insert(root, self.bodies.len() as u32);
                self.bodies.push(body);
            }
        }
    }

    /// The shape of an asset; None for what can be walked through.
    pub fn solid(&self, root: u32) -> Option<&Shape> {
        self.by_root.get(&root).map(|&body| &self.bodies[body as usize].shape)
    }

    pub fn shape(&self, root: u32) -> &Shape {
        &self.bodies[self.by_root[&root] as usize].shape
    }

    /// How far a kind of thing reaches from its origin; 0 if it is not solid.
    pub fn reach(&self, root: u32) -> f32 {
        self.by_root.get(&root).map_or(0.0, |&body| self.bodies[body as usize].shape.extent())
    }

    /// Replaces what is left of a scenery instance; None removes it.
    pub fn set_cuts(&mut self, id: u32, instance: Instance, cuts: Option<Vec<Cut>>) {
        self.altered.insert(id, (instance, cuts));
    }

    pub fn is_cut(&self, id: u32) -> bool {
        self.altered.contains_key(&id)
    }

    /// Forgets that a scenery instance was ever cut.
    pub fn mend(&mut self, id: u32) {
        self.altered.remove(&id);
    }

    /// What a scenery instance looks like now.
    pub fn altered(&self) -> impl Iterator<Item = (u32, &Instance)> {
        self.altered.iter().map(|(&id, (instance, _))| (id, instance))
    }

    pub fn set_loose(&mut self, loose: Vec<Loose>) {
        self.loose = loose;
    }

    pub fn move_loose(&mut self, key: usize, instance: Instance, solid: bool) {
        if let Some(loose) = self.loose.iter_mut().find(|loose| loose.key == key) {
            (loose.instance, loose.solid) = (instance, solid);
        }
    }

    /// Sorts every solid instance into a uniform grid over the world.
    pub fn place(&mut self, instances: &[Instance], world_size: f32) {
        self.half = world_size * 0.5;
        self.side = (world_size / GRID_CELL).ceil().max(1.0) as usize;
        self.max_reach = 0.0;
        let mut keyed: Vec<(u32, Item)> = Vec::new();
        for (id, instance) in instances.iter().enumerate() {
            let Some(&body) = self.by_root.get(&instance.root) else { continue };
            let [x, y, z] = instance.position;
            self.max_reach = self.max_reach.max(self.bodies[body as usize].reach * instance.scale);
            let cell = self.cell(z) * self.side + self.cell(x);
            keyed.push((cell as u32, Item {
                position: Vec3::new(x, y, z),
                rotation: instance.rotation,
                scale: instance.scale,
                body,
                id: id as u32,
            }));
        }
        keyed.sort_by_key(|(cell, _)| *cell);
        let mut starts = vec![0; self.side * self.side + 1];
        for (cell, _) in &keyed {
            starts[*cell as usize + 1] += 1;
        }
        for cell in 1..starts.len() {
            starts[cell] += starts[cell - 1];
        }
        self.starts = Arc::new(starts);
        self.items = Arc::new(keyed.into_iter().map(|(_, item)| item).collect());
        self.originals = Arc::new(instances.to_vec());
    }

    fn cell(&self, coordinate: f32) -> usize {
        (((coordinate + self.half) / GRID_CELL).max(0.0) as usize).min(self.side - 1)
    }

    /// Whatever has its bounding cylinder within `margin` of p.
    fn near(&self, p: Vec3, margin: f32) -> impl Iterator<Item = Obstacle<'_>> {
        let span = self.max_reach + margin;
        let range = |c: f32| if self.side == 0 { (1, 0) } else { (self.cell(c - span), self.cell(c + span)) };
        let ((low_x, high_x), (low_z, high_z)) = (range(p.x), range(p.z));
        let standing = (low_z..=high_z)
            .flat_map(move |z| {
                let row = z * self.side;
                &self.items[self.starts[row + low_x] as usize..self.starts[row + high_x + 1] as usize]
            })
            .filter_map(|item| {
                let body = &*self.bodies[item.body as usize];
                let cuts: &[Cut] = match self.altered.get(&item.id) {
                    None => &[],
                    Some((_, cuts)) => cuts.as_deref()?,
                };
                Some(Obstacle { position: item.position, rotation: item.rotation, scale: item.scale, body, cuts, id: item.id, piece: None })
            });
        let loose = self.loose.iter().filter_map(|loose| {
            let [x, y, z] = loose.instance.position;
            let body = &*self.bodies[*self.by_root.get(&loose.instance.root)? as usize];
            Some(Obstacle {
                position: Vec3::new(x, y, z),
                rotation: loose.instance.rotation,
                scale: loose.instance.scale,
                body,
                cuts: &loose.cuts,
                id: u32::MAX,
                piece: Some(loose),
            })
        });
        standing.chain(loose).filter(move |thing| {
            let d = p - thing.position;
            let body = thing.body;
            if thing.piece.is_some() {
                // Fallen pieces lie at any angle.
                let radius = body.reach.max(body.high).max(-body.low) * 1.45 * thing.scale + margin;
                return d.dot(d) < radius * radius;
            }
            let reach = body.reach * thing.scale + margin;
            // Tilted instances may poke out of the upright cylinder a little.
            let slack = margin + 0.35 * body.reach * thing.scale;
            d.x * d.x + d.z * d.z < reach * reach
                && d.y > body.low * thing.scale - slack
                && d.y < body.high * thing.scale + slack
        })
    }

    /// The deepest contact of a sphere with anything but the ground.
    pub fn touch(&self, center: Vec3, radius: f32) -> Option<Contact> {
        self.deepest(center, radius, |loose| loose.solid)
    }

    /// The same for one of the loose pieces, which must not feel itself.
    pub fn touch_piece(&self, center: Vec3, radius: f32, key: usize) -> Option<Contact> {
        self.deepest(center, radius, |loose| loose.key != key)
    }

    fn deepest(&self, center: Vec3, radius: f32, counts: impl Fn(&Loose) -> bool) -> Option<Contact> {
        let mut deepest: Option<Contact> = None;
        for thing in self.near(center, radius).filter(|thing| thing.piece.is_none_or(&counts)) {
            let local = thing.local(center);
            let distance = thing.distance(local);
            if distance * thing.scale >= radius {
                continue;
            }
            let step = 0.01;
            let slope = |axis: Vec3| (thing.distance(local + axis * step) - thing.distance(local - axis * step)) / (2.0 * step);
            let gradient = Vec3::new(slope(Vec3::new(1.0, 0.0, 0.0)), slope(UP), slope(Vec3::new(0.0, 0.0, 1.0)));
            let steepness = gradient.length().max(0.2);
            let depth = radius - distance * thing.scale / steepness;
            if depth > deepest.map_or(0.0, |contact| contact.depth) {
                deepest = Some(Contact { normal: rotate(thing.rotation, gradient.normalized_or(UP)), depth });
            }
        }
        deepest
    }

    /// Conservative distance to the nearest obstacle or the ground, up to `limit`.
    pub fn clearance(&self, terrain: &Terrain, p: Vec3, limit: f32) -> f32 {
        let (height, gx, gz) = terrain.surface(p.x, p.z);
        let ground = (p.y - height.max(0.0)) / (1.0 + gx * gx + gz * gz).sqrt();
        let ground = ground.max(terrain.sand.cave.room(p));
        self.near(p, limit)
            .filter(|thing| thing.piece.is_none_or(|loose| loose.solid))
            .map(|thing| thing.distance(thing.local(p)) * thing.scale)
            .fold(ground.min(limit), f32::min)
    }

    /// Everything the blade passes through, nearest first.
    pub fn strike(&self, blow: &Blow) -> Vec<Target> {
        const SPOKES: i32 = 34;
        let mut targets: Vec<(f32, Target)> = Vec::new();
        let step = 0.06;
        for thing in self.near(blow.origin, blow.reach) {
            // Per limb: how often it was sampled inside, and where.
            let mut hits: HashMap<Option<usize>, (f32, Vec3)> = HashMap::new();
            for spoke in -SPOKES..=SPOKES {
                let angle = spoke as f32 / SPOKES as f32 * blow.spread;
                let ray = blow.forward * angle.cos() + blow.side * angle.sin();
                let mut along = blow.start.max(0.25);
                while along < blow.reach {
                    let local = thing.local(blow.origin + ray * along);
                    let distance = thing.distance(local);
                    if distance < 0.0 {
                        let limb = match &thing.body.shape {
                            Shape::Limbs(limbs) => (0..limbs.len()).min_by(|&a, &b| limbs[a].distance(local).total_cmp(&limbs[b].distance(local))),
                            _ => None,
                        };
                        let hit = hits.entry(limb).or_insert((0.0, Vec3::ZERO));
                        *hit = (hit.0 + 1.0, hit.1 + local);
                    }
                    along += (distance * thing.scale * 0.7).max(step);
                }
            }
            // The limb closest to the root brings everything else down with it.
            let share = |limb: &Option<usize>| match (&thing.body.shape, limb) {
                (Shape::Limbs(limbs), Some(index)) => limbs[*index].share,
                _ => 1.0,
            };
            let Some((limb, (count, sum))) = hits.into_iter().max_by(|a, b| share(&a.0).total_cmp(&share(&b.0))) else { continue };
            let hit = thing.position + rotate(thing.rotation, sum / count) * thing.scale;
            let instance = match thing.piece {
                Some(loose) => loose.instance,
                None => self.altered.get(&thing.id).map_or_else(|| self.original(thing.id), |(instance, _)| *instance),
            };
            targets.push(((hit - blow.origin).length(), Target {
                instance,
                cuts: thing.cuts.to_vec(),
                id: thing.id,
                piece: thing.piece.map(|loose| loose.key),
                limb,
                hit,
            }));
        }
        targets.sort_by(|a, b| a.0.total_cmp(&b.0));
        targets.into_iter().map(|(_, target)| target).collect()
    }

    /// A scenery instance as planted.
    pub fn original(&self, id: u32) -> Instance {
        self.originals[id as usize]
    }

    /// How far a sphere travels from `origin` along `direction` before it hits
    /// something, at most `reach`.
    pub fn sweep(&self, terrain: &Terrain, origin: Vec3, direction: Vec3, radius: f32, reach: f32) -> f32 {
        let mut travelled = 0.0;
        for _ in 0..48 {
            let free = self.clearance(terrain, origin + direction * travelled, 2.0) - radius;
            if free < 0.01 {
                break;
            }
            // Radius maps overestimate on slanted faces, so never take the full step.
            travelled += (free * 0.75).max(0.02);
            if travelled >= reach {
                return reach;
            }
        }
        travelled.min(reach)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{props, tree::Species};

    fn single(shape: Shape, instance: Instance) -> Colliders {
        let mut colliders = Colliders::default();
        colliders.set_shape(instance.root, shape);
        colliders.place(&[instance], 256.0);
        colliders
    }

    #[test]
    fn pushing_out_of_a_scaled_and_turned_trunk_ends_at_its_surface() {
        let limb = Limb { radii: (0.4, 0.2), ..Limb::post(Vec3::ZERO, Vec3::new(0.0, 6.0, 0.0), 0.4) };
        let instance = Instance::new(Vec3::new(10.0, 3.0, -20.0), 1.1, 2.0, 4, 0);
        let colliders = single(Shape::Limbs(vec![limb]), instance);
        let mut p = Vec3::new(10.5, 9.0, -20.0);
        let contact = colliders.touch(p, 0.3).unwrap();
        assert!(contact.normal.x > 0.95, "{contact:?}");
        p = p + contact.normal * (contact.depth + 1.0e-3);
        assert!(colliders.touch(p, 0.3).is_none_or(|contact| contact.depth < 0.01));
        // Halfway up, a doubled trunk is 0.6 m thick.
        assert!((p.x - 10.0 - 0.9).abs() < 0.03, "{}", p.x);
        assert!(colliders.touch(Vec3::new(14.0, 9.0, -20.0), 0.3).is_none());
    }

    #[test]
    fn boulders_collide_where_their_surfels_are() {
        let surfels = props::rock(3, 8000);
        let colliders = single(Shape::star(&surfels, Vec3::ZERO), Instance::new(Vec3::ZERO, 0.0, 1.0, 0, 0));
        for surfel in surfels.iter().step_by(97) {
            let outside = surfel.position + surfel.normal * 0.35;
            let inside = surfel.position * 0.8;
            assert!(colliders.touch(outside, 0.05).is_none(), "{outside:?}");
            assert!(colliders.touch(inside, 0.05).is_some());
        }
    }

    #[test]
    fn an_oak_blocks_a_walker_and_a_camera_ray() {
        let skeleton = Skeleton::grow(Species::Oak, 3);
        let shape = Shape::tree(&skeleton);
        let Shape::Limbs(limbs) = &shape else { unreachable!() };
        assert!((10..2_000).contains(&limbs.len()), "{}", limbs.len());
        let terrain = Terrain::flat(64, 256.0, 2.0);
        let colliders = single(shape, Instance::new(Vec3::new(0.0, 2.0, 0.0), 0.0, 1.0, 0, 0));
        assert!(colliders.touch(Vec3::new(0.1, 3.0, 0.0), 0.3).is_some());
        let eye = Vec3::new(-6.0, 3.2, 0.0);
        let hit = colliders.sweep(&terrain, eye, Vec3::new(1.0, 0.0, 0.0), 0.2, 12.0);
        assert!((4.0..6.0).contains(&hit), "{hit}");
        assert_eq!(colliders.sweep(&terrain, eye, Vec3::new(-1.0, 0.0, 0.0), 0.2, 12.0), 12.0);
        let down = colliders.sweep(&terrain, eye, -UP, 0.2, 12.0);
        assert!((down - 1.0).abs() < 0.2, "{down}");
    }

    #[test]
    fn an_empty_world_has_no_obstacles() {
        assert!(Colliders::default().touch(Vec3::ZERO, 1.0).is_none());
    }
}
