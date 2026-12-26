use super::*;

impl Performance {
    pub(crate) fn fixture() -> Self {
        const MIB: u64 = 1 << 20;
        let mut view = Self {
            fixture: true,
            ..Self::default()
        };
        let now = Instant::now();
        let names = [
            "studio.exe",
            "chrome.exe",
            "encoder.exe",
            "dwm.exe",
            "code.exe",
            "explorer.exe",
            "chrome.exe",
            "search.exe",
            "terminal.exe",
            "audio.exe",
            "services.exe",
            "notes.exe",
        ];
        let cpu = [12.6, 6.7, 4.3, 2.6, 2.2, 1.5, 1.2, 0.8, 0.6, 0.2, 0.2, 0.1];
        let sample = CpuSample {
            name: "AMD Ryzen 7 5800H with Radeon Graphics".into(),
            busy: Some(34.7),
            cores: vec![
                27., 35., 14., 41., 72., 39., 12., 32., 58., 43., 15., 26., 21., 68., 32., 20.,
            ],
            processes: names
                .iter()
                .enumerate()
                .map(|(i, n)| CpuProcess {
                    pid: 2400 + i as u32,
                    name: n.to_string(),
                    busy: Some(cpu[i]),
                })
                .collect(),
        };
        view.set_cpu(now, Ok(sample));
        let cards = (0..2)
            .map(|i| {
                let mut card = Adapter {
                    id: format!("gpu{i}"),
                    name: [
                        "NVIDIA GeForce RTX 3050 Ti Laptop GPU",
                        "AMD Radeon Graphics",
                    ][i]
                        .into(),
                    busy: Some([61.2, 17.8][i]),
                    dedicated: Some([2752, 462][i] * MIB),
                    capacity: Some([4096, 1024][i] * MIB),
                    shared: Some([380, 755][i] * MIB),
                    engines: vec![
                        ("3D #0".into(), [61.2, 17.8][i]),
                        ("Video Encode #3".into(), 13.3),
                        ("Copy #1".into(), 6.8),
                        ("Compute #4".into(), 3.1),
                        ("Video Decode #2".into(), 2.0),
                        ("Copy #5".into(), 0.),
                    ],
                    ..Default::default()
                };
                for (j, n) in [1050, 239, 856, 192, 115, 36, 84].into_iter().enumerate() {
                    card.processes.insert(
                        2400 + j as u32,
                        GpuProcess {
                            busy: Some(if i == 0 {
                                [23.7, 6.8, 31.4, 3.1, 0.8, 1.4, 0.3][j]
                            } else {
                                [0.1, 1.4, 0., 14.1, 0.8, 0.9, 0.5][j]
                            }),
                            dedicated: Some(n * MIB / if i == 0 { 1 } else { 7 }),
                            shared: Some([26, 71, 33, 95, 18, 3, 24][j] * MIB),
                        },
                    );
                }
                card
            })
            .collect();
        view.set_gpu(now, Ok(cards));
        let [gpu, mem] = view.gpu_history.get_mut("gpu0").unwrap();
        for (i, s) in [&mut view.cpu_history, gpu, mem].into_iter().enumerate() {
            let last = s.pop_back().unwrap();
            for tick in 0..120 {
                let v = tick as f32;
                let wave = 0.48 * (v * 0.115 + i as f32).sin()
                    + 0.26 * (v * 0.57).cos()
                    + 0.19 * (v * 2.73).sin();
                let value = match i {
                    0 => 32. + wave * 21.,
                    1 => 51. + wave * 28.,
                    _ => (2000. + wave * 64. + (v / 30.).floor() * 240.) * MIB as f32,
                };
                s.push_back((now - Duration::from_millis(500 * (120 - tick)), value));
            }
            s.push_back(last);
        }
        for s in view.gpu_history.get_mut("gpu1").unwrap() {
            let last = s.pop_back().unwrap();
            for tick in 0..120 {
                let value = last.1
                    * (0.82
                        + 0.14 * (tick as f32 * 0.12).sin()
                        + 0.04 * (tick as f32 * 0.77).cos());
                s.push_back((now - Duration::from_millis(500 * (120 - tick)), value));
            }
            s.push_back(last);
        }
        view
    }

    pub(crate) fn loading() -> Self {
        Self {
            fixture: true,
            ..Self::default()
        }
    }
    pub(crate) fn fail_gpu(&mut self) {
        self.set_gpu(
            Instant::now(),
            Err(local(
                "GPU 性能计数器不可用",
                "GPU performance counters unavailable",
            )
            .to_owned()),
        );
    }
    pub(crate) fn running(&self) -> bool {
        self.workers.is_some()
    }
    pub(crate) fn assert_top(&self, expected: u32) {
        assert_eq!(self.cpu.processes[self.indices[0]].pid, expected);
    }
    pub(crate) fn check_live(&self) {
        assert_eq!(self.error, [None, None]);
        assert!(self.cpu.busy.is_some_and(|v| (0.0..=100.).contains(&v)));
        assert!(
            !self.cpu.cores.is_empty() && self.cpu.cores.iter().all(|v| (0.0..=100.).contains(v))
        );
        assert!(self
            .cpu
            .processes
            .iter()
            .any(|p| p.busy.is_some_and(|v| v > 0.)));
        assert!(self
            .cpu
            .processes
            .iter()
            .all(|p| p.name == local("进程", "Process")));
        assert!(self
            .devices
            .iter()
            .any(|g| g.busy.is_some() && g.dedicated.is_some()));
        println!(
            "Live CPU {:?}, {} logical processors, {} processes",
            self.cpu.busy,
            self.cpu.cores.len(),
            self.cpu.processes.len()
        );
        for card in &self.devices {
            println!(
                "{}: busy {:?}, dedicated {:?}/{:?}, shared {:?}, engines {}, processes {}",
                card.name,
                card.busy,
                card.dedicated,
                card.capacity,
                card.shared,
                card.engines.len(),
                card.processes.len()
            );
        }
        let mut share = 0.;
        for (i, m) in self.measures.iter().enumerate() {
            assert!(
                m.len() >= if i == 0 { 12 } else { 6 },
                "insufficient samples: {}",
                m.len()
            );
            let start = m[0];
            let end = *m.last().unwrap();
            let secs = (end.0 - start.0).as_secs_f64();
            let interval = secs * 1000. / (m.len() - 1) as f64;
            let cpu_ms = (end.1 - start.1) as f64 / 1000.;
            share += cpu_ms / 10. / secs / self.cpu.cores.len() as f64;
            let mut elapsed: Vec<_> = m
                .iter()
                .skip(1)
                .map(|m| m.2.as_secs_f64() * 1000.)
                .collect();
            elapsed.sort_by(f64::total_cmp);
            println!("{}: {} readings, mean interval {interval:.1} ms, median {:.3} ms, max {:.3} ms, worker CPU {cpu_ms:.2} ms / {secs:.2} s",["CPU","GPU"][i],m.len(),elapsed[elapsed.len()/2],elapsed.last().unwrap());
            assert!(
                interval < if i == 0 { 450. } else { 850. },
                "sampling lag: {interval} ms"
            );
        }
        println!("Combined polling threads: {share:.3}% of total CPU (excludes graphics and initialization)");
    }
}
