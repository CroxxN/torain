//! A byte vector that stores up to `N` bytes inline and spills to the heap
//! when it grows beyond that. Once spilled, it stays on the heap.

use std::borrow::{Borrow, BorrowMut};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, DerefMut};

pub struct MicroVec<const N: usize>(Repr<N>);

#[derive(Clone)]
enum Repr<const N: usize> {
    Inline { len: u8, buf: [u8; N] },
    Heap(Vec<u8>),
}

impl<const N: usize> MicroVec<N> {
    /// Compile-time guard: inline length is tracked in a `u8`.
    const CHECK: () = assert!(N <= u8::MAX as usize, "MicroVec<N> requires N <= 255");

    pub const fn new() -> Self {
        let () = Self::CHECK;
        Self(Repr::Inline { len: 0, buf: [0; N] })
    }

    pub fn with_capacity(cap: usize) -> Self {
        if cap <= N {
            Self::new()
        } else {
            let () = Self::CHECK;
            Self(Repr::Heap(Vec::with_capacity(cap)))
        }
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            Repr::Inline { len, .. } => *len as usize,
            Repr::Heap(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn capacity(&self) -> usize {
        match &self.0 {
            Repr::Inline { .. } => N,
            Repr::Heap(v) => v.capacity(),
        }
    }

    pub fn is_inline(&self) -> bool {
        matches!(self.0, Repr::Inline { .. })
    }

    pub fn as_slice(&self) -> &[u8] {
        match &self.0 {
            Repr::Inline { len, buf } => &buf[..*len as usize],
            Repr::Heap(v) => v,
        }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        match &mut self.0 {
            Repr::Inline { len, buf } => &mut buf[..*len as usize],
            Repr::Heap(v) => v,
        }
    }

    pub fn push(&mut self, byte: u8) {
        match &mut self.0 {
            Repr::Inline { len, buf } if (*len as usize) < N => {
                buf[*len as usize] = byte;
                *len += 1;
            }
            Repr::Inline { .. } => {
                self.spill(1);
                self.heap_mut().push(byte);
            }
            Repr::Heap(v) => v.push(byte),
        }
    }

    pub fn pop(&mut self) -> Option<u8> {
        match &mut self.0 {
            Repr::Inline { len, buf } => {
                if *len == 0 {
                    return None;
                }
                *len -= 1;
                Some(buf[*len as usize])
            }
            Repr::Heap(v) => v.pop(),
        }
    }

    pub fn extend_from_slice(&mut self, bytes: &[u8]) {
        match &mut self.0 {
            Repr::Inline { len, buf } if *len as usize + bytes.len() <= N => {
                let start = *len as usize;
                buf[start..start + bytes.len()].copy_from_slice(bytes);
                *len += bytes.len() as u8;
            }
            Repr::Inline { .. } => {
                self.spill(bytes.len());
                self.heap_mut().extend_from_slice(bytes);
            }
            Repr::Heap(v) => v.extend_from_slice(bytes),
        }
    }

    pub fn truncate(&mut self, new_len: usize) {
        match &mut self.0 {
            Repr::Inline { len, .. } => {
                if new_len < *len as usize {
                    *len = new_len as u8;
                }
            }
            Repr::Heap(v) => v.truncate(new_len),
        }
    }

    pub fn clear(&mut self) {
        self.truncate(0);
    }

    pub fn into_vec(self) -> Vec<u8> {
        match self.0 {
            Repr::Inline { len, buf } => buf[..len as usize].to_vec(),
            Repr::Heap(v) => v,
        }
    }

    /// Move inline contents to the heap, reserving room for `extra` more bytes.
    fn spill(&mut self, extra: usize) {
        if let Repr::Inline { len, buf } = &self.0 {
            let len = *len as usize;
            let mut v = Vec::with_capacity(len + extra);
            v.extend_from_slice(&buf[..len]);
            self.0 = Repr::Heap(v);
        }
    }

    fn heap_mut(&mut self) -> &mut Vec<u8> {
        match &mut self.0 {
            Repr::Heap(v) => v,
            Repr::Inline { .. } => unreachable!("heap_mut called on inline MicroVec"),
        }
    }
}

// ---- slice access -------------------------------------------------------

impl<const N: usize> Deref for MicroVec<N> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl<const N: usize> DerefMut for MicroVec<N> {
    fn deref_mut(&mut self) -> &mut [u8] {
        self.as_mut_slice()
    }
}

impl<const N: usize> AsRef<[u8]> for MicroVec<N> {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl<const N: usize> AsMut<[u8]> for MicroVec<N> {
    fn as_mut(&mut self) -> &mut [u8] {
        self.as_mut_slice()
    }
}

impl<const N: usize> Borrow<[u8]> for MicroVec<N> {
    fn borrow(&self) -> &[u8] {
        self.as_slice()
    }
}

impl<const N: usize> BorrowMut<[u8]> for MicroVec<N> {
    fn borrow_mut(&mut self) -> &mut [u8] {
        self.as_mut_slice()
    }
}

// ---- std traits (all defined over the slice, so inline == heap) ----------

impl<const N: usize> Default for MicroVec<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Clone for MicroVec<N> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<const N: usize> fmt::Debug for MicroVec<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.as_slice()).finish()
    }
}

