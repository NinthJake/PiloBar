// STUB, replaced by T1
//! Placeholder for T1's workspace capture: the overview calls these names;
//! worker1's capture lands on the team branch and replaces this file.

use std::sync::Arc;

use crate::model::IconPx;
use crate::services::compositor::Client;

/// One captured output frame (xrgb, alpha 255).
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

pub fn frame(_out: usize) -> Option<Arc<Frame>> {
    None
}

pub fn revision() -> u64 {
    0
}

pub fn preview(_out: usize, _client: &Client) -> Option<IconPx> {
    None
}

pub fn start() {}

pub fn stop() {}

pub fn set_tile(_out: usize, _size: (u32, u32)) {}
