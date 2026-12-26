//! Retrieve the columns for every PnP node in one request. Only opening a
//! property sheet or applying a change needs the corresponding SetupAPI set.
use super::setup::{Device, class_name, decode};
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

pub fn devices(hidden: bool) -> Result<Vec<Device>> {
    #[cfg(test)]
    let start = std::time::Instant::now();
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
    unsafe {
        DevGetObjects(DevObjectTypeDevice, DevQueryFlagLocalize.0 as u32, Some(&requested), filter, &mut count, &mut pointer)
    }
    .map_err(msg)?;
    if pointer.is_null() {
        return Ok(Vec::new());
    }
    #[cfg(test)]
    println!("DevGetObjects={:?}", start.elapsed());
    let items = Items(pointer, count as usize);
    let mut devices = Vec::with_capacity(items.1);
    let mut classes = HashMap::new();
    for object in items.as_slice() {
        if object.pszObjectId.is_null() || object.pProperties.is_null() {
            continue;
        }
        let id = unsafe { object.pszObjectId.to_string() }.map_err(msg)?;
        let properties = unsafe { std::slice::from_raw_parts(object.pProperties, object.cPropertyCount as usize) };
        let read = |name| properties.iter().find(|p| p.CompKey.Key == name);
        let string = |name| decode(DEVPROP_TYPE_STRING, bytes(read(name)?, DEVPROP_TYPE_STRING)?);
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
            .unwrap_or_else(|| id.clone());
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
            id,
            name,
            class,
            problem,
            maker: string(DEVPKEY_Device_Manufacturer).unwrap_or_default(),
            version: string(DEVPKEY_Device_DriverVersion).unwrap_or_default(),
        });
    }
    Ok(devices)
}
