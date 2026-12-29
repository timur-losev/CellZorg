// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   monitor/os/OsProbe.java (osStats, getSystemCpuPercent, getSystemLoadAverage, getAvailableProcessors,
//     getTotalPhysicalMemorySize, getAdjustedTotalMemorySize, getFreePhysicalMemorySize,
//     getTotalSwapSpaceSize, getFreeSwapSpaceSize)
//   monitor/process/ProcessProbe.java (processStats, getOpenFileDescriptorCount, getMaxFileDescriptorCount,
//     getProcessCpuPercent, getProcessCpuTotalTime, getTotalVirtualMemorySize)
//   monitor/Probes.java (scaleToPercent)
//   monitor/os/OsService.java, monitor/process/ProcessService.java, common/util/SingleObjectCache.java
//     (stats refreshed at most once per monitor.*.refresh_interval, 1s)
//
// The operating system and process figures of the node stats API.
// Elasticsearch reads them off the JDK's OperatingSystemMXBean, which asks
// the operating system; the same calls are made here without the JVM:
// - Windows: GlobalMemoryStatusEx (physical memory; the commit limit and
//   what is left of it as swap), GetSystemTimes and GetProcessTimes (CPU
//   time; the load is the share used between two samples), the process's
//   private bytes as its committed virtual memory; there is no load
//   average and no file descriptor count (-1), as on a JDK.
// - Linux: the physical and available pages, sysinfo's swap, /proc/stat
//   (the load between two samples), /proc/loadavg, the process's CPU clock,
//   /proc/self/stat's virtual size, /proc/self/fd and RLIMIT_NOFILE.
//   Control-group statistics are not read (DIVERGENCES D-0034).
// - elsewhere: what Elasticsearch reports when the bean cannot tell (no
//   memory, -1 for loads, times and counts).
// The first CPU sample is taken when the node starts (`prime`).

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// monitor.os.refresh_interval and monitor.process.refresh_interval
/// defaults (SingleObjectCache: cached while no older than this)
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

/// OsStats
#[derive(Clone, Debug, PartialEq)]
pub struct OsStats {
    pub timestamp: i64,
    /// OsStats.Cpu
    pub cpu_percent: i16,
    pub load_average: Option<[f64; 3]>,
    pub available_processors: i32,
    /// OsStats.Mem
    pub mem_total: i64,
    pub mem_adjusted_total: i64,
    pub mem_free: i64,
    /// OsStats.Swap
    pub swap_total: i64,
    pub swap_free: i64,
}

/// ProcessStats
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessStats {
    pub timestamp: i64,
    pub open_file_descriptors: i64,
    pub max_file_descriptors: i64,
    /// ProcessStats.Cpu
    pub cpu_percent: i16,
    pub cpu_total_millis: i64,
    /// ProcessStats.Mem
    pub total_virtual: i64,
}

/// OsStats.calculatePercentage
pub fn calculate_percentage(used: i64, max: i64) -> i16 {
    if max <= 0 {
        0
    } else {
        // Math.round((100d * used) / max), narrowed to a short
        (((100.0 * used as f64) / max as f64 + 0.5).floor() as i64) as i16
    }
}

/// OsStats.Mem.getUsed and Swap.getUsed: total less free, nothing used
/// when the total is unknown.
pub fn used(total: i64, free: i64) -> i64 {
    if total == 0 {
        0
    } else {
        total - free
    }
}

