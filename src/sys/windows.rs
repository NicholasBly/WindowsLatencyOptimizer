//! The real thing: Windows' own functions behind the [`Sys`] trait.

use super::{Output, Res, Sys};
use crate::hw::{GPU_CLASS, Gpu, Hardware, Monitor, NIC_CLASS, Nic, Vendor, tidy_cpu};
use crate::reg::{Data, Hive, Key};
use std::ffi::{OsStr, OsString, c_void};
use std::mem::{size_of, size_of_val, zeroed};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation as cfg;
use windows_sys::Win32::Devices::Display as disp;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Globalization::{CP_OEMCP, MultiByteToWideChar};
use windows_sys::Win32::Graphics::Gdi as gdi;
use windows_sys::Win32::Security as sec;
use windows_sys::Win32::Security::Authorization as auth;
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::System::Power as pow;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Services as svc;
use windows_sys::Win32::System::SystemInformation as info;
use windows_sys::Win32::System::Threading as thr;
use windows_sys::Win32::UI::Controls::Dialogs as dlg;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging as wm;
use windows_sys::core::{PCWSTR, w};

const NO_WINDOW: u32 = 0x0800_0000;
const NEW_CONSOLE: u32 = 0x0000_0010;
/// Started from a PowerShell 7 terminal, this points at modules the PowerShell in Windows can't load. Without
/// it, that one uses its own.
const PS7_MODULES: &str = "PSModulePath";

/// The PowerShell command that puts `new` in the place of `app` once process `pid` is gone.
pub fn swap_command(app: &Path, new: &Path, sha256: &str, pid: u32) -> Command {
    let mut c = Command::new(Windows::full_path(r"WindowsPowerShell\v1.0\powershell.exe"));
    c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", crate::update::SWAP])
        .env("LO_APP", app)
        .env("LO_NEW", new)
        .env("LO_HASH", sha256)
        .env("LO_PID", pid.to_string())
        .env_remove(PS7_MODULES)
        .current_dir(Windows::system32());
    c
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

fn narrow(units: &[u16]) -> String {
    let len = units.iter().position(|c| *c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..len])
}

/// Splits `"a\0b\0\0"` lists.
fn split_list(units: &[u16]) -> Vec<String> {
    units.split(|c| *c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
}

/// Windows' own wording for an error code, in the user's language.
fn why(code: u32) -> String {
    match code {
        ERROR_ACCESS_DENIED => "Windows said no (access denied)".into(),
        _ => std::io::Error::from_raw_os_error(code as i32).to_string(),
    }
}

fn last_error() -> String {
    // SAFETY: only reads this thread's last error.
    why(unsafe { GetLastError() })
}

/// Closes a Windows handle when it goes out of scope.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: this struct is the only owner of the handle.
            unsafe { CloseHandle(self.0) };
        }
    }
}

struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        // SAFETY: opened by `Windows::open_key` and owned here.
        unsafe { RegCloseKey(self.0) };
    }
}

struct Service(svc::SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: owned here, and checked to be valid when it was made.
        unsafe { svc::CloseServiceHandle(self.0) };
    }
}

pub struct Windows {
    /// Set when the app runs as a different account than the one that's signed in, which happens
    /// when a standard user types an admin's password. "Current user" settings then belong to them.
    other_user: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Access {
    Read,
    Write,
}

impl Default for Windows {
    fn default() -> Self {
        Self::new()
    }
}

impl Windows {
    pub fn new() -> Windows {
        // These let the app change a few settings that belong to TrustedInstaller without taking
        // ownership of anything.
        for name in ["SeBackupPrivilege", "SeRestorePrivilege", "SeShutdownPrivilege"] {
            enable_privilege(name);
        }
        let me = token_user(unsafe { thr::GetCurrentProcess() });
        let shell = shell_process().and_then(|p| token_user(p.0));
        let other_user = match (me, shell) {
            (Some(me), Some(shell)) if me != shell => Some(shell),
            _ => None,
        };
        Windows { other_user }
    }

    fn locate(&self, key: &Key) -> (HKEY, String) {
        match (key.hive, &self.other_user) {
            (Hive::Lm, _) => (HKEY_LOCAL_MACHINE, key.path.clone()),
            (Hive::U, _) => (HKEY_USERS, key.path.clone()),
            (Hive::Cu, None) => (HKEY_CURRENT_USER, key.path.clone()),
            (Hive::Cu, Some(sid)) => (HKEY_USERS, format!("{sid}\\{}", key.path)),
        }
    }

    fn open_key(&self, key: &Key, access: Access) -> Result<RegKey, u32> {
        let (root, path) = self.locate(key);
        let path = wide(path);
        let mut handle: HKEY = null_mut();
        let rights = KEY_WOW64_64KEY | if access == Access::Read { KEY_READ } else { KEY_READ | KEY_SET_VALUE };
        // SAFETY: the path is null-terminated and outlives the calls, and the handle is written only
        // on success.
        unsafe {
            let status = if access == Access::Read {
                RegOpenKeyExW(root, path.as_ptr(), 0, rights, &mut handle)
            } else {
                let make = |options: u32, handle: &mut HKEY| {
                    RegCreateKeyExW(root, path.as_ptr(), 0, null(), options, rights, null(), handle, null_mut())
                };
                match make(REG_OPTION_NON_VOLATILE, &mut handle) {
                    // A few keys belong to TrustedInstaller. Backup and restore rights are the
                    // documented way for an administrator to write to those.
                    ERROR_ACCESS_DENIED => make(REG_OPTION_BACKUP_RESTORE, &mut handle),
                    status => status,
                }
            };
            if status == ERROR_SUCCESS { Ok(RegKey(handle)) } else { Err(status) }
        }
    }

