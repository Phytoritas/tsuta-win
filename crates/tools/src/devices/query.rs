//! Retrieve the columns for every PnP node in one request. Only opening a
//! property sheet or applying a change needs the corresponding SetupAPI set.
use super::setup::{Device, class_name, decode, localized};
use crate::admin::{Result, msg};
use std::collections::HashMap;
use windows::{
    Win32::{
        Devices::{DeviceQuery::*, Properties::*},
        Foundation::DEVPROPKEY,
    },
    core::GUID,
};

struct Items(*mut DEV_OBJECT, usize);

impl Items {
    fn as_slice(&self) -> &[DEV_OBJECT] {
        // DevGetObjects lends the records and their properties until DevFreeObjects.
        unsafe { std::slice::from_raw_parts(self.0, self.1) }
    }
}

impl Drop for Items {
    fn drop(&mut self) {
        unsafe {
            DevFreeObjects(self.as_slice());
        }
    }
}

fn key(k: DEVPROPKEY) -> DEVPROPCOMPKEY {
    DEVPROPCOMPKEY { Key: k, Store: DEVPROP_STORE_SYSTEM, ..Default::default() }
}

fn bytes(property: &DEVPROPERTY, kind: DEVPROPTYPE) -> Option<&[u8]> {
    if property.Type != kind || property.Buffer.is_null() {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts(property.Buffer.cast(), property.BufferSize as usize) })
}

struct Node<'a> {
    id: String,
    properties: &'a [DEVPROPERTY],
}

impl Node<'_> {
    fn get(&self, key: DEVPROPKEY) -> Option<&DEVPROPERTY> {
        self.properties.iter().find(|property| property.CompKey.Key == key)
    }
}

// DevQueryFlagLocalize would read the same INF strings repeatedly, even for
// descriptions that are entirely hidden behind a device's friendly name.
fn translations<'a>(nodes: &[Node<'a>]) -> HashMap<&'a [u8], String> {
    let mut pending = HashMap::new();
    for node in nodes {
        for property in node.properties {
            let Some(raw) = bytes(property, DEVPROP_TYPE_STRING_INDIRECT) else { continue };
            let key = property.CompKey.Key;
            if key == DEVPKEY_Device_DeviceDesc && node.get(DEVPKEY_Device_FriendlyName).is_some() {
                continue;
            }
            pending.entry(raw).or_insert((node.id.as_str(), key));
        }
    }
    let jobs: Vec<_> = pending.into_iter().collect();
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    std::thread::scope(|scope| {
        let work: Vec<_> = jobs
            .chunks(jobs.len().div_ceil(workers).max(1))
            .map(|chunk| {
                scope.spawn(move || {
                    chunk.iter().filter_map(|&(raw, (id, key))| Some((raw, localized(id, &key)?))).collect::<Vec<_>>()
                })
            })
            .collect();
        work.into_iter().flat_map(|worker| worker.join().unwrap()).collect()
    })
}

pub fn devices(hidden: bool) -> Result<Vec<Device>> {
    read(hidden, DevQueryFlagNone)
}

#[cfg(test)]
pub(super) fn windows_localized() -> Result<Vec<Device>> {
    read(false, DevQueryFlagLocalize)
}

fn read(hidden: bool, flags: DEV_QUERY_FLAGS) -> Result<Vec<Device>> {
    let requested = [
        DEVPKEY_Device_ClassGuid,
        DEVPKEY_Device_Class,
        DEVPKEY_Device_FriendlyName,
        DEVPKEY_Device_DeviceDesc,
        DEVPKEY_Device_BusReportedDeviceDesc,
        DEVPKEY_Device_Manufacturer,
        DEVPKEY_Device_DriverVersion,
        DEVPKEY_Device_IsPresent,
        DEVPKEY_Device_ProblemCode,
    ]
    .map(key);
    let mut present = DEVPROP_TRUE;
    let connected = [DEVPROP_FILTER_EXPRESSION {
        Operator: DEVPROP_OPERATOR_EQUALS,
        Property: DEVPROPERTY {
            CompKey: key(DEVPKEY_Device_IsPresent),
            Type: DEVPROP_TYPE_BOOLEAN,
            BufferSize: size_of_val(&present) as u32,
            Buffer: (&raw mut present).cast(),
        },
    }];
    let filter = (!hidden).then_some(connected.as_slice());
    let mut count = 0;
    let mut pointer = std::ptr::null_mut();
    unsafe { DevGetObjects(DevObjectTypeDevice, flags.0 as u32, Some(&requested), filter, &mut count, &mut pointer) }
        .map_err(msg)?;
    if pointer.is_null() {
        return Ok(Vec::new());
    }
    let items = Items(pointer, count as usize);
    let mut nodes = Vec::with_capacity(items.1);
    for object in items.as_slice() {
        if object.pszObjectId.is_null() || object.pProperties.is_null() {
            continue;
        }
        let id = unsafe { object.pszObjectId.to_string() }.map_err(msg)?;
        let properties = unsafe { std::slice::from_raw_parts(object.pProperties, object.cPropertyCount as usize) };
        nodes.push(Node { id, properties });
    }
    let strings = translations(&nodes);
    let mut devices = Vec::with_capacity(nodes.len());
    let mut classes = HashMap::new();
    for node in nodes {
        let read = |key| node.get(key);
        let string = |name| {
            let property = read(name)?;
            let data = bytes(property, property.Type)?;
            if property.Type == DEVPROP_TYPE_STRING_INDIRECT {
                strings.get(data).cloned().or_else(|| localized(&node.id, &name))
            } else {
                decode(property.Type, data)
            }
        };
        let class_guid = read(DEVPKEY_Device_ClassGuid)
            .and_then(|p| bytes(p, DEVPROP_TYPE_GUID))
            .filter(|b| b.len() == size_of::<GUID>())
            .map(|bytes| unsafe { bytes.as_ptr().cast::<GUID>().read_unaligned() })
            .unwrap_or_default();
        let class = classes
            .entry(class_guid.to_u128())
            .or_insert_with(|| class_name(&class_guid, || string(DEVPKEY_Device_Class)))
            .clone();
        let name = string(DEVPKEY_Device_FriendlyName)
            .or_else(|| string(DEVPKEY_Device_DeviceDesc))
            .or_else(|| string(DEVPKEY_Device_BusReportedDeviceDesc))
            .unwrap_or_else(|| node.id.clone());
        let present = !hidden
            || read(DEVPKEY_Device_IsPresent).and_then(|p| bytes(p, DEVPROP_TYPE_BOOLEAN)).is_some_and(|b| b == [DEVPROP_TRUE.0]);
        let problem = present.then(|| {
            read(DEVPKEY_Device_ProblemCode)
                .and_then(|p| bytes(p, DEVPROP_TYPE_UINT32))
                .and_then(|b| b.try_into().ok())
                .map(u32::from_le_bytes)
                .unwrap_or_default()
        });
        devices.push(Device {
            name,
            class,
            problem,
            maker: string(DEVPKEY_Device_Manufacturer).unwrap_or_default(),
            version: string(DEVPKEY_Device_DriverVersion).unwrap_or_default(),
            id: node.id,
        });
    }
    Ok(devices)
}
