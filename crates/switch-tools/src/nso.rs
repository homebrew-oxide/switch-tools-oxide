// SPDX-License-Identifier: ISC
// Copyright 2017 plutoo

//! NSO programs, the format of the executables of the system.

use sha2::{Digest, Sha256};

use crate::elf::Elf;
use crate::{Error, Result, put_u32};

const HEADER_SIZE: usize = 0x100;

/// The NSO of the program `elf`.
pub fn build(elf: &[u8]) -> Result<Vec<u8>> {
    let elf = Elf::parse(elf)?;
    let mut nso = vec![0; HEADER_SIZE];
    nso[..4].copy_from_slice(b"NSO0");
    put_u32(&mut nso, 0x0C, 0x3F);
    nso[0x40..0x60].copy_from_slice(&elf.build_id()?);

    let field = |value: u64| {
        u32::try_from(value).map_err(|_| Error::new("Invalid ELF: program is too large!"))
    };
    for (index, segment) in elf.segments().iter().enumerate() {
        let contents = elf.contents(segment)?;
        if contents.len() > lz4_block::MAX_INPUT {
            return Err(Error::new("Failed to compress!"));
        }
        // Text and read-only data hold their alignment here, the writable data its bss.
        let extra = if index == 2 {
            segment
                .memory_size
                .checked_sub(segment.file_size)
                .ok_or_else(|| Error::new("Invalid ELF: segment is larger than its memory!"))?
        } else {
            1
        };
        let compressed = lz4_block::compress(contents);
        let header = 0x10 + index * 0x10;
        let file_offset = field(nso.len() as u64)?;
        put_u32(&mut nso, header, file_offset);
        put_u32(&mut nso, header + 4, field(segment.address)?);
        put_u32(&mut nso, header + 8, field(segment.file_size)?);
        put_u32(&mut nso, header + 12, field(extra)?);
        put_u32(&mut nso, 0x60 + index * 4, field(compressed.len() as u64)?);
        nso[0xA0 + index * 0x20..][..0x20].copy_from_slice(&Sha256::digest(contents));
        nso.extend_from_slice(&compressed);
    }
    Ok(nso)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elf::tests::program;

    #[test]
    fn describes_the_compressed_segments() {
        let elf = program(&[(0, b"abc", 3), (0x1000, b"", 0), (0x2000, b"d", 0x41)]);
        let nso = build(&elf).unwrap();
        assert_eq!(&nso[0x10..0x20], b"\0\x01\0\0\0\0\0\0\x03\0\0\0\x01\0\0\0");
        assert_eq!(
            &nso[0x30..0x40],
            b"\x05\x01\0\0\0\x20\0\0\x01\0\0\0\x40\0\0\0"
        );
        assert_eq!(&nso[0x60..0x6C], b"\x04\0\0\0\x01\0\0\0\x02\0\0\0");
        assert_eq!(&nso[0x100..], b"\x30abc\0\x10d");
        // SHA-256 of "abc".
        assert_eq!(&nso[0xA0..0xA4], [0xBA, 0x78, 0x16, 0xBF]);
    }
}
