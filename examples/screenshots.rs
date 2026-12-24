//! Draws the app's pages to PNG files without opening a window:
//!
//! ```text
//! cargo run --release --example screenshots -- docs/screenshots
//! ```
//!
//! That makes the ones for the README. Add `--all` for every page and state, which is handy for checking
//! how a change looks.
//!
//! It uses the pretend PC from `sys::fake`, so it works on any computer and changes nothing.

use egui::{Context, Event, Pos2, RawInput, Rect, Vec2, pos2, vec2};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use latency_optimizer::app::{Core, Job};
use latency_optimizer::catalog::{Catalog, Page};
use latency_optimizer::driver::Stage;
use latency_optimizer::engine;
use latency_optimizer::hw::{Hardware, Vendor};
use latency_optimizer::sys::Sys;
use latency_optimizer::sys::fake::{Fake, amd, desktop, laptop};
use latency_optimizer::ui::{App, Tab};
use std::path::Path;
use std::sync::Arc;

struct Camera {
    ctx: Context,
    render: EguiSoftwareRender,
    size: Vec2,
    scale: f32,
    time: f64,
}

impl Camera {
    fn new(size: Vec2, scale: f32) -> Camera {
        let ctx = Context::default();
        ctx.set_pixels_per_point(scale);
        Camera { ctx, render: EguiSoftwareRender::new(ColorFieldOrder::Rgba), size, scale, time: 0.0 }
    }

    fn frame(&mut self, app: &mut App, events: Vec<Event>) -> Vec<u8> {
        self.time += 0.1;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            focused: true,
            ..RawInput::default()
        };
        let out = self.ctx.run_ui(input, |ui| app.frame(ui));
        let shapes = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        let (w, h) = ((self.size.x * self.scale) as usize, (self.size.y * self.scale) as usize);
        let mut pixels = vec![[0u8; 4]; w * h];
        self.render.render(
            &mut BufferMutRef::new(&mut pixels, w, h),
            &shapes,
            &out.textures_delta,
            out.pixels_per_point,
        );
        pixels.into_iter().flat_map(|[r, g, b, _]| [r, g, b]).collect()
    }

    /// Runs a few frames so layouts and animations settle, then saves the last one.
    fn shoot(&mut self, app: &mut App, file: &Path) {
        for _ in 0..8 {
            self.frame(app, vec![]);
        }
        let pixels = self.frame(app, vec![]);
        let (w, h) = ((self.size.x * self.scale) as u32, (self.size.y * self.scale) as u32);
        let mut png = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(file).unwrap()), w, h);
        png.set_color(png::ColorType::Rgb);
        png.set_compression(png::Compression::High);
        png.write_header().unwrap().write_image_data(&pixels).unwrap();
        println!("{}", file.display());
    }
}

/// A PC where somebody has already turned on a good part of the list.
fn used(hw: Hardware) -> Fake {
    let cat = Arc::new(Catalog::built_in());
    let sys = Fake::new(&cat, hw.clone());
    let form = hw.detected_form();
    let facts = hw.facts(form);
    let skip = [
        "mmcss-games",
        "input-buffers",
        "key-repeat",
        "windowed-opt",
        "nic-buffers",
        "edge-background",
        "menu-delay",
        "gpu-irq",
    ];
    for t in &cat.tweaks {
        if t.recommended(form, &facts) && !t.default_on && !skip.contains(&t.id.as_str()) {
            engine::change(t, &sys, &hw, true);
        }
    }
    if let Ok(mut drs) = sys.nvidia() {
        let some = ["low-latency", "vsync-off", "gsync-off", "texture-quality"];
        for t in cat.nvidia.iter().filter(|t| some.contains(&t.id.as_str())) {
            t.change(&mut *drs, true).unwrap();
        }
        drs.save().unwrap();
    }
    let _ = latency_optimizer::priority::write(&sys, 0x16);
    // Half of the DisplayPostProcessing tweak, to show what "partly on" looks like.
    let t = cat.tweak("mmcss-audio-display").unwrap();
    sys.set(&t.reg[1].key, &t.reg[1].name, t.reg[1].off.as_ref().unwrap()).unwrap();
    sys
}

fn used_pc(hw: Hardware) -> Core {
    Core::new(Arc::new(used(hw)), Arc::new(Catalog::built_in()))
}

/// The backup question, answered. It would cover what the picture is about.
fn no_backup() -> Job {
    Job::Answer { registry: false, point: false, then: vec![] }
}

/// The same PC with Process Lasso, and a driver installed by NVCleanstall with telemetry off.
fn tuned_pc(lasso: u32) -> Core {
    let cat = Arc::new(Catalog::built_in());
    let sys = Fake::new(&cat, desktop());
    sys.with_process_lasso();
    sys.without_telemetry();
    sys.write_file(r"C:\Users\Player\Desktop\NVCleanstall_1.19.0.exe", b"MZ").unwrap();
    latency_optimizer::lasso::set(&sys, lasso).unwrap();
    Core::new(Arc::new(sys), cat)
}

