// Used by the interactive event loop; the benchmark binary has no event loop.
#[allow(dead_code)]
pub enum EventCallback {
    Quit,
    Resized(u32, u32),
    SceneSelected(usize),
}
