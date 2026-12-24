// SPDX-License-Identifier: ISC

//! RomFS images, as `build_romfs` lays them out.

use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};

use crate::{Error, Result, put_u32, put_u64, write_at};

const EMPTY: u32 = 0xFFFF_FFFF;
const PARTITION_OFFSET: u64 = 0x200;
const HEADER_SIZE: usize = 0x50;
const DIR_ENTRY: usize = 0x18;
const FILE_ENTRY: usize = 0x20;
/// The path buffer of the original. Longer paths do not fit there, and the limit also ends
/// the walk through a symbolic link that points to one of its parents.
const MAX_PATH: usize = 0x300;

struct Node {
    /// The path below the root of the image, which decides the order of the entries.
    relative: Vec<u8>,
    name_start: usize,
    path: PathBuf,
    /// Zero for directories.
    size: u64,
}

impl Node {
    fn name(&self) -> &[u8] {
        &self.relative[self.name_start..]
    }

    fn parent(&self) -> &[u8] {
        &self.relative[..self.name_start.saturating_sub(1)]
    }
}

/// The directories and files below `root`, each sorted by path. The root is the first directory.
fn scan(root: &Path) -> Result<(Vec<Node>, Vec<Node>)> {
    let root_length = root.as_os_str().as_encoded_bytes().len();
    let mut directories = vec![Node {
        relative: Vec::new(),
        name_start: 0,
        path: root.to_owned(),
        size: 0,
    }];
    let mut files = Vec::new();
    let mut next = 0;
    while next < directories.len() {
        let parent = directories[next].path.clone();
        let prefix = directories[next].relative.clone();
        next += 1;
        let entries = fs::read_dir(&parent).map_err(|error| {
            Error::new(format!(
                "Failed to open directory {}: {error}",
                parent.display()
            ))
        })?;
        for entry in entries {
            let entry = entry?;
            let mut relative = prefix.clone();
            if !relative.is_empty() {
                relative.push(b'/');
            }
            let name_start = relative.len();
            relative.extend_from_slice(entry.file_name().as_encoded_bytes());
            let path = entry.path();
            if root_length + 1 + relative.len() >= MAX_PATH {
                return Err(Error::new(format!("Path too long: {}", path.display())));
            }
            let metadata = fs::metadata(&path).map_err(|error| {
                Error::new(format!("Failed to stat {}: {error}", path.display()))
            })?;
            let mut node = Node {
                relative,
                name_start,
                path,
                size: 0,
            };
            if metadata.is_dir() {
                directories.push(node);
            } else if metadata.is_file() {
                node.size = metadata.len();
                files.push(node);
            } else {
                return Err(Error::new(format!(
                    "Invalid FS object type for {}!",
                    node.path.display()
                )));
            }
        }
    }
    directories.sort_unstable_by(|a, b| a.relative.cmp(&b.relative));
    files.sort_unstable_by(|a, b| a.relative.cmp(&b.relative));
    Ok((directories, files))
}

fn hash_table_length(entries: usize) -> usize {
    if entries < 3 {
        3
    } else if entries < 19 {
        entries | 1
    } else {
        let mut count = entries;
        while [2, 3, 5, 7, 11, 13, 17]
            .iter()
            .any(|prime| count.is_multiple_of(*prime))
        {
            count += 1;
        }
        count
    }
}

fn path_hash(parent: u32, name: &[u8]) -> u32 {
    name.iter().fold(parent ^ 123_456_789, |hash, &byte| {
        hash.rotate_right(5) ^ u32::from(byte)
    })
}

/// The offsets of the entries in their table, and the size of the table.
fn entry_offsets(nodes: &[Node], entry: usize) -> Result<(Vec<u32>, usize)> {
    let mut size = 0;
    let offsets = nodes
        .iter()
        .map(|node| {
            let offset = size;
            size += entry + node.name().len().next_multiple_of(4);
            u32::try_from(offset).map_err(|_| Error::new("Too many entries for a RomFS"))
        })
        .collect::<Result<_>>()?;
    Ok((offsets, size))
}

/// For each node the next one in the same directory, and for each directory its first node.
fn link(parents: &[usize], directories: usize, offsets: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let mut first = vec![EMPTY; directories];
    let mut next = vec![EMPTY; parents.len()];
    for (index, &parent) in parents.iter().enumerate().rev() {
        next[index] = first[parent];
        first[parent] = offsets[index];
    }
    (next, first)
}

fn parents(nodes: &[Node], directories: &[Node]) -> Vec<usize> {
    nodes
        .iter()
        .map(|node| {
            directories
                .binary_search_by(|directory| directory.relative[..].cmp(node.parent()))
                .expect("every node was found in a scanned directory")
        })
        .collect()
}

/// Puts an entry at the head of its hash chain and returns the previous head.
fn chain(table: &mut [u32], hash: u32, offset: u32) -> u32 {
    let slot = hash as usize % table.len();
    std::mem::replace(&mut table[slot], offset)
}

