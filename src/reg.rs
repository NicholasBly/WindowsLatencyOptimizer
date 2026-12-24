//! Registry keys and values as plain data. Nothing in here touches Windows, so it can be tested
//! on any computer.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Hive {
    /// HKEY_LOCAL_MACHINE
    Lm,
    /// HKEY_CURRENT_USER
    Cu,
    /// HKEY_USERS
    U,
}

impl Hive {
    pub fn long(self) -> &'static str {
        match self {
            Hive::Lm => "HKEY_LOCAL_MACHINE",
            Hive::Cu => "HKEY_CURRENT_USER",
            Hive::U => "HKEY_USERS",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Hive::Lm => "HKLM",
            Hive::Cu => "HKCU",
            Hive::U => "HKU",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Key {
    pub hive: Hive,
    pub path: String,
}

impl Key {
    /// Reads `HKLM\...` or `HKEY_LOCAL_MACHINE\...`.
    ///
    /// A leading `Computer\` is refused. Regedit's address bar shows it, but `regedit /s` silently
    /// skips keys written that way, so accepting it here would hide the same mistake.
    pub fn parse(text: &str) -> Result<Key, String> {
        let text = text.trim().trim_end_matches('\\');
        let (root, path) = text.split_once('\\').unwrap_or((text, ""));
        let hive = match root.to_ascii_uppercase().as_str() {
            "HKLM" | "HKEY_LOCAL_MACHINE" => Hive::Lm,
            "HKCU" | "HKEY_CURRENT_USER" => Hive::Cu,
            "HKU" | "HKEY_USERS" => Hive::U,
            other => return Err(format!("'{other}' isn't a registry root")),
        };
        if path.is_empty() || path.split('\\').any(str::is_empty) {
            return Err(format!("'{text}' isn't a full registry path"));
        }
        Ok(Key { hive, path: path.to_string() })
    }

    pub fn lm(path: &str) -> Key {
        Key { hive: Hive::Lm, path: path.to_string() }
    }

    pub fn cu(path: &str) -> Key {
        Key { hive: Hive::Cu, path: path.to_string() }
    }

    pub fn join(&self, sub: &str) -> Key {
        Key { hive: self.hive, path: format!("{}\\{}", self.path, sub) }
    }

    pub fn parent(&self) -> Option<Key> {
        self.path.rsplit_once('\\').map(|(p, _)| Key { hive: self.hive, path: p.to_string() })
    }

    pub fn leaf(&self) -> &str {
        self.path.rsplit('\\').next().unwrap_or(&self.path)
    }

    pub fn long(&self) -> String {
        format!("{}\\{}", self.hive.long(), self.path)
    }

    /// The registry ignores upper and lower case, so comparisons go through this.
    pub fn folded(&self) -> String {
        format!("{}\\{}", self.hive.short(), self.path).to_lowercase()
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}\\{}", self.hive.short(), self.path)
    }
}

impl TryFrom<String> for Key {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        Key::parse(&s)
    }
}

impl From<Key> for String {
    fn from(k: Key) -> String {
        k.to_string()
    }
}

pub const REG_SZ: u32 = 1;
pub const REG_EXPAND_SZ: u32 = 2;
pub const REG_BINARY: u32 = 3;
pub const REG_DWORD: u32 = 4;
pub const REG_MULTI_SZ: u32 = 7;
pub const REG_QWORD: u32 = 11;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "lowercase")]
pub enum Data {
    Dword(u32),
    Qword(u64),
    Sz(String),
    ExpandSz(String),
    MultiSz(Vec<String>),
    Binary(Vec<u8>),
    /// Anything unusual is kept byte for byte so a backup can put it back exactly.
    Raw(u32, Vec<u8>),
}

