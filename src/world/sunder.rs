//! Cutting things in two, and what the halves do next.
//!
//! No geometry is rebuilt. A cut is a half-space (optionally bounded by a
//! sphere, so that lopping one bough leaves the rest of the crown alone) in the
//! asset's own space. Both halves keep drawing the same cluster tree and each
//! discards the surfels on the other's side. Only the fresh cross-section is
//! new: a few thousand surfels sampled where the plane passes through solid.

use crate::geometry::implicit::Vec3;
use super::asset::{ClusterNode, Material, SourceSurfel, SurfelAsset};
use super::collide::{Blow, Colliders, Loose, Shape, Target};
use super::noise::{fbm3, smoothstep, Rng};
use super::scatter::{rotate, unrotate, Instance};
use super::scenes::{AssetSlot, World};
use super::terrain::{lattice_noise, Terrain};

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
/// Cut records and cross-sections a world sets room aside for.
pub const MAX_CUTS: usize = 512;
pub const MAX_CAPS: usize = 56;
pub const CAP_SURFELS: usize = 2600;
/// Moving instances the cutting may add on top of the character.
pub const MAX_LOOSE_INSTANCES: usize = 200;
const MAX_PIECES: usize = 28;
const MAX_CHIPS: usize = 60;
const MAX_CUTS_PER_PIECE: usize = 12;
const EVERYWHERE: f32 = 1.0e6;
const GRAVITY: f32 = 9.8;

/// One side of a cut, in asset space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cut {
    pub normal: Vec3,
    pub offset: f32,
    pub center: Vec3,
    pub radius: f32,
    /// Keep the severed region, or everything but it.
    pub inside: bool,
    /// Stone breaks along the plane rather than parting cleanly.
    pub rough: bool,
}

impl Cut {
    /// Signed distance to the kept side; negative means kept.
    pub fn distance(&self, p: Vec3) -> f32 {
        let region = (self.offset - self.normal.dot(p) + if self.rough { crack(p) } else { 0.0 })
            .max((p - self.center).length() - self.radius);
        if self.inside { region } else { -region }
    }

    /// Cut records travel to the GPU disguised as cluster nodes, which saves a
    /// buffer binding; `Clip` in scene.wesl reads them back.
    fn encode(&self) -> ClusterNode {
        ClusterNode {
            center: [self.normal.x, self.normal.y, self.normal.z],
            bound_radius: self.offset,
            origin: [self.center.x, self.center.y, self.center.z],
            extent: self.radius,
            surfel_offset: u32::from(self.inside),
            child_offset: u32::from(self.rough),
            ..ClusterNode::default()
        }
    }
}

/// Relief of a broken face; `crack` in scene.wesl is the same function.
pub fn crack(p: Vec3) -> f32 {
    0.05 * lattice_noise((p.x + 0.7 * p.y) * 3.1, (p.z - 0.6 * p.y) * 3.1, 77).0
}

/// A change to what the renderer has uploaded.
pub enum Edit {
    Instance(u32, Instance),
    Node(u32, ClusterNode),
    Asset(AssetSlot, SurfelAsset),
    /// Words of the sand's grid, and where they go.
    Sand(u32, Vec<u32>),
}

#[derive(Clone, Debug)]
struct Piece {
    instance: Instance,
    cuts: Vec<Cut>,
    /// Cross-sections glued to this piece.
    caps: Vec<Instance>,
    /// Centre of mass in asset space, unscaled.
    middle: Vec3,
    /// Contact spheres relative to the centre of mass, in metres.
    supports: Vec<(Vec3, f32)>,
    /// Squared radius of gyration.
    inertia: f32,
    position: Vec3,
    velocity: Vec3,
    spin: Vec3,
    still: f32,
    age: f32,
    floats: bool,
    /// Where it was severed, and how deep each support was buried there.
    began: Vec3,
    slack: Vec<f32>,
    chip: bool,
}

impl Piece {
    fn asleep(&self) -> bool {
        self.still > 0.6
    }

    fn place(&mut self) {
        let corner = self.position - rotate(self.instance.rotation, self.middle) * self.instance.scale;
        self.instance.position = [corner.x, corner.y, corner.z];
        for cap in &mut self.caps {
            (cap.position, cap.rotation, cap.scale) = (self.instance.position, self.instance.rotation, self.instance.scale);
        }
    }

