use crate::{
    api::Item,
    engine::lock,
    shell::{Pidl, wide},
};
use std::{os::windows::ffi::OsStrExt, sync::Mutex};
use windows::{
    Win32::{Foundation::*, Storage::FileSystem::*, System::Com::*, UI::Shell::*},
    core::*,
};

#[implement(IFileSystemBindData)]
struct Attributes(Mutex<WIN32_FIND_DATAW>);

impl IFileSystemBindData_Impl for Attributes_Impl {
    fn GetFindData(&self, out: *mut WIN32_FIND_DATAW) -> Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { out.write(*lock(&self.0)) };
        Ok(())
    }
    fn SetFindData(&self, input: *const WIN32_FIND_DATAW) -> Result<()> {
        *lock(&self.0) = *unsafe { input.as_ref() }.ok_or(E_POINTER)?;
        Ok(())
    }
}

fn simple_ids(items: &[Item]) -> Result<Vec<Pidl>> {
    let ctx = unsafe { CreateBindCtx(0)? };
    let attributes: IFileSystemBindData = Attributes(Mutex::default()).into();
    unsafe {
        ctx.RegisterObjectParam(STR_FILE_SYS_BIND_DATA, &attributes)?;
    }
    items
        .iter()
        .map(|item| {
            use std::path::{Component, Prefix};
            if !item.path.is_absolute() || crate::native::safe_path(&item.path).is_err() {
                return Err(E_INVALIDARG.into());
            }
            let mut path = wide(&item.path);
            // The shell parser rejects verbatim prefixes, even in a bind context.
            if let Some(Component::Prefix(prefix)) = item.path.components().next() {
                match prefix.kind() {
                    Prefix::VerbatimDisk(_) => {
                        path.drain(..4);
                    }
                    Prefix::VerbatimUNC(..) => {
                        path.drain(2..8);
                    }
                    _ => {}
                }
            }
            let mut data = WIN32_FIND_DATAW {
                dwFileAttributes: if item.folder {
                    FILE_ATTRIBUTE_DIRECTORY.0
                } else {
                    FILE_ATTRIBUTE_NORMAL.0
                },
                ..Default::default()
            };
            if let Some(name) = item.path.file_name() {
                for (slot, ch) in data.cFileName[..259].iter_mut().zip(name.encode_wide()) {
                    *slot = ch;
                }
            }
            let mut id = Pidl(std::ptr::null_mut());
            unsafe {
                attributes.SetFindData(&data)?;
                SHParseDisplayName(PCWSTR(path.as_ptr()), &ctx, &mut id.0, 0, None)?;
            }
            Ok(id)
        })
        .collect()
}

pub(crate) fn object(items: &[Item]) -> Result<IDataObject> {
    if items.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    let ids = simple_ids(items)?;
    let raw = ids.iter().map(|p| p.0.cast_const()).collect::<Vec<_>>();
    // An explicit desktop parent makes the absolute IDs available as a shell ID list.
    let desktop = Common::ITEMIDLIST::default();
    let object: IDataObject = unsafe { SHCreateDataObject(Some(&desktop), Some(&raw), None)? };
    let bytes = drop_files(items.iter().map(|item| item.path.as_path()));
    crate::data::set_block(&object, windows::Win32::System::Ole::CF_HDROP.0, &bytes)?;
    Ok(object)
}

