//! App-local font assets tested by the native font selectors.

use std::{cell::RefCell, collections::HashMap, fs::File, io::Read, path::PathBuf};

use windows::{
    Win32::{
        Foundation::{E_FAIL, HANDLE},
        Graphics::{
            DirectWrite::*,
            Gdi::{AddFontMemResourceEx, RemoveFontMemResourceEx},
        },
    },
    core::{BOOL, Error, Interface, PCWSTR, Result},
};

struct RegisteredFont(HANDLE);

impl Drop for RegisteredFont {
    fn drop(&mut self) {
        let _ = unsafe { RemoveFontMemResourceEx(self.0) };
    }
}

pub struct Bundled {
    pub id: &'static str,
    pub label: &'static str,
    pub family: &'static str,
    relative: &'static str,
}

pub const BUNDLED: [Bundled; 5] = [
    Bundled {
        id: "wimd:lxgw-wenkai",
        label: "霞鹜文楷",
        family: "LXGW WenKai",
        relative: "lxgw-wenkai/LXGWWenKai-Regular.ttf",
    },
    Bundled {
        id: "wimd:lxgw-wenkai-mono",
        label: "霞鹜文楷等宽",
        family: "LXGW WenKai Mono",
        relative: "lxgw-wenkai-mono/LXGWWenKaiMono-Regular.ttf",
    },
    Bundled {
        id: "wimd:lxgw-marker-gothic",
        label: "霞鹜漫黑",
        family: "LXGW Marker Gothic",
        relative: "lxgw-marker-gothic/LXGWMarkerGothic-Regular.ttf",
    },
    Bundled {
        id: "wimd:jetbrains-mono",
        label: "JetBrains Mono",
        family: "JetBrains Mono",
        relative: "jetbrains-mono/JetBrainsMono-Regular.ttf",
    },
    Bundled {
        id: "wimd:fira-code",
        label: "Fira Code",
        family: "Fira Code",
        relative: "fira-code/FiraCode-Regular.ttf",
    },
];

pub fn bundled(id: &str) -> Option<&'static Bundled> {
    BUNDLED.iter().find(|font| font.id == id)
}

impl Bundled {
    fn file(&self) -> Result<PathBuf> {
        let mut path = std::env::current_exe().map_err(Error::from)?;
        path.set_file_name("fonts");
        Ok(path.join(self.relative))
    }

    pub fn register_editor(&self) -> Result<()> {
        thread_local! { static REGISTERED: RefCell<HashMap<&'static str, RegisteredFont>> = RefCell::new(HashMap::new()); }
        REGISTERED.with_borrow_mut(|registered| {
            if let std::collections::hash_map::Entry::Vacant(entry) = registered.entry(self.id) {
                const MAX_SIZE: u64 = 32 * 1024 * 1024;
                let mut bytes = Vec::new();
                File::open(self.file()?)
                    .map_err(Error::from)?
                    .take(MAX_SIZE + 1)
                    .read_to_end(&mut bytes)
                    .map_err(Error::from)?;
                if bytes.is_empty() || bytes.len() as u64 > MAX_SIZE {
                    return Err(Error::from(std::io::Error::from(
                        std::io::ErrorKind::InvalidData,
                    )));
                }
                // GDI copies this buffer and exposes the family only in this process.
                let mut count = 0_u32;
                let handle = unsafe {
                    AddFontMemResourceEx(
                        bytes.as_ptr().cast(),
                        bytes.len() as u32,
                        None,
                        &raw mut count,
                    )
                };
                if handle.is_invalid() {
                    return Err(Error::from_hresult(E_FAIL));
                }
                entry.insert(RegisteredFont(handle));
            }
            Ok(())
        })
    }

    pub fn collection(&self, factory: &IDWriteFactory) -> Result<IDWriteFontCollection> {
        let path = crate::wide(self.file()?.as_os_str());
        let family = crate::wide(std::ffi::OsStr::new(self.family));
        let factory = factory.cast::<IDWriteFactory5>()?;
        unsafe {
            let file = factory.CreateFontFileReference(PCWSTR(path.as_ptr()), None)?;
            let builder = IDWriteFactory5::CreateFontSetBuilder(&factory)?;
            builder.AddFontFile(&file)?;
            let set = builder.CreateFontSet()?;
            let collection = factory.CreateFontCollectionFromFontSet(&set)?;
            let mut index = 0;
            let mut found = BOOL::default();
            collection.FindFamilyName(PCWSTR(family.as_ptr()), &mut index, &mut found)?;
            if !found.as_bool() {
                return Err(Error::from_hresult(windows::core::HRESULT(
                    0x8007_000d_u32 as i32,
                )));
            }
            collection.cast()
        }
    }
}