/// Builds the image of the directory `root` into `out`, starting at `base`, and returns its size.
///
/// Progress goes to `log` as `build_romfs` prints it.
pub fn build(
    root: &Path,
    out: &mut (impl Write + Seek),
    base: u64,
    log: &mut impl Write,
) -> Result<u64> {
    writeln!(log, "Visiting directories...")?;
    let (directories, files) = scan(root)?;
    writeln!(log, "Calculating metadata...")?;

    let mut partition_size = 0u64;
    let file_offsets: Vec<u64> = files
        .iter()
        .map(|file| {
            let offset = partition_size.next_multiple_of(0x10);
            partition_size = offset.saturating_add(file.size);
            offset
        })
        .collect();
    let (dir_entries, dir_table_size) = entry_offsets(&directories, DIR_ENTRY)?;
    let (file_entries, file_table_size) = entry_offsets(&files, FILE_ENTRY)?;

    let dir_parents = parents(&directories[1..], &directories);
    let file_parents = parents(&files, &directories);
    let (dir_siblings, children) = link(&dir_parents, directories.len(), &dir_entries[1..]);
    let (file_siblings, first_files) = link(&file_parents, directories.len(), &file_entries);

    let mut file_hashes = vec![EMPTY; hash_table_length(files.len())];
    let mut file_table = vec![0; file_table_size];
    for (index, file) in files.iter().enumerate() {
        let parent = dir_entries[file_parents[index]];
        let name = file.name();
        let at = file_entries[index] as usize;
        let entry = &mut file_table[at..at + FILE_ENTRY + name.len()];
        let previous = chain(
            &mut file_hashes,
            path_hash(parent, name),
            file_entries[index],
        );
        put_u32(entry, 0, parent);
        put_u32(entry, 4, file_siblings[index]);
        put_u64(entry, 8, file_offsets[index]);
        put_u64(entry, 16, file.size);
        put_u32(entry, 24, previous);
        put_u32(entry, 28, name.len() as u32);
        entry[FILE_ENTRY..].copy_from_slice(name);
    }

    let mut dir_hashes = vec![EMPTY; hash_table_length(directories.len())];
    let mut dir_table = vec![0; dir_table_size];
    for (index, directory) in directories.iter().enumerate() {
        // The root is its own parent, but hashes like a child of offset zero.
        let parent = index
            .checked_sub(1)
            .map_or(0, |child| dir_entries[dir_parents[child]]);
        let sibling = index
            .checked_sub(1)
            .map_or(EMPTY, |child| dir_siblings[child]);
        let name = directory.name();
        let at = dir_entries[index] as usize;
        let entry = &mut dir_table[at..at + DIR_ENTRY + name.len()];
        let previous = chain(&mut dir_hashes, path_hash(parent, name), dir_entries[index]);
        put_u32(entry, 0, parent);
        put_u32(entry, 4, sibling);
        put_u32(entry, 8, children[index]);
        put_u32(entry, 12, first_files[index]);
        put_u32(entry, 16, previous);
        put_u32(entry, 20, name.len() as u32);
        entry[DIR_ENTRY..].copy_from_slice(name);
    }

    let tables = [
        dir_hashes.iter().flat_map(|v| v.to_le_bytes()).collect(),
        dir_table,
        file_hashes.iter().flat_map(|v| v.to_le_bytes()).collect(),
        file_table,
    ];
    let tables_offset = partition_size
        .saturating_add(PARTITION_OFFSET)
        .next_multiple_of(4);
    let mut header = [0; HEADER_SIZE];
    put_u64(&mut header, 0, HEADER_SIZE as u64);
    let mut end = tables_offset;
    for (index, table) in tables.iter().enumerate() {
        put_u64(&mut header, 8 + index * 16, end);
        put_u64(&mut header, 16 + index * 16, table.len() as u64);
        end += table.len() as u64;
    }
    put_u64(&mut header, 0x48, PARTITION_OFFSET);
    write_at(out, base, &header)?;

    for (file, &offset) in files.iter().zip(&file_offsets) {
        let mut input = File::open(&file.path).map_err(|error| {
            Error::new(format!("Failed to open {}: {error}", file.path.display()))
        })?;
        log.write_all(b"Writing ")?;
        log.write_all(root.as_os_str().as_encoded_bytes())?;
        log.write_all(b"/")?;
        log.write_all(&file.relative)?;
        log.write_all(b" to RomFS image...\n")?;
        if file.size > 0 {
            out.seek(io::SeekFrom::Start(base + PARTITION_OFFSET + offset))?;
            if io::copy(&mut (&mut input).take(file.size), out)? != file.size {
                return Err(Error::new(format!(
                    "Failed to read from {}!",
                    file.path.display()
                )));
            }
        }
    }

    write_at(out, base + tables_offset, &tables.concat())?;
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_tables_avoid_small_factors() {
        assert_eq!(
            [0, 2, 3, 4, 18, 19, 20, 24, 289].map(hash_table_length),
            [3, 3, 3, 5, 19, 19, 23, 29, 293]
        );
    }

    #[test]
    fn root_hashes_without_a_name() {
        assert_eq!(path_hash(0, b""), 123_456_789);
        assert_eq!(path_hash(0, b"a"), 123_456_789u32.rotate_right(5) ^ 0x61);
    }
}
