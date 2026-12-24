// SPDX-License-Identifier: ISC

use std::ffi::OsString;
use std::process::ExitCode;

use switch_tools::{Error, Result, cli, npdm};

fn main() -> ExitCode {
    let (program, arguments) = cli::arguments();
    let [input, output] = &arguments[..] else {
        eprintln!("{program} <json-file> <npdm-file>");
        return ExitCode::FAILURE;
    };
    match run(input, output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(input: &OsString, output: &OsString) -> Result<()> {
    let json = cli::read(input, "read descriptor json")?;
    let npdm = npdm::build(&json, &mut |message| eprintln!("{message}")).map_err(|error| {
        eprintln!("{error}");
        Error::new("Failed to parse descriptor json!")
    })?;
    cli::write(output, &npdm)
}
