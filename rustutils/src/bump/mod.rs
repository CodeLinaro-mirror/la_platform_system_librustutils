//! Simple bump allocator implementation.
//!
//! This implementation exists to provide a simple alternative to the banned crate bumpalo.

use core::{
    alloc::Layout,
    fmt,
    marker::PhantomData,
    mem::{self, ManuallyDrop, MaybeUninit},
    ops::{Deref, DerefMut},
    ptr::{self, NonNull},
    slice,
};

mod own;
pub use self::own::OwnRef;

mod vec;
pub use self::vec::VecRef;

mod mmap;
pub use mmap::BumpMmap;

/// A simple bump allocator.
pub struct Bump<'a> {
    backing: &'a mut [MaybeUninit<u8>],
}

impl<'a> Bump<'a> {
    /// Create a new `Bump` from a slice of memory.
    pub fn new_slice(backing: &'a mut [MaybeUninit<u8>]) -> Self {
        Bump { backing }
    }

    /// Create a new `Bump` from a `Vec<u8>`.
    pub fn new_vec(backing: &'a mut Vec<u8>) -> Self {
        backing.clear();
        Self::new_slice(backing.spare_capacity_mut())
    }

    fn align_for(&mut self, align: usize) -> Result<(), AllocError> {
        debug_assert!(align.is_power_of_two());
        let misalign = self.backing.as_ptr().addr() & (align - 1);
        if misalign == 0 {
            return Ok(());
        }
        self.alloc_memory_noalign(align - misalign)?;
        debug_assert_eq!(self.backing.as_ptr().addr() & (align - 1), 0);
        Ok(())
    }

    /// Allocate memory from the bump allocator without alignment.
    pub fn alloc_memory_noalign(
        &mut self,
        size: usize,
    ) -> Result<&'a mut [MaybeUninit<u8>], AllocError> {
        if self.backing.len() < size {
            return Err(AllocError);
        }
        let backing = mem::take(&mut self.backing);
        let (head, tail) = backing.split_at_mut(size);
        self.backing = tail;
        Ok(head)
    }

    /// Allocate memory from the bump allocator with the specified alignment.
    pub fn alloc_memory(
        &mut self,
        layout: Layout,
    ) -> Result<&'a mut [MaybeUninit<u8>], AllocError> {
        self.align_for(layout.align())?;
        self.alloc_memory_noalign(layout.size())
    }

    /// Allocate memory for a value of type `T`.
    pub fn alloc_for_type<'b, T: 'b>(&mut self) -> Result<&'b mut MaybeUninit<T>, AllocError>
    where
        'a: 'b,
    {
        let mem = self.alloc_memory(Layout::new::<T>())?;
        // SAFETY: The memory is correctly aligned and sized for `T`.
        Ok(unsafe { &mut *mem.as_mut_ptr().cast() })
    }

    /// Allocate memory for an array of `size` elements of type `T`.
    pub fn alloc_for_array<'b, T: 'b>(
        &mut self,
        len: usize,
    ) -> Result<&'b mut [MaybeUninit<T>], AllocError>
    where
        'a: 'b,
    {
        let mem = self.alloc_memory(Layout::array::<T>(len)?)?;
        // SAFETY: The memory is correctly aligned and sized for an array of `size` elements of type `T`.
        Ok(unsafe { core::slice::from_raw_parts_mut(mem.as_mut_ptr().cast(), len) })
    }

    /// Allocate and initialize a value of type `T`.
    ///
    /// Returns an [`OwnRef`] that will drop the value when it goes out of scope.
    pub fn alloc<'b, T: 'b>(&mut self, value: T) -> Result<OwnRef<'b, T>, AllocError>
    where
        'a: 'b,
    {
        Ok(OwnRef::new(self.alloc_for_type()?, value))
    }

    /// Allocate a `VecRef` with the specified capacity.
    ///
    /// Returns a [`VecRef`] that will drop its elements when it goes out of scope.
    pub fn alloc_vec<'b, T: 'b>(&mut self, capacity: usize) -> Result<VecRef<'b, T>, AllocError>
    where
        'a: 'b,
    {
        Ok(VecRef::new(self.alloc_for_array(capacity)?))
    }
}

/// Represents that the [`Bump`] ran out of memory.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("bump allocator is out of memory")]
pub struct AllocError;

impl From<core::alloc::LayoutError> for AllocError {
    fn from(_: core::alloc::LayoutError) -> Self {
        AllocError
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ensures that stack allocations in tests are sufficiently aligned.
    #[repr(align(8))]
    struct Storage<const N: usize>([MaybeUninit<u8>; N]);

    #[test]
    fn test_bump_new_vec() {
        let mut backing = Vec::with_capacity(100);
        let mut bump = Bump::new_vec(&mut backing);
        let val = bump.alloc(42u32).unwrap();
        assert_eq!(*val, 42);
    }

    #[test]
    fn test_bump_new_slice() {
        let mut backing = [MaybeUninit::new(0u8); 100];
        let mut bump = Bump::new_slice(&mut backing);
        let val = bump.alloc(42u32).unwrap();
        assert_eq!(*val, 42);
    }

    #[test]
    fn test_bump_alloc_error() {
        let mut backing = Storage([MaybeUninit::new(0u8); 4]);
        let mut bump = Bump::new_slice(&mut backing.0);
        let _val1 = bump.alloc(42u32).unwrap();
        let val2 = bump.alloc(42u32);
        let err = val2.unwrap_err();
        assert_eq!(err, AllocError);
        assert_eq!(err.to_string(), "bump allocator is out of memory");
        let _: &dyn std::error::Error = &err;
    }

    #[test]
    fn test_bump_alignment() {
        let mut backing = Storage([MaybeUninit::new(0u8); 100]);
        let mut bump = Bump::new_slice(&mut backing.0);

        // Allocate a u8 to potentially misalign the next allocation
        let _u8_val = bump.alloc(1u8).unwrap();

        // Allocate a u32, which requires 4-byte alignment
        let u32_val = bump.alloc(2u32).unwrap();
        assert_eq!(*u32_val, 2);

        let addr = (u32_val.deref() as *const u32).addr();
        assert_eq!(addr % 4, 0);
    }

    #[test]
    fn test_bump_alloc_for_type() {
        let mut backing = Storage([MaybeUninit::new(0u8); 100]);
        let mut bump = Bump::new_slice(&mut backing.0);
        let storage = bump.alloc_for_type::<u32>().unwrap();
        storage.write(42);
        // SAFETY: We just wrote 42 to it.
        let val = unsafe { storage.assume_init_ref() };
        assert_eq!(*val, 42);
    }

    #[test]
    fn test_bump_alloc_for_array() {
        let mut backing = Storage([MaybeUninit::new(0u8); 100]);
        let mut bump = Bump::new_slice(&mut backing.0);
        let storage = bump.alloc_for_array::<u32>(3).unwrap();
        storage[0].write(10);
        storage[1].write(20);
        storage[2].write(30);
        // SAFETY: We just wrote to them.
        let vals: &[u32] = unsafe { &*(storage as *const [MaybeUninit<u32>] as *const [u32]) };
        assert_eq!(vals, &[10, 20, 30]);
    }
}
