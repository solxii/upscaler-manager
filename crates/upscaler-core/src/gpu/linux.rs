// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Linux GPU detection via sysfs, lspci and pci.ids. Replaces Services/LinuxGpuDetectionService.cs.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use super::{GpuDetection, GpuInfo, GpuVendor};

const PCI_IDS_PATHS: [&str; 3] = [
    "/usr/share/hwdata/pci.ids",
    "/usr/share/misc/pci.ids",
    "/usr/share/pci.ids",
];

/// Detects GPUs from `/sys/class/drm`. The roots are fields so tests can point at a fixture.
#[derive(Debug, Clone)]
pub struct LinuxGpuDetector {
    drm_root: PathBuf,
    module_root: PathBuf,
    pci_ids_paths: Vec<PathBuf>,
    /// Whether to shell out to `lspci` and `nvidia-smi`.
    use_tools: bool,
}

impl Default for LinuxGpuDetector {
    fn default() -> Self {
        Self {
            drm_root: "/sys/class/drm".into(),
            module_root: "/sys/module".into(),
            pci_ids_paths: PCI_IDS_PATHS.iter().map(PathBuf::from).collect(),
            use_tools: true,
        }
    }
}

impl LinuxGpuDetector {
    /// A detector reading a fixture tree instead of the real system, with no external tools.
    pub fn with_roots(
        drm_root: PathBuf,
        module_root: PathBuf,
        pci_ids_paths: Vec<PathBuf>,
    ) -> Self {
        Self {
            drm_root,
            module_root,
            pci_ids_paths,
            use_tools: false,
        }
    }

    fn gpu_name(&self, device_path: &Path, vendor: GpuVendor) -> String {
        let vendor_raw = read_trim(&device_path.join("vendor")).unwrap_or_default();
        let device_raw = read_trim(&device_path.join("device")).unwrap_or_default();
        let short_vendor = short_hex(&vendor_raw);
        let short_device = short_hex(&device_raw);

        // 1. lspci (fastest, most accurate)
        if self.use_tools
            && let Some(line) = run_first_line(
                "lspci",
                &["-d", &format!("{short_vendor}:{short_device}"), "-mm"],
                Duration::from_secs(2),
            )
            && let Some(name) = parse_lspci_mm(&line)
        {
            return name;
        }

        // 2. Fallback: parse pci.ids directly (works without lspci installed)
        if let Some(name) = self.lookup_pci_ids(&short_vendor, &short_device) {
            return name;
        }

        match vendor {
            GpuVendor::Nvidia => "NVIDIA GPU",
            GpuVendor::Amd => "AMD GPU",
            GpuVendor::Intel => "Intel GPU",
            GpuVendor::Unknown => "Unknown GPU",
        }
        .to_string()
    }

    fn lookup_pci_ids(&self, vendor_id: &str, device_id: &str) -> Option<String> {
        let path = self.pci_ids_paths.iter().find(|p| p.is_file())?;
        let file = std::fs::File::open(path).ok()?;
        lookup_pci_ids_in(BufReader::new(file), vendor_id, device_id)
    }

    fn vram(&self, device_path: &Path, vendor: GpuVendor) -> u64 {
        // AMD exposes VRAM size directly via sysfs.
        if vendor == GpuVendor::Amd
            && let Some(v) = read_trim(&device_path.join("mem_info_vram_total"))
                .and_then(|t| t.parse::<u64>().ok())
        {
            return v;
        }
        // NVIDIA: nvidia-smi reports MiB.
        if vendor == GpuVendor::Nvidia
            && self.use_tools
            && let Some(mb) = run_first_line(
                "nvidia-smi",
                &["--query-gpu=memory.total", "--format=csv,noheader,nounits"],
                Duration::from_secs(3),
            )
            .and_then(|l| l.trim().parse::<u64>().ok())
        {
            return mb.saturating_mul(1024 * 1024);
        }
        0
    }

    fn driver_version(&self, vendor: GpuVendor) -> String {
        if vendor == GpuVendor::Nvidia
            && self.use_tools
            && let Some(l) = run_first_line(
                "nvidia-smi",
                &["--query-gpu=driver_version", "--format=csv,noheader"],
                Duration::from_secs(3),
            )
            && !l.trim().is_empty()
        {
            return l.trim().to_string();
        }
        let module = match vendor {
            GpuVendor::Amd => "amdgpu",
            GpuVendor::Intel => "i915",
            _ => return "Unknown".to_string(),
        };
        std::fs::read_to_string(self.module_root.join(module).join("version"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "Unknown".to_string())
    }
}

impl GpuDetection for LinuxGpuDetector {
    fn detect_gpus(&self) -> Vec<GpuInfo> {
        let Ok(rd) = std::fs::read_dir(&self.drm_root) else {
            return Vec::new();
        };
        // Only top-level cardN entries, not connectors (card0-DP-1); in numeric order.
        let mut cards: Vec<(u32, PathBuf)> = rd
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let n = name.strip_prefix("card")?;
                (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| Some((n.parse().ok()?, e.path())))?
            })
            .collect();
        cards.sort();

