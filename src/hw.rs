//! What the app knows about the PC, and the rules that turn it into advice.

use crate::catalog::{Facts, Form};
use crate::reg::Key;
use serde::{Deserialize, Serialize};

pub const GPU_CLASS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
pub const NIC_CLASS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    #[default]
    Other,
}

impl Vendor {
    /// From a hardware id such as `PCI\VEN_10DE&DEV_2206&...`.
    pub fn from_id(id: &str) -> Vendor {
        let id = id.to_ascii_uppercase();
        if id.contains("VEN_10DE") {
            Vendor::Nvidia
        } else if id.contains("VEN_1002") || id.contains("VEN_1022") {
            Vendor::Amd
        } else if id.contains("VEN_8086") {
            Vendor::Intel
        } else {
            Vendor::Other
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Series {
    #[default]
    Unknown,
    /// GTX 900 and earlier.
    Older,
    Gtx10,
    Gtx16,
    Rtx20,
    Rtx30,
    Rtx40,
    Rtx50,
}

impl Series {
    pub const ALL: [Series; 6] =
        [Series::Gtx10, Series::Gtx16, Series::Rtx20, Series::Rtx30, Series::Rtx40, Series::Rtx50];

    /// Reads the series out of a name like "NVIDIA GeForce RTX 3080 Laptop GPU".
    pub fn from_name(name: &str) -> Series {
        let upper = name.to_ascii_uppercase();
        let number =
            upper.split(|c: char| !c.is_ascii_digit()).filter(|d| d.len() >= 3).find_map(|d| d.parse::<u32>().ok());
        match (upper.contains("RTX"), upper.contains("GTX") || upper.contains("GEFORCE"), number) {
            (true, _, Some(n)) if upper.contains("GEFORCE") => match n / 1000 {
                2 => Series::Rtx20,
                3 => Series::Rtx30,
                4 => Series::Rtx40,
                5 => Series::Rtx50,
                _ => Series::Unknown,
            },
            (false, true, Some(n)) => match n {
                1600..=1699 => Series::Gtx16,
                1000..=1099 => Series::Gtx10,
                100..=999 => Series::Older,
                _ => Series::Unknown,
            },
            _ => Series::Unknown,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Series::Unknown => "unknown",
            Series::Older => "older",
            Series::Gtx10 => "gtx10",
            Series::Gtx16 => "gtx16",
            Series::Rtx20 => "rtx20",
            Series::Rtx30 => "rtx30",
            Series::Rtx40 => "rtx40",
            Series::Rtx50 => "rtx50",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Series::Unknown => "NVIDIA card",
            Series::Older => "older GTX card",
            Series::Gtx10 => "GTX 10 series",
            Series::Gtx16 => "GTX 16 series",
            Series::Rtx20 => "RTX 20 series",
            Series::Rtx30 => "RTX 30 series",
            Series::Rtx40 => "RTX 40 series",
            Series::Rtx50 => "RTX 50 series",
        }
    }

    pub fn is_rtx(self) -> bool {
        self >= Series::Rtx20
    }
}

/// `32.0.16.1714` is what Windows calls NVIDIA driver 617.14: the last five digits.
pub fn nvidia_version(windows: &str) -> Option<String> {
    let digits: String = windows.chars().filter(char::is_ascii_digit).collect();
    let last: Vec<&str> = windows.split('.').collect();
    // The last two groups are padded to 2 and 4 digits.
    let tail = if last.len() == 4 { format!("{:0>2}{:0>4}", last[2], last[3]) } else { digits };
    let tail = tail.get(tail.len().checked_sub(5)?..)?;
    Some(format!("{}.{}", tail[..3].trim_start_matches('0'), &tail[3..]))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Gpu {
    pub name: String,
    pub vendor: Vendor,
    /// Like `PCI\VEN_10DE&DEV_2206&SUBSYS_38981462&REV_A1\4&1C3D25BB&0&0019`.
    pub instance: String,
    /// Where the driver keeps its settings, like `...\{4d36e968-...}\0000`.
    pub class_key: Option<Key>,
    /// The version Windows shows.
    pub driver: String,
    pub irq: Option<u32>,
}

impl Gpu {
    pub fn series(&self) -> Series {
        if self.vendor == Vendor::Nvidia { Series::from_name(&self.name) } else { Series::Unknown }
    }

    pub fn is_mobile(&self) -> bool {
        self.name.to_ascii_lowercase().contains("laptop") || self.name.contains("Max-Q")
    }

    pub fn driver_label(&self) -> String {
        match self.vendor {
            Vendor::Nvidia => nvidia_version(&self.driver).unwrap_or_else(|| self.driver.clone()),
            _ => self.driver.clone(),
        }
    }

    /// The version as a number, for "this setting needs driver 595.97 or newer".
    pub fn driver_number(&self) -> f32 {
        match self.vendor {
            Vendor::Nvidia => nvidia_version(&self.driver).and_then(|v| v.parse().ok()).unwrap_or(0.0),
            _ => 0.0,
        }
    }

    pub fn interrupt_key(&self) -> Key {
        Key::lm(&format!(r"SYSTEM\CurrentControlSet\Enum\{}\Device Parameters\Interrupt Management", self.instance))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Nic {
    pub name: String,
    pub class_key: Option<Key>,
    pub wifi: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Monitor {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub hz: u32,
    /// The highest refresh rate the monitor offers at this resolution.
    pub max_hz: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hardware {
    pub gpus: Vec<Gpu>,
    pub nics: Vec<Nic>,
    pub monitors: Vec<Monitor>,
    pub laptop: bool,
    pub on_battery: bool,
    pub cpu: String,
    pub cores: u32,
    pub threads: u32,
    pub ram_gb: u32,
    pub board: String,
    pub windows: String,
    pub build: u32,
    pub revision: u32,
    /// 100 when every screen is at 100%.
    pub scale: u32,
    pub secure_boot: Option<bool>,
    pub safe_mode: bool,
    /// HPET devices Windows knows about.
    pub hpet: Vec<String>,
    /// Whether NVIDIA's driver folder has its telemetry file. `None` when there's no such folder.
    pub nvidia_telemetry: Option<bool>,
    /// The `{guid}` of the Windows install that's running, for boot settings.
    pub boot_entry: Option<String>,
    pub office: bool,
    pub discord: Vec<String>,
    pub xbox_app: bool,
}

/// These chips have two groups of cores and extra cache on only one of them. Windows uses Game Bar
/// to put games on the right group.
pub fn is_dual_ccd_x3d(cpu: &str) -> bool {
    let cpu = cpu.to_ascii_uppercase();
    ["7900X3D", "7950X3D", "9900X3D", "9950X3D", "7945HX3D", "9955HX3D"].iter().any(|m| cpu.contains(m))
}

impl Hardware {
    /// The NVIDIA card if there is one, otherwise the first one that isn't built into the CPU.
    pub fn main_gpu(&self) -> Option<&Gpu> {
        let find = |v: Vendor| self.gpus.iter().find(|g| g.vendor == v);
        find(Vendor::Nvidia).or_else(|| find(Vendor::Amd)).or_else(|| self.gpus.first())
    }

    pub fn nvidia(&self) -> Option<&Gpu> {
        self.gpus.iter().find(|g| g.vendor == Vendor::Nvidia)
    }

    /// Who made the card that games run on.
    pub fn card_maker(&self) -> Vendor {
        self.main_gpu().map_or(Vendor::Other, |g| g.vendor)
    }

    pub fn ethernet(&self) -> impl Iterator<Item = &Nic> {
        self.nics.iter().filter(|n| !n.wifi)
    }

    pub fn detected_form(&self) -> Form {
        if self.laptop { Form::Laptop } else { Form::Desktop }
    }

    /// Windows 11 started at build 22000.
    pub fn is_windows_11(&self) -> bool {
        self.build >= 22000
    }

    pub fn facts(&self, form: Form) -> Facts {
        let mut tags = std::collections::BTreeSet::new();
        let mut add = |tag: &str, yes: bool| {
            if yes {
                tags.insert(tag.to_string());
            }
        };
        add("desktop", form == Form::Desktop);
        add("laptop", form == Form::Laptop);
        add("nvidia", self.nvidia().is_some());
        add("amd", self.card_maker() == Vendor::Amd);
        add("rtx", self.nvidia().is_some_and(|g| g.series().is_rtx()));
        add("gpu", !self.gpus.is_empty());
        add("ethernet", self.ethernet().next().is_some());
        add("office", self.office);
        add("discord", !self.discord.is_empty());
        // Windows reports a little less than what's installed, so 15 counts as 16.
        add("ram-16", self.ram_gb >= 15);
        add("scale-100", self.scale == 100);
        add("dual-ccd-x3d", is_dual_ccd_x3d(&self.cpu));
        add("xbox-app", self.xbox_app);
        Facts { tags, build: self.build }
    }

    /// The Win32PrioritySeparation advice from the guide: 0x2A for strong CPUs, 0x16 otherwise.
    pub fn strong_cpu(&self) -> bool {
        self.cores >= 8
    }
}

/// "AMD Ryzen 7 7800X3D 8-Core Processor           " → "AMD Ryzen 7 7800X3D"
pub fn tidy_cpu(name: &str) -> String {
    let name = name.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    let words: Vec<&str> = name.split_whitespace().collect();
    let end = words
        .iter()
        .position(|w| w.ends_with("-Core") || *w == "@" || *w == "CPU" || *w == "Processor" || *w == "with")
        .unwrap_or(words.len());
    words[..end].join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_names_map_to_the_right_series() {
        for (name, want) in [
            ("NVIDIA GeForce RTX 3080", Series::Rtx30),
            ("NVIDIA GeForce RTX 3080 Ti", Series::Rtx30),
            ("NVIDIA GeForce RTX 4070 Laptop GPU", Series::Rtx40),
            ("NVIDIA GeForce RTX 5090", Series::Rtx50),
            ("NVIDIA GeForce RTX 2060 SUPER", Series::Rtx20),
            ("NVIDIA GeForce GTX 1660 Ti", Series::Gtx16),
            ("NVIDIA GeForce GTX 1080 Ti", Series::Gtx10),
            ("NVIDIA GeForce GTX 1060 3GB", Series::Gtx10),
            ("NVIDIA GeForce GTX 970", Series::Older),
            ("NVIDIA GeForce MX450", Series::Older),
            ("NVIDIA RTX A2000", Series::Unknown),
            ("NVIDIA RTX 4000 Ada Generation", Series::Unknown),
            ("", Series::Unknown),
        ] {
            assert_eq!(Series::from_name(name), want, "{name}");
        }
    }

    #[test]
    fn windows_driver_versions_become_nvidia_ones() {
        assert_eq!(nvidia_version("32.0.16.1714").as_deref(), Some("617.14"));
        assert_eq!(nvidia_version("32.0.15.6636").as_deref(), Some("566.36"));
        assert_eq!(nvidia_version("31.0.15.3623").as_deref(), Some("536.23"));
        assert_eq!(nvidia_version("32.0.16.12").as_deref(), Some("600.12"));
        assert_eq!(nvidia_version(""), None);
    }

    #[test]
    fn only_two_group_x3d_chips_need_game_bar() {
        assert!(is_dual_ccd_x3d("AMD Ryzen 9 7950X3D 16-Core Processor"));
        assert!(is_dual_ccd_x3d("AMD Ryzen 9 9955HX3D 16-Core Processor"));
        assert!(!is_dual_ccd_x3d("AMD Ryzen 7 7800X3D 8-Core Processor"));
        assert!(!is_dual_ccd_x3d("AMD Ryzen 9 7950X 16-Core Processor"));
    }

    #[test]
    fn cpu_names_get_tidied() {
        assert_eq!(tidy_cpu("AMD Ryzen 7 7800X3D 8-Core Processor           "), "AMD Ryzen 7 7800X3D");
        assert_eq!(tidy_cpu("Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz"), "Intel Core i7-9700K");
        assert_eq!(tidy_cpu("13th Gen Intel(R) Core(TM) i9-13900K"), "13th Gen Intel Core i9-13900K");
    }
}