fn utf16_bytes(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn utf16_units(bytes: &[u8]) -> Vec<u16> {
    bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

fn utf16_string(bytes: &[u8]) -> Option<String> {
    let mut units = utf16_units(bytes);
    while units.last() == Some(&0) {
        units.pop();
    }
    // Text with a zero in the middle isn't a normal string. Keep it as raw bytes instead.
    if units.contains(&0) {
        return None;
    }
    String::from_utf16(&units).ok()
}

impl Data {
    pub fn from_raw(kind: u32, bytes: &[u8]) -> Data {
        let raw = || Data::Raw(kind, bytes.to_vec());
        match kind {
            REG_DWORD if bytes.len() == 4 => Data::Dword(u32::from_le_bytes(bytes.try_into().unwrap())),
            REG_QWORD if bytes.len() == 8 => Data::Qword(u64::from_le_bytes(bytes.try_into().unwrap())),
            REG_SZ => utf16_string(bytes).map_or_else(raw, Data::Sz),
            REG_EXPAND_SZ => utf16_string(bytes).map_or_else(raw, Data::ExpandSz),
            REG_MULTI_SZ => {
                let units = utf16_units(bytes);
                let parts: Result<Vec<String>, _> =
                    units.split(|u| *u == 0).filter(|p| !p.is_empty()).map(String::from_utf16).collect();
                parts.map_or_else(|_| raw(), Data::MultiSz)
            }
            REG_BINARY => Data::Binary(bytes.to_vec()),
            _ => raw(),
        }
    }

    pub fn to_raw(&self) -> (u32, Vec<u8>) {
        match self {
            Data::Dword(v) => (REG_DWORD, v.to_le_bytes().to_vec()),
            Data::Qword(v) => (REG_QWORD, v.to_le_bytes().to_vec()),
            Data::Sz(s) => (REG_SZ, utf16_bytes(s)),
            Data::ExpandSz(s) => (REG_EXPAND_SZ, utf16_bytes(s)),
            Data::MultiSz(parts) => {
                let mut out: Vec<u8> = parts.iter().flat_map(|p| utf16_bytes(p)).collect();
                out.extend([0, 0]);
                (REG_MULTI_SZ, out)
            }
            Data::Binary(b) => (REG_BINARY, b.clone()),
            Data::Raw(kind, b) => (*kind, b.clone()),
        }
    }

    pub fn as_dword(&self) -> Option<u32> {
        match self {
            Data::Dword(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Data::Sz(s) | Data::ExpandSz(s) => Some(s),
            _ => None,
        }
    }

    /// True when Windows would treat both the same. Text ignores case, and a number stored as text
    /// matches the number, because several of these settings are read either way.
    pub fn same(&self, other: &Data) -> bool {
        match (self, other) {
            (Data::Sz(a) | Data::ExpandSz(a), Data::Sz(b) | Data::ExpandSz(b)) => a.eq_ignore_ascii_case(b),
            (Data::Dword(n), Data::Sz(s)) | (Data::Sz(s), Data::Dword(n)) => s.trim().parse::<u32>() == Ok(*n),
            (a, b) => a == b,
        }
    }
}

impl fmt::Display for Data {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Data::Dword(v) if *v < 10 => write!(f, "{v}"),
            Data::Dword(v) => write!(f, "{v} (0x{v:X})"),
            Data::Qword(v) => write!(f, "{v} (0x{v:X})"),
            Data::Sz(s) | Data::ExpandSz(s) => write!(f, "\"{s}\""),
            Data::MultiSz(p) => write!(f, "{}", p.join(", ")),
            Data::Binary(b) if b.is_empty() => write!(f, "empty"),
            Data::Binary(b) | Data::Raw(_, b) => {
                let hex: Vec<String> = b.iter().take(6).map(|x| format!("{x:02x}")).collect();
                write!(f, "{}{} ({} bytes)", hex.join(" "), if b.len() > 6 { " …" } else { "" }, b.len())
            }
        }
    }
}

/// One line of a .reg file: a value to write, or (with `None`) a value to delete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: Key,
    pub name: String,
    pub data: Option<Data>,
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn hex_list(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(",")
}

/// Writes a .reg file that regedit can import with a double click.
pub fn write_reg_file(entries: &[Entry], comment: &str) -> String {
    let mut out = String::from("Windows Registry Editor Version 5.00\r\n");
    for line in comment.lines() {
        out += &format!("; {line}\r\n");
    }
    let mut sorted: Vec<&Entry> = entries.iter().collect();
    sorted.sort_by_key(|e| (e.key.folded(), e.name.to_lowercase()));
    let mut current: Option<String> = None;
    for e in sorted {
        if current.as_ref() != Some(&e.key.folded()) {
            out += &format!("\r\n[{}]\r\n", e.key.long());
            current = Some(e.key.folded());
        }
        let name = if e.name.is_empty() { "@".to_string() } else { format!("\"{}\"", escape(&e.name)) };
        let value = match &e.data {
            None => "-".to_string(),
            Some(Data::Dword(v)) => format!("dword:{v:08x}"),
            Some(Data::Sz(s)) => format!("\"{}\"", escape(s)),
            Some(Data::Binary(b)) => format!("hex:{}", hex_list(b)),
            Some(other) => {
                let (kind, bytes) = other.to_raw();
                format!("hex({kind:x}):{}", hex_list(&bytes))
            }
        };
        out += &format!("{name}={value}\r\n");
    }
    out
}

/// Regedit wants UTF-16 with a byte-order mark.
pub fn reg_file_bytes(text: &str) -> Vec<u8> {
    [0xFEFFu16].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect()
}

/// Turns the bytes of a text file into a string, whether it's UTF-8 or UTF-16.
pub fn decode_text(bytes: &[u8]) -> String {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&utf16_units(rest)),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Reads a .reg file the way regedit does: comments are ignored and so are keys under a root that
/// doesn't exist. The second list holds those skipped keys.
pub fn read_reg_file(text: &str) -> (Vec<Entry>, Vec<String>) {
    let joined = text.replace("\r\n", "\n").replace("\\\n", "");
    let (mut entries, mut skipped) = (Vec::new(), Vec::new());
    let mut key: Option<Key> = None;
    for line in joined.lines().map(str::trim) {
        if let Some(inner) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            key = match Key::parse(inner) {
                Ok(k) => Some(k),
                Err(_) => {
                    skipped.push(inner.to_string());
                    None
                }
            };
            continue;
        }
        let Some(k) = &key else { continue };
        if let Some((name, data)) = parse_value_line(line) {
            entries.push(Entry { key: k.clone(), name, data });
        }
    }
    (entries, skipped)
}

