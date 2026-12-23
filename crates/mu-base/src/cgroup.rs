//! The memory and CPU limits of the cgroup mu runs in (Linux).
//!
//! System resource totals can exceed what a container can use. The tightest limit from the
//! process's cgroup up to the mount applies.

use std::path::{Path, PathBuf};

/// cgroup v1 reports "unlimited" as the page-counter maximum (about 2^63, page-aligned).
const V1_UNLIMITED: u64 = 1 << 60;

/// A field is `None` when unlimited or unknown.
#[derive(Debug, Default, PartialEq)]
struct Limits {
    memory_bytes: Option<u64>,
    cpu_cores: Option<f64>,
}

/// The `<workstation>` lines for the limits below the host's memory and CPU count, each starting
/// with a newline. Empty when nothing is limited, and off Linux. Read once per process.
pub fn workstation_lines() -> &'static str {
    static LINES: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    LINES.get_or_init(|| match host() {
        Some((memory, cpus)) => describe(&read_limits(Path::new("/")), memory, cpus),
        None => String::new(),
    })
}

/// Physical memory and CPU affinity, before cgroup quotas. `available_parallelism` applies the CPU quota.
#[cfg(target_os = "linux")]
fn host() -> Option<(u64, usize)> {
    // SAFETY: sysconf takes no pointers. A zeroed cpu_set_t is valid, and sched_getaffinity
    // receives its size and a writable pointer to it.
    unsafe {
        let pages = u64::try_from(libc::sysconf(libc::_SC_PHYS_PAGES)).ok()?;
        let size = u64::try_from(libc::sysconf(libc::_SC_PAGESIZE)).ok()?;
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        if libc::sched_getaffinity(0, std::mem::size_of_val(&set), &mut set) != 0 {
            return None;
        }
        Some((pages.saturating_mul(size), usize::try_from(libc::CPU_COUNT(&set)).ok()?))
    }
}

#[cfg(not(target_os = "linux"))]
fn host() -> Option<(u64, usize)> {
    None
}

fn describe(limits: &Limits, host_memory: u64, host_cpus: usize) -> String {
    let mut out = String::new();
    if let Some(memory) = limits.memory_bytes.filter(|m| *m < host_memory) {
        out.push_str(&format!(
            "\n- Memory limit: {} (cgroup; free/meminfo show the host's {})",
            format_bytes(memory),
            format_bytes(host_memory)
        ));
    }
    if let Some(cores) = limits.cpu_cores.filter(|c| *c < host_cpus as f64) {
        let cores = format!("{cores:.2}");
        let cores = cores.trim_end_matches('0').trim_end_matches('.');
        let unit = if cores == "1" { "core" } else { "cores" };
        out.push_str(&format!("\n- CPU limit: {cores} {unit} (cgroup quota; nproc shows {host_cpus})"));
    }
    out
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut units = ["KB", "MB", "GB"].into_iter();
    let mut unit = units.next().unwrap_or_default();
    // 1023.95 and up would print as 1024.0.
    while value >= 1023.95 {
        let Some(next) = units.next() else { break };
        unit = next;
        value /= 1024.0;
    }
    format!("{value:.1}{unit}")
}

/// `root` holds `proc/self/cgroup` and `sys/fs/cgroup`.
fn read_limits(root: &Path) -> Limits {
    let mut limits = Limits::default();
    let Ok(membership) = std::fs::read_to_string(root.join("proc/self/cgroup")) else { return limits };
    let mount = root.join("sys/fs/cgroup");
    // `hierarchy-ID:controller-list:cgroup-path`; v2's single hierarchy lists no controllers.
    for line in membership.lines() {
        let mut fields = line.splitn(3, ':').skip(1);
        let (Some(controllers), Some(cgroup)) = (fields.next(), fields.next()) else { continue };
        if controllers.is_empty() {
            for dir in ancestry(&mount, cgroup) {
                tighter(&mut limits.memory_bytes, count(&dir.join("memory.max")));
                tighter(&mut limits.cpu_cores, cpu_max(&dir.join("cpu.max")));
            }
            continue;
        }
        // Mounted under its controller list (`cpu,cpuacct`) or its own name.
        let v1_mount = |name: &str| {
            let joint = mount.join(controllers);
            if joint.exists() { joint } else { mount.join(name) }
        };
        if controllers.split(',').any(|c| c == "memory") {
            for dir in ancestry(&v1_mount("memory"), cgroup) {
                let limit = count(&dir.join("memory.limit_in_bytes")).filter(|l| *l < V1_UNLIMITED);
                tighter(&mut limits.memory_bytes, limit);
            }
        }
        if controllers.split(',').any(|c| c == "cpu") {
            for dir in ancestry(&v1_mount("cpu"), cgroup) {
                let quota = count(&dir.join("cpu.cfs_quota_us"));
                let period = count(&dir.join("cpu.cfs_period_us")).filter(|p| *p > 0);
                tighter(&mut limits.cpu_cores, quota.zip(period).map(|(q, p)| q as f64 / p as f64));
            }
        }
    }
    limits
}

