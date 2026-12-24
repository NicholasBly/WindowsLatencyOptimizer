//! Power plans: Windows' own, the tweaked Bitsum plan from the repo, and one for laptops that only
//! changes how things run while plugged in.

use crate::reg::Key;
use crate::sys::{Res, Sys};

pub const BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
/// Fixed ids for the plans this app adds, so they can be found again and removed.
pub const TWEAKED: &str = "b17c6b07-7ea1-4d35-9c0e-4e1c6f0a16b1";
pub const PLUGGED_IN: &str = "b17c6b07-7ea1-4d35-9c0e-4e1c6f0a16b2";
const TWEAKED_FILE: &[u8] = include_bytes!("../assets/TweakedBitsum.pow");
const TWEAKED_NAME: &str = "TweakedBitsum";
const PLUGGED_IN_NAME: &str = "Low latency when plugged in";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Balanced,
    Tweaked,
    PluggedIn,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub guid: String,
    pub name: String,
}

fn schemes() -> Key {
    Key::lm(r"SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes")
}

/// `@%SystemRoot%\system32\powrprof.dll,-15,Balanced` → `Balanced`
fn plain_name(text: &str) -> String {
    if text.starts_with('@') { text.rsplit(',').next().unwrap_or(text).trim().into() } else { text.into() }
}

pub fn active(sys: &dyn Sys) -> Option<Plan> {
    let guid = sys.text(&schemes(), "ActivePowerScheme")?.to_lowercase();
    let name = sys.text(&schemes().join(&guid), "FriendlyName").map(|n| plain_name(&n)).unwrap_or_default();
    let name = match guid.as_str() {
        BALANCED if name.is_empty() => "Balanced".into(),
        _ if name.is_empty() => "Unnamed plan".into(),
        _ => name,
    };
    Some(Plan { guid, name })
}

/// Which of the choices is active. Somebody may have imported the .pow file by hand before, so its
/// name counts too.
pub fn picked(plan: &Plan) -> Option<Pick> {
    match plan.guid.as_str() {
        BALANCED => Some(Pick::Balanced),
        TWEAKED => Some(Pick::Tweaked),
        PLUGGED_IN => Some(Pick::PluggedIn),
        _ if plan.name == TWEAKED_NAME || plan.name.contains("Bitsum") => Some(Pick::Tweaked),
        _ => None,
    }
}

fn powercfg(sys: &dyn Sys, args: &[&str]) -> Res<()> {
    sys.run_ok("powercfg.exe", args).map(drop)
}

fn exists(sys: &dyn Sys, guid: &str) -> bool {
    sys.key_exists(&schemes().join(guid))
}

/// Group, setting, value while plugged in. Battery values stay as Windows has them.
const PLUGGED_IN_VALUES: [(&str, &str, &str); 4] = [
    // Processor > Core parking: keep every core awake
    ("54533251-82be-4824-96c1-47b60b740d00", "0cc5b647-c1df-4637-891a-dec35c318583", "100"),
    // Processor > Energy preference: favor speed
    ("54533251-82be-4824-96c1-47b60b740d00", "36687f9e-e3a5-4dbf-b1dc-15eb381c6863", "0"),
    // USB > Selective suspend: off
    ("2a737441-1930-4402-8d77-b2bebba308a3", "48e6b7a6-50f5-4782-a5d4-53bb8f07e226", "0"),
    // PCI Express > Link state power management: off
    ("501a4d13-42af-4429-9fd1-a8218c268e20", "ee12f906-d277-404b-b6da-e5fa1a576df5", "0"),
];

pub fn choose(sys: &dyn Sys, pick: Pick) -> Res<()> {
    match pick {
        Pick::Balanced => {
            powercfg(sys, &["/setactive", BALANCED])?;
            // Back to how Windows came, so the plans this app added go away too.
            for guid in [TWEAKED, PLUGGED_IN] {
                if exists(sys, guid) {
                    powercfg(sys, &["/delete", guid])?;
                }
            }
            Ok(())
        }
        Pick::Tweaked => {
            if !exists(sys, TWEAKED) {
                let file = format!(r"{}\TweakedBitsum.pow", sys.data_dir()?);
                sys.write_file(&file, TWEAKED_FILE)?;
                let result = powercfg(sys, &["/import", &file, TWEAKED]);
                let _ = sys.remove_file(&file);
                result?;
                powercfg(
                    sys,
                    &["/changename", TWEAKED, TWEAKED_NAME, "Bitsum Highest Performance, tweaked by Nicholas Bly."],
                )?;
            }
            powercfg(sys, &["/setactive", TWEAKED])
        }
        Pick::PluggedIn => {
            if !exists(sys, PLUGGED_IN) {
                powercfg(sys, &["/duplicatescheme", BALANCED, PLUGGED_IN])?;
                powercfg(
                    sys,
                    &["/changename", PLUGGED_IN, PLUGGED_IN_NAME, "Balanced on battery, fast when plugged in."],
                )?;
                for (group, setting, value) in PLUGGED_IN_VALUES {
                    // Laptops hide or lack some of these, which is fine.
                    let _ = sys.run("powercfg.exe", &["/setacvalueindex", PLUGGED_IN, group, setting, value]);
                }
            }
            powercfg(sys, &["/setactive", PLUGGED_IN])
        }
    }
}

/// Goes back to the plan a backup remembered. If it's gone by now, says so instead of guessing.
pub fn activate(sys: &dyn Sys, plan: &Plan) -> Res<()> {
    if active(sys).is_some_and(|p| p.guid == plan.guid) {
        return Ok(());
    }
    match picked(plan) {
        Some(pick) if !exists(sys, &plan.guid) || pick == Pick::Balanced => choose(sys, pick),
        None if !exists(sys, &plan.guid) => Err(format!("The power plan \"{}\" isn't on this PC anymore.", plan.name)),
        _ => powercfg(sys, &["/setactive", &plan.guid]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_names_are_readable() {
        assert_eq!(plain_name(r"@%SystemRoot%\system32\powrprof.dll,-15,Balanced"), "Balanced");
        assert_eq!(plain_name("Bitsum Highest Performance"), "Bitsum Highest Performance");
    }

    #[test]
    fn a_hand_imported_bitsum_plan_counts() {
        let plan =
            Plan { guid: "11111111-2222-3333-4444-555555555555".into(), name: "Bitsum Highest Performance".into() };
        assert_eq!(picked(&plan), Some(Pick::Tweaked));
    }
}
