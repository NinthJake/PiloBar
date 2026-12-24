//! Rendering backends. The CPU path is the shipping one; a GPU backend can
//! consume the same display list later.

pub mod fb;
pub mod font;
pub mod path;
pub mod pool;
pub mod soft;