/// The cgroup's directory and each ancestor's up to the mount. Ones absent from this mount
/// namespace are skipped by the reads.
fn ancestry(mount: &Path, cgroup: &str) -> Vec<PathBuf> {
    let parts: Vec<&str> = cgroup.split('/').filter(|p| !matches!(*p, "" | "." | "..")).collect();
    (0..=parts.len()).rev().map(|n| parts[..n].iter().fold(mount.to_path_buf(), |dir, p| dir.join(p))).collect()
}

/// A non-negative integer file; `max`, `-1` (v1's unlimited quota) and absence are no limit.
fn count(file: &Path) -> Option<u64> {
    std::fs::read_to_string(file).ok()?.trim().parse().ok()
}

/// v2 `cpu.max`: `$MAX $PERIOD`, `max` for no quota.
fn cpu_max(file: &Path) -> Option<f64> {
    let text = std::fs::read_to_string(file).ok()?;
    let mut fields = text.split_whitespace();
    let quota: u64 = fields.next()?.parse().ok()?;
    let period: u64 = fields.next()?.parse().ok().filter(|p| *p > 0)?;
    Some(quota as f64 / period as f64)
}

fn tighter<T: PartialOrd + Copy>(current: &mut Option<T>, next: Option<T>) {
    if let Some(next) = next
        && current.is_none_or(|c| next < c)
    {
        *current = Some(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn limits(files: &[(&str, &str)]) -> Limits {
        let root = std::env::temp_dir().join(format!("mu-cgroup-{}", uuid::Uuid::new_v4()));
        for (path, content) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let got = read_limits(&root);
        let _ = std::fs::remove_dir_all(&root);
        got
    }

    #[test]
    fn v2_takes_the_tightest_limit_of_the_cgroup_and_its_ancestors() {
        let got = limits(&[
            ("proc/self/cgroup", "0::/pod/box\n"),
            ("sys/fs/cgroup/pod/box/memory.max", "4294967296\n"),
            ("sys/fs/cgroup/pod/box/cpu.max", "max 100000\n"),
            ("sys/fs/cgroup/pod/memory.max", "2147483648\n"),
            ("sys/fs/cgroup/pod/cpu.max", "150000 100000\n"),
            ("sys/fs/cgroup/memory.max", "max\n"),
        ]);
        assert_eq!(got, Limits { memory_bytes: Some(2 * GIB), cpu_cores: Some(1.5) });
    }

    #[test]
    fn v1_reads_each_controllers_mount_and_ignores_unlimited() {
        let got = limits(&[
            ("proc/self/cgroup", "5:memory:/docker/abc\n4:cpu,cpuacct:/docker/abc\n1:name=systemd:/x\n"),
            // Only the container's own cgroup is mounted: the host path is absent.
            ("sys/fs/cgroup/memory/memory.limit_in_bytes", "1073741824\n"),
            ("sys/fs/cgroup/memory/docker/memory.limit_in_bytes", "9223372036854771712\n"),
            ("sys/fs/cgroup/cpu,cpuacct/docker/abc/cpu.cfs_quota_us", "200000\n"),
            ("sys/fs/cgroup/cpu,cpuacct/docker/abc/cpu.cfs_period_us", "100000\n"),
            ("sys/fs/cgroup/cpu,cpuacct/cpu.cfs_quota_us", "-1\n"),
            ("sys/fs/cgroup/cpu,cpuacct/cpu.cfs_period_us", "100000\n"),
        ]);
        assert_eq!(got, Limits { memory_bytes: Some(GIB), cpu_cores: Some(2.0) });
    }

    #[test]
    fn no_cgroups_or_no_limits_reads_as_unlimited() {
        assert_eq!(limits(&[]), Limits::default());
        let got = limits(&[
            ("proc/self/cgroup", "0::/\n"),
            ("sys/fs/cgroup/memory.max", "max\n"),
            ("sys/fs/cgroup/cpu.max", "max 100000\n"),
        ]);
        assert_eq!(got, Limits::default());
    }

    #[test]
    fn only_limits_below_the_host_are_described() {
        let limited = Limits { memory_bytes: Some(2 * GIB), cpu_cores: Some(1.5) };
        assert_eq!(
            describe(&limited, 64 * GIB, 16),
            "\n- Memory limit: 2.0GB (cgroup; free/meminfo show the host's 64.0GB)\
             \n- CPU limit: 1.5 cores (cgroup quota; nproc shows 16)"
        );
        let one = Limits { memory_bytes: None, cpu_cores: Some(1.0) };
        assert_eq!(describe(&one, 64 * GIB, 16), "\n- CPU limit: 1 core (cgroup quota; nproc shows 16)");
        assert_eq!(describe(&limited, 2 * GIB, 1), "");
        assert_eq!(describe(&Limits::default(), 64 * GIB, 16), "");
    }
}
