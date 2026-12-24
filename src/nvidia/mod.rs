//! The NVIDIA driver profile: the same settings NVIDIA Profile Inspector shows, read and written
//! through NVIDIA's own driver interface.

use crate::catalog::{Form, NvSet, NvTweak};
use crate::engine::{Line, Now, State, Status};
use crate::hw::Gpu;
use crate::sys::Res;
use serde::{Deserialize, Serialize};

#[cfg(windows)]
pub mod nvapi;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Number(u32),
    Text(String),
}

/// A setting as the driver sees it right now.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub id: u32,
    pub name: String,
    pub value: Value,
    /// True when somebody changed it from what the driver ships with.
    pub changed: bool,
}

/// The driver's global ("Base") profile.
pub trait Drs {
    /// `None` means the profile doesn't mention it, so the driver uses its default.
    fn get(&self, id: u32) -> Res<Option<Setting>>;
    fn set(&mut self, id: u32, value: &Value) -> Res<()>;
    /// Goes back to the driver's own value.
    fn reset(&mut self, id: u32) -> Res<()>;
    fn all(&self) -> Res<Vec<Setting>>;
    /// Nothing sticks until this is called.
    fn save(&mut self) -> Res<()>;
}

impl NvTweak {
    /// Some switches are only for certain card series.
    pub fn fits_series(&self, gpu: &Gpu) -> bool {
        self.series.is_empty() || self.series.iter().any(|s| s == gpu.series().id())
    }

    /// Why this can't be used with this card or driver, if so.
    pub fn blocked(&self, gpu: &Gpu) -> Option<String> {
        if !self.fits_series(gpu) {
            return Some("For a different card series".into());
        }
        let version = gpu.driver_number();
        if version > 0.0 && version < self.min_driver {
            return Some(format!("Needs driver {:.2} or newer", self.min_driver));
        }
        None
    }

    pub fn recommended(&self, gpu: &Gpu, form: Form) -> bool {
        self.for_.contains(&form) && self.blocked(gpu).is_none()
    }

    fn look(set: &NvSet, drs: &dyn Drs) -> Line {
        let (now, state) = match drs.get(set.id) {
            Err(e) => (e, Now::Unknown),
            Ok(None) => ("driver default".into(), Now::Off),
            Ok(Some(s)) => {
                let on = s.value == Value::Number(set.value);
                let text = match &s.value {
                    _ if on => set.text.clone(),
                    Value::Number(n) if s.changed => format!("0x{n:X}"),
                    Value::Text(t) if s.changed => t.clone(),
                    _ => "driver default".into(),
                };
                (text, if on { Now::On } else { Now::Off })
            }
        };
        let state = if set.quiet && state != Now::Unknown { Now::Quiet } else { state };
        Line { what: set.name.clone(), now, on: set.text.clone(), off: "driver default".into(), key: None, state }
    }

    pub fn detect(&self, drs: &dyn Drs, gpu: &Gpu) -> State {
        let lines: Vec<Line> = self.set.iter().map(|s| Self::look(s, drs)).collect();
        let on = lines.iter().filter(|l| l.state == Now::On).count();
        let off = lines.iter().filter(|l| l.state == Now::Off).count();
        let status = match (self.blocked(gpu), on, off) {
            (Some(why), ..) => Status::Blocked(why),
            (_, 0, 0) => Status::Unknown(lines.first().map(|l| l.now.clone()).unwrap_or_default()),
            (_, _, 0) => Status::On,
            (_, 0, _) => Status::Off,
            _ => Status::Partial { on, total: on + off },
        };
        State { status, lines }
    }

    /// Writes the settings. The caller saves once at the end.
    pub fn change(&self, drs: &mut dyn Drs, on: bool) -> Res<()> {
        for s in &self.set {
            let result = if on { drs.set(s.id, &Value::Number(s.value)) } else { drs.reset(s.id) };
            result.map_err(|e| format!("{}: {e}", s.name))?;
        }
        Ok(())
    }
}

// ───────────── .nip files ─────────────

/// Settings from the "Base Profile" of an NVIDIA Profile Inspector file, plus the names of any
/// other profiles in it, which are left alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Nip {
    pub settings: Vec<Setting>,
    pub skipped_profiles: Vec<String>,
}

pub fn read_nip(bytes: &[u8]) -> Res<Nip> {
    let text = crate::reg::decode_text(bytes);
    // The file says utf-16 in its first line even when it's saved as utf-8.
    let body = text.split_once("?>").map_or(text.as_str(), |(_, rest)| rest);
    let doc = roxmltree::Document::parse(body.trim()).map_err(|_| "That doesn't look like a .nip file.".to_string())?;
    let mut nip = Nip::default();
    let mut found = false;
    for profile in doc.descendants().filter(|n| n.has_tag_name("Profile")) {
        let child = |tag: &str| profile.children().find(|c| c.has_tag_name(tag));
        let name = child("ProfileName").and_then(|n| n.text()).unwrap_or("").trim().to_string();
        if !name.eq_ignore_ascii_case("Base Profile") {
            nip.skipped_profiles.push(name);
            continue;
        }
        found = true;
        for s in profile.descendants().filter(|n| n.has_tag_name("ProfileSetting")) {
            let text =
                |tag: &str| s.children().find(|c| c.has_tag_name(tag)).and_then(|n| n.text()).unwrap_or("").to_string();
            let id: u32 = text("SettingID").trim().parse().map_err(|_| "A setting has no number.".to_string())?;
            let raw = text("SettingValue");
            let value = match text("ValueType").as_str() {
                "Dword" => Value::Number(raw.trim().parse().map_err(|_| format!("Setting {id} has a bad value."))?),
                "String" => Value::Text(raw),
                // Binary settings are rare and never about latency.
                _ => continue,
            };
            nip.settings.push(Setting { id, name: text("SettingNameInfo").trim().to_string(), value, changed: true });
        }
    }
    if found { Ok(nip) } else { Err("This file has no Base Profile, so there's nothing to import.".into()) }
}

/// Writes a file that NVIDIA Profile Inspector can import.
pub fn write_nip(settings: &[Setting]) -> String {
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-16\"?>\r\n<ArrayOfProfile>\r\n  <Profile>\r\n    \
         <ProfileName>Base Profile</ProfileName>\r\n    <Executeables />\r\n    <Settings>\r\n",
    );
    for s in settings {
        let (value, kind) = match &s.value {
            Value::Number(n) => (n.to_string(), "Dword"),
            Value::Text(t) => (escape(t), "String"),
        };
        out += &format!(
            "      <ProfileSetting>\r\n        <SettingNameInfo>{}</SettingNameInfo>\r\n        \
             <SettingID>{}</SettingID>\r\n        <SettingValue>{value}</SettingValue>\r\n        \
             <ValueType>{kind}</ValueType>\r\n      </ProfileSetting>\r\n",
            escape(&s.name),
            s.id
        );
    }
    out + "    </Settings>\r\n  </Profile>\r\n</ArrayOfProfile>"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nip_files_read_back_as_written() {
        let settings = vec![
            Setting { id: 11041231, name: "Vertical Sync".into(), value: Value::Number(138504007), changed: true },
            Setting { id: 7, name: "a & b <c>".into(), value: Value::Text("none".into()), changed: true },
        ];
        let nip = read_nip(write_nip(&settings).as_bytes()).unwrap();
        assert_eq!(nip.settings, settings);
        assert!(read_nip(b"hello").is_err());
        assert!(read_nip(b"<ArrayOfProfile></ArrayOfProfile>").is_err());
    }
}
