//! Induced-sorting suffix array construction (SA-IS, Nong–Zhang–Chan 2009) in `O(n)` time.

const EMPTY: u32 = u32::MAX;

/// Build the suffix array of `stream` (whose symbols lie in `1..=max_val`) in `O(n)` worst-case
/// time using SA-IS.
///
/// Temporarily appends and removes a `0` sentinel on `stream` to avoid copying the input slice.
#[must_use]
pub fn build_suffix_array_sais(stream: &mut Vec<u32>, max_val: usize) -> Vec<u32> {
    let n = stream.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![0];
    }

    stream.push(0);
    let mut sa = sais_recursive(stream, max_val + 1);
    stream.pop();

    // `sa[0]` is always the appended sentinel position `n`.
    sa.copy_within(1.., 0);
    sa.pop();
    sa
}

/// Compact 1-bit-per-position S/L type classification (`1` = S-type, `0` = L-type).
struct TypeBits(Vec<u64>);

impl TypeBits {
    fn classify(s: &[u32]) -> Self {
        let m = s.len();
        let mut bits = Self(vec![0u64; m.div_ceil(64)]);
        bits.set_small(m - 1);
        for i in (0..m - 1).rev() {
            let is_small = match s[i].cmp(&s[i + 1]) {
                std::cmp::Ordering::Less => true,
                std::cmp::Ordering::Greater => false,
                std::cmp::Ordering::Equal => bits.is_small(i + 1),
            };
            if is_small {
                bits.set_small(i);
            }
        }
        bits
    }

    fn set_small(&mut self, idx: usize) {
        self.0[idx >> 6] |= 1u64 << (idx & 63);
    }

    fn is_small(&self, idx: usize) -> bool {
        (self.0[idx >> 6] & (1u64 << (idx & 63))) != 0
    }

    fn is_lms(&self, idx: usize) -> bool {
        idx > 0 && self.is_small(idx) && !self.is_small(idx - 1)
    }
}

/// SA-IS core on `s` where `s[s.len() - 1] == 0` is a unique minimum sentinel and every other
/// symbol lies in `1..alphabet_size`.
fn sais_recursive(s: &[u32], alphabet_size: usize) -> Vec<u32> {
    let m = s.len();
    if m <= 2 {
        return if m == 2 { vec![1, 0] } else { vec![0] };
    }

    let types = TypeBits::classify(s);
    let bucket_sizes = count_buckets(s, alphabet_size);
    let mut cursors = vec![0u32; alphabet_size];
    let mut sa = vec![EMPTY; m];

    // Step 1: place all LMS positions at bucket tails and induce-sort all LMS substrings.
    fill_bucket_tails(&bucket_sizes, &mut cursors);
    let mut lms_count = 0usize;
    for (pos, &sym) in s.iter().enumerate().skip(1) {
        if types.is_lms(pos) {
            let bucket = sym as usize;
            cursors[bucket] -= 1;
            sa[cursors[bucket] as usize] = to_u32(pos);
            lms_count += 1;
        }
    }
    induce_sort(s, &types, &bucket_sizes, &mut cursors, &mut sa);

    // Step 2: assign lexicographical names to sorted LMS substrings and build reduced string `s1`.
    let (s1, lms_positions, distinct_names) = name_lms_substrings(s, &types, &sa, lms_count);
    let num_lms = lms_positions.len();

    let sa1 = if distinct_names == num_lms {
        let mut direct = vec![0u32; num_lms];
        for (idx, &name) in s1.iter().enumerate() {
            direct[name as usize] = to_u32(idx);
        }
        direct
    } else {
        sais_recursive(&s1, distinct_names)
    };
    drop(s1);

    // Step 3: place LMS suffixes in exact sorted order from `sa1` and run final induced sort.
    sa.fill(EMPTY);
    fill_bucket_tails(&bucket_sizes, &mut cursors);
    for &lms_idx in sa1.iter().rev() {
        let pos = lms_positions[lms_idx as usize] as usize;
        let bucket = s[pos] as usize;
        cursors[bucket] -= 1;
        sa[cursors[bucket] as usize] = to_u32(pos);
    }
    drop(sa1);
    drop(lms_positions);

    induce_sort(s, &types, &bucket_sizes, &mut cursors, &mut sa);
    sa
}

