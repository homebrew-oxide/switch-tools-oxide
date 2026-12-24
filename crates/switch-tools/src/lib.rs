// SPDX-License-Identifier: ISC
// Copyright 2017 libnx Authors

//! The logic behind the programs of switch-tools.

#![forbid(unsafe_code)]

pub mod blz;
pub mod cli;
pub mod descriptor;
pub mod elf;
pub mod kip;
pub mod nacp;
pub mod npdm;
pub mod nro;
pub mod nso;
pub mod nxlink;
pub mod pfs0;
pub mod romfs;

use std::fmt;
use std::io::{self, Seek, SeekFrom, Write};

/// Why a tool could not produce its output, as text for the user.
#[derive(Debug)]
pub struct Error(String);

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self(error.to_string())
    }
}

/// Writes at an absolute position. Nothing to write leaves the length of the output alone.
fn write_at(out: &mut (impl Write + Seek), offset: u64, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    out.seek(SeekFrom::Start(offset))?;
    out.write_all(bytes)
}

fn put_u32(out: &mut [u8], offset: usize, value: u32) {
    out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(out: &mut [u8], offset: usize, value: u64) {
    out[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}
