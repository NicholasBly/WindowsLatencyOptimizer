//! The window.

mod backup;
mod changed;
mod driver;
mod guides;
mod nvidia;
mod overview;
pub mod theme;
mod tweaks;
pub mod widgets;

use crate::app::{Core, Event, Job, Level, RestartKind, View};
use crate::catalog::{ActionKind, Catalog, Page, Restart, Risk, Tweak};
use crate::driver::Stage;
use crate::hw::Vendor;
use crate::power::Pick;
use crate::priority;
use crate::setup::Loaded;
use crate::timer::Score;
use crate::update::Release;
use crate::watch::What;
use egui::{
    Align, Align2, Area, Color32, ColorImage, Context, CornerRadius, CursorIcon, Frame, Id, Layout, Margin, Modal,
    Order, Panel, RichText, ScrollArea, Sense, TextureHandle, TextureOptions, Ui, ViewportCommand, vec2,
};
use egui_phosphor::regular as icon;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use theme::*;
use widgets::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Overview,
    Tweaks(Page),
    Nvidia,
    Driver,
    Guides,
    Backup,
}

impl Tab {
    pub const ALL: [Tab; 14] = [
        Tab::Overview,
        Tab::Tweaks(Page::Latency),
        Tab::Tweaks(Page::Input),
        Tab::Tweaks(Page::Graphics),
        Tab::Nvidia,
        Tab::Tweaks(Page::Gaming),
        Tab::Tweaks(Page::Power),
        Tab::Tweaks(Page::Memory),
        Tab::Tweaks(Page::Network),
        Tab::Tweaks(Page::Windows),
        Tab::Tweaks(Page::Legacy),
        Tab::Driver,
        Tab::Guides,
        Tab::Backup,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Tweaks(p) => p.title(),
            Tab::Nvidia => "NVIDIA profile",
            Tab::Driver => "Clean driver install",
            Tab::Guides => "Guided steps",
            Tab::Backup => "Backup & undo",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Tab::Overview => icon::HOUSE,
            Tab::Tweaks(Page::Latency) => icon::TIMER,
            Tab::Tweaks(Page::Input) => icon::MOUSE,
            Tab::Tweaks(Page::Graphics) => icon::GRAPHICS_CARD,
            Tab::Nvidia => icon::FADERS,
            Tab::Tweaks(Page::Gaming) => icon::GAME_CONTROLLER,
            Tab::Tweaks(Page::Power) => icon::LIGHTNING,
            Tab::Tweaks(Page::Memory) => icon::MEMORY,
            Tab::Tweaks(Page::Network) => icon::NETWORK,
            Tab::Tweaks(Page::Windows) => icon::EYE_SLASH,
            Tab::Tweaks(Page::Legacy) => icon::ARCHIVE,
            Tab::Driver => icon::ARROWS_CLOCKWISE,
            Tab::Guides => icon::LIST_CHECKS,
            Tab::Backup => icon::CLOCK_COUNTER_CLOCKWISE,
        }
    }
}

/// How the window reaches the part that does the work.
enum Link {
    /// The normal way: a background thread.
    Thread(Sender<Job>, Receiver<Event>),
    /// Everything right away, for tests and screenshots.
    Direct(Box<Core>, Vec<Event>),
}

struct Toast {
    level: Level,
    text: String,
    since: f64,
    until: f64,
}

/// One line in the "Review and apply" window.
struct ReviewItem {
    id: String,
    nvidia: bool,
    title: String,
    note: String,
    risk: Risk,
    on: bool,
}

struct Review {
    /// Recommended for this PC, ticked to start with.
    good: Vec<ReviewItem>,
    /// Stronger ones. Never ticked for you.
    strong: Vec<ReviewItem>,
    priority_on: bool,
    /// The power plan on offer, if the PC isn't on a tuned one already.
    plan: Option<Pick>,
    plan_on: bool,
}