/// Probes.scaleToPercent: a load in [0, 1] as a whole percentage
/// (truncated), -1 when unknown.
fn scale_to_percent(load: f64) -> i16 {
    if load < 0.0 {
        -1
    } else {
        (load * 100.0) as i16
    }
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Runtime.availableProcessors
fn available_processors() -> i32 {
    crate::thread_pool::available_processors()
}

/// The machine's last (busy, total) CPU ticks, and this process's last
/// CPU time with when it was read: the loads are measured from them.
static LAST_SYSTEM: Mutex<Option<(u64, u64)>> = Mutex::new(None);
static LAST_PROCESS: Mutex<Option<(u64, Instant)>> = Mutex::new(None);
static OS_CACHE: Mutex<Option<(Instant, OsStats)>> = Mutex::new(None);
static PROCESS_CACHE: Mutex<Option<(Instant, ProcessStats)>> = Mutex::new(None);

fn process_sample() -> Option<(u64, Instant)> {
    sys::process_cpu_nanos().map(|n| (n, Instant::now()))
}

/// The first CPU samples, which the first statistics are measured from.
pub fn prime() {
    let mut system = LAST_SYSTEM.lock().unwrap();
    if system.is_none() {
        *system = sys::system_ticks();
    }
    let mut process = LAST_PROCESS.lock().unwrap();
    if process.is_none() {
        *process = process_sample();
    }
}

/// The machine's CPU load since the last sample, which this one replaces.
fn system_cpu_load() -> f64 {
    let now = sys::system_ticks();
    let previous = std::mem::replace(&mut *LAST_SYSTEM.lock().unwrap(), now);
    system_load(previous, now)
}

/// This process's CPU load since the last sample, which this one replaces.
fn process_cpu_load() -> f64 {
    let now = process_sample();
    let previous = std::mem::replace(&mut *LAST_PROCESS.lock().unwrap(), now);
    process_load(previous, now, available_processors())
}

/// The share of the machine's CPU time spent busy between two samples.
fn system_load(previous: Option<(u64, u64)>, now: Option<(u64, u64)>) -> f64 {
    match (previous, now) {
        (Some((busy0, total0)), Some((busy1, total1))) if total1 > total0 => {
            (busy1.saturating_sub(busy0) as f64 / (total1 - total0) as f64).clamp(0.0, 1.0)
        }
        _ => -1.0,
    }
}

/// The share of all processors' time this process used between two samples.
fn process_load(previous: Option<(u64, Instant)>, now: Option<(u64, Instant)>, processors: i32) -> f64 {
    match (previous, now) {
        (Some((cpu0, at0)), Some((cpu1, at1))) => {
            let wall = at1.saturating_duration_since(at0).as_nanos() as f64 * f64::from(processors.max(1));
            if wall > 0.0 {
                (cpu1.saturating_sub(cpu0) as f64 / wall).clamp(0.0, 1.0)
            } else {
                -1.0
            }
        }
        _ => -1.0,
    }
}

/// SingleObjectCache.getOrRefresh
fn cached<T: Clone>(cell: &Mutex<Option<(Instant, T)>>, probe: impl FnOnce() -> T) -> T {
    let mut guard = cell.lock().unwrap();
    if let Some((at, value)) = guard.as_ref() {
        if at.elapsed() <= REFRESH_INTERVAL {
            return value.clone();
        }
    }
    let value = probe();
    *guard = Some((Instant::now(), value.clone()));
    value
}

/// OsService.stats: OsProbe.osStats, refreshed at most once a second.
pub fn os_stats() -> OsStats {
    cached(&OS_CACHE, || {
        let system_load = system_cpu_load();
        let memory = sys::memory();
        OsStats {
            timestamp: now_millis(),
            cpu_percent: scale_to_percent(system_load),
            load_average: sys::load_average(),
            available_processors: available_processors(),
            mem_total: memory.total,
            // es.total_memory_bytes overrides it; no such override here
            mem_adjusted_total: memory.total,
            mem_free: memory.free,
            swap_total: memory.swap_total,
            swap_free: memory.swap_free,
        }
    })
}

/// ProcessService.stats: ProcessProbe.processStats, refreshed at most
/// once a second.
pub fn process_stats() -> ProcessStats {
    cached(&PROCESS_CACHE, || {
        let process_load = process_cpu_load();
        ProcessStats {
            timestamp: now_millis(),
            open_file_descriptors: sys::open_file_descriptors(),
            max_file_descriptors: sys::max_file_descriptors(),
            cpu_percent: scale_to_percent(process_load),
            // the CPU time in nanoseconds, to milliseconds
            cpu_total_millis: sys::process_cpu_nanos().map_or(-1, |n| (n / 1_000_000) as i64),
            total_virtual: sys::committed_virtual_memory(),
        }
    })
}

/// When this process started (the operating system's record of it; the
/// first time asked when it keeps none), in milliseconds since the epoch.
pub fn process_start_millis() -> i64 {
    static START: OnceLock<i64> = OnceLock::new();
    *START.get_or_init(|| sys::process_start_millis().unwrap_or_else(now_millis))
}

/// What the node reports in place of a JVM's runtime figures: this
/// process's resident memory and its threads, now and at most so far
/// (the most seen by any sample).
#[derive(Debug, Clone, Copy)]
pub struct RuntimeStats {
    pub timestamp: i64,
    pub uptime_millis: i64,
    pub resident_memory: i64,
    pub threads: i32,
    pub peak_threads: i32,
}

pub fn runtime_stats() -> RuntimeStats {
    static PEAK: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
    let threads = sys::thread_count().unwrap_or(-1);
    let peak = PEAK.fetch_max(threads, std::sync::atomic::Ordering::Relaxed).max(threads);
    let timestamp = now_millis();
    RuntimeStats {
        timestamp,
        uptime_millis: (timestamp - process_start_millis()).max(0),
        resident_memory: sys::resident_memory(),
        threads,
        peak_threads: peak,
    }
}

/// The memory figures, in bytes (0 when unknown, as OsProbe reports a
/// figure the bean does not give).
struct Memory {
    total: i64,
    free: i64,
    swap_total: i64,
    swap_free: i64,
}

/// /proc/stat's first line: the machine's (busy, total) ticks, iowait
/// counted as idle.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_stat(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let ticks: Vec<u64> = line.split_whitespace().skip(1).take(8).map(|t| t.parse().ok()).collect::<Option<_>>()?;
    if ticks.len() < 4 {
        return None;
    }
    let total: u64 = ticks.iter().sum();
    // idle and iowait
    let idle = ticks[3] + ticks.get(4).copied().unwrap_or(0);
    Some((total - idle, total))
}

