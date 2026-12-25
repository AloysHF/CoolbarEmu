//! Publish a complete guest installation without granting general host writes.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::VirtualFileSystem;
use crate::machine::packages::{flat_package_resources, HostResource, HostResourcePackage};

#[derive(Clone, Debug)]
pub(super) struct InstallExport {
    root: PathBuf,
    assets: HashMap<String, Asset>,
    // Keep the original guest spelling for case-sensitive hosts.
    names: HashMap<String, String>,
    pending_dir: Option<String>,
}

#[derive(Clone, Debug)]
struct Asset {
    size: usize,
    checksum: u32,
    without_footer: u32,
}

impl Asset {
    fn installed_bytes(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        let declared = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
        let payload = &bytes[4..];
        if declared != payload.len() || declared == 0 {
            return None;
        }
        // Some installers omit the block footer. Others read past the
        // last entry, so never persist the adjacent guest memory.
        let (len, checksum) = if declared >= self.size {
            (self.size, self.checksum)
        } else if declared + 4 == self.size {
            (declared, self.without_footer)
        } else {
            return None;
        };
        if crc32fast::hash(&payload[..len]) != checksum {
            return None;
        }
        let mut data = bytes[..4 + len].to_vec();
        data[..4].copy_from_slice(&(len as u32).to_le_bytes());
        Some(data)
    }
}

impl InstallExport {
    fn new(path: &Path, packages: &[HostResourcePackage]) -> Option<Self> {
        let mut assets = HashMap::new();
        // Some installers store flat blocks inside type-10 streams preceded
        // by a five-byte stream header and a single-package directory.
        for resource in packages.iter().flat_map(|p| &p.resources) {
            let bytes = &resource.data;
            if bytes.first() == Some(&10) && bytes.get(5..13) == Some(&[4, 0, 0, 0, 1, 0, 0, 0]) {
                if let Some((entries, _)) = flat_package_resources(bytes, 13) {
                    for entry in &entries {
                        add_asset(&mut assets, entry)?;
                    }
                }
            }
        }
        if assets.is_empty() {
            for resource in packages.iter().flat_map(|p| &p.resources) {
                add_asset(&mut assets, resource)?;
            }
        }
        if assets.len() < 2 {
            return None;
        }
        Some(Self {
            root: std::path::absolute(path).ok()?.parent()?.to_owned(),
            assets,
            names: HashMap::new(),
            pending_dir: None,
        })
    }

    pub(super) fn track(&mut self, original: &str, key: &str) {
        let path = original.replace('\\', "/");
        let path = path
            .strip_prefix("./")
            .unwrap_or(&path)
            .trim_start_matches('/');
        let Some((dir, name)) = path.split_once('/') else {
            return;
        };
        if original.starts_with(['/', '\\'])
            || !safe_name(dir)
            || dir.contains('.')
            || !safe_name(name)
        {
            return;
        }
        self.names.insert(key.to_owned(), name.to_owned());
        // Both supported layouts finish by committing an extensionless
        // installation record after closing the last resource.
        if !name.contains('.') && self.names.len() > self.assets.len() {
            self.pending_dir = Some(dir.to_owned());
        }
    }

    fn collect(&self, dir: &str, files: &HashMap<String, Vec<u8>>) -> Option<Vec<(&str, Vec<u8>)>> {
        let prefix = format!("{}/", dir.to_lowercase());
        let mut output = Vec::new();
        let mut found = HashSet::new();
        for (key, name) in &self.names {
            let Some(file) = key.strip_prefix(&prefix) else {
                continue;
            };
            let bytes = files.get(key).filter(|data| !data.is_empty())?;
            let data = match file.rsplit_once('.') {
                None if bytes.len() <= 4096 => bytes.clone(),
                Some((stem, "cbm" | "dsh")) => {
                    // Nested installers expand script streams into modules or data tables.
                    let source = format!("{stem}.xse");
                    self.assets.get(&source)?;
                    found.insert(source);
                    bytes.clone()
                }
                Some(_) if self.assets.contains_key(file) => {
                    found.insert(file.to_owned());
                    self.assets[file].installed_bytes(bytes)?
                }
                _ => continue,
            };
            output.push((name.as_str(), data));
        }
        (found.len() == self.assets.len() && output.len() > found.len()).then_some(output)
    }

    fn publish(&self, dir: &str, files: &HashMap<String, Vec<u8>>) -> io::Result<()> {
        let target = self.root.join(dir);
        if fs::symlink_metadata(&target).is_ok() {
            return Ok(());
        }
        let Some(output) = self.collect(dir, files) else {
            return Ok(());
        };
        let staging = self
            .root
            .join(format!(".coolbaremu-install-{}", std::process::id()));
        fs::create_dir(&staging)?;
        let result = (|| {
            for (name, data) in &output {
                fs::File::create_new(staging.join(name))?.write_all(data)?;
            }
            fs::rename(&staging, &target)
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&staging);
        } else {
            log::info!(
                "Exported {} installation files to {}",
                output.len(),
                target.display()
            );
        }
        result
    }
}