    fn system32() -> PathBuf {
        static DIR: OnceLock<PathBuf> = OnceLock::new();
        DIR.get_or_init(|| {
            let mut buf = [0u16; 260];
            // SAFETY: the buffer size is passed in.
            let len = unsafe { info::GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
            if len == 0 || len > buf.len() {
                return PathBuf::from(r"C:\Windows\System32");
            }
            PathBuf::from(OsString::from_wide(&buf[..len]))
        })
        .clone()
    }

    /// Programs are always started by full path, so a file with the same name next to the app can't
    /// be picked up instead.
    fn full_path(program: &str) -> PathBuf {
        let p = Path::new(program);
        if p.is_absolute() { p.to_path_buf() } else { Self::system32().join(p) }
    }

    /// The account of whoever is sitting at the PC. `None` for the background copy, which runs before
    /// anyone signs in.
    fn person(&self) -> Option<String> {
        const SYSTEM: &str = "S-1-5-18";
        let me = || token_user(unsafe { thr::GetCurrentProcess() });
        self.other_user.clone().or_else(me).filter(|sid| sid != SYSTEM)
    }

    fn profile_dir(&self) -> Option<String> {
        let sid = self.other_user.as_ref()?;
        let key = Key::lm(&format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\{sid}"));
        self.text(&key, "ProfileImagePath").map(|p| expand_env(&p))
    }
}

fn expand_env(text: &str) -> String {
    let source = wide(text);
    let mut buf = vec![0u16; 1024];
    // SAFETY: the buffer size is passed in, and the result says how much was written.
    let len = unsafe {
        windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW(
            source.as_ptr(),
            buf.as_mut_ptr(),
            buf.len() as u32,
        )
    } as usize;
    if len == 0 || len > buf.len() { text.to_string() } else { narrow(&buf) }
}

// ───────────── accounts ─────────────

fn enable_privilege(name: &str) {
    // SAFETY: the token is closed by `Owned`, and the struct holds exactly one privilege.
    unsafe {
        let mut token = null_mut();
        if thr::OpenProcessToken(thr::GetCurrentProcess(), sec::TOKEN_ADJUST_PRIVILEGES | sec::TOKEN_QUERY, &mut token)
            == 0
        {
            return;
        }
        let token = Owned(token);
        let mut change: sec::TOKEN_PRIVILEGES = zeroed();
        change.PrivilegeCount = 1;
        change.Privileges[0].Attributes = sec::SE_PRIVILEGE_ENABLED;
        if sec::LookupPrivilegeValueW(null(), wide(name).as_ptr(), &mut change.Privileges[0].Luid) != 0 {
            sec::AdjustTokenPrivileges(token.0, 0, &change, 0, null_mut(), null_mut());
        }
    }
}

/// The account a process runs as, like `S-1-5-21-...-1001`.
fn token_user(process: HANDLE) -> Option<String> {
    // SAFETY: the buffer is aligned for TOKEN_USER and its size is passed in. The text Windows
    // allocates is copied and then freed.
    unsafe {
        let mut token = null_mut();
        if thr::OpenProcessToken(process, sec::TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = Owned(token);
        let mut buf = [0u64; 32];
        let mut size = 0;
        let room = size_of_val(&buf) as u32;
        if sec::GetTokenInformation(token.0, sec::TokenUser, buf.as_mut_ptr().cast(), room, &mut size) == 0 {
            return None;
        }
        let user = &*buf.as_ptr().cast::<sec::TOKEN_USER>();
        sid_text(user.User.Sid)
    }
}

/// `S-1-5-...`
///
/// # Safety
/// `sid` has to point to a valid account id.
unsafe fn sid_text(sid: sec::PSID) -> Option<String> {
    // SAFETY: the text Windows allocates is copied up to its end and then freed.
    unsafe {
        let mut text = null_mut();
        if auth::ConvertSidToStringSidW(sid, &mut text) == 0 {
            return None;
        }
        let out = narrow(std::slice::from_raw_parts(text, (0..).take_while(|i| *text.add(*i) != 0).count()));
        LocalFree(text.cast());
        Some(out)
    }
}

/// The desktop's own process, which runs as the person who's signed in.
fn shell_process() -> Option<Owned> {
    // SAFETY: `pid` is only used if the window exists.
    unsafe {
        let window = wm::GetShellWindow();
        let mut pid = 0;
        if window.is_null() || wm::GetWindowThreadProcessId(window, &mut pid) == 0 {
            return None;
        }
        let process = thr::OpenProcess(thr::PROCESS_QUERY_INFORMATION, 0, pid);
        (!process.is_null()).then_some(Owned(process))
    }
}

/// Starts a program as the signed-in user without administrator rights.
fn start_as_user(command: &str) -> bool {
    let Some(shell) = shell_process() else { return false };
    // SAFETY: every handle is closed by `Owned`, and the command line is a writable buffer as
    // CreateProcessWithTokenW asks for.
    unsafe {
        let mut token = null_mut();
        if thr::OpenProcessToken(shell.0, sec::TOKEN_DUPLICATE, &mut token) == 0 {
            return false;
        }
        let token = Owned(token);
        let rights = sec::TOKEN_QUERY
            | sec::TOKEN_ASSIGN_PRIMARY
            | sec::TOKEN_DUPLICATE
            | sec::TOKEN_ADJUST_DEFAULT
            | sec::TOKEN_ADJUST_SESSIONID;
        let mut copy = null_mut();
        if sec::DuplicateTokenEx(token.0, rights, null(), sec::SecurityImpersonation, sec::TokenPrimary, &mut copy) == 0
        {
            return false;
        }
        let copy = Owned(copy);
        let mut line = wide(command);
        let mut startup: thr::STARTUPINFOW = zeroed();
        startup.cb = size_of::<thr::STARTUPINFOW>() as u32;
        let mut process: thr::PROCESS_INFORMATION = zeroed();
        let ok = thr::CreateProcessWithTokenW(
            copy.0,
            0,
            null(),
            line.as_mut_ptr(),
            0,
            null(),
            null(),
            &startup,
            &mut process,
        );
        if ok == 0 {
            return false;
        }
        drop((Owned(process.hProcess), Owned(process.hThread)));
        true
    }
}

// ───────────── the PC ─────────────

/// Instance ids of devices that are plugged in right now.
fn devices(filter: &str, by: u32) -> Vec<String> {
    let filter = wide(filter);
    let flags = by | cfg::CM_GETIDLIST_FILTER_PRESENT;
    // SAFETY: the list is asked for its size first, then filled into a buffer of that size.
    unsafe {
        let mut size = 0;
        if cfg::CM_Get_Device_ID_List_SizeW(&mut size, filter.as_ptr(), flags) != cfg::CR_SUCCESS || size == 0 {
            return vec![];
        }
        let mut buf = vec![0u16; size as usize];
        if cfg::CM_Get_Device_ID_ListW(filter.as_ptr(), buf.as_mut_ptr(), size, flags) != cfg::CR_SUCCESS {
            return vec![];
        }
        split_list(&buf)
    }
}

/// The interrupt number Windows gave a device. Message-signaled ones look like huge numbers.
fn device_irq(instance: &str) -> Option<u32> {
    const RES_TYPE_IRQ: u32 = 4;
    // SAFETY: each handle is freed right after it's used, and the buffer is as big as Windows says.
    unsafe {
        let mut node = 0;
        if cfg::CM_Locate_DevNodeW(&mut node, wide(instance).as_ptr(), cfg::CM_LOCATE_DEVNODE_NORMAL) != cfg::CR_SUCCESS
        {
            return None;
        }
        let mut conf = 0;
        if cfg::CM_Get_First_Log_Conf(&mut conf, node, cfg::ALLOC_LOG_CONF) != cfg::CR_SUCCESS {
            return None;
        }
        let mut res = 0;
        let mut found = None;
        if cfg::CM_Get_Next_Res_Des(&mut res, conf, RES_TYPE_IRQ, null_mut(), 0) == cfg::CR_SUCCESS {
            let mut size = 0;
            if cfg::CM_Get_Res_Des_Data_Size(&mut size, res, 0) == cfg::CR_SUCCESS {
                let mut buf = vec![0u64; (size as usize).div_ceil(8).max(4)];
                if cfg::CM_Get_Res_Des_Data(res, buf.as_mut_ptr().cast(), size, 0) == cfg::CR_SUCCESS {
                    // IRQ_DES starts with three DWORDs (count, type, flags), then the number.
                    found = Some(*buf.as_ptr().cast::<u32>().add(3));
                }
            }
            cfg::CM_Free_Res_Des_Handle(res);
        }
        cfg::CM_Free_Log_Conf_Handle(conf);
        found
    }
}

/// After DDU, Windows runs the card with its own basic driver and forgets what it's called.
fn gpu_name(name: Option<String>, vendor: Vendor) -> String {
    match name {
        Some(n) if !n.starts_with("Microsoft Basic") => n,
        _ => match vendor {
            Vendor::Nvidia => "NVIDIA card without its driver".into(),
            Vendor::Amd => "AMD card without its driver".into(),
            Vendor::Intel => "Intel graphics without its driver".into(),
            Vendor::Other => "Graphics card".into(),
        },
    }
}

fn monitors() -> (Vec<Monitor>, u32) {
    let mut list = Vec::new();
    let mut scale = 100;
    // SAFETY: Windows fills arrays whose sizes were asked for first, and every struct carries its size.
    unsafe {
        let (mut paths, mut modes) = (0, 0);
        if disp::GetDisplayConfigBufferSizes(disp::QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != ERROR_SUCCESS {
            return (list, scale);
        }
        let mut path: Vec<disp::DISPLAYCONFIG_PATH_INFO> = vec![zeroed(); paths as usize];
        let mut mode: Vec<disp::DISPLAYCONFIG_MODE_INFO> = vec![zeroed(); modes as usize];
        let status = disp::QueryDisplayConfig(
            disp::QDC_ONLY_ACTIVE_PATHS,
            &mut paths,
            path.as_mut_ptr(),
            &mut modes,
            mode.as_mut_ptr(),
            null_mut(),
        );
        if status != ERROR_SUCCESS {
            return (list, scale);
        }
        for p in path.iter().take(paths as usize) {
            let mut target: disp::DISPLAYCONFIG_TARGET_DEVICE_NAME = zeroed();
            target.header.r#type = disp::DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            target.header.size = size_of_val(&target) as u32;
            target.header.adapterId = p.targetInfo.adapterId;
            target.header.id = p.targetInfo.id;
            disp::DisplayConfigGetDeviceInfo(&mut target.header);
            let mut source: disp::DISPLAYCONFIG_SOURCE_DEVICE_NAME = zeroed();
            source.header.r#type = disp::DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            source.header.size = size_of_val(&source) as u32;
            source.header.adapterId = p.sourceInfo.adapterId;
            source.header.id = p.sourceInfo.id;
            if disp::DisplayConfigGetDeviceInfo(&mut source.header) != 0 {
                continue;
            }

            let device = source.viewGdiDeviceName.as_ptr();
            let mut now: gdi::DEVMODEW = zeroed();
            now.dmSize = size_of::<gdi::DEVMODEW>() as u16;
            if gdi::EnumDisplaySettingsW(device, gdi::ENUM_CURRENT_SETTINGS, &mut now) == 0 {
                continue;
            }
            let mut max = now.dmDisplayFrequency;
            let mut i = 0;
            let mut m: gdi::DEVMODEW = zeroed();
            m.dmSize = size_of::<gdi::DEVMODEW>() as u16;
            while gdi::EnumDisplaySettingsW(device, i, &mut m) != 0 {
                if (m.dmPelsWidth, m.dmPelsHeight) == (now.dmPelsWidth, now.dmPelsHeight) {
                    max = max.max(m.dmDisplayFrequency);
                }
                i += 1;
            }
            let at = now.Anonymous1.Anonymous2.dmPosition;
            let screen = gdi::MonitorFromPoint(POINT { x: at.x, y: at.y }, gdi::MONITOR_DEFAULTTONEAREST);
            let (mut dx, mut dy) = (96, 96);
            GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            scale = scale.max(dx * 100 / 96);
            let name = narrow(&target.monitorFriendlyDeviceName);
            list.push(Monitor {
                name: if name.is_empty() { "Built-in screen".into() } else { name },
                width: now.dmPelsWidth,
                height: now.dmPelsHeight,
                hz: now.dmDisplayFrequency,
                max_hz: max,
            });
        }
    }
    (list, scale)
}

fn core_count() -> u32 {
    // SAFETY: the size is asked for first. Entries are read as bytes using the size each one states.
    unsafe {
        let mut size = 0;
        info::GetLogicalProcessorInformationEx(info::RelationProcessorCore, null_mut(), &mut size);
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        if size == 0
            || info::GetLogicalProcessorInformationEx(info::RelationProcessorCore, buf.as_mut_ptr().cast(), &mut size)
                == 0
        {
            return 0;
        }
        let bytes = std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), size as usize);
        let (mut at, mut cores) = (0, 0);
        while at + 8 <= bytes.len() {
            let step = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
            if step == 0 {
                break;
            }
            at += step;
            cores += 1;
        }
        cores
    }
}

impl Windows {
    fn adapters(&self, class: &str) -> Vec<(String, Key)> {
        let guid = class.rsplit('\\').next().unwrap_or("");
        devices(guid, cfg::CM_GETIDLIST_FILTER_CLASS)
            .into_iter()
            .filter_map(|id| {
                let driver = self.text(&Key::lm(&format!(r"SYSTEM\CurrentControlSet\Enum\{id}")), "Driver")?;
                Some((id, Key::lm(&format!(r"SYSTEM\CurrentControlSet\Control\Class\{driver}"))))
            })
            .collect()
    }

    fn windows_name(&self, build: u32) -> String {
        let key = Key::lm(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        let edition = match self.text(&key, "EditionID").as_deref() {
            Some("Core" | "CoreSingleLanguage" | "CoreCountrySpecific") => " Home",
            Some("Professional") => " Pro",
            Some("Enterprise" | "EnterpriseS") => " Enterprise",
            Some("Education") => " Education",
            _ => "",
        };
        let version = self.text(&key, "DisplayVersion").unwrap_or_default();
        format!("Windows {}{edition} {version}", if build >= 22000 { 11 } else { 10 }).trim().to_string()
    }
}

impl Sys for Windows {
    fn scan(&self) -> Hardware {
        let version = Key::lm(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        let build = self.text(&version, "CurrentBuildNumber").and_then(|b| b.parse().ok()).unwrap_or(0);
        let cpu = Key::lm(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
        let bios = Key::lm(r"HARDWARE\DESCRIPTION\System\BIOS");
        let secure = Key::lm(r"SYSTEM\CurrentControlSet\Control\SecureBoot\State");

        let gpus = self
            .adapters(GPU_CLASS)
            .into_iter()
            // Remote desktop and virtual screens show up here too.
            .filter(|(id, _)| id.starts_with("PCI\\"))
            .map(|(instance, class)| Gpu {
                name: gpu_name(self.text(&class, "DriverDesc"), Vendor::from_id(&instance)),
                vendor: Vendor::from_id(&instance),
                driver: self.text(&class, "DriverVersion").unwrap_or_default(),
                irq: device_irq(&instance),
                class_key: Some(class),
                instance,
            })
            .collect();
        let nics = self
            .adapters(NIC_CLASS)
            .into_iter()
            .filter(|(id, _)| id.starts_with("PCI\\") || id.starts_with("USB\\"))
            .map(|(_, class)| Nic {
                name: self.text(&class, "DriverDesc").unwrap_or_else(|| "Network adapter".into()),
                // 71 is Wi-Fi in the standard list of network types.
                wifi: self.dword(&class, "*IfType") == Some(71),
                class_key: Some(class),
            })
            .collect();
        let (monitors, scale) = monitors();

        // SAFETY: plain calls that fill structs of the size they're told.
        let (role, status, ram_kb, threads, safe_mode) = unsafe {
            let mut status: pow::SYSTEM_POWER_STATUS = zeroed();
            pow::GetSystemPowerStatus(&mut status);
            let mut ram_kb = 0u64;
            if info::GetPhysicallyInstalledSystemMemory(&mut ram_kb) == 0 {
                let mut memory: info::MEMORYSTATUSEX = zeroed();
                memory.dwLength = size_of::<info::MEMORYSTATUSEX>() as u32;
                info::GlobalMemoryStatusEx(&mut memory);
                ram_kb = memory.ullTotalPhys / 1024;
            }
            (
                pow::PowerDeterminePlatformRoleEx(pow::POWER_PLATFORM_ROLE_V2),
                status,
                ram_kb,
                thr::GetActiveProcessorCount(thr::ALL_PROCESSOR_GROUPS),
                wm::GetSystemMetrics(wm::SM_CLEANBOOT) != 0,
            )
        };
        // 128 means no battery, 255 means Windows doesn't know.
        let battery = !matches!(status.BatteryFlag, 128..=255);
        let laptop = match role {
            pow::PlatformRoleMobile | pow::PlatformRoleSlate => true,
            pow::PlatformRoleUnspecified => battery,
            _ => false,
        };
        let boot_entry = self.run("bcdedit.exe", &["/enum", "{current}", "/v"]).ok().and_then(|o| {
            let start = o.text.find('{')?;
            let guid = o.text.get(start..start + 38)?;
            guid.ends_with('}').then(|| guid.to_string())
        });
        let discord = ["discord", "discordptb", "discordcanary"]
            .iter()
            .map(|n| self.expand(&format!(r"%APPDATA%\{n}\settings.json")))
            .filter(|p| self.file_exists(p))
            .collect();
        let office = [
            r"SOFTWARE\Microsoft\Office\ClickToRun\Configuration",
            r"SOFTWARE\Microsoft\Office\16.0\Word\InstallRoot",
            r"SOFTWARE\Microsoft\Office\15.0\Word\InstallRoot",
        ];
        let board = |name| self.text(&bios, name).unwrap_or_default().trim().to_string();

        Hardware {
            gpus,
            nics,
            monitors,
            laptop,
            on_battery: battery && status.ACLineStatus == 0,
            cpu: tidy_cpu(&self.text(&cpu, "ProcessorNameString").unwrap_or_else(|| "Unknown CPU".into())),
            cores: core_count(),
            threads,
            ram_gb: (ram_kb as f64 / 1_048_576.0).round() as u32,
            board: format!("{} {}", board("BaseBoardManufacturer"), board("BaseBoardProduct")).trim().to_string(),
            windows: self.windows_name(build),
            build,
            revision: self.dword(&version, "UBR").unwrap_or(0),
            scale,
            secure_boot: self.dword(&secure, "UEFISecureBootEnabled").map(|v| v == 1),
            safe_mode,
            nvidia_telemetry: crate::driver::telemetry_file(self),
            hpet: devices(r"ACPI\PNP0103", cfg::CM_GETIDLIST_FILTER_ENUMERATOR),
            boot_entry,
            office: office.iter().any(|k| self.key_exists(&Key::lm(k))),
            discord,
            xbox_app: self.key_exists(&Key::lm(r"SYSTEM\CurrentControlSet\Services\GamingServices")),
        }
    }

    fn get(&self, key: &Key, name: &str) -> Res<Option<Data>> {
        let handle = match self.open_key(key, Access::Read) {
            Ok(h) => h,
            Err(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => return Ok(None),
            Err(e) => return Err(why(e)),
        };
        let name = wide(name);
        let mut buf = vec![0u8; 256];
        loop {
            let (mut kind, mut size) = (0, buf.len() as u32);
            // SAFETY: the buffer's real size is passed in, and Windows reports how much it needs.
            let status =
                unsafe { RegQueryValueExW(handle.0, name.as_ptr(), null(), &mut kind, buf.as_mut_ptr(), &mut size) };
            match status {
                ERROR_SUCCESS => return Ok(Some(Data::from_raw(kind, &buf[..size as usize]))),
                ERROR_FILE_NOT_FOUND => return Ok(None),
                ERROR_MORE_DATA => buf.resize((size as usize).max(buf.len() * 2), 0),
                e => return Err(why(e)),
            }
        }
    }

    fn set(&self, key: &Key, name: &str, data: &Data) -> Res<()> {
        let fail = |e| format!("Couldn't write {name} in {key}: {}", why(e));
        let handle = self.open_key(key, Access::Write).map_err(fail)?;
        let (kind, bytes) = data.to_raw();
        // An empty list in Rust points at nothing real, and Windows refuses to look there.
        let start = if bytes.is_empty() { null() } else { bytes.as_ptr() };
        // SAFETY: pointer and length describe the same buffer.
        match unsafe { RegSetValueExW(handle.0, wide(name).as_ptr(), 0, kind, start, bytes.len() as u32) } {
            ERROR_SUCCESS => Ok(()),
            e => Err(fail(e)),
        }
    }

    fn delete(&self, key: &Key, name: &str) -> Res<()> {
        if self.get(key, name)?.is_none() {
            return Ok(());
        }
        let fail = |e| format!("Couldn't delete {name} in {key}: {}", why(e));
        let handle = self.open_key(key, Access::Write).map_err(fail)?;
        // SAFETY: the name is null-terminated.
        match unsafe { RegDeleteValueW(handle.0, wide(name).as_ptr()) } {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            e => Err(fail(e)),
        }
    }

    fn key_exists(&self, key: &Key) -> bool {
        self.open_key(key, Access::Read).is_ok()
    }

    fn subkeys(&self, key: &Key) -> Vec<String> {
        let Ok(handle) = self.open_key(key, Access::Read) else { return vec![] };
        let mut out = Vec::new();
        loop {
            // Key names are at most 255 characters.
            let mut buf = [0u16; 256];
            let mut len = buf.len() as u32;
            // SAFETY: the buffer's size is passed in.
            let status = unsafe {
                RegEnumKeyExW(
                    handle.0,
                    out.len() as u32,
                    buf.as_mut_ptr(),
                    &mut len,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                return out;
            }
            out.push(narrow(&buf));
        }
    }

    fn values(&self, key: &Key) -> Vec<(String, Data)> {
        let Ok(handle) = self.open_key(key, Access::Read) else { return vec![] };
        let mut names = Vec::new();
        // Value names can be up to 16,383 characters.
        let mut buf = vec![0u16; 16384];
        loop {
            let mut len = buf.len() as u32;
            // SAFETY: the buffer's size is passed in. The data isn't asked for here.
            let status = unsafe {
                RegEnumValueW(
                    handle.0,
                    names.len() as u32,
                    buf.as_mut_ptr(),
                    &mut len,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            names.push(narrow(&buf[..len as usize]));
        }
        names.into_iter().filter_map(|n| self.get(key, &n).ok().flatten().map(|d| (n, d))).collect()
    }

    fn delete_empty_key(&self, key: &Key) -> Res<()> {
        let (root, path) = self.locate(key);
        // SAFETY: the path is null-terminated. Windows refuses to delete a key that has subkeys.
        match unsafe { RegDeleteKeyExW(root, wide(path).as_ptr(), KEY_WOW64_64KEY, 0) } {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            e => Err(why(e)),
        }
    }

    fn run(&self, program: &str, args: &[&str]) -> Res<Output> {
        let path = Self::full_path(program);
        let out = Command::new(&path)
            .args(args)
            .env_remove(PS7_MODULES)
            .current_dir(Self::system32())
            .creation_flags(NO_WINDOW)
            .output()
            .map_err(|e| format!("Couldn't start {program}: {e}"))?;
        let mut bytes = out.stdout;
        bytes.extend(out.stderr);
        Ok(Output { code: out.status.code().unwrap_or(-1), text: oem_text(&bytes) })
    }

    fn open(&self, target: &str, args: &str) -> Res<()> {
        // Web pages, Settings pages and Store apps belong to the signed-in user, not to an administrator.
        let web = target.starts_with("https:") || target.starts_with("http:");
        let own = ["ms-", "shell:", "windowsdefender:"].iter().any(|p| target.starts_with(p));
        if (web || own) && !target.contains(['"', ' ']) {
            let helper = if web {
                format!("\"{}\" url.dll,FileProtocolHandler", Self::system32().join("rundll32.exe").display())
            } else {
                format!("\"{}\"", expand_env(r"%SystemRoot%\explorer.exe"))
            };
            if start_as_user(&format!("{helper} {target}")) {
                return Ok(());
            }
        }
        let folder = wide(Self::system32());
        // SAFETY: all strings are null-terminated and outlive the call.
        let result = unsafe {
            CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
            let r = ShellExecuteW(
                null_mut(),
                null(),
                wide(target).as_ptr(),
                wide(args).as_ptr(),
                folder.as_ptr(),
                wm::SW_SHOWNORMAL,
            );
            CoUninitialize();
            r
        };
        // Anything above 32 means it worked.
        if result as isize > 32 { Ok(()) } else { Err(format!("Windows couldn't open {target}")) }
    }

    fn terminal(&self, command: &str) -> Res<()> {
        Command::new(Self::full_path(r"WindowsPowerShell\v1.0\powershell.exe"))
            .args(["-NoProfile", "-NoExit", "-ExecutionPolicy", "Bypass", "-Command", command])
            .env_remove(PS7_MODULES)
            .current_dir(Self::system32())
            .creation_flags(NEW_CONSOLE)
            .spawn()
            .map(drop)
            .map_err(|e| format!("Couldn't open PowerShell: {e}"))
    }

    fn swap_program(&self, new: &str, sha256: &str) -> Res<()> {
        let app = std::env::current_exe().map_err(|e| format!("Couldn't find the app's own file: {e}"))?;
        swap_command(&app, Path::new(new), sha256, std::process::id())
            .creation_flags(NEW_CONSOLE)
            .spawn()
            .map(drop)
            .map_err(|e| format!("Couldn't open PowerShell: {e}"))
    }

    fn pick_file(&self, title: &str, extension: &str, save_as: Option<&str>) -> Option<String> {
        let mut buf = [0u16; 1024];
        if let Some(name) = save_as {
            let name = wide(name);
            buf[..name.len()].copy_from_slice(&name);
        }
        let filter: Vec<u16> = format!("{extension} files\0*.{extension}\0All files\0*.*\0\0").encode_utf16().collect();
        let (title, extension) = (wide(title), wide(extension));
        // SAFETY: every pointer in the struct outlives the call, and the buffer's size is given.
        unsafe {
            let mut open: dlg::OPENFILENAMEW = zeroed();
            open.lStructSize = size_of::<dlg::OPENFILENAMEW>() as u32;
            open.hwndOwner = wm::GetForegroundWindow();
            open.lpstrFilter = filter.as_ptr();
            open.lpstrFile = buf.as_mut_ptr();
            open.nMaxFile = buf.len() as u32;
            open.lpstrTitle = title.as_ptr();
            open.lpstrDefExt = extension.as_ptr();
            open.Flags = dlg::OFN_EXPLORER | dlg::OFN_NOCHANGEDIR | dlg::OFN_PATHMUSTEXIST;
            CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
            let ok = if save_as.is_some() {
                open.Flags |= dlg::OFN_OVERWRITEPROMPT;
                dlg::GetSaveFileNameW(&mut open)
            } else {
                open.Flags |= dlg::OFN_FILEMUSTEXIST;
                dlg::GetOpenFileNameW(&mut open)
            };
            CoUninitialize();
            (ok != 0).then(|| narrow(&buf))
        }
    }

    fn set_service_start(&self, name: &str, start: u32) -> Res<()> {
        // SAFETY: handles are checked before use and closed by `Service`.
        unsafe {
            let manager = svc::OpenSCManagerW(null(), null(), svc::SC_MANAGER_CONNECT);
            if manager.is_null() {
                return Err(last_error());
            }
            let manager = Service(manager);
            let rights =
                svc::SERVICE_CHANGE_CONFIG | svc::SERVICE_STOP | svc::SERVICE_START | svc::SERVICE_QUERY_STATUS;
            let handle = svc::OpenServiceW(manager.0, wide(name).as_ptr(), rights);
            let keep = svc::SERVICE_NO_CHANGE;
            if handle.is_null()
                || svc::ChangeServiceConfigW(
                    handle,
                    keep,
                    start,
                    keep,
                    null(),
                    null(),
                    null_mut(),
                    null(),
                    null(),
                    null(),
                    null(),
                ) == 0
            {
                // Some services only let Windows itself reconfigure them. The registry has the same setting.
                if !handle.is_null() {
                    drop(Service(handle));
                }
                return self.set(&crate::engine::service_key(name), "Start", &Data::Dword(start));
            }
            let service = Service(handle);
            match start {
                4 => {
                    let mut status = zeroed();
                    svc::ControlService(service.0, svc::SERVICE_CONTROL_STOP, &mut status);
                }
                2 => {
                    svc::StartServiceW(service.0, 0, null());
                }
                _ => {}
            }
            Ok(())
        }
    }

    fn is_running(&self, exe: &str) -> bool {
        // SAFETY: the struct carries its size, and the snapshot is closed by `Owned`.
        unsafe {
            let snapshot = Owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0));
            let mut entry: PROCESSENTRY32W = zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snapshot.0, &mut entry);
            while more != 0 {
                if narrow(&entry.szExeFile).eq_ignore_ascii_case(exe) {
                    return true;
                }
                more = Process32NextW(snapshot.0, &mut entry);
            }
            false
        }
    }

    fn refresh_mouse(&self) -> Res<()> {
        let key = Key::cu(r"Control Panel\Mouse");
        let number = |name| self.text(&key, name).and_then(|t| t.parse::<i32>().ok()).unwrap_or(0);
        let mut values = [number("MouseThreshold1"), number("MouseThreshold2"), number("MouseSpeed")];
        // SAFETY: SPI_SETMOUSE reads exactly three integers.
        let ok = unsafe {
            wm::SystemParametersInfoW(wm::SPI_SETMOUSE, 0, values.as_mut_ptr().cast::<c_void>(), wm::SPIF_SENDCHANGE)
        };
        if ok != 0 { Ok(()) } else { Err("Saved, but it needs a sign-out to kick in.".into()) }
    }

    fn announce(&self, area: &str) {
        let area = wide(area);
        // SAFETY: the text outlives the call, which gives up after a second.
        unsafe {
            wm::SendMessageTimeoutW(
                wm::HWND_BROADCAST,
                wm::WM_SETTINGCHANGE,
                0,
                area.as_ptr() as LPARAM,
                wm::SMTO_ABORTIFHUNG,
                1000,
                null_mut(),
            );
        }
    }

    fn read_file(&self, path: &str) -> Res<Vec<u8>> {
        std::fs::read(path).map_err(|e| format!("Couldn't read {path}: {e}"))
    }

    fn write_file(&self, path: &str, bytes: &[u8]) -> Res<()> {
        let fail = |e: std::io::Error| format!("Couldn't save {path}: {e}");
        if let Some(folder) = Path::new(path).parent() {
            std::fs::create_dir_all(folder).map_err(fail)?;
        }
        if let Ok(meta) = std::fs::metadata(path)
            && meta.permissions().readonly()
        {
            let mut p = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            p.set_readonly(false);
            std::fs::set_permissions(path, p).map_err(fail)?;
        }
        let temp = format!("{path}.new");
        // Always a brand new file, so nothing that was waiting there under this name can redirect it.
        let _ = std::fs::remove_file(&temp);
        let mut new = std::fs::File::create_new(&temp).map_err(fail)?;
        std::io::Write::write_all(&mut new, bytes).map_err(fail)?;
        drop(new);
        std::fs::rename(&temp, path).or_else(|_| {
            // An antivirus can block the swap but allow writing.
            let _ = std::fs::remove_file(&temp);
            std::fs::write(path, bytes).map_err(fail)
        })
    }

    fn file_exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }

    fn remove_file(&self, path: &str) -> Res<()> {
        let p = Path::new(path);
        let result = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
        match result {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Couldn't delete {path}: {e}")),
            _ => Ok(()),
        }
    }

    fn list_dir(&self, path: &str) -> Vec<String> {
        std::fs::read_dir(path)
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default()
    }

    fn expand(&self, path: &str) -> String {
        let path = match self.profile_dir() {
            Some(home) => path
                .replace("%APPDATA%", &format!(r"{home}\AppData\Roaming"))
                .replace("%LOCALAPPDATA%", &format!(r"{home}\AppData\Local"))
                .replace("%USERPROFILE%", &home),
            None => path.to_string(),
        };
        expand_env(&path)
    }

    fn data_dir(&self) -> Res<String> {
        let dir = expand_env(r"%ProgramData%\LatencyOptimizer");
        static READY: OnceLock<Res<()>> = OnceLock::new();
        READY.get_or_init(|| lock_down(&dir, self.person().as_deref())).clone()?;
        Ok(dir)
    }

    fn own_path(&self) -> String {
        std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn timer(&self) -> Res<(u32, u32, u32)> {
        let (query, _) = timer_calls()?;
        let (mut coarsest, mut finest, mut now) = (0, 0, 0);
        // SAFETY: writes three numbers.
        if unsafe { query(&mut coarsest, &mut finest, &mut now) } < 0 {
            return Err("Windows didn't say how the timer is set.".into());
        }
        Ok((coarsest, finest, now))
    }

    fn time_sleep(&self, resolution: u32, samples: u32) -> Res<Vec<f64>> {
        let (_, set) = timer_calls()?;
        let mut out = Vec::with_capacity(samples as usize);
        // SAFETY: plain calls with numbers. The priority and the timer request are put back at the end.
        unsafe {
            let (mut now, mut per_second) = (0, 0);
            if set(resolution, 1, &mut now) < 0 {
                return Err("Windows didn't accept that timer value.".into());
            }
            QueryPerformanceFrequency(&mut per_second);
            let thread = thr::GetCurrentThread();
            let before = thr::GetThreadPriority(thread);
            // So the numbers show the timer, not whatever else is running.
            thr::SetThreadPriority(thread, thr::THREAD_PRIORITY_TIME_CRITICAL);
            for i in 0..samples + 10 {
                let (mut start, mut end) = (0, 0);
                QueryPerformanceCounter(&mut start);
                // Not std's sleep, which uses a different kind of timer.
                thr::Sleep(1);
                QueryPerformanceCounter(&mut end);
                // The first few run while the new resolution settles in.
                if i >= 10 {
                    out.push((end - start) as f64 * 1000.0 / per_second.max(1) as f64);
                }
            }
            thr::SetThreadPriority(thread, before);
            set(resolution, 0, &mut now);
        }
        Ok(out)
    }

    fn stop_timer_helper(&self) {
        // SAFETY: each handle is checked and closed.
        unsafe {
            for _ in 0..40 {
                let stop = thr::OpenEventW(thr::EVENT_MODIFY_STATE, 0, STOP_EVENT);
                if stop.is_null() {
                    return;
                }
                thr::SetEvent(stop);
                CloseHandle(stop);
                // The event disappears together with the background copy.
                thr::Sleep(50);
            }
        }
    }

    fn nvidia(&self) -> Res<Box<dyn crate::nvidia::Drs>> {
        Ok(Box::new(crate::nvidia::nvapi::Session::open()?))
    }

    fn now(&self) -> (u16, u16, u16, u16, u16, u16) {
        // SAFETY: fills a plain struct.
        let t = unsafe {
            let mut t = zeroed();
            info::GetLocalTime(&mut t);
            t
        };
        (t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
    }
}

// ───────────── timer ─────────────

type QueryTimer = unsafe extern "system" fn(*mut u32, *mut u32, *mut u32) -> i32;
type SetTimer = unsafe extern "system" fn(u32, u8, *mut u32) -> i32;

/// The two functions for reading and setting the timer aren't in Microsoft's headers, but they've
/// been in ntdll.dll since Windows NT.
fn timer_calls() -> Res<(QueryTimer, SetTimer)> {
    // SAFETY: ntdll is always loaded, and both signatures are well known and stable.
    unsafe {
        let ntdll = GetModuleHandleW(w!("ntdll.dll"));
        let find = |name: &std::ffi::CStr| GetProcAddress(ntdll, name.as_ptr().cast());
        match (find(c"NtQueryTimerResolution"), find(c"NtSetTimerResolution")) {
            (Some(query), Some(set)) => Ok((
                std::mem::transmute::<unsafe extern "system" fn() -> isize, QueryTimer>(query),
                std::mem::transmute::<unsafe extern "system" fn() -> isize, SetTimer>(set),
            )),
            _ => Err("This version of Windows doesn't let programs set the timer.".into()),
        }
    }
}

/// Lets the background copy be told to quit, by an administrator only.
const STOP_EVENT: PCWSTR = w!("Global\\LatencyOptimizerTimerStop");

/// Holds the timer until [`Sys::stop_timer_helper`] is called. This is all the background copy does.
/// With `only_plugged_in`, it lets go while a laptop runs on battery.
pub fn hold_timer(resolution: u32, only_plugged_in: bool) -> Res<()> {
    let (_, set) = timer_calls()?;
    // SAFETY: the security descriptor outlives the event's creation, the struct for the power setting
    // is passed with its size, and the handle is closed by `Owned`.
    unsafe {
        let mut attributes: sec::SECURITY_ATTRIBUTES = zeroed();
        attributes.nLength = size_of::<sec::SECURITY_ATTRIBUTES>() as u32;
        let rules = w!("D:(A;;GA;;;SY)(A;;GA;;;BA)");
        auth::ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rules,
            auth::SDDL_REVISION_1,
            &mut attributes.lpSecurityDescriptor,
            null_mut(),
        );
        let stop = Owned(thr::CreateEventW(&attributes, 1, 0, STOP_EVENT));
        LocalFree(attributes.lpSecurityDescriptor);
        if stop.0.is_null() {
            return Err(last_error());
        }
        // Windows 11 ignores timer requests from programs without a window, unless they opt out.
        let keep = thr::PROCESS_POWER_THROTTLING_STATE {
            Version: thr::PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: thr::PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            StateMask: 0,
        };
        let size = size_of_val(&keep) as u32;
        thr::SetProcessInformation(
            thr::GetCurrentProcess(),
            thr::ProcessPowerThrottling,
            (&raw const keep).cast(),
            size,
        );
        let resolution = resolution.clamp(5_000, 10_000);
        let mut held = false;
        loop {
            let mut power: pow::SYSTEM_POWER_STATUS = zeroed();
            pow::GetSystemPowerStatus(&mut power);
            let want = !(only_plugged_in && power.ACLineStatus == 0);
            if want != held {
                let mut now = 0;
                if set(resolution, u8::from(want), &mut now) < 0 {
                    return Err("Windows didn't accept that timer value.".into());
                }
                held = want;
            }
            let wait = if only_plugged_in { 15_000 } else { thr::INFINITE };
            if thr::WaitForSingleObject(stop.0, wait) != WAIT_TIMEOUT {
                return Ok(());
            }
        }
    }
}

/// Console tools print in the old DOS character set of the user's language.
fn oem_text(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    // SAFETY: sizes are passed for both buffers, and one character never needs more than one unit
    // per input byte.
    unsafe {
        let mut out = vec![0u16; bytes.len()];
        let len =
            MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), bytes.len() as i32, out.as_mut_ptr(), out.len() as i32);
        String::from_utf16_lossy(&out[..len.max(0) as usize])
    }
}

/// Whether a folder belongs to Windows, the administrators, or the account this runs as. Anyone can make folders in ProgramData, so
/// one that was already there could be a trap with a fake backup in it, or a link to somewhere else.
fn made_by_admin(dir: &str) -> bool {
    use std::os::windows::fs::MetadataExt;
    const IS_LINK: u32 = 0x400;
    let link = std::fs::symlink_metadata(dir).map_or(true, |m| m.file_attributes() & IS_LINK != 0);
    if link {
        return false;
    }
    // SAFETY: the owner points into the descriptor, which is freed after its last use.
    unsafe {
        let (mut owner, mut descriptor) = (null_mut(), null_mut());
        let status = auth::GetNamedSecurityInfoW(
            wide(dir).as_ptr(),
            auth::SE_FILE_OBJECT,
            sec::OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        if status != ERROR_SUCCESS {
            return false;
        }
        const SYSTEM: &str = "S-1-5-18";
        const ADMINISTRATORS: &str = "S-1-5-32-544";
        let owner = sid_text(owner);
        let trusted = owner.as_deref().is_some_and(|o| o == SYSTEM || o == ADMINISTRATORS)
            || owner.is_some() && owner == token_user(thr::GetCurrentProcess());
        LocalFree(descriptor);
        trusted
    }
}

/// Makes the app's folder readable by you and only writable by administrators. Backups in it get
/// restored with full rights, so nothing else should be able to edit them. Other people on this PC
/// can't read it either, because a full registry backup holds settings of every account.
fn lock_down(dir: &str, person: Option<&str>) -> Res<()> {
    // `exists` would follow a link, and miss one that goes nowhere.
    if std::fs::symlink_metadata(dir).is_ok() && !made_by_admin(dir) {
        let aside = (1..100).map(|n| format!("{dir} (not ours {n})")).find(|p| !Path::new(p).exists());
        let moved = aside.map(|p| std::fs::rename(dir, p));
        if !matches!(moved, Some(Ok(()))) {
            return Err(format!("{dir} was made by another program and couldn't be moved out of the way"));
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {dir}: {e}"))?;
    let read = person.map(|sid| format!("(A;OICI;0x1200a9;;;{sid})")).unwrap_or_default();
    let rules = wide(format!("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA){read}"));
    // SAFETY: the descriptor is made by Windows, only read through its own functions, and freed once.
    unsafe {
        let mut descriptor = null_mut();
        if auth::ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rules.as_ptr(),
            auth::SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(last_error());
        }
        let (mut dacl, mut owner) = (null_mut(), null_mut());
        let (mut present, mut defaulted) = (0, 0);
        sec::GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted);
        sec::GetSecurityDescriptorOwner(descriptor, &mut owner, &mut defaulted);
        let what =
            sec::DACL_SECURITY_INFORMATION | sec::PROTECTED_DACL_SECURITY_INFORMATION | sec::OWNER_SECURITY_INFORMATION;
        let status = auth::SetNamedSecurityInfoW(
            wide(dir).as_ptr(),
            auth::SE_FILE_OBJECT,
            what,
            owner,
            null_mut(),
            dacl,
            null(),
        );
        LocalFree(descriptor);
        if status == ERROR_SUCCESS { Ok(()) } else { Err(format!("Couldn't protect {dir}: {}", why(status))) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_apps_folder_is_kept_but_a_link_in_its_place_is_not() {
        let root = std::env::temp_dir().join(format!("latency-optimizer-{}", std::process::id()));
        let dir = root.join("App");
        std::fs::create_dir_all(root.join("elsewhere")).unwrap();
        let name = dir.to_str().unwrap();
        let person = token_user(unsafe { thr::GetCurrentProcess() });

        lock_down(name, person.as_deref()).unwrap();
        std::fs::write(dir.join("backup.json"), "mine").unwrap();
        assert!(made_by_admin(name));
        lock_down(name, person.as_deref()).unwrap();
        assert!(dir.join("backup.json").exists(), "the next start uses the same folder");

        std::fs::remove_dir_all(&dir).unwrap();
        let _ = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J", name, root.join("elsewhere").to_str().unwrap()])
            .output();
        // Wine says it worked but doesn't make one, so this half only runs on real Windows.
        if std::fs::symlink_metadata(&dir).is_ok() {
            assert!(!made_by_admin(name));
            lock_down(name, person.as_deref()).unwrap();
            assert!(made_by_admin(name));
            // The link itself moved. What it points to stays where it was.
            assert!(std::fs::symlink_metadata(root.join("App (not ours 1)")).is_ok());
            assert!(root.join("elsewhere").exists());
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
