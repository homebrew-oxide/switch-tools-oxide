// SPDX-License-Identifier: ISC
// Copyright 2017 plutoo

//! NRO programs, the format of homebrew applications, with their assets.

use std::io::{self, Seek, SeekFrom, Write};
use std::path::PathBuf;

use crate::elf::{Elf, page_align};
use crate::{Error, Result, put_u32, put_u64, romfs, write_at};

const START_SIZE: u64 = 0x10;
const HEADER_SIZE: usize = 0x70;
const ASSET_HEADER_SIZE: usize = 0x38;

/// What an application carries along for the homebrew menu and itself.
#[derive(Default)]
pub struct Assets {
    pub icon: Option<Vec<u8>>,
    pub nacp: Option<Vec<u8>>,
    pub romfs: Option<RomFs>,
}

pub enum RomFs {
    /// A finished image.
    Image(Vec<u8>),
    /// A directory to build the image from.
    Directory(PathBuf),
}

/// Writes the NRO of the program `elf` to `out`. RomFS progress goes to `log`.
pub fn build(
    elf: &[u8],
    aligned_header: bool,
    assets: &Assets,
    out: &mut (impl Write + Seek),
    log: &mut impl Write,
) -> Result<()> {
    let elf = Elf::parse(elf)?;
    let mut header = [0; HEADER_SIZE];
    header[..4].copy_from_slice(b"NRO0");
    put_u32(&mut header, 0x0C, u32::from(aligned_header));

    let mut size = 0;
    let mut segments = Vec::new();
    for (index, segment) in elf.segments().iter().enumerate() {
        // The loader maps one block of `size` bytes, so a gap would cut off its end.
        if segment.address != size {
            return Err(Error::new(
                "Invalid ELF: segments must be at page aligned addresses without gaps, starting at 0!",
            ));
        }
        let contents = elf.contents(segment)?;
        let pages = page_align(segment.file_size)?;
        let field = |value: u64| {
            u32::try_from(value).map_err(|_| Error::new("Invalid ELF: program is too large!"))
        };
        put_u32(&mut header, 0x10 + index * 8, field(size)?);
        put_u32(&mut header, 0x14 + index * 8, field(pages)?);
        segments.push((size, contents, pages));
        size += pages;
    }
    let size_field =
        u32::try_from(size).map_err(|_| Error::new("Invalid ELF: program is too large!"))?;
    put_u32(&mut header, 0x08, size_field);
    put_u32(&mut header, 0x28, elf.segments()[2].bss_size()?);
    header[0x30..0x50].copy_from_slice(&elf.build_id()?);

    for (offset, contents, pages) in segments {
        write_at(out, offset, contents)?;
        let padding = pages - contents.len() as u64;
        if padding > 0 {
            out.seek(SeekFrom::Start(offset + contents.len() as u64))?;
            io::copy(&mut io::Read::take(io::repeat(0), padding), out)?;
        }
    }
    write_at(out, START_SIZE, &header)?;

    // The original forgets a RomFS directory here and writes no assets without another one.
    if assets.icon.is_none() && assets.nacp.is_none() && assets.romfs.is_none() {
        return Ok(());
    }
    let mut asset_header = [0; ASSET_HEADER_SIZE];
    asset_header[..4].copy_from_slice(b"ASET");
    let mut end = ASSET_HEADER_SIZE as u64;
    let mut place = |header: &mut [u8], at: usize, length: u64| {
        put_u64(header, at, end);
        put_u64(header, at + 8, length);
        let offset = end;
        end += length;
        size + offset
    };
    if let Some(icon) = &assets.icon {
        let offset = place(&mut asset_header, 0x08, icon.len() as u64);
        write_at(out, offset, icon)?;
    }
    if let Some(nacp) = &assets.nacp {
        let offset = place(&mut asset_header, 0x18, nacp.len() as u64);
        write_at(out, offset, nacp)?;
    }
    match &assets.romfs {
        Some(RomFs::Image(image)) => {
            let offset = place(&mut asset_header, 0x28, image.len() as u64);
            write_at(out, offset, image)?;
        }
        Some(RomFs::Directory(directory)) => {
            let offset = place(&mut asset_header, 0x28, 0);
            let length = romfs::build(directory, out, offset, log)?;
            put_u64(&mut asset_header, 0x30, length);
        }
        None => {}
    }
    write_at(out, size, &asset_header)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::elf::tests::program;

    #[test]
    fn places_segments_header_and_assets() {
        let elf = program(&[
            (0, &[1; 0x100], 0x100),
            (0x1000, &[2; 8], 8),
            (0x2000, &[3; 8], 0x3000),
        ]);
        let assets = Assets {
            icon: Some(b"icon".to_vec()),
            nacp: None,
            romfs: Some(RomFs::Image(b"romfs".to_vec())),
        };
        let mut out = Cursor::new(Vec::new());
        build(&elf, true, &assets, &mut out, &mut io::sink()).unwrap();
        let nro = out.into_inner();
        assert_eq!(&nro[0x10..0x20], b"NRO0\0\0\0\0\0\x30\0\0\x01\0\0\0");
        assert_eq!(nro[0x38..0x3C], 0x2000u32.to_le_bytes());
        assert_eq!(
            (nro[0x80], nro[0x100], nro[0x1000], nro[0x2000]),
            (1, 0, 2, 3)
        );
        let assets = &nro[0x3000..];
        assert_eq!(&assets[..4], b"ASET");
        assert_eq!(assets[0x28], 0x3C);
        assert_eq!(&assets[0x38..], b"iconromfs");
    }

    #[test]
    fn rejects_gaps_between_segments() {
        let elf = program(&[(0, b"a", 1), (0x10000, b"b", 1), (0x20000, b"c", 1)]);
        let mut out = Cursor::new(Vec::new());
        assert!(build(&elf, false, &Assets::default(), &mut out, &mut io::sink()).is_err());
    }
}