    fn push(&mut self, arm: Vec3, impulse: Vec3) {
        self.velocity = self.velocity + impulse;
        self.spin = self.spin + arm.cross(impulse) / self.inertia;
    }

    /// The strongest contact of a support sphere: (depth, normal).
    fn contact(&self, p: Vec3, radius: f32, key: usize, terrain: &Terrain, colliders: &Colliders) -> (f32, Vec3) {
        let (height, gx, gz) = terrain.surface(p.x, p.z);
        let up = Vec3::new(-gx, 1.0, -gz).normalized_or(UP);
        let ground = ((height - p.y) * up.y + radius, up);
        if self.chip {
            return ground;
        }
        colliders.touch_piece(p, radius, key).filter(|touch| touch.depth > ground.0).map_or(ground, |touch| (touch.depth, touch.normal))
    }

    fn step(&mut self, dt: f32, key: usize, terrain: &Terrain, colliders: &Colliders, sea: f32) {
        self.age += dt;
        self.velocity.y -= GRAVITY * dt;
        self.position = self.position + self.velocity * dt;
        let q = self.instance.rotation;
        let w = Vec3::new(q[0], q[1], q[2]);
        let turn = self.spin * q[3] + self.spin.cross(w);
        let turned = [q[0] + 0.5 * dt * turn.x, q[1] + 0.5 * dt * turn.y, q[2] + 0.5 * dt * turn.z, q[3] - 0.5 * dt * self.spin.dot(w)];
        let length = turned.iter().map(|c| c * c).sum::<f32>().sqrt();
        self.instance.rotation = turned.map(|c| c / length);

        let mut correction = Vec3::ZERO;
        let mut wet = 0;
        // Boulders start out half buried and freshly cut faces touch: whatever
        // overlapped at first is let go as the piece moves away.
        let settled = (1.0 - (self.position - self.began).length() / 1.2).max(0.0);
        for index in 0..self.supports.len() {
            let (local, radius) = self.supports[index];
            let arm = rotate(self.instance.rotation, local);
            let p = self.position + arm;
            if p.y < sea {
                wet += 1;
            }
            let (depth, normal) = self.contact(p, radius, key, terrain, colliders);
            let depth = depth - self.slack.get(index).map_or(0.0, |slack| slack * settled);
            if depth <= 0.0 {
                continue;
            }
            let speed = self.velocity + self.spin.cross(arm);
            let closing = speed.dot(normal);
            if closing < 0.0 {
                let bounce = if closing < -1.5 { 1.22 } else { 1.0 };
                let lever = arm.cross(normal);
                let strength = -bounce * closing / (1.0 + lever.dot(lever) / self.inertia);
                self.push(arm, normal * strength);
                let slide = speed - normal * closing;
                let sliding = slide.length();
                if sliding > 1.0e-4 {
                    let along = slide / sliding;
                    let lever = arm.cross(along);
                    let grip = (sliding / (1.0 + lever.dot(lever) / self.inertia)).min(0.65 * strength);
                    self.push(arm, along * -grip);
                }
            }
            let lift = normal * (depth.min(0.25) * 0.35);
            if lift.dot(lift) > correction.dot(correction) {
                correction = lift;
            }
        }
        self.position = self.position + correction;
        if wet > 0 {
            let share = wet as f32 / self.supports.len() as f32;
            self.velocity.y += share * dt * if self.floats { GRAVITY * 2.0 } else { GRAVITY * 0.35 };
            let drag = (-2.2 * share * dt).exp();
            self.velocity = self.velocity * drag;
            self.spin = self.spin * drag;
        }
        self.spin = self.spin * (-0.35 * dt).exp();
        let quiet = self.velocity.length() + self.spin.length() * self.inertia.sqrt();
        self.still = if quiet < 0.28 { self.still + dt } else { 0.0 };
        if self.still > 0.2 {
            self.velocity = self.velocity * 0.9;
            self.spin = self.spin * 0.9;
        }
        self.place();
    }
}

