//! 截图标注：文档模型、像素渲染与文字光栅化。

pub mod model;
pub mod render;
pub mod text;

pub use model::{
    annotation_hit, blur_radius, counter_radius, distance_to_segment, estimate_text_width,
    mosaic_block, spotlight_alpha, text_size, Annotation, Doc, Shape, Tool, DEFAULT_COLOR,
    DEFAULT_WIDTH,
};
pub use render::{render, render_single};
pub use text::{TextEngine, TextLayout};
