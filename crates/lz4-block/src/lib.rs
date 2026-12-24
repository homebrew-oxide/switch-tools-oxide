// SPDX-License-Identifier: BSD-2-Clause
// Copyright (c) 2011-2020, Yann Collet

//! `LZ4_compress_default` of liblz4 1.9.3 for one independent block.
//!
//! Other LZ4 compressors give valid blocks that differ byte for byte, this one
//! makes the same choices as the C library on a 64 bit little endian computer.

#![forbid(unsafe_code)]

const MIN_MATCH: usize = 4;
const LAST_LITERALS: usize = 5;
const MATCH_FIND_LIMIT: usize = 12;
const MAX_DISTANCE: usize = 0xFFFF;
/// Below this size the C library uses a table of 16 bit positions with one more hash bit.
const SMALL_INPUT: usize = 0x10000 + MATCH_FIND_LIMIT - 1;
const SKIP_TRIGGER: u32 = 6;

/// The largest input that one block can hold.
pub const MAX_INPUT: usize = 0x7E00_0000;

struct Table {
    positions: Vec<u32>,
    small: bool,
}

impl Table {
    fn new(length: usize) -> Self {
        let small = length < SMALL_INPUT;
        Self {
            positions: vec![0; if small { 1 << 13 } else { 1 << 12 }],
            small,
        }
    }

    fn hash(&self, input: &[u8], at: usize) -> usize {
        if self.small {
            (read32(input, at).wrapping_mul(2_654_435_761) >> (32 - 13)) as usize
        } else {
            let bytes = input[at..at + 8].try_into().expect("eight bytes");
            let sequence = u64::from_le_bytes(bytes);
            ((sequence << 24).wrapping_mul(889_523_592_379) >> (64 - 12)) as usize
        }
    }

    /// Stores `at` and returns the position that had the same hash before.
    fn replace(&mut self, hash: usize, at: usize) -> usize {
        std::mem::replace(&mut self.positions[hash], at as u32) as usize
    }

    fn in_range(&self, found: usize, at: usize) -> bool {
        self.small || found + MAX_DISTANCE >= at
    }
}

fn read32(input: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(input[at..at + 4].try_into().expect("four bytes"))
}

/// Writes the part of a length that does not fit in the four bits of the token.
fn put_length(out: &mut Vec<u8>, mut rest: usize) {
    while rest >= 255 {
        out.push(255);
        rest -= 255;
    }
    out.push(rest as u8);
}

/// Appends a token and its literals, and returns the index of the token.
fn put_literals(out: &mut Vec<u8>, literals: &[u8]) -> usize {
    let token = out.len();
    out.push((literals.len().min(15) << 4) as u8);
    if literals.len() >= 15 {
        put_length(out, literals.len() - 15);
    }
    out.extend_from_slice(literals);
    token
}

/// Compresses `input` into one LZ4 block.
///
/// # Panics
///
/// If `input` is longer than [`MAX_INPUT`].
pub fn compress(input: &[u8]) -> Vec<u8> {
    assert!(
        input.len() <= MAX_INPUT,
        "input is too long for one LZ4 block"
    );
    let mut out = Vec::with_capacity(input.len() + input.len() / 255 + 16);
    let anchor = if input.len() > MATCH_FIND_LIMIT {
        compress_matches(input, &mut out)
    } else {
        0
    };
    put_literals(&mut out, &input[anchor..]);
    out
}

/// Encodes all sequences that end with a match and returns where the last literals start.
fn compress_matches(input: &[u8], out: &mut Vec<u8>) -> usize {
    let search_end = input.len() - MATCH_FIND_LIMIT + 1;
    let match_end = input.len() - LAST_LITERALS;
    let mut table = Table::new(input.len());
    let mut anchor = 0;
    // Position 0 is already in the zeroed table.
    let mut at = 1;

    loop {
        let mut next = at;
        let mut step = 1;
        let mut attempts = 1 << SKIP_TRIGGER;
        let mut found = loop {
            at = next;
            next += step;
            step = attempts >> SKIP_TRIGGER;
            attempts += 1;
            if next > search_end {
                return anchor;
            }
            let found = table.replace(table.hash(input, at), at);
            if table.in_range(found, at) && read32(input, found) == read32(input, at) {
                break found;
            }
        };
        while at > anchor && found > 0 && input[at - 1] == input[found - 1] {
            at -= 1;
            found -= 1;
        }
        let mut token = put_literals(out, &input[anchor..at]);

        loop {
            out.extend_from_slice(&((at - found) as u16).to_le_bytes());
            let extra = input[at + MIN_MATCH..match_end]
                .iter()
                .zip(&input[found + MIN_MATCH..])
                .take_while(|(a, b)| a == b)
                .count();
            at += MIN_MATCH + extra;
            out[token] |= extra.min(15) as u8;
            if extra >= 15 {
                put_length(out, extra - 15);
            }
            anchor = at;
            if at >= search_end {
                return anchor;
            }

            table.replace(table.hash(input, at - 2), at - 2);
            found = table.replace(table.hash(input, at), at);
            if !(table.in_range(found, at) && read32(input, found) == read32(input, at)) {
                break;
            }
            token = put_literals(out, &[]);
        }
        at += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decompress(mut block: &[u8]) -> Vec<u8> {
        fn length(block: &mut &[u8], nibble: u8) -> usize {
            let mut length = usize::from(nibble);
            if nibble == 15 {
                loop {
                    let byte = block[0];
                    *block = &block[1..];
                    length += usize::from(byte);
                    if byte != 255 {
                        break;
                    }
                }
            }
            length
        }

        let mut out = Vec::new();
        loop {
            let token = block[0];
            block = &block[1..];
            let literals = length(&mut block, token >> 4);
            out.extend_from_slice(&block[..literals]);
            block = &block[literals..];
            if block.is_empty() {
                return out;
            }
            let offset = usize::from(u16::from_le_bytes([block[0], block[1]]));
            block = &block[2..];
            for _ in 0..length(&mut block, token & 15) + MIN_MATCH {
                out.push(out[out.len() - offset]);
            }
        }
    }

    #[test]
    fn matches_liblz4_on_short_inputs() {
        assert_eq!(compress(b""), [0]);
        assert_eq!(compress(b"abc"), [0x30, b'a', b'b', b'c']);
        assert_eq!(
            compress(&[b'a'; 32]),
            [0x1F, b'a', 1, 0, 7, 0x50, b'a', b'a', b'a', b'a', b'a']
        );
    }

    #[test]
    fn roundtrips_both_table_sizes() {
        for length in [13, 100, SMALL_INPUT - 1, SMALL_INPUT, 300_000] {
            let mut state = 1u32;
            let input: Vec<u8> = (0..length)
                .map(|i| {
                    state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    if i / 97 % 2 == 0 {
                        (state >> 16) as u8
                    } else {
                        (i % 7) as u8
                    }
                })
                .collect();
            assert_eq!(decompress(&compress(&input)), input, "length {length}");
        }
    }
}