/// Everything that has been cut since the world was built.
pub struct Sunder {
    pub colliders: Colliders,
    pieces: Vec<Piece>,
    /// Cross-sections on scenery that stayed where it was.
    stumps: Vec<Instance>,
    edits: Vec<Edit>,
    /// Scenery that differs from the world as built, oldest first.
    touched: Vec<u32>,
    /// Trees still quivering from a blow, and for how long already.
    shaking: Vec<(u32, f32)>,
    cut_base: u32,
    cap_slots: Vec<AssetSlot>,
    /// Record runs and cross-sections handed out during the current blow.
    claimed: Vec<u32>,
    /// Runs and cross-sections held by others (the wreck) until a restore.
    lent: Vec<u32>,
    lent_roots: Vec<u32>,
    /// Pebbles to throw when stone breaks.
    rubble: Vec<u32>,
    rng: Rng,
    clock: f32,
}

impl Sunder {
    pub fn new(world: &World) -> Self {
        Self {
            colliders: world.colliders.clone(),
            pieces: Vec::new(),
            stumps: Vec::new(),
            edits: Vec::new(),
            touched: Vec::new(),
            shaking: Vec::new(),
            cut_base: world.cut_base,
            cap_slots: world.cap_slots.clone(),
            claimed: Vec::new(),
            lent: Vec::new(),
            lent_roots: Vec::new(),
            rubble: world.assets.iter().filter(|asset| asset.name == "rock").map(|asset| asset.root).collect(),
            rng: Rng::new(0xC07),
            clock: 0.0,
        }
    }

    /// Puts everything back together.
    pub fn restore(&mut self, world: &World) {
        let touched = std::mem::take(&mut self.touched);
        let mut edits = std::mem::take(&mut self.edits);
        edits.extend(touched.into_iter().map(|id| Edit::Instance(id, world.instances[id as usize])));
        *self = Self { edits, ..Self::new(world) };
    }

    pub fn is_cut(&self, id: u32) -> bool {
        self.colliders.is_cut(id)
    }

    pub fn edits(&mut self) -> Vec<Edit> {
        std::mem::take(&mut self.edits)
    }

    pub fn pieces(&self) -> usize {
        self.pieces.iter().filter(|piece| !piece.chip).count()
    }

