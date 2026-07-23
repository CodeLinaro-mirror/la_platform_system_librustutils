//! Mmap based allocation for use with `Bump`.

use std::{
    io::{Error, Result},
    mem::MaybeUninit,
    ptr::{self, NonNull},
};

use libc::{MADV_FREE, MAP_ANONYMOUS, MAP_NORESERVE, MAP_PRIVATE, PROT_READ, PROT_WRITE};

/// Get the page size on this platform.
#[inline]
pub fn page_size() -> usize {
    // SAFETY: _SC_PAGESIZE is a valid parameter to sysconf.
    unsafe { libc::sysconf(libc::_SC_PAGESIZE) as usize }
}

#[inline]
pub fn page_align(i: usize) -> usize {
    assert!(i <= isize::MAX as usize);
    let page_mask = page_size() - 1;
    (i + page_mask) & !page_mask
}

/// An allocation that relies on overcommit to resize.
pub struct BumpMmap {
    ptr: NonNull<u8>,
    size: usize,
}

// SAFETY: BumpMmap manages an exclusive memory mapping created via mmap.
// The mapped virtual memory address space is shared process-wide and has no
// thread-affine state. Transferring ownership of BumpMmap across threads is safe.
unsafe impl Send for BumpMmap {}

impl BumpMmap {
    /// Create a new mapping of the given size.
    ///
    /// The capacity represents the maximum capacity of this buffer, but the memory backing it is
    /// not allocated right away.
    pub fn new(capacity: usize) -> Result<Self> {
        assert!(capacity != 0);
        let capacity = page_align(capacity);

        // SAFETY: It is safe to call mmap with these parameters.
        let ptr = unsafe {
            libc::mmap(
                ptr::null_mut(),
                capacity,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE,
                -1,
                0,
            )
        };

        if ptr == libc::MAP_FAILED {
            return Err(Error::last_os_error());
        }

        Ok(BumpMmap { ptr: NonNull::new(ptr).unwrap().cast(), size: capacity })
    }

    /// Returns the length of this mapping.
    #[allow(clippy::len_without_is_empty, reason = "never empty")]
    pub fn len(&self) -> usize {
        self.size
    }

    /// Obtain a slice from this mapping.
    pub fn as_slice(&mut self) -> &mut [MaybeUninit<u8>] {
        // SAFETY: It's safe to read/write the mmap'd area as long as you treat it as
        // uninitialized.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr().cast(), self.size) }
    }

    /// Inform the OS that you don't expect to need any bytes after the given index soon.
    ///
    /// The OS will free the underlying memory if there is memory pressure. Otherwise it is kept to
    /// avoid the cost of reallocating it.
    pub fn madv_free_after(&mut self, after: usize) -> Result<()> {
        let after = page_align(after);
        if after >= self.size {
            return Ok(());
        }

        // SAFETY: `ptr+after` is in-bounds and valid for `size-after` bytes.
        let ret = unsafe {
            libc::madvise(self.ptr.as_ptr().add(after).cast(), self.size - after, MADV_FREE)
        };

        if ret == 0 { Ok(()) } else { Err(Error::last_os_error()) }
    }
}

impl Drop for BumpMmap {
    fn drop(&mut self) {
        // SAFETY: We own this mapping, so we may free it.
        unsafe { libc::munmap(self.ptr.as_ptr().cast(), self.size) };
    }
}

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use super::*;
    use crate::bump::Bump;

    #[test]
    fn make_large() {
        let mut mmap = BumpMmap::new(100 * 1024 * 1024 * 1024).unwrap();

        let mut bump = Bump::new_slice(mmap.as_slice());
        bump.alloc(17).unwrap();
        bump.alloc(42).unwrap();

        let mut vec = bump.alloc_vec(24).unwrap();
        for i in 0..24 {
            vec.push(i).unwrap();
        }
        let arr = vec.commit();

        assert_eq!(arr[3], 3);
    }
}