/// /proc/loadavg: the 1, 5 and 15 minute load averages.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_loadavg(text: &str) -> Option<[f64; 3]> {
    let mut fields = text.split_whitespace();
    let mut load = [0.0; 3];
    for slot in &mut load {
        *slot = fields.next()?.parse().ok()?;
    }
    Some(load)
}

/// /proc/self/stat's vsize (field 23), counted after the command name,
/// which may hold spaces.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_vsize(stat: &str) -> Option<i64> {
    let after_comm = &stat[stat.rfind(')')? + 1..];
    // the fields after the name start at field 3 (state)
    after_comm.split_whitespace().nth(23 - 3)?.parse().ok()
}

#[cfg(windows)]
mod sys {
    use super::Memory;

    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    impl FileTime {
        fn ticks(&self) -> u64 {
            (u64::from(self.high) << 32) | u64::from(self.low)
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCountersEx {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn GetCurrentProcess() -> isize;
        fn GetProcessTimes(
            process: isize,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut ProcessMemoryCountersEx, cb: u32) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> isize;
        fn Thread32First(snapshot: isize, entry: *mut ThreadEntry32) -> i32;
        fn Thread32Next(snapshot: isize, entry: *mut ThreadEntry32) -> i32;
        fn CloseHandle(handle: isize) -> i32;
        fn GetCurrentProcessId() -> u32;
    }

    #[repr(C)]
    #[derive(Default)]
    struct ThreadEntry32 {
        size: u32,
        usage: u32,
        thread_id: u32,
        owner_process_id: u32,
        base_priority: i32,
        delta_priority: i32,
        flags: u32,
    }

    /// TH32CS_SNAPTHREAD
    const SNAP_THREAD: u32 = 0x4;
    const INVALID_HANDLE: isize = -1;
    /// the FILETIME of the Unix epoch, in 100ns ticks since 1601
    const EPOCH_TICKS: u64 = 116_444_736_000_000_000;

    fn memory_counters() -> Option<ProcessMemoryCountersEx> {
        let mut counters =
            ProcessMemoryCountersEx { cb: std::mem::size_of::<ProcessMemoryCountersEx>() as u32, ..Default::default() };
        // SAFETY: the structure carries its size, as the call requires
        if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) } == 0 {
            return None;
        }
        Some(counters)
    }

    pub(super) fn resident_memory() -> i64 {
        memory_counters().map_or(-1, |c| i64::try_from(c.working_set_size).unwrap_or(i64::MAX))
    }