    pub fn instances(&self) -> impl Iterator<Item = Instance> + '_ {
        self.pieces
            .iter()
            .flat_map(|piece| std::iter::once(piece.instance).chain(piece.caps.iter().copied()))
            .chain(self.stumps.iter().copied())
            .take(MAX_LOOSE_INSTANCES)
    }

    pub fn update(&mut self, dt: f32, terrain: &Terrain, sea: f32) {
        self.clock += dt;
        let steps = (dt * 120.0).ceil().clamp(1.0, 12.0);
        for index in 0..self.pieces.len() {
            let piece = &mut self.pieces[index];
            if piece.asleep() {
                continue;
            }
            for _ in 0..steps as usize {
                piece.step(dt / steps, index, terrain, &self.colliders, sea);
            }
            if !piece.chip {
                self.colliders.move_loose(index, piece.instance, piece.asleep());
            }
        }
        let before = self.pieces.len();
        self.pieces.retain(|piece| !piece.chip || piece.age < 9.0);
        if self.pieces.len() != before {
            self.refresh_loose();
        }
        // Leaves rain from where the crown was, then the air clears.
        let mut shaking = std::mem::take(&mut self.shaking);
        for (id, age) in &mut shaking {
            *age += dt;
            let Some((_, instance)) = self.colliders.altered().find(|(other, _)| other == id) else { continue };
            let share = (smoothstep(0.0, 0.7, *age) * smoothstep(11.0, 4.0, *age) * 255.0) as u32;
            self.edits.push(Edit::Instance(*id, Instance { flags: instance.flags | share << Instance::SHAKE_SHIFT, ..*instance }));
        }
        shaking.retain(|(_, age)| *age < 11.0);
        self.shaking = shaking;
    }

    /// Resting pieces are solid again: they can be climbed, and cut again.
    fn refresh_loose(&mut self) {
        let loose = self
            .pieces
            .iter()
            .enumerate()
            .filter(|(_, piece)| !piece.chip)
            .map(|(index, piece)| Loose { instance: piece.instance, cuts: piece.cuts.clone(), key: index, solid: piece.asleep() })
            .collect();
        self.colliders.set_loose(loose);
    }

    /// Sweeps a blade through a fan and parts whatever it passes through.
    /// Returns where it bit.
    pub fn strike(&mut self, world: &World, blow: &Blow) -> Vec<Vec3> {
        self.refresh_loose();
        self.strike_except(world, blow, &mut Vec::new())
    }

    /// As [`Self::strike`], but passes over scenery in `spared` and adds what
    /// it hits, so that a cut travelling outwards parts everything just once.
    pub fn strike_except(&mut self, world: &World, blow: &Blow, spared: &mut Vec<u32>) -> Vec<Vec3> {
        self.refresh_loose();
        let targets = self.colliders.strike(blow);
        let mut bites = Vec::new();
        let fresh = targets.into_iter().filter(|target| target.piece.is_some() || !spared.contains(&target.id));
        for target in fresh.take(5).collect::<Vec<_>>() {
            if target.piece.is_none() {
                spared.push(target.id);
            }
            if self.part(blow, &target) {
                bites.push(target.hit);
            }
        }
        if !bites.is_empty() {
            self.refresh_loose();
            for index in 0..self.pieces.len() {
                let piece = &self.pieces[index];
                if piece.slack.is_empty() && !piece.chip {
                    let slack = piece
                        .supports
                        .iter()
                        .map(|&(local, radius)| piece.contact(piece.position + rotate(piece.instance.rotation, local), radius, index, &world.terrain, &self.colliders).0.max(0.0))
                        .collect();
                    self.pieces[index].slack = slack;
                }
            }
        }
        bites
    }

    fn part(&mut self, blow: &Blow, target: &Target) -> bool {
        self.claimed.clear();
        if let Some(index) = target.piece {
            // Awake pieces are never tidied away.
            self.pieces[index].still = 0.0;
        }
        let (instance, existing) = match target.piece {
            Some(index) => (self.pieces[index].instance, self.pieces[index].cuts.clone()),
            None => (target.instance, target.cuts.clone()),
        };
        if existing.len() + 1 >= MAX_CUTS_PER_PIECE {
            return false;
        }
        let shape = self.colliders.shape(instance.root).clone();
        let to_local = |v: Vec3| unrotate(instance.rotation, v);
        let origin = Vec3::new(instance.position[0], instance.position[1], instance.position[2]);
        let hit = to_local(target.hit - origin) / instance.scale;
        let mut normal = to_local(blow.normal());
        let mut bound = (Vec3::ZERO, EVERYWHERE);
        let mut kind = match &shape {
            Shape::Limbs(_) => Substance::Wood,
            _ => Substance::Stone,
        };
        let mut felled = true;
        match (&shape, target.limb) {
            (Shape::Limbs(limbs), Some(index)) if limbs[index].burden.1 > 0.0 => {
                let limb = &limbs[index];
                let along = (limb.to - limb.from).normalized_or(UP);
                let toward = (limb.burden.0 - hit).normalized_or(along);
                if normal.dot(along) < 0.0 {
                    normal = -normal;
                }
                // Wood is cut across, not split along its whole length.
                let square = (0.75 - normal.dot(along)).max(0.0);
                normal = (normal + along * square * 1.6 + toward * 0.25).normalized_or(along);
                felled = limb.share > 0.4;
                if !felled {
                    bound = limb.burden;
                }
            }
            (Shape::Limbs(_), _) => {
                // Lanterns.
                kind = Substance::Stone;
                normal = lift(normal);
            }
            (Shape::Boxes(_), _) => {
                kind = Substance::Wood;
                normal = lift(normal);
            }
            (Shape::Field(_) | Shape::Crag(_), _) => normal = lift(normal),
            (Shape::Star { .. }, _) if normal.y < 0.0 => normal = -normal,
            _ => {}
        }
        let severed = Cut {
            normal, offset: normal.dot(hit), center: bound.0, radius: bound.1, inside: true, rough: kind == Substance::Stone,
        };
        let with = |cut: Cut| existing.iter().copied().chain([cut]).collect::<Vec<_>>();
        let (away, stays) = (with(severed), with(Cut { inside: false, ..severed }));
        let Some(top) = solid(&shape, &away, instance.scale) else { return false };
        let bottom = solid(&shape, &stays, instance.scale);

        let cap = self.cross_section(&shape, &existing, &severed, hit, target.limb, kind);
        let face = |cuts: u32| cap.map(|root| Instance { root, cuts, flags: Instance::MOVING | clipped(cuts), ..instance });
        // The cap must respect earlier cuts, but not be clipped by its own.
        let earlier = if existing.is_empty() { 0 } else { self.record(&existing) };

        // Scenery that merely lost a limb stays put. Boulders have no roots.
        let rooted = target.piece.is_none() && !matches!(shape, Shape::Star { .. });
        let push = blow.motion() * 0.9;
        let mut old_caps = target.piece.map(|index| std::mem::take(&mut self.pieces[index].caps)).unwrap_or_default();
        if target.piece.is_none() {
            // Cross-sections of a stump that is cut again go with their side.
            let (mine, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.stumps)
                .into_iter()
                .partition(|cap| cap.position == instance.position && cap.rotation == instance.rotation);
            self.stumps = others;
            old_caps = mine;
        }
        let away_index = self.record(&away);
        let stays_index = self.record(&stays);
        let regroup = |caps: &[Instance], cuts: u32| -> Vec<Instance> {
            caps.iter().map(|cap| Instance { cuts, flags: cap.flags | Instance::CUT, ..*cap }).collect()
        };

        let mut upper = assemble(&instance, away, away_index, &top, kind);
        upper.caps = regroup(&old_caps, away_index);
        upper.caps.extend(face(earlier));
        let across = rotate(instance.rotation, normal);
        upper.velocity = push + across * 0.5;
        upper.spin = UP.cross(blow.motion()) * if felled && kind == Substance::Wood { 0.38 } else { 0.8 };

        if rooted {
            let mut stump = Instance { cuts: stays_index, flags: instance.flags | Instance::CUT, ..instance };
            if felled {
                stump.flags &= !Instance::LEAFY;
            }
            if instance.flags & Instance::LEAFY != 0 {
                self.shaking.retain(|(id, _)| *id != target.id);
                self.shaking.push((target.id, 0.0));
            }
            self.touch(target.id, stump);
            self.colliders.set_cuts(target.id, stump, Some(stays));
            self.stumps.extend(regroup(&old_caps, stays_index));
            self.stumps.extend(face(earlier));
        } else {
            if target.piece.is_none() {
                self.touch(target.id, Instance { flags: instance.flags | Instance::HIDDEN, ..instance });
                self.colliders.set_cuts(target.id, instance, None);
            }
            if let Some(bottom) = &bottom {
                let mut lower = assemble(&instance, stays, stays_index, bottom, kind);
                lower.caps = regroup(&old_caps, stays_index);
                lower.caps.extend(face(earlier));
                lower.velocity = across * -0.5;
                lower.spin = UP.cross(across) * -0.5;
                self.pieces.push(lower);
            }
        }
        match target.piece {
            Some(index) => self.pieces[index] = upper,
            None => self.pieces.push(upper),
        }
        if self.pieces() > MAX_PIECES {
            self.forget_oldest(self.pieces() - MAX_PIECES);
        }
        if kind == Substance::Stone && !matches!(shape, Shape::Boxes(_)) {
            self.throw_rubble(target.hit, blow.motion(), (top.reach * 0.12).clamp(0.02, 0.11));
        }
        true
    }

    fn touch(&mut self, id: u32, instance: Instance) {
        if !self.touched.contains(&id) {
            self.touched.push(id);
        }
        self.edits.push(Edit::Instance(id, instance));
    }

    /// Everything on screen that may refer to cut records or cross-sections.
    fn holders(&self) -> impl Iterator<Item = &Instance> {
        self.pieces
            .iter()
            .flat_map(|piece| std::iter::once(&piece.instance).chain(&piece.caps))
            .chain(&self.stumps)
            .chain(self.colliders.altered().map(|(_, instance)| instance))
    }

    /// Uploads a run of cut records; the result packs its place and length.
    fn record(&mut self, cuts: &[Cut]) -> u32 {
        let first = loop {
            let mut taken = [false; MAX_CUTS];
            let held = self.holders().filter(|holder| holder.flags & Instance::CUT != 0).map(|holder| holder.cuts);
            for run in held.chain(self.lent.iter().copied()).chain(self.claimed.iter().copied().filter(|run| run >> 26 != 0)) {
                let start = ((run & 0x3ff_ffff) - self.cut_base) as usize;
                taken[start..start + (run >> 26) as usize].fill(true);
            }
            if let Some(first) = (0..=MAX_CUTS - cuts.len()).find(|&first| taken[first..first + cuts.len()].iter().all(|taken| !taken)) {
                break first as u32 + self.cut_base;
            }
            self.make_room();
        };
        for (index, cut) in cuts.iter().enumerate() {
            self.edits.push(Edit::Node(first + index as u32, cut.encode()));
        }
        let run = first | (cuts.len() as u32) << 26;
        self.claimed.push(run);
        run
    }

    /// Uploads cut records for something that is not scenery, to be kept.
    pub(super) fn lend(&mut self, cuts: &[Cut]) -> u32 {
        let run = self.record(cuts);
        self.lent.push(run);
        run
    }

    /// As [`Self::lend`], for a cross-section. Returns its root.
    pub(super) fn lend_cap(&mut self, asset: SurfelAsset) -> u32 {
        let slot = self.free_cap();
        let root = slot.root;
        self.edits.push(Edit::Asset(slot, asset));
        self.lent_roots.push(root);
        root
    }

    fn free_cap(&mut self) -> AssetSlot {
        loop {
            let used: Vec<u32> = self.holders().map(|holder| holder.root).chain(self.lent_roots.iter().copied()).collect();
            if let Some(slot) = self.cap_slots.iter().find(|slot| !used.contains(&slot.root)) {
                return slot.clone();
            }
            self.make_room();
        }
    }

    /// Drops old debris, or failing that lets the oldest wound heal.
    fn make_room(&mut self) {
        if self.forget_oldest(4) > 0 {
            return;
        }
        if self.touched.is_empty() {
            for piece in &mut self.pieces {
                piece.still = 1.0;
            }
        } else {
            let id = self.touched.remove(0);
            let original = self.colliders.original(id);
            self.colliders.mend(id);
            self.stumps.retain(|cap| cap.position != original.position);
            self.shaking.retain(|(other, _)| *other != id);
            self.edits.push(Edit::Instance(id, original));
        }
    }

    /// Removes up to `count` pieces that have come to rest.
    fn forget_oldest(&mut self, count: usize) -> usize {
        let mut dropped = 0;
        for piece in &mut self.pieces {
            if dropped < count && !piece.chip && piece.asleep() {
                // Indices must survive the blow in progress: hide it, sweep later.
                piece.instance.flags = Instance::HIDDEN | Instance::MOVING;
                piece.caps.clear();
                piece.chip = true;
                piece.age = 100.0;
                dropped += 1;
            }
        }
        dropped
    }

    /// Lets a new copy of an asset fall where `instance` is. It lies, floats,
    /// can be climbed and can be cut like any severed piece. False for what
    /// has no solid shape.
    pub fn drop_in(&mut self, instance: Instance) -> bool {
        let Some(shape) = self.colliders.solid(instance.root) else { return false };
        let kind = if matches!(shape, Shape::Limbs(_) | Shape::Boxes(_)) { Substance::Wood } else { Substance::Stone };
        let Some(mut piece) = solid(shape, &[], instance.scale).map(|solid| assemble(&instance, Vec::new(), 0, &solid, kind)) else { return false };
        piece.instance.flags &= !Instance::CUT;
        self.pieces.push(piece);
        if self.pieces() > MAX_PIECES {
            self.forget_oldest(1);
        }
        self.refresh_loose();
        true
    }

    /// Stones thrown up by a landing.
    pub fn burst(&mut self, at: Vec3, strength: f32) {
        self.throw_rubble(at, UP * (2.5 * strength), 0.05 * strength);
    }

    fn throw_rubble(&mut self, at: Vec3, along: Vec3, size: f32) {
        if self.rubble.is_empty() {
            return;
        }
        let chips = self.pieces.iter().filter(|piece| piece.chip).count();
        for _ in chips..MAX_CHIPS.min(chips + 14) {
            let scale = size * self.rng.range(0.35, 1.0);
            let root = self.rubble[self.rng.index(self.rubble.len())];
            let scatter = self.rng.direction();
            let position = at + scatter * 0.15;
            let mut instance = Instance::new(position, self.rng.unit() * 6.0, scale, root, self.rng.next_u64() as u32);
            instance.flags = Instance::MOVING;
            let spin = self.rng.direction() * 9.0;
            self.pieces.push(Piece {
                instance,
                cuts: Vec::new(),
                caps: Vec::new(),
                middle: Vec3::ZERO,
                supports: vec![(Vec3::ZERO, scale * 0.7)],
                inertia: scale * scale * 0.4,
                position,
                velocity: along * self.rng.range(0.5, 3.0) + scatter * 1.6 + UP * self.rng.range(0.8, 3.2),
                spin,
                still: 0.0,
                age: self.rng.unit() * 2.0,
                floats: false,
                began: position,
                slack: Vec::new(),
                chip: true,
            });
        }
    }

    /// Fills the open end left by a cut. Returns the root of the new asset.
    fn cross_section(
        &mut self,
        shape: &Shape,
        existing: &[Cut],
        cut: &Cut,
        hit: Vec3,
        limb: Option<usize>,
        kind: Substance,
    ) -> Option<u32> {
        let u = cut.normal.any_perpendicular();
        let v = cut.normal.cross(u);
        let grain = match (shape, limb) {
            (Shape::Limbs(limbs), Some(index)) => Some(limbs[index]),
            _ => None,
        };
        let extent = grain.map_or(shape.extent(), |limb| limb.radii.0.max(limb.radii.1) * 2.4);
        let buried = |p: Vec3| match grain {
            Some(limb) => limb.distance(p) < 0.0 && existing.iter().all(|cut| cut.distance(p) < 0.0),
            None => shape.distance(p) < 0.0 && existing.iter().all(|cut| cut.distance(p) < 0.0),
        };
        let on_plane = |a: f32, b: f32| {
            let p = hit + u * a + v * b;
            if cut.rough { p + cut.normal * crack(p) } else { p }
        };
        // A coarse pass measures the area; the fine one spends the budget on it.
        let coarse = 40;
        let step = extent * 2.0 / coarse as f32;
        let axis = |index: usize, step: f32| -extent + (index as f32 + 0.5) * step;
        let covered = (0..coarse * coarse).filter(|index| buried(on_plane(axis(index % coarse, step), axis(index / coarse, step)))).count();
        if covered < 3 {
            return None;
        }
        let spacing = (covered as f32 * step * step / (CAP_SURFELS as f32 * 0.62)).sqrt().max(0.004);
        let side = (extent * 2.0 / spacing).ceil() as usize;
        let mut surfels = Vec::new();
        for index in 0..side * side {
            let p = on_plane(axis(index % side, spacing), axis(index / side, spacing));
            if !buried(p) {
                continue;
            }
            let speckle = fbm3(p * 17.0, 3, 5);
            let (color, material) = match (kind, grain) {
                (Substance::Wood, Some(limb)) => {
                    let core = -limb.distance(p) / limb.radii.0.max(1.0e-3);
                    let ring = 0.5 + 0.5 * ((core + 0.02 * speckle) * 34.0).sin();
                    let heart = core.clamp(0.0, 1.0);
                    let shade = (0.82 + 0.3 * ring) * (1.0 + 0.12 * speckle);
                    ([(0.62 - 0.2 * heart) * shade, (0.43 - 0.2 * heart) * shade, (0.23 - 0.13 * heart) * shade], Material::Solid)
                }
                (Substance::Wood, None) => {
                    let shade = 1.0 + 0.25 * (p.dot(u) * 160.0 + 3.0 * speckle).sin() + 0.2 * speckle;
                    ([0.45 * shade, 0.29 * shade, 0.14 * shade], Material::Solid)
                }
                _ => {
                    let vein = (1.0 - (fbm3(p * 2.2, 4, 9) * 5.0).abs()).max(0.0);
                    let shade = 0.34 + 0.13 * speckle + 0.12 * vein;
                    ([shade, shade * 0.97, shade * 0.93], Material::Solid)
                }
            };
            let tilt = Vec3::new(fbm3(p * 9.0, 3, 6), fbm3(p * 9.0, 3, 7), fbm3(p * 9.0, 3, 8)) * if cut.rough { 0.8 } else { 0.06 };
            surfels.push(SourceSurfel {
                closed: false,
                ..SourceSurfel::disc(p, (cut.normal + tilt).normalized_or(cut.normal), spacing * 0.82, color, material)
            });
        }
        surfels.truncate(CAP_SURFELS);
        let slot = self.free_cap();
        let root = slot.root;
        self.edits.push(Edit::Asset(slot, SurfelAsset::build("cap", surfels)));
        Some(root)
    }
}

