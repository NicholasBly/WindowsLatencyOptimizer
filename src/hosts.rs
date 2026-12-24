//! Blocks tracking servers through the hosts file, one group at a time. Understands the lines the
//! repo's .bat file writes, so those show up as on and can be undone here.

use crate::catalog::HostGroup;
use crate::engine::Status;
use crate::sys::{Res, Sys};
use std::collections::BTreeSet;

const MARK: &str = "# Latency Optimizer";

pub fn path(sys: &dyn Sys) -> String {
    sys.expand(r"%SystemRoot%\System32\drivers\etc\hosts")
}

/// The site a line blocks, if it blocks one.
fn blocked_host(line: &str) -> Option<String> {
    let line = line.split('#').next()?.trim();
    let mut words = line.split_whitespace();
    let address = words.next()?;
    let host = words.next()?;
    let dead_end = matches!(address, "0.0.0.0" | "127.0.0.1" | "::1" | "::");
    (dead_end && words.next().is_none() && !host.eq_ignore_ascii_case("localhost")).then(|| host.to_lowercase())
}

pub fn read(sys: &dyn Sys) -> String {
    sys.read_file(&path(sys)).map(|b| crate::reg::decode_text(&b)).unwrap_or_default()
}

pub fn status(text: &str, group: &HostGroup) -> Status {
    let blocked: BTreeSet<String> = text.lines().filter_map(blocked_host).collect();
    let on = group.hosts.iter().filter(|h| blocked.contains(&h.to_lowercase())).count();
    match on {
        0 => Status::Off,
        n if n == group.hosts.len() => Status::On,
        on => Status::Partial { on, total: group.hosts.len() },
    }
}

/// Returns the new file contents. Every other line stays exactly as it was.
pub fn edit(text: &str, group: &HostGroup, block: bool) -> String {
    let ours: BTreeSet<String> = group.hosts.iter().map(|h| h.to_lowercase()).collect();
    let mut lines: Vec<String> =
        text.lines().filter(|l| !blocked_host(l).is_some_and(|h| ours.contains(&h))).map(str::to_string).collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if block {
        lines.extend(group.hosts.iter().map(|h| format!("0.0.0.0\t{h}\t{MARK}")));
    }
    let mut out = lines.join("\r\n");
    if !out.is_empty() {
        out += "\r\n";
    }
    out
}

/// Like [`edit`], but keeps letters from old Windows code pages the way they were.
fn edit_bytes(old: &[u8], group: &HostGroup, block: bool) -> Vec<u8> {
    let marked = old.starts_with(&[0xFF, 0xFE]) || old.starts_with(&[0xEF, 0xBB, 0xBF]);
    if marked || std::str::from_utf8(old).is_ok() {
        return edit(&crate::reg::decode_text(old), group, block).into_bytes();
    }
    let text: String = old.iter().map(|b| char::from(*b)).collect();
    edit(&text, group, block).chars().map(|c| c as u8).collect()
}

pub fn write_bytes(sys: &dyn Sys, bytes: &[u8]) -> Res<()> {
    sys.write_file(&path(sys), bytes)?;
    // Makes programs notice right away.
    let _ = sys.run("ipconfig.exe", &["/flushdns"]);
    Ok(())
}

pub fn set(sys: &dyn Sys, group: &HostGroup, block: bool) -> Res<()> {
    // Something can have the file locked. Going on with "it's empty" would wipe the user's own lines.
    let old = if sys.file_exists(&path(sys)) { sys.read_file(&path(sys))? } else { vec![] };
    write_bytes(sys, &edit_bytes(&old, group, block))?;
    let want = if block { Status::On } else { Status::Off };
    if status(&read(sys), group) == want {
        Ok(())
    } else {
        Err("Something put the hosts file back, most likely Windows Defender. Allow the change in Windows Security > Protection history, then try again.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group() -> HostGroup {
        HostGroup {
            id: "t".into(),
            title: "T".into(),
            note: None,
            hosts: vec!["a.example.com".into(), "b.example.com".into()],
        }
    }

    const START: &str = "# my notes\r\n127.0.0.1       localhost\r\n10.0.0.5 nas\r\n";

    #[test]
    fn blocking_and_unblocking_leaves_other_lines_alone() {
        let on = edit(START, &group(), true);
        assert_eq!(status(&on, &group()), Status::On);
        assert!(on.starts_with(START));
        assert_eq!(edit(&on, &group(), true), on, "blocking twice changes nothing");
        assert_eq!(edit(&on, &group(), false), START);
    }

    #[test]
    fn lines_from_the_bat_file_are_understood() {
        let text = format!(
            "{START}0.0.0.0\ta.example.com # managed by privacy.sexy\r\n::1\ta.example.com # managed by privacy.sexy\r\n"
        );
        assert_eq!(status(&text, &group()), Status::Partial { on: 1, total: 2 });
        assert_eq!(edit(&text, &group(), false), START);
    }

    #[test]
    fn letters_from_old_code_pages_survive() {
        let old = [b"# Caf\xE9 server\r\n10.0.0.5 nas\r\n".as_slice()].concat();
        let on = edit_bytes(&old, &group(), true);
        assert!(on.starts_with(&old));
        assert_eq!(edit_bytes(&on, &group(), false), old);
    }

    #[test]
    fn real_entries_are_never_mistaken_for_blocks() {
        assert_eq!(blocked_host("10.0.0.5 a.example.com"), None);
        assert_eq!(blocked_host("127.0.0.1 localhost"), None);
        assert_eq!(blocked_host("# 0.0.0.0 a.example.com"), None);
    }
}
