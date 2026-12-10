//! The raster helper process: decodes and rasterizes plugin images for the launcher, one
//! job at a time over stdin and stdout (see `tomakast_raster::protocol`). The launcher
//! starts it with limits on its memory and CPU time, and stops it when a job runs late.

/// macOS: the launcher cannot limit the helper's address space (see
/// `tomakast_raster::MEMORY_LIMIT`), so the helper holds its own heap to the limit.
#[cfg(target_os = "macos")]
#[global_allocator]
static HEAP: capped::Capped = capped::Capped::new(tomakast_raster::MEMORY_LIMIT);

fn main() {
    tomakast_raster::serve();
}

#[cfg(target_os = "macos")]
mod capped {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicU64, Ordering};

    /// The system allocator with at most `limit` bytes live. An allocation past it ends the
    /// process, as one past the address-space limit does elsewhere: the launcher sees the
    /// helper stop.
    pub(crate) struct Capped {
        limit: u64,
        live: AtomicU64,
    }

    impl Capped {
        pub(crate) const fn new(limit: u64) -> Capped {
            Capped {
                limit,
                live: AtomicU64::new(0),
            }
        }

        /// Counts `bytes` more, or ends the process when they would pass the limit.
        fn take(&self, bytes: usize) {
            let bytes = bytes as u64;
            let before = self.live.fetch_add(bytes, Ordering::Relaxed);
            if before.saturating_add(bytes) > self.limit {
                out_of_memory();
            }
        }

        fn give(&self, bytes: usize) {
            self.live.fetch_sub(bytes as u64, Ordering::Relaxed);
        }
    }

    /// Says why on stderr and exits at once: with nothing allocated, and without the abort
    /// that would leave a crash report for every refused job.
    fn out_of_memory() -> ! {
        const WHY: &[u8] = b"tomakast-raster: past its memory limit\n";
        // SAFETY: `write` reads `WHY` only; `_exit` does not return.
        unsafe {
            libc::write(2, WHY.as_ptr().cast(), WHY.len());
            libc::_exit(1)
        }
    }

    // SAFETY: every call goes to `System` with the caller's layout and pointer as given; the
    // count only decides whether the process goes on.
    unsafe impl GlobalAlloc for Capped {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            self.take(layout.size());
            let ptr = unsafe { System.alloc(layout) };
            if ptr.is_null() {
                self.give(layout.size());
            }
            ptr
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            self.take(layout.size());
            let ptr = unsafe { System.alloc_zeroed(layout) };
            if ptr.is_null() {
                self.give(layout.size());
            }
            ptr
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) };
            self.give(layout.size());
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            let old = layout.size();
            if new_size > old {
                self.take(new_size - old);
            }
            let new = unsafe { System.realloc(ptr, layout, new_size) };
            if new.is_null() {
                if new_size > old {
                    self.give(new_size - old);
                }
            } else if new_size < old {
                self.give(old - new_size);
            }
            new
        }
    }
}
