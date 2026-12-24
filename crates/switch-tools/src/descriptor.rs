// SPDX-License-Identifier: ISC
// Copyright 2018 SciresM

//! The JSON descriptor of a process, which `npdmtool` and `elf2kip` read.

use cjson::Value;

use crate::{Error, Result};

const MAX_CAPABILITIES: usize = 0x20;

/// Receives the messages about fields that are missing or wrong.
pub type Warn<'a> = dyn FnMut(&str) + 'a;

pub fn parse(json: &[u8]) -> Result<Value> {
    cjson::parse(json).map_err(|at| {
        Error::new(format!(
            "JSON Parse Error: {}",
            String::from_utf8_lossy(&json[at.min(json.len())..])
        ))
    })
}

fn missing(field: &str) -> Error {
    Error::new(format!("Failed to get {field} (field not present)."))
}

fn empty(field: &str) -> Error {
    Error::new(format!("Failed to get {field} (empty string)"))
}

/// What `strtoull` with base 16 reads from the start of `text`, `None` if it finds no digit.
///
/// A value out of range is always fatal: the C tools never reset `errno`, so every later
/// number fails there too.
pub(crate) fn read_hex(text: &[u8], field: &str) -> Result<Option<u64>> {
    let start = text
        .iter()
        .position(|byte| !matches!(byte, b' ' | b'\t'..=b'\r'))
        .unwrap_or(text.len());
    let mut text = &text[start..];
    let negative = text.first() == Some(&b'-');
    if matches!(text.first(), Some(b'+' | b'-')) {
        text = &text[1..];
    }
    if let [b'0', b'x' | b'X', digit, ..] = text
        && digit.is_ascii_hexdigit()
    {
        text = &text[2..];
    }
    let mut digits = text
        .iter()
        .map_while(|&byte| char::from(byte).to_digit(16))
        .peekable();
    if digits.peek().is_none() {
        return Ok(None);
    }
    let value = digits.try_fold(0u64, |value, digit| {
        value
            .checked_mul(16)
            .map(|value| value | u64::from(digit))
            .ok_or_else(|| Error::new(format!("Failed to get {field} (value out of range)")))
    })?;
    Ok(Some(if negative {
        value.wrapping_neg()
    } else {
        value
    }))
}

pub(crate) fn parse_hex(text: &[u8], field: &str) -> Result<u64> {
    read_hex(text, field)?.ok_or_else(|| empty(field))
}

pub(crate) fn string<'a>(object: &'a Value, field: &str) -> Result<&'a [u8]> {
    match object.get(field) {
        Some(Value::String(text)) => Ok(text),
        _ => Err(missing(field)),
    }
}

/// A number of a JSON value, cut to the low byte like the C code does.
pub(crate) fn u8_field(object: &Value, field: &str) -> Result<u8> {
    match object.get(field) {
        Some(&Value::Number(number)) => Ok(number as u8),
        _ => Err(missing(field)),
    }
}

fn u16_value(value: Option<&Value>, field: &str) -> Result<u16> {
    match value {
        Some(&Value::Number(number)) => Ok(number as u16),
        _ => Err(missing(field)),
    }
}

pub(crate) fn bool_field(object: &Value, field: &str) -> Result<bool> {
    match object.get(field) {
        Some(&Value::Bool(value)) => Ok(value),
        _ => Err(missing(field)),
    }
}

fn hex_value(value: Option<&Value>, field: &str) -> Result<u64> {
    match value {
        Some(Value::String(text)) => parse_hex(text, field),
        _ => Err(missing(field)),
    }
}

/// A 64 bit value, which is written as a hex string.
pub(crate) fn u64_field(object: &Value, field: &str) -> Result<u64> {
    hex_value(object.get(field), field)
}

/// A 64 bit value that may be absent or without digits, which is only worth a message.
pub(crate) fn u64_optional(
    object: &Value,
    field: &str,
    warn: &mut Warn<'_>,
) -> Result<Option<u64>> {
    let (value, problem) = match object.get(field) {
        Some(Value::String(text)) => (read_hex(text, field)?, empty(field)),
        _ => (None, missing(field)),
    };
    if value.is_none() {
        warn(&problem.to_string());
    }
    Ok(value)
}

