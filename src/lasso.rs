//! Process Lasso has a timer setting of its own. On a PC that already runs it, the app writes the
//! value into Process Lasso's settings file instead of starting a second program in the background.
//!
//! The setting and the rules for editing the file come from Bitsum's documentation:
//! <https://bitsum.com/apps/process-lasso/docs/reference/ini-config/>

use crate::engine::service_key;
use crate::reg::Key;
use crate::sys::{Res, Sys};

const FILE: &str = "prolasso.ini";
const NAME: &str = "SetTimerResolutionAtStartup";
const SECTION: &str = "[Performance]";

/// Process Lasso on this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lasso {
    /// Its settings file.
    pub file: String,
    /// The timer it sets when it starts, in units of 100 ns. 0 means it leaves the timer alone.
    pub resolution: u32,
    /// Whether its window is open. That window saves over changes made by others.
    pub open: bool,
}

/// `None` when Process Lasso isn't installed or its settings can't be found.
pub fn find(sys: &dyn Sys) -> Option<Lasso> {
    let service = sys.text(&service_key("ProcessGovernor"), "ImagePath");
    // Its settings stay behind after an uninstall, so the program has to be there too.
    let installed = service.is_some()
        || sys.file_exists(&sys.expand(r"%ProgramFiles%\Process Lasso\ProcessGovernor.exe"))
        || sys.is_running("ProcessGovernor.exe");
    if !installed {
        return None;
    }
    let file = settings_file(sys, service.as_deref())?;
    let text = Text::read(&sys.read_file(&file).ok()?)?;
    Some(Lasso { resolution: get(&text.body), open: sys.is_running("ProcessLasso.exe"), file })
}

/// Where the settings are, starting with what Process Lasso itself says.
fn settings_file(sys: &dyn Sys, service: Option<&str>) -> Option<String> {
    let mut places: Vec<String> = service.and_then(config_folder).into_iter().collect();
    for key in [Key::lm(r"SOFTWARE\ProcessLasso"), Key::cu(r"Software\ProcessLasso")] {
        for (name, data) in sys.values(&key) {
            let Some(text) = data.as_text() else { continue };
            let is_file = text.to_lowercase().trim_matches('"').ends_with(".ini");
            if is_file || name.to_lowercase().contains("config") {
                places.push(text.trim_matches('"').to_string());
            }
        }
    }
    for folder in ["%ProgramData%", "%APPDATA%"] {
        places.push(format!(r"{folder}\ProcessLasso\config"));
        places.push(format!(r"{folder}\ProcessLasso"));
    }
    places
        .iter()
        .map(|p| sys.expand(p.trim_end_matches('\\')))
        .map(|p| if p.to_lowercase().ends_with(".ini") { p } else { format!(r"{p}\{FILE}") })
        // A file on the network is shared with other PCs, so that one is off limits.
        .find(|p| !p.starts_with(r"\\") && sys.read_file(p).is_ok())
}

/// Reads `/ConfigFolder=...` out of a command line, with or without quotes.
fn config_folder(command: &str) -> Option<String> {
    let at = command.to_lowercase().find("/configfolder=")? + "/configfolder=".len();
    let rest = command.get(at..)?;
    let folder = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next()?,
        None => rest.split(" /").next()?.trim_end_matches('"').trim(),
    };
    (!folder.is_empty()).then(|| folder.to_string())
}

/// Writes the timer value, keeping a copy of the old file. Everything else in it stays as it was.
pub fn set(sys: &dyn Sys, resolution: u32) -> Res<()> {
    let lasso = find(sys).ok_or("Process Lasso's settings file couldn't be found.")?;
    if lasso.resolution == resolution {
        return Ok(());
    }
    if lasso.open {
        return Err(
            "Process Lasso's window is open and would undo this. Close it completely from its icon by the clock, then try again.".into()
        );
    }
    let old = sys.read_file(&lasso.file)?;
    let mut text = Text::read(&old).ok_or("Process Lasso's settings file couldn't be read.")?;
    text.body = edit(&text.body, resolution)
        .ok_or("Process Lasso's settings file doesn't look right, so nothing was changed.")?;
    let copy = format!(r"{}\Process Lasso\prolasso {}.ini", sys.data_dir()?, crate::backup::stamp(sys));
    sys.write_file(&copy, &old)?;
    sys.write_file(&lasso.file, &text.write())?;
    match find(sys) {
        Some(now) if now.resolution == resolution => Ok(()),
        _ => Err("Process Lasso didn't keep the change. Set it there yourself, under Tools > System Timer Resolution."
            .into()),
    }
}

fn name_of(line: &str) -> &str {
    line.split('=').next().unwrap_or("").trim()
}

/// The first one counts when a name is in there twice, like in Process Lasso.
fn get(body: &str) -> u32 {
    body.lines()
        .find(|l| l.contains('=') && name_of(l).eq_ignore_ascii_case(NAME))
        .and_then(|l| l.split_once('=')?.1.trim().parse().ok())
        .unwrap_or(0)
}