/// A piece about to move, exactly where it was severed.
fn assemble(from: &Instance, cuts: Vec<Cut>, index: u32, solid: &Solid, kind: Substance) -> Piece {
    let position = Vec3::new(from.position[0], from.position[1], from.position[2]) + rotate(from.rotation, solid.middle) * from.scale;
    let flags = from.flags & !(Instance::HIDDEN | Instance::LEAFY) & 0xff_ffff;
    let mut piece = Piece {
        instance: Instance { cuts: index, flags: flags | Instance::CUT | Instance::MOVING, ..*from },
        cuts,
        caps: Vec::new(),
        middle: solid.middle,
        supports: solid.supports.clone(),
        inertia: solid.inertia,
        position,
        velocity: Vec3::ZERO,
        spin: Vec3::ZERO,
        still: 0.0,
        age: 0.0,
        floats: kind == Substance::Wood,
        began: position,
        slack: Vec::new(),
        chip: false,
    };
    piece.place();
    piece
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Substance {
    Wood,
    Stone,
}

fn clipped(cuts: u32) -> u32 {
    if cuts == 0 { 0 } else { Instance::CUT }
}

/// Built things are severed so that the upper part comes away.
fn lift(normal: Vec3) -> Vec3 {
    let up = if normal.y < 0.0 { -normal } else { normal };
    (up + UP * (0.55 - up.y).max(0.0)).normalized_or(UP)
}

/// Mass properties of what is left of a shape after some cuts.
#[derive(Clone, Debug)]
struct Solid {
    middle: Vec3,
    supports: Vec<(Vec3, f32)>,
    inertia: f32,
    reach: f32,
}

fn solid(shape: &Shape, cuts: &[Cut], scale: f32) -> Option<Solid> {
    let kept = |p: Vec3| cuts.iter().all(|cut| cut.distance(p) < 0.0);
    // (position, weight, radius)
    let mut mass: Vec<(Vec3, f32, f32)> = Vec::new();
    match shape {
        Shape::Limbs(limbs) => {
            for limb in limbs {
                for t in [0.0, 0.33, 0.67, 1.0] {
                    let p = limb.from.lerp(limb.to, t);
                    let radius = limb.radii.0 + (limb.radii.1 - limb.radii.0) * t;
                    if kept(p) {
                        mass.push((p, radius * radius * (limb.to - limb.from).length(), radius));
                    }
                }
            }
        }
        _ => {
            let (reach, low, high) = shape.bounds();
            const SIDE: usize = 15;
            let cell = |index: usize, low: f32, high: f32| low + (index as f32 + 0.5) / SIDE as f32 * (high - low);
            for index in 0..SIDE * SIDE * SIDE {
                let p = Vec3::new(
                    cell(index % SIDE, -reach, reach), cell(index / SIDE % SIDE, low, high), cell(index / (SIDE * SIDE), -reach, reach),
                );
                if kept(p) && shape.distance(p) < 0.0 {
                    mass.push((p, 1.0, 0.45 * (2.0 * reach / SIDE as f32).min((high - low) / SIDE as f32)));
                }
            }
        }
    }
    let total: f32 = mass.iter().map(|part| part.1).sum();
    if mass.is_empty() || total <= 0.0 {
        return None;
    }
    let middle = mass.iter().fold(Vec3::ZERO, |sum, part| sum + part.0 * part.1) / total;
    let spread = mass.iter().map(|part| (part.0 - middle).dot(part.0 - middle) * part.1).sum::<f32>() / total;
    // The farthest matter in every direction is what touches the ground.
    let mut chosen: Vec<usize> = Vec::new();
    for index in 0..26 {
        let y = 1.0 - (index as f32 + 0.5) * 2.0 / 26.0;
        let ring = (1.0 - y * y).sqrt();
        let angle = index as f32 * 2.399_963;
        let direction = Vec3::new(ring * angle.cos(), y, ring * angle.sin());
        let farthest = (0..mass.len()).max_by(|&a, &b| mass[a].0.dot(direction).total_cmp(&mass[b].0.dot(direction)))?;
        if !chosen.contains(&farthest) {
            chosen.push(farthest);
        }
    }
    let supports: Vec<(Vec3, f32)> = chosen
        .into_iter()
        .map(|index| ((mass[index].0 - middle) * scale, (mass[index].2 * scale).max(0.02)))
        .collect();
    let reach = supports.iter().map(|support| support.0.length()).fold(0.0, f32::max);
    Some(Solid { middle, supports, inertia: (spread * scale * scale * 0.67).max(0.01), reach })
}
