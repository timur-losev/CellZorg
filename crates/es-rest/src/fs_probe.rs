// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/monitor/fs/FsProbe.java (getFSInfo, getTotal, adjustForHugeFilesystems)
//   server/src/main/java/org/elasticsearch/env/ESFileStore.java (getTotalSpace, getUsableSpace, getUnallocatedSpace)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The space of the file system that holds the node's data path, as the
// node stats' `fs` section and the cat APIs report it. Elasticsearch asks
// java.nio's FileStore, whose figures come from the operating system:
// the volume's size, its free space, and the free space this process may
// use (quotas and reserved blocks taken off). The same calls are made here
// without the JVM in between.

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huge_figures_saturate() {
        assert_eq!(adjust_for_huge_filesystems(u64::MAX), i64::MAX);
        assert_eq!(adjust_for_huge_filesystems(42), 42);
    }

    #[test]
    fn the_working_directory_has_space() {
        let fs = fs_info(Path::new(".")).expect("the working directory's file system");
        assert!(fs.total > 0);
        assert!(fs.free <= fs.total && fs.available <= fs.total);
    }
}
