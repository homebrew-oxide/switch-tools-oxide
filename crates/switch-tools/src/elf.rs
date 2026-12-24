// SPDX-License-Identifier: ISC
// Copyright 2017 plutoo

//! As much of an AArch64 ELF program as the converters read.

use crate::{Error, Result};

const HEADER_SIZE: usize = 0x40;
const PROGRAM_HEADER_SIZE: usize = 0x38;
const MACHINE_AARCH64: u16 = 183;
const PT_LOAD: u32 = 1;
const SHT_NOTE: u32 = 7;
const NT_GNU_BUILD_ID: u32 = 3;
const PAGE: u64 = 0x1000;

#[derive(Debug, Clone, Copy)]
pub struct Segment {
    pub offset: u64,
    pub address: u64,
    pub file_size: u64,
    pub memory_size: u64,
}

impl Segment {
    /// The zeroed memory after the pages that hold the file contents, in whole pages.
    pub fn bss_size(&self) -> Result<u32> {
        let pages = page_align(self.file_size)?;
        let size = if self.memory_size > pages {
            page_align(self.memory_size - pages)?
        } else {
            0
        };
        u32::try_from(size).map_err(|_| Error::new("Invalid ELF: bss is too large!"))
    }
}

/// Rounds up to whole pages.
pub fn page_align(value: u64) -> Result<u64> {
    value
        .checked_next_multiple_of(PAGE)
        .ok_or_else(|| Error::new("Invalid ELF: size out of range!"))
}

/// Text, read-only data and writable data.
#[derive(Debug)]
pub struct Elf<'a> {
    data: &'a [u8],
    segments: [Segment; 3],
}

fn bytes<const N: usize>(data: &[u8], offset: u64) -> Option<[u8; N]> {
    let start = usize::try_from(offset).ok()?;
    data.get(start..start.checked_add(N)?)?.try_into().ok()
}

fn read_u16(data: &[u8], offset: u64) -> Option<u16> {
    bytes(data, offset).map(u16::from_le_bytes)
}

fn read_u32(data: &[u8], offset: u64) -> Option<u32> {
    bytes(data, offset).map(u32::from_le_bytes)
}

fn read_u64(data: &[u8], offset: u64) -> Option<u64> {
    bytes(data, offset).map(u64::from_le_bytes)
}

