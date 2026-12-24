// SPDX-License-Identifier: ISC

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufWriter};
use std::process::ExitCode;

use switch_tools::{Error, Result, cli, pfs0};

fn main() -> ExitCode {
    let (program, arguments) = cli::arguments();
    let [directory, output, ..] = &arguments[..] else {
        println!("{program}");
        println!("Build a PFS0 from an input directory.");
        println!("Usage:");
        println!("{program} <in directory> <out PFS0 filepath>");
        return ExitCode::SUCCESS;
    };
    if directory.is_empty() || directory.len() > pfs0::MAX_DIRECTORY {
        println!("Dirpath is length is invalid.");
        return ExitCode::FAILURE;
    }
    match run(&pfs0::with_slash(directory), output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            println!("{error}");
            println!("Failed to build PFS0.");
            ExitCode::FAILURE
        }
    }
}

fn run(directory: &OsStr, output: &OsStr) -> Result<()> {
    let create = || {
        File::create(output)
            .map(BufWriter::new)
            .map_err(|_| Error::new("Failed to open PFS0 filepath."))
    };
    pfs0::build(directory, create, &mut io::stdout().lock())
}
