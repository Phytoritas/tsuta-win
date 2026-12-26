//! Access the local Storage Management provider from its own COM apartment.
use crate::{
    admin::{Result, msg},
    frame::tr,
};
use windows::{
    Win32::System::{
        Com::*,
        Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
        Variant::{VARIANT, VT_BOOL, VT_EMPTY, VT_NULL},
        Wmi::*,
    },
    core::{BSTR, HSTRING},
};

pub fn incomplete() -> String {
    tr("저장소 정보를 확인할 수 없어요. 새로 고침해 주세요", "Storage information is incomplete. Refresh the view.").into()
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

pub struct Provider {
    server: IWbemServices,
    _apartment: Apartment,
}

pub struct Query<'a> {
    rows: IEnumWbemClassObject,
    _provider: &'a Provider,
}

impl Query<'_> {
    pub fn collect(self) -> Result<Vec<Object>> {
        let mut result = Vec::new();
        let mut block: [Option<IWbemClassObject>; 16] = std::array::from_fn(|_| None);
        loop {
            let mut count = 0;
            let status = unsafe { self.rows.Next(WBEM_INFINITE, &mut block, &mut count) };
            status.ok().map_err(msg)?;
            for entry in &mut block[..count as usize] {
                result.push(Object(entry.take().ok_or_else(incomplete)?));
            }
            if status.0 == WBEM_S_FALSE.0 || count == 0 {
                break;
            }
        }
        Ok(result)
    }
}

pub struct Object(IWbemClassObject);

impl Object {
    fn property(&self, key: &str) -> Option<VARIANT> {
        let mut v = VARIANT::default();
        unsafe { self.0.Get(&HSTRING::from(key), 0, &mut v, None, None) }.ok()?;
        (!matches!(v.vt(), VT_EMPTY | VT_NULL)).then_some(v)
    }

    pub fn string(&self, key: &str) -> String {
        self.property(key).and_then(|v| BSTR::try_from(&v).ok()).and_then(|s| String::from_utf16(&s).ok()).unwrap_or_default()
    }

    pub fn number(&self, key: &str) -> Option<u32> {
        u32::try_from(&self.property(key)?).ok()
    }

    pub fn size(&self, key: &str) -> Option<u64> {
        // CIM_UINT64 travels as a decimal BSTR, not a floating-point number.
        self.string(key).parse().ok()
    }

    pub fn flag(&self, key: &str) -> Option<bool> {
        let value = self.property(key)?;
        if value.vt() != VT_BOOL {
            return None;
        }
        bool::try_from(&value).ok()
    }
}

impl Provider {
    pub fn open() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().map_err(msg)?;
            let apartment = Apartment;
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).map_err(msg)?;
            let none = BSTR::new();
            let server = locator
                .ConnectServer(
                    &BSTR::from(r"ROOT\Microsoft\Windows\Storage"),
                    &none,
                    &none,
                    &none,
                    WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                    &none,
                    None,
                )
                .map_err(msg)?;
            CoSetProxyBlanket(
                &server,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
            .map_err(msg)?;
            Ok(Self { server, _apartment: apartment })
        }
    }

    pub fn query(&self, class: &str, columns: &str) -> Result<Query<'_>> {
        let query = BSTR::from(format!("SELECT {columns} FROM {class}"));
        let flags = WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY | WBEM_FLAG_ENSURE_LOCATABLE;
        let rows = unsafe { self.server.ExecQuery(&BSTR::from("WQL"), &query, flags, None) }.map_err(msg)?;
        Ok(Query { rows, _provider: self })
    }

    pub fn call(&self, class: &str, path: &str, method: &str, values: &[(&str, VARIANT)]) -> Result<()> {
        if path.is_empty() {
            return Err(incomplete());
        }
        let flags = WBEM_FLAG_RETURN_WBEM_COMPLETE;
        let mut result = None;
        unsafe {
            let mut ty = None;
            self.server.GetObject(&BSTR::from(class), flags, None, Some(&mut ty), None).map_err(msg)?;
            let mut signature = None;
            ty.ok_or_else(incomplete)?.GetMethod(&HSTRING::from(method), 0, &mut signature, std::ptr::null_mut()).map_err(msg)?;
            let input = signature.map(|ty| ty.SpawnInstance(0)).transpose().map_err(msg)?;
            for (key, value) in values {
                input.as_ref().ok_or_else(incomplete)?.Put(&HSTRING::from(*key), 0, value, 0).map_err(msg)?;
            }
            self.server
                .ExecMethod(&BSTR::from(path), &BSTR::from(method), flags, None, input.as_ref(), Some(&mut result), None)
                .map_err(msg)?;
        }
        let result = Object(result.ok_or_else(incomplete)?);
        match result.number("ReturnValue").ok_or_else(incomplete)? {
            0 => Ok(()),
            n => Err(format!("{} · {method} · {n}", tr("저장소 작업 실패", "Storage operation failed"))),
        }
    }
}
