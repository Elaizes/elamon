//! Small readers for /sys and /proc files: hwmon sensors, batteries, power settings.

use std::fs;
use std::path::{Path, PathBuf};

use crate::model::{r1, Battery, Fan, Power, Temp};

pub fn read(path: impl AsRef<Path>) -> Option<String> {
	let s = fs::read_to_string(path).ok()?;
	let s = s.trim();
	(!s.is_empty()).then(|| s.to_string())
}

pub fn read_num<T: std::str::FromStr>(path: impl AsRef<Path>) -> Option<T> {
	read(path)?.parse().ok()
}

/// Last component of a symlink's target, like the driver name behind device/driver.
pub fn link_name(path: impl AsRef<Path>) -> Option<String> {
	Some(fs::read_link(path).ok()?.file_name()?.to_string_lossy().into_owned())
}

pub fn dir_entries(path: impl AsRef<Path>) -> Vec<(String, PathBuf)> {
	let Ok(rd) = fs::read_dir(path) else { return Vec::new() };
	let mut v: Vec<_> = rd
		.flatten()
		.map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
		.collect();
	v.sort_by(|a, b| natural_cmp(&a.0, &b.0));
	v
}

/// "temp10" after "temp2", "nvme10n1" after "nvme2n1": runs of digits compare as numbers.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
	fn run(s: &str) -> (bool, &str, &str) {
		let digits = s.starts_with(|c: char| c.is_ascii_digit());
		let end = s.find(|c: char| c.is_ascii_digit() != digits).unwrap_or(s.len());
		(digits, &s[..end], &s[end..])
	}
	let (mut x, mut y) = (a, b);
	while !x.is_empty() && !y.is_empty() {
		let ((xd, xr, xrest), (yd, yr, yrest)) = (run(x), run(y));
		let order = if xd && yd {
			let (xn, yn) = (xr.trim_start_matches('0'), yr.trim_start_matches('0'));
			xn.len().cmp(&yn.len()).then(xn.cmp(yn))
		} else {
			xr.cmp(yr)
		};
		if order.is_ne() {
			return order;
		}
		(x, y) = (xrest, yrest);
	}
	x.len().cmp(&y.len()).then_with(|| a.cmp(b))
}

/// Runtime power state of a PCI device: "active", "suspended", ... Reading it never wakes the device.
pub fn runtime_status(device: &Path) -> Option<String> {
	read(device.join("power/runtime_status"))
}

#[derive(Clone, Default)]
pub struct Sensors {
	pub temps: Vec<Temp>,
	pub fans: Vec<Fan>,
	pub cpu_temp: Option<f32>,
}

/// Where each hwmon reading lives, found once: labels and limits don't change, and every
/// sysfs read costs something (some are ACPI calls or commands sent to a disk).
pub struct SensorSet {
	temps: Vec<(PathBuf, Option<PathBuf>, Temp)>,
	fans: Vec<(PathBuf, Fan)>,
}

/// The chip of SATA and SAS disks' sensors: each read is a command sent to the disk, so they are
/// read only while a client looks or a rule wants them (G15).
pub const DRIVETEMP: &str = "drivetemp";

impl SensorSet {
	/// The sensors there are now; what `before` found of a disk's is taken as it was, not asked again.
	pub fn scan(before: Option<&SensorSet>) -> Self {
		let mut temps: Vec<(PathBuf, Option<PathBuf>, Temp)> = Vec::new();
		let mut fans = Vec::new();
		for (_, hw) in dir_entries("/sys/class/hwmon") {
			let Some(chip) = read(hw.join("name")) else { continue };
			let device = fs::canonicalize(hw.join("device")).ok();
			let kind = chip_kind(&chip, device.as_deref());
			let model = device.as_ref().and_then(|d| read(d.join("model")));
			for (file, path) in dir_entries(&hw) {
				if let Some(n) = file.strip_prefix("temp").and_then(|s| s.strip_suffix("_input")) {
					let known = before.filter(|_| chip == DRIVETEMP).and_then(|b| b.temps.iter().find(|(p, ..)| *p == path));
					if let Some((_, _, t)) = known {
						temps.push((path, device.clone(), t.clone()));
						continue;
					}
					let label = read(hw.join(format!("temp{n}_label"))).unwrap_or_else(|| format!("temp{n}"));
					let limit = |suffix: &str| {
						read_num::<i64>(hw.join(format!("temp{n}_{suffix}")))
							.map(|m| m as f32 / 1000.0)
							.filter(|v| *v > 0.0 && *v < 200.0)
					};
					let temp = Temp {
						key: String::new(),
						chip: chip.clone(),
						kind,
						device: model.clone(),
						label,
						value: 0.0,
						high: limit("max"),
						crit: limit("crit"),
					};
					temps.push((path, device.clone(), temp));
				} else if let Some(n) = file.strip_prefix("fan").and_then(|s| s.strip_suffix("_input")) {
					let label = read(hw.join(format!("fan{n}_label"))).unwrap_or_else(|| format!("fan{n}"));
					fans.push((path, Fan { chip: chip.clone(), label, rpm: 0 }));
				}
			}
		}
		SensorSet { temps: keyed(temps), fans }
	}

