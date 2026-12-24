// SPDX-License-Identifier: ISC
// Copyright 2018 SciresM

//! `main.npdm`, the permissions of a program.

use cjson::Value;

use crate::descriptor::{self, Format, Warn};
use crate::{Error, Result, put_u32, put_u64};

const META_SIZE: usize = 0x80;
const ACID_SIZE: usize = 0x240;
const ACI0_SIZE: usize = 0x40;
const FAC_SIZE: usize = 0x2C;
const FAH_SIZE: usize = 0x1C;

/// Pads with zeros to the next multiple of 16.
fn align(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(0x10), 0);
}

/// The NPDM of a JSON descriptor. Messages about fields go to `warn`.
///
/// The signature and the key of the ACID are left zero.
pub fn build(json: &[u8], warn: &mut Warn<'_>) -> Result<Vec<u8>> {
    let json = &descriptor::parse(json)?;

    let mut meta = vec![0; META_SIZE];
    meta[..4].copy_from_slice(b"META");
    let name = descriptor::name(json)?;
    meta[0x20..0x20 + name.len()].copy_from_slice(name);
    put_u32(&mut meta, 0x1C, descriptor::stack_size(json)?);
    meta[0x0E] = descriptor::u8_field(json, "main_thread_priority")?;
    meta[0x0F] = descriptor::u8_field(json, "default_cpu_id")?;

    let mut optional = |field| {
        descriptor::u64_optional(json, field, warn).map(|value| value.map(|value| value as u32))
    };
    let resources = optional("system_resource_size")?;
    let version = match optional("version")? {
        Some(version) => Some(version),
        None => optional("process_category")?,
    };
    put_u32(&mut meta, 0x14, resources.unwrap_or(0));
    put_u32(&mut meta, 0x18, version.unwrap_or(0));

    let mut flags = (descriptor::u8_field(json, "address_space_type")? & 3) << 1;
    flags |= u8::from(descriptor::bool_field(json, "is_64_bit")?);
    for (bit, field) in [
        (4, "optimize_memory_allocation"),
        (5, "disable_device_address_space_merge"),
        (6, "enable_alias_region_extra_size"),
        (7, "prevent_code_reads"),
    ] {
        match descriptor::bool_field(json, field) {
            Ok(set) => flags |= u8::from(set) << bit,
            Err(error) => warn(&error.to_string()),
        }
    }
    meta[0x0C] = flags;
    match descriptor::u8_field(json, "signature_key_generation") {
        Ok(generation) => put_u32(&mut meta, 0x04, generation.into()),
        Err(error) => warn(&error.to_string()),
    }

    let mut acid = vec![0; ACID_SIZE];
    acid[0x200..0x204].copy_from_slice(b"ACID");
    let retail = u32::from(descriptor::bool_field(json, "is_retail")?);
    let pool = u32::from(descriptor::u8_field(json, "pool_partition")? & 3);
    put_u32(&mut acid, 0x20C, retail | pool << 2);
    for (offset, field, old) in [
        (0x210, "program_id_range_min", "title_id_range_min"),
        (0x218, "program_id_range_max", "title_id_range_max"),
    ] {
        let id = descriptor::u64_renamed(json, field, old, warn)?;
        put_u64(&mut acid, offset, id);
    }

    let mut aci0 = vec![0; ACI0_SIZE];
    aci0[..4].copy_from_slice(b"ACI0");
    let program_id = descriptor::u64_renamed(json, "program_id", "title_id", warn)?;
    put_u64(&mut aci0, 0x10, program_id);

    let access = match json.get("filesystem_access") {
        Some(access @ Value::Object(_)) => access,
        _ => return Err(Error::new("Filesystem Access must be an object!")),
    };
    let permissions = descriptor::u64_field(access, "permissions")?;

    put_u32(&mut acid, 0x220, ACID_SIZE as u32);
    put_u32(&mut acid, 0x224, FAC_SIZE as u32);
    let mut fac = [0; FAC_SIZE];
    fac[0] = 1;
    put_u64(&mut fac, 4, permissions);
    acid.extend_from_slice(&fac);
    align(&mut acid);

    let fah = access_header(access, permissions)?;
    put_u32(&mut aci0, 0x20, ACI0_SIZE as u32);
    put_u32(&mut aci0, 0x24, fah.len() as u32);
    aci0.extend_from_slice(&fah);
    align(&mut aci0);

    let services = services(json, warn)?;
    for (container, header) in [(&mut aci0, 0x28), (&mut acid, 0x228)] {
        let offset = container.len() as u32;
        put_u32(container, header, offset);
        put_u32(container, header + 4, services.len() as u32);
        container.extend_from_slice(&services);
        align(container);
    }

    let capabilities: Vec<u8> = descriptor::capabilities(json, Format::Npdm, warn)?
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    for (container, header) in [(&mut aci0, 0x30), (&mut acid, 0x230)] {
        let offset = container.len() as u32;
        put_u32(container, header, offset);
        put_u32(container, header + 4, capabilities.len() as u32);
        container.extend_from_slice(&capabilities);
    }

    let signed = acid.len() as u32 - 0x100;
    put_u32(&mut acid, 0x204, signed);
    let aci0_offset = (META_SIZE + acid.len()).next_multiple_of(0x10);
    put_u32(&mut meta, 0x70, aci0_offset as u32);
    put_u32(&mut meta, 0x74, aci0.len() as u32);
    put_u32(&mut meta, 0x78, META_SIZE as u32);
    put_u32(&mut meta, 0x7C, acid.len() as u32);

    let mut npdm = meta;
    npdm.extend_from_slice(&acid);
    align(&mut npdm);
    npdm.extend_from_slice(&aci0);
    Ok(npdm)
}

