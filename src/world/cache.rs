//! Keeps finished pieces of a world on disk, as growing them takes a minute.
//!
//! They lie in `target/world-cache`, in a folder named after a hash of the
//! sources that made them, so a changed generator never meets old pieces. When
//! anything goes wrong the piece is simply made again.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::geometry::implicit::Vec3;
use super::asset::{PackedSurfel, SurfelAsset};
use super::collide::{Limb, Shape};
use super::doodads::{Furnishing, Site};
use super::terrain::Terrain;
use super::tidepool::Pool;

/// Everything that decides what a piece looks like.
const SOURCES: [(&str, &[u8]); 24] = [
    ("asset.rs", include_bytes!("asset.rs")),
    ("boat.rs", include_bytes!("boat.rs")),
    ("cache.rs", include_bytes!("cache.rs")),
    ("clouds.rs", include_bytes!("clouds.rs")),
    ("collide.rs", include_bytes!("collide.rs")),
    ("doodads.rs", include_bytes!("doodads.rs")),
    ("habits.rs", include_bytes!("habits.rs")),
    ("heavens.rs", include_bytes!("heavens.rs")),
    ("hero.rs", include_bytes!("hero.rs")),
    ("holes.rs", include_bytes!("holes.rs")),
    ("noise.rs", include_bytes!("noise.rs")),
    ("props.rs", include_bytes!("props.rs")),
    ("sand.rs", include_bytes!("sand.rs")),
    ("scatter.rs", include_bytes!("scatter.rs")),
    ("scenes.rs", include_bytes!("scenes.rs")),
    ("shore.rs", include_bytes!("shore.rs")),
    ("terrain.rs", include_bytes!("terrain.rs")),
    ("tidepool.rs", include_bytes!("tidepool.rs")),
    ("tree.rs", include_bytes!("tree.rs")),
    ("wildlife.rs", include_bytes!("wildlife.rs")),
    ("wreck.rs", include_bytes!("wreck.rs")),
    ("implicit.rs", include_bytes!("../geometry/implicit.rs")),
    ("operations.rs", include_bytes!("../graphics/operations.rs")),
    ("model_helper.rs", include_bytes!("../helpers/model_helper/mod.rs")),
];

/// Returns the piece called `name`, making it only if it is not on disk.
/// The name must tell apart whatever `make` depends on, seeds included.
pub fn keep<T: Stored>(name: &str, make: impl FnOnce() -> T) -> T {
    let Some(folder) = folder() else { return make() };
    let path = folder.join(name);
    if let Some(piece) = read(&path) {
        return piece;
    }
    let piece = make();
    let mut bytes = Vec::new();
    if piece.write(&mut bytes).is_some() {
        // Renamed when complete, so that nobody reads half a file.
        let draft = folder.join(format!("{name}.{}.{:?}", std::process::id(), std::thread::current().id()));
        if std::fs::write(&draft, &bytes).and_then(|()| std::fs::rename(&draft, &path)).is_err() {
            let _ = std::fs::remove_file(&draft);
        }
    }
    piece
}

fn read<T: Stored>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    let mut rest = &bytes[..];
    let piece = T::read(&mut rest)?;
    rest.is_empty().then_some(piece)
}

/// Tells apart versions of a file that a piece is made from.
pub fn file_hash(path: &str) -> Option<u64> {
    let mut hash = DefaultHasher::new();
    std::fs::read(path).ok()?.hash(&mut hash);
    Some(hash.finish())
}

/// Where pieces from these sources go; None outside a cargo project.
fn folder() -> Option<&'static Path> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER.get_or_init(|| {
        let root = Path::new("target");
        if !root.is_dir() || std::env::var_os("SURFEL_CACHE").is_some_and(|value| value == "off") {
            return None;
        }
        let root = root.join("world-cache");
        let mut hash = DefaultHasher::new();
        SOURCES.hash(&mut hash);
        let name = format!("{:016x}", hash.finish());
        let folder = root.join(&name);
        if !folder.is_dir() {
            // Pieces from older sources would only fill the disk.
            for old in std::fs::read_dir(&root).into_iter().flatten().flatten() {
                let _ = std::fs::remove_dir_all(old.path());
            }
        }
        std::fs::create_dir_all(&folder).ok()?;
        Some(folder)
    }).as_deref()
}

