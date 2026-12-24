// SPDX-License-Identifier: ISC
// Copyright 2017-2018 libnx Authors

//! Sends a program to the netloader of the homebrew menu.
//!
//! Integers are little endian. The computer sends the length of the file name, the name and
//! the length of the file, and the console answers with a status. The file follows as a zlib
//! stream in chunks, each behind its length. After a second answer the computer sends the
//! length and the bytes of the argument list, every argument ending with a zero.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, ToSocketAddrs, UdpSocket};
use std::time::Duration;

use flate2::{Compress, Compression, FlushCompress, Status};

use crate::{Error, Result};

/// Port on which the console waits for programs.
pub const SERVER_PORT: u16 = 28280;
/// Port on which the computer waits for answers and for the output of the program.
pub const CLIENT_PORT: u16 = 28771;

/// The netloader rejects larger chunks.
const CHUNK: usize = 16 * 1024;
/// Room of the original for the argument list.
const MAX_ARGUMENTS: usize = 3068;

/// The name to send: `upload` if given, which keeps the file name if it names a directory.
pub fn remote_name(file: &[u8], upload: Option<&[u8]>) -> Vec<u8> {
    let separator = file
        .iter()
        .rposition(|&byte| byte == b'/')
        .or_else(|| file.iter().rposition(|&byte| byte == b'\\'));
    let base = &file[separator.map_or(0, |at| at + 1)..];
    match upload {
        Some(directory) if directory.ends_with(b"/") => [directory, base].concat(),
        Some(name) => name.to_vec(),
        None => base.to_vec(),
    }
}

/// Splits `--args` at spaces and quotes like the original, which makes empty arguments of an
/// empty text, of spaces at the end and of a quote without an end.
fn split_arguments(text: &[u8], out: &mut Vec<u8>) {
    let byte = |at: usize| text.get(at).copied().unwrap_or(0);
    let mut at = 0;
    let mut left = text.len() as isize;
    let mut next = |left: &mut isize| {
        let c = byte(at);
        at += 1;
        *left -= 1;
        c
    };
    loop {
        let mut c = next(&mut left);
        while c == b' ' && left >= 0 {
            c = next(&mut left);
        }
        if matches!(c, b'"' | b'\'') {
            let quote = c;
            loop {
                c = next(&mut left);
                if c != quote {
                    out.push(c);
                }
                if c == quote || left < 0 {
                    break;
                }
            }
        } else {
            loop {
                out.push(c);
                c = next(&mut left);
                if c == b' ' || left < 0 {
                    break;
                }
            }
        }
        out.push(0);
        if left < 0 {
            break;
        }
    }
}

/// The argument list: the arguments after the file name, then those of `--args`.
pub fn argument_list<'a>(
    arguments: impl IntoIterator<Item = &'a [u8]>,
    extra: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut list = Vec::new();
    for argument in arguments {
        // The original drops this argument and all after it.
        if list.len() + argument.len() + 5 >= MAX_ARGUMENTS + 2 {
            break;
        }
        list.extend_from_slice(argument);
        list.push(0);
    }
    if let Some(extra) = extra {
        split_arguments(extra, &mut list);
        if list.len() > MAX_ARGUMENTS {
            return Err(Error::new("Arguments are too long"));
        }
    }
    Ok(list)
}

/// The IPv4 address of a host name or address.
pub fn resolve(host: &str) -> Option<Ipv4Addr> {
    (host, 0)
        .to_socket_addrs()
        .ok()?
        .find_map(|address| match address {
            SocketAddr::V4(address) => Some(*address.ip()),
            SocketAddr::V6(_) => None,
        })
        .filter(|address| !address.is_broadcast())
}

