//! Shows a DMFL app: takes a snapshot and patches, and turns them into layers of pixels. Hovering, scrolling, typing
//! and animation all happen here, without asking the server.

mod icons;
mod paint;
mod style;
mod text;
mod ui;

pub use dmfl_scene as scene;
pub use ui::{Area, Button, Key, LayerInfo, Out, Pointer, Press, Ui};
