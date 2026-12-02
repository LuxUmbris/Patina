//! Copyright © 2026 Patina Contributors
//! The authors of this file (the "Software") are not reliable
//! for any damages caused by the Software.
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
//! NEITHER EXPRESS NOR IMPLIED. EVERY COPY OF THE SOFTWARE MUST
//! CONTAIN THIS TEXT. ANY MODIFICATIONS OF ANY KIND OF THE
//! SOFTWARE MUST BE EXPLICITLY STATED.
//!
//! For further information, see:
//! github.com/LuxUmbris/Patina/LICENSE.
//!
//! Authors: Vincent Noll

use crate::allocator::Region;
use std::cell::RefCell;
use std::marker::PhantomData;
use std::ops::{Add, Index, IndexMut};
use std::ptr::NonNull;
use std::sync::{Arc, Weak};

#[cfg(all(target_pointer_width = "64", any(unix, windows, target_os = "macos")))]
const DEFAULT_RESERVATION_BYTES: usize = 8 * 1024 * 1024 * 1024;

#[cfg(not(all(target_pointer_width = "64", any(unix, windows, target_os = "macos"))))]
const DEFAULT_RESERVATION_BYTES: usize = 1024 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Slot {
    index: usize,
    generation: u64,
}

#[derive(Clone, Copy)]
struct FreeSlot {
    index: usize,
    generation: u64,
}

#[derive(Clone, Debug)]
pub struct StableVecHandle {
    owner: Weak<()>,
    index: usize,
    generation: u64,
}

struct StableVecCore<T> {
    region: Option<Region>,
    base: NonNull<T>,
    base_offset: usize,
    capacity: usize,
    next: usize,
    generations: Vec<u64>,
    free: Vec<FreeSlot>,
    order: Vec<Slot>,
    identity: Arc<()>,
}

impl<T> StableVecCore<T> {
    fn pointer(&self, index: usize) -> *mut T {
        if size_of::<T>() == 0 {
            self.base.as_ptr()
        } else {
            // The index is within the reserved region and its page range was committed first.
            unsafe { self.base.as_ptr().add(index) }
        }
    }

    fn prepare_additional(&mut self, additional: usize) -> std::io::Result<()> {
        if additional > self.capacity.saturating_sub(self.order.len()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::OutOfMemory,
                "StableVec capacity exceeded",
            ));
        }

        let beyond_free = additional.saturating_sub(self.free.len());
        let end = self
            .next
            .checked_add(beyond_free)
            .ok_or_else(|| std::io::Error::other("StableVec capacity overflow"))?;
        if end > self.capacity {
            return Err(std::io::Error::new(
                std::io::ErrorKind::OutOfMemory,
                "StableVec capacity exceeded",
            ));
        }

        if let Some(region) = &mut self.region {
            let bytes = end
                .checked_mul(size_of::<T>())
                .and_then(|bytes| self.base_offset.checked_add(bytes))
                .ok_or_else(|| std::io::Error::other("StableVec size overflow"))?;
            region.commit_to(bytes)?;
        }
        self.generations
            .try_reserve(beyond_free)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        Ok(())
    }

    fn allocate(&mut self, value: T) -> Slot {
        let (index, generation) = if let Some(free) = self.free.pop() {
            (free.index, free.generation)
        } else {
            let index = self.next;
            self.next += 1;
            self.generations.push(0);
            (index, 0)
        };
        // `prepare_additional` committed the addressed pages before this write.
        unsafe { self.pointer(index).write(value) };
        Slot { index, generation }
    }

    fn retire(&mut self, slot: Slot) -> T {
        // The slot is occupied exactly once in `order`.
        let value = unsafe { self.pointer(slot.index).read() };
        let generation = self.generations[slot.index].wrapping_add(1);
        self.generations[slot.index] = generation;
        self.free.push(FreeSlot {
            index: slot.index,
            generation,
        });
        value
    }
}

pub struct StableVec<T> {
    core: RefCell<StableVecCore<T>>,
}

pub struct Iter<'a, T> {
    vec: &'a StableVec<T>,
    front: usize,
    back: usize,
}

pub struct IterMut<'a, T> {
    vec: *mut StableVec<T>,
    front: usize,
    back: usize,
    _marker: PhantomData<&'a mut StableVec<T>>,
}