/// Changes the one line, or adds it. `None` when this isn't a settings file.
fn edit(body: &str, resolution: u32) -> Option<String> {
    if !body.lines().any(|l| l.trim_start().starts_with('[')) {
        return None;
    }
    let new = format!("{NAME}={resolution}");
    let mut lines: Vec<&str> = body.split_inclusive('\n').collect();
    let end = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let whole = format!("{new}{end}");
    if let Some(at) = lines.iter().position(|l| l.contains('=') && name_of(l).eq_ignore_ascii_case(NAME)) {
        let line_end = &lines[at][lines[at].trim_end_matches(['\r', '\n']).len()..];
        let line = format!("{new}{line_end}");
        lines[at] = &line;
        return Some(lines.concat());
    }
    if let Some(at) = lines.iter().position(|l| l.trim().eq_ignore_ascii_case(SECTION)) {
        if lines[at].ends_with('\n') {
            lines.insert(at + 1, &whole);
            return Some(lines.concat());
        }
        return Some(format!("{}{end}{whole}", lines.concat()));
    }
    let gap = if body.ends_with('\n') { "" } else { end };
    Some(format!("{body}{gap}{SECTION}{end}{whole}"))
}

/// A text file that gets written back in the encoding it came in.
struct Text {
    body: String,
    kind: Encoding,
}

#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    /// What Process Lasso writes.
    Utf16,
    Utf8Marked,
    /// UTF-8 or an old Windows code page. Bytes that aren't UTF-8 are kept as they are.
    Plain {
        utf8: bool,
    },
}

impl Text {
    fn read(bytes: &[u8]) -> Option<Text> {
        Some(match bytes {
            [0xFF, 0xFE, rest @ ..] if rest.len() % 2 == 0 => {
                let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                Text { body: String::from_utf16(&units).ok()?, kind: Encoding::Utf16 }
            }
            [0xEF, 0xBB, 0xBF, rest @ ..] => {
                Text { body: String::from_utf8(rest.to_vec()).ok()?, kind: Encoding::Utf8Marked }
            }
            _ => match String::from_utf8(bytes.to_vec()) {
                Ok(body) => Text { body, kind: Encoding::Plain { utf8: true } },
                Err(_) => {
                    Text { body: bytes.iter().map(|b| char::from(*b)).collect(), kind: Encoding::Plain { utf8: false } }
                }
            },
        })
    }

    fn write(&self) -> Vec<u8> {
        match self.kind {
            Encoding::Utf16 => crate::reg::reg_file_bytes(&self.body),
            Encoding::Utf8Marked => [&[0xEF, 0xBB, 0xBF], self.body.as_bytes()].concat(),
            Encoding::Plain { utf8: true } => self.body.clone().into_bytes(),
            Encoding::Plain { utf8: false } => self.body.chars().map(|c| c as u8).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = "[Logging]\r\nLogDisable=false\r\n[Performance]\r\nForcedMode=false\r\nSetTimerResolutionAtStartup=0\r\nBoost=chrome.exe,2\r\n";

    #[test]
    fn only_the_one_line_changes() {
        let on = edit(INI, 5070).unwrap();
        assert_eq!(on, INI.replace("Startup=0", "Startup=5070"));
        assert_eq!(get(&on), 5070);
        assert_eq!(edit(&on, 0).unwrap(), INI);
    }

    #[test]
    fn a_missing_line_or_section_gets_added() {
        let without = INI.replace("SetTimerResolutionAtStartup=0\r\n", "");
        let on = edit(&without, 5000).unwrap();
        assert!(on.contains("[Performance]\r\nSetTimerResolutionAtStartup=5000\r\nForcedMode"));
        assert_eq!(get(&edit("[Logging]\nA=1", 5000).unwrap()), 5000);
        assert_eq!(get(&edit("[Performance]", 5000).unwrap()), 5000);
        assert_eq!(edit("this is a shopping list", 5000), None);
    }

    #[test]
    fn files_keep_their_encoding() {
        for bytes in [
            crate::reg::reg_file_bytes(INI),
            INI.as_bytes().to_vec(),
            [&[0xEF, 0xBB, 0xBF], INI.as_bytes()].concat(),
            // "é" in the old Western code page
            [INI.as_bytes(), b"Name=Caf\xE9\r\n"].concat(),
        ] {
            assert_eq!(Text::read(&bytes).unwrap().write(), bytes);
        }
        assert!(Text::read(&[0xFF, 0xFE, 0x00, 0xD8]).is_none(), "broken UTF-16 is left alone");
    }

    #[test]
    fn the_folder_is_read_out_of_the_service() {
        let read = |s: &str| config_folder(s).unwrap_or_default();
        assert_eq!(
            read(r#""C:\PL\ProcessGovernor.exe" "/ConfigFolder=C:\My Config" /logfolder=x"#),
            r#"C:\My Config""#.trim_end_matches('"')
        );
        assert_eq!(read(r"C:\PL\ProcessGovernor.exe /configfolder=C:\Conf /LogFolder=C:\Logs"), r"C:\Conf");
        assert_eq!(read(r#"g.exe /ConfigFolder="C:\A B" /x"#), r"C:\A B");
        assert_eq!(config_folder("g.exe /s"), None);
    }
}
