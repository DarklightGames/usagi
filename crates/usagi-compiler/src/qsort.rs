//! The C runtime's `qsort`, which `appQsort` calls (`Core/Src/UnAnsi.cpp`) to
//! sort a package's name, import and export tables by how often each is
//! used. It isn't stable, so the order of equal entries is what this
//! particular algorithm leaves: a quicksort on the median of the first,
//! middle and last items, that sorts runs of 8 or fewer by repeatedly moving
//! the largest to the end.

const CUTOFF: isize = 8;

/// Sorts `items` as the Microsoft C runtime's `qsort` does with `compare`.
pub fn qsort<T>(items: &mut [T], mut compare: impl FnMut(&T, &T) -> i32) {
    let num = items.len() as isize;
    if num < 2 {
        return;
    }
    // Signed, as the pointers are: `higuy` can go below `lo`.
    let mut cmp = |items: &[T], a: isize, b: isize| compare(&items[a as usize], &items[b as usize]);
    let swap = |items: &mut [T], a: isize, b: isize| items.swap(a as usize, b as usize);
    let mut stack: Vec<(isize, isize)> = Vec::new();
    let (mut lo, mut hi) = (0isize, num - 1);
    loop {
        let size = hi - lo + 1;
        if size <= CUTOFF {
            // `__shortsort`.
            while hi > lo {
                let mut max = lo;
                for p in lo + 1..=hi {
                    if cmp(items, p, max) > 0 {
                        max = p;
                    }
                }
                swap(items, max, hi);
                hi -= 1;
            }
        } else {
            let mut mid = lo + size / 2;
            if cmp(items, lo, mid) > 0 {
                swap(items, lo, mid);
            }
            if cmp(items, lo, hi) > 0 {
                swap(items, lo, hi);
            }
            if cmp(items, mid, hi) > 0 {
                swap(items, mid, hi);
            }
            let (mut loguy, mut higuy) = (lo, hi);
            loop {
                if mid > loguy {
                    loop {
                        loguy += 1;
                        if !(loguy < mid && cmp(items, loguy, mid) <= 0) {
                            break;
                        }
                    }
                }
                if mid <= loguy {
                    loop {
                        loguy += 1;
                        if !(loguy <= hi && cmp(items, loguy, mid) <= 0) {
                            break;
                        }
                    }
                }
                loop {
                    higuy -= 1;
                    if !(higuy > mid && cmp(items, higuy, mid) > 0) {
                        break;
                    }
                }
                if higuy < loguy {
                    break;
                }
                swap(items, loguy, higuy);
                if mid == higuy {
                    mid = loguy;
                }
            }
            higuy += 1;
            if mid < higuy {
                loop {
                    higuy -= 1;
                    if !(higuy > mid && cmp(items, higuy, mid) == 0) {
                        break;
                    }
                }
            }
            if mid >= higuy {
                loop {
                    higuy -= 1;
                    if !(higuy > lo && cmp(items, higuy, mid) == 0) {
                        break;
                    }
                }
            }
            if higuy - lo >= hi - loguy {
                if lo < higuy {
                    stack.push((lo, higuy));
                }
                if loguy < hi {
                    lo = loguy;
                    continue;
                }
            } else {
                if loguy < hi {
                    stack.push((loguy, hi));
                }
                if lo < higuy {
                    hi = higuy;
                    continue;
                }
            }
        }
        match stack.pop() {
            Some((l, h)) => {
                lo = l;
                hi = h;
            }
            None => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::qsort;

    #[test]
    fn sorts() {
        let mut items: Vec<i32> = (0..200).map(|i| (i * 7919) % 101).collect();
        qsort(&mut items, |a, b| b - a);
        assert!(items.windows(2).all(|w| w[0] >= w[1]));
    }

    #[test]
    fn short_runs_move_the_largest_to_the_end() {
        // Sorted by descending count: equal items keep the order the
        // short sort leaves, not necessarily the input's.
        let mut items = vec![(1, 'a'), (1, 'b'), (2, 'c')];
        qsort(&mut items, |a, b| b.0 - a.0);
        assert_eq!(items[0], (2, 'c'));
    }
}

#[cfg(test)]
mod brute {
    use super::qsort;

    #[test]
    fn small_inputs() {
        for n in 2..14usize {
            for seed in 0..300u64 {
                let mut x = seed.wrapping_mul(2654435761) + 1;
                let mut items: Vec<i32> = (0..n)
                    .map(|_| {
                        x = x
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                        ((x >> 33) % 5) as i32
                    })
                    .collect();
                let orig = items.clone();
                qsort(&mut items, |a, b| b - a);
                assert!(
                    items.windows(2).all(|w| w[0] >= w[1]),
                    "{orig:?} -> {items:?}"
                );
            }
        }
    }
}
