//! Bounded bitmap imports stored in the native profile.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use crate::{
    document::Failure,
    images::{self, Pixels},
    settings,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Background {
    pub asset: Option<String>,
    pub opacity: u8,
    pub global: bool,
}

impl Default for Background {
    fn default() -> Self {
        Self {
            asset: None,
            opacity: 35,
            global: false,
        }
    }
}

#[derive(Clone, Default)]
pub enum Edit {
    #[default]
    Keep,
    Import(PathBuf),
    Clear,
}

pub enum Update {
    Keep,
    Replace(Option<Pixels>),
}

// The settings sample and Direct2D page must use the same readability cap.
pub fn strength(opacity: u8) -> f32 {
    f32::from(opacity) * 0.0036
}

pub fn valid_asset(name: &str) -> bool {
    name.strip_prefix("background-")
        .and_then(|tail| tail.strip_suffix(".asset"))
        .is_some_and(|id| {
            (6..=24).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

pub fn read(root: &Path, name: &str) -> Result<Pixels, Failure> {
    let path = safe_path(root, name)?;
    images::background(&path).map(|(_, image)| image)
}

fn safe_path(root: &Path, name: &str) -> Result<PathBuf, Failure> {
    if !valid_asset(name) {
        return Err(Failure::at(
            "background_asset",
            io::ErrorKind::InvalidData.into(),
        ));
    }
    let path = root.join(name);
    settings::safe_entry(&path).map_err(|error| Failure::at("background_asset", error))?;
    Ok(path)
}

pub fn remove(root: &Path, name: &str) -> Result<(), Failure> {
    match fs::remove_file(safe_path(root, name)?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Failure::at("background_cleanup", error)),
    }
}

pub struct Staged {
    path: PathBuf,
    committed: bool,
}

impl Staged {
    pub fn name(&self) -> &str {
        self.path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("generated asset name is ASCII")
    }

    pub fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub fn stage(
    root: &Path,
    source: &Path,
    mark: &impl Fn(&'static str),
) -> Result<(Staged, Pixels), Failure> {
    mark("background_decode");
    let (bytes, image) = images::background(source)?;
    mark("background_write");
    let mut file = tempfile::Builder::new()
        .prefix("background-")
        .suffix(".asset")
        .tempfile_in(root)
        .map_err(|error| Failure::at("background_write", error))?;
    file.write_all(&bytes)
        .and_then(|()| file.as_file().sync_all())
        .map_err(|error| Failure::at("background_write", error))?;
    let (file, path) = file
        .keep()
        .map_err(|error| Failure::at("background_write", error.error))?;
    drop(file);
    Ok((
        Staged {
            path,
            committed: false,
        },
        image,
    ))
}
