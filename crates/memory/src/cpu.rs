use std::{
    collections::HashMap,
    ffi::c_void,
    ptr,
    time::{Duration, Instant},
};

use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessorPerformanceInformation,
};
use windows_sys::Win32::System::{
    Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
    Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetActiveProcessorGroupCount},
};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformationEx(
        class: i32,
        input: *const c_void,
        input_len: u32,
        output: *mut c_void,
        output_len: u32,
        return_len: *mut u32,
    ) -> i32;
}

#[derive(Default, Debug, Clone)]
pub struct CpuSample {
    pub name: String,
    pub busy: Option<f32>,
    pub cores: Vec<f32>,
    pub processes: Vec<CpuProcess>,
}

#[derive(Default, Debug, Clone)]
pub struct CpuProcess {
    pub pid: u32,
    pub name: String,
    pub busy: Option<f32>,
}

// SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION. Kernel time includes idle time.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct ProcessorTimes {
    idle: i64,
    kernel: i64,
    user: i64,
    dpc: i64,
    interrupt: i64,
    interrupt_count: u32,
}

pub struct CpuSampler {
    name: String,
    previous: Vec<ProcessorTimes>,
    process_at: Option<Instant>,
    process_times: HashMap<(u32, i64), u64>,
}

impl CpuSampler {
    pub fn new() -> Result<Self, String> {
        let count = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
        if count == 0 {
            return Err("GetActiveProcessorCount returned zero".into());
        }
        Ok(Self {
            name: cpu_name(),
            previous: Vec::new(),
            process_at: None,
            process_times: HashMap::new(),
        })
    }

    /// CPU percentages are normalized to the whole machine. Process rows are
    /// refreshed at most once per second; an empty list means no refresh occurred.
    pub fn sample(&mut self, processes: bool) -> Result<CpuSample, String> {
        let times = processor_times()?;
        let mut sample = CpuSample {
            name: self.name.clone(),
            ..Default::default()
        };
        if self.previous.len() == times.len() && !times.is_empty() {
            let mut total = 0u128;
            let mut busy = 0u128;
            let mut valid = true;
            for (old, new) in self.previous.iter().zip(&times) {
                if let Some((b, t)) = time_delta(old, new) {
                    sample.cores.push(if t == 0 {
                        0.0
                    } else {
                        percent(b as f64 / t as f64)
                    });
                    total += u128::from(t);
                    busy += u128::from(b);
                } else {
                    valid = false;
                    break;
                }
            }
            if valid && total != 0 {
                sample.busy = Some(percent(busy as f64 / total as f64));
            } else {
                sample.cores.clear();
            }
        }
        self.previous = times;

        if processes
            && self
                .process_at
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(950))
        {
            let start = Instant::now();
            let rows = ferrotop_sys::process::enumerate().map_err(|e| e.to_string())?;
            let now = start + start.elapsed() / 2;
            let elapsed = self
                .process_at
                .map(|at| now.duration_since(at).as_secs_f64());
            let cores = self.previous.len() as f64;
            let mut next = HashMap::with_capacity(rows.len());
            for p in rows.into_iter().filter(|p| p.pid != 0) {
                let key = (p.pid, p.create_time);
                let time = p.kernel_time.saturating_add(p.user_time);
                let busy = if p.create_time > 0 {
                    self.process_times.get(&key).and_then(|old| {
                        let delta = time.checked_sub(*old)?;
                        let seconds = elapsed.filter(|s| *s > 0.0)?;
                        Some(percent(delta as f64 / (10_000_000.0 * seconds * cores)))
                    })
                } else {
                    None
                };
                next.insert(key, time);
                let name = p
                    .name
                    .rsplit(['\\', '/'])
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(256)
                    .collect();
                sample.processes.push(CpuProcess {
                    pid: p.pid,
                    name,
                    busy,
                });
            }
            self.process_at = Some(now);
            self.process_times = next;
        }
        Ok(sample)
    }
}

fn percent(fraction: f64) -> f32 {
    (fraction * 100.0).clamp(0.0, 100.0) as f32
}

