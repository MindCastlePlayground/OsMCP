//! One persistent PDH query per sampling thread. Utilization is a rate and
//! needs two collections. Memory gauges are useful even on the first frame.
use std::{collections::HashMap, ptr};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIFactory1,
};
use windows_sys::Win32::System::Performance::*;

#[derive(Debug, Default, Clone)]
pub struct Adapter {
    pub id: String,
    pub name: String,
    pub busy: Option<f32>,
    pub dedicated: Option<u64>,
    pub capacity: Option<u64>,
    pub shared: Option<u64>,
    pub engines: Vec<(String, f32)>,
    pub processes: HashMap<u32, GpuProcess>,
}

#[derive(Debug, Default, Clone)]
pub struct GpuProcess {
    pub busy: Option<f32>,
    pub dedicated: Option<u64>,
    pub shared: Option<u64>,
}

fn adapters() -> Result<Vec<Adapter>, String> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    for index in 0.. {
        let device = match unsafe { factory.EnumAdapters1(index) } {
            Ok(device) => device,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(e.to_string()),
        };
        let desc = unsafe { device.GetDesc1() }.map_err(|e| e.to_string())?;
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let luid = desc.AdapterLuid;
        let end = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        result.push(Adapter {
            id: format!("luid_0x{:08x}_0x{:08x}", luid.HighPart, luid.LowPart),
            name: String::from_utf16_lossy(&desc.Description[..end]),
            capacity: Some(desc.DedicatedVideoMemory as u64),
            ..Adapter::default()
        });
    }
    Ok(result)
}

struct Query(PDH_HQUERY);
impl Drop for Query {
    fn drop(&mut self) {
        // PDH also releases every counter added to this query.
        unsafe { PdhCloseQuery(self.0) };
    }
}

#[derive(Clone, Copy)]
enum Metric {
    Engine,
    Dedicated,
    Shared,
    ProcessDedicated,
    ProcessShared,
}

pub struct GpuSampler {
    query: Query,
    counters: Vec<(Metric, PDH_HCOUNTER)>,
    devices: Vec<Adapter>,
    buffer: Vec<PDH_FMT_COUNTERVALUE_ITEM_W>,
    primed: bool,
}

impl GpuSampler {
    pub fn new() -> Result<Self, String> {
        let devices = adapters()?;
        let mut handle = ptr::null_mut();
        let status = unsafe { PdhOpenQueryW(ptr::null(), 0, &mut handle) };
        if status != 0 {
            return Err(format!("PdhOpenQueryW: 0x{status:08x}"));
        }
        let query = Query(handle);
        let mut counters = Vec::new();
        for (metric, path) in [
            (Metric::Engine, r"\GPU Engine(*)\Utilization Percentage"),
            (Metric::Dedicated, r"\GPU Adapter Memory(*)\Dedicated Usage"),
            (Metric::Shared, r"\GPU Adapter Memory(*)\Shared Usage"),
            (
                Metric::ProcessDedicated,
                r"\GPU Process Memory(*)\Dedicated Usage",
            ),
            (
                Metric::ProcessShared,
                r"\GPU Process Memory(*)\Shared Usage",
            ),
        ] {
            let wide = path.encode_utf16().chain([0]).collect::<Vec<_>>();
            let mut counter = ptr::null_mut();
            let status = unsafe { PdhAddEnglishCounterW(query.0, wide.as_ptr(), 0, &mut counter) };
            match status {
                0 => counters.push((metric, counter)),
                PDH_CSTATUS_NO_COUNTER | PDH_CSTATUS_NO_OBJECT => continue,
                _ => return Err(format!("{path}: 0x{status:08x}")),
            }
        }
        if counters.is_empty() {
            return Err("No GPU performance counters available".into());
        }
        Ok(Self {
            query,
            counters,
            devices,
            buffer: Vec::new(),
            primed: false,
        })
    }

