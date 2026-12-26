use osmcp_memory::{
    cpu::{CpuSample, CpuSampler},
    gpu::{Adapter, GpuSampler},
};
use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

pub(super) const CPU_MS: u64 = 250;
pub(super) const GPU_MS: u64 = 500;

pub(super) struct Reading<T> {
    pub at: Instant,
    pub result: Result<T, String>,
    #[cfg(test)]
    pub cpu_us: u64,
    #[cfg(test)]
    pub wall: Duration,
}

// One unread result at most. Dropping the receiver and stop handle wakes both
// a blocked producer and an idle worker, without waiting on the render thread.
pub(super) struct Feed<T> {
    pub readings: Receiver<Reading<T>>,
    _stop: Sender<()>,
}

#[cfg(test)]
fn thread_us() -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let mut times = [FILETIME::default(); 4];
    let [start, end, kernel, user] = &mut times;
    let value = |v: &FILETIME| ((v.dwHighDateTime as u64) << 32) | v.dwLowDateTime as u64;
    assert_ne!(
        unsafe { GetThreadTimes(GetCurrentThread(), start, end, kernel, user) },
        0
    );
    (value(kernel) + value(user)) / 10
}

fn feed<T: Send + 'static, S: 'static>(
    ctx: &eframe::egui::Context,
    name: &str,
    period: u64,
    init: fn() -> Result<S, String>,
    sample: fn(&mut S) -> Result<T, String>,
) -> Feed<T> {
    let (tx, readings) = mpsc::sync_channel(1);
    let (stop, wakeup) = mpsc::channel();
    let ctx = ctx.clone();
    let interval = Duration::from_millis(period);
    let sender = tx.clone();
    let repaint = ctx.clone();
    let worker = thread::Builder::new().name(name.into()).spawn(move || {
        let mut sampler = init();
        loop {
            let at = Instant::now();
            let result = match &mut sampler {
                Ok(s) => sample(s),
                Err(e) => Err(e.clone()),
            };
            let item = Reading {
                at,
                result,
                #[cfg(test)]
                cpu_us: thread_us(),
                #[cfg(test)]
                wall: at.elapsed(),
            };
            if tx.send(item).is_err() {
                break;
            }
            ctx.request_repaint();
            if sampler.is_err()
                || !matches!(
                    wakeup.recv_timeout(interval.saturating_sub(at.elapsed())),
                    Err(RecvTimeoutError::Timeout)
                )
            {
                break;
            }
        }
    });
    if let Err(e) = worker {
        let _ = sender.send(Reading {
            at: Instant::now(),
            result: Err(e.to_string()),
            #[cfg(test)]
            cpu_us: 0,
            #[cfg(test)]
            wall: Duration::ZERO,
        });
        repaint.request_repaint();
    }
    Feed {
        readings,
        _stop: stop,
    }
}

pub(super) struct Workers {
    pub cpu: Feed<CpuSample>,
    pub gpu: Feed<Vec<Adapter>>,
}
impl Workers {
    pub fn start(ctx: &eframe::egui::Context) -> Self {
        Self {
            cpu: feed(ctx, "performance-cpu", CPU_MS, CpuSampler::new, |s| {
                s.sample(true)
            }),
            gpu: feed(
                ctx,
                "performance-gpu",
                GPU_MS,
                GpuSampler::new,
                GpuSampler::sample,
            ),
        }
    }
}
