// SPDX-License-Identifier: ISC

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use switch_tools::nro::{self, Assets, RomFs};
use switch_tools::{Error, Result, cli};

fn main() -> ExitCode {
    let (program, arguments) = cli::arguments();
    let [input, output, options @ ..] = &arguments[..] else {
        eprintln!("{program} <elf-file> <nro-file> [options]\n");
        eprintln!("Options:");
        eprintln!("--icon=<iconpath> Embeds icon into the output file.");
        eprintln!("--nacp=<control.nacp> Embeds control.nacp into the output file.");
        eprintln!("--romfs=<image> Embeds RomFS into the output file.");
        eprintln!("--romfsdir=<directory> Builds and embeds RomFS into the output file.");
        eprintln!("--alignedheader Sets the \"AlignedHeader\" flag in the output file.");
        return ExitCode::FAILURE;
    };
    match run(input, output, options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(input: &OsString, output: &OsString, options: &[OsString]) -> Result<()> {
    let elf = cli::read(input, "open input")?;
    let [mut icon, mut nacp, mut image, mut directory] = [None; 4];
    let mut aligned_header = false;
    for option in options {
        icon = cli::value_of(option, "--icon=").or(icon);
        nacp = cli::value_of(option, "--nacp=").or(nacp);
        image = cli::value_of(option, "--romfs=").or(image);
        directory = cli::value_of(option, "--romfsdir=").or(directory);
        aligned_header |= cli::value_of(option, "--alignedheader").is_some();
    }
    if image.is_some() && directory.is_some() {
        return Err(Error::new(
            "Cannot have a RomFS and a RomFS Directory at the same time!",
        ));
    }
    let read = |path: Option<_>, what| path.map(|path: &_| cli::read(path, what)).transpose();
    let assets = Assets {
        icon: read(icon, "open input icon")?,
        nacp: read(nacp, "open input nacp")?,
        romfs: match directory {
            Some(directory) => Some(RomFs::Directory(PathBuf::from(directory))),
            None => read(image, "open input romfs")?.map(RomFs::Image),
        },
    };
    let mut file = File::create(output)
        .map_err(|error| Error::new(format!("Failed to open output file: {error}")))?;
    nro::build(
        &elf,
        aligned_header,
        &assets,
        &mut file,
        &mut io::stdout().lock(),
    )
}