enum Popup {
    Confirm {
        title: String,
        text: String,
        yes: &'static str,
        danger: bool,
        /// A second way to go ahead, for when there are two.
        other: Option<(&'static str, Job)>,
        job: Job,
    },
    /// Asked once, before the first change after opening the app.
    Backup {
        registry: bool,
        point: bool,
        then: Vec<Job>,
    },
    Review(Review),
    /// A setup file that was just picked.
    Setup(Loaded),
}

pub struct App {
    cat: Arc<Catalog>,
    link: Link,
    view: Option<Arc<View>>,
    tab: Tab,
    search: String,
    /// Rows with their details open.
    open: HashSet<String>,
    /// Switches that were clicked and are waiting for Windows.
    pending: HashMap<String, bool>,
    busy: Option<(String, usize, usize)>,
    toasts: Vec<Toast>,
    /// When this frame started, in seconds since the window opened.
    now: f64,
    popup: Option<Popup>,
    /// The backup question has been answered. Kept here too, because the answer takes a moment to come back.
    asked: bool,
    /// Windows couldn't make a restore point, so that box isn't ticked the next time.
    no_point: bool,
    /// Changes from outside that got unticked in the banner.
    left_alone: HashSet<What>,
    all_changes: bool,
    /// A newer version of the app, until it's installed or put off.
    update: Option<Release>,
    scores: Vec<Score>,
    hex: String,
    hex_problem: Option<String>,
    timer_pick: u32,
    game: String,
    more_values: bool,
    /// Scroll to this row and light it up, after a jump from the map or the search.
    find: Option<(String, f64)>,
    scroll_up: bool,
    on_top: bool,
    checked_driver: bool,
    logo: Option<TextureHandle>,
    demo: bool,
}

impl App {
    pub fn new(ctx: &Context, cat: Arc<Catalog>, jobs: Sender<Job>, events: Receiver<Event>, demo: bool) -> App {
        ctx.send_viewport_cmd(ViewportCommand::SetTheme(egui::SystemTheme::Dark));
        Self::make(ctx, cat, Link::Thread(jobs, events), demo)
    }

    /// A window that does its work on the spot, for tests and screenshots.
    pub fn direct(ctx: &Context, core: Core) -> App {
        let cat = core.cat.clone();
        let first = vec![Event::View(Arc::new(core.view.clone())), Event::Idle];
        Self::make(ctx, cat, Link::Direct(Box::new(core), first), false)
    }

    fn make(ctx: &Context, cat: Arc<Catalog>, link: Link, demo: bool) -> App {
        theme::install(ctx);
        App {
            cat,
            link,
            view: None,
            tab: Tab::Overview,
            search: String::new(),
            open: HashSet::new(),
            pending: HashMap::new(),
            busy: Some(("Looking at your PC".into(), 0, 0)),
            toasts: vec![],
            now: 0.0,
            popup: None,
            asked: false,
            no_point: false,
            left_alone: HashSet::new(),
            all_changes: false,
            update: None,
            scores: vec![],
            hex: String::new(),
            hex_problem: None,
            timer_pick: 5070,
            game: String::new(),
            more_values: false,
            find: None,
            scroll_up: false,
            on_top: false,
            checked_driver: false,
            logo: load_logo(ctx),
            demo,
        }
    }

    pub fn go(&mut self, tab: Tab) {
        self.tab = tab;
        self.search.clear();
        self.scroll_up = true;
    }

    /// Opens a row's details, for screenshots.
    pub fn expand(&mut self, id: &str) {
        self.open.insert(id.into());
    }

    pub fn search_for(&mut self, text: &str) {
        self.search = text.into();
    }

    /// What the window is showing, for tests.
    pub fn view(&self) -> Option<&View> {
        self.view.as_deref()
    }

    /// The messages in the corner, for tests.
    pub fn messages(&self) -> Vec<&str> {
        self.toasts.iter().map(|t| t.text.as_str()).collect()
    }

    /// Opens the timer's question, for screenshots.
    pub fn show_timer_question(&mut self) {
        if let Some(v) = self.view.clone() {
            self.keep_timer(&v, Some(self.timer_pick));
        }
    }

    pub fn show_review(&mut self) {
        if let Some(v) = self.view.clone() {
            self.popup = Some(Popup::Review(self.review(&v)));
        }
    }