        let mut gpus = Vec::new();
        for (_, card) in cards {
            let device = card.join("device");
            if !device.is_dir() {
                continue;
            }
            let Some(vendor_id) = read_trim(&device.join("vendor")) else {
                continue;
            };
            let vendor = match vendor_id.to_lowercase().as_str() {
                "0x10de" => GpuVendor::Nvidia,
                "0x1002" => GpuVendor::Amd,
                "0x8086" => GpuVendor::Intel,
                _ => continue,
            };
            gpus.push(GpuInfo {
                vendor,
                name: self.gpu_name(&device, vendor),
                video_memory_bytes: self.vram(&device, vendor),
                driver_version: self.driver_version(vendor),
                device_id: read_hex_file(&device.join("device")),
            });
        }
        gpus
    }
}

fn read_trim(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
}

/// "0x10DE" -> "10de" (no prefix, 4 digits, lowercase).
fn short_hex(raw: &str) -> String {
    format!("{:0>4}", raw.replace("0x", "")).to_lowercase()
}

fn read_hex_file(path: &Path) -> Option<u32> {
    let text = read_trim(path)?;
    u32::from_str_radix(&text.replace("0x", ""), 16).ok()
}

/// `lspci -mm` prints `Slot "Class" "Vendor" "Device" ...`; the name is "Vendor Device".
pub(super) fn parse_lspci_mm(line: &str) -> Option<String> {
    let parts: Vec<&str> = line
        .split('"')
        .enumerate()
        .filter(|(i, _)| i % 2 == 1)
        .map(|(_, s)| s)
        .collect();
    if parts.len() < 3 {
        return None;
    }
    let name = format!("{} {}", parts[1], parts[2]).trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// Looks up vendor + device names from a pci.ids database. Format:
///
/// ```text
/// vendorid  Vendor Name
/// \tdeviceid  Device Name
/// ```
///
/// Returns the device name, else the vendor name, else `None`.
pub(super) fn lookup_pci_ids_in(
    reader: impl BufRead,
    vendor_id: &str,
    device_id: &str,
) -> Option<String> {
    let (vendor_id, device_id) = (vendor_id.to_lowercase(), device_id.to_lowercase());
    let mut vendor_name: Option<String> = None;
    let mut in_vendor = false;

    for line in reader.lines().map_while(Result::ok) {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        if !line.starts_with('\t') {
            // vendor line: "10de  NVIDIA Corporation"
            in_vendor = line.to_lowercase().starts_with(&vendor_id);
            if in_vendor {
                vendor_name = Some(line.get(4..).unwrap_or("").trim().to_string());
            } else if vendor_name.is_some() {
                break; // past our vendor section
            }
        } else if in_vendor && !line.starts_with("\t\t") {
            // device line: "\t687f  Vega 10 XL/XT [Radeon RX Vega 56/64]"
            let stripped = line.trim_start_matches('\t');
            if stripped.to_lowercase().starts_with(&device_id) {
                return Some(stripped.get(4..).unwrap_or("").trim().to_string());
            }
        }
    }
    vendor_name
}

/// Runs a tool, returns its first stdout line, and gives up after `timeout`.
fn run_first_line(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let result = rx.recv_timeout(timeout).ok();
    let _ = child.kill();
    let _ = child.wait();
    result
        .map(|l| l.trim_end_matches(['\r', '\n']).to_string())
        .filter(|l| !l.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const PCI_IDS: &str = "\
# comment
8086  Intel Corporation
\t1234  Some Intel Thing
1002  Advanced Micro Devices, Inc. [AMD/ATI]
\t744c  Navi 31 [Radeon RX 7900 XT/7900 XTX]
\t\t1002 0e3a  Subsystem line
\t7550  Navi 48 [Radeon RX 9070/9070 XT]
10de  NVIDIA Corporation
\t2684  AD102 [GeForce RTX 4090]
";

    #[test]
    fn pci_ids_finds_the_device_then_the_vendor() {
        let find = |v, d| lookup_pci_ids_in(PCI_IDS.as_bytes(), v, d);
        assert_eq!(
            find("1002", "744C").as_deref(),
            Some("Navi 31 [Radeon RX 7900 XT/7900 XTX]")
        );
        assert_eq!(
            find("10de", "2684").as_deref(),
            Some("AD102 [GeForce RTX 4090]")
        );
        // Unknown device: falls back to the vendor name.
        assert_eq!(
            find("1002", "ffff").as_deref(),
            Some("Advanced Micro Devices, Inc. [AMD/ATI]")
        );
        assert_eq!(find("abcd", "0001"), None);
        // Subsystem lines (two tabs) are never read as devices.
        assert_eq!(
            find("1002", "1002").as_deref(),
            Some("Advanced Micro Devices, Inc. [AMD/ATI]")
        );
    }

    #[test]
    fn lspci_mm_line_gives_vendor_and_device() {
        let line = r#"03:00.0 "VGA compatible controller" "Advanced Micro Devices, Inc. [AMD/ATI]" "Navi 31 [Radeon RX 7900 XT/7900 XTX]" -rc8 "Sapphire" "Nitro+""#;
        assert_eq!(
            parse_lspci_mm(line).as_deref(),
            Some("Advanced Micro Devices, Inc. [AMD/ATI] Navi 31 [Radeon RX 7900 XT/7900 XTX]")
        );
        assert_eq!(parse_lspci_mm(r#"00:00.0 "a""#), None);
    }

    #[test]
    fn short_hex_pads_and_lowercases() {
        assert_eq!(short_hex("0x10DE"), "10de");
        assert_eq!(short_hex("0x7"), "0007");
    }

    fn make_card(root: &Path, card: &str, vendor: &str, device: &str, vram: Option<&str>) {
        let dev = root.join(card).join("device");
        fs::create_dir_all(&dev).unwrap();
        fs::write(dev.join("vendor"), format!("{vendor}\n")).unwrap();
        fs::write(dev.join("device"), format!("{device}\n")).unwrap();
        if let Some(v) = vram {
            fs::write(dev.join("mem_info_vram_total"), format!("{v}\n")).unwrap();
        }
    }

    #[test]
    fn detects_cards_from_a_sysfs_fixture() {
        let tmp = tempfile::tempdir().unwrap();
        let drm = tmp.path().join("drm");
        let modules = tmp.path().join("module");
        make_card(&drm, "card0", "0x1002", "0x744c", Some("17163091968"));
        make_card(&drm, "card1", "0x8086", "0x1234", None);
        make_card(&drm, "card10", "0x10de", "0x2684", None);
        make_card(&drm, "card2", "0x1af4", "0x0001", None); // unknown vendor: skipped
        // Connector entries and render nodes are not cards.
        fs::create_dir_all(drm.join("card0-DP-1")).unwrap();
        fs::create_dir_all(drm.join("renderD128")).unwrap();
        fs::create_dir_all(modules.join("amdgpu")).unwrap();
        fs::write(modules.join("amdgpu/version"), "6.8.5\n").unwrap();
        let ids = tmp.path().join("pci.ids");
        fs::write(&ids, PCI_IDS).unwrap();

        let det = LinuxGpuDetector::with_roots(drm, modules, vec![ids]);
        let gpus = det.detect_gpus();
        assert_eq!(gpus.len(), 3);

        assert_eq!(gpus[0].vendor, GpuVendor::Amd);
        assert_eq!(gpus[0].name, "Navi 31 [Radeon RX 7900 XT/7900 XTX]");
        assert_eq!(gpus[0].device_id, Some(0x744C));
        assert_eq!(gpus[0].video_memory_bytes, 17_163_091_968);
        assert_eq!(gpus[0].driver_version, "6.8.5");

        // Numeric order: card1 before card10. Intel: device unknown -> vendor name.
        assert_eq!(gpus[1].vendor, GpuVendor::Intel);
        assert_eq!(gpus[1].name, "Some Intel Thing");
        assert_eq!(gpus[1].video_memory_bytes, 0);
        assert_eq!(gpus[1].driver_version, "Unknown");

        assert_eq!(gpus[2].vendor, GpuVendor::Nvidia);
        assert_eq!(gpus[2].name, "AD102 [GeForce RTX 4090]");
    }

    #[test]
    fn falls_back_to_generic_name_without_pci_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let drm = tmp.path().join("drm");
        make_card(&drm, "card0", "0x1002", "0x744c", None);
        let det = LinuxGpuDetector::with_roots(drm, tmp.path().join("m"), vec![]);
        let gpus = det.detect_gpus();
        assert_eq!(gpus[0].name, "AMD GPU");
    }

    #[test]
    fn missing_drm_root_yields_no_gpus() {
        let det = LinuxGpuDetector::with_roots("/definitely/not/here".into(), "/x".into(), vec![]);
        assert!(det.detect_gpus().is_empty());
        assert_eq!(det.gpu_description(), "No GPU detected");
        assert!(det.primary_gpu().is_none());
    }
}
