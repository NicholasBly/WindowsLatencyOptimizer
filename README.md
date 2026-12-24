<img src="assets/logo.png" width="96" align="left" alt="NB cat logo">

# Latency Optimizer

All of [Windows-11-Latency-Optimization](https://github.com/NicholasBly/Windows-11-Latency-Optimization) in one
program. It shows which tweaks are already on, turns them on with a switch, and undoes every one of them.

<br clear="left">

![The overview page, with one square per tweak](docs/screenshots/overview.png)

## Use it

1. Download `LatencyOptimizer.exe` from **Releases** and run it. There's nothing to install.
2. Click **Yes** when Windows asks for administrator rights. Almost every tweak needs them.
3. Click **Review and apply**, untick what you don't want, and apply.

Windows may say it doesn't know this app, because the file isn't signed with a paid certificate. Click
**More info**, then **Run anyway**.

## What's in it

- **Around 60 switches** for latency, mouse and keyboard, graphics, gaming, power, memory, network and privacy. Open a
  row to see exactly which values it changes, what they are now, and what Windows ships with.
- **Win32PrioritySeparation picker.** Click a value and it changes instantly, even with a game open.
- **NVIDIA profile** without Profile Inspector. It picks DLSS and power settings for your card and for desktop or
  laptop. It can also import and save `.nip` files. AMD owners get a guide with the matching settings instead.
- **Timer tool** that finds the most accurate timer value for your PC and keeps it set. If you have Process Lasso, it
  can set the value there instead of starting something of its own.
- **Clean driver install** that restarts into Safe Mode once, runs DDU, comes back, and walks you through
  NVCleanstall, or AMD's or Intel's own installer.
- **Guided steps** for things no program can do for you, like BIOS settings. Each one opens the right place.
- **Backups.** Before your first change, the app asks if you want a registry backup and a restore point. You can also
  export the whole registry.
- **Tells you what changed.** If a Windows update, a driver update or another tool changed a setting since last time, a
  banner shows what it was and what it is now. Put it back or keep it, one by one if you like.
- **Your setup in one file.** Export everything that's turned on to a `.reg` file, and load it again after reinstalling
  Windows.

- **Updates itself.** It asks GitHub for a newer version when it opens, and you decide if it gets installed. The switch
  for that is at the bottom of the first page. That one question is all the app sends by itself.

![The banner that shows what a Windows update changed](docs/screenshots/changed.png)

## Good to know

- Tweaks marked **Expert only** trade security or stability for speed. They're never picked for you.
- The **Legacy** page has values from the original `.reg` file that Windows 11 doesn't appear to read. They're
  there so you can find and remove them.
- "Undo" means the Windows 11 default. To go back to your own earlier settings, restore a backup.

## Moving to a fresh Windows

1. Before you reinstall, click **Export my setup** on the first page. Keep the file on another drive or online.
2. On the new Windows, open **Backup & undo**, click **Load a setup** and pick the file. You see the whole list before
   anything changes.

It's a normal `.reg` file, so you can also double-click it without the app. That only does the registry values that are
the same on every PC. The NVIDIA profile, scheduled tasks, power plan, timer and settings that belong to one graphics
card or network adapter need the app. The file says at the top which ones those are.

Only open files from people you trust. The app itself only does things from its own list, but double-clicking a `.reg`
file does whatever is in it.

## Is my download the real one?

Every release has a `SHA256SUMS.txt`. In PowerShell, this should print the same code as in that file:

```
Get-FileHash LatencyOptimizer.exe
```

When the app updates itself it does this check for you, and throws the file away if it doesn't match.

## Something broken, or an idea?

[Report an issue](https://github.com/NicholasBly/WindowsLatencyOptimizer/issues) if something doesn't work, or suggest a
tweak in the [discussions](https://github.com/NicholasBly/WindowsLatencyOptimizer/discussions).

## Add your own tweak

Tweaks are plain text in [`catalog/tweaks.toml`](catalog/tweaks.toml). Copy a block and change it:

```toml
[[tweak]]
id = "my-tweak"
page = "latency"
section = "My tweaks"
title = "Does something useful"
summary = "One or two sentences about what it does."
for = ["desktop"]            # pre-ticked on desktops. [] for never
risk = "safe"                # safe, care or expert
proof = "community"          # documented, confirmed, community or none
restart = "reboot"           # none, signout or reboot
from = "extra"
reg = [
  # No "off" means Windows doesn't have this value, so undo deletes it.
  { key = 'HKLM\SOFTWARE\Example', name = "Value", on = 1 },
]
```

The NVIDIA switches, blocked sites and guided steps work the same way, in the other files in `catalog/`.
`cargo test` tells you if something's wrong, including a tweak that doesn't undo cleanly.

## Build it

You need [Rust](https://rustup.rs) 1.92 or newer and the "Desktop development with C++" part of Visual Studio.

```
cargo build --release
```

The program ends up in `target\release\LatencyOptimizer.exe`. In Visual Studio, use **Open a local folder** and
type that in **View > Terminal**.

| To do this | Type this |
| --- | --- |
| Try the window without changing anything | `cargo run -- --demo` |
| Run the tests | `cargo test` |
| Make the pictures in this README again | `cargo run --release --example screenshots -- docs/screenshots` |

`cargo run` needs a terminal opened as administrator, since the app asks for those rights.

## GitHub Actions

- **Build and test** runs on every push. The finished `.exe` is under Artifacts on the run's page.
- **Release** runs when you push a version tag, and publishes the `.exe`. Change the version in `Cargo.toml` first.

  ```
  git tag 0.2.0
  git push origin 0.2.0
  ```

  It uploads the `.exe`, a zip and `SHA256SUMS.txt` to a draft first and then publishes it. That order matters if
  **Settings > General > Releases > Enable release immutability** is on, because then nothing can be added or swapped
  after publishing. So push the tag and let it do the rest, instead of publishing the release on the website.

  The app's own updater looks for a file called `LatencyOptimizer.exe` in the newest release, so keep that name.

- **Try on real Windows** is one you start by hand. It turns every tweak on and off on a throwaway machine and
  checks that nothing is left behind.

## How it's put together

| Where | What |
| --- | --- |
| `catalog/` | Every tweak, NVIDIA setting, blocked site and guide, as text |
| `src/engine.rs` | Turns tweaks on and off, and checks what's on |
| `src/watch.rs` | Remembers every setting and finds what something else changed |
| `src/setup.rs` | Exports and loads a setup |
| `src/update.rs` | Finds, checks and installs a new version |
| `src/sys/windows.rs` | The only file that talks to Windows |
| `src/sys/fake.rs` | A pretend PC for the tests and `--demo` |
| `src/app.rs` | Background work, so the window never freezes |
| `src/ui/` | The window |
| `tests/` | Undo, catalog, window and real-registry tests |

The window is drawn by the CPU on purpose. That way it also opens in Safe Mode and right after DDU has removed the
graphics driver.

## Scripts

From an administrator terminal. Use `start /wait LatencyOptimizer.exe ...` in a `.bat` file so it waits.

```
LatencyOptimizer.exe --list
LatencyOptimizer.exe --apply mouse-accel,hags
LatencyOptimizer.exe --undo mouse-accel
LatencyOptimizer.exe --undo all
LatencyOptimizer.exe --backup
LatencyOptimizer.exe --report report.txt
```

`--report` makes a summary for bug reports. It has no names, serial numbers or file paths in it.

## Credits

The tweaks come from years of testing by other people: Savitarax, AlchemyTweaks, AlexanderTheDad, the
[Blur Busters](https://blurbusters.com/) forums and Reddit. Thank you!

## License

MIT, see [`LICENSE`](LICENSE). Fonts and libraries are listed in [`THIRD-PARTY.md`](THIRD-PARTY.md).