fn time_delta(old: &ProcessorTimes, new: &ProcessorTimes) -> Option<(u64, u64)> {
    let idle = u64::try_from(new.idle.checked_sub(old.idle)?).ok()?;
    let kernel = u64::try_from(new.kernel.checked_sub(old.kernel)?).ok()?;
    let user = u64::try_from(new.user.checked_sub(old.user)?).ok()?;
    let total = kernel.checked_add(user)?;
    Some((total.checked_sub(idle)?, total))
}

fn processor_times() -> Result<Vec<ProcessorTimes>, String> {
    let groups = unsafe { GetActiveProcessorGroupCount() };
    if groups == 0 {
        return Err("GetActiveProcessorGroupCount returned zero".into());
    }
    let mut result = Vec::new();
    for group in 0..groups {
        let count = unsafe { GetActiveProcessorCount(group) } as usize;
        if count == 0 {
            return Err("empty processor group".into());
        }
        let mut times = vec![ProcessorTimes::default(); count];
        let len = u32::try_from(count * size_of::<ProcessorTimes>())
            .map_err(|_| "processor buffer too large")?;
        let mut returned = 0;
        // SAFETY: times is initialized and writable for len bytes. For multiple
        // groups the input identifies the group to query.
        let status = unsafe {
            if groups == 1 {
                NtQuerySystemInformation(
                    SystemProcessorPerformanceInformation,
                    times.as_mut_ptr().cast(),
                    len,
                    &mut returned,
                )
            } else {
                NtQuerySystemInformationEx(
                    SystemProcessorPerformanceInformation,
                    (&group as *const u16).cast(),
                    size_of::<u16>() as u32,
                    times.as_mut_ptr().cast(),
                    len,
                    &mut returned,
                )
            }
        };
        if status < 0 {
            return Err(format!(
                "NtQuerySystemInformation CPU: 0x{:08x}",
                status as u32
            ));
        }
        if returned != 0 && returned != len {
            return Err(format!("unexpected CPU buffer size: {returned}/{len}"));
        }
        result.extend(times);
    }
    Ok(result)
}

fn cpu_name() -> String {
    let key: Vec<u16> = "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0\0"
        .encode_utf16()
        .collect();
    let value: Vec<u16> = "ProcessorNameString\0".encode_utf16().collect();
    let mut buf = [0u16; 256];
    let mut bytes = size_of_val(&buf) as u32;
    // SAFETY: strings are NUL-terminated and buf has bytes writable bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return String::new();
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deltas_include_idle_in_kernel() {
        let old = ProcessorTimes {
            idle: 10,
            kernel: 20,
            user: 5,
            ..Default::default()
        };
        let new = ProcessorTimes {
            idle: 40,
            kernel: 60,
            user: 15,
            ..Default::default()
        };
        assert_eq!(time_delta(&old, &new), Some((20, 50)));
        assert_eq!(time_delta(&new, &old), None);
        assert_eq!(percent(2.0), 100.0);
    }

    #[test]
    fn live_sampling() {
        let mut sampler = CpuSampler::new().unwrap();
        let start = Instant::now();
        let first = sampler.sample(true).unwrap();
        let first_us = start.elapsed().as_micros();
        assert!(first.busy.is_none());
        assert!(first.processes.iter().all(|p| p.busy.is_none()));
        std::thread::sleep(Duration::from_millis(1100));
        let start = Instant::now();
        let second = sampler.sample(false).unwrap();
        let cpu_us = start.elapsed().as_micros();
        let start = Instant::now();
        let processes = sampler.sample(true).unwrap();
        let process_us = start.elapsed().as_micros();
        eprintln!(
            "CPU {:?}: busy {:?}, {} cores, {} processes; first {first_us} us, CPU {cpu_us} us, CPU+process {process_us} us",
            second.name,
            second.busy,
            second.cores.len(),
            processes.processes.len()
        );
        assert!(!second.name.is_empty());
        assert!(processes.processes.iter().any(|p| !p.name.is_empty()));
        assert!(!second.cores.is_empty());
        assert!(second.busy.is_some_and(|v| (0.0..=100.0).contains(&v)));
        assert!(processes.processes.iter().any(|p| p.busy.is_some()));
        assert!(sampler.sample(true).unwrap().processes.is_empty());
    }
}
