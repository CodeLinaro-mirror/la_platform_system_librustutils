use super::*;

/// A reference that owns the object it points to.
///
/// This type behaves like a `Box<T>`, but it does not deallocate the memory when dropped. It
/// is intended for use with memory that is managed by another entity, such as a [`Bump`]
/// allocator.
///
/// When an `OwnRef` is dropped, the underlying value is dropped.
pub struct OwnRef<'a, T: ?Sized>(NonNull<T>, PhantomData<(&'a [u8], T)>);

// SAFETY: `&mut OwnRef<T>` only gives `&mut T` access
unsafe impl<'a, T: Send> Send for OwnRef<'a, T> {}
// SAFETY: `&OwnRef<T>` only gives `&T` access
unsafe impl<'a, T: Sync> Sync for OwnRef<'a, T> {}

impl<'a, T: ?Sized> OwnRef<'a, T> {
    /// Create a new `OwnRef` from a pointer.
    ///
    /// # Safety
    ///
    /// The pointer must be non-null and point to an initialized instance of `T` that the
    /// `OwnRef` will now own.
    pub unsafe fn from_ptr(ptr: *mut T) -> Self {
        // SAFETY: The caller ensures that `ptr` is non-null.
        OwnRef(unsafe { NonNull::new_unchecked(ptr) }, PhantomData)
    }
}

impl<'a, T> OwnRef<'a, T> {
    /// Create a new `OwnRef` by moving `value` into `storage`.
    pub fn new(storage: &'a mut MaybeUninit<T>, value: T) -> Self {
        let ptr = storage.as_mut_ptr();
        // SAFETY: `storage` is a valid mutable reference, so `ptr` is valid for writes.
        unsafe { ptr.write(value) };
        // SAFETY: `ptr` is from a mutable reference, so it is non-null.
        OwnRef(unsafe { NonNull::new_unchecked(ptr) }, PhantomData)
    }

    /// Consumes the `OwnRef`, returning the wrapped value.
    pub fn into_inner(me: Self) -> T {
        let me = ManuallyDrop::new(me);
        // SAFETY: We own the pointer and it is valid. We won't drop `me` so we can move out of it.
        unsafe { ptr::read(me.0.as_ptr()) }
    }
}

impl<'a, T: ?Sized> Deref for OwnRef<'a, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: We own the pointer and it is valid for the lifetime 'a.
        unsafe { &*self.0.as_ptr() }
    }
}

impl<'a, T: ?Sized> DerefMut for OwnRef<'a, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: We own the pointer and it is valid for the lifetime 'a.
        unsafe { &mut *self.0.as_ptr() }
    }
}

impl<'a, T: ?Sized> Drop for OwnRef<'a, T> {
    fn drop(&mut self) {
        // SAFETY: We own the pointer and it is valid.
        unsafe { ptr::drop_in_place(self.0.as_ptr()) };
    }
}

impl<'a, T: ?Sized + fmt::Debug> fmt::Debug for OwnRef<'a, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug)]
    struct DropCounter<'a>(&'a AtomicUsize);
    impl<'a> Drop for DropCounter<'a> {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn test_own_ref_drop() {
        let counter = AtomicUsize::new(0);
        let mut storage = MaybeUninit::uninit();
        {
            let _val = OwnRef::new(&mut storage, DropCounter(&counter));
            assert_eq!(counter.load(Ordering::SeqCst), 0);
        }
        assert_eq!(counter.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn test_own_ref_into_inner() {
        let mut storage = MaybeUninit::uninit();
        let val = OwnRef::new(&mut storage, 42u32);
        let inner = OwnRef::into_inner(val);
        assert_eq!(inner, 42);
    }

    #[test]
    fn test_own_ref_deref() {
        let mut storage = MaybeUninit::uninit();
        let mut val = OwnRef::new(&mut storage, 42u32);
        assert_eq!(*val, 42);
        *val = 43;
        assert_eq!(*val, 43);
    }
}