/// The filesystem access header with the ids of the content and save data owners.
fn access_header(access: &Value, permissions: u64) -> Result<Vec<u8>> {
    let mut header = vec![0; FAH_SIZE];
    put_u32(&mut header, 0, 1);
    put_u64(&mut header, 4, permissions);

    let mut content = Vec::new();
    if let Some(Value::Array(ids)) = access.get("content_owner_ids")
        && !ids.is_empty()
    {
        content.extend_from_slice(&(ids.len() as u32).to_le_bytes());
        for id in ids {
            let id = match id {
                Value::String(text) => descriptor::parse_hex(text, "content_owner_ids")?,
                _ => {
                    return Err(Error::new(
                        "Failed to get content_owner_ids (field not present).",
                    ));
                }
            };
            content.extend_from_slice(&id.to_le_bytes());
        }
    }

    let mut save_data = Vec::new();
    // The count of an empty list is written but not counted, where it falls into padding.
    if let Some(Value::Array(owners)) = access.get("save_data_owner_ids")
        && !owners.is_empty()
    {
        if owners
            .iter()
            .any(|owner| !matches!(owner, Value::Object(_)))
        {
            return Err(Error::new("Save data owners must be objects!"));
        }
        save_data.extend_from_slice(&(owners.len() as u32).to_le_bytes());
        let mut ids = Vec::new();
        for owner in owners {
            save_data.push(descriptor::u8_field(owner, "accessibility")?);
            ids.extend_from_slice(&descriptor::u64_field(owner, "id")?.to_le_bytes());
        }
        save_data.resize(save_data.len().next_multiple_of(4), 0);
        save_data.extend_from_slice(&ids);
    }

    put_u32(&mut header, 0x0C, FAH_SIZE as u32);
    put_u32(&mut header, 0x10, content.len() as u32);
    put_u32(&mut header, 0x14, (FAH_SIZE + content.len()) as u32);
    put_u32(&mut header, 0x18, save_data.len() as u32);
    header.extend_from_slice(&content);
    header.extend_from_slice(&save_data);
    Ok(header)
}

/// The service access control: hosted services first, then used ones.
fn services(json: &Value, warn: &mut Warn<'_>) -> Result<Vec<u8>> {
    let mut list: Vec<(&[u8], bool)> = Vec::new();
    let strings = || Error::new("service_access must be an array of string");
    match json.get("service_host") {
        None => {}
        Some(Value::Array(hosted)) => {
            for service in hosted {
                let Value::String(name) = service else {
                    return Err(strings());
                };
                list.push((name, true));
            }
        }
        Some(_) => return Err(Error::new("Service Host must be an array!")),
    }
    match json.get("service_access") {
        None => {}
        Some(Value::Array(used)) => {
            for service in used {
                let Value::String(name) = service else {
                    return Err(strings());
                };
                list.push((name, false));
            }
        }
        Some(Value::Object(members)) => {
            warn("Using deprecated service_access format. Please turn it into an array.");
            for (name, host) in members {
                let &Value::Bool(host) = host else {
                    return Err(Error::new(
                        "Services must be of form service_name (str) : is_host (bool)",
                    ));
                };
                list.push((name, host));
            }
        }
        Some(_) => return Err(Error::new("Service Access must be an array!")),
    }

    let mut out = Vec::new();
    for (name, host) in list {
        if !(1..=8).contains(&name.len()) {
            return Err(Error::new("Services must have name length 1 <= len <= 8!"));
        }
        out.push((name.len() - 1) as u8 | u8::from(host) << 7);
        out.extend_from_slice(name);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_out_every_part() {
        let json = br#"{"name":"test","program_id":"0x0100000000000001",
            "program_id_range_min":"0x0100000000000002","program_id_range_max":"0x0100000000000003",
            "main_thread_stack_size":"0x4000","main_thread_priority":49,"default_cpu_id":3,
            "address_space_type":3,"is_64_bit":true,"is_retail":true,"pool_partition":2,
            "filesystem_access":{"permissions":"0x8","content_owner_ids":["0x5"],
                "save_data_owner_ids":[{"accessibility":3,"id":"0x6"}]},
            "service_host":["a"],"service_access":["fsp-srv"],
            "kernel_capabilities":[{"type":"handle_table_size","value":1}]}"#;
        let npdm = build(json, &mut |_| {}).unwrap();
        let word = |at: usize| u32::from_le_bytes(npdm[at..at + 4].try_into().unwrap());
        let aci0 = 0x310;
        assert_eq!(&npdm[..4], b"META");
        assert_eq!(npdm[0x0C..0x10], [7, 0, 49, 3]);
        assert_eq!((word(0x1C), word(0x70), word(0x74)), (0x4000, 0x310, 0x94));
        assert_eq!((word(0x78), word(0x7C)), (0x80, 0x284));
        assert_eq!((word(aci0 + 0x24), word(aci0 + 0x28)), (0x38, 0x80));
        assert_eq!((word(aci0 + 0x2C), word(aci0 + 0x30)), (0x0A, 0x90));
        assert_eq!(&npdm[aci0 + 0x80..][..10], b"\x80a\x06fsp-srv");
        assert_eq!(word(aci0 + 0x90), 0x0001_7FFF);
        assert_eq!(npdm.len(), aci0 + 0x94);
    }
}
