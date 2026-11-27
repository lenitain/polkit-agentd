use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub comm: Option<String>,
    pub cmdline: Vec<String>,
    pub exe: Option<String>,
    pub cwd: Option<String>,
    pub parents: Vec<ParentInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ParentInfo {
    pub pid: u32,
    pub comm: Option<String>,
    pub cmdline: Vec<String>,
    pub exe: Option<String>,
}

pub fn from_details(
    details: &BTreeMap<String, String>,
) -> (Option<ProcessInfo>, Option<ProcessInfo>) {
    let caller = details
        .get("polkit.caller-pid")
        .and_then(|value| value.parse::<u32>().ok())
        .and_then(enrich);
    let subject = details
        .get("polkit.subject-pid")
        .and_then(|value| value.parse::<u32>().ok())
        .and_then(enrich);
    (caller, subject)
}

pub fn enrich(pid: u32) -> Option<ProcessInfo> {
    let proc_dir = Path::new("/proc").join(pid.to_string());
    let comm = read_comm(&proc_dir);
    let cmdline = read_cmdline(&proc_dir);
    let exe = read_link(&proc_dir.join("exe"));
    let cwd = read_link(&proc_dir.join("cwd"));

    if comm.is_none() && cmdline.is_empty() && exe.is_none() && cwd.is_none() {
        return None;
    }

    let mut parents = Vec::new();
    let mut seen = HashSet::new();
    seen.insert(pid);
    let mut current = pid;
    for _ in 0..8 {
        let Some(ppid) = read_ppid(&proc_dir_for(current)) else {
            break;
        };
        if ppid == 0 || ppid == 1 || !seen.insert(ppid) {
            break;
        }
        let parent_dir = proc_dir_for(ppid);
        parents.push(ParentInfo {
            pid: ppid,
            comm: read_comm(&parent_dir),
            cmdline: read_cmdline(&parent_dir),
            exe: read_link(&parent_dir.join("exe")),
        });
        current = ppid;
    }

    Some(ProcessInfo {
        pid,
        comm,
        cmdline,
        exe,
        cwd,
        parents,
    })
}

fn proc_dir_for(pid: u32) -> std::path::PathBuf {
    Path::new("/proc").join(pid.to_string())
}

fn read_link(path: &Path) -> Option<String> {
    std::fs::read_link(path)
        .ok()
        .map(|target| target.to_string_lossy().into_owned())
}

fn read_comm(proc_dir: &Path) -> Option<String> {
    std::fs::read_to_string(proc_dir.join("comm"))
        .ok()
        .map(|value| value.trim_end_matches('\n').to_owned())
        .filter(|value| !value.is_empty())
}

fn read_cmdline(proc_dir: &Path) -> Vec<String> {
    let Ok(bytes) = std::fs::read(proc_dir.join("cmdline")) else {
        return Vec::new();
    };
    bytes
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect()
}

fn read_ppid(proc_dir: &Path) -> Option<u32> {
    let stat = std::fs::read_to_string(proc_dir.join("stat")).ok()?;
    // The comm field is parenthesized and may contain spaces and ')'. The
    // fixed fields start after the last ')'.
    let after_comm = stat.rsplit_once(')')?.1;
    let mut fields = after_comm.split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_is_readable() {
        let info = enrich(std::process::id()).expect("current process should be readable");
        assert_eq!(info.pid, std::process::id());
        assert!(!info.cmdline.is_empty());
    }

    #[test]
    fn missing_process_is_none() {
        assert!(enrich(u32::MAX).is_none());
    }

    #[test]
    fn ppid_parser_handles_comm_with_spaces() {
        let dir = std::env::temp_dir().join(format!("polkit-agentd-stat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("stat"), "123 (a b) S 456 1 1 0 -1\n").unwrap();
        assert_eq!(read_ppid(&dir), Some(456));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
