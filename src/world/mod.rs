//! Virtualized surfel world: procedural content, a surfel cluster LOD hierarchy,
//! and a GPU-driven compute renderer that never touches a polygon.
//!
//! The reference renderers in `crate::graphics` draw every surfel of a scene on
//! every frame. This module instead organises surfels into 64-element clusters
//! with progressively coarser parents, lets the GPU pick a view-dependent cut
//! through millions of instanced clusters, and splats only that cut.

pub mod app;
pub mod asset;
pub mod boat;
pub mod wreck;
pub mod cache;
pub mod camera;
pub mod clouds;
pub mod collide;
pub mod console;
pub mod controls;
pub mod doodads;
pub mod gpu;
pub mod habits;
pub mod heavens;
pub mod hero;
pub mod holes;
pub mod menu;
pub mod noise;
pub mod overlay;
pub mod places;
pub mod play;
pub mod player;
pub mod props;
pub mod renderer;
pub mod sand;
pub mod sandbox;
pub mod scatter;
pub mod scenes;
pub mod settings;
pub mod shore;
pub mod sunder;
pub mod terrain;
pub mod tidepool;
pub mod tree;
pub mod tunnel;
pub mod wildlife;

/// Runs `job` over `items` on all available cores, preserving input order.
pub(crate) fn parallel_map<T: Sync, R: Send>(
    items: &[T],
    job: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let workers = std::thread::available_parallelism()
        .map_or(1, |count| count.get())
        .min(items.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut results: Vec<(usize, R)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut local = Vec::new();
                    loop {
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = items.get(index) else {
                            return local;
                        };
                        local.push((index, job(item)));
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("world generation worker panicked"))
            .collect()
    });
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}
