// SPDX-License-Identifier: ISC

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::net::{Shutdown, TcpStream};
use std::process::ExitCode;

use switch_tools::{Error, Result, cli, nxlink};

#[derive(Default)]
struct Options {
    address: Option<OsString>,
    retries: Option<u32>,
    path: Option<OsString>,
    args: Option<OsString>,
    server: bool,
    files: Vec<OsString>,
}

/// The long options and their short forms. Those with a value come first.
const LONG: [(&str, Option<u8>); 6] = [
    ("address", Some(b'a')),
    ("retries", Some(b'r')),
    ("path", Some(b'p')),
    ("args", None),
    ("help", Some(b'h')),
    ("server", Some(b's')),
];
const WITH_VALUE: usize = 4;

/// Reads the arguments like `getopt_long` does. `None` asks for the help.
fn parse(program: &str, arguments: Vec<OsString>) -> Result<Option<Options>> {
    let mut options = Options::default();
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        let bytes = argument.as_encoded_bytes();
        if bytes == b"--" {
            options.files.extend(arguments.by_ref());
        } else if let Some(long) = bytes.strip_prefix(b"--") {
            let end = long.iter().position(|&byte| byte == b'=');
            let name = &long[..end.unwrap_or(long.len())];
            let mut matches = LONG
                .iter()
                .enumerate()
                .filter(|(_, (full, _))| full.as_bytes().starts_with(name));
            let exact = LONG.iter().position(|(full, _)| full.as_bytes() == name);
            let index = exact.or_else(|| match (matches.next(), matches.next()) {
                (Some((index, _)), None) => Some(index),
                _ => None,
            });
            let value = end.map(|_| {
                cli::value_of(
                    &argument,
                    &String::from_utf8_lossy(&bytes[..=2 + name.len()]),
                )
                .unwrap_or_default()
                .to_owned()
            });
            match index {
                Some(index) if index < WITH_VALUE => match value.or_else(|| arguments.next()) {
                    Some(value) => set(&mut options, index, value)?,
                    None => eprintln!(
                        "{program}: option requires an argument -- {}",
                        LONG[index].0
                    ),
                },
                Some(index) if value.is_none() => {
                    if LONG[index].0 == "help" {
                        return Ok(None);
                    }
                    options.server = true;
                }
                _ => eprintln!("{program}: unrecognized option `{}'", argument.display()),
            }
        } else if bytes.len() > 1 && bytes[0] == b'-' {
            for (at, &short) in bytes.iter().enumerate().skip(1) {
                match LONG.iter().position(|&(_, letter)| letter == Some(short)) {
                    Some(index) if index < WITH_VALUE => {
                        let prefix = String::from_utf8_lossy(&bytes[..=at]);
                        let value = if at + 1 < bytes.len() {
                            cli::value_of(&argument, &prefix).map(ToOwned::to_owned)
                        } else {
                            arguments.next()
                        };
                        match value {
                            Some(value) => set(&mut options, index, value)?,
                            None => eprintln!(
                                "{program}: option requires an argument -- {}",
                                short as char
                            ),
                        }
                        break;
                    }
                    Some(index) if LONG[index].0 == "help" => return Ok(None),
                    Some(_) => options.server = true,
                    None => eprintln!("{program}: invalid option -- {}", short as char),
                }
            }
        } else {
            options.files.push(argument);
        }
    }
    Ok(Some(options))
}

fn set(options: &mut Options, index: usize, value: OsString) -> Result<()> {
    match LONG[index].0 {
        "address" => options.address = Some(value),
        "retries" => options.retries = Some(parse_retries(value.as_encoded_bytes())?),
        "path" => options.path = Some(value),
        _ => options.args = Some(value),
    }
    Ok(())
}

/// Like `strtoul` with base 0, cut to 32 bits.
fn parse_retries(text: &[u8]) -> Result<u32> {
    let text = String::from_utf8_lossy(text);
    let mut text = text.trim_start();
    let negative = text.starts_with('-');
    text = text.strip_prefix(['+', '-']).unwrap_or(text);
    let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
    let (digits, radix) = match hex {
        Some(rest) if rest.starts_with(|c: char| c.is_ascii_hexdigit()) => (rest, 16),
        _ if text.starts_with('0') => (text, 8),
        _ => (text, 10),
    };
    let end = digits
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(digits.len());
    let value = u64::from_str_radix(&digits[..end], radix).map_err(|error| {
        Error::new(match error.kind() {
            std::num::IntErrorKind::PosOverflow => "--retries: Result too large",
            _ => "--retries: Invalid argument",
        })
    })?;
    let value = if negative {
        value.wrapping_neg()
    } else {
        value
    };
    Ok(value as u32)
}

fn help() {
    println!("Usage: nxlink [options] nrofile\n");
    println!("--help,    -h   Display this information");
    println!("--address, -a   Hostname or IPv4 address of Switch");
    println!("--retries, -r   number of times to ping before giving up");
    println!("--path   , -p   set upload path for file");
    println!("--args          args to send to nro");
    println!("--server , -s   start server after completed upload");
    println!("\n");
}

fn main() -> ExitCode {
    let (program, arguments) = cli::arguments();
    let result = parse(&program, arguments).and_then(|options| match options {
        Some(options) if !options.files.is_empty() => run(options),
        _ => {
            help();
            Ok(ExitCode::FAILURE)
        }
    });
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: Options) -> Result<ExitCode> {
    let path = &options.files[0];
    let failed = |_| Error::new(format!("Failed to open {}", path.display()));
    let mut file = File::open(path).map_err(failed)?;
    let size = file.metadata().map_err(failed)?.len();
    let name = nxlink::remote_name(
        path.as_encoded_bytes(),
        options.path.as_ref().map(|path| path.as_encoded_bytes()),
    );
    let arguments = nxlink::argument_list(
        options.files[1..]
            .iter()
            .map(|argument| argument.as_encoded_bytes()),
        options.args.as_ref().map(|args| args.as_encoded_bytes()),
    )?;

    let address = match &options.address {
        Some(host) => host
            .to_str()
            .and_then(nxlink::resolve)
            .ok_or_else(|| Error::new("Invalid address"))?,
        None => {
            println!("pinging switch");
            match nxlink::find_console(options.retries.unwrap_or(10))? {
                Some(address) => address,
                None => {
                    println!("No response from Switch!");
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
    };

    let mut stream = TcpStream::connect((address, nxlink::SERVER_PORT))
        .map_err(|_| Error::new(format!("Connection to {address} failed")))?;
    let mut log = io::stdout();
    nxlink::upload(&mut stream, &name, &mut file, size, &arguments, &mut log)?;
    // The console may have closed its end already.
    let _ = stream.shutdown(Shutdown::Write);
    drop(stream);

    if options.server {
        println!("starting server");
        nxlink::serve(&mut io::stdout(), &mut log)?;
        println!("exiting ... ");
    }
    Ok(ExitCode::SUCCESS)
}
