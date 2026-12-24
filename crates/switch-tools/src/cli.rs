// SPDX-License-Identifier: ISC

//! Arguments and files, shared by the programs.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use crate::{Error, Result};

/// The value of an argument such as `--icon=path`.
pub fn value_of<'a>(argument: &'a OsStr, prefix: &str) -> Option<&'a OsStr> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        argument
            .as_bytes()
            .strip_prefix(prefix.as_bytes())
            .map(OsStr::from_bytes)
    }
    #[cfg(not(unix))]
    {
        argument.to_str()?.strip_prefix(prefix).map(OsStr::new)
    }
}

/// The arguments of the process, with the name of the program first.
pub fn arguments() -> (String, Vec<OsString>) {
    let mut arguments = std::env::args_os();
    let program = arguments
        .next()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    (program, arguments.collect())
}

/// Reads a whole input file, `what` names it in the error message.
pub fn read(path: impl AsRef<Path>, what: &str) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|error| Error::new(format!("Failed to {what}: {error}")))
}

/// Writes a whole output file.
pub fn write(path: impl AsRef<Path>, contents: &[u8]) -> Result<()> {
    std::fs::write(path, contents)
        .map_err(|error| Error::new(format!("Failed to open output file: {error}")))
}
