//! Device facts and knobs M0 has to report: which cores we ran on, peak
//! memory, and what the machine is.

/// Peak resident set size in KiB (`VmHWM`), 0 when /proc is unavailable.
pub fn peak_rss_kb() -> u64 {
    let status = match std::fs::read_to_string("/proc/self/status") {
        Ok(s) => s,
        Err(_) => return 0,
    };
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            return rest
                .trim()
                .trim_end_matches(" kB")
                .trim()
                .parse()
                .unwrap_or(0);
        }
    }
    0
}

/// Per-CPU maximum frequency in kHz, index = logical cpu.
pub fn cpu_max_freqs() -> Vec<u64> {
    let mut out = Vec::new();
    for cpu in 0..64 {
        let path = format!("/sys/devices/system/cpu/cpu{cpu}/cpufreq/cpuinfo_max_freq");
        match std::fs::read_to_string(&path) {
            Ok(text) => out.push(text.trim().parse().unwrap_or(0)),
            Err(_) => {
                if cpu == 0 {
                    continue;
                }
                break;
            }
        }
    }
    out
}

pub fn hardware_name() -> String {
    let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    for key in ["Hardware", "model name", "Processor"] {
        for line in info.lines() {
            if let Some((k, v)) = line.split_once(':') {
                if k.trim() == key {
                    return v.trim().to_string();
                }
            }
        }
    }
    std::env::consts::ARCH.to_string()
}

/// Restrict this process to the highest-frequency cores. Mobile SoCs park
/// a 60 Hz workload on a little core otherwise, which makes every timing
/// number meaningless. Returns the cores we asked for.
#[cfg(target_os = "android")]
pub fn pin_fastest_cores() -> Result<Vec<usize>, String> {
    let freqs = cpu_max_freqs();
    let top = freqs.iter().copied().max().unwrap_or(0);
    if top == 0 {
        return Err("no cpufreq data; left unpinned".into());
    }
    let chosen: Vec<usize> = freqs
        .iter()
        .enumerate()
        .filter(|(_, &f)| f == top)
        .map(|(i, _)| i)
        .collect();
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_ZERO(&mut set);
        for &cpu in &chosen {
            libc::CPU_SET(cpu, &mut set);
        }
        if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) != 0 {
            return Err(format!(
                "sched_setaffinity: errno {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(chosen)
}

#[cfg(not(target_os = "android"))]
pub fn pin_fastest_cores() -> Result<Vec<usize>, String> {
    Err("core pinning is implemented for Android only".into())
}

/// Pull a file into the page cache before it is mapped and executed.
///
/// A dlopened translation is demand-paged, which is exactly why it costs so
/// much less memory than relocating it - but the first touch of each page is
/// a fault against storage. On Fire Emblem 6's 308 MiB translation that cost
/// 20 frames over budget and a 111 ms worst frame, all in the first seconds
/// of play. Reading the file once turns those stutters into a known, visible
/// second of loading, which is a far better trade in a game.
///
/// Returns how long it took. Failure is not an error: it is only a hint.
pub fn warm_page_cache(path: &std::path::Path) -> f64 {
    use std::io::Read;
    let start = std::time::Instant::now();
    if let Ok(mut file) = std::fs::File::open(path) {
        let mut buffer = vec![0u8; 4 << 20];
        while let Ok(n) = file.read(&mut buffer) {
            if n == 0 {
                break;
            }
        }
    }
    start.elapsed().as_secs_f64() * 1e3
}

/// Resident set right now, in KiB, as opposed to the high-water mark.
pub fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|n| n.parse().ok())
        })
        .unwrap_or(0)
}

/// What the kernel thinks can still be allocated without reclaiming, in KiB.
pub fn mem_available_kb() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|l| l.starts_with("MemAvailable:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|n| n.parse().ok())
        })
        .unwrap_or(0)
}