impl<T> IterMut<'_, T> {
    fn element_pointer(&self, index: usize) -> Option<*mut T> {
        // The iterator's exclusive lifetime prevents structural edits.
        let vec = unsafe { &mut *self.vec };
        let core = vec.core.get_mut();
        let slot = *core.order.get(index)?;
        Some(core.pointer(slot.index))
    }
}

impl<'a, T> Iterator for Iter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let index = self.front;
        self.front += 1;
        self.vec.get(index)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.back - self.front;
        (len, Some(len))
    }
}

impl<'a, T> Iterator for IterMut<'a, T> {
    type Item = &'a mut T;

    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let index = self.front;
        self.front += 1;
        let pointer = self.element_pointer(index)?;
        // The iterator advances its bounds, so each unique slot is yielded once.
        Some(unsafe { &mut *pointer })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.back - self.front;
        (len, Some(len))
    }
}

impl<'a, T> DoubleEndedIterator for Iter<'a, T> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        self.vec.get(self.back)
    }
}

impl<'a, T> DoubleEndedIterator for IterMut<'a, T> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        let pointer = self.element_pointer(self.back)?;
        // The iterator advances its bounds, so each unique slot is yielded once.
        Some(unsafe { &mut *pointer })
    }
}

impl<'a, T> ExactSizeIterator for Iter<'a, T> {
    fn len(&self) -> usize {
        self.back - self.front
    }
}

impl<'a, T> ExactSizeIterator for IterMut<'a, T> {
    fn len(&self) -> usize {
        self.back - self.front
    }
}

impl<T> StableVec<T> {
    pub fn new() -> Self {
        Self::try_new().expect("Failed reserving StableVec region")
    }

    pub fn try_new() -> std::io::Result<Self> {
        if size_of::<T>() == 0 {
            return Self::try_with_capacity(usize::MAX);
        }
        let element_size = size_of::<T>().max(1);
        Self::try_with_capacity(DEFAULT_RESERVATION_BYTES / element_size)
    }

    pub fn with_capacity(capacity: usize) -> Option<Self> {
        Self::try_with_capacity(capacity).ok()
    }

    pub fn try_with_capacity(capacity: usize) -> std::io::Result<Self> {
        let element_size = size_of::<T>();
        let (region, base, base_offset) = if element_size == 0 || capacity == 0 {
            (None, NonNull::dangling(), 0)
        } else {
            let bytes = capacity
                .checked_mul(element_size)
                .ok_or_else(|| std::io::Error::other("StableVec size overflow"))?;
            let alignment = std::mem::align_of::<T>();
            let reserved = bytes
                .checked_add(alignment - 1)
                .ok_or_else(|| std::io::Error::other("StableVec size overflow"))?;
            let region = Region::reserve(reserved)?;
            let raw = region.base().as_ptr() as usize;
            let aligned = raw
                .checked_add(alignment - 1)
                .map(|address| address & !(alignment - 1))
                .ok_or_else(|| std::io::Error::other("StableVec address overflow"))?;
            let offset = aligned - raw;
            (
                Some(region),
                unsafe { NonNull::new_unchecked(aligned as *mut T) },
                offset,
            )
        };

        let mut generations = Vec::new();
        generations
            .try_reserve(capacity.min(1024))
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        Ok(Self {
            core: RefCell::new(StableVecCore {
                region,
                base,
                base_offset,
                capacity,
                next: 0,
                generations,
                free: Vec::new(),
                order: Vec::new(),
                identity: Arc::new(()),
            }),
        })
    }