    /// Does something, after asking about a backup if this is the first change.
    pub fn send(&mut self, job: Job) {
        if job.changes() && !job.is_big() && !self.asked {
            match &mut self.popup {
                Some(Popup::Backup { then, .. }) => then.push(job),
                _ => self.popup = Some(Popup::Backup { registry: true, point: !self.no_point, then: vec![job] }),
            }
            return;
        }
        if let Job::Answer { point, .. } = &job {
            self.asked = true;
            self.no_point = *point;
        }
        // Doing the next thing means you've seen the last problem, unless it only just came up.
        // Checking for DDU starts by itself, so that one doesn't count.
        if !matches!(job, Job::CheckDriver) {
            self.toasts.retain(|t| t.level != Level::Bad || self.now - t.since < 1.0);
        }
        match &mut self.link {
            Link::Thread(jobs, _) => {
                let _ = jobs.send(job);
            }
            Link::Direct(core, events) => core.run(job, &mut |e| events.push(e)),
        }
    }

    fn receive(&mut self, ctx: &Context) {
        let now = ctx.input(|i| i.time);
        self.now = now;
        let events: Vec<Event> = match &mut self.link {
            Link::Thread(_, events) => events.try_iter().collect(),
            Link::Direct(_, events) => std::mem::take(events),
        };
        for e in events {
            match e {
                Event::View(v) => {
                    if self.view.is_none() {
                        self.first_look(&v);
                    }
                    self.pending.clear();
                    self.left_alone.retain(|w| v.changed.iter().any(|c| c.what == *w));
                    self.view = Some(v);
                }
                Event::Busy { text, done, total } => self.busy = Some((text, done, total)),
                Event::Idle => {
                    self.busy = None;
                    // If the backup didn't work, nothing was changed and it should ask again.
                    self.asked = self.view.as_ref().is_some_and(|v| v.asked);
                    self.no_point &= !self.asked;
                }
                Event::Toast(level, text) => {
                    // Good news goes away by itself. Problems wait until you close them or do something else.
                    let until = if level == Level::Bad { f64::MAX } else { now + 7.0 };
                    self.toasts.push(Toast { level, text, since: now, until });
                }
                Event::Scores(scores) => {
                    if let Some(best) = crate::timer::best(&scores) {
                        self.timer_pick = best.resolution;
                    }
                    self.scores = scores;
                }
                Event::Update(release) => self.update = Some(release),
                Event::Setup(loaded) => self.popup = Some(Popup::Setup(loaded)),
                Event::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
        self.toasts.retain(|t| t.until > now);
        if let Some(t) = self.toasts.iter().map(|t| t.until).filter(|t| *t < f64::MAX).min_by(f64::total_cmp) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((t - now).max(0.05)));
        }
    }

    /// Opens on the right page when a driver install is under way.
    fn first_look(&mut self, v: &View) {
        if v.hw.safe_mode || v.settings.driver.stage != Stage::GetReady {
            self.tab = Tab::Driver;
        }
        if let Some(kept) = v.timer_set() {
            self.timer_pick = kept;
        }
    }