fn count_buckets(s: &[u32], alphabet_size: usize) -> Vec<u32> {
    let mut sizes = vec![0u32; alphabet_size];
    for &ch in s {
        sizes[ch as usize] += 1;
    }
    sizes
}

fn fill_bucket_heads(sizes: &[u32], heads: &mut [u32]) {
    let mut offset = 0u32;
    for (slot, &size) in heads.iter_mut().zip(sizes.iter()) {
        *slot = offset;
        offset += size;
    }
}

fn fill_bucket_tails(sizes: &[u32], tails: &mut [u32]) {
    let mut offset = 0u32;
    for (slot, &size) in tails.iter_mut().zip(sizes.iter()) {
        offset += size;
        *slot = offset;
    }
}

fn induce_sort(
    s: &[u32],
    types: &TypeBits,
    bucket_sizes: &[u32],
    cursors: &mut [u32],
    sa: &mut [u32],
) {
    let m = s.len();

    // Pass A: induce L-type suffixes left-to-right.
    fill_bucket_heads(bucket_sizes, cursors);
    for i in 0..m {
        let pos = sa[i];
        if pos != EMPTY && pos > 0 {
            let prev = (pos - 1) as usize;
            if !types.is_small(prev) {
                let bucket = s[prev] as usize;
                let dst = cursors[bucket] as usize;
                cursors[bucket] += 1;
                sa[dst] = to_u32(prev);
            }
        }
    }

    // Pass B: induce S-type suffixes right-to-left.
    fill_bucket_tails(bucket_sizes, cursors);
    for i in (0..m).rev() {
        let pos = sa[i];
        if pos != EMPTY && pos > 0 {
            let prev = (pos - 1) as usize;
            if types.is_small(prev) {
                let bucket = s[prev] as usize;
                cursors[bucket] -= 1;
                sa[cursors[bucket] as usize] = to_u32(prev);
            }
        }
    }
}

fn name_lms_substrings(
    s: &[u32],
    types: &TypeBits,
    sa: &[u32],
    lms_count: usize,
) -> (Vec<u32>, Vec<u32>, usize) {
    let m = s.len();
    // Two LMS positions can never be adjacent, so `pos / 2` uniquely indexes every LMS position.
    let mut names = vec![EMPTY; m / 2 + 1];
    let mut prev_lms: Option<usize> = None;
    let mut current_name = 0u32;

    for &pos_u32 in sa {
        let pos = pos_u32 as usize;
        if !types.is_lms(pos) {
            continue;
        }
        if let Some(prev) = prev_lms
            && !lms_substrings_equal(s, types, prev, pos)
        {
            current_name += 1;
        }
        names[pos / 2] = current_name;
        prev_lms = Some(pos);
    }

    let mut s1 = Vec::with_capacity(lms_count);
    let mut lms_positions = Vec::with_capacity(lms_count);
    for pos in 1..m {
        if types.is_lms(pos) {
            s1.push(names[pos / 2]);
            lms_positions.push(to_u32(pos));
        }
    }

    (s1, lms_positions, current_name as usize + 1)
}

fn lms_substrings_equal(s: &[u32], types: &TypeBits, a: usize, b: usize) -> bool {
    let sentinel = s.len() - 1;
    if a == sentinel || b == sentinel {
        return false;
    }

    let mut offset = 0usize;
    loop {
        let ia = a + offset;
        let ib = b + offset;
        if s[ia] != s[ib] || types.is_small(ia) != types.is_small(ib) {
            return false;
        }
        if offset > 0 {
            let a_lms = types.is_lms(ia);
            let b_lms = types.is_lms(ib);
            if a_lms && b_lms {
                return true;
            }
            if a_lms || b_lms {
                return false;
            }
        }
        offset += 1;
    }
}

fn to_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}