// Preserve original spellings for consumers that request CF_HDROP.
pub(crate) fn drop_files<'a>(paths: impl IntoIterator<Item = &'a std::path::Path>) -> Vec<u8> {
    let mut bytes = vec![0u8; size_of::<DROPFILES>()];
    unsafe {
        bytes
            .as_mut_ptr()
            .cast::<DROPFILES>()
            .write_unaligned(DROPFILES {
                pFiles: size_of::<DROPFILES>() as u32,
                fWide: true.into(),
                ..Default::default()
            });
    }
    for path in paths {
        bytes.extend(
            path.as_os_str()
                .encode_wide()
                .chain([0])
                .flat_map(u16::to_ne_bytes),
        );
    }
    bytes.extend([0, 0]);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{data, shell, tests::Temp};
    use std::{
        fs,
        path::{Path, PathBuf},
        time::Instant,
    };

    #[test]
    fn dead_share() {
        let _apt = shell::Apartment::enter().unwrap();
        let item = Item {
            path: PathBuf::from(r"\\10.255.255.1\none\x.txt"),
            folder: false,
        };
        let start = Instant::now();
        let obj = object(std::slice::from_ref(&item)).unwrap();
        eprintln!("dead object {:?}", start.elapsed());
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        let got = data::files(&obj).unwrap();
        eprintln!("dead HDROP {:?}", start.elapsed());
        assert_eq!(got.paths, [item.path]);
    }

    #[test]
    fn varied_paths() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let _apt = shell::Apartment::enter().unwrap();
        let items = [
            (PathBuf::from("C:\\한글\\문서.txt"), false),
            (PathBuf::from(r"C:\"), true),
            (PathBuf::from(r"Z:\folder\file"), false),
            (PathBuf::from(r"\\?\C:\folder\file"), false),
            (PathBuf::from(r"\\?\UNC\10.255.255.1\none\file.txt"), false),
            (
                PathBuf::from(r"C:\가").join(OsString::from_wide(&[0xd800, 0xac00, 0x41])),
                false,
            ),
            (
                PathBuf::from(r"C:\")
                    .join("a".repeat(200))
                    .join("b".repeat(90)),
                false,
            ),
        ]
        .map(|(path, folder)| Item { path, folder });
        for item in &items {
            let obj = object(std::slice::from_ref(item))
                .unwrap_or_else(|e| panic!("{:?} {e}", item.path));
            let got = data::files(&obj).unwrap();
            assert_eq!(got.paths, std::slice::from_ref(&item.path));
            data::check_hdrop(&obj, std::slice::from_ref(&item.path));
        }
    }

    #[test]
    fn shell_copy_uses_paths_not_link_targets() {
        use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
        let _apt = shell::Apartment::enter().unwrap();
        let temp = Temp::new();
        let src = temp.0.join("source");
        let into = temp.0.join("copy");
        fs::create_dir(&src).unwrap();
        fs::create_dir(&into).unwrap();
        let items = [
            ("file.txt", false),
            ("folder", true),
            ("archive.zip", false),
            ("shortcut.lnk", false),
        ]
        .map(|(name, folder)| Item {
            path: src.join(name),
            folder,
        });
        fs::write(&items[0].path, b"plain").unwrap();
        fs::create_dir(&items[1].path).unwrap();
        fs::write(items[1].path.join("nested"), b"nested").unwrap();
        let mut zip = [0; 22];
        zip[..4].copy_from_slice(b"PK\x05\x06");
        fs::write(&items[2].path, zip).unwrap();
        let target = temp.0.join("target.txt");
        fs::write(&target, b"do not follow").unwrap();
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(PCWSTR(wide(&target).as_ptr())).unwrap();
            link.cast::<IPersistFile>()
                .unwrap()
                .Save(PCWSTR(wide(&items[3].path).as_ptr()), true)
                .unwrap();
            let obj = object(&items).unwrap();
            let ids = RegisterClipboardFormatW(CFSTR_SHELLIDLIST);
            let fmt = FORMATETC {
                cfFormat: ids as u16,
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
                ..Default::default()
            };
            assert_eq!(obj.QueryGetData(&fmt), S_OK);
            let array: IShellItemArray = SHCreateShellItemArrayFromDataObject(&obj).unwrap();
            assert_eq!(array.GetCount().unwrap(), items.len() as u32);
            for (n, item) in items.iter().enumerate() {
                let shell = array.GetItemAt(n as u32).unwrap();
                let raw = shell.GetDisplayName(SIGDN_FILESYSPATH).unwrap();
                let path = PathBuf::from(raw.to_string().unwrap());
                CoTaskMemFree(Some(raw.0.cast()));
                assert_eq!(path, item.path);
            }
            let op: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER).unwrap();
            op.SetOperationFlags(FOF_NO_UI | FOF_NO_CONNECTED_ELEMENTS | FOFX_EARLYFAILURE)
                .unwrap();
            let folder: IShellItem =
                SHCreateItemFromParsingName(PCWSTR(wide(&into).as_ptr()), None).unwrap();
            op.CopyItems(&obj, &folder).unwrap();
            op.PerformOperations().unwrap();
            assert!(!op.GetAnyOperationsAborted().unwrap().as_bool());
        }
        for name in ["file.txt", "folder/nested", "archive.zip", "shortcut.lnk"] {
            assert_eq!(
                fs::read(src.join(name)).unwrap(),
                fs::read(into.join(name)).unwrap(),
                "{name}"
            );
        }
        assert_eq!(fs::read_dir(into).unwrap().count(), 4);
    }

    fn bench(items: &[Item], old: bool) {
        let paths = items.iter().map(|i| i.path.clone()).collect::<Vec<_>>();
        for _ in 0..3 {
            let start = Instant::now();
            let obj = if old {
                shell::data_object(&paths)
            } else {
                object(items)
            }
            .unwrap();
            let built = start.elapsed();
            let got = data::files(&obj).unwrap();
            eprintln!(
                "{} items old={old}: build {built:?}, with HDROP {:?}",
                items.len(),
                start.elapsed()
            );
            assert_eq!(got.paths.len(), paths.len());
            assert!(got.paths == paths);
        }
    }

    #[test]
    #[ignore = "Creates 5,000 local files and times both shell paths"]
    fn measure_selection() {
        let _apt = shell::Apartment::enter().unwrap();
        let temp = Temp::new();
        let items = (0..5000)
            .map(|n| {
                let path = temp.0.join(format!("file-{n:04}.txt"));
                fs::write(&path, b"hello").unwrap();
                Item {
                    path,
                    folder: false,
                }
            })
            .collect::<Vec<_>>();
        if std::env::var_os("TRELLIS_NEW_ONLY").is_none() {
            bench(&items, true);
        }
        bench(&items, false);
    }

    #[test]
    #[ignore = "Read-only enumeration of up to 2,000 names on S:"]
    fn measure_share() {
        let _apt = shell::Apartment::enter().unwrap();
        let mut items = Vec::new();
        let mut folders = vec![Path::new(r"S:\").to_owned()];
        while let Some(folder) = folders.pop() {
            let Ok(entries) = fs::read_dir(folder) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    folders.push(entry.path());
                } else if kind.is_file() {
                    items.push(Item {
                        path: entry.path(),
                        folder: false,
                    });
                }
                if items.len() == 2000 {
                    break;
                }
            }
            if items.len() == 2000 {
                break;
            }
        }
        bench(&items, false);
    }
}