    pub fn frame(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.receive(&ctx);
        let Some(view) = self.view.clone() else {
            self.loading(ui);
            return;
        };
        self.sidebar(ui, &view);
        self.bottom_bar(ui, &view);
        egui::CentralPanel::default().frame(Frame::new().fill(INK)).show_inside(ui, |ui| {
            if self.busy.is_some() {
                // A thin line at the very top, so the page doesn't jump.
                let part = self.busy.as_ref().and_then(|(_, d, t)| (*t > 0).then(|| *d as f32 / *t as f32));
                let area = ui.max_rect();
                let mut top = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Min)));
                progress(&mut top, part);
            }
            let mut scroll = ScrollArea::vertical().auto_shrink([false, false]).id_salt(self.tab);
            if std::mem::take(&mut self.scroll_up) {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            scroll.show(ui, |ui| {
                Frame::new().inner_margin(Margin { left: 32, right: 32, top: 26, bottom: 40 }).show(ui, |ui| {
                    ui.set_max_width(ui.available_width().min(900.0));
                    if self.search.trim().is_empty() {
                        self.update_banner(ui, &view);
                        self.changed_banner(ui, &view);
                        self.page(ui, &view);
                    } else {
                        self.results(ui, &view);
                    }
                });
            });
        });
        self.show_popup(&ctx, &view);
        self.show_toasts(&ctx);
    }

    fn page(&mut self, ui: &mut Ui, v: &View) {
        match self.tab {
            Tab::Overview => self.overview(ui, v),
            Tab::Tweaks(page) => self.tweak_page(ui, v, page),
            Tab::Nvidia => self.nvidia_page(ui, v),
            Tab::Driver => self.driver_page(ui, v),
            Tab::Guides => self.guides_page(ui, v),
            Tab::Backup => self.backup_page(ui, v),
        }
    }

    fn loading(&mut self, ui: &mut Ui) {
        egui::CentralPanel::default().frame(Frame::new().fill(INK)).show_inside(ui, |ui| {
            let failed = self.toasts.iter().find(|t| t.level == Level::Bad).map(|t| t.text.clone());
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.32);
                self.logo_image(ui, 96.0);
                ui.add_space(14.0);
                match failed {
                    Some(text) => {
                        ui.label(RichText::new(text).font(body(15.0)).color(RED));
                    }
                    None => {
                        ui.label(RichText::new("Looking at your PC").font(heading(18.0)));
                        ui.add_space(6.0);
                        ui.allocate_ui(vec2(180.0, 6.0), |ui| progress(ui, None));
                    }
                }
            });
        });
    }

    fn logo_image(&self, ui: &mut Ui, size: f32) {
        if let Some(t) = &self.logo {
            ui.add(egui::Image::new((t.id(), vec2(size, size))));
        }
    }

    // ───────────── side and bottom ─────────────

    fn sidebar(&mut self, ui: &mut Ui, v: &View) {
        let frame = Frame::new().fill(SIDEBAR).inner_margin(Margin { left: 12, right: 12, top: 16, bottom: 12 });
        Panel::left("side").resizable(false).exact_size(236.0).show_separator_line(false).frame(frame).show_inside(
            ui,
            |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    self.logo_image(ui, 44.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add_space(3.0);
                        ui.label(RichText::new("Latency Optimizer").font(heading(16.0)));
                        let version = if self.demo { "demo" } else { concat!("v", env!("CARGO_PKG_VERSION")) };
                        let by = format!("by Nicholas Bly, {version}");
                        ui.label(RichText::new(by).font(body(12.0)).color(FAINT));
                    });
                });
                ui.add_space(12.0);
                self.search_box(ui);
                ui.add_space(8.0);

                Panel::bottom("side-foot").resizable(false).show_separator_line(false).frame(Frame::new()).show_inside(
                    ui,
                    |ui| {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 11.0;
                            ui.add_space(4.0);
                            for (name, hint, page) in [
                                ("GitHub", "The app's page on GitHub", crate::app::REPO),
                                ("Report issue", "Something doesn't work? Say so here", crate::app::ISSUES),
                                ("Discussions", "Suggest a tweak or a change", crate::app::DISCUSSIONS),
                            ] {
                                if link(ui, name).on_hover_text(hint).clicked() {
                                    self.send(Job::Do(ActionKind::Open(page.into())));
                                }
                            }
                        });
                        ui.add_space(4.0);
                    },
                );

                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for tab in Tab::ALL {
                        // Nothing to see there with someone else's card.
                        if tab == Tab::Nvidia && matches!(v.hw.card_maker(), Vendor::Amd | Vendor::Intel) {
                            continue;
                        }
                        // A little room between looking, tweaking, and the bigger jobs.
                        if matches!(tab, Tab::Tweaks(Page::Latency) | Tab::Driver) {
                            ui.add_space(5.0);
                            let y = ui.cursor().top();
                            ui.painter().hline(ui.max_rect().x_range(), y, stroke(1.0, LINE));
                            ui.add_space(7.0);
                        }
                        self.nav_item(ui, v, tab);
                    }
                });
            },
        );
    }

    fn search_box(&mut self, ui: &mut Ui) {
        Frame::new()
            .fill(PANEL)
            .stroke(stroke(1.0, BORDER))
            .corner_radius(RADIUS)
            .inner_margin(Margin::symmetric(9, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::MAGNIFYING_GLASS).font(body(15.0)).color(FAINT));
                    let clear = !self.search.is_empty();
                    let room = ui.available_width() - if clear { 24.0 } else { 0.0 };
                    let edit = egui::TextEdit::singleline(&mut self.search)
                        .hint_text(RichText::new("Find a tweak").color(FAINT))
                        .frame(Frame::NONE)
                        .font(body(13.5))
                        .desired_width(room);
                    let r = ui.add(edit);
                    if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F)) {
                        r.request_focus();
                    }
                    if clear {
                        let x = ui.add(
                            egui::Label::new(RichText::new(icon::X).font(body(13.0)).color(MUTED))
                                .sense(Sense::click()),
                        );
                        if x.on_hover_cursor(CursorIcon::PointingHand).clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Escape))
                        {
                            self.search.clear();
                        }
                    }
                });
            });
    }

    fn nav_item(&mut self, ui: &mut Ui, v: &View, tab: Tab) {
        let here = self.tab == tab && self.search.trim().is_empty();
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
        r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, here, tab.title()));
        let p = ui.painter();
        if here || r.hovered() || r.has_focus() {
            p.rect_filled(rect, RADIUS, if here { CONTROL } else { HOVER });
        }
        if here {
            // GitHub's marker for the page you're on.
            let bar = egui::Rect::from_min_size(rect.min + vec2(-6.0, 6.0), vec2(3.0, rect.height() - 12.0));
            p.rect_filled(bar, CornerRadius::same(2), CYAN);
        }
        let y = rect.center().y;
        let ink = if here { TEXT } else { mix(MUTED, TEXT, 0.35) };
        p.text(
            egui::pos2(rect.left() + 18.0, y),
            Align2::CENTER_CENTER,
            tab.icon(),
            body(17.0),
            if here { CYAN } else { MUTED },
        );
        let font = if here { bold(13.5) } else { body(13.5) };
        p.text(egui::pos2(rect.left() + 36.0, y), Align2::LEFT_CENTER, tab.title(), font, ink);
        if let Some(count) = self.nav_count(v, tab) {
            p.text(egui::pos2(rect.right() - 10.0, y), Align2::RIGHT_CENTER, count, body(12.0), FAINT);
        }
        if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.go(tab);
        }
    }

    /// How many are on, like the issue count next to a repo tab.
    fn nav_count(&self, v: &View, tab: Tab) -> Option<String> {
        let on = match tab {
            Tab::Tweaks(page) => self.cat.tweaks.iter().filter(|t| t.page == page && v.is_on(&t.id)).count(),
            Tab::Nvidia => v.nvidia.as_ref().ok()?.values().filter(|s| s.status.is_on()).count(),
            _ => return None,
        };
        (on > 0).then(|| on.to_string())
    }

    fn bottom_bar(&mut self, ui: &mut Ui, v: &View) {
        let busy = self.busy.clone();
        if busy.is_none() && v.restart == Restart::None {
            return;
        }
        let frame = Frame::new().fill(HEADER).inner_margin(Margin::symmetric(20, 9));
        Panel::bottom("bar").resizable(false).show_separator_line(false).frame(frame).show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(32.0);
                if let Some((text, done, total)) = busy {
                    ui.label(RichText::new(icon::HOURGLASS_MEDIUM).font(body(17.0)).color(CYAN));
                    let count =
                        if total > 1 { format!(" ({} of {total})", (done + 1).min(total)) } else { String::new() };
                    ui.label(theme::text(format!("{text}{count}")));
                    return;
                }
                ui.label(RichText::new(icon::POWER).font(body(17.0)).color(AMBER));
                let (text, label, kind) = match v.restart {
                    Restart::Reboot => ("Some changes kick in after a restart.", "Restart now", RestartKind::Normal),
                    _ => ("Some changes kick in after you sign out and back in.", "Sign out now", RestartKind::SignOut),
                };
                ui.label(theme::text(text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "", label, Look::Plain).clicked() {
                        self.popup = Some(Popup::Confirm {
                            title: format!("{label}?"),
                            text: "Save your work first. Everything that's open will close.".into(),
                            yes: label,
                            danger: false,
                            other: None,
                            job: Job::Restart(kind),
                        });
                    }
                });
            });
        });
    }

    // ───────────── search ─────────────

    fn results(&mut self, ui: &mut Ui, v: &View) {
        let query = self.search.trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let hit = |text: &str| {
            let text = text.to_lowercase();
            words.iter().all(|w| text.contains(w))
        };
        ui.label(title(format!("Results for \"{}\"", self.search.trim())));
        ui.add_space(12.0);
        let cat = self.cat.clone();
        let mut found = 0;
        for page in Page::ALL {
            let list: Vec<&Tweak> = cat
                .tweaks
                .iter()
                .filter(|t| t.page == page)
                .filter(|t| {
                    let names: String = t.reg.iter().map(|r| format!(" {}", r.name)).collect();
                    hit(&format!("{} {} {}{names}", t.title, t.summary, t.id))
                })
                .collect();
            if list.is_empty() {
                continue;
            }
            found += list.len();
            widgets::list(ui, |ui| {
                head(ui, |ui| {
                    ui.label(strong(page.title()));
                });
                for t in list {
                    self.tweak_row(ui, v, t);
                }
            });
        }
        let nv: Vec<_> = cat.nvidia.iter().filter(|t| hit(&format!("{} {} nvidia", t.title, t.summary))).collect();
        if !nv.is_empty() && v.nvidia.is_ok() {
            found += nv.len();
            widgets::list(ui, |ui| {
                head(ui, |ui| {
                    ui.label(strong("NVIDIA profile"));
                });
                for t in nv {
                    self.nvidia_row(ui, v, t);
                }
            });
        }
        let guides: Vec<_> =
            cat.guides.iter().filter(|g| hit(&format!("{} {} {}", g.title, g.why, g.steps.join(" ")))).collect();
        if !guides.is_empty() {
            found += guides.len();
            widgets::list(ui, |ui| {
                head(ui, |ui| {
                    ui.label(strong("Guided steps"));
                });
                for g in guides {
                    self.guide_row(ui, v, g);
                }
            });
        }
        let extra = [
            (
                "win32priorityseparation priority separation quantum foreground boost 16 26 2a 28",
                "Win32PrioritySeparation",
                Tab::Tweaks(Page::Latency),
            ),
            ("timer resolution measuresleep settimerresolution 0.5 ms", "Timer resolution", Tab::Tweaks(Page::Latency)),
            (
                "game priority process lasso fortnite eac high priority",
                "Games with high priority",
                Tab::Tweaks(Page::Latency),
            ),
            ("power plan bitsum tweakedbitsum balanced", "Power plan", Tab::Tweaks(Page::Power)),
            ("hosts file block tracking servers telemetry", "Block tracking servers", Tab::Tweaks(Page::Windows)),
            ("ddu nvcleanstall safe mode driver clean install", "Clean driver install", Tab::Driver),
            (
                "backup restore registry undo everything export import setup reinstall .reg",
                "Backup & undo",
                Tab::Backup,
            ),
        ];
        for (keys, name, tab) in extra.iter().filter(|(k, n, _)| hit(&format!("{k} {n}"))) {
            found += 1;
            if button(ui, tab.icon(), &format!("Go to {name}"), Look::Plain).clicked() {
                self.go(*tab);
            }
            let _ = keys;
        }
        if found == 0 {
            ui.label(muted("Nothing matches. Try a shorter word, or part of a registry name like \"Dpc\"."));
        }
    }

    // ───────────── review and apply ─────────────

    fn review(&self, v: &View) -> Review {
        let mut good = Vec::new();
        let mut strong = Vec::new();
        for t in &self.cat.tweaks {
            let status = v.status(&t.id);
            if t.page == Page::Legacy || t.default_on && status.is_on() || status.is_on() || !status.can_change() {
                continue;
            }
            let recommended = t.recommended(v.form, &v.facts);
            let item = ReviewItem {
                id: t.id.clone(),
                nvidia: false,
                title: t.title.clone(),
                note: t.warning(&v.facts).unwrap_or(&t.summary).to_string(),
                risk: t.risk,
                on: recommended,
            };
            if recommended { good.push(item) } else { strong.push(item) }
        }
        if let (Ok(nv), Some(gpu)) = (&v.nvidia, v.hw.nvidia()) {
            for t in self.cat.nvidia.iter().filter(|t| t.recommended(gpu, v.form)) {
                if nv.get(&t.id).is_some_and(|s| !s.status.is_on() && s.status.can_change()) {
                    good.push(ReviewItem {
                        id: t.id.clone(),
                        nvidia: true,
                        title: t.title.clone(),
                        note: t.summary.clone(),
                        risk: Risk::Safe,
                        on: true,
                    });
                }
            }
        }
        strong.sort_by_key(|i| i.risk == Risk::Expert);
        let picked = v.plan.as_ref().and_then(crate::power::picked);
        let plan = if v.hw.laptop { Pick::PluggedIn } else { Pick::Tweaked };
        Review {
            good,
            strong,
            priority_on: v.priority.unwrap_or(priority::DEFAULT) == priority::DEFAULT,
            plan: matches!(picked, None | Some(Pick::Balanced)).then_some(plan),
            plan_on: true,
        }
    }

    fn show_popup(&mut self, ctx: &Context, v: &View) {
        let Some(mut popup) = self.popup.take() else { return };
        let wide = matches!(popup, Popup::Review(_) | Popup::Setup(_));
        let frame = Frame::new()
            .fill(PANEL)
            .stroke(stroke(1.0, EDGE))
            .corner_radius(10)
            .inner_margin(Margin::same(if wide { 0 } else { 22 }));
        let mut close = false;
        let mut send = None;
        let question = matches!(popup, Popup::Backup { .. });
        let modal = Modal::new(Id::new("popup")).frame(frame).backdrop_color(Color32::from_black_alpha(150));
        let r = modal.show(ctx, |ui| match &mut popup {
            Popup::Confirm { title, text, yes, danger, other, job } => {
                ui.set_width(if other.is_some() { 500.0 } else { 420.0 });
                ui.label(RichText::new(title.as_str()).font(heading(18.0)));
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(RichText::new(text.as_str()).font(body(14.0)).color(mix(MUTED, TEXT, 0.4))).wrap(),
                );
                ui.add_space(16.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "", yes, if *danger { Look::Danger } else { Look::Primary }).clicked() {
                        send = Some(job.clone());
                        close = true;
                    }
                    if let Some((label, job)) = other
                        && button(ui, "", label, Look::Plain).clicked()
                    {
                        send = Some(job.clone());
                        close = true;
                    }
                    if button(ui, "", "Cancel", Look::Plain).clicked() {
                        close = true;
                    }
                });
            }
            Popup::Backup { registry, point, then } => {
                if let Some(answer) = backup::question(ui, registry, point) {
                    send = answer.map(|(registry, point)| Job::Answer { registry, point, then: std::mem::take(then) });
                    close = true;
                }
            }
            Popup::Review(review) => {
                ui.set_width(660.0);
                let height = (ctx.content_rect().height() - 90.0).min(720.0);
                if let Some(answer) = overview::review_window(ui, v, review, height) {
                    send = answer;
                    close = true;
                }
            }
            Popup::Setup(loaded) => {
                ui.set_width(660.0);
                let height = (ctx.content_rect().height() - 90.0).min(720.0);
                if let Some(answer) = overview::setup_window(ui, loaded, height) {
                    send = answer;
                    close = true;
                }
            }
        });
        let nothing = send.is_none();
        if let Some(job) = send {
            if let Job::Set(list) = &job {
                self.pending.extend(list.iter().cloned());
            }
            self.send(job);
        }
        // Clicking next to a question answers it with no. The long list needs a real answer, so a stray
        // click doesn't throw away everything you ticked.
        let away = if wide { ctx.input(|i| i.key_pressed(egui::Key::Escape)) } else { r.should_close() };
        if !(close || away) {
            self.popup = Some(popup);
        } else if question && nothing {
            // Cancelled, so the switches that were waiting go back.
            self.pending.clear();
        }
    }

    fn show_toasts(&mut self, ctx: &Context) {
        let mut closed = None;
        let mut y = -20.0;
        // The newest one sits at the bottom.
        for (i, t) in self.toasts.iter().enumerate().rev() {
            let (sign, color) = match t.level {
                Level::Good => (icon::CHECK_CIRCLE, CYAN),
                Level::Info => (icon::INFO, BLUE),
                Level::Bad => (icon::WARNING, RED),
            };
            let bar = if self.busy.is_some() || self.view.as_ref().is_some_and(|v| v.restart != Restart::None) {
                50.0
            } else {
                0.0
            };
            let r = Area::new(Id::new(("toast", i)))
                .order(Order::Tooltip)
                .anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, y - bar))
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(mix(HEADER, color, 0.08))
                        .stroke(stroke(1.0, mix(EDGE, color, 0.6)))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(14, 11))
                        .show(ui, |ui| {
                            ui.horizontal_top(|ui| {
                                ui.label(RichText::new(sign).font(body(18.0)).color(color));
                                ui.allocate_ui_with_layout(vec2(320.0, 0.0), Layout::top_down(Align::Min), |ui| {
                                    ui.add(egui::Label::new(theme::text(t.text.as_str())).wrap());
                                });
                                let x = egui::Label::new(RichText::new(icon::X).font(body(14.0)).color(MUTED))
                                    .sense(Sense::click());
                                if ui.add(x).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                    closed = Some(i);
                                }
                            });
                        });
                });
            y -= r.response.rect.height() + 8.0;
        }
        if let Some(i) = closed {
            self.toasts.remove(i);
        }
    }

    // ───────────── shared by the pages ─────────────

    /// Asks first when a tweak needs it, otherwise flips it right away.
    fn flip(&mut self, v: &View, t: &Tweak, on: bool) {
        let job = Job::Set(vec![(t.id.clone(), on)]);
        match t.warning(&v.facts).filter(|_| on && !t.default_on) {
            Some(text) => {
                self.popup = Some(Popup::Confirm {
                    title: t.title.clone(),
                    text: text.into(),
                    yes: "Do it anyway",
                    danger: t.risk == Risk::Expert,
                    other: None,
                    job,
                });
            }
            None => {
                self.pending.insert(t.id.clone(), on);
                self.send(job);
            }
        }
    }

    /// Runs a guide's button. Copying and changing pages happen here, the rest goes to the worker.
    fn act(&mut self, ctx: &Context, what: &ActionKind) {
        match what {
            ActionKind::Copy(text) => ctx.copy_text(text.clone()),
            ActionKind::App(name) if name == "page:nvidia" => self.go(Tab::Nvidia),
            ActionKind::App(name) if name == "bios" => {
                self.popup = Some(Popup::Confirm {
                    title: "Restart into the BIOS?".into(),
                    text: "Save your work first. The PC restarts right away and opens its BIOS instead of Windows."
                        .into(),
                    yes: "Restart into BIOS",
                    danger: false,
                    other: None,
                    job: Job::Do(what.clone()),
                });
            }
            _ => self.send(Job::Do(what.clone())),
        }
    }

    /// Jumps to a tweak and lights it up for a moment.
    fn show_tweak(&mut self, ctx: &Context, id: &str, tab: Tab) {
        self.go(tab);
        self.scroll_up = false;
        self.find = Some((id.to_string(), ctx.input(|i| i.time) + 2.5));
    }

    /// Scrolls to a row that was jumped to and draws a bar next to it.
    fn mark_found(&mut self, ui: &Ui, id: &str, rect: egui::Rect) {
        let Some((target, until)) = &self.find else { return };
        if target != id {
            return;
        }
        let now = ui.input(|i| i.time);
        if now > *until {
            self.find = None;
            return;
        }
        ui.scroll_to_rect(rect, Some(Align::Center));
        let bar = egui::Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
        ui.painter().rect_filled(bar, CornerRadius::same(2), EYE);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }
}

impl egui_software_backend::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut egui_software_backend::SoftwareBackend) {
        self.frame(ui);
    }
}

pub const LOGO: &[u8] = include_bytes!("../../assets/logo.png");

/// Unpacks the logo to plain pixels: width, height, RGBA.
pub fn logo_pixels() -> Option<(u32, u32, Vec<u8>)> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(LOGO)).read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    (info.color_type == png::ColorType::Rgba).then_some((info.width, info.height, buf))
}

fn load_logo(ctx: &Context) -> Option<TextureHandle> {
    let (w, h, pixels) = logo_pixels()?;
    let image = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &pixels);
    Some(ctx.load_texture("logo", image, TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear))))
}
