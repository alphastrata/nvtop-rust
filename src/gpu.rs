use std::{
    fmt,
    io::{self, ErrorKind},
    ops::Deref,
};

use nvml_wrapper::{
    Device, Nvml,
    enum_wrappers::device::{Clock, ClockId, TemperatureSensor},
    enums::device::UsedGpuMemory,
    error::NvmlError,
    struct_wrappers::device::ProcessInfo,
};

use crate::{errors::NvTopError, termite::LoggingHandle};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct GpuProcess {
    pub pid: u32,
    pub used_memory: u64,
    pub name: String,
    pub is_compute: bool,
    pub is_graphics: bool,
}

#[derive(Debug)]
pub struct GpuInfo<'d> {
    pub index: u32,
    pub inner: Device<'d>,
    pub max_memory_clock: u32,
    pub max_core_clock: u32,
    pub name: String,
    pub driver_version: String,
    pub cuda_version: f32,
    pub misc: String,
    pub num_cores: u32,
    pub pcie_link: String,
    pub arch: String,
}

impl<'d> GpuInfo<'d> {
    pub fn from_device(index: u32, device: Device<'d>) -> Result<Self, NvmlError> {
        let brand = format!("{:?}", device.brand()?);
        let name = device.name().unwrap_or_else(|_| brand.clone());
        let driver_version = device.nvml().sys_driver_version()?;
        let cuda_version = device.nvml().sys_cuda_driver_version()? as f32;

        let misc = format!(
            "Card: {}    Driver Version: {}    CUDA Version: {}",
            name,
            driver_version,
            cuda_version / 1000.0
        );

        let pcie_link = match (device.pcie_link_speed(), device.max_pcie_link_speed()) {
            (Ok(current), Ok(max)) => {
                if pci_current_label(current) != pci_gen_label(max.as_integer())
                    && !matches!(pci_gen_label(max.as_integer()), "N/A" | "?")
                {
                    format!(
                        "⚠️ {} / {} MT/s (Max: {})",
                        pci_current_label(current),
                        current,
                        pci_gen_label(max.as_integer())
                    )
                } else {
                    format!("{} / {} MT/s", pci_current_label(current), current)
                }
            }
            _ => "N/A".into(),
        };

        let arch = device
            .architecture()
            .map_or_else(|_| String::default(), |a| format!("{a:?}"));

        Ok(GpuInfo {
            max_memory_clock: device.max_clock_info(Clock::Memory)?,
            max_core_clock: device.max_clock_info(Clock::Graphics)?,
            num_cores: device.num_cores()?,
            name,
            driver_version,
            cuda_version,
            misc,
            pcie_link,
            arch,
            index,
            inner: device,
        })
    }
}

impl<'d> Deref for GpuInfo<'d> {
    type Target = Device<'d>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl fmt::Display for GpuInfo<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let meminfo = self.inner.memory_info().map_err(|_| fmt::Error)?;
        let utilisation = self.inner.utilization_rates().map_err(|_| fmt::Error)?;
        writeln!(f, "Brand: {:?}", self.inner.brand())?;
        writeln!(f, "core: {:?}%", utilisation.gpu)?;
        writeln!(f, "mem_used: {:?}", meminfo.used as f64 / 1_073_741_824.0)?;
        writeln!(f, "mem {:?}%", (meminfo.total / meminfo.used))?;
        writeln!(f, "mem_total: {:?}", meminfo.total as f64 / 1_073_741_824.0)?;
        writeln!(
            f,
            "Temp: {:?}C",
            self.inner.temperature(TemperatureSensor::Gpu)
        )?;

        [
            ClockId::Current,
            ClockId::TargetAppClock,
            ClockId::DefaultAppClock,
            ClockId::CustomerMaxBoost,
        ]
        .into_iter()
        .for_each(|clock_id| {
            [Clock::Graphics, Clock::SM, Clock::Memory, Clock::Video]
                .into_iter()
                .for_each(|clock_type| match self.inner.clock(clock_type, clock_id) {
                    Ok(value) => {
                        writeln!(f, "Clock {:?} for {:?}: {}", clock_type, clock_id, value)
                            .unwrap_or_default()
                    }
                    Err(err) => {
                        drop(format!(
                            "clock_type={:?}\t\tclock_id={:?} {}",
                            clock_type, clock_id, err,
                        ));
                    }
                });
        });
        Ok(())
    }
}

/// PCIe generation label for the current link speed in MT/s.
fn pci_current_label(speed: u32) -> &'static str {
    match speed {
        2500 => "Gen1",
        5000 => "Gen2",
        8000 => "Gen3",
        16000 => "Gen4",
        32000 => "Gen5",
        _ => "Unknown",
    }
}

