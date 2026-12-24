// SPDX-License-Identifier: ISC
// Copyright 2018 SciresM

//! KIP1 programs, the initial processes that the kernel loads at boot.

use cjson::Value;

use crate::descriptor::{self, Format, Warn};
use crate::elf::{Elf, page_align};
use crate::{Error, Result, blz, put_u32, put_u64};

const HEADER_SIZE: usize = 0x100;
const SEGMENTS: usize = 0x20;
const CAPABILITIES: usize = 0x80;
const SECURE_MEMORY: u8 = 0x20;
const IMMORTAL: u8 = 0x40;

/// The fields of the header that come from the descriptor.
fn header(json: &Value, warn: &mut Warn<'_>) -> Result<[u8; HEADER_SIZE]> {
    let mut header = [0; HEADER_SIZE];
    header[..4].copy_from_slice(b"KIP1");
    let name = descriptor::name(json)?;
    // The name field is shorter than the one of an NPDM.
    let name = &name[..name.len().min(11)];
    header[0x04..0x04 + name.len()].copy_from_slice(name);
    let program_id = descriptor::u64_renamed(json, "program_id", "title_id", warn)?;
    put_u64(&mut header, 0x10, program_id);

    let mut flags = 0x7F;
    for (bit, field) in [(SECURE_MEMORY, "use_secure_memory"), (IMMORTAL, "immortal")] {
        if let Some(&Value::Bool(false)) = json.get(field) {
            flags &= !bit;
        }
    }
    header[0x1F] = flags;

    put_u32(&mut header, SEGMENTS + 0x1C, descriptor::stack_size(json)?);
    header[0x1C] = descriptor::u8_field(json, "main_thread_priority")?;
    header[0x1D] = descriptor::u8_field(json, "default_cpu_id")?;

    let mut optional = |field| descriptor::u64_optional(json, field, warn);
    let version = match optional("version")? {
        Some(version) => Some(version),
        None => optional("process_category")?,
    };
    put_u32(
        &mut header,
        0x18,
        version.map_or(1, |version| version as u32),
    );

    let capabilities = descriptor::capabilities(json, Format::Kip, warn)?;
    let (words, _) = header[CAPABILITIES..].as_chunks_mut::<4>();
    let unused = std::iter::repeat(u32::MAX);
    for (word, capability) in words.iter_mut().zip(capabilities.into_iter().chain(unused)) {
        *word = capability.to_le_bytes();
    }
    Ok(header)
}

/// The KIP of the program `elf` with the descriptor `json`. Messages about fields go to `warn`.
pub fn build(elf: &[u8], json: &[u8], warn: &mut Warn<'_>) -> Result<Vec<u8>> {
    let header = header(&descriptor::parse(json)?, warn)?;
    link(elf, header)
}

/// Appends the compressed segments of `elf` to the header.
fn link(elf: &[u8], header: [u8; HEADER_SIZE]) -> Result<Vec<u8>> {
    let elf = Elf::parse(elf)?;
    let mut kip = header.to_vec();
    let field = |value: u64| {
        u32::try_from(value).map_err(|_| Error::new("Invalid ELF: program is too large!"))
    };
    let mut address = 0;
    for (index, segment) in elf.segments().iter().enumerate() {
        // The loader places the segments one page after the other, whatever the ELF says.
        if segment.address != address {
            return Err(Error::new(
                "Invalid ELF: segments must be at page aligned addresses without gaps, starting at 0!",
            ));
        }
        let contents = elf.contents(segment)?;
        let compressed = blz::compress(contents);
        let at = SEGMENTS + index * 0x10;
        put_u32(&mut kip, at, field(address)?);
        put_u32(&mut kip, at + 4, field(segment.file_size)?);
        put_u32(&mut kip, at + 8, field(compressed.len() as u64)?);
        kip.extend_from_slice(&compressed);
        address = page_align(address + segment.file_size)?;
    }
    put_u32(&mut kip, SEGMENTS + 0x30, field(address)?);
    put_u32(&mut kip, SEGMENTS + 0x34, elf.segments()[2].bss_size()?);
    Ok(kip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elf::tests::program;

    #[test]
    fn builds_header_and_segments() {
        let elf = program(&[
            (0, &[0; 0x40], 0x40),
            (0x1000, b"abc", 3),
            (0x2000, b"", 0x2001),
        ]);
        let json = br#"{"name":"a long process name","title_id":"0x10","immortal":false,
            "main_thread_stack_size":"0x4000","main_thread_priority":49,"default_cpu_id":3,
            "kernel_capabilities":[{"type":"handle_table_size","value":1}]}"#;
        let kip = build(&elf, json, &mut |_| {}).unwrap();
        let word = |at: usize| u32::from_le_bytes(kip[at..at + 4].try_into().unwrap());
        assert_eq!(&kip[..0x10], b"KIP1a long proc\0");
        assert_eq!(kip[0x1C..0x20], [49, 3, 0, 0x3F]);
        assert_eq!((word(0x10), word(0x18), word(0x3C)), (0x10, 1, 0x4000));
        assert_eq!((word(0x40), word(0x44), word(0x48)), (0x2000, 0, 4));
        assert_eq!((word(0x50), word(0x54)), (0x2000, 0x3000));
        assert_eq!((word(0x80), word(0x84)), (0x0001_7FFF, u32::MAX));
        assert_eq!(kip.len(), 0x100 + word(0x28) as usize + 8 + 4);
    }

    #[test]
    fn rejects_gaps_between_segments() {
        let elf = program(&[(0, b"a", 1), (0x10000, b"b", 1), (0x20000, b"c", 1)]);
        assert!(link(&elf, [0; HEADER_SIZE]).is_err());
    }
}
