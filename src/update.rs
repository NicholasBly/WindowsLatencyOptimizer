//! Looks for a newer release on GitHub and swaps the program for it.
//!
//! The app runs as administrator, so this is careful about what it lets in: only HTTPS, only files from the
//! author's own GitHub account, and only if the file matches the SHA-256 that GitHub lists for it. The
//! download waits in the app's folder, which other programs can't write to unless they're administrators too.

use crate::sys::{Res, Sys};
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// The newest release that isn't a draft or a pre-release.
pub const LATEST: &str = "https://api.github.com/repos/NicholasBly/WindowsLatencyOptimizer/releases/latest";
/// Every link in the answer has to start with this. Not the whole address, so renaming the repo is fine.
const OWNER: &str = "https://github.com/NicholasBly/";
const EXE: &str = "LatencyOptimizer.exe";
const BIGGEST: u64 = 100_000_000;

/// Swaps the program while it's closed and starts it again. A program can't replace itself while it runs,
/// and this way that doesn't take a second .exe.
///
/// The paths come in as environment variables, so nothing in them can be mistaken for a command.
pub const SWAP: &str = r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$app = $env:LO_APP; $new = $env:LO_NEW; $old = "$app.old"
$moved = $false
Write-Host 'Updating Latency Optimizer. This window closes by itself.'
try {
  $running = Get-Process -Id $env:LO_PID -ErrorAction SilentlyContinue
  if ($running -and -not $running.WaitForExit(30000)) { throw 'The app is still open.' }
  for ($try = 1; ; $try++) {
    try {
      [IO.File]::Delete($old)
      [IO.File]::Move($app, $old)
      $moved = $true
      break
    } catch {
      # A virus scanner can hold on to the file for a moment.
      if ($try -ge 20) { throw }
      Start-Sleep -Milliseconds 500
    }
  }
  [IO.File]::Copy($new, $app, $true)
  $sha = [Security.Cryptography.SHA256]::Create().ComputeHash([IO.File]::ReadAllBytes($app))
  if ([BitConverter]::ToString($sha).Replace('-', '') -ne $env:LO_HASH) { throw 'The new file is damaged.' }
  foreach ($file in $old, $new) { try { [IO.File]::Delete($file) } catch { } }
} catch {
  if ($moved) { [IO.File]::Delete($app); [IO.File]::Move($old, $app) }
  Write-Host "The update didn't work. $_" -ForegroundColor Red
  Write-Host 'You still have the version from before. It opens again in a few seconds.'
  Start-Sleep -Seconds 8
}
Start-Process -FilePath $app
"#;

/// A release that's newer than this program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// Its page on GitHub, with the list of changes.
    pub page: String,
    url: String,
    sha256: String,
    size: u64,
}

#[derive(Deserialize)]
struct Answer {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    /// `sha256:` and 64 hex digits.
    digest: Option<String>,
}

/// `0.2.0` or `v0.2.0`. Anything else, like `0.3.0-beta`, isn't for everyone yet.
fn number(tag: &str) -> Option<[u32; 3]> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.').map(|p| p.parse().ok());
    let out = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(out)
}

/// Makes sense of GitHub's answer. `None` when this is the newest version already.
fn read(answer: &[u8], current: &str) -> Res<Option<Release>> {
    let odd = "GitHub's answer didn't make sense. Try again later.";
    let a: Answer = serde_json::from_slice(answer).map_err(|_| odd)?;
    let (Some(new), Some(mine)) = (number(&a.tag_name), number(current)) else { return Ok(None) };
    if a.draft || a.prerelease || new <= mine {
        return Ok(None);
    }
    let version = a.tag_name.trim_start_matches('v').to_string();
    let Some(file) = a.assets.iter().find(|f| f.name == EXE) else {
        // The release is made first and the file follows a few minutes later.
        return Err(format!("Version {version} is out, but its file isn't there yet. Try again in a few minutes."));
    };
    let sha256 = file.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).unwrap_or_default().to_lowercase();
    let good_hash = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
    let good_links = [&file.browser_download_url, &a.html_url].iter().all(|u| u.starts_with(OWNER));
    if !good_hash || !good_links || file.size > BIGGEST {
        return Err(odd.into());
    }
    let url = file.browser_download_url.clone();
    Ok(Some(Release { version, page: a.html_url, url, sha256, size: file.size }))
}

fn folder(sys: &dyn Sys) -> Res<String> {
    Ok(format!(r"{}\Update", sys.data_dir()?))
}

