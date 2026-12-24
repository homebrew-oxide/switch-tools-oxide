// SPDX-License-Identifier: ISC

//! PFS0 archives of the files of one directory.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::PathBuf;

use crate::{Error, Result, put_u32, put_u64};

const MAX_FILES: usize = 0x10;
const MAX_STRING_TABLE: usize = 0x100;
const MAX_PATH: usize = 255;

/// The longest directory path that `build_pfs0` takes.
pub const MAX_DIRECTORY: usize = MAX_PATH;

struct Entry {
    path: PathBuf,
    size: u64,
    name_offset: u32,
}

/// Appends a slash to the directory, as all file names are put directly after it.
pub fn with_slash(directory: &OsStr) -> OsString {
    let mut directory = directory.to_owned();
    if !directory.as_encoded_bytes().ends_with(b"/") {
        directory.push("/");
    }
    directory
}

/// Writes the files of `directory`, which ends with a slash, to the output that `create` opens.
///
/// The files keep the order in which the file system lists them. Skipped directories are
/// reported to `log`.
pub fn build<W: Write>(
    directory: &OsStr,
    create: impl FnOnce() -> Result<W>,
    log: &mut impl Write,
) -> Result<()> {
    // The output is created after the directory is opened and before it is listed: a missing
    // directory leaves no file, and an output inside of the directory shows up as empty.
    let listing = fs::read_dir(directory).map_err(|_| Error::new("Failed to open dirpath."))?;
    let mut out = create()?;
    let mut entries = Vec::new();
    let mut names = Vec::new();
    for item in listing {
        let name = item?.file_name();
        let mut path = directory.to_owned();
        path.push(&name);
        let failed = || Error::new(format!("Failed to stat: {}", path.display()));
        if path.len() > MAX_PATH {
            return Err(failed());
        }
        let metadata = fs::metadata(&path).map_err(|_| failed())?;
        if metadata.is_dir() {
            writeln!(
                log,
                "Directories aren't supported, skipping... ({})",
                path.display()
            )?;
        } else if !metadata.is_file() {
            return Err(Error::new("Invalid FS object type."));
        } else {
            if entries.len() >= MAX_FILES {
                return Err(Error::new("Maximum fs object count already reached."));
            }
            let name_offset = names.len() as u32;
            names.extend_from_slice(name.as_encoded_bytes());
            names.push(0);
            if names.len() > MAX_STRING_TABLE {
                return Err(Error::new("Max size of stringtable reached."));
            }
            entries.push(Entry {
                path: path.into(),
                size: metadata.len(),
                name_offset,
            });
        }
    }

    names.resize(names.len().next_multiple_of(0x20), 0);
    let mut header = vec![0; 0x10 + entries.len() * 0x18];
    header[..4].copy_from_slice(b"PFS0");
    put_u32(&mut header, 4, entries.len() as u32);
    put_u32(&mut header, 8, names.len() as u32);
    let mut offset = 0u64;
    for (index, entry) in entries.iter().enumerate() {
        let at = 0x10 + index * 0x18;
        put_u64(&mut header, at, offset);
        put_u64(&mut header, at + 8, entry.size);
        put_u32(&mut header, at + 16, entry.name_offset);
        offset = offset.saturating_add(entry.size);
    }
    out.write_all(&header)?;
    out.write_all(&names)?;

    for entry in &entries {
        let input = File::open(&entry.path)
            .map_err(|_| Error::new("Failed to open filepath for filedata."))?;
        if io::copy(&mut input.take(entry.size), &mut out)? != entry.size {
            return Err(Error::new(format!(
                "Failed to read {}",
                entry.path.display()
            )));
        }
    }
    out.flush()?;
    Ok(())
}