    pub fn sample(&mut self) -> Result<Vec<Adapter>, String> {
        let status = unsafe { PdhCollectQueryData(self.query.0) };
        if status != 0 {
            self.primed = false;
            return Err(format!("PdhCollectQueryData: 0x{status:08x}"));
        }
        // Start with only static metadata so vanished instances leave no stale PIDs.
        let mut devices = self.devices.clone();
        let primed = std::mem::replace(&mut self.primed, true);
        for &(metric, counter) in &self.counters {
            if matches!(metric, Metric::Engine) && !primed {
                continue;
            }
            for item in read_counter(counter, &mut self.buffer)? {
                if item.szName.is_null()
                    || !matches!(
                        item.FmtValue.CStatus,
                        PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
                    )
                {
                    continue;
                }
                // Names are nul-terminated UTF-16 strings in the current array buffer.
                let name = unsafe { windows::core::PCWSTR(item.szName).to_string() };
                if let Ok(name) = name {
                    record(&mut devices, metric, &name, unsafe {
                        item.FmtValue.Anonymous.doubleValue
                    });
                }
            }
        }
        // Indirect displays can appear as additional DXGI adapters with
        // the same name and capacity but no matching WDDM instances.
        devices.retain(|d| d.dedicated.is_some() || d.shared.is_some() || !d.processes.is_empty());
        for device in &mut devices {
            device
                .engines
                .sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            device.busy = device.engines.first().map(|e| e.1);
        }
        Ok(devices)
    }
}

fn read_counter(
    counter: PDH_HCOUNTER,
    buffer: &mut Vec<PDH_FMT_COUNTERVALUE_ITEM_W>,
) -> Result<&[PDH_FMT_COUNTERVALUE_ITEM_W], String> {
    // PDH writes both the aligned item array and trailing names. Keep the
    // largest allocation across counters and ticks, resizing only on growth.
    let stride = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    for _ in 0..5 {
        let mut bytes = (buffer.len() * stride) as u32;
        let mut count = 0;
        let out = if buffer.is_empty() {
            ptr::null_mut()
        } else {
            buffer.as_mut_ptr()
        };
        let status = unsafe {
            PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, out)
        };
        match status {
            0 => return Ok(&buffer[..count as usize]),
            PDH_CSTATUS_NO_INSTANCE | PDH_INVALID_DATA | PDH_CSTATUS_INVALID_DATA | PDH_NO_DATA => {
                return Ok(&[]);
            }
            // When a nonempty buffer is too small the reported size may
            // be unreliable. Requery the size with a null buffer.
            PDH_MORE_DATA if !buffer.is_empty() => buffer.clear(),
            PDH_MORE_DATA if bytes as usize > buffer.len() * stride => {
                buffer.resize((bytes as usize).div_ceil(stride), Default::default());
            }
            _ => return Err(format!("PdhGetFormattedCounterArrayW: 0x{status:08x}")),
        }
    }
    Err("PdhGetFormattedCounterArrayW: instance array kept growing".into())
}

