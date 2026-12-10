//! The Mac the performance numbers are measured on (`PerfOverview.machine`): chip, memory and macOS.
//! Read once at boot from `sysctl`; a value that cannot be read leaves the profile unset rather than
//! guessing (the Performance subtitle then shows no machine).

use noter_protocol::model::MachineProfile;

/// Builds the profile from the raw `sysctl` values. Memory is rounded to whole GiB; a missing or
/// empty value yields no profile.
pub fn profile(chip: &str, mem_bytes: &str, os: &str) -> Option<MachineProfile> {
    let (chip, os) = (chip.trim(), os.trim());
    let bytes: u64 = mem_bytes.trim().parse().ok()?;
    if chip.is_empty() || os.is_empty() || bytes == 0 {
        return None;
    }
    Some(MachineProfile {
        chip: chip.into(),
        memory_gb: (bytes as f64 / (1u64 << 30) as f64).round() as u32,
        os_version: format!("macOS {os}"),
    })
}

fn sysctl(name: &str) -> Option<String> {
    let out = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", name])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// This Mac's profile, or `None` when `sysctl` cannot tell.
pub fn read() -> Option<MachineProfile> {
    profile(
        &sysctl("machdep.cpu.brand_string")?,
        &sysctl("hw.memsize")?,
        &sysctl("kern.osproductversion")?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_rounds_memory_to_gib_and_names_macos() {
        let p = profile("Apple M3 Pro\n", "38654705664\n", "15.1\n").unwrap();
        assert_eq!(
            (p.chip.as_str(), p.memory_gb, p.os_version.as_str()),
            ("Apple M3 Pro", 36, "macOS 15.1")
        );
    }

    #[test]
    fn an_unreadable_value_leaves_no_profile() {
        assert!(profile("", "17179869184", "15.1").is_none());
        assert!(profile("Apple M3", "not a number", "15.1").is_none());
        assert!(profile("Apple M3", "0", "15.1").is_none());
        assert!(profile("Apple M3", "17179869184", " ").is_none());
    }

    #[test]
    fn this_mac_reports_a_profile() {
        let p = read().expect("sysctl answers on macOS");
        assert!(p.memory_gb > 0 && p.os_version.starts_with("macOS "));
    }
}