/// A PC where a Windows and a driver update undid a few things since last time.
fn updated_pc() -> Core {
    let sys = used(desktop());
    let mut core = Core::new(Arc::new(sys.clone()), Arc::new(Catalog::built_in()));
    let mut ignore = |_| {};
    core.run(Job::Priority(0x16), &mut ignore);
    core.run(Job::AddGame { exe: "cs2.exe".into(), cpu: true }, &mut ignore);
    let cat = core.cat.clone();
    let mut hw = desktop();
    for id in ["mmcss-share", "mouse-accel", "win-telemetry"] {
        latency_optimizer::engine::change(cat.tweak(id).unwrap(), &sys, &hw, false);
    }
    let mut drs = sys.nvidia().unwrap();
    cat.nvidia.iter().find(|t| t.id == "low-latency").unwrap().change(&mut *drs, false).unwrap();
    drs.save().unwrap();
    hw.revision += 412;
    Core::new(Arc::new(Fake::from_world(hw, sys.world())), cat)
}

fn updating_pc() -> Core {
    let sys = used(desktop());
    sys.release("0.3.0", b"MZ", b"MZ");
    Core::new(Arc::new(sys), Arc::new(Catalog::built_in()))
}

/// A fresh Windows, with the old setup waiting on another drive.
fn reinstalled_pc() -> Core {
    const FILE: &str = r"D:\\My Latency Optimizer setup.reg";
    let cat = Arc::new(Catalog::built_in());
    let old = Fake::new(&cat, desktop());
    let mut core = Core::new(Arc::new(old.clone()), cat.clone());
    let mut ignore = |_| {};
    let on = cat.tweaks.iter().filter(|t| t.recommended(core.view.form, &core.view.facts) && !t.default_on);
    let list = on.map(|t| (t.id.clone(), true)).collect();
    core.run(Job::Set(list), &mut ignore);
    core.run(Job::SetNvidia(cat.nvidia.iter().map(|t| (t.id.clone(), true)).collect()), &mut ignore);
    core.run(Job::Priority(0x16), &mut ignore);
    old.will_pick(FILE);
    core.run(Job::ExportSetup, &mut ignore);
    let new = Fake::new(&cat, desktop());
    new.write_file(FILE, &old.read_file(FILE).unwrap()).unwrap();
    new.will_pick(FILE);
    Core::new(Arc::new(new), cat)
}