/// A field that has an older name, which counts where the new one cannot be read.
pub(crate) fn u64_renamed(
    object: &Value,
    field: &str,
    old: &str,
    warn: &mut Warn<'_>,
) -> Result<u64> {
    match u64_optional(object, field, warn)? {
        Some(value) => Ok(value),
        None => u64_field(object, old),
    }
}

pub(crate) fn name(json: &Value) -> Result<&[u8]> {
    match json.get("name") {
        Some(Value::String(name)) => Ok(&name[..name.len().min(15)]),
        _ => Err(Error::new(
            "Failed to get title name (name field not present).",
        )),
    }
}

pub(crate) fn stack_size(json: &Value) -> Result<u32> {
    u32::try_from(u64_field(json, "main_thread_stack_size")?)
        .map_err(|_| Error::new("Error: Main thread stack size must be a u32!"))
}

/// The two tools differ in what they accept in the capabilities.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Kip,
    Npdm,
}

/// Encodes `kernel_capabilities` as kernel capability descriptors.
pub(crate) fn capabilities(json: &Value, format: Format, warn: &mut Warn<'_>) -> Result<Vec<u32>> {
    let list: Vec<(Option<&[u8]>, &Value)> = match json.get("kernel_capabilities") {
        Some(Value::Array(items)) => items.iter().map(|item| (None, item)).collect(),
        Some(Value::Object(members)) => {
            warn("Using deprecated kernel_capabilities format. Please turn it into an array.");
            members
                .iter()
                .map(|(name, value)| (Some(&name[..]), value))
                .collect()
        }
        _ => return Err(Error::new("Kernel Capabilities must be an array!")),
    };

    let mut out = Vec::new();
    for (key, item) in list {
        let (kind, value, label) = match key {
            Some(kind) => (kind, Some(item), String::from_utf8_lossy(kind)),
            None => (string(item, "type")?, item.get("value"), "value".into()),
        };
        // `elf2kip` checks the room for every descriptor, `npdmtool` only for map regions.
        let room = |out: &[u32], needed: usize| {
            if out.len() + needed > MAX_CAPABILITIES {
                Err(Error::new("Error: Too many capabilities!"))
            } else {
                Ok(())
            }
        };
        let check = |out: &[u32], needed| match format {
            Format::Kip => room(out, needed),
            Format::Npdm => Ok(()),
        };
        let object = |what: &str| match value {
            Some(value @ Value::Object(_)) => Ok(value),
            _ => Err(Error::new(format!(
                "{what} Capability value must be object!"
            ))),
        };

        match kind {
            b"kernel_flags" => {
                check(&out, 1)?;
                let value = object("Kernel Flags")?;
                let highest = u8_field(value, "highest_thread_priority")?;
                let lowest = u8_field(value, "lowest_thread_priority")?;
                let highest_cpu = u8_field(value, "highest_cpu_id")?;
                let lowest_cpu = u8_field(value, "lowest_cpu_id")?;
                // A lower number is a higher priority, either order is accepted.
                let descriptor = u32::from(highest_cpu) << 20
                    | u32::from(lowest_cpu) << 12
                    | u32::from(highest.min(lowest) & 0x3F) << 6
                    | u32::from(highest.max(lowest) & 0x3F);
                out.push(descriptor << 4 | 0x0007);
            }
            b"syscalls" => syscalls(object("Syscalls")?, &mut out, format, warn)?,
            b"map" => {
                check(&out, 2)?;
                let value = object("Map")?;
                let address = u64_field(value, "address")?;
                let size = u64_field(value, "size")?;
                let read_only = u32::from(bool_field(value, "is_ro")?);
                let io = bool_field(value, "is_io")?;
                let first = (address >> 12) as u32 & 0x00FF_FFFF | read_only << 24;
                let second = (size >> 12) as u32 & 0x000F_FFFF
                    | ((address >> 36) as u32 & 0xF) << 20
                    | u32::from(!io) << 24;
                out.extend([first << 7 | 0x003F, second << 7 | 0x003F]);
            }
            b"map_page" => {
                check(&out, 1)?;
                let address = hex_value(value, &label)?;
                out.push(((address >> 12) as u32 & 0x00FF_FFFF) << 8 | 0x007F);
            }
            b"map_region" => {
                room(&out, 1)?;
                out.push(map_region(value)?);
            }
            b"irq_pair" => {
                check(&out, 1)?;
                let Some(Value::Array(irqs)) = value else {
                    return Err(Error::new("Error: IRQ Pairs must have size 2 array value."));
                };
                let [first, second] = &irqs[..] else {
                    return Err(Error::new("Error: IRQ Pairs must have size 2 array value."));
                };
                let irq = |irq: &Value| match *irq {
                    Value::Null => Ok(0x3FF),
                    Value::Number(number) => Ok(u32::from(number as u16 & 0x3FF)),
                    _ => Err(Error::new("Failed to parse IRQ value.")),
                };
                out.push((irq(first)? | irq(second)? << 10) << 12 | 0x07FF);
            }
            b"application_type" => {
                check(&out, 1)?;
                let kind = u16_value(value, &label)?;
                out.push(u32::from(kind & 7) << 14 | 0x1FFF);
            }
            b"min_kernel_version" => {
                check(&out, 1)?;
                let version = match value {
                    Some(&Value::Number(number)) => number as u64,
                    Some(text @ Value::String(_)) => hex_value(Some(text), &label)?,
                    _ => {
                        return Err(Error::new(
                            "Error: Kernel version must be integer or hex strings.",
                        ));
                    }
                };
                out.push((version as u32 & 0xFFFF) << 15 | 0x3FFF);
            }
            b"handle_table_size" => {
                check(&out, 1)?;
                let size = u16_value(value, &label)?;
                out.push(u32::from(size) << 16 | 0x7FFF);
            }
            b"debug_flags" => {
                check(&out, 1)?;
                let value = object("Debug Flag")?;
                let mut flag = |field| match bool_field(value, field) {
                    Ok(set) => Ok(u32::from(set)),
                    Err(error) if format == Format::Npdm => {
                        warn(&error.to_string());
                        Ok(0)
                    }
                    Err(error) => Err(error),
                };
                let allow = flag("allow_debug")?;
                let force = flag("force_debug")?;
                let force_prod = flag("force_debug_prod")?;
                if format == Format::Npdm && allow + force + force_prod > 1 {
                    return Err(Error::new(
                        "Only one of allow_debug, force_debug, or force_debug_prod can be set!",
                    ));
                }
                out.push((allow | force_prod << 1 | force << 2) << 17 | 0xFFFF);
            }
            // `npdmtool` passes over what it does not know.
            _ if format == Format::Npdm => {}
            _ => {
                return Err(Error::new(format!(
                    "Error: unknown capability {}",
                    String::from_utf8_lossy(kind)
                )));
            }
        }
    }
    Ok(out)
}

