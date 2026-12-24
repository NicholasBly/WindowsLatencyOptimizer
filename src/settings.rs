//! What the app remembers between runs.

use crate::catalog::Form;
use crate::driver::Job;
use crate::sys::{Res, Sys};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Set when the user says "this is actually a laptop".
    pub form: Option<Form>,
    /// Tweaks turned on here. If Windows or a driver resets one, the app offers to put it back.
    pub wanted: BTreeSet<String>,
    pub wanted_nvidia: BTreeSet<String>,
    pub wanted_priority: Option<u32>,
    /// Checking for updates on startup is on unless this says otherwise.
    pub skip_update_check: bool,
    pub guides_done: BTreeSet<String>,
    pub driver: Job,
}

fn file(sys: &dyn Sys) -> Res<String> {
    Ok(format!(r"{}\settings.json", sys.data_dir()?))
}

impl Settings {
    /// A missing or damaged file just means starting fresh.
    pub fn load(sys: &dyn Sys) -> Settings {
        file(sys).and_then(|f| sys.read_file(&f)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, sys: &dyn Sys) -> Res<()> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        sys.write_file(&file(sys)?, text.as_bytes())
    }
}