impl<'a> Elf<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let header: &[u8; HEADER_SIZE] = data
            .first_chunk()
            .ok_or_else(|| Error::new("Input file doesn't fit ELF header!"))?;
        let field = |offset| read_u64(header, offset).expect("the field is in the header");
        let half = |offset| read_u16(header, offset).expect("the field is in the header");
        if half(0x12) != MACHINE_AARCH64 {
            return Err(Error::new("Invalid ELF: expected AArch64!"));
        }
        let start = field(0x20);
        let count = usize::from(half(0x38));
        let table = usize::try_from(start)
            .ok()
            .and_then(|start| data.get(start..start.checked_add(count * PROGRAM_HEADER_SIZE)?))
            .ok_or_else(|| Error::new("Invalid ELF: phdrs outside file!"))?;

        let (entries, _) = table.as_chunks::<PROGRAM_HEADER_SIZE>();
        let mut loads = entries
            .iter()
            .filter(|entry| read_u32(&entry[..], 0) == Some(PT_LOAD))
            .map(|entry| {
                let field =
                    |offset| read_u64(&entry[..], offset).expect("the field is in the entry");
                Segment {
                    offset: field(0x08),
                    address: field(0x10),
                    file_size: field(0x20),
                    memory_size: field(0x28),
                }
            });
        let mut next = || {
            loads
                .next()
                .ok_or_else(|| Error::new("Invalid ELF: expected 3 loadable phdrs!"))
        };
        let segments = [next()?, next()?, next()?];
        // The original leaves out a fourth segment without a word, and the program is broken.
        if loads.any(|segment| segment.memory_size != 0) {
            return Err(Error::new(
                "Invalid ELF: more than 3 loadable phdrs! Link with the linker script of the target.",
            ));
        }
        Ok(Self { data, segments })
    }

    pub fn segments(&self) -> &[Segment; 3] {
        &self.segments
    }

    /// The bytes of a segment that are in the file.
    pub fn contents(&self, segment: &Segment) -> Result<&'a [u8]> {
        let range = || {
            let start = usize::try_from(segment.offset).ok()?;
            let length = usize::try_from(segment.file_size).ok()?;
            self.data.get(start..start.checked_add(length)?)
        };
        range().ok_or_else(|| Error::new("Invalid ELF: segment outside file!"))
    }

    /// The GNU build id, cut or padded with zeros to 32 bytes.
    pub fn build_id(&self) -> Result<[u8; 0x20]> {
        let data = self.data;
        let broken = || Error::new("Invalid ELF: section outside file!");
        let table = read_u64(data, 0x28).ok_or_else(broken)?;
        let entry_size = read_u16(data, 0x3A).ok_or_else(broken)?;
        let count = read_u16(data, 0x3C).ok_or_else(broken)?;
        let mut id = [0; 0x20];
        for index in 0..u64::from(count) {
            let section = table
                .checked_add(index * u64::from(entry_size))
                .ok_or_else(broken)?;
            let kind = section.checked_add(4).and_then(|at| read_u32(data, at));
            if kind.ok_or_else(broken)? != SHT_NOTE {
                continue;
            }
            let note = section
                .checked_add(0x18)
                .and_then(|at| read_u64(data, at))
                .ok_or_else(broken)?;
            // Only the first note of a section counts, like in the original.
            let header: [u8; 12] = bytes(data, note).ok_or_else(broken)?;
            let word = |offset| read_u32(&header, offset).expect("the field is in the header");
            let name: Option<[u8; 4]> = note.checked_add(12).and_then(|at| bytes(data, at));
            if word(8) != NT_GNU_BUILD_ID || word(0) != 4 || name != Some(*b"GNU\0") {
                continue;
            }
            let length = (word(4) as usize).min(id.len());
            let description = usize::try_from(note)
                .ok()
                .and_then(|note| data.get(note.checked_add(16)?..)?.get(..length))
                .ok_or_else(broken)?;
            id[..length].copy_from_slice(description);
        }
        Ok(id)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{put_u32, put_u64};

    /// An ELF program with one `PT_LOAD` for each `(address, contents, memory size)`.
    pub(crate) fn program(segments: &[(u64, &[u8], u64)]) -> Vec<u8> {
        let mut elf = vec![0; HEADER_SIZE + segments.len() * PROGRAM_HEADER_SIZE];
        elf[..4].copy_from_slice(b"\x7FELF");
        elf[0x12] = MACHINE_AARCH64 as u8;
        put_u64(&mut elf, 0x20, HEADER_SIZE as u64);
        elf[0x38] = segments.len() as u8;
        for (index, &(address, contents, memory_size)) in segments.iter().enumerate() {
            let entry = HEADER_SIZE + index * PROGRAM_HEADER_SIZE;
            let offset = elf.len() as u64;
            put_u32(&mut elf, entry, PT_LOAD);
            put_u64(&mut elf, entry + 0x08, offset);
            put_u64(&mut elf, entry + 0x10, address);
            put_u64(&mut elf, entry + 0x20, contents.len() as u64);
            put_u64(&mut elf, entry + 0x28, memory_size);
            elf.extend_from_slice(contents);
        }
        elf
    }

    #[test]
    fn rejects_broken_programs() {
        let good = program(&[(0, b"a", 1), (0x1000, b"b", 1), (0x2000, b"c", 1)]);
        assert!(Elf::parse(&good).is_ok());
        assert!(Elf::parse(&good[..0x3F]).is_err());
        assert!(Elf::parse(&good[..0x80]).is_err());
        assert!(Elf::parse(&program(&[(0, &b"a"[..], 1); 2])).is_err());
        assert!(Elf::parse(&program(&[(0, &b"a"[..], 1); 4])).is_err());
        let cut = &good[..good.len() - 1];
        let elf = Elf::parse(cut).unwrap();
        assert!(elf.contents(&elf.segments()[2]).is_err());
    }

    #[test]
    fn bss_starts_after_the_last_page_of_data() {
        let segment = |file_size, memory_size| Segment {
            offset: 0,
            address: 0,
            file_size,
            memory_size,
        };
        assert_eq!(segment(1, 0x1000).bss_size().unwrap(), 0);
        assert_eq!(segment(1, 0x1001).bss_size().unwrap(), 0x1000);
        assert!(segment(0, u64::MAX).bss_size().is_err());
    }
}
