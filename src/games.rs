//! Tells Windows to always start certain programs with high CPU and disk priority. It's the same
//! thing Process Lasso's "Always" priority does, without needing Process Lasso.

use crate::engine::Saved;
use crate::reg::{Data, Entry, Key};
use crate::sys::{Res, Sys};
use serde::{Deserialize, Serialize};

const ROOT: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options";
const CPU: &str = "CpuPriorityClass";
const IO: &str = "IoPriority";
const HIGH: u32 = 3;

pub struct Preset {
    pub title: &'static str,
    /// Each file and whether it gets high CPU priority on top of disk priority.
    pub files: &'static [(&'static str, bool)],
}

/// Fortnite is from the guide: its anti-cheat blocks disk priority on the game itself, but passes
/// on the priority of its own starter.
pub const PRESETS: [Preset; 8] = [
    Preset {
        title: "Fortnite",
        files: &[("FortniteClient-Win64-Shipping.exe", true), ("FortniteClient-Win64-Shipping_EAC_EOS.exe", false)],
    },
    Preset { title: "Valorant", files: &[("VALORANT-Win64-Shipping.exe", true)] },
    Preset { title: "Counter-Strike 2", files: &[("cs2.exe", true)] },
    Preset { title: "Apex Legends", files: &[("r5apex_dx12.exe", true)] },
    Preset { title: "Overwatch 2", files: &[("Overwatch.exe", true)] },
    Preset { title: "Rocket League", files: &[("RocketLeague.exe", true)] },
    Preset { title: "Rainbow Six Siege", files: &[("RainbowSix.exe", true)] },
    Preset { title: "Call of Duty", files: &[("cod.exe", true)] },
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    pub exe: String,
    pub cpu: Option<u32>,
    pub io: Option<u32>,
}

impl Game {
    pub fn describe(&self) -> String {
        let level = |v: u32| match v {
            1 => "idle",
            2 => "normal",
            3 => "high",
            4 => "realtime",
            5 => "below normal",
            6 => "above normal",
            _ => "custom",
        };
        let io = |v: u32| match v {
            0 => "very low",
            1 => "low",
            2 => "normal",
            3 => "high",
            _ => "custom",
        };
        let parts: Vec<String> =
            [self.cpu.map(|v| format!("CPU {}", level(v))), self.io.map(|v| format!("disk {}", io(v)))]
                .into_iter()
                .flatten()
                .collect();
        parts.join(", ")
    }
}

fn options(exe: &str) -> Key {
    Key::lm(&format!(r"{ROOT}\{exe}\PerfOptions"))
}

/// Checks a typed name and turns a full path into just the file name.
pub fn clean_name(text: &str) -> Res<String> {
    let name = text.trim().trim_matches('"').rsplit(['\\', '/']).next().unwrap_or("").trim().to_string();
    let bad = |c: char| c.is_control() || "<>:\"|?*".contains(c);
    if name.len() < 5 || !name.to_lowercase().ends_with(".exe") || name.chars().any(bad) {
        return Err("Type the game's file name, like FortniteClient-Win64-Shipping.exe".into());
    }
    if name.eq_ignore_ascii_case("csrss.exe") {
        return Err("CSRSS has its own switch further up this page.".into());
    }
    Ok(name)
}

/// Every program that has a priority set, including ones added by other tools.
pub fn list(sys: &dyn Sys) -> Vec<Game> {
    let mut games: Vec<Game> = sys
        .subkeys(&Key::lm(ROOT))
        .into_iter()
        .filter(|exe| !exe.eq_ignore_ascii_case("csrss.exe"))
        .filter_map(|exe| {
            let key = options(&exe);
            let (cpu, io) = (sys.dword(&key, CPU), sys.dword(&key, IO));
            (cpu.is_some() || io.is_some()).then_some(Game { exe, cpu, io })
        })
        .collect();
    games.sort_by_key(|g| g.exe.to_lowercase());
    games
}

pub fn add(sys: &dyn Sys, exe: &str, cpu: bool) -> Res<()> {
    let key = options(exe);
    if cpu {
        sys.set(&key, CPU, &Data::Dword(HIGH))?;
    }
    sys.set(&key, IO, &Data::Dword(HIGH))
}

/// The registry values behind a game's levels, for a .reg file.
pub fn entries(game: &Game) -> Vec<Entry> {
    let value = |name: &str, level: Option<u32>| {
        Some(Entry { key: options(&game.exe), name: name.into(), data: Some(Data::Dword(level?)) })
    };
    [value(CPU, game.cpu), value(IO, game.io)].into_iter().flatten().collect()
}

/// Sets exactly these levels. A missing one gets removed.
pub fn put(sys: &dyn Sys, game: &Game) -> Res<()> {
    let key = options(&game.exe);
    for (name, level) in [(CPU, game.cpu), (IO, game.io)] {
        match level {
            Some(v) => sys.set(&key, name, &Data::Dword(v))?,
            None => sys.delete(&key, name)?,
        }
    }
    Ok(())
}

/// Windows has no priority set for any game, so undo just removes ours.
pub fn remove(sys: &dyn Sys, exe: &str) -> Res<()> {
    let key = options(exe);
    sys.delete(&key, CPU)?;
    sys.delete(&key, IO)?;
    sys.prune(&key);
    Ok(())
}

pub fn save(sys: &dyn Sys) -> Vec<Saved> {
    list(sys).iter().flat_map(|g| [CPU, IO].map(|name| Saved::reg(sys, &options(&g.exe), name))).flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_names_are_checked() {
        assert_eq!(clean_name(r#" "C:\Games\My Game.exe" "#).unwrap(), "My Game.exe");
        assert!(clean_name("fortnite").is_err());
        assert!(clean_name("").is_err());
        assert!(clean_name("a|b.exe").is_err());
        assert!(clean_name("csrss.exe").is_err());
    }
}