fn syscalls(value: &Value, out: &mut Vec<u32>, format: Format, warn: &mut Warn<'_>) -> Result<()> {
    let invalid = || Error::new("Error: Syscall entries must be integers or hex strings.");
    let Value::Object(members) = value else {
        unreachable!("the caller checked for an object");
    };
    let mut masks = [0u32; 8];
    for (name, member) in members {
        let id = match member {
            &Value::Number(number) => number as u64,
            // The C code looks the string up again by name, so the first of equal names wins.
            Value::String(_) => {
                let name_text = String::from_utf8_lossy(name);
                let first = members.iter().find(|(other, _)| other == name);
                let text = match first {
                    Some((_, Value::String(text))) => parse_hex(text, &name_text),
                    _ => Err(missing(&name_text)),
                };
                text.map_err(|error| {
                    warn(&error.to_string());
                    invalid()
                })?
            }
            _ => return Err(invalid()),
        };
        if id >= 0xC0 {
            return Err(Error::new(
                "Error: All syscall entries must be numbers in [0, 0xBF]",
            ));
        }
        masks[id as usize / 0x18] |= 1 << (id % 0x18);
    }
    for (index, &mask) in (0u32..).zip(&masks) {
        if mask != 0 {
            if format == Format::Kip && out.len() >= MAX_CAPABILITIES {
                return Err(Error::new("Error: Too many capabilities!"));
            }
            out.push((mask | index << 24) << 5 | 0x000F);
        }
    }
    Ok(())
}