/// Calls for a console on the local network and waits 150 ms for each of `retries` calls.
pub fn find_console(retries: u32) -> Result<Option<Ipv4Addr>> {
    let receiver = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, CLIENT_PORT))
        .map_err(|error| Error::new(format!("bind receive socket: {error}")))?;
    receiver.set_read_timeout(Some(Duration::from_millis(150)))?;
    let sender = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    sender.set_broadcast(true)?;
    let target = SocketAddrV4::new(Ipv4Addr::BROADCAST, SERVER_PORT);
    let mut answer = [0; 256];
    for _ in 0..retries {
        if let Err(error) = sender.send_to(b"nxboot", target) {
            eprintln!("sendto: {error}");
        }
        if let Ok((length, SocketAddr::V4(from))) = receiver.recv_from(&mut answer)
            && answer[..length].starts_with(b"bootnx")
        {
            return Ok(Some(*from.ip()));
        }
    }
    Ok(None)
}

fn send_length(stream: &mut impl Write, length: usize) -> io::Result<()> {
    stream.write_all(&(length as u32).to_le_bytes())
}

fn answer(stream: &mut impl Read) -> Option<i32> {
    let mut bytes = [0; 4];
    stream.read_exact(&mut bytes).ok()?;
    Some(i32::from_le_bytes(bytes))
}

/// Sends `file` of `size` bytes and the argument list to the netloader behind `stream`.
///
/// `name` is what the console stores the file as. Progress goes to `log`.
pub fn upload(
    stream: &mut (impl Read + Write),
    name: &[u8],
    file: &mut impl Read,
    size: u64,
    arguments: &[u8],
    log: &mut impl Write,
) -> Result<()> {
    let size = u32::try_from(size).map_err(|_| Error::new("File is too large to send"))?;
    let failed = |what: &str| {
        let what = what.to_owned();
        move |error: io::Error| Error::new(format!("Failed sending {what}: {error}"))
    };
    send_length(stream, name.len()).map_err(failed("filename length"))?;
    stream.write_all(name).map_err(failed("filename"))?;
    send_length(stream, size as usize).map_err(failed("file length"))?;
    match answer(stream) {
        None => return Err(Error::new("Invalid response")),
        Some(0) => {}
        Some(status) => {
            return Err(Error::new(match status {
                -1 => "Failed to create file".into(),
                -2 => "Insufficient space".into(),
                -3 => "Insufficient memory".into(),
                _ => format!("The console refused the file ({status})"),
            }));
        }
    }

    let shown = String::from_utf8_lossy(name);
    writeln!(log, "Sending {shown}, {size} bytes")?;
    let (sent, blocks) = send_compressed(stream, file).map_err(failed(&shown))?;
    writeln!(
        log,
        "{sent} sent ({:.2}%), {blocks} blocks",
        (sent as f64 * 100.0) as f32 / size as f32
    )?;

    if answer(stream).is_none() {
        return Err(Error::new(format!("Failed sending {shown}")));
    }
    let mut command = (arguments.len() as u32).to_le_bytes().to_vec();
    command.extend_from_slice(arguments);
    stream.write_all(&command).map_err(failed("command line"))
}

/// Sends the zlib stream of `file` in chunks and returns the bytes and chunks sent.
fn send_compressed(stream: &mut impl Write, file: &mut impl Read) -> io::Result<(u64, u64)> {
    let mut compress = Compress::new(Compression::default(), true);
    let mut input = Vec::with_capacity(CHUNK);
    let mut output = vec![0; CHUNK];
    let mut blocks = 0;
    loop {
        input.clear();
        file.by_ref().take(CHUNK as u64).read_to_end(&mut input)?;
        let flush = if input.len() < CHUNK {
            FlushCompress::Finish
        } else {
            FlushCompress::None
        };
        let mut rest = &input[..];
        loop {
            let (read, written) = (compress.total_in(), compress.total_out());
            let status = compress
                .compress(rest, &mut output, flush)
                .map_err(io::Error::other)?;
            rest = &rest[(compress.total_in() - read) as usize..];
            let length = (compress.total_out() - written) as usize;
            if length > 0 {
                send_length(stream, length)?;
                stream.write_all(&output[..length])?;
                blocks += 1;
            }
            if status == Status::StreamEnd {
                return Ok((compress.total_out(), blocks));
            }
            if length < CHUNK && rest.is_empty() && flush == FlushCompress::None {
                break;
            }
        }
    }
}

