// SPDX-License-Identifier: ISC

use std::ffi::OsString;
use std::process::ExitCode;

use switch_tools::{Error, Result, cli, kip};

fn main() -> ExitCode {
    let (program, arguments) = cli::arguments();
    let [elf, json, output] = &arguments[..] else {
        eprintln!("{program} <elf-file> <json-file> <kip-file>");
        return ExitCode::FAILURE;
    };
    match run(elf, json, output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(elf: &OsString, json: &OsString, output: &OsString) -> Result<()> {
    let json = cli::read(json, "read descriptor json")?;
    let elf = cli::read(elf, "open input")?;
    let kip = kip::build(&elf, &json, &mut |message| eprintln!("{message}"))
        .inspect_err(|error| eprintln!("{error}"))
        .map_err(|_: Error| Error::new("Failed to build the KIP!"))?;
    cli::write(output, &kip)
}