fn main() {
    let folder = std::env::args().nth(1).unwrap_or_else(|| "docs/screenshots".into());
    let all = std::env::args().any(|a| a == "--all");
    let folder = Path::new(&folder);
    std::fs::create_dir_all(folder).unwrap();
    let want = |name: &str| all || ["overview", "latency", "nvidia", "driver", "changed"].contains(&name);

    let tall = |page: &str| match page {
        "latency" => 2300.0,
        "windows" => 3000.0,
        "gaming" | "graphics" | "nvidia" | "input" | "network" => 1900.0,
        _ => 1500.0,
    };
    let pages: [(&str, Tab); 14] = [
        ("overview", Tab::Overview),
        ("latency", Tab::Tweaks(Page::Latency)),
        ("input", Tab::Tweaks(Page::Input)),
        ("graphics", Tab::Tweaks(Page::Graphics)),
        ("nvidia", Tab::Nvidia),
        ("gaming", Tab::Tweaks(Page::Gaming)),
        ("power", Tab::Tweaks(Page::Power)),
        ("memory", Tab::Tweaks(Page::Memory)),
        ("network", Tab::Tweaks(Page::Network)),
        ("windows", Tab::Tweaks(Page::Windows)),
        ("legacy", Tab::Tweaks(Page::Legacy)),
        ("driver", Tab::Driver),
        ("guides", Tab::Guides),
        ("backup", Tab::Backup),
    ];
    // One at the size the window opens with, and one tall enough to show the whole page.
    for (name, tab) in pages {
        for (kind, size) in [("window", vec2(1180.0, 800.0)), ("whole", vec2(1180.0, tall(name)))] {
            let file = if kind == "window" { name.to_string() } else { format!("{name}-{kind}") };
            if !want(&file) {
                continue;
            }
            let mut camera = Camera::new(size, 1.0);
            let mut app = App::direct(&camera.ctx, used_pc(desktop()));
            camera.frame(&mut app, vec![]);
            app.send(no_backup());
            app.go(tab);
            if name == "latency" && kind == "whole" {
                app.send(Job::FindTimer);
                app.send(Job::AddGame { exe: "FortniteClient-Win64-Shipping.exe".into(), cpu: true });
            }
            if name == "backup" {
                app.send(Job::Set(vec![("menu-delay".into(), true)]));
                app.send(Job::Backup(latency_optimizer::backup::Kind::Quick));
            }
            if name == "memory" && kind == "whole" {
                app.expand("cpu-mitigations");
                app.expand("memory-compression");
            }
            if name == "graphics" && kind == "whole" {
                app.expand("gpu-pstates");
            }
            if name == "guides" && kind == "whole" {
                app.expand("guide-bios");
                app.expand("guide-nvcp");
            }
            camera.shoot(&mut app, &folder.join(format!("{file}.png")));
        }
    }

    let special = |name: &str, size: Vec2, core: Core, act: &dyn Fn(&mut App)| {
        if !want(name) {
            return;
        }
        let mut camera = Camera::new(size, 1.0);
        let mut app = App::direct(&camera.ctx, core);
        camera.frame(&mut app, vec![]);
        if !name.contains("question") {
            app.send(no_backup());
        }
        act(&mut app);
        camera.shoot(&mut app, &folder.join(format!("{name}.png")));
    };
    let window = vec2(1180.0, 800.0);
    special("review", window, used_pc(desktop()), &|app| app.show_review());
    special("search", window, used_pc(desktop()), &|app| app.search_for("nvidia"));
    special("laptop", window, used_pc(laptop()), &|_| {});
    special("small", vec2(940.0, 620.0), used_pc(desktop()), &|app| app.go(Tab::Tweaks(Page::Latency)));
    special("update", window, updating_pc(), &|app| app.send(Job::CheckUpdate));
    special("overview-end", vec2(1180.0, 1500.0), used_pc(desktop()), &|app| app.go(Tab::Overview));
    special("changed", window, updated_pc(), &|app| app.go(Tab::Overview));
    special("changed-page", window, updated_pc(), &|app| app.go(Tab::Tweaks(Page::Input)));
    special("setup", window, reinstalled_pc(), &|app| app.send(Job::OpenSetup));
    special("backup-question", window, used_pc(desktop()), &|app| {
        app.go(Tab::Tweaks(Page::Input));
        app.send(Job::Set(vec![("key-repeat".into(), true)]));
    });
    special("lasso", vec2(1180.0, 2300.0), tuned_pc(0), &|app| {
        app.go(Tab::Tweaks(Page::Latency));
        app.show_timer_question();
    });
    special("lasso-set", vec2(1180.0, 2300.0), tuned_pc(5070), &|app| app.go(Tab::Tweaks(Page::Latency)));
    special("no-telemetry", vec2(1180.0, 1900.0), tuned_pc(0), &|app| {
        app.go(Tab::Tweaks(Page::Windows));
        app.expand("nvidia-telemetry");
    });
    special("driver-ready", window, tuned_pc(0), &|app| app.go(Tab::Driver));
    special("driver-install", vec2(1180.0, 1500.0), tuned_pc(0), &|app| {
        app.send(Job::WindowsDrivers(false));
        app.send(Job::DriverStage(Stage::Install));
        app.send(Job::DriverTick("best".into(), true));
        app.go(Tab::Driver);
    });
    special("driver-finish", window, tuned_pc(0), &|app| {
        app.send(Job::WindowsDrivers(false));
        app.send(Job::DriverStage(Stage::Finish));
        app.go(Tab::Driver);
    });
    let mut safe = desktop();
    safe.safe_mode = true;
    special("driver-safe-mode", vec2(1024.0, 768.0), used_pc(safe), &|_| {});
    special("amd-overview", vec2(1180.0, 1500.0), used_pc(amd()), &|_| {});
    special("amd-graphics", vec2(1180.0, 1500.0), used_pc(amd()), &|app| app.go(Tab::Tweaks(Page::Graphics)));
    special("amd-guide", vec2(1180.0, 1700.0), used_pc(amd()), &|app| {
        app.go(Tab::Tweaks(Page::Graphics));
        app.expand("guide-amd-settings");
    });
    special("amd-driver", window, used_pc(amd()), &|app| app.go(Tab::Driver));
    special("amd-install", window, used_pc(amd()), &|app| {
        app.send(Job::DriverStage(Stage::Install));
        app.go(Tab::Driver);
    });
    let mut intel = amd();
    intel.gpus[0].name = "Intel Arc B580 Graphics".into();
    intel.gpus[0].vendor = Vendor::Intel;
    special("intel-install", window, used_pc(intel), &|app| {
        app.send(Job::DriverStage(Stage::Install));
        app.go(Tab::Driver);
    });
    let cat = Arc::new(Catalog::built_in());
    let without = Fake::new(&cat, desktop());
    without.remove_file(r"C:\Users\Player\Downloads\DDU v18.1.6.4\Display Driver Uninstaller.exe").unwrap();
    special("no-ddu", window, Core::new(Arc::new(without), cat), &|app| app.go(Tab::Driver));
    special("message", window, used_pc(desktop()), &|app| app.send(Job::AddGame { exe: "fortnite".into(), cpu: true }));

    // The same page on a 150% screen.
    if want("scaled") {
        let mut camera = Camera::new(window, 1.5);
        let mut app = App::direct(&camera.ctx, used_pc(desktop()));
        camera.frame(&mut app, vec![Event::PointerMoved(pos2(600.0, 520.0))]);
        camera.shoot(&mut app, &folder.join("scaled.png"));
    }
}