fn map_region(value: Option<&Value>) -> Result<u32> {
    let Some(Value::Array(regions)) = value else {
        return Err(Error::new("Map Region capability value must be array!"));
    };
    let mut descriptor = 0x3FF;
    for (index, region) in regions.iter().enumerate() {
        if index >= 3 {
            return Err(Error::new("Too many region descriptors!"));
        }
        if !matches!(region, Value::Object(_)) {
            return Err(Error::new("Region descriptor value must be object!"));
        }
        let kind = u8_field(region, "region_type")?;
        let read_only = bool_field(region, "is_ro")?;
        descriptor |= (u32::from(kind & 0x3F) | u32::from(read_only) << 6) << (11 + 7 * index);
    }
    Ok(descriptor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(capabilities_json: &str, format: Format) -> Result<Vec<u32>> {
        let json = parse(format!("{{\"kernel_capabilities\":{capabilities_json}}}").as_bytes())?;
        capabilities(&json, format, &mut |_| {})
    }

    #[test]
    fn encodes_every_kind() {
        let text = r#"[
            {"type":"kernel_flags","value":{"highest_thread_priority":63,"lowest_thread_priority":24,"highest_cpu_id":3,"lowest_cpu_id":3}},
            {"type":"syscalls","value":{"a":"0x01","b":"0x19","c":2}},
            {"type":"map","value":{"address":"0x70019000","size":"0x1000","is_ro":true,"is_io":true}},
            {"type":"map_page","value":"0x60006000"},
            {"type":"map_region","value":[{"region_type":1,"is_ro":true}]},
            {"type":"irq_pair","value":[32,null]},
            {"type":"application_type","value":1},
            {"type":"min_kernel_version","value":"0x0030"},
            {"type":"handle_table_size","value":512},
            {"type":"debug_flags","value":{"allow_debug":false,"force_debug":true,"force_debug_prod":false}}
        ]"#;
        assert_eq!(
            encode(text, Format::Kip).unwrap(),
            [
                0x0303_63F7,
                0x0000_00CF,
                0x2000_004F,
                0x8380_0CBF,
                0x0000_00BF,
                0x0600_067F,
                0x0002_0BFF,
                0xFFC2_07FF,
                0x0000_5FFF,
                0x0018_3FFF,
                0x0200_7FFF,
                0x0008_FFFF,
            ]
        );
    }

    #[test]
    fn formats_differ_in_what_they_allow() {
        let unknown = r#"[{"type":"nothing"}]"#;
        assert!(encode(unknown, Format::Kip).is_err());
        assert_eq!(encode(unknown, Format::Npdm).unwrap(), []);
        let pages = r#"{"map_page":"1"}"#;
        assert_eq!(encode(pages, Format::Npdm).unwrap(), [0x7F]);
        let many = format!("[{}]", [r#"{"type":"map_page","value":"0"}"#; 33].join(","));
        assert!(encode(&many, Format::Kip).is_err());
        assert_eq!(encode(&many, Format::Npdm).unwrap().len(), 33);
    }

    #[test]
    fn hex_strings_read_like_strtoull() {
        let hex = |text: &str| parse_hex(text.as_bytes(), "x").ok();
        assert_eq!(hex(" 0x1Fzz"), Some(0x1F));
        assert_eq!(hex("0x"), Some(0));
        assert_eq!(hex("-2"), Some(u64::MAX - 1));
        assert_eq!(hex("10000000000000000"), None);
        assert_eq!(hex("z"), None);
        assert_eq!(read_hex(b"z", "x").unwrap(), None);
    }
}
