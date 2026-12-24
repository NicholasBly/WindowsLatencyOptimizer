//! Scheduled tasks the app makes for itself, and the copy of the program they start.

use crate::sys::{Res, Sys};

pub const TIMER: &str = r"\LatencyOptimizer\Hold timer resolution";
pub const RESUME: &str = r"\LatencyOptimizer\Continue driver install";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// In the background from startup, before anyone signs in.
    Startup,
    /// On screen, once somebody signs in.
    SignIn,
}

/// Tasks start the program with full rights, so they must point at a folder normal programs can't
/// write to. That rules out Downloads, where the .exe usually sits.
pub fn installed_path(sys: &dyn Sys) -> String {
    sys.expand(r"%ProgramFiles%\LatencyOptimizer\LatencyOptimizer.exe")
}

pub fn install_copy(sys: &dyn Sys) -> Res<String> {
    let (from, to) = (sys.own_path(), installed_path(sys));
    if from.eq_ignore_ascii_case(&to) {
        return Ok(to);
    }
    let bytes = sys.read_file(&from)?;
    if sys.read_file(&to).is_ok_and(|old| old == bytes) {
        return Ok(to);
    }
    // The timer helper runs from this file, so it has to let go first.
    sys.stop_timer_helper();
    sys.write_file(&to, &bytes)?;
    Ok(to)
}

fn xml(program: &str, args: &str, when: When) -> String {
    let (trigger, account) = match when {
        // S-1-5-18 is the system account.
        When::Startup => ("BootTrigger", "<UserId>S-1-5-18</UserId>"),
        // S-1-5-32-545 is "anyone with an account on this PC".
        When::SignIn => ("LogonTrigger", "<GroupId>S-1-5-32-545</GroupId>"),
    };
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>Latency Optimizer</Author>
    <Description>Made by Latency Optimizer. Turning the option off in the app removes this task.</Description>
  </RegistrationInfo>
  <Triggers><{trigger}><Enabled>true</Enabled></{trigger}></Triggers>
  <Principals><Principal id="Author">{account}<RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{}</Command><Arguments>{}</Arguments></Exec></Actions>
</Task>
"#,
        escape(program),
        escape(args)
    )
}

pub fn exists(sys: &dyn Sys, name: &str) -> bool {
    sys.file_exists(&sys.expand(&format!(r"%SystemRoot%\System32\Tasks{name}")))
}

pub fn create(sys: &dyn Sys, name: &str, args: &str, when: When) -> Res<()> {
    let program = install_copy(sys)?;
    let file = format!(r"{}\task.xml", sys.data_dir()?);
    sys.write_file(&file, &crate::reg::reg_file_bytes(&xml(&program, args, when)))?;
    let result = sys.run_ok("schtasks.exe", &["/create", "/tn", name, "/xml", &file, "/f"]);
    let _ = sys.remove_file(&file);
    result.map(drop)
}

pub fn remove(sys: &dyn Sys, name: &str) -> Res<()> {
    if exists(sys, name) { sys.run_ok("schtasks.exe", &["/delete", "/tn", name, "/f"]).map(drop) } else { Ok(()) }
}

pub fn start(sys: &dyn Sys, name: &str) -> Res<()> {
    sys.run_ok("schtasks.exe", &["/run", "/tn", name]).map(drop)
}
