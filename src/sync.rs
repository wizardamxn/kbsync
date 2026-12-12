//! The sync engine: runs on its own thread, steered by the atomics below from the tray.

use crate::{
    capture::{Capture, COLS, ROWS},
    kb::{self, Kb, Profile, CUSTOM_MODE, SLOTS},
};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::SeqCst},
    thread::sleep,
    time::{Duration, Instant},
};

pub static STOP: AtomicBool = AtomicBool::new(false);
pub static PAUSED: AtomicBool = AtomicBool::new(false);
pub static BRIGHT: AtomicU32 = AtomicU32::new(100); // percent
pub static STATUS: AtomicU8 = AtomicU8::new(ST_WAITING);

pub const ST_WAITING: u8 = 0; // no keyboard on the cable
pub const ST_SYNCING: u8 = 1;
pub const ST_PAUSED: u8 = 2;
pub const ST_NO_SCREEN: u8 = 3; // capture unavailable (still sending the last frame)

/// Live frames expire after <1 s, so a still screen is re-sent this often.
const KEEPALIVE: Duration = Duration::from_millis(100);

#[derive(Clone)]
pub struct Cfg {
    pub fps: f64,
    pub monitor: usize,
    pub sat: f32,
    pub gamma: f32,
    pub smooth: f32,
    pub bright: u32,
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default()
}

impl Cfg {
    /// Defaults, then kbsync.ini next to the exe, then `--key value` command-line overrides.
    pub fn load() -> Cfg {
        let mut c = Cfg { fps: 30.0, monitor: 0, sat: 1.4, gamma: 1.6, smooth: 0.4, bright: 100 };
        let mut pairs: Vec<(String, String)> = std::fs::read_to_string(exe_dir().join("kbsync.ini"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
            .collect();
        let args: Vec<String> = std::env::args().skip(1).collect();
        for w in args.windows(2) {
            if let Some(k) = w[0].strip_prefix("--") {
                pairs.push((k.to_string(), w[1].clone()));
            }
        }
        for (k, v) in pairs {
            match k.as_str() {
                "fps" => c.fps = v.parse().unwrap_or(c.fps).clamp(1.0, 50.0),
                "monitor" => c.monitor = v.parse().unwrap_or(c.monitor),
                "sat" => c.sat = v.parse().unwrap_or(c.sat),
                "gamma" => c.gamma = v.parse().unwrap_or(c.gamma),
                "smooth" => c.smooth = v.parse().unwrap_or(c.smooth).clamp(0.0, 0.98),
                "bright" => c.bright = v.parse().unwrap_or(c.bright).min(100),
                _ => {}
            }
        }
        c
    }

    pub fn save(&self) {
        let s = format!(
            "fps={}\nmonitor={}\nsat={}\ngamma={}\nsmooth={}\nbright={}\n",
            self.fps, self.monitor, self.sat, self.gamma, self.smooth, self.bright
        );
        let _ = std::fs::write(exe_dir().join("kbsync.ini"), s);
    }
}

fn backup_path() -> PathBuf {
    exe_dir().join("profile-backup.bin")
}

/// Remember the user's effect, switch to Custom. When entering Custom we also blank the
/// stored colour buffer once (one flash write), so if streaming ever stops abruptly the
/// keyboard falls back to dark instead of whatever colours were stored last.
fn take_over(kb: &Kb) -> bool {
    let Some(mut p) = kb.read_profile() else { return false };
    if kb::mode_of(&p) == CUSTOM_MODE {
        return true;
    }
    let _ = std::fs::write(backup_path(), p);
    kb.store_colors_black();
    kb::set_mode(&mut p, CUSTOM_MODE);
    kb.write_profile(&p)
}

fn restore(kb: &Kb) {
    let saved: Option<Profile> = std::fs::read(backup_path()).ok().and_then(|v| v.try_into().ok());
    if let Some(p) = saved {
        if kb::mode_of(&p) != CUSTOM_MODE {
            kb.write_profile(&p);
        }
    }
}

fn grade(c: [f32; 3], cfg: &Cfg) -> [f32; 3] {
    let l = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    let mut o = [0.0; 3];
    for i in 0..3 {
        let v = (l + (c[i] - l) * cfg.sat).clamp(0.0, 255.0) / 255.0;
        o[i] = 255.0 * v.powf(cfg.gamma);
    }
    o
}

pub fn run(cfg: Cfg) {
    BRIGHT.store(cfg.bright, SeqCst);
    let interval = Duration::from_secs_f64(1.0 / cfg.fps);
    let mut kb: Option<Kb> = None;
    let mut cap: Option<Capture> = None;
    let mut cap_retry = Instant::now();
    let mut grid = [[0f32; 3]; COLS * ROWS];
    let mut target = [[0f32; 3]; SLOTS];
    let mut cur = [[0f32; 3]; SLOTS];
    let mut last: Option<[[u8; 3]; SLOTS]> = None;
    let mut last_send = Instant::now();
    let mut fails = 0;
    let mut next = Instant::now();

    while !STOP.load(SeqCst) {
        if PAUSED.load(SeqCst) {
            if let Some(k) = kb.take() {
                restore(&k);
            }
            STATUS.store(ST_PAUSED, SeqCst);
            sleep(Duration::from_millis(100));
            continue;
        }
        if kb.is_none() {
            match Kb::open() {
                Some(k) if take_over(&k) => {
                    kb = Some(k);
                    last = None;
                }
                _ => {
                    STATUS.store(ST_WAITING, SeqCst);
                    sleep(Duration::from_secs(1));
                    continue;
                }
            }
        }

        let now = Instant::now();
        if next > now {
            sleep(next - now);
        }
        next += interval;
        if next < Instant::now() {
            next = Instant::now() + interval;
        }

        // capture: a failure (lock screen, UAC, resolution change) never stops the keep-alive
        if cap.is_none() && Instant::now() >= cap_retry {
            cap = Capture::new(cfg.monitor).ok();
            cap_retry = Instant::now() + Duration::from_secs(1);
        }
        if let Some(c) = cap.as_mut() {
            match c.grab(&mut grid) {
                Ok(true) => {
                    for i in 0..COLS * ROWS {
                        target[i] = grade(grid[i], &cfg);
                    }
                }
                Ok(false) => {}
                Err(_) => {
                    if c.reset().is_err() {
                        cap = None;
                    }
                }
            }
        }
        STATUS.store(if cap.is_some() { ST_SYNCING } else { ST_NO_SCREEN }, SeqCst);

        let k = 1.0 - cfg.smooth;
        let b = BRIGHT.load(SeqCst) as f32 / 100.0;
        let mut out = [[0u8; 3]; SLOTS];
        for i in 0..SLOTS {
            for ch in 0..3 {
                cur[i][ch] += (target[i][ch] - cur[i][ch]) * k;
                out[i][ch] = (cur[i][ch] * b).round().clamp(0.0, 255.0) as u8;
            }
        }
        if last != Some(out) || last_send.elapsed() >= KEEPALIVE {
            if kb.as_ref().unwrap().live(&out) {
                last = Some(out);
                last_send = Instant::now();
                fails = 0;
            } else {
                fails += 1;
                if fails >= 15 {
                    kb = None; // unplugged or asleep: reconnect on the next pass
                    fails = 0;
                }
            }
        }
    }
    if let Some(k) = kb {
        restore(&k);
    }
}
