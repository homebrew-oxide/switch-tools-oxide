// SPDX-License-Identifier: ISC

//! Compressor for the backwards ("bottom") LZ format used by KIP segments.

const MIN_LEN: usize = 3;
const MAX_LEN: usize = 18;
const MIN_DIST: usize = 3;
const MAX_DIST: usize = 0x1002;
const HASH_BITS: u32 = 15;
const NONE: usize = usize::MAX;

/// Hash chains over the 3 byte prefixes of the reversed input.
struct Matcher<'a> {
    r: &'a [u8],
    head: Vec<usize>,
    prev: Vec<usize>,
    inserted: usize,
}

impl<'a> Matcher<'a> {
    fn new(r: &'a [u8]) -> Self {
        Self {
            r,
            head: vec![NONE; 1 << HASH_BITS],
            prev: vec![NONE; r.len()],
            inserted: 0,
        }
    }

    fn hash(&self, p: usize) -> usize {
        let key = u32::from_le_bytes([self.r[p], self.r[p + 1], self.r[p + 2], 0]);
        (key.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize
    }

    /// Longest match at `p` as `(len, dist)`, preferring the nearest one.
    fn search(&mut self, p: usize) -> Option<(usize, usize)> {
        let r = self.r;
        if p + MIN_LEN > r.len() {
            return None;
        }
        // The lazy check looks ahead, so the chains may already hold positions
        // past a later `p`; those are skipped during the walk.
        while self.inserted <= p {
            let h = self.hash(self.inserted);
            self.prev[self.inserted] = self.head[h];
            self.head[h] = self.inserted;
            self.inserted += 1;
        }
        let limit = MAX_LEN.min(r.len() - p);
        let mut best = None;
        let mut best_len = MIN_LEN - 1;
        let mut q = self.head[self.hash(p)];
        while q != NONE {
            if q < p {
                let dist = p - q;
                if dist > MAX_DIST {
                    break;
                }
                if dist >= MIN_DIST {
                    let len = (0..limit.min(dist))
                        .take_while(|&k| r[p + k] == r[q + k])
                        .count();
                    if len > best_len {
                        best_len = len;
                        best = Some((len, dist));
                        if len == limit {
                            break;
                        }
                    }
                }
            }
            q = self.prev[q];
        }
        best
    }
}

/// Compresses `data`, or stores it padded with an empty footer if that is no larger.
pub fn compress(data: &[u8]) -> Vec<u8> {
    let n = data.len();
    let r: Vec<u8> = data.iter().rev().copied().collect();
    let mut matcher = Matcher::new(&r);

    let mut s = Vec::with_capacity(n + n / 8 + 1);
    let mut flag_at = 0;
    let mut tokens = 0usize;
    let mut p = 0;
    let (mut best_out, mut best_raw) = (0, n);

    while p < n {
        if tokens.is_multiple_of(8) {
            flag_at = s.len();
            s.push(0);
        }

        let mut found = matcher.search(p);
        if let Some((len, _)) = found
            && p + len < n
        {
            // A literal now is better if it lets a longer match start at the next byte.
            let next = matcher.search(p + len).map_or(1, |m| m.0);
            let post = matcher.search(p + 1).map_or(1, |m| m.0);
            if len + next <= 1 + post {
                found = None;
            }
        }

        s[flag_at] <<= 1;
        match found {
            Some((len, dist)) => {
                s[flag_at] |= 1;
                let d = dist - MIN_DIST;
                s.push((((len - MIN_LEN) << 4) | (d >> 8)) as u8);
                s.push(d as u8);
                p += len;
            }
            None => {
                s.push(r[p]);
                p += 1;
            }
        }
        tokens += 1;

        if s.len() + (n - p) < best_out + best_raw {
            best_out = s.len();
            best_raw = n - p;
        }
    }

    if !tokens.is_multiple_of(8) {
        s[flag_at] <<= 8 - tokens % 8;
    }

    if best_out == 0 || n + 4 < ((best_out + best_raw + 3) & !3) + 8 {
        let mut out = data.to_vec();
        out.resize(n.next_multiple_of(4) + 4, 0);
        return out;
    }

    let body = best_raw + best_out;
    let pad = body.next_multiple_of(4) - body;
    let hdr_len = 12 + pad;
    let mut out = Vec::with_capacity(body + hdr_len);
    out.extend_from_slice(&data[..best_raw]);
    out.extend(s[..best_out].iter().rev());
    out.resize(body + pad, 0xFF);
    // The growth on decompression may be negative before the footer is counted.
    for word in [
        (best_out + hdr_len) as u32,
        hdr_len as u32,
        ((n - body) as u32).wrapping_sub(hdr_len as u32),
    ] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(data: &[u8]) -> Vec<u8> {
        let mut out = data.to_vec();
        out.resize(data.len().next_multiple_of(4) + 4, 0);
        out
    }

    fn decompress(packed: &[u8]) -> Vec<u8> {
        let end = packed.len();
        let word = |at: usize| u32::from_le_bytes(packed[at..at + 4].try_into().unwrap());
        let (size, hdr_len, delta) = (word(end - 12), word(end - 8), word(end - 4));
        let n = (end as u32).wrapping_add(delta) as usize;
        let raw = end - size as usize;

        let mut s = packed[raw..end - hdr_len as usize].iter().rev().copied();
        let mut r = Vec::with_capacity(n - raw);
        let (mut flags, mut left) = (0u8, 0);
        while r.len() < n - raw {
            if left == 0 {
                flags = s.next().unwrap();
                left = 8;
            }
            let first = s.next().unwrap();
            if flags & 0x80 == 0 {
                r.push(first);
            } else {
                let low = s.next().unwrap();
                let dist = (usize::from(first & 0x0F) << 8 | usize::from(low)) + MIN_DIST;
                for _ in 0..usize::from(first >> 4) + MIN_LEN {
                    r.push(r[r.len() - dist]);
                }
            }
            flags <<= 1;
            left -= 1;
        }
        assert_eq!(s.next(), None);

        let mut data = packed[..raw].to_vec();
        data.extend(r.iter().rev());
        data
    }

    fn roundtrip(data: &[u8]) {
        let packed = compress(data);
        assert_eq!(packed.len() % 4, 0);
        if packed != stored(data) {
            assert_eq!(decompress(&packed), data, "len {}", data.len());
        }
    }

    fn noise(len: usize) -> Vec<u8> {
        let mut x = 0x2545_F491u32;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn roundtrips() {
        for len in (0..80).chain([0x1001, 0x1002, 0x1003, 0x1005, 20_000]) {
            roundtrip(&noise(len));
            roundtrip(&vec![0; len]);
            roundtrip(&(0..len).map(|i| (i % 7) as u8).collect::<Vec<_>>());
        }
        for period in [18, 0xFFF, 0x1002, 0x1003] {
            let data = noise(period).repeat(3);
            roundtrip(&data);
            roundtrip(&[data, noise(500)].concat());
            roundtrip(&[noise(500), noise(period).repeat(3)].concat());
        }
    }

    #[test]
    fn stores_what_does_not_shrink() {
        assert_eq!(compress(b""), [0; 4]);
        assert_eq!(compress(b"abcde"), b"abcde\0\0\0\0\0\0\0");
    }

    #[test]
    fn known_outputs() {
        assert_eq!(
            compress(&[0; 64]),
            [
                1, 16, 128, 15, 240, 15, 240, 9, 144, 3, 48, 0, 0, 0, 0, 0, //
                31, 255, 255, 255, 32, 0, 0, 0, 15, 0, 0, 0, 32, 0, 0, 0, //
            ]
        );
        assert_eq!(
            compress(&b"abc".repeat(12)),
            [
                9, 144, 9, 144, 3, 48, 0, 0, 97, 98, 99, 30, 24, 0, 0, 0, //
                12, 0, 0, 0, 12, 0, 0, 0, //
            ]
        );
        let mut data: Vec<u8> = (0..16).collect();
        data.extend([b'z'; 48]);
        assert_eq!(
            compress(&data),
            [
                0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, //
                3, 48, 15, 240, 9, 144, 3, 48, 0, 0, 122, 122, 122, 31, 255, 255, //
                28, 0, 0, 0, 14, 0, 0, 0, 20, 0, 0, 0, //
            ]
        );
    }
}