fn add_asset(assets: &mut HashMap<String, Asset>, resource: &HostResource) -> Option<()> {
    let key = resource.name.to_lowercase();
    let (_, ext) = key.rsplit_once('.')?;
    if !matches!(ext, "actor" | "gif" | "map" | "mid" | "png" | "sce" | "xse")
        || resource.data.is_empty()
        || assets.contains_key(&key)
    {
        return None;
    }
    let data = &resource.data;
    assets.insert(
        key,
        Asset {
            size: data.len(),
            checksum: crc32fast::hash(data),
            without_footer: crc32fast::hash(&data[..data.len().saturating_sub(4)]),
        },
    );
    Some(())
}

fn safe_name(name: &str) -> bool {
    if name.is_empty()
        || name.starts_with('.')
        || name.ends_with(['.', ' '])
        || name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    let base = name
        .split('.')
        .next()
        .unwrap()
        .trim_end()
        .to_ascii_uppercase();
    if let Some(number) = base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
    {
        return !(number.chars().count() == 1 && number.starts_with(|c: char| c.is_numeric()));
    }
    !matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    )
}

impl VirtualFileSystem {
    pub(crate) fn enable_export(&mut self, path: &Path, packages: &[HostResourcePackage]) {
        self.export = InstallExport::new(path, packages);
    }

    pub(crate) fn export_enabled(&self) -> bool {
        self.export.is_some()
    }

    pub(crate) fn finish_install(&mut self) {
        let Some(export) = self.export.as_mut() else {
            return;
        };
        let Some(dir) = export.pending_dir.take() else {
            return;
        };
        if self
            .handles
            .iter()
            .flatten()
            .any(|h| h.writable && export.names.contains_key(&h.path))
        {
            export.pending_dir = Some(dir);
            return;
        }
        if let Err(error) = export.publish(&dir, &self.files) {
            log::warn!("Could not export installation to {dir}: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installer(root: &Path) -> VirtualFileSystem {
        let mut vfs = VirtualFileSystem::default();
        let package = HostResourcePackage {
            name: "bundle".into(),
            resources: ["one.gif", "花园.map"]
                .map(|name| HostResource {
                    name: name.into(),
                    data: b"test".to_vec(),
                })
                .to_vec(),
        };
        vfs.enable_export(&root.join("game.CBE"), &[package]);
        vfs
    }

    fn write(vfs: &mut VirtualFileSystem, path: &str, data: &[u8]) {
        let handle = vfs.open(path, "wb", 0) as u32;
        assert_eq!(vfs.write(handle, data), Some(data.len()));
        assert_eq!(vfs.close(handle), 0);
    }

    #[test]
    fn publishes_only_a_complete_install_and_never_replaces_it() {
        let root = std::env::temp_dir().join(format!("coolbar-install-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut vfs = installer(&root);
        let dir = root.join("Assets");
        write(&mut vfs, "record.dat", b"save");
        write(&mut vfs, "Assets/save.sav", b"private");
        write(&mut vfs, r".\Assets\One.gif", b"\x04\0\0\0test");
        write(&mut vfs, "Assets/Version", b"pending");
        vfs.finish_install();
        assert!(!dir.exists());
        write(&mut vfs, "Assets/花园.map", b"\x04\0\0\0junk");
        write(&mut vfs, "Assets/Version", b"invalid");
        vfs.finish_install();
        assert!(!dir.exists());
        write(&mut vfs, "Assets/花园.map", b"\x08\0\0\0testtail");
        vfs.finish_install();
        assert!(!dir.exists());
        let handle = vfs.open("Assets/Version", "wb", 0) as u32;
        vfs.write(handle, b"ready");
        vfs.finish_install();
        assert!(!dir.exists());
        vfs.close(handle);
        vfs.finish_install();
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        assert_eq!(fs::read(dir.join("One.gif")).unwrap(), b"\x04\0\0\0test");
        assert_eq!(fs::read(dir.join("花园.map")).unwrap(), b"\x04\0\0\0test");
        write(&mut vfs, "Assets/Version", b"other");
        vfs.finish_install();
        assert_eq!(fs::read(dir.join("Version")).unwrap(), b"ready");

        let mut next = VirtualFileSystem::default();
        next.set_host_dir(Some(&root));
        assert!(next.directory_exists("./assets"));
        let handle = next.open("assets/version", "rb", 0) as u32;
        assert_eq!(next.read(handle, 5).unwrap(), b"ready");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_unsafe_install_paths_before_normalization() {
        let mut vfs = installer(Path::new("."));
        for path in [
            "../Assets/one.gif",
            "Assets/../Assets/one.gif",
            "Assets/a/b.gif",
            r"C:\Assets\one.gif",
            r"\\host\one.gif",
            "/Assets/one.gif",
            ".git/config",
            "Assets/NUL.gif",
            "Assets/COM1",
            "Assets/x:stream",
            "Assets./Version",
        ] {
            vfs.open(path, "wb", 0);
        }
        assert!(vfs.export.unwrap().names.is_empty());
    }
}
