// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/monitor/fs/FsProbe.java (getFSInfo, getTotal, adjustForHugeFilesystems)
//   server/src/main/java/org/elasticsearch/env/ESFileStore.java (getTotalSpace, getUsableSpace, getUnallocatedSpace,
//     type, toString)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The space of the file system that holds the node's data path, as the
// node stats' `fs` section and the cat APIs report it. Elasticsearch asks
// java.nio's FileStore, whose figures come from the operating system:
// the volume's size, its free space, and the free space this process may
// use (quotas and reserved blocks taken off). The same calls are made here
// without the JVM in between. The file store also names itself and its
// file system's type: on Windows the volume's label and root (`DATA (D:)`)
// and its file system (`NTFS`); on Linux the mount point and device
// (`/ (/dev/sda1)`) and the type of the mount entry holding the path.

use std::path::Path;

/// FsInfo.Path: the space figures of one data path, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FsPath {
    /// FileStore.getTotalSpace
    pub total: i64,
    /// FileStore.getUnallocatedSpace
    pub free: i64,
    /// FileStore.getUsableSpace
    pub available: i64,
}

/// FsProbe.adjustForHugeFilesystems and ESFileStore: a figure that
/// overflows a signed long (JDK-8162520) is Long.MAX_VALUE.
fn adjust_for_huge_filesystems(bytes: u64) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

/// FsProbe.getFSInfo over the file system of `path`; None when the
/// operating system cannot tell (the path is gone).
pub fn fs_info(path: &Path) -> Option<FsPath> {
    let (total, free, available) = space(path)?;
    Some(FsPath {
        total: adjust_for_huge_filesystems(total),
        free: adjust_for_huge_filesystems(free),
        available: adjust_for_huge_filesystems(available),
    })
}

/// (total, unallocated, usable) of the volume: GetDiskFreeSpaceExW's total
/// bytes, total free bytes and free bytes available to the caller.
#[cfg(windows)]
fn space(path: &Path) -> Option<(u64, u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_bytes_available_to_caller: *mut u64,
            total_number_of_bytes: *mut u64,
            total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let (mut available, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: a NUL-terminated wide path and three out-parameters
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut available, &mut total, &mut free) };
    (ok != 0).then_some((total, free, available))
}

/// (total, unallocated, usable) of the file system: statvfs's blocks, free
/// blocks and blocks free to unprivileged users, in fragment-size units.
#[cfg(unix)]
fn space(path: &Path) -> Option<(u64, u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs fills the zeroed structure it is given
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)]
    let fragment = stat.f_frsize as u64;
    #[allow(clippy::unnecessary_cast)]
    let blocks = |n: libc::fsblkcnt_t| (n as u64).saturating_mul(fragment);
    Some((blocks(stat.f_blocks), blocks(stat.f_bfree), blocks(stat.f_bavail)))
}

#[cfg(not(any(windows, unix)))]
fn space(_path: &Path) -> Option<(u64, u64, u64)> {
    None
}

/// FileStore.toString and FileStore.type of the file store holding a
/// path (FsInfo.Path's mount and type); None for what the operating
/// system cannot tell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileStoreNames {
    pub mount: Option<String>,
    pub fs_type: Option<String>,
}

pub fn file_store_names(path: &Path) -> FileStoreNames {
    match store_names(path) {
        Some((mount, fs_type)) => FileStoreNames { mount: Some(mount), fs_type: Some(fs_type) },
        None => FileStoreNames::default(),
    }
}

/// The Windows file store's description: its volume's label, then its
/// root without the trailing separator in parentheses.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_store_name(label: &str, root: &str) -> String {
    let root = root.strip_suffix('\\').unwrap_or(root);
    if label.is_empty() {
        format!("({root})")
    } else {
        format!("{label} ({root})")
    }
}