/// PCIe generation label for a link speed in MT/s.
fn pci_gen_label(speed: Option<u32>) -> &'static str {
    match speed {
        Some(5000) => "Gen2",
        Some(8000) => "Gen3",
        Some(16000) => "Gen4",
        Some(32000) => "Gen5",
        Some(2500) | None => "N/A",
        _ => "?",
    }
}

pub fn try_init_gpus<'n>(
    nvml: &'n Nvml,
    lh: &LoggingHandle,
) -> Result<Vec<GpuInfo<'n>>, NvTopError> {
    let count = nvml.device_count()?;
    let mut gpu_list = Vec::with_capacity(usize::try_from(count).unwrap_or(0));

    (0..count).try_for_each(|i| {
        match nvml.device_by_index(i) {
            Ok(dev) => {
                let gpu = GpuInfo::from_device(i, dev)?;
                lh.error(&format!("Compatible GPU found at [{i}]: {gpu}"));
                gpu_list.push(gpu);
            }
            Err(
                _err @ (NvmlError::InsufficientPower
                | NvmlError::NoPermission
                | NvmlError::IrqIssue
                | NvmlError::GpuLost),
            ) => {
                lh.error("Failed to init device [{i}]: {err}");
            }
            Err(e) => return Err(NvTopError::from(e)),
        }
        Ok(())
    })?;

    if gpu_list.is_empty() {
        Err(io::Error::new(ErrorKind::NotFound, "No compatible GPU detected").into())
    } else {
        Ok(gpu_list)
    }
}

/// Bytes of GPU memory a process context holds.
fn used_bytes(mem: &UsedGpuMemory) -> u64 {
    match mem {
        UsedGpuMemory::Used(bytes) => *bytes,
        UsedGpuMemory::Unavailable => 0,
    }
}

fn merge_process_contexts(
    gpu_processes: &mut Vec<GpuProcess>,
    processes: Vec<ProcessInfo>,
    is_compute: bool,
    is_graphics: bool,
) {
    for process in processes {
        match gpu_processes.iter_mut().find(|p| p.pid == process.pid) {
            Some(entry) => {
                entry.used_memory += used_bytes(&process.used_gpu_memory);
                entry.is_compute |= is_compute;
                entry.is_graphics |= is_graphics;
            }

            None => gpu_processes.push(GpuProcess {
                pid: process.pid,
                used_memory: used_bytes(&process.used_gpu_memory),
                is_compute,
                is_graphics,
                name: String::new(),
            }),
        }
    }
}

pub fn get_gpu_processes(device: &Device) -> Result<Vec<GpuProcess>, NvmlError> {
    let mut gpu_processes = Vec::new();

    merge_process_contexts(
        &mut gpu_processes,
        device.running_compute_processes().unwrap_or_default(),
        true,
        false,
    );
    merge_process_contexts(
        &mut gpu_processes,
        device.running_graphics_processes().unwrap_or_default(),
        false,
        true,
    );

    if gpu_processes.is_empty() {
        return Ok(gpu_processes);
    }

    gpu_processes.iter_mut().for_each(|proc_entry| {
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(format!(
                "cat /proc/{}/cmdline 2>/dev/null | tr '\\0' ' ' | cut -d' ' -f1 | rev | cut -d'/' -f1 | rev",
                proc_entry.pid
            ))
            .stdout(std::process::Stdio::piped());

        if let Ok(output) = cmd.output() {
            if let Ok(name) = String::from_utf8(output.stdout) {
                proc_entry.name = name.trim().to_string();
            }
        } else {
            proc_entry.name = format!("pid:{}", proc_entry.pid);
        }
    });

    Ok(gpu_processes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process_info(pid: u32, bytes: u64) -> ProcessInfo {
        ProcessInfo {
            pid,
            used_gpu_memory: UsedGpuMemory::Used(bytes),
            gpu_instance_id: None,
            compute_instance_id: None,
        }
    }

    #[test]
    fn merge_dedupes_pids_across_contexts() {
        let mut processes = Vec::new();
        merge_process_contexts(
            &mut processes,
            vec![process_info(1, 100), process_info(2, 200)],
            true,
            false,
        );
        merge_process_contexts(
            &mut processes,
            vec![process_info(2, 300), process_info(3, 400)],
            false,
            true,
        );

        assert_eq!(
            processes.len(),
            3,
            "duplicate PID must not produce a second row"
        );

        let both = processes.iter().find(|p| p.pid == 2).unwrap();
        assert_eq!(
            both.used_memory, 500,
            "memory from both contexts must be summed"
        );
        assert!(
            both.is_compute && both.is_graphics,
            "both context flags must be set"
        );

        let compute_only = processes.iter().find(|p| p.pid == 1).unwrap();
        assert!(
            compute_only.is_compute && !compute_only.is_graphics,
            "a compute-only context must not be flagged as graphics"
        );
        assert_eq!(compute_only.used_memory, 100);
    }
}
