// SPDX-License-Identifier: ISC

use std::process::ExitCode;

use switch_tools::{cli, nso};

fn main() -> ExitCode {
    let (program, arguments) = cli::arguments();
    let [input, output] = &arguments[..] else {
        eprintln!("{program} <elf-file> <nso-file>");
        return ExitCode::FAILURE;
    };
    let result = cli::read(input, "open input")
        .and_then(|elf| nso::build(&elf))
        .and_then(|nso| cli::write(output, &nso));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