impl<const N: usize, const M: usize> PartialEq<MicroVec<M>> for MicroVec<N> {
    fn eq(&self, other: &MicroVec<M>) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl<const N: usize> Eq for MicroVec<N> {}

impl<const N: usize> PartialEq<[u8]> for MicroVec<N> {
    fn eq(&self, other: &[u8]) -> bool {
        self.as_slice() == other
    }
}

impl<const N: usize> PartialEq<&[u8]> for MicroVec<N> {
    fn eq(&self, other: &&[u8]) -> bool {
        self.as_slice() == *other
    }
}

impl<const N: usize, const M: usize> PartialEq<[u8; M]> for MicroVec<N> {
    fn eq(&self, other: &[u8; M]) -> bool {
        self.as_slice() == other
    }
}

impl<const N: usize> PartialOrd for MicroVec<N> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl<const N: usize> Ord for MicroVec<N> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_slice().cmp(other.as_slice())
    }
}

impl<const N: usize> Hash for MicroVec<N> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state)
    }
}

// ---- conversions ---------------------------------------------------------

impl<const N: usize> From<&[u8]> for MicroVec<N> {
    fn from(bytes: &[u8]) -> Self {
        let mut v = Self::with_capacity(bytes.len());
        v.extend_from_slice(bytes);
        v
    }
}

impl<const N: usize, const M: usize> From<[u8; M]> for MicroVec<N> {
    fn from(bytes: [u8; M]) -> Self {
        Self::from(&bytes[..])
    }
}

impl<const N: usize, const M: usize> From<&[u8; M]> for MicroVec<N> {
    fn from(bytes: &[u8; M]) -> Self {
        Self::from(&bytes[..])
    }
}

impl<const N: usize> From<Vec<u8>> for MicroVec<N> {
    /// Keeps the existing allocation rather than copying back inline.
    fn from(v: Vec<u8>) -> Self {
        let () = Self::CHECK;
        Self(Repr::Heap(v))
    }
}

impl<const N: usize> From<MicroVec<N>> for Vec<u8> {
    fn from(v: MicroVec<N>) -> Self {
        v.into_vec()
    }
}

impl<const N: usize> Extend<u8> for MicroVec<N> {
    fn extend<I: IntoIterator<Item = u8>>(&mut self, iter: I) {
        for b in iter {
            self.push(b);
        }
    }
}

impl<'a, const N: usize> Extend<&'a u8> for MicroVec<N> {
    fn extend<I: IntoIterator<Item = &'a u8>>(&mut self, iter: I) {
        self.extend(iter.into_iter().copied())
    }
}

impl<const N: usize> FromIterator<u8> for MicroVec<N> {
    fn from_iter<I: IntoIterator<Item = u8>>(iter: I) -> Self {
        let mut v = Self::new();
        v.extend(iter);
        v
    }
}

