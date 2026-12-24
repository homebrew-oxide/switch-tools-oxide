# switch-tools-oxide

[![Sponsor](https://img.shields.io/badge/Sponsor-DevYukine-EA4AAA?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/DevYukine)

switch-tools-oxide holds the build tools for Nintendo Switch homebrew, a Rust rewrite of [switch-tools](https://github.com/switchbrew/switch-tools) with the same program names, arguments and output files.

[Features](#supported-features) · [Install](#install) · [Quick start](#quick-start) · [Differences](#differences-from-switch-tools)

## Supported features

| Program | What it makes |
|---|---|
| `elf2nro` | NRO applications with icon, NACP and RomFS |
| `elf2nso` | NSO executables with LZ4 compressed segments |
| `elf2kip` | KIP1 initial processes with BLZ compressed segments |
| `npdmtool` | `main.npdm` from a JSON descriptor |
| `nacptool` | `control.nacp` |
| `build_pfs0` | PFS0 archives |
| `build_romfs` | RomFS images |
| `nxlink` | Nothing: it sends an NRO to the homebrew menu and shows its output |

## Install

You need [rustup](https://rustup.rs/). It reads `rust-toolchain.toml` and installs the toolchain that the project names.

```sh
# all programs, into ~/.cargo/bin
cargo install --locked --git https://github.com/homebrew-oxide/switch-tools-oxide switch-tools
```

If devkitPro is installed, put `~/.cargo/bin` before `$DEVKITPRO/tools/bin` in `PATH`.

## Quick start

```sh
# Describe the application: name, author, version, output file
nacptool --create "My App" "Me" 1.0.0 control.nacp

# Pack the program with the description and a folder of data files
elf2nro my-app.elf my-app.nro --nacp=control.nacp --romfsdir=romfs

# Send it to a console that waits in the homebrew menu, and show what it prints
nxlink -a 192.168.1.20 -s my-app.nro
```

To build a program to pack, see [libnx-oxide](https://github.com/homebrew-oxide/libnx-oxide).

## Differences from switch-tools

The files match those of switch-tools 1.13.1 byte for byte, except where the original writes a broken file:

| Program | Difference |
|---|---|
| `elf2nro` | `--romfsdir` works without `--icon`, `--nacp` or `--romfs` |
| `elf2nro`, `elf2kip` | Segments with gaps between them are an error |
| `elf2nro`, `elf2nso`, `elf2kip` | More than three loadable segments are an error. Link with the linker script of your target |
| `build_pfs0` | A failure ends with exit code 1, not 0 |
| `nxlink` | `--path` with a trailing `/` keeps the file name |
| `nxlink` | The compressed bytes on the network differ, the file that arrives is the same |
| `npdmtool`, `elf2kip` | On macOS, a hex field without digits does not make all later hex fields fail |

Broken input ends with an error message. The wording of some messages differs.

The programs are compared with the originals on macOS. They are not tested on Windows or Linux, and `nxlink` has not sent a file to a real console.

## Development

```sh
cargo test
```

The tests run on your computer and need no console.

## Built with

- **sha2** for NSO hashes and **flate2** for the nxlink transfer.

## Contributing

Issues are welcome, and so are changes with a test. Run `cargo test` first. Commit subjects follow [Conventional Commits](https://www.conventionalcommits.org/).

## License

[ISC](LICENSE), the license of switch-tools. `crates/cjson` is [MIT](crates/cjson/LICENSE) and `crates/lz4-block` is [BSD 2-Clause](crates/lz4-block/LICENSE). [NOTICE](NOTICE) names the upstream version.

## Acknowledgments

The formats and behavior come from [switch-tools](https://github.com/switchbrew/switch-tools) by switchbrew and its contributors. The parser follows [cJSON](https://github.com/DaveGamble/cJSON), the compressor [LZ4](https://github.com/lz4/lz4).