/// Something that can be written to a file and read back bit for bit.
pub trait Stored: Sized {
    /// None if this one cannot be stored.
    fn write(&self, out: &mut Vec<u8>) -> Option<()>;
    fn read(from: &mut &[u8]) -> Option<Self>;
}

/// Plain numbers, one after another behind their count.
fn write_all<T: bytemuck::Pod>(items: &[T], out: &mut Vec<u8>) {
    out.extend((items.len() as u64).to_le_bytes());
    out.extend_from_slice(bytemuck::cast_slice(items));
}

fn read_all<T: bytemuck::Pod>(from: &mut &[u8]) -> Option<Vec<T>> {
    let (count, rest) = from.split_first_chunk::<8>()?;
    let size = usize::try_from(u64::from_le_bytes(*count)).ok()?.checked_mul(size_of::<T>())?;
    let (bytes, rest) = rest.split_at_checked(size)?;
    *from = rest;
    // Files know nothing about alignment, so this copies.
    let mut items = vec![T::zeroed(); size / size_of::<T>()];
    bytemuck::cast_slice_mut::<T, u8>(&mut items).copy_from_slice(bytes);
    Some(items)
}

impl Stored for SurfelAsset {
    fn write(&self, out: &mut Vec<u8>) -> Option<()> {
        write_all(self.name.as_bytes(), out);
        write_all(&self.nodes, out);
        write_all(&self.surfels, out);
        write_all(&[self.source_count as u64, self.depth as u64], out);
        Some(())
    }

    fn read(from: &mut &[u8]) -> Option<Self> {
        let name = String::from_utf8(read_all(from)?).ok()?;
        let (nodes, surfels) = (read_all(from)?, read_all::<PackedSurfel>(from)?);
        let [source_count, depth] = read_all::<u64>(from)?.try_into().ok()?;
        Some(Self { name, nodes, surfels, source_count: source_count as usize, depth: depth as usize })
    }
}

