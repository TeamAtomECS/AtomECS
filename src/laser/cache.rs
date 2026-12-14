//! Copies lasers out of the ECS, so that they can be read quickly for every atom.

/// The lasers in a simulation, held in one contiguous array of fixed size.
///
/// There are only a few lasers, but they are read for every atom. Copying them into an array means that
/// the loop over atoms does not query the ECS or allocate memory.
pub(crate) struct LaserCache<L: Copy, const N: usize> {
    lasers: [L; N],
    len: usize,
}
impl<L: Copy, const N: usize> LaserCache<L, N> {
    /// Returns `None` if there are no lasers. Panics if there are more than `N`.
    pub fn new(lasers: impl IntoIterator<Item = L>) -> Option<Self> {
        let mut lasers = lasers.into_iter().peekable();
        // Unused elements are never read, so any laser will do.
        let mut cache = LaserCache {
            lasers: [*lasers.peek()?; N],
            len: 0,
        };
        for laser in lasers {
            if cache.len == N {
                panic_too_many_lasers::<N>();
            }
            cache.lasers[cache.len] = laser;
            cache.len += 1;
        }
        Some(cache)
    }

    pub fn iter(&self) -> std::slice::Iter<'_, L> {
        self.lasers[..self.len].iter()
    }
}

pub(crate) fn panic_too_many_lasers<const N: usize>() -> ! {
    panic!(
        "There are more than {} lasers in the simulation. Increase the beam limit `N` of `LaserPlugin::<N>`, \
         and of any other plugins which use it.",
        N
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_laser_cache() {
        assert!(LaserCache::<i32, 3>::new([]).is_none());
        for len in 1..=3 {
            let cache = LaserCache::<i32, 3>::new(0..len).unwrap();
            assert!(cache.iter().copied().eq(0..len));
        }
    }

    #[test]
    #[should_panic(expected = "more than 3 lasers")]
    fn test_laser_cache_too_many() {
        LaserCache::<i32, 3>::new(0..4);
    }
}
