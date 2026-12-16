//! Linux's answers: sysconf, sysfs, procfs and Vulkan.
use super::battery::State;
use ash::vk;
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Raises this process's open-file limit to its hard limit, for the host
/// sockets and files a machine holds.
pub fn prepare_file_limits() -> Result<(), String> {
    use rustix::process::{Resource, getrlimit, setrlimit};
    let mut limit = getrlimit(Resource::Nofile);
    if limit.current != limit.maximum {
        limit.current = limit.maximum;
        setrlimit(Resource::Nofile, limit).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn memory() -> Result<u64, String> {
    // SAFETY: sysconf takes no pointers.
    let (pages, page) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    if pages <= 0 || page <= 0 {
        return Err("Unable to read the host's memory capacity.".into());
    }
    Ok(pages as u64 * page as u64)
}

/// The largest device-local heap of the Vulkan device the render backend
/// takes, or zero without one.
pub fn graphics_memory() -> u64 {
    // SAFETY: Loading runs the Vulkan loader's initialization only.
    let Ok(entry) = (unsafe { ash::Entry::load() }) else {
        return 0;
    };
    let application = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
    let info = vk::InstanceCreateInfo::default().application_info(&application);
    // SAFETY: The info is valid and names no layers or extensions.
    let Ok(instance) = (unsafe { entry.create_instance(&info, None) }) else {
        return 0;
    };
    // Ranks devices as the device library's Vulkan backend chooses them.
    let rank = |kind| match kind {
        vk::PhysicalDeviceType::DISCRETE_GPU => 0,
        vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
        vk::PhysicalDeviceType::VIRTUAL_GPU => 2,
        _ => 3,
    };
    // SAFETY: The instance is live.
    let devices = unsafe { instance.enumerate_physical_devices() }.unwrap_or_default();
    let size = devices
        .into_iter()
        .filter_map(|physical| {
            // SAFETY: `physical` is one of the instance's devices.
            let (properties, families, memory) = unsafe {
                (
                    instance.get_physical_device_properties(physical),
                    instance.get_physical_device_queue_family_properties(physical),
                    instance.get_physical_device_memory_properties(physical),
                )
            };
            let renders = properties.api_version >= vk::API_VERSION_1_3
                && families
                    .iter()
                    .any(|family| family.queue_flags.contains(vk::QueueFlags::GRAPHICS));
            renders.then_some((rank(properties.device_type), memory))
        })
        .min_by_key(|&(rank, _)| rank)
        .map_or(0, |(_, memory)| {
            memory
                .memory_heaps_as_slice()
                .iter()
                .filter(|heap| heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
                .map(|heap| heap.size)
                .max()
                .unwrap_or(0)
        });
    // SAFETY: Nothing made from the instance outlives it.
    unsafe { instance.destroy_instance(None) };
    size
}

pub fn cpu_mhz() -> u32 {
    std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
        .ok()
        .and_then(|khz| khz.trim().parse::<u32>().ok())
        .map_or(0, |khz| khz / 1000)
}

/// The processor's name, which x86 processors give and ARM's do not.
pub fn brand() -> Option<String> {
    let info = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    info.lines()
        .find_map(|line| line.strip_prefix("model name")?.split_once(':'))
        .map(|(_, name)| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// The first system battery among sysfs's power supplies; a peripheral's
/// own battery, a mouse's, has the scope `Device`.
pub fn battery() -> Result<Option<State>, String> {
    let Ok(entries) = fs::read_dir("/sys/class/power_supply") else {
        return Ok(None);
    };
    let read = |supply: &Path, name| {
        fs::read_to_string(supply.join(name))
            .ok()
            .map(|value| value.trim().to_owned())
    };
    let mut supplies: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    supplies.sort();
    let mains = supplies.iter().any(|supply| {
        read(supply, "type").as_deref() == Some("Mains")
            && read(supply, "online").as_deref() == Some("1")
    });
    for supply in &supplies {
        if read(supply, "type").as_deref() != Some("Battery")
            || read(supply, "scope").as_deref() == Some("Device")
            || read(supply, "present").as_deref() == Some("0")
        {
            continue;
        }
        let percent = read(supply, "capacity")
            .and_then(|capacity| capacity.parse::<u32>().ok())
            .filter(|percent| *percent <= 100)
            .ok_or("Unable to read the host's internal battery.")?;
        let status = read(supply, "status");
        let charging = status.as_deref() == Some("Charging");
        let online = mains
            || matches!(
                status.as_deref(),
                Some("Charging" | "Full" | "Not charging")
            );
        let critical = read(supply, "capacity_level").as_deref() == Some("Critical");
        return Ok(Some(State::battery(percent, online, charging, critical)));
    }
    Ok(None)
}