    pub(super) fn process_start_millis() -> Option<i64> {
        let (mut creation, mut exit, mut kernel, mut user) =
            (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
        // SAFETY: the pseudo-handle of this process and four out-parameters
        if unsafe { GetProcessTimes(GetCurrentProcess(), &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
            return None;
        }
        Some((creation.ticks().checked_sub(EPOCH_TICKS)? / 10_000) as i64)
    }

    /// The threads of this process, from a snapshot of the system's threads
    pub(super) fn thread_count() -> Option<i32> {
        // SAFETY: a snapshot handle, walked with a sized entry and closed
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(SNAP_THREAD, 0);
            if snapshot == INVALID_HANDLE {
                return None;
            }
            let pid = GetCurrentProcessId();
            let mut entry = ThreadEntry32 { size: std::mem::size_of::<ThreadEntry32>() as u32, ..Default::default() };
            let mut count = 0;
            let mut more = Thread32First(snapshot, &mut entry) != 0;
            while more {
                if entry.owner_process_id == pid {
                    count += 1;
                }
                entry.size = std::mem::size_of::<ThreadEntry32>() as u32;
                more = Thread32Next(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
            Some(count)
        }
    }

    fn clamp(v: u64) -> i64 {
        i64::try_from(v).unwrap_or(i64::MAX)
    }

    pub(super) fn memory() -> Memory {
        let mut status = MemoryStatusEx { length: std::mem::size_of::<MemoryStatusEx>() as u32, ..Default::default() };
        // SAFETY: the structure carries its size, as the call requires
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return Memory { total: 0, free: 0, swap_total: 0, swap_free: 0 };
        }
        Memory {
            total: clamp(status.total_phys),
            free: clamp(status.avail_phys),
            swap_total: clamp(status.total_page_file),
            swap_free: clamp(status.avail_page_file),
        }
    }

    /// (busy, total) in 100ns ticks: the kernel time includes the idle time.
    pub(super) fn system_ticks() -> Option<(u64, u64)> {
        let (mut idle, mut kernel, mut user) = (FileTime::default(), FileTime::default(), FileTime::default());
        // SAFETY: three out-parameters
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let total = kernel.ticks() + user.ticks();
        Some((total.saturating_sub(idle.ticks()), total))
    }

    pub(super) fn process_cpu_nanos() -> Option<u64> {
        let (mut creation, mut exit, mut kernel, mut user) =
            (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
        // SAFETY: the pseudo-handle of this process and four out-parameters
        if unsafe { GetProcessTimes(GetCurrentProcess(), &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
            return None;
        }
        Some((kernel.ticks() + user.ticks()) * 100)
    }

    pub(super) fn committed_virtual_memory() -> i64 {
        memory_counters().map_or(-1, |c| i64::try_from(c.private_usage).unwrap_or(i64::MAX))
    }

    pub(super) fn load_average() -> Option<[f64; 3]> {
        None
    }

    pub(super) fn open_file_descriptors() -> i64 {
        -1
    }

    pub(super) fn max_file_descriptors() -> i64 {
        -1
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use super::Memory;

    pub(super) fn memory() -> Memory {
        // SAFETY: sysconf and sysinfo only read the system's figures
        let (pages, available, page_size) =
            unsafe { (libc::sysconf(libc::_SC_PHYS_PAGES), libc::sysconf(libc::_SC_AVPHYS_PAGES), libc::sysconf(libc::_SC_PAGESIZE)) };
        let bytes = |n: libc::c_long| if n < 0 || page_size < 0 { 0 } else { (n as i64).saturating_mul(page_size as i64) };
        let mut info: libc::sysinfo = unsafe { std::mem::zeroed() };
        let (swap_total, swap_free) = if unsafe { libc::sysinfo(&mut info) } == 0 {
            let unit = info.mem_unit as i64;
            ((info.totalswap as i64).saturating_mul(unit), (info.freeswap as i64).saturating_mul(unit))
        } else {
            (0, 0)
        };
        Memory { total: bytes(pages), free: bytes(available), swap_total, swap_free }
    }

    pub(super) fn system_ticks() -> Option<(u64, u64)> {
        super::parse_proc_stat(&std::fs::read_to_string("/proc/stat").ok()?)
    }

    pub(super) fn process_cpu_nanos() -> Option<u64> {
        let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
        // SAFETY: one out-parameter
        if unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) } != 0 {
            return None;
        }
        Some((ts.tv_sec as u64).saturating_mul(1_000_000_000).saturating_add(ts.tv_nsec as u64))
    }

    pub(super) fn committed_virtual_memory() -> i64 {
        std::fs::read_to_string("/proc/self/stat").ok().and_then(|s| super::parse_vsize(&s)).unwrap_or(-1)
    }

    pub(super) fn resident_memory() -> i64 {
        // /proc/self/statm: size, resident (pages)
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        std::fs::read_to_string("/proc/self/statm")
            .ok()
            .and_then(|s| s.split_whitespace().nth(1)?.parse::<i64>().ok())
            .filter(|_| page_size > 0)
            .map_or(-1, |pages| pages.saturating_mul(page_size as i64))
    }

    pub(super) fn process_start_millis() -> Option<i64> {
        // /proc/self/stat's starttime (field 22, clock ticks after boot)
        // and /proc/stat's btime (seconds since the epoch)
        let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
        let after_name = &stat[stat.rfind(')')? + 2..];
        let start_ticks: i64 = after_name.split_whitespace().nth(19)?.parse().ok()?;
        let boot: i64 = std::fs::read_to_string("/proc/stat")
            .ok()?
            .lines()
            .find_map(|l| l.strip_prefix("btime "))?
            .trim()
            .parse()
            .ok()?;
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        (hz > 0).then(|| boot * 1000 + start_ticks * 1000 / hz as i64)
    }

    pub(super) fn thread_count() -> Option<i32> {
        std::fs::read_to_string("/proc/self/status")
            .ok()?
            .lines()
            .find_map(|l| l.strip_prefix("Threads:"))?
            .trim()
            .parse()
            .ok()
    }

    pub(super) fn load_average() -> Option<[f64; 3]> {
        super::parse_loadavg(&std::fs::read_to_string("/proc/loadavg").ok()?)
    }

    pub(super) fn open_file_descriptors() -> i64 {
        // the listing holds the descriptor reading it
        match std::fs::read_dir("/proc/self/fd") {
            Ok(entries) => (entries.count() as i64 - 1).max(0),
            Err(_) => -1,
        }
    }

    pub(super) fn max_file_descriptors() -> i64 {
        let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
        // SAFETY: one out-parameter
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
            return -1;
        }
        limit.rlim_cur as i64
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod sys {
    use super::Memory;

    pub(super) fn memory() -> Memory {
        Memory { total: 0, free: 0, swap_total: 0, swap_free: 0 }
    }

    pub(super) fn system_ticks() -> Option<(u64, u64)> {
        None
    }

    pub(super) fn process_cpu_nanos() -> Option<u64> {
        None
    }

    pub(super) fn committed_virtual_memory() -> i64 {
        -1
    }

    pub(super) fn resident_memory() -> i64 {
        -1
    }

    pub(super) fn process_start_millis() -> Option<i64> {
        None
    }

    pub(super) fn thread_count() -> Option<i32> {
        None
    }

    pub(super) fn load_average() -> Option<[f64; 3]> {
        None
    }

    pub(super) fn open_file_descriptors() -> i64 {
        -1
    }

    pub(super) fn max_file_descriptors() -> i64 {
        -1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_round_half_up() {
        assert_eq!(calculate_percentage(34, 100), 34);
        assert_eq!(calculate_percentage(1, 3), 33);
        assert_eq!(calculate_percentage(2, 3), 67);
        assert_eq!(calculate_percentage(1, 200), 1);
        assert_eq!(calculate_percentage(5, 0), 0);
        assert_eq!(scale_to_percent(0.079), 7);
        assert_eq!(scale_to_percent(-1.0), -1);
        assert_eq!(used(0, 5), 0);
    }

    #[test]
    fn proc_files_parse() {
        let stat = "cpu  100 5 50 800 20 3 2 0 0 0\ncpu0 1 2 3 4 5 6 7 8 9 10\n";
        assert_eq!(parse_proc_stat(stat), Some((160, 980)));
        assert_eq!(parse_loadavg("0.52 0.58 0.59 1/467 12345\n"), Some([0.52, 0.58, 0.59]));
        let self_stat = "4242 (cz node) S 1 4242 4242 0 -1 4194560 1000 0 0 0 10 5 0 0 20 0 8 0 100 123456789 2000 18446744073709551615";
        assert_eq!(parse_vsize(self_stat), Some(123456789));
    }

    #[test]
    fn loads_come_from_two_samples() {
        assert_eq!(system_load(Some((10, 100)), Some((40, 200))), 0.3);
        assert_eq!(system_load(Some((10, 100)), Some((10, 100))), -1.0);
        assert_eq!(system_load(None, Some((10, 100))), -1.0);
        let start = Instant::now();
        let later = start + Duration::from_secs(1);
        assert_eq!(process_load(Some((0, start)), Some((500_000_000, later)), 2), 0.25);
        assert_eq!(process_load(None, Some((500_000_000, later)), 2), -1.0);
    }

    #[test]
    fn this_process_is_probed() {
        prime();
        let os = os_stats();
        assert!(os.available_processors >= 1);
        let process = process_stats();
        if cfg!(any(windows, target_os = "linux")) {
            assert!(os.mem_total > 0 && os.mem_free <= os.mem_total);
            assert!(process.total_virtual > 0);
            assert!(process.cpu_total_millis >= 0);
        }
        // within the refresh interval the same statistics are served
        assert_eq!(os_stats().timestamp, os.timestamp);
    }
}