    /// The reservation is fixed at construction; growing would invalidate the capacity contract.
    pub fn grow_to(&self, capacity: usize) -> std::io::Result<()> {
        let core = self.core.borrow();
        if capacity <= core.capacity {
            return Ok(());
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::OutOfMemory,
            "StableVec reservation cannot grow",
        ))
    }

    pub fn push(&self, value: T) -> std::io::Result<()> {
        let mut core = self.core.borrow_mut();
        core.order
            .try_reserve(1)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        core.prepare_additional(1)?;
        let slot = core.allocate(value);
        core.order.push(slot);
        Ok(())
    }

    pub fn prepare_push(&self) -> std::io::Result<()> {
        self.prepare_additional(1)
    }

    pub fn prepare_additional(&self, additional: usize) -> std::io::Result<()> {
        self.core.borrow_mut().prepare_additional(additional)
    }

    pub fn prepare_additional_relocating(&self, additional: usize) -> std::io::Result<()> {
        self.prepare_additional(additional)
    }

    pub fn pop(&mut self) -> Option<T> {
        self.pop_at(self.len().checked_sub(1)?)
    }

    pub fn len(&self) -> usize {
        self.core.borrow().order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn capacity(&self) -> usize {
        self.core.borrow().capacity
    }

    fn contiguous_start(core: &StableVecCore<T>) -> Option<usize> {
        let first = core.order.first()?.index;
        core.order
            .iter()
            .enumerate()
            .all(|(offset, slot)| first.checked_add(offset) == Some(slot.index))
            .then_some(first)
    }

    /// Returns the initialized values as a slice when their logical order is contiguous.
    pub fn as_slice(&self) -> Option<&[T]> {
        let core = self.core.borrow();
        let start = if core.order.is_empty() {
            0
        } else {
            Self::contiguous_start(&core)?
        };
        let pointer = core.pointer(start);
        Some(unsafe { std::slice::from_raw_parts(pointer, core.order.len()) })
    }

    /// Returns the initialized values as a mutable slice when their logical order is contiguous.
    pub fn as_mut_slice(&mut self) -> Option<&mut [T]> {
        let core = self.core.get_mut();
        let start = if core.order.is_empty() {
            0
        } else {
            Self::contiguous_start(core)?
        };
        let pointer = core.pointer(start);
        Some(unsafe { std::slice::from_raw_parts_mut(pointer, core.order.len()) })
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        let core = self.core.borrow();
        let slot = *core.order.get(index)?;
        let pointer = core.pointer(slot.index);
        Some(unsafe { &*pointer })
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        let core = self.core.get_mut();
        let slot = *core.order.get(index)?;
        Some(unsafe { &mut *core.pointer(slot.index) })
    }

    pub fn get_handle(&self, index: usize) -> Option<StableVecHandle> {
        let core = self.core.borrow();
        let slot = *core.order.get(index)?;
        Some(StableVecHandle {
            owner: Arc::downgrade(&core.identity),
            index: slot.index,
            generation: slot.generation,
        })
    }

    pub fn get_by_handle(&self, handle: &StableVecHandle) -> Option<&T> {
        let index = self.index_for_handle(handle)?;
        self.get(index)
    }

    pub fn get_mut_by_handle(&mut self, handle: &StableVecHandle) -> Option<&mut T> {
        let index = self.index_for_handle(handle)?;
        self.get_mut(index)
    }

    fn index_for_handle(&self, handle: &StableVecHandle) -> Option<usize> {
        let identity = handle.owner.upgrade()?;
        let core = self.core.borrow();
        if !Arc::ptr_eq(&core.identity, &identity) {
            return None;
        }
        core.order
            .iter()
            .position(|slot| slot.index == handle.index && slot.generation == handle.generation)
    }

    pub fn first(&self) -> Option<&T> {
        self.get(0)
    }

    pub fn first_mut(&mut self) -> Option<&mut T> {
        self.get_mut(0)
    }

    pub fn last(&self) -> Option<&T> {
        self.len().checked_sub(1).and_then(|index| self.get(index))
    }

    pub fn last_mut(&mut self) -> Option<&mut T> {
        self.len()
            .checked_sub(1)
            .and_then(|index| self.get_mut(index))
    }

    pub fn clear(&mut self) {
        while let Some(value) = self.pop() {
            drop(value);
        }
        let core = self.core.get_mut();
        if let Some(region) = &mut core.region {
            if region.decommit().is_ok() {
                core.next = 0;
                core.generations.clear();
                core.free.clear();
                core.identity = Arc::new(());
            }
        }
    }

    pub fn iter(&self) -> Iter<'_, T> {
        Iter {
            vec: self,
            front: 0,
            back: self.len(),
        }
    }

    pub fn iter_mut(&mut self) -> IterMut<'_, T> {
        let back = self.len();
        IterMut {
            vec: self,
            front: 0,
            back,
            _marker: PhantomData,
        }
    }

    fn pop_at(&mut self, index: usize) -> Option<T> {
        let core = self.core.get_mut();
        core.order.get(index)?;
        core.free.reserve(1);
        let slot = core.order.remove(index);
        Some(core.retire(slot))
    }

    fn remove(&mut self, index: usize) -> Option<T> {
        (index < self.len()).then(|| self.pop_at(index)).flatten()
    }

    pub fn pop_front(&mut self) -> Option<T> {
        self.remove(0)
    }

    pub fn truncate(&mut self, new_len: usize) -> bool {
        if new_len > self.len() {
            return false;
        }
        while self.len() > new_len {
            drop(self.pop());
        }
        true
    }

    pub fn reserve_append(&self, other: &Self) -> std::io::Result<()> {
        if std::ptr::eq(self, other) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "cannot append a StableVec to itself",
            ));
        }
        let other_len = other.len();
        let mut core = self.core.borrow_mut();
        core.order
            .try_reserve(other_len)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        core.prepare_additional(other_len)
    }

    pub fn append(&self, other: &mut Self) -> std::io::Result<()> {
        self.reserve_append(other)?;
        while let Some(value) = other.pop_front() {
            self.push(value)?;
        }
        Ok(())
    }
}

