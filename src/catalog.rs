//! Loads the text files in `catalog/` and checks them, so a typo is caught by the tests instead of
//! on somebody's PC.

use crate::reg::{Data, Key};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Page {
    Latency,
    Input,
    Graphics,
    Gaming,
    Power,
    Memory,
    Network,
    Windows,
    Legacy,
}

impl Page {
    pub const ALL: [Page; 9] = [
        Page::Latency,
        Page::Input,
        Page::Graphics,
        Page::Gaming,
        Page::Power,
        Page::Memory,
        Page::Network,
        Page::Windows,
        Page::Legacy,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Page::Latency => "Latency",
            Page::Input => "Mouse & keyboard",
            Page::Graphics => "Graphics",
            Page::Gaming => "Gaming",
            Page::Power => "Power",
            Page::Memory => "Memory & security",
            Page::Network => "Network",
            Page::Windows => "Windows & privacy",
            Page::Legacy => "Legacy tweaks",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    Safe,
    Care,
    Expert,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Proof {
    Documented,
    Confirmed,
    Community,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Restart {
    None,
    Signout,
    Reboot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Form {
    Desktop,
    Laptop,
}

/// Tweaks that need code because what they change depends on the hardware.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Builtin {
    Hpet,
    MouseRefresh,
    GpuPstates,
    GpuMsi,
    GpuIrq,
    LegacyGpuIrq,
    WindowedOpt,
    Gamebar,
    Hibernate,
    MemoryCompression,
    Hvci,
    NicPower,
    NicBuffers,
    NicOffload,
    DiscordGpu,
    NvTelemetry,
}

/// How a value is written in the catalog: a number, some text, or `{ hex = "..." }`.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum RawValue {
    Number(u32),
    Text(String),
    Hex { hex: String },
}

impl RawValue {
    fn data(&self) -> Result<Data, String> {
        match self {
            RawValue::Number(n) => Ok(Data::Dword(*n)),
            RawValue::Text(s) => Ok(Data::Sz(s.clone())),
            RawValue::Hex { hex } => {
                if hex.len() % 2 != 0 {
                    return Err(format!("hex \"{hex}\" has an odd number of digits"));
                }
                (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|e| e.to_string()))
                    .collect::<Result<_, _>>()
                    .map(Data::Binary)
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawReg {
    key: String,
    name: String,
    on: RawValue,
    off: Option<RawValue>,
    #[serde(default)]
    accept: Vec<RawValue>,
    #[serde(default)]
    on_if_missing: bool,
}

#[derive(Clone, Debug)]
pub struct RegOp {
    pub key: Key,
    pub name: String,
    pub on: Data,
    /// The Windows default. `None` means Windows doesn't have the value, so undo deletes it.
    pub off: Option<Data>,
    pub accept: Vec<Data>,
    pub on_if_missing: bool,
    /// Written with the others, but not used to tell whether the tweak is on.
    pub quiet: bool,
}

impl TryFrom<RawReg> for RegOp {
    type Error = String;
    fn try_from(r: RawReg) -> Result<Self, String> {
        let on = r.on.data()?;
        let off = r.off.as_ref().map(RawValue::data).transpose()?;
        Ok(RegOp {
            key: Key::parse(&r.key)?,
            name: r.name,
            quiet: off.as_ref() == Some(&on),
            on,
            off,
            accept: r.accept.iter().map(RawValue::data).collect::<Result<_, _>>()?,
            on_if_missing: r.on_if_missing,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartType {
    Auto,
    Manual,
}

impl StartType {
    pub fn number(self) -> u32 {
        match self {
            StartType::Auto => 2,
            StartType::Manual => 3,
        }
    }
}

/// A Windows service that gets disabled. `off` is its normal start type.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceOp {
    pub name: String,
    pub off: StartType,
}

/// A boot setting changed with bcdedit. No `off` means the setting is removed on undo.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BcdOp {
    pub element: String,
    pub on: String,
    pub off: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTweak {
    id: String,
    page: Page,
    section: String,
    title: String,
    summary: String,
    #[serde(rename = "for")]
    for_: Vec<Form>,
    risk: Risk,
    proof: Proof,
    restart: Restart,
    from: String,
    #[serde(default)]
    needs: Vec<String>,
    #[serde(default)]
    skip_if: Vec<String>,
    #[serde(default)]
    tick_if: Vec<String>,
    warn: Option<String>,
    #[serde(default)]
    warn_if: Vec<String>,
    #[serde(default)]
    warn_unless: Vec<String>,
    #[serde(default)]
    notes: Vec<String>,
    #[serde(default)]
    default_on: bool,
    #[serde(default)]
    prune: bool,
    #[serde(default)]
    reg: Vec<RawReg>,
    #[serde(default)]
    services: Vec<ServiceOp>,
    #[serde(default)]
    tasks: Vec<String>,
    #[serde(default)]
    bcd: Vec<BcdOp>,
    builtin: Option<Builtin>,
}

#[derive(Clone, Debug)]
pub struct Tweak {
    pub id: String,
    pub page: Page,
    pub section: String,
    pub title: String,
    pub summary: String,
    pub for_: Vec<Form>,
    pub risk: Risk,
    pub proof: Proof,
    pub restart: Restart,
    pub from: String,
    pub needs: Vec<String>,
    pub skip_if: Vec<String>,
    pub tick_if: Vec<String>,
    warn: Option<String>,
    warn_if: Vec<String>,
    warn_unless: Vec<String>,
    pub notes: Vec<String>,
    pub default_on: bool,
    /// Remove the key on undo if nothing is left in it.
    pub prune: bool,
    pub reg: Vec<RegOp>,
    pub services: Vec<ServiceOp>,
    pub tasks: Vec<String>,
    pub bcd: Vec<BcdOp>,
    pub builtin: Option<Builtin>,
}

impl Tweak {
    /// The question to ask before turning this on, if it needs one on this PC.
    pub fn warning(&self, facts: &Facts) -> Option<&str> {
        let applies = (self.warn_if.is_empty() || self.warn_if.iter().any(|c| facts.has(c)))
            && (self.warn_unless.is_empty() || !self.warn_unless.iter().any(|c| facts.has(c)));
        self.warn.as_deref().filter(|_| applies)
    }

    /// The warning itself, whether or not it applies to this PC.
    pub fn warning_text(&self) -> Option<&str> {
        self.warn.as_deref()
    }

    /// Why this can't be offered on this PC, or `None` when it can.
    pub fn blocked(&self, facts: &Facts) -> Option<&'static str> {
        self.needs.iter().find(|c| !facts.has(c)).map(|c| match c.as_str() {
            "nvidia" => "Needs an NVIDIA graphics card",
            "gpu" => "No graphics card found",
            "ethernet" => "No Ethernet adapter found",
            "office" => "Microsoft Office isn't installed",
            "discord" => "Discord isn't installed",
            c if c.starts_with("build>=") => "Your version of Windows doesn't have this",
            _ => "Not available on this PC",
        })
    }

    /// Whether "Apply recommended" ticks this one for the given kind of PC.
    pub fn recommended(&self, form: Form, facts: &Facts) -> bool {
        self.for_.contains(&form)
            && self.blocked(facts).is_none()
            && !self.skip_if.iter().any(|c| facts.has(c))
            && self.tick_if.iter().all(|c| facts.has(c))
    }

    pub fn is_extra(&self) -> bool {
        self.from == "extra"
    }
}

/// Short facts about the PC that catalog conditions refer to, like `nvidia` or `ram-16`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub tags: BTreeSet<String>,
    pub build: u32,
}

impl Facts {
    pub fn has(&self, condition: &str) -> bool {
        match condition.strip_prefix("build>=") {
            Some(n) => n.parse::<u32>().is_ok_and(|n| self.build >= n),
            None => self.tags.contains(condition),
        }
    }
}

/// Every tag the hardware scan can produce. A condition that isn't here is a typo.
pub const KNOWN_TAGS: [&str; 13] = [
    "desktop",
    "laptop",
    "nvidia",
    "amd",
    "rtx",
    "gpu",
    "ethernet",
    "office",
    "discord",
    "ram-16",
    "scale-100",
    "dual-ccd-x3d",
    "xbox-app",
];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostGroup {
    pub id: String,
    pub title: String,
    pub note: Option<String>,
    pub hosts: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAction {
    label: String,
    open: Option<String>,
    run: Option<Vec<String>>,
    terminal: Option<String>,
    copy: Option<String>,
    app: Option<String>,
}

/// A button in the guided steps.
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "RawAction")]
pub struct GuideAction {
    pub label: String,
    pub what: ActionKind,
}

impl TryFrom<RawAction> for GuideAction {
    type Error = String;
    fn try_from(a: RawAction) -> Result<Self, String> {
        let mut kinds = [
            a.open.map(ActionKind::Open),
            a.run.map(ActionKind::Run),
            a.terminal.map(ActionKind::Terminal),
            a.copy.map(ActionKind::Copy),
            a.app.map(ActionKind::App),
        ]
        .into_iter()
        .flatten();
        match (kinds.next(), kinds.next()) {
            (Some(what), None) => Ok(GuideAction { label: a.label, what }),
            _ => Err(format!("button \"{}\" needs exactly one of open, run, terminal, copy or app", a.label)),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ActionKind {
    /// Open a web page or a Settings page.
    Open(String),
    /// Start a program that ships with Windows.
    Run(Vec<String>),
    /// Run a command in a new admin terminal the user can watch.
    Terminal(String),
    /// Put text on the clipboard.
    Copy(String),
    /// Something the app does itself, by name.
    App(String),
}

/// A list of settings and what to set them to.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuideTable {
    pub title: String,
    pub rows: Vec<[String; 2]>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guide {
    pub id: String,
    pub group: String,
    pub title: String,
    pub icon: String,
    pub why: String,
    pub from: String,
    pub warn: Option<String>,
    #[serde(default)]
    pub needs: Vec<String>,
    pub steps: Vec<String>,
    #[serde(default)]
    pub tables: Vec<GuideTable>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub actions: Vec<GuideAction>,
}

/// One switch on the NVIDIA page: a named group of driver settings.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NvTweak {
    pub id: String,
    pub section: String,
    pub title: String,
    pub summary: String,
    #[serde(rename = "for")]
    pub for_: Vec<Form>,
    #[serde(default)]
    pub notes: Vec<String>,
    /// Only for these series, like ["rtx20", "rtx30"]. Empty means every NVIDIA card.
    #[serde(default)]
    pub series: Vec<String>,
    /// First driver version that has the setting.
    #[serde(default)]
    pub min_driver: f32,
    pub set: Vec<NvSet>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NvSet {
    pub id: u32,
    pub name: String,
    pub value: u32,
    pub text: String,
    /// The driver already uses this value, so it doesn't show whether the switch is on.
    #[serde(default)]
    pub quiet: bool,
}

#[derive(Clone, Debug)]
pub struct Catalog {
    pub tweaks: Vec<Tweak>,
    pub hosts: Vec<HostGroup>,
    pub guides: Vec<Guide>,
    pub nvidia: Vec<NvTweak>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TweakFile {
    tweak: Vec<RawTweak>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostFile {
    group: Vec<HostGroup>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GuideFile {
    guide: Vec<Guide>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NvFile {
    tweak: Vec<NvTweak>,
}

impl Catalog {
    /// The catalog that's built into the program.
    pub fn built_in() -> Catalog {
        Self::parse(
            include_str!("../catalog/tweaks.toml"),
            include_str!("../catalog/hosts.toml"),
            include_str!("../catalog/guides.toml"),
            include_str!("../catalog/nvidia.toml"),
        )
        .unwrap_or_else(|e| panic!("the built-in catalog has a mistake: {e}"))
    }

    pub fn parse(tweaks: &str, hosts: &str, guides: &str, nvidia: &str) -> Result<Catalog, String> {
        let read = |file: &str, e: toml::de::Error| format!("{file}: {e}");
        let raw: TweakFile = toml::from_str(tweaks).map_err(|e| read("tweaks.toml", e))?;
        let hosts: HostFile = toml::from_str(hosts).map_err(|e| read("hosts.toml", e))?;
        let guides: GuideFile = toml::from_str(guides).map_err(|e| read("guides.toml", e))?;
        let nvidia: NvFile = toml::from_str(nvidia).map_err(|e| read("nvidia.toml", e))?;

        let mut ids = BTreeSet::new();
        let mut list = Vec::with_capacity(raw.tweak.len());
        for t in raw.tweak {
            let at = |e: String| format!("tweak \"{}\": {e}", t.id);
            if !ids.insert(t.id.clone()) {
                return Err(at("this id is used twice".into()));
            }
            for c in t.needs.iter().chain(&t.skip_if).chain(&t.tick_if).chain(&t.warn_if).chain(&t.warn_unless) {
                let build = c.strip_prefix("build>=").is_some_and(|n| n.parse::<u32>().is_ok());
                if !build && !KNOWN_TAGS.contains(&c.as_str()) {
                    return Err(at(format!("unknown condition \"{c}\"")));
                }
            }
            if t.reg.is_empty()
                && t.services.is_empty()
                && t.tasks.is_empty()
                && t.bcd.is_empty()
                && t.builtin.is_none()
            {
                return Err(at("it doesn't change anything".into()));
            }
            if t.risk == Risk::Expert && (t.warn.is_none() || !t.for_.is_empty()) {
                return Err(at("expert tweaks need a warn text and can't be pre-ticked".into()));
            }
            if t.proof == Proof::None && !t.for_.is_empty() {
                return Err(at("tweaks with no proof can't be pre-ticked".into()));
            }
            let reg = t
                .reg
                .iter()
                .cloned()
                .map(RegOp::try_from)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("tweak \"{}\": {e}", t.id))?;
            list.push(Tweak {
                id: t.id,
                page: t.page,
                section: t.section,
                title: t.title,
                summary: t.summary,
                for_: t.for_,
                risk: t.risk,
                proof: t.proof,
                restart: t.restart,
                from: t.from,
                needs: t.needs,
                skip_if: t.skip_if,
                tick_if: t.tick_if,
                warn: t.warn,
                warn_if: t.warn_if,
                warn_unless: t.warn_unless,
                notes: t.notes,
                default_on: t.default_on,
                prune: t.prune,
                reg,
                services: t.services,
                tasks: t.tasks,
                bcd: t.bcd,
                builtin: t.builtin,
            });
        }
        Ok(Catalog { tweaks: list, hosts: hosts.group, guides: guides.guide, nvidia: nvidia.tweak })
    }

    pub fn tweak(&self, id: &str) -> Option<&Tweak> {
        self.tweaks.iter().find(|t| t.id == id)
    }
}