	/// GPUs read their own hwmon chips (amdgpu); those are skipped while that GPU sleeps,
	/// since reading them would wake it. A disk's (`drivetemp`) are read only with `drives`; else
	/// they are as `last` had them.
	pub fn read(&self, sleeping_devices: &[PathBuf], drives: bool, last: &Sensors) -> Sensors {
		let mut temps = Vec::new();
		let mut cpu_temp = None;
		let mut cpu_fallback = None;
		for (path, device, t) in &self.temps {
			if let Some(dev) = device
				&& sleeping_devices.iter().any(|s| dev.starts_with(s))
			{
				continue;
			}
			if t.chip == DRIVETEMP && !drives {
				temps.extend(last.temps.iter().find(|l| l.key == t.key).cloned());
				continue;
			}
			let Some(milli) = read_num::<i64>(path) else { continue };
			let value = milli as f32 / 1000.0;
			// Disconnected thermistors read as -273 or 0; nothing on a running machine is that cold.
			if value <= 0.0 || value > 200.0 {
				continue;
			}
			if t.kind == "cpu" {
				let l = t.label.to_ascii_lowercase();
				if l.starts_with("package") || l == "tctl" || l == "tdie" || l == "cpu" {
					cpu_temp.get_or_insert(value);
				}
				cpu_fallback.get_or_insert(value);
			}
			temps.push(Temp { value: r1(value), ..t.clone() });
		}
		let fans = self
			.fans
			.iter()
			.filter_map(|(path, f)| Some(Fan { rpm: read_num(path)?, ..f.clone() }))
			.collect();
		// Without a CPU hwmon chip, ACPI's thermal zone tracks the CPU on most laptops.
		let cpu_temp = cpu_temp.or(cpu_fallback).or_else(|| {
			temps.iter().find(|t| t.chip == "acpitz" || t.chip == "x86_pkg_temp").map(|t| t.value)
		});
		Sensors { temps, fans, cpu_temp: cpu_temp.map(r1) }
	}
}

/// The sensors with their keys, given among every one found, read later or not (G165).
fn keyed(mut temps: Vec<(PathBuf, Option<PathBuf>, Temp)>) -> Vec<(PathBuf, Option<PathBuf>, Temp)> {
	let mut keys = crate::values::Keys::default();
	for (_, _, t) in &mut temps {
		t.key = keys.take(crate::values::temp_base(&t.chip, &t.label));
	}
	temps
}

fn chip_kind(chip: &str, device: Option<&Path>) -> &'static str {
	match chip {
		"coretemp" | "k10temp" | "zenpower" | "cpu_thermal" | "x86_pkg_temp" | "cpu" => "cpu",
		"amdgpu" | "radeon" | "nouveau" | "i915" | "xe" => "gpu",
		"nvme" | "drivetemp" => "storage",
		"acpitz" | "pch_cannonlake" | "pch_skylake" | "pch_cometlake" | "pch_tigerlake" => "board",
		c if c.starts_with("BAT") => "battery",
		c if c.starts_with("iwlwifi") || c.starts_with("mt7") || c.starts_with("ath") || c.starts_with("rtw") => {
			"wireless"
		}
		c if c.starts_with("pch_") => "board",
		_ => {
			let class = device.and_then(|d| read(d.join("class")));
			match class.as_deref() {
				Some(c) if c.starts_with("0x03") => "gpu",
				Some(c) if c.starts_with("0x01") => "storage",
				Some(c) if c.starts_with("0x0280") => "wireless",
				_ => "other",
			}
		}
	}
}

pub fn battery() -> Option<Battery> {
	for (name, dir) in dir_entries("/sys/class/power_supply") {
		if read(dir.join("type")).as_deref() != Some("Battery") || read(dir.join("scope")).as_deref() == Some("Device") {
			continue;
		}
		if read_num::<u8>(dir.join("present")) == Some(0) {
			continue;
		}
		let num = |f: &str| read_num::<f64>(dir.join(f));
		let volts = num("voltage_now").map(|v| v / 1e6);
		// Firmware reports either energy (µWh) or charge (µAh); charge × voltage gives energy.
		let energy = |e: &str, c: &str| num(e).map(|v| v / 1e6).or_else(|| Some(num(c)? / 1e6 * volts?));
		let energy_now = energy("energy_now", "charge_now");
		let energy_full = energy("energy_full", "charge_full");
		let energy_design = energy("energy_full_design", "charge_full_design");
		let power = num("power_now")
			.map(|p| p / 1e6)
			.or_else(|| Some(num("current_now")?.abs() / 1e6 * volts?))
			.map(|p| p.abs());
		let status = read(dir.join("status")).unwrap_or_default().to_ascii_lowercase().replace(' ', "_");
		let percent = num("capacity").or_else(|| Some(energy_now? / energy_full? * 100.0));
		let time_left = match (status.as_str(), power, energy_now, energy_full) {
			(_, Some(p), _, _) if p < 0.1 => None,
			("discharging", Some(p), Some(now), _) => Some(now / p * 3600.0),
			("charging", Some(p), Some(now), Some(full)) if full > now => Some((full - now) / p * 3600.0),
			_ => None,
		};
		return Some(Battery {
			name,
			model: read(dir.join("model_name")),
			percent: percent.map(|p| r1(p as f32)),
			status: if status.is_empty() { "unknown".into() } else { status },
			power: power.map(|p| r1(p as f32)),
			energy_now: energy_now.map(|e| r1(e as f32)),
			energy_full: energy_full.map(|e| r1(e as f32)),
			energy_design: energy_design.map(|e| r1(e as f32)),
			cycles: read_num::<u32>(dir.join("cycle_count")).filter(|c| *c > 0),
			time_left: time_left.map(|s| s as u64),
		});
	}
	None
}