impl<T> Drop for StableVec<T> {
    fn drop(&mut self) {
        let core = self.core.get_mut();
        let mut guard = StableVecDropGuard { core };
        guard.drop_remaining();
    }
}

struct StableVecDropGuard<T> {
    core: *mut StableVecCore<T>,
}

impl<T> StableVecDropGuard<T> {
    fn drop_remaining(&mut self) {
        // Pop before dropping so unwinding can resume with only still-live values.
        let core = unsafe { &mut *self.core };
        while let Some(slot) = core.order.pop() {
            unsafe { std::ptr::drop_in_place(core.pointer(slot.index)) };
        }
    }
}

impl<T> Drop for StableVecDropGuard<T> {
    fn drop(&mut self) {
        self.drop_remaining();
    }
}

impl<T> Index<usize> for StableVec<T> {
    type Output = T;
    fn index(&self, index: usize) -> &Self::Output {
        self.get(index)
            .expect("Program terminated: StableVec out of bounds")
    }
}

impl<T> IndexMut<usize> for StableVec<T> {
    fn index_mut(&mut self, index: usize) -> &mut T {
        self.get_mut(index)
            .expect("Program terminated: StableVec out of bounds")
    }
}

impl<T> Default for StableVec<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Extend<T> for StableVec<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        for item in iter {
            self.push(item).expect("StableVec capacity exceeded");
        }
    }
}

impl<T> FromIterator<T> for StableVec<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut result = Self::new();
        result.extend(iter);
        result
    }
}

impl<'a, T> IntoIterator for &'a StableVec<T> {
    type Item = &'a T;
    type IntoIter = Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, T> IntoIterator for &'a mut StableVec<T> {
    type Item = &'a mut T;
    type IntoIter = IterMut<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl<T> IntoIterator for StableVec<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(mut self) -> Self::IntoIter {
        let mut result = Vec::with_capacity(self.len());
        while let Some(item) = self.pop_front() {
            result.push(item);
        }
        result.into_iter()
    }
}

impl<'a, T> std::iter::FusedIterator for Iter<'a, T> {}
impl<'a, T> std::iter::FusedIterator for IterMut<'a, T> {}

impl<T, const N: usize> From<[T; N]> for StableVec<T> {
    fn from(array: [T; N]) -> Self {
        array.into_iter().collect()
    }
}

impl<T: Clone> Clone for StableVec<T> {
    fn clone(&self) -> Self {
        let result = Self::with_capacity(self.capacity()).expect("Failed to allocate StableVec");
        for item in self.iter() {
            result
                .push(item.clone())
                .expect("StableVec capacity exceeded");
        }
        result
    }
}

impl<T: PartialEq> PartialEq for StableVec<T> {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}
impl<T: Eq> Eq for StableVec<T> {}
impl<T: std::fmt::Debug> std::fmt::Debug for StableVec<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}
impl<T: PartialOrd> PartialOrd for StableVec<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.iter().partial_cmp(other.iter())
    }
}
impl<T: Ord> Ord for StableVec<T> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.iter().cmp(other.iter())
    }
}
impl<T: std::hash::Hash> std::hash::Hash for StableVec<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.len().hash(state);
        for item in self.iter() {
            item.hash(state);
        }
    }
}
impl<T> Add<T> for StableVec<T> {
    type Output = Self;
    fn add(self, rhs: T) -> Self {
        self.push(rhs).expect("StableVec overflow");
        self
    }
}
