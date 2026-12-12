//! The macOS side of the app: the window's look, pictures through ImageIO, the Keychain. The menu-bar icon / Dock /
//! log-in item (`tray.rs`), notifications (`toast.rs`) and drawing (`gfx.rs`) stand in for their Windows modules.

pub mod image;
pub mod keychain;
pub mod window;
