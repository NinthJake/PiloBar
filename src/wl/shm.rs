//! `wl_shm` buffer allocation.
//!
//! One memfd per output holds two ARGB8888 buffers in a single pool
//! (double-buffering without two fds). The mapping is shared; each buffer is
//! a half of it. The compositor's `wl_buffer.release` marks a slot free again.

use std::error::Error;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;

use memmap2::MmapMut;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_shm::{Format, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::QueueHandle;

use crate::app::AppState;
use crate::ui::render::fb::{Buf, Premul};

/// Identifies a buffer for routing release events back to its owner.
#[derive(Clone, Copy)]
pub struct BufKey {
    /// Owning surface id (`app::surface::sid`).
    pub surf: u32,
    pub slot: usize,
    /// The surface's buffer generation when this set was made (`Surf::gen`):
    /// a late release from a replaced set must not free the same slot index
    /// in the new one.
    pub gen: u64,
}

pub struct Slot {
    pub wl: WlBuffer,
    pub mem: Arc<MmapMut>,
    pub off_px: usize,
    pub free: bool,
}

/// Two double-buffered shm slots for one output.
pub struct ShmBuffers {
    _memfd: OwnedFd, // kept alive until requests are flushed
    pool: WlShmPool,
    slots: Vec<Slot>,
    pub w: u32,
    pub h: u32,
}

impl ShmBuffers {
    /// `n` slots (1 for a surface that rarely changes, like the wallpaper:
    /// half the memory; a new frame waits for the compositor's release).
    pub fn alloc_n(
        shm: &WlShm,
        w: u32,
        h: u32,
        qh: &QueueHandle<AppState>,
        surf: u32,
        n: usize,
        gen: u64,
    ) -> Result<Self, Box<dyn Error>> {
        let n = n.clamp(1, 2);
        let stride_b = w * 4; // bytes per row
        let total = (stride_b * h) as usize * n;

        let raw = unsafe { libc::memfd_create(c"pilo-shm".as_ptr(), libc::MFD_CLOEXEC) };
        if raw < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let memfd = unsafe { OwnedFd::from_raw_fd(raw) };
        if unsafe { libc::ftruncate(memfd.as_raw_fd(), total as libc::off_t) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: the memfd was just ftruncated to `total` bytes, so the whole
        // mapped range is backed by real memory we own.
        let mmap = unsafe { MmapMut::map_mut(memfd.as_raw_fd()) }?;
        let pool = shm.create_pool(memfd.as_fd(), total as i32, qh, ());

        let half = (stride_b * h) as usize;
        let mk = |offset: i32, slot: usize| {
            pool.create_buffer(
                offset,
                w as i32,
                h as i32,
                stride_b as i32,
                Format::Argb8888,
                qh,
                BufKey { surf, slot, gen },
            )
        };
        let mem = Arc::new(mmap);
        let mut slots = vec![Slot {
            wl: mk(0, 0),
            mem: mem.clone(),
            off_px: 0,
            free: true,
        }];
        if n == 2 {
            slots.push(Slot {
                wl: mk(half as i32, 1),
                mem,
                off_px: (half / 4) as usize,
                free: true,
            });
        }
        Ok(Self {
            _memfd: memfd,
            pool,
            slots,
            w,
            h,
        })
    }

    pub fn mark_free(&mut self, slot: usize) {
        if let Some(s) = self.slots.get_mut(slot) {
            s.free = true;
        }
    }

    /// Give the memory of every slot the compositor isn't holding back to
    /// the kernel (the pages read as zeros until drawn again). For a surface
    /// at rest — the wallpaper — so only the shown frame costs memory.
    pub fn release_idle(&self) {
        let len = (self.w * self.h * 4) as i64;
        for s in self.slots.iter().filter(|s| s.free) {
            unsafe {
                libc::fallocate(
                    self._memfd.as_raw_fd(),
                    libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE,
                    (s.off_px * 4) as i64,
                    len,
                );
            }
        }
    }

    pub fn slots(&self) -> usize {
        self.slots.len()
    }

    /// First buffer not currently owned by the compositor.
    pub fn free_slot(&self) -> Option<usize> {
        self.slots.iter().position(|s| s.free)
    }

    /// The Wayland buffer proxy for a slot (cheap clone for attaching).
    pub fn buffer(&self, slot: usize) -> &WlBuffer {
        &self.slots[slot].wl
    }

    /// Take a slot for another thread to paint: marks it busy and hands out
    /// its mapping and pixel offset. The mapping is an `Arc`, so the painter
    /// keeps it alive even if the buffers are dropped underneath.
    pub fn reserve(&mut self, slot: usize) -> Option<(Arc<MmapMut>, usize)> {
        let s = self.slots.get_mut(slot)?;
        s.free = false;
        Some((s.mem.clone(), s.off_px))
    }

    /// A drawing view into a slot's pixels. Caller must mark it busy after.
    pub fn view(&mut self, slot: usize) -> Buf<'_> {
        let s = &mut self.slots[slot];
        s.free = false;
        let total_px = (self.w * self.h) as usize;
        let off = s.off_px;
        // SAFETY: one render in flight per slot; the two buffers occupy
        // disjoint halves of the shared mapping.
        let base = {
            let mm: &MmapMut = s.mem.as_ref();
            mm.as_ptr() as *mut Premul
        };
        let all = unsafe { std::slice::from_raw_parts_mut(base, off + total_px) };
        Buf::new(&mut all[off..off + total_px], self.w, self.h, self.w)
    }
}

impl Drop for ShmBuffers {
    fn drop(&mut self) {
        // Destroy the buffers and the pool explicitly: dropping a proxy
        // sends nothing, and the compositor would keep the shared memory
        // alive for as long as the wl_buffer objects exist.
        for s in &self.slots {
            s.wl.destroy();
        }
        self.pool.destroy();
    }
}