fn record(devices: &mut [Adapter], metric: Metric, instance: &str, value: f64) {
    if !value.is_finite() || value < 0.0 {
        return;
    }
    let (pid, instance) = match instance.strip_prefix("pid_") {
        Some(rest) => {
            let Some((pid, name)) = rest.split_once('_') else {
                return;
            };
            let Ok(pid) = pid.parse::<u32>() else { return };
            (Some(pid), name)
        }
        None => (None, instance),
    };
    let Some((id, suffix)) = instance.split_once("_phys_") else {
        return;
    };
    let Some(device) = devices.iter_mut().find(|d| d.id.eq_ignore_ascii_case(id)) else {
        return;
    };
    let add = |total: &mut Option<u64>| {
        *total = Some(total.unwrap_or_default().saturating_add(value as u64));
    };
    match (metric, pid) {
        (Metric::Dedicated, None) => add(&mut device.dedicated),
        (Metric::Shared, None) => add(&mut device.shared),
        (Metric::ProcessDedicated, Some(pid)) => {
            add(&mut device.processes.entry(pid).or_default().dedicated)
        }
        (Metric::ProcessShared, Some(pid)) => {
            add(&mut device.processes.entry(pid).or_default().shared)
        }
        (Metric::Engine, Some(pid)) => {
            let Some((physical, engine)) = suffix.split_once("_eng_") else {
                return;
            };
            let Some((index, kind)) = engine.split_once("_engtype_") else {
                return;
            };
            let label = if physical == "0" {
                format!("{kind} #{index}")
            } else {
                format!("{kind} #{physical}.{index}")
            };
            let usage = value.min(100.0) as f32;
            // Sum processes on each engine. Concurrent engines overlap in
            // time, so adapter and process totals use their busiest engine.
            if let Some((_, sum)) = device.engines.iter_mut().find(|e| e.0 == label) {
                *sum = (*sum + usage).min(100.0);
            } else {
                device.engines.push((label, usage));
            }
            let process = device.processes.entry(pid).or_default();
            process.busy = Some(process.busy.unwrap_or_default().max(usage));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_engines_and_processes() {
        let mut devices = [Adapter {
            id: "luid_0x00000000_0x0abc".into(),
            ..Default::default()
        }];
        let mut engine = |pid, phys, index, value| {
            record(
                &mut devices,
                Metric::Engine,
                &format!("pid_{pid}_luid_0x00000000_0x0ABC_phys_{phys}_eng_{index}_engtype_3D"),
                value,
            );
        };
        engine(2, 0, 0, 70.);
        engine(3, 0, 0, 45.);
        engine(2, 0, 1, 80.);
        engine(3, 1, 0, 0.);
        engine(4, 0, 0, f64::NAN);
        assert_eq!(
            devices[0].engines,
            [
                ("3D #0".into(), 100.),
                ("3D #1".into(), 80.),
                ("3D #1.0".into(), 0.)
            ]
        );
        assert_eq!(devices[0].processes.len(), 2);
        assert_eq!(devices[0].processes[&2].busy, Some(80.));
        assert_eq!(devices[0].processes[&3].busy, Some(45.));
    }

    #[test]
    fn adapter_gauges_are_separate_from_process_charges() {
        let mut devices = ["a", "b"].map(|id| Adapter {
            id: id.into(),
            ..Default::default()
        });
        record(&mut devices, Metric::Dedicated, "a_phys_0", 25.);
        record(&mut devices, Metric::Dedicated, "a_phys_1", 20.);
        record(&mut devices, Metric::Shared, "a_phys_0", -1.);
        record(&mut devices, Metric::Shared, "b_phys_0", 0.);
        record(
            &mut devices,
            Metric::ProcessDedicated,
            "pid_3_a_phys_0",
            10.,
        );
        record(&mut devices, Metric::ProcessShared, "pid_3_b_phys_0", 20.);
        assert_eq!(devices[0].dedicated, Some(45));
        assert_eq!(devices[0].shared, None);
        assert_eq!(devices[1].shared, Some(0));
        assert_eq!(devices[0].processes[&3].dedicated, Some(10));
        assert_eq!(devices[1].processes[&3].shared, Some(20));
    }

    #[test]
    #[ignore = "requires a live Windows GPU with WDDM performance counters"]
    fn live_gpu() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut sampler = GpuSampler::new().unwrap();
        println!("init {:?}", start.elapsed());
        let warmup = sampler.sample().unwrap();
        assert!(warmup.iter().all(|d| d.busy.is_none()));
        println!("init + warmup {:?}", start.elapsed());
        let mut timings = Vec::new();
        for i in 0..10 {
            std::thread::sleep(Duration::from_millis(500));
            let tick = Instant::now();
            let devices = sampler.sample().unwrap();
            timings.push(tick.elapsed());
            if i == 0 || i == 9 {
                for d in &devices {
                    println!(
                        "{} {} {:?}/{:?} shared {:?} busy {:?} engines {} top {:?} processes {} (busy {}, memory {})",
                        d.id,
                        d.name,
                        d.dedicated,
                        d.capacity,
                        d.shared,
                        d.busy,
                        d.engines.len(),
                        d.engines.first(),
                        d.processes.len(),
                        d.processes.values().filter(|p| p.busy.is_some()).count(),
                        d.processes
                            .values()
                            .filter(|p| p.dedicated.is_some() && p.shared.is_some())
                            .count()
                    );
                }
            }
            assert!(
                devices
                    .iter()
                    .any(|d| d.busy.is_some() && d.dedicated.is_some() && d.shared.is_some())
            );
            assert!(
                devices
                    .iter()
                    .filter_map(|d| d.busy)
                    .all(|b| (0.0..=100.0).contains(&b))
            );
        }
        timings.sort();
        println!("sample times {timings:?}");
    }
}
