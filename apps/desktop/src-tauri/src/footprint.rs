//! The ten-second footprint sample during capture (`Footprint` in noter-core): the app and its
//! child processes (the engine, a local model) summed from `ps`, and macOS's thermal state. A
//! reading that cannot be taken is `None`, so nothing is recorded rather than a zero.

use noter_core::{Footprint, FootprintSample};
use objc2_foundation::NSProcessInfo;

pub struct MacFootprint {
    pid: u32,
}

impl MacFootprint {
    pub fn new() -> Self {
        Self {
            pid: std::process::id(),
        }
    }
}

/// Memory (MB) and CPU (%) of `root` and every descendant, from `ps -A -o pid=,ppid=,rss=,pcpu=`.
pub fn tree_usage(ps: &str, root: u32) -> Option<(f64, f64)> {
    let rows: Vec<(u32, u32, f64, f64)> = ps
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            Some((
                f.next()?.parse().ok()?,
                f.next()?.parse().ok()?,
                f.next()?.parse().ok()?,
                f.next()?.parse().ok()?,
            ))
        })
        .collect();
    let mut in_tree = vec![root];
    loop {
        let more: Vec<u32> = rows
            .iter()
            .filter(|r| in_tree.contains(&r.1) && !in_tree.contains(&r.0))
            .map(|r| r.0)
            .collect();
        if more.is_empty() {
            break;
        }
        in_tree.extend(more);
    }
    let mine: Vec<_> = rows.iter().filter(|r| in_tree.contains(&r.0)).collect();
    if mine.is_empty() {
        return None;
    }
    let kb: f64 = mine.iter().map(|r| r.2).sum();
    Some((kb / 1024.0, mine.iter().map(|r| r.3).sum()))
}

impl Footprint for MacFootprint {
    fn sample(&self) -> Option<FootprintSample> {
        let out = std::process::Command::new("/bin/ps")
            .args(["-A", "-o", "pid=,ppid=,rss=,pcpu="])
            .output()
            .ok()?;
        let (memory_mb, cpu_percent) = tree_usage(&String::from_utf8_lossy(&out.stdout), self.pid)?;
        // NSProcessInfoThermalState: nominal 0, fair 1, serious 2, critical 3.
        let thermal = NSProcessInfo::processInfo().thermalState().0 as u8;
        Some(FootprintSample {
            memory_mb,
            cpu_percent,
            thermal,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PS: &str = "  1     0  1000  0.5\n 10     1  2048  1.5\n 11    10  4096  2.5\n 12    11   512  0.0\n 20     1  9999 50.0\n";

    #[test]
    fn the_tree_sums_the_app_and_its_descendants_only() {
        let (mb, cpu) = tree_usage(PS, 10).unwrap();
        assert_eq!(mb, (2048.0 + 4096.0 + 512.0) / 1024.0);
        assert_eq!(cpu, 4.0);
    }

    #[test]
    fn an_unknown_process_has_no_reading() {
        assert!(tree_usage(PS, 999).is_none());
        assert!(tree_usage("garbage\n", 1).is_none());
    }

    /// The scripted stand-in for the 90-minute capture (owner run: issue 1529): the sampler's own
    /// readings over a short capture stay inside the PRD footprint targets, 4 GB without a local
    /// model and 8 GB with it, and every reading is real (never a recorded zero).
    #[test]
    fn a_short_scripted_capture_stays_inside_the_prd_footprint_budgets() {
        let footprint = MacFootprint::new();
        let mut peak: f64 = 0.0;
        for _ in 0..6 {
            let s = footprint.sample().expect("ps answers on macOS");
            assert!(s.memory_mb > 0.0 && s.thermal <= 3);
            peak = peak.max(s.memory_mb);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(peak < 4_096.0, "no local LLM: {peak} MB");
        assert!(peak < 8_192.0, "with the local LLM: {peak} MB");
    }

    #[test]
    fn this_process_reports_memory_and_a_thermal_state() {
        let s = MacFootprint::new().sample().expect("ps answers on macOS");
        assert!(s.memory_mb > 0.0 && s.thermal <= 3);
    }
}
