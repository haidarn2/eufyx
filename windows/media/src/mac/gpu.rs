//! On macOS there's no device to share: VideoToolbox decodes into Core Video buffers on its own, and the app owns its
//! wgpu device. [`Gpu`] stays as the handle the players are made with, so the app's code is the same on both systems.

use std::sync::Arc;

pub struct Gpu;

impl Gpu {
    pub fn new() -> Result<Arc<Gpu>, String> { Ok(Arc::new(Gpu)) }
    pub fn adapter_name(&self) -> &str { "Apple" }
}