fn floats(v: Vec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

fn vector(v: [f32; 3]) -> Vec3 {
    Vec3::new(v[0], v[1], v[2])
}

impl Stored for Shape {
    fn write(&self, out: &mut Vec<u8>) -> Option<()> {
        match self {
            Self::Limbs(limbs) => {
                out.push(0);
                let rows: Vec<[f32; 13]> = limbs.iter().map(|limb| {
                    let ([a, b, c], [d, e, f], [g, h, i]) = (floats(limb.from), floats(limb.to), floats(limb.burden.0));
                    [a, b, c, d, e, f, limb.radii.0, limb.radii.1, g, h, i, limb.burden.1, limb.share]
                }).collect();
                write_all(rows.as_flattened(), out);
            }
            Self::Star { center, radii } => {
                out.push(1);
                write_all(&floats(*center), out);
                write_all(radii, out);
            }
            Self::Boxes(boxes) => {
                out.push(2);
                let rows: Vec<[[f32; 3]; 2]> = boxes.iter().map(|(middle, half)| [floats(*middle), floats(*half)]).collect();
                write_all(&rows, out);
            }
            // Quickly made, so not worth storing.
            Self::Field(_) | Self::Crag(_) => return None,
        }
        Some(())
    }

    fn read(from: &mut &[u8]) -> Option<Self> {
        let (kind, rest) = from.split_first()?;
        *from = rest;
        match kind {
            0 => {
                let numbers = read_all::<f32>(from)?;
                let (rows, []) = numbers.as_chunks::<13>() else { return None };
                Some(Self::Limbs(rows.iter().map(|&[a, b, c, d, e, f, r, s, g, h, i, reach, share]| Limb {
                    from: vector([a, b, c]),
                    to: vector([d, e, f]),
                    radii: (r, s),
                    burden: (vector([g, h, i]), reach),
                    share,
                }).collect()))
            }
            1 => Some(Self::Star { center: vector(read_all(from)?.try_into().ok()?), radii: read_all(from)? }),
            2 => Some(Self::Boxes(read_all::<[[f32; 3]; 2]>(from)?.into_iter().map(|[middle, half]| (vector(middle), vector(half))).collect())),
            _ => None,
        }
    }
}

impl Stored for Furnishing {
    fn write(&self, out: &mut Vec<u8>) -> Option<()> {
        write_all(&[self.models.len() as u64], out);
        for (asset, shape) in &self.models {
            asset.write(out)?;
            out.push(shape.is_some() as u8);
            if let Some(shape) = shape {
                shape.write(out)?;
            }
        }
        write_all(&self.sites.iter().map(|site| site.model as u64).collect::<Vec<_>>(), out);
        write_all(&self.sites.iter().map(|site| [floats(site.at), floats(site.up), [site.yaw, site.radius, 0.0]]).collect::<Vec<_>>(), out);
        write_all(&self.lanterns.iter().map(|&(at, yaw)| [at.x, at.y, at.z, yaw]).collect::<Vec<_>>(), out);
        write_all(&self.mown.iter().map(|&(x, z, radius)| [x, z, radius]).collect::<Vec<_>>(), out);
        write_all(self.notes.as_bytes(), out);
        Some(())
    }

    fn read(from: &mut &[u8]) -> Option<Self> {
        let [count] = read_all::<u64>(from)?.try_into().ok()?;
        let models = (0..count).map(|_| {
            let asset = SurfelAsset::read(from)?;
            let (shaped, rest) = from.split_first()?;
            *from = rest;
            Some((asset, if *shaped == 1 { Some(Shape::read(from)?) } else { None }))
        }).collect::<Option<Vec<_>>>()?;
        let owners = read_all::<u64>(from)?;
        let sites = owners.into_iter().zip(read_all::<[[f32; 3]; 3]>(from)?).map(|(model, [at, up, [yaw, radius, _]])| {
            Site { model: model as usize, at: vector(at), yaw, up: vector(up), radius }
        }).collect();
        Some(Self {
            models,
            sites,
            lanterns: read_all::<[f32; 4]>(from)?.into_iter().map(|[x, y, z, yaw]| (Vec3::new(x, y, z), yaw)).collect(),
            mown: read_all::<[f32; 3]>(from)?.into_iter().map(|[x, z, radius]| (x, z, radius)).collect(),
            notes: String::from_utf8(read_all(from)?).ok()?,
        })
    }
}

impl Stored for Terrain {
    fn write(&self, out: &mut Vec<u8>) -> Option<()> {
        write_all(&[self.resolution as u64], out);
        write_all(&[self.size], out);
        write_all(&self.heights, out);
        write_all(&self.hermite, out);
        write_all(&self.maps, out);
        write_all(&self.shore, out);
        write_all(&self.bounds, out);
        write_all(&self.bound_levels, out);
        let pools: Vec<[f32; 4]> = self.pools.iter().map(|pool| [pool.x, pool.z, pool.radius, pool.level]).collect();
        write_all(&pools, out);
        Some(())
    }

    fn read(from: &mut &[u8]) -> Option<Self> {
        let [resolution] = read_all::<u64>(from)?.try_into().ok()?;
        let [size] = read_all::<f32>(from)?.try_into().ok()?;
        Some(Self {
            resolution: resolution as usize,
            size,
            heights: read_all(from)?,
            hermite: read_all(from)?,
            maps: read_all(from)?,
            shore: read_all(from)?,
            bounds: read_all(from)?,
            bound_levels: read_all(from)?,
            pools: read_all::<[f32; 4]>(from)?.into_iter().map(|[x, z, radius, level]| Pool { x, z, radius, level }).collect(),
            sand: Default::default(),
        })
    }
}

/// Where a pot's spout and handle are, and how wide it is.
impl Stored for (Vec3, Vec3, f32) {
    fn write(&self, out: &mut Vec<u8>) -> Option<()> {
        write_all(&[floats(self.0), floats(self.1), [self.2, 0.0, 0.0]], out);
        Some(())
    }

    fn read(from: &mut &[u8]) -> Option<Self> {
        let [spout, handle, width] = read_all::<[f32; 3]>(from)?.try_into().ok()?;
        Some((vector(spout), vector(handle), width[0]))
    }
}

/// Failures are not stored.
impl<T: Stored> Stored for Result<T, String> {
    fn write(&self, out: &mut Vec<u8>) -> Option<()> {
        self.as_ref().ok()?.write(out)
    }

    fn read(from: &mut &[u8]) -> Option<Self> {
        T::read(from).map(Ok)
    }
}

impl<A: Stored, B: Stored> Stored for (A, B) {
    fn write(&self, out: &mut Vec<u8>) -> Option<()> {
        self.0.write(out)?;
        self.1.write(out)
    }

    fn read(from: &mut &[u8]) -> Option<Self> {
        Some((A::read(from)?, B::read(from)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::props;

    fn again<T: Stored>(piece: &T) -> (T, Vec<u8>) {
        let mut bytes = Vec::new();
        piece.write(&mut bytes).unwrap();
        let mut rest = &bytes[..];
        let read = T::read(&mut rest).unwrap();
        assert!(rest.is_empty());
        (read, bytes)
    }

    #[test]
    fn pieces_come_back_bit_for_bit() {
        let surfels = props::rock(1, 900);
        let piece = (SurfelAsset::build("rock", surfels.clone()), Shape::star(&surfels, Vec3::ZERO));
        let (copy, bytes) = again(&piece);
        assert_eq!((&copy.0.nodes, &copy.0.surfels), (&piece.0.nodes, &piece.0.surfels));
        assert_eq!((&copy.0.name, copy.0.source_count, copy.0.depth), (&piece.0.name, piece.0.source_count, piece.0.depth));
        assert_eq!(again(&copy).1, bytes);
        // A file cut short is not a piece.
        assert!(<(SurfelAsset, Shape)>::read(&mut &bytes[..bytes.len() - 1]).is_none());

        let terrain = Terrain::generate(7, 64, 512.0);
        let (copy, bytes) = again(&terrain);
        assert_eq!((copy.heights, copy.hermite, copy.bounds), (terrain.heights.clone(), terrain.hermite.clone(), terrain.bounds.clone()));
        assert_eq!(again(&terrain).1, bytes);

        let limb = Limb { from: Vec3::ZERO, to: Vec3::new(1.0, 2.0, 3.0), radii: (0.4, 0.5), burden: (Vec3::new(6.0, 7.0, 8.0), 9.0), share: 0.1 };
        let Shape::Limbs(limbs) = again(&Shape::Limbs(vec![limb])).0 else { panic!("became something else") };
        assert_eq!(limbs, [limb]);
    }

    /// A new generator that nobody listed would leave old pieces in use.
    #[test]
    fn every_source_is_known_to_the_cache_or_to_make_nothing() {
        // The last two make things anew at every start, or while playing.
        let harmless = [
            "app", "camera", "console", "controls", "gpu", "menu", "mod", "overlay", "places", "play", "player", "renderer",
            "settings", "sunder", "sandbox", "tunnel",
        ];
        for file in std::fs::read_dir("src/world").unwrap() {
            let name = file.unwrap().file_name().into_string().unwrap();
            if let Some(stem) = name.strip_suffix(".rs") {
                assert!(
                    harmless.contains(&stem) || SOURCES.iter().any(|(known, _)| *known == name),
                    "Is {name} used to make scenery? Then add it to SOURCES in cache.rs, otherwise to this list."
                );
            }
        }
    }
}