/// Copies what the program prints to `out` until it closes its connection.
pub fn serve(out: &mut impl Write, log: &mut impl Write) -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, CLIENT_PORT))
        .map_err(|error| Error::new(format!("bind listen socket: {error}")))?;
    writeln!(log, "server active ...")?;
    log.flush()?;
    let (mut connection, _) = listener.accept()?;
    drop(listener);
    let mut buffer = [0; 256];
    loop {
        match connection.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(length) => {
                out.write_all(&buffer[..length])?;
                out.flush()?;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => {
                eprintln!("recv: {error}");
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Console {
        answers: io::Cursor<Vec<u8>>,
        received: Vec<u8>,
    }

    impl Read for Console {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.answers.read(buffer)
        }
    }

    impl Write for Console {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.received.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn console(answers: &[i32]) -> Console {
        Console {
            answers: io::Cursor::new(answers.iter().flat_map(|a| a.to_le_bytes()).collect()),
            received: Vec::new(),
        }
    }

    fn take<'a>(bytes: &mut &'a [u8]) -> &'a [u8] {
        let (length, rest) = bytes.split_first_chunk().unwrap();
        let (value, rest) = rest.split_at(u32::from_le_bytes(*length) as usize);
        *bytes = rest;
        value
    }

    #[test]
    fn sends_name_file_and_arguments() {
        // Noise does not compress, so the output spans several chunks.
        let mut state = 1u64;
        let file: Vec<u8> = (0..3 * CHUNK)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                (state >> 56) as u8
            })
            .collect();
        for size in [0, 1, CHUNK, 3 * CHUNK] {
            let mut console = console(&[0, 0]);
            upload(
                &mut console,
                b"a.nro",
                &mut &file[..size],
                size as u64,
                b"x\0",
                &mut io::sink(),
            )
            .unwrap();
            let mut received = &console.received[..];
            assert_eq!(take(&mut received), b"a.nro");
            let (length, rest) = received.split_first_chunk().unwrap();
            assert_eq!(u32::from_le_bytes(*length) as usize, size);
            received = rest;
            let mut inflater = flate2::Decompress::new(true);
            let mut inflated = Vec::with_capacity(size + 1);
            loop {
                let chunk = take(&mut received);
                assert!((1..=CHUNK).contains(&chunk.len()));
                let status = inflater
                    .decompress_vec(chunk, &mut inflated, flate2::FlushDecompress::None)
                    .unwrap();
                if status == Status::StreamEnd {
                    break;
                }
            }
            assert_eq!(inflated, &file[..size]);
            assert_eq!(received, b"\x02\0\0\0x\0");
        }
    }

    #[test]
    fn stops_when_the_console_refuses() {
        let mut console = console(&[-2]);
        let error = upload(&mut console, b"a", &mut &b""[..], 0, b"", &mut io::sink());
        assert_eq!(error.unwrap_err().to_string(), "Insufficient space");
    }

    #[test]
    fn names_the_remote_file() {
        assert_eq!(remote_name(b"a/b\\c.nro", None), b"b\\c.nro");
        assert_eq!(remote_name(b"a\\c.nro", None), b"c.nro");
        assert_eq!(remote_name(b"a/c.nro", Some(b"d/e.nro")), b"d/e.nro");
        assert_eq!(remote_name(b"a/c.nro", Some(b"d/")), b"d/c.nro");
    }

    #[test]
    fn splits_arguments_like_the_original() {
        for (text, list) in [
            ("", &b"\0\0"[..]),
            ("a", b"a\0"),
            ("  a  b", b"a\0b\0"),
            ("a ", b"a\0\0\0"),
            ("\"a b\" 'c'", b"a b\0c\0\0\0"),
            ("'a", b"a\0\0"),
        ] {
            assert_eq!(
                argument_list([], Some(text.as_bytes())).unwrap(),
                list,
                "{text:?}"
            );
        }
        assert_eq!(argument_list([&b"x y"[..], b""], None).unwrap(), b"x y\0\0");
    }
}