impl<'a, const N: usize> IntoIterator for &'a MicroVec<N> {
    type Item = &'a u8;
    type IntoIter = std::slice::Iter<'a, u8>;
    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

/// Build a `MicroVec`. The inline size `N` is inferred from context.
///
/// ```
/// use microvec::{microvec, MicroVec};
/// let a: MicroVec<8> = microvec![];
/// let b: MicroVec<8> = microvec![1, 2, 3];
/// let c: MicroVec<8> = microvec![0; 20];
/// assert!(a.is_empty());
/// assert_eq!(b, [1, 2, 3]);
/// assert_eq!(c.len(), 20);
/// ```
#[macro_export]
macro_rules! microvec {
    () => {
        $crate::MicroVec::new()
    };
    ($elem:expr; $n:expr) => {{
        let n: usize = $n;
        let mut v = $crate::MicroVec::with_capacity(n);
        v.extend(::std::iter::repeat_n($elem as u8, n));
        v
    }};
    ($($x:expr),+ $(,)?) => {
        $crate::MicroVec::from(&[$($x as u8),+][..])
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::hash_map::DefaultHasher;

    fn hash_of<T: Hash>(t: &T) -> u64 {
        let mut h = DefaultHasher::new();
        t.hash(&mut h);
        h.finish()
    }

    #[test]
    fn empty() {
        let v: MicroVec<4> = MicroVec::new();
        assert!(v.is_empty());
        assert!(v.is_inline());
        assert_eq!(v.capacity(), 4);
        assert_eq!(v.as_slice(), &[] as &[u8]);
    }

    #[test]
    fn fill_exactly_n_stays_inline() {
        let mut v: MicroVec<4> = MicroVec::new();
        for i in 0..4 {
            v.push(i);
        }
        assert!(v.is_inline());
        assert_eq!(v, [0, 1, 2, 3]);
    }

    #[test]
    fn push_past_n_spills() {
        let mut v: MicroVec<4> = MicroVec::from([0, 1, 2, 3]);
        v.push(4);
        assert!(!v.is_inline());
        assert_eq!(v, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn extend_from_slice_spills_and_preserves() {
        let mut v: MicroVec<4> = MicroVec::from([9, 8]);
        v.extend_from_slice(&[7, 6]);
        assert!(v.is_inline());
        v.extend_from_slice(&[5]);
        assert!(!v.is_inline());
        assert_eq!(v, [9, 8, 7, 6, 5]);
    }

    #[test]
    fn pop_and_truncate_both_reprs() {
        let mut v: MicroVec<4> = MicroVec::from([1, 2, 3]);
        assert_eq!(v.pop(), Some(3));
        v.truncate(1);
        assert_eq!(v, [1]);
        v.truncate(10);
        assert_eq!(v, [1]);
        assert_eq!(v.pop(), Some(1));
        assert_eq!(v.pop(), None);

        let mut h: MicroVec<2> = MicroVec::from([1, 2, 3, 4]);
        assert!(!h.is_inline());
        assert_eq!(h.pop(), Some(4));
        h.truncate(1);
        assert_eq!(h, [1]);
        h.clear();
        assert!(h.is_empty());
        assert!(!h.is_inline(), "heap vectors never move back inline");
    }

    #[test]
    fn eq_and_hash_ignore_repr() {
        let inline: MicroVec<8> = MicroVec::from([1, 2, 3]);
        let heap: MicroVec<8> = MicroVec::from(vec![1, 2, 3]);
        assert!(inline.is_inline() && !heap.is_inline());
        assert_eq!(inline, heap);
        assert_eq!(hash_of(&inline), hash_of(&heap));
    }

    #[test]
    fn deref_mut_and_slice_methods() {
        let mut v: MicroVec<4> = microvec![3, 1, 2];
        v.sort();
        assert_eq!(&v[..], &[1, 2, 3]);
        v[0] = 9;
        assert!(v.starts_with(&[9]));
    }

    #[test]
    fn conversions() {
        let v: MicroVec<4> = (0u8..6).collect();
        assert_eq!(v.len(), 6);
        let back: Vec<u8> = v.clone().into();
        assert_eq!(back, vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(v.into_vec(), back);
    }

    #[test]
    fn macro_forms() {
        let a: MicroVec<4> = microvec![];
        let b: MicroVec<4> = microvec![1, 2, 3,];
        let c: MicroVec<4> = microvec![7; 3];
        let d: MicroVec<4> = microvec![0; 20];
        assert!(a.is_empty());
        assert_eq!(b, [1, 2, 3]);
        assert_eq!(c, [7, 7, 7]);
        assert!(c.is_inline());
        assert_eq!(d.len(), 20);
        assert!(!d.is_inline());
    }
}