fn unquote(s: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = s.strip_prefix('"')?.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?.1),
            '"' => return Some((out, &s[i + 2..])),
            _ => out.push(c),
        }
    }
    None
}

fn parse_value_line(line: &str) -> Option<(String, Option<Data>)> {
    let (name, rest) = match line.strip_prefix('@') {
        Some(rest) => (String::new(), rest),
        None => unquote(line)?,
    };
    let v = rest.trim_start().strip_prefix('=')?.trim();
    if v == "-" {
        return Some((name, None));
    }
    let hex = |s: &str| -> Option<Vec<u8>> {
        s.split(',').map(str::trim).filter(|p| !p.is_empty()).map(|p| u8::from_str_radix(p, 16).ok()).collect()
    };
    let data = if v.starts_with('"') {
        Data::Sz(unquote(v)?.0)
    } else if let Some(d) = v.strip_prefix("dword:") {
        Data::Dword(u32::from_str_radix(d.trim(), 16).ok()?)
    } else if let Some(h) = v.strip_prefix("hex:") {
        Data::Binary(hex(h)?)
    } else {
        let (kind, h) = v.strip_prefix("hex(")?.split_once("):")?;
        Data::from_raw(u32::from_str_radix(kind, 16).ok()?, &hex(h)?)
    };
    Some((name, Some(data)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_accept_both_spellings_and_refuse_the_computer_prefix() {
        let a = Key::parse(r"HKLM\SOFTWARE\Test").unwrap();
        assert_eq!(a, Key::parse(r"HKEY_LOCAL_MACHINE\SOFTWARE\Test\").unwrap());
        assert_eq!(a.long(), r"HKEY_LOCAL_MACHINE\SOFTWARE\Test");
        assert_eq!(a.parent().unwrap().to_string(), r"HKLM\SOFTWARE");
        assert!(Key::parse(r"Computer\HKEY_CURRENT_USER\Software\Microsoft\GameBar").is_err());
        assert!(Key::parse("HKLM").is_err());
        assert!(Key::parse(r"HKLM\A\\B").is_err());
    }

    #[test]
    fn every_kind_of_value_survives_a_trip_through_raw_bytes() {
        for d in [
            Data::Dword(0xFFFF_FFFF),
            Data::Qword(1 << 40),
            Data::Sz("High".into()),
            Data::Sz(String::new()),
            Data::ExpandSz(r"%SystemRoot%\x".into()),
            Data::MultiSz(vec!["a".into(), "b c".into()]),
            Data::Binary(vec![]),
            Data::Binary(vec![1, 2, 3]),
            Data::Raw(8, vec![9, 9]),
        ] {
            let (kind, bytes) = d.to_raw();
            assert_eq!(Data::from_raw(kind, &bytes), d);
        }
    }

    #[test]
    fn a_reg_file_reads_back_as_written() {
        let entries = vec![
            Entry { key: Key::cu(r"Control Panel\Mouse"), name: "MouseSpeed".into(), data: Some(Data::Sz("0".into())) },
            Entry { key: Key::lm(r"SOFTWARE\A"), name: r#"we"ird\name"#.into(), data: Some(Data::Dword(255)) },
            Entry { key: Key::lm(r"SOFTWARE\A"), name: "Gone".into(), data: None },
            Entry { key: Key::lm(r"SOFTWARE\B"), name: String::new(), data: Some(Data::ExpandSz("%a%".into())) },
            Entry { key: Key::lm(r"SOFTWARE\B"), name: "Curve".into(), data: Some(Data::Binary(vec![0, 0x15, 0x6e])) },
        ];
        let text = write_reg_file(&entries, "made by a test");
        let (mut back, skipped) = read_reg_file(&decode_text(&reg_file_bytes(&text)));
        assert!(skipped.is_empty());
        let mut want = entries;
        let order = |e: &Entry| (e.key.folded(), e.name.to_lowercase());
        want.sort_by_key(order);
        back.sort_by_key(order);
        assert_eq!(back, want);
    }

    #[test]
    fn numbers_stored_as_text_still_match() {
        assert!(Data::Sz("0".into()).same(&Data::Dword(0)));
        assert!(Data::Sz("high".into()).same(&Data::Sz("High".into())));
        assert!(!Data::Dword(1).same(&Data::Dword(2)));
    }
}
