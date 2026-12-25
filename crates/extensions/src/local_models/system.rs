//! What this machine has: memory, the free disk where models go, the chip and the GPU.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{Gpu, SystemProfile, parse_vm_stat};

pub(super) fn probe(models_dir: PathBuf) -> SystemProfile {
    use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};
    let system = System::new_with_specifics(
        RefreshKind::new().with_memory(MemoryRefreshKind::new().with_ram()).with_cpu(CpuRefreshKind::new()),
    );
    let chip = system.cpus().first().map(|cpu| cpu.brand().trim().to_string()).unwrap_or_default();
    let unified = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let gpu = if unified {
        Some(Gpu { name: chip.trim_start_matches("Apple ").to_string(), memory: None, unified: true })
    } else {
        nvidia_gpu()
    };
    SystemProfile {
        total_memory: system.total_memory(),
        available_memory: mac_available_memory().unwrap_or_else(|| system.available_memory()),
        free_disk: free_disk(&models_dir),
        models_dir,
        chip,
        cores: system.physical_core_count(),
        gpu,
        os: System::long_os_version().unwrap_or_default().replacen("MacOS", "macOS", 1),
    }
}

/// Free bytes on the deepest mount `dir` (or the nearest folder of it that exists) sits on.
pub(super) fn free_disk(dir: &Path) -> Option<u64> {
    let mut probe = dir.to_path_buf();
    while !probe.exists() && probe.pop() {}
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .filter(|disk| probe.starts_with(disk.mount_point()))
        .max_by_key(|disk| disk.mount_point().as_os_str().len())
        .map(|disk| disk.available_space())
}

/// Whether a Vulkan driver is installed, which the GPU builds of the engine need on Linux and
/// Windows.
pub(super) fn has_vulkan() -> bool {
    if cfg!(target_os = "windows") {
        let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        return root.join("System32").join("vulkan-1.dll").is_file();
    }
    if cfg!(target_os = "linux") {
        return ["/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu", "/usr/lib64", "/usr/lib", "/lib/x86_64-linux-gnu"]
            .iter()
            .any(|dir| Path::new(dir).join("libvulkan.so.1").exists());
    }
    false
}

/// Free, inactive, speculative and purgeable pages from `vm_stat`: what macOS hands to a new
/// process without swapping. `sysinfo` reports next to nothing here on recent macOS.
fn mac_available_memory() -> Option<u64> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let mut command = std::process::Command::new("/usr/bin/vm_stat");
    let output = exec_path::probe_command(&mut command, Duration::from_secs(2)).ok()?;
    parse_vm_stat(&String::from_utf8_lossy(&output.stdout))
}

/// The first NVIDIA card and its memory, through `nvidia-smi` when the driver is installed.
fn nvidia_gpu() -> Option<Gpu> {
    let binary = exec_path::find_executable("nvidia-smi")?;
    let mut command = std::process::Command::new(binary);
    command.args(["--query-gpu=name,memory.total", "--format=csv,noheader,nounits"]);
    let output = exec_path::probe_command(&mut command, Duration::from_secs(3)).ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (name, memory) = text.lines().next()?.split_once(',')?;
    let mib: u64 = memory.trim().parse().ok()?;
    Some(Gpu { name: name.trim().to_string(), memory: Some(mib * 1024 * 1024), unified: false })
}
