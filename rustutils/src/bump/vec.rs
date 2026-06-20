use super::*;

/// A vector allocated in a bump allocator.
///
/// This type behaves like a `Vec<T>`, except that it does not own the underlying memory.
///
/// When a `VecRef` is dropped, it will drop all initialized elements.
pub struct VecRef<'a, T> {
    ptr: NonNull<T>,
    length: usize,
    capacity: usize,
    _marker: PhantomData<(&'a [u8], T)>,
}

// SAFETY: `&mut VecRef<T>` only gives `&mut T` access
unsafe impl<'a, T: Send> Send for VecRef<'a, T> {}
// SAFETY: `&VecRef<T>` only gives `&T` access
unsafe impl<'a, T: Sync> Sync for VecRef<'a, T> {}

impl<'a, T> VecRef<'a, T> {
    /// Create a new `VecRef` from a slice of memory.
    pub fn new(storage: &'a mut [MaybeUninit<T>]) -> Self {
        let capacity = storage.len();
        VecRef {
            // SAFETY: `storage` is a valid mutable reference, so its pointer is non-null.
            ptr: unsafe { NonNull::new_unchecked(storage.as_mut_ptr().cast()) },
            length: 0,
            capacity,
            _marker: PhantomData,
        }
    }

    /// Get a raw pointer to the start of the vector.
    pub fn as_ptr(&mut self) -> *mut T {
        self.ptr.as_ptr()
    }

    /// Get the capacity of the vector.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Push an element into the vector.
    pub fn push(&mut self, elem: T) -> Result<(), T> {
        if self.length >= self.capacity {
            return Err(elem);
        }
        // SAFETY: Since `length < capacity`, this spot is in bounds of the allocation.
        unsafe { self.ptr.add(self.length).write(elem) };
        self.length += 1;
        Ok(())
    }

    /// Finish building the vector and return an `OwnRef` to its contents.
    pub fn commit(self) -> OwnRef<'a, [T]> {
        let me = ManuallyDrop::new(self);
        // SAFETY: The first `length` elements are initialized, and we don't drop `self` so
        // ownership is transferred.
        unsafe { OwnRef::from_ptr(ptr::slice_from_raw_parts_mut(me.ptr.as_ptr(), me.length)) }
    }
}

impl<'a, T> Deref for VecRef<'a, T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        // SAFETY: First `length` elements are valid.
        unsafe { slice::from_raw_parts(self.ptr.as_ptr(), self.length) }
    }
}

impl<'a, T> DerefMut for VecRef<'a, T> {
    fn deref_mut(&mut self) -> &mut [T] {
        // SAFETY: First `length` elements are valid.
        unsafe { slice::from_raw_parts_mut(self.ptr.as_ptr(), self.length) }
    }
}

impl<'a, T> Drop for VecRef<'a, T> {
    fn drop(&mut self) {
        // SAFETY: The first `length` elements are initialized, and we own them.
        unsafe {
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(self.ptr.as_ptr(), self.length))
        };
    }
}

impl<'a, T: fmt::Debug> fmt::Debug for VecRef<'a, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<'a, T> IntoIterator for VecRef<'a, T> {
    type Item = T;
    type IntoIter = IntoIter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        IntoIter { vec: self }
    }
}

/// An iterator that moves out of a `VecRef`.
pub struct IntoIter<'a, T> {
    vec: VecRef<'a, T>,
}

impl<'a, T> Iterator for IntoIter<'a, T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        if self.vec.length == 0 {
            None
        } else {
            // SAFETY: The first element is initialized and we have ownership.
            let element = unsafe { ptr::read(self.vec.ptr.as_ptr()) };
            // SAFETY: Length is not zero, so this stays in bounds.
            self.vec.ptr = unsafe { self.vec.ptr.add(1) };
            self.vec.length -= 1;
            self.vec.capacity -= 1;
            Some(element)
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.vec.length, Some(self.vec.length))
    }
}

impl<'a, T> ExactSizeIterator for IntoIter<'a, T> {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Ensures that stack allocations in tests are sufficiently aligned.
    #[repr(align(8))]
    struct Storage<const N: usize>([MaybeUninit<u8>; N]);

    #[derive(Debug)]
    struct DropCounter<'a>(&'a AtomicUsize);
    impl<'a> Drop for DropCounter<'a> {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn test_vec_ref_push_and_deref() {
        let mut storage = Storage([MaybeUninit::uninit(); 3]);
        let mut v = VecRef::new(&mut storage.0);
        v.push(1).unwrap();
        v.push(2).unwrap();
        assert_eq!(&*v, &[1, 2]);
        assert_eq!(v.capacity(), 3);
    }

    #[test]
    fn test_vec_ref_push_overflow() {
        let mut storage = Storage([MaybeUninit::uninit(); 1]);
        let mut v = VecRef::new(&mut storage.0);
        v.push(1).unwrap();
        let res = v.push(2);
        assert_eq!(res, Err(2));
    }

    #[test]
    fn test_vec_ref_drop() {
        let counter = AtomicUsize::new(0);
        let mut storage = [MaybeUninit::uninit(), MaybeUninit::uninit()];
        {
            let mut v = VecRef::new(&mut storage);
            v.push(DropCounter(&counter)).unwrap();
            assert_eq!(counter.load(Ordering::SeqCst), 0);
        }
        assert_eq!(counter.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn test_vec_ref_commit() {
        let mut storage = Storage([MaybeUninit::uninit(); 3]);
        let mut v = VecRef::new(&mut storage.0);
        v.push(10).unwrap();
        v.push(20).unwrap();
        let owned = v.commit();
        assert_eq!(&*owned, &[10, 20]);
    }

    #[test]
    fn test_vec_ref_into_iter() {
        let counter = AtomicUsize::new(0);
        let mut storage = [MaybeUninit::uninit(), MaybeUninit::uninit()];
        {
            let mut v = VecRef::new(&mut storage);
            v.push(DropCounter(&counter)).unwrap();
            v.push(DropCounter(&counter)).unwrap();

            let mut iter = v.into_iter();
            assert_eq!(counter.load(Ordering::SeqCst), 0);
            let _val1 = iter.next();
            assert_eq!(counter.load(Ordering::SeqCst), 0); // read from vec, but we hold it now
        }
        // Both should be dropped: one by being read out of iter and then iter going out of scope,
        // and one remaining in the vec (or rather in the iter's vec) being dropped.
        // Wait, IntoIter next calls ptr::read(element). The element is now owned by the caller of next.
        // When _val1 goes out of scope, it drops.
        // When iter goes out of scope, it drops the remaining elements in its vec.
        assert_eq!(counter.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn test_vec_ref_into_iter_values() {
        let mut storage = Storage([MaybeUninit::uninit(); 3]);
        let mut v = VecRef::new(&mut storage.0);
        v.push(1).unwrap();
        v.push(2).unwrap();
        let vals: Vec<_> = v.into_iter().collect();
        assert_eq!(vals, vec![1, 2]);
    }
}