#[cfg(windows)]
fn store_names(path: &Path) -> Option<(String, String)> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetVolumePathNameW(file_name: *const u16, volume_path_name: *mut u16, buffer_length: u32) -> i32;
        fn GetVolumeInformationW(
            root_path_name: *const u16,
            volume_name: *mut u16,
            volume_name_size: u32,
            volume_serial_number: *mut u32,
            maximum_component_length: *mut u32,
            file_system_flags: *mut u32,
            file_system_name: *mut u16,
            file_system_name_size: u32,
        ) -> i32;
    }
    fn text(buffer: &[u16]) -> String {
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..end])
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut root = [0u16; 1024];
    // SAFETY: a NUL-terminated wide path and a buffer of the length given
    if unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
        return None;
    }
    let (mut label, mut fs_name) = ([0u16; 261], [0u16; 261]);
    let (mut serial, mut max_component, mut flags) = (0u32, 0u32, 0u32);
    // SAFETY: the NUL-terminated root, buffers of the lengths given and
    // three out-parameters
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            &mut serial,
            &mut max_component,
            &mut flags,
            fs_name.as_mut_ptr(),
            fs_name.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    Some((windows_store_name(&text(&label), &text(&root)), text(&fs_name)))
}

/// A field of /proc/self/mounts, its octal escapes (`\040` for a space)
/// decoded.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn unescape_mount_field(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'\\' && i + 4 <= bytes.len())
            .then(|| bytes[i + 1..i + 4].iter().try_fold(0u32, |v, b| (b'0'..=b'7').contains(b).then(|| v * 8 + u32::from(b - b'0'))))
            .flatten()
            .and_then(|v| u8::try_from(v).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                i += 4;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The mount entry holding `path` (absolute, links resolved): the one
/// whose mount point is the path's longest leading directory, the last
/// listed winning (it is mounted over the earlier ones). Returns (mount
/// point, device, type).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn find_mount(mounts: &str, path: &str) -> Option<(String, String, String)> {
    let mut best: Option<(String, String, String)> = None;
    for line in mounts.lines() {
        let mut fields = line.split_whitespace();
        let (Some(device), Some(dir), Some(fs_type)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        let dir = unescape_mount_field(dir);
        let holds = dir == "/" || path == dir || path.strip_prefix(dir.as_str()).is_some_and(|rest| rest.starts_with('/'));
        if holds && best.as_ref().is_none_or(|(b, _, _)| dir.len() >= b.len()) {
            best = Some((dir, unescape_mount_field(device), fs_type.to_string()));
        }
    }
    best
}

#[cfg(target_os = "linux")]
fn store_names(path: &Path) -> Option<(String, String)> {
    let canonical = std::fs::canonicalize(path).ok()?;
    let mounts = std::fs::read_to_string("/proc/self/mounts").ok()?;
    let (dir, device, fs_type) = find_mount(&mounts, canonical.to_str()?)?;
    Some((format!("{dir} ({device})"), fs_type))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn store_names(_path: &Path) -> Option<(String, String)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huge_figures_saturate() {
        assert_eq!(adjust_for_huge_filesystems(u64::MAX), i64::MAX);
        assert_eq!(adjust_for_huge_filesystems(42), 42);
    }

    #[test]
    fn stores_name_themselves() {
        assert_eq!(windows_store_name("990PRO", "G:\\"), "990PRO (G:)");
        assert_eq!(windows_store_name("", "C:\\"), "(C:)");
        let mounts = concat!(
            "/dev/sda1 / ext4 rw 0 0\n",
            "proc /proc proc rw 0 0\n",
            "/dev/sdb1 /var/lib ext4 rw 0 0\n",
            "/dev/sdc1 /var/lib/my\\040data xfs rw 0 0\n",
            "tmpfs /var/lib tmpfs rw 0 0\n",
        );
        let mount = |p: &str| find_mount(mounts, p).map(|(d, dev, t)| format!("{d} ({dev}) {t}"));
        assert_eq!(mount("/home/es").as_deref(), Some("/ (/dev/sda1) ext4"));
        assert_eq!(mount("/var/lib/es").as_deref(), Some("/var/lib (tmpfs) tmpfs"));
        assert_eq!(mount("/var/library").as_deref(), Some("/ (/dev/sda1) ext4"));
        assert_eq!(mount("/var/lib/my data/nodes").as_deref(), Some("/var/lib/my data (/dev/sdc1) xfs"));
        let names = file_store_names(Path::new("."));
        if cfg!(any(windows, target_os = "linux")) {
            assert!(names.mount.is_some() && names.fs_type.is_some());
        }
    }

    #[test]
    fn the_working_directory_has_space() {
        let fs = fs_info(Path::new(".")).expect("the working directory's file system");
        assert!(fs.total > 0);
        assert!(fs.free <= fs.total && fs.available <= fs.total);
    }
}
