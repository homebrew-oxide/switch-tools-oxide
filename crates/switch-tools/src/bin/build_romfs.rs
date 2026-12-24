// SPDX-License-Identifier: ISC

use std::fs::File;
use std::io;
use std::path::Path;
use std::process::ExitCode;

use switch_tools::{Error, Result, cli, romfs};

fn main() -> ExitCode {
    let (program, arguments) = cli::arguments();
    let [directory, output] = &arguments[..] else {
        println!("Usage: {program} <in directory> <out RomFS filepath>");
        return ExitCode::FAILURE;
    };
    match run(Path::new(directory), Path::new(output)) {
        Ok(()) => {
            println!("Done!");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(directory: &Path, output: &Path) -> Result<()> {
    let mut file = File::create(output)
        .map_err(|error| Error::new(format!("Failed to open {}: {error}", output.display())))?;
    romfs::build(directory, &mut file, 0, &mut io::stdout().lock())?;
    Ok(())
}
