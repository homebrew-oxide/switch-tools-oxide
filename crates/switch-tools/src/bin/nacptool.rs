// SPDX-License-Identifier: ISC

use std::process::ExitCode;

use switch_tools::{cli, nacp};

fn main() -> ExitCode {
    let (program, arguments) = cli::arguments();
    let [command, name, author, version, output, options @ ..] = &arguments[..] else {
        return usage(&program);
    };
    if cli::value_of(command, "--create").is_none() {
        return usage(&program);
    }
    let mut title_id = 0;
    for option in options {
        if let Some(value) = cli::value_of(option, "--titleid=") {
            title_id = nacp::parse_title_id(value.as_encoded_bytes()).unwrap_or(title_id);
        }
    }
    let file = nacp::create(
        name.as_encoded_bytes(),
        author.as_encoded_bytes(),
        version.as_encoded_bytes(),
        title_id,
    );
    match cli::write(output, &file) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn usage(program: &str) -> ExitCode {
    eprintln!("{program} --create <name> <author> <version> <outfile> [options]\n");
    eprintln!("FLAGS:");
    eprintln!("--create : Create control.nacp for use with Switch homebrew applications.");
    eprintln!("Options:");
    eprintln!("--titleid=<titleID> Set the application titleID.");
    ExitCode::FAILURE
}