/// Downloads with the curl that comes with Windows.
fn fetch(sys: &dyn Sys, url: &str, file: &str, seconds: &str) -> Res<Vec<u8>> {
    let _ = sys.remove_file(file);
    let agent = format!("LatencyOptimizer/{CURRENT}");
    let biggest = BIGGEST.to_string();
    // `-q` has to come first. It skips curl's settings file, which any program could have written.
    let args = [
        "-q",
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--ssl-revoke-best-effort",
        "--tlsv1.2",
        "--connect-timeout",
        "10",
        "--max-time",
        seconds,
        "--max-filesize",
        &biggest,
        "--user-agent",
        &agent,
        "--create-dirs",
        "--output",
        file,
        url,
    ];
    let out = sys.run("curl.exe", &args)?;
    if !out.ok() {
        return Err(match out.code {
            // GitHub says "not found" for a repo without releases, and "forbidden" after too many questions.
            22 => "GitHub didn't have an answer right now. Try again later.".into(),
            _ => "Couldn't reach GitHub. Check your internet connection.".into(),
        });
    }
    sys.read_file(file)
}

/// Asks GitHub. `None` means there's nothing newer.
pub fn check(sys: &dyn Sys) -> Res<Option<Release>> {
    let file = format!(r"{}\latest.json", folder(sys)?);
    let answer = fetch(sys, LATEST, &file, "20");
    let _ = sys.remove_file(&file);
    read(&answer?, CURRENT)
}

/// Downloads the new version, makes sure it's the real one, and starts the swap. The app has to close right
/// after this.
pub fn install(sys: &dyn Sys, release: &Release) -> Res<()> {
    let file = format!(r"{}\new-version", folder(sys)?);
    let bytes = fetch(sys, &release.url, &file, "600")?;
    let hash: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if bytes.len() as u64 != release.size || hash != release.sha256 || !bytes.starts_with(b"MZ") {
        let _ = sys.remove_file(&file);
        return Err("The download doesn't match the file on GitHub, so it was thrown away. Nothing changed.".into());
    }
    sys.swap_program(&file, &hash)
}

/// Removes what an update left behind.
pub fn clean_up(sys: &dyn Sys) {
    let mut files = vec![format!("{}.old", sys.own_path())];
    files.extend(folder(sys).map(|f| format!(r"{f}\new-version")));
    for f in files.iter().filter(|f| sys.file_exists(f)) {
        let _ = sys.remove_file(f);
    }
}

/// An answer like GitHub's, for tests and screenshots.
pub fn pretend_answer(tag: &str, file: &[u8]) -> String {
    let hash: String = Sha256::digest(file).iter().map(|b| format!("{b:02x}")).collect();
    let repo = format!("{OWNER}WindowsLatencyOptimizer/releases");
    serde_json::json!({
        "tag_name": tag, "html_url": format!("{repo}/tag/{tag}"), "draft": false, "prerelease": false,
        "assets": [
            { "name": format!("LatencyOptimizer-{tag}.zip"), "size": 1, "digest": null,
              "browser_download_url": format!("{repo}/download/{tag}/LatencyOptimizer-{tag}.zip") },
            { "name": EXE, "size": file.len(), "digest": format!("sha256:{hash}"),
              "browser_download_url": format!("{repo}/download/{tag}/{EXE}") },
        ],
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn see(tag: &str) -> Option<String> {
        read(pretend_answer(tag, b"MZ").as_bytes(), "0.9.0").unwrap().map(|r| r.version)
    }

    #[test]
    fn only_newer_finished_versions_count() {
        assert_eq!(see("0.10.0").as_deref(), Some("0.10.0"), "ten is more than nine");
        assert_eq!(see("v1.0.0").as_deref(), Some("1.0.0"));
        for tag in ["0.9.0", "0.8.12", "v0.9.0", "1.0.0-beta", "nightly", "1.0", "1.0.0.1"] {
            assert_eq!(see(tag), None, "{tag}");
        }
        for flag in ["draft", "prerelease"] {
            let text =
                pretend_answer("2.0.0", b"MZ").replace(&format!("\"{flag}\":false"), &format!("\"{flag}\":true"));
            assert_eq!(read(text.as_bytes(), "0.9.0"), Ok(None), "{flag}");
        }
    }

    #[test]
    fn odd_answers_are_refused() {
        let good = pretend_answer("2.0.0", b"MZ");
        let bad = [
            good.replace("https://github.com/NicholasBly/", "https://github.com/SomeoneElse/"),
            good.replace("https://github.com/NicholasBly/", "https://github.com.evil.example/NicholasBly/"),
            good.replace("https://", "http://"),
            good.replace("sha256:", "md5:"),
            good.replace("sha256:", "sha256:zz"),
            good.replace("\"LatencyOptimizer.exe\"", "\"Other.exe\""),
            "<html>".into(),
        ];
        for text in bad {
            assert_ne!(text, good);
            assert!(read(text.as_bytes(), "0.9.0").is_err(), "{text}");
        }
    }
}