pub fn power() -> Power {
	let mut on_ac = None;
	for (_, dir) in dir_entries("/sys/class/power_supply") {
		if read(dir.join("type")).as_deref() == Some("Mains") {
			let online = read_num::<u8>(dir.join("online")) == Some(1);
			on_ac = Some(on_ac.unwrap_or(false) || online);
		}
	}
	let cpufreq = Path::new("/sys/devices/system/cpu/cpu0/cpufreq");
	Power {
		on_ac,
		profile: read("/sys/firmware/acpi/platform_profile"),
		profiles: read("/sys/firmware/acpi/platform_profile_choices")
			.map(|s| s.split_whitespace().map(String::from).collect())
			.unwrap_or_default(),
		governor: read(cpufreq.join("scaling_governor")),
		epp: read(cpufreq.join("energy_performance_preference")),
		ppd_profile: None,
		ppd_profiles: Vec::new(),
	}
}

/// Pretty name of the distribution from os-release.
pub fn os_name() -> Option<String> {
	let text = fs::read_to_string("/etc/os-release").or_else(|_| fs::read_to_string("/usr/lib/os-release")).ok()?;
	let get = |key: &str| {
		text.lines()
			.find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
			.map(|v| v.trim_matches('"').to_string())
	};
	get("PRETTY_NAME").or_else(|| get("NAME"))
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::cmp::Ordering::*;

	fn sensor(dir: &Path, name: &str, chip: &str, label: &str, device: &str, milli: i64) -> (PathBuf, Option<PathBuf>, Temp) {
		let path = dir.join(name);
		fs::write(&path, format!("{milli}\n")).unwrap();
		let t = Temp { key: String::new(), chip: chip.into(), kind: "other", device: None, label: label.into(), value: 0.0, high: None, crit: None };
		(path, Some(PathBuf::from(device)), t)
	}

	#[test]
	fn a_sensor_not_read_moves_no_other_s_key_and_a_disk_s_is_read_only_when_wanted() {
		let dir = std::env::temp_dir().join(format!("elamond-sensors-{}", std::process::id()));
		fs::create_dir_all(&dir).unwrap();
		// G165: two amdgpu cards; the first asleep, the second keeps its own key.
		let set = SensorSet {
			temps: keyed(vec![
				sensor(&dir, "a", "amdgpu", "edge", "/sys/devices/gpu0", 40_000),
				sensor(&dir, "b", "amdgpu", "edge", "/sys/devices/gpu1", 50_000),
				sensor(&dir, "c", DRIVETEMP, "", "/sys/devices/sda", 30_000),
			]),
			fans: Vec::new(),
		};
		let keys = |s: &Sensors| s.temps.iter().map(|t| (t.key.clone(), t.value)).collect::<Vec<_>>();
		let all = set.read(&[], true, &Sensors::default());
		assert_eq!(keys(&all), [("amdgpu_edge".into(), 40.0), ("amdgpu_edge2".into(), 50.0), ("drivetemp".into(), 30.0)]);
		let asleep = set.read(&[PathBuf::from("/sys/devices/gpu0")], true, &all);
		assert_eq!(keys(&asleep), [("amdgpu_edge2".into(), 50.0), ("drivetemp".into(), 30.0)]);
		// G15: the disk's sensor isn't read without `drives`: what was read last stays.
		fs::write(dir.join("c"), "35000\n").unwrap();
		assert_eq!(keys(&set.read(&[], false, &all))[2], ("drivetemp".into(), 30.0));
		assert_eq!(keys(&set.read(&[], false, &Sensors::default())).len(), 2);
		assert_eq!(keys(&set.read(&[], true, &all))[2], ("drivetemp".into(), 35.0));
		fs::remove_dir_all(&dir).unwrap();
	}

	#[test]
	fn numbers_in_names_sort_as_numbers() {
		assert_eq!(natural_cmp("temp2", "temp10"), Less);
		assert_eq!(natural_cmp("card10", "card2"), Greater);
		assert_eq!(natural_cmp("hwmon3", "hwmon3"), Equal);
		assert_eq!(natural_cmp("fan", "fan1"), Less);
		assert_eq!(natural_cmp("eno1", "wlan0"), Less);
		let mut v = ["nvme10n1", "nvme0n1", "nvme2n1"];
		v.sort_by(|a, b| natural_cmp(a, b));
		assert_eq!(v, ["nvme0n1", "nvme2n1", "nvme10n1"]);
	}
}
