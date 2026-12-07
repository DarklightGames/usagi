//! `qsort`, which `appQsort` calls (`Core/Src/UnAnsi.cpp`) to sort a
//! package's name, import and export tables by how often each is used. It
//! isn't stable, so the order of equal entries is what this particular
//! algorithm leaves.
//!
//! UCC runs under Wine, whose built-in `msvcr71` is what `Core.dll` imports
//! `qsort` from (the game's own `MSVCR71.dll` is passed over: Wine reports it
//! as `builtin` with `WINEDEBUG=+loaddll`). This is Wine's `qsort`
//! (`dlls/msvcrt/misc.c`, `quick_sort` and `small_sort`): a quicksort on the
//! median of the first, middle and last items that sorts runs of 8 or fewer
//! by repeatedly moving the largest to the end.

/// Sorts `items` as Wine's `qsort` does with `compare`.
pub fn qsort<T>(items: &mut [T], mut compare: impl FnMut(&T, &T) -> i32) {
    let n = items.len();
    if n < 2 {
        return;
    }
    let mut cmp = |items: &[T], a: usize, b: usize| compare(&items[a], &items[b]);
    let mut stack = vec![(0usize, n - 1)];
    while let Some((beg, end)) = stack.pop() {
        if end - beg < 8 {
            // `small_sort`.
            for e in (2..=end - beg + 1).rev() {
                let mut max = beg;
                let mut last = beg;
                for i in 1..e {
                    last = beg + i;
                    if cmp(items, last, max) > 0 {
                        max = last;
                    }
                }
                if last != max {
                    items.swap(last, max);
                }
            }
            continue;
        }
        // `quick_sort`. `lo` and `hi` are signed: `hi` can go below `beg`.
        let (mut lo, mut hi) = (beg as isize, end as isize);
        let mut med = lo + (hi - lo + 1) / 2;
        let at = |i: isize| i as usize;
        if cmp(items, at(lo), at(med)) > 0 {
            items.swap(at(lo), at(med));
        }
        if cmp(items, at(lo), at(hi)) > 0 {
            items.swap(at(lo), at(hi));
        }
        if cmp(items, at(med), at(hi)) > 0 {
            items.swap(at(med), at(hi));
        }
        lo += 1;
        hi -= 1;
        loop {
            while lo <= hi {
                if lo != med && cmp(items, at(lo), at(med)) > 0 {
                    break;
                }
                lo += 1;
            }
            while med != hi {
                if cmp(items, at(hi), at(med)) <= 0 {
                    break;
                }
                hi -= 1;
            }
            if hi < lo {
                break;
            }
            items.swap(at(lo), at(hi));
            if hi == med {
                med = lo;
            }
            lo += 1;
            hi -= 1;
        }
        while hi > beg as isize {
            if hi != med && cmp(items, at(hi), at(med)) != 0 {
                break;
            }
            hi -= 1;
        }
        if hi - beg as isize >= end as isize - lo {
            stack.push((beg, at(hi)));
            stack.push((at(lo), end));
        } else {
            stack.push((at(lo), end));
            stack.push((beg, at(hi)));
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
