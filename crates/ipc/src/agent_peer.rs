// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Identify a local named-pipe client independently of its MCP messages.
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use windows_sys::Win32::{
    Foundation::{FILETIME, INVALID_HANDLE_VALUE},
    Storage::Packaging::Appx::GetPackageFamilyName,
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
        },
        Pipes::GetNamedPipeClientProcessId,
        Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
};

fn parent_id(pid: u32) -> Option<u32> {
    // SAFETY: process snapshot needs no caller-owned buffers.
    let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: the successful snapshot call transferred this handle to us.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    // SAFETY: the snapshot is live and the entry advertises its exact size.
    let mut ok = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while ok != 0 {
        if entry.th32ProcessID == pid {
            return Some(entry.th32ParentProcessID);
        }
        // SAFETY: the same owned snapshot and writable entry remain live.
        ok = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    None
}

fn process(pid: u32) -> Option<(OwnedHandle, PathBuf, u64)> {
    // SAFETY: query-only access, no inherited handle.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    // SAFETY: OpenProcess returned a new, non-null owned handle.
    let proc = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut path = vec![0u16; 32768];
    let mut n = path.len() as u32;
    // SAFETY: path has n writable UTF-16 elements and proc owns the live handle.
    if unsafe { QueryFullProcessImageNameW(raw, 0, path.as_mut_ptr(), &mut n) } == 0 {
        return None;
    }
    let path = PathBuf::from(String::from_utf16(path.get(..n as usize)?).ok()?);
    let mut time = [FILETIME::default(); 4];
    let [born, exit, kernel, user] = &mut time;
    // SAFETY: four distinct writable FILETIME values and an open process handle.
    if unsafe { GetProcessTimes(raw, born, exit, kernel, user) } == 0
        || exit.dwHighDateTime != 0
        || exit.dwLowDateTime != 0
    {
        return None;
    }
    Some((proc, path, (u64::from(born.dwHighDateTime) << 32) | u64::from(born.dwLowDateTime)))
}

fn codex_package(proc: &OwnedHandle) -> bool {
    let mut family = [0u16; 256];
    let mut n = family.len() as u32;
    // SAFETY: family has capacity for n code units including the terminating zero.
    if unsafe { GetPackageFamilyName(proc.as_raw_handle(), &mut n, family.as_mut_ptr()) } != 0 {
        return false;
    }
    family
        .get(..(n as usize).saturating_sub(1))
        .is_some_and(|f| f.iter().copied().eq("OpenAI.Codex_2p2nqsd0c76g0".encode_utf16()))
}

fn codex_image(image: &Path) -> bool {
    let Some(root) = image.ancestors().nth(3) else { return false };
    root.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("OpenAI.Codex_") && n.ends_with("__2p2nqsd0c76g0"))
        && root.parent().and_then(Path::file_name).is_some_and(|n| n == "WindowsApps")
        && image == root.join(r"app\resources\codex.exe")
}

/// Only the CLI beside the desktop app, launched directly by the packaged Codex
/// executable, qualifies. A script or an unknown peer always needs a manual click.
pub fn identify(pipe: &impl AsRawHandle) -> Option<(String, bool)> {
    let mut pid = 0;
    // SAFETY: the borrowed handle remains open, and pid is a writable u32.
    if unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
        return None;
    }
    let (_client, exe, started) = process(pid)?;
    let sibling = std::env::current_exe().ok()?.with_file_name("suhina-cli.exe");
    if !exe.to_str()?.eq_ignore_ascii_case(sibling.to_str()?) {
        return None;
    }
    let (parent, image, born) = process(parent_id(pid)?)?;
    if born > started {
        return None;
    }
    // Reserve this label for the packaged worker, never for a same-named process elsewhere.
    if image.to_str()?.eq_ignore_ascii_case(sibling.with_file_name("pressure-runtime.exe").to_str()?) {
        return Some(("Pressure Studio worker".into(), false));
    }
    let verified = codex_image(&image) && codex_package(&parent);
    let label = image.file_name()?.to_str()?;
    if label == "Pressure Studio worker" {
        return None;
    }
    Some((label.to_owned(), verified))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn package_image_must_be_exact() {
        let root = Path::new(r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1215.2850.0_x64__2p2nqsd0c76g0");
        assert!(codex_image(&root.join(r"app\resources\codex.exe")));
        assert!(!codex_image(&root.join(r"app\resources\python.exe")));
        assert!(!codex_image(Path::new(r"C:\Temp\codex.exe")));
    }
}
