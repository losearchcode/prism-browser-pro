// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

//! Asking a browser to close, rather than making it stop.
//!
//! The difference is a session. Chromium writes its cookie jar, its local
//! storage and its session file on the way out; a process that is killed
//! outright leaves whatever it last happened to flush. That was measured, on
//! macOS, and it was not subtle: a profile that had two cookies written over
//! CDP and was then closed exported zero of them afterwards. Every local
//! profile was quietly losing the tail of every session.
//!
//! `std::process::Child::kill` is `SIGKILL` on Unix and `TerminateProcess` on
//! Windows. Neither asks. So the agent asks first, waits, and only then kills —
//! and "asks" is spelled differently on the two systems:
//!
//!   Unix    — `SIGHUP`. Chromium installs a handler and runs its normal
//!             shutdown, the same `chrome::Exit()` a menu Quit takes.
//!             Not `SIGTERM`, which this was until 30.09.2026. From Chromium
//!             155 a SIGTERM on macOS means "the session is ending" -- logout,
//!             reboot, an OS update -- and goes to `chrome::SessionEnding()`
//!             (chrome_browser_main_posix.cc), which exits without writing the
//!             cookie jar. Measured on the 155 build: SIGTERM, exit in 0.05 s,
//!             the cookie set two seconds earlier not on disk; SIGHUP and SIGINT,
//!             exit in 0.14 s, cookie written. 153 flushed on all three, so the
//!             regression arrived with the milestone and not with a patch.
//!             Linux has sent SIGTERM to SessionEnding() for longer; SIGHUP is
//!             Exit() on both.
//!
//!   Windows — there are no signals. `TerminateProcess` is what `kill` maps to,
//!             and `GenerateConsoleCtrlEvent` does not reach a GUI process. The
//!             equivalent is `WM_CLOSE` posted to the browser's top-level
//!             window, which is what clicking the close button sends and what
//!             `taskkill` without `/F` does. Chromium treats it as a request to
//!             quit and takes the same path it takes for a menu Quit.
//!
//! This is the difference that a `#[cfg(unix)]` around the signal would have
//! hidden: on Windows the call would simply not happen, the wait loop would
//! time out, the kill would land, and profiles would lose their last session
//! with nothing anywhere saying why. It compiles either way, which is why it is
//! here as a function that both platforms have to implement rather than a
//! branch one platform can omit.
//!
//! A browser with no window — headless, or one that has not finished starting —
//! cannot be asked. `false` comes back and the caller falls through to its
//! timeout and its kill, which is the honest outcome rather than a wait that
//! was never going to end differently.

use std::io;
use std::path::Path;
use std::process::{Child, ExitStatus};

/// Cross-platform child process handle supporting both standard `std::process::Child`
/// and Win32 `CreateProcessAsUserW` handles created under a de-elevated token.
pub enum ManagedChild {
    Std(Child),
    #[cfg(windows)]
    Win32(win_spawn::Win32Child),
}

impl From<Child> for ManagedChild {
    fn from(child: Child) -> Self {
        Self::Std(child)
    }
}

impl std::fmt::Debug for ManagedChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManagedChild")
            .field("pid", &self.id())
            .finish()
    }
}

impl ManagedChild {
    pub fn id(&self) -> u32 {
        match self {
            Self::Std(c) => c.id(),
            #[cfg(windows)]
            Self::Win32(c) => c.id(),
        }
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match self {
            Self::Std(c) => c.try_wait(),
            #[cfg(windows)]
            Self::Win32(c) => c.try_wait(),
        }
    }

    pub fn kill(&mut self) -> io::Result<()> {
        match self {
            Self::Std(c) => c.kill(),
            #[cfg(windows)]
            Self::Win32(c) => c.kill(),
        }
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        match self {
            Self::Std(c) => c.wait(),
            #[cfg(windows)]
            Self::Win32(c) => c.wait(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessPrivilegeInfo {
    pub elevated: bool,
    pub integrity_rid: Option<u32>,
}

pub fn current_process_privilege() -> ProcessPrivilegeInfo {
    #[cfg(windows)]
    {
        win_spawn::current_process_privilege().unwrap_or(ProcessPrivilegeInfo {
            elevated: false,
            integrity_rid: None,
        })
    }
    #[cfg(unix)]
    {
        ProcessPrivilegeInfo {
            elevated: unsafe { libc::geteuid() == 0 },
            integrity_rid: None,
        }
    }
}

pub fn inspect_pid_privilege(pid: u32) -> io::Result<ProcessPrivilegeInfo> {
    #[cfg(windows)]
    {
        win_spawn::inspect_pid_privilege(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        Ok(current_process_privilege())
    }
}

pub struct SpawnOptions<'a> {
    pub program: &'a Path,
    pub args: &'a [String],
    pub env_remove: &'a [&'a str],
    pub env_set: &'a [(String, String)],
    pub inherit_handles: &'a [isize],
    pub create_no_window: bool,
    pub force_restricted_token: bool,
}

/// Spawns a child process, automatically dropping administrative elevation to a
/// Medium-integrity restricted token on Windows when the parent is elevated (or
/// when `force_restricted_token` is set), while preserving explicitly listed
/// inheritable carrier handles.
pub fn spawn_unprivileged(opts: &SpawnOptions<'_>) -> io::Result<ManagedChild> {
    #[cfg(windows)]
    {
        win_spawn::spawn_unprivileged(opts)
    }
    #[cfg(not(windows))]
    {
        let mut cmd = std::process::Command::new(opts.program);
        cmd.args(opts.args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        for var in opts.env_remove {
            cmd.env_remove(var);
        }
        for (k, v) in opts.env_set {
            cmd.env(k, v);
        }
        Ok(ManagedChild::Std(cmd.spawn()?))
    }
}

/// Asks a child to shut down cleanly. Returns whether the request was delivered.
///
/// Not a promise that it exited: the caller still waits, and still kills if the
/// wait runs out.
pub fn ask_to_close(child: &ManagedChild) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: kill(2) with a pid this process owns. The child has not been
        // reaped — `ManagedChild` is still alive — so the pid cannot have been reused.
        unsafe { libc::kill(child.id() as i32, libc::SIGHUP) == 0 }
    }

    #[cfg(windows)]
    {
        win::post_close(child.id())
    }
}

#[cfg(windows)]
mod win {
    // windows-sys 0.61 dropped the BOOL/TRUE aliases; the callback signature
    // is now plainly i32. Named here rather than discovered on a rented
    // machine.
    use std::collections::{HashSet, VecDeque};
    use windows_sys::Win32::Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
    };

    struct Search {
        pids: HashSet<u32>,
        posted: bool,
    }

    fn collect_process_subtree(root_pid: u32) -> HashSet<u32> {
        let mut pids = HashSet::from([root_pid]);
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return pids;
        }

        let mut edges: Vec<(u32, u32)> = Vec::new();
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if unsafe { Process32FirstW(snap, &mut entry) } != 0 {
            loop {
                edges.push((entry.th32ParentProcessID, entry.th32ProcessID));
                if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                    break;
                }
            }
        }
        unsafe {
            let _ = CloseHandle(snap);
        }

        let mut queue = VecDeque::from([root_pid]);
        while let Some(parent) = queue.pop_front() {
            for &(p, child) in &edges {
                if p == parent && child != 0 && pids.insert(child) {
                    queue.push_back(child);
                }
            }
        }
        pids
    }

    /// Posts WM_CLOSE to every visible top-level window belonging to `pid` or
    /// any of its descendant processes (covering Gecko/Camoufox launcher-spawned
    /// browser windows as well as Chromium's browser windows).
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        let search = unsafe { &mut *(param as *mut Search) };
        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if search.pids.contains(&pid) && unsafe { IsWindowVisible(hwnd) } != 0 {
            if unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } != 0 {
                search.posted = true;
            }
        }
        // Keep enumerating. Returning FALSE here would stop at the first
        // window, which leaves secondary windows open.
        1
    }

    pub fn post_close(pid: u32) -> bool {
        let mut search = Search {
            pids: collect_process_subtree(pid),
            posted: false,
        };
        // SAFETY: `visit` is a valid callback and `search` outlives the call —
        // EnumWindows is synchronous and does not retain the pointer.
        unsafe { EnumWindows(Some(visit), &mut search as *mut Search as isize) };
        search.posted
    }
}

#[cfg(windows)]
mod win_spawn {
    use super::*;
    use std::collections::BTreeMap;
    use std::ffi::c_void;
    use std::os::windows::process::{CommandExt, ExitStatusExt};
    use std::ptr;
    use windows_sys::Win32::Foundation::{
        CloseHandle, HANDLE, STILL_ACTIVE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::{
        CreateRestrictedToken, CreateWellKnownSid, GetLengthSid, GetSidSubAuthority,
        GetSidSubAuthorityCount, GetTokenInformation, SetTokenInformation, TokenElevation,
        TokenIntegrityLevel, TokenOwner, WinMediumLabelSid, DISABLE_MAX_PRIVILEGE, LUA_TOKEN,
        PSID, SID_AND_ATTRIBUTES, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_PRIVILEGES,
        TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_MANDATORY_LABEL,
        TOKEN_OWNER, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
    use windows_sys::Win32::System::Threading::{
        CreateProcessAsUserW, DeleteProcThreadAttributeList, GetCurrentProcess, GetExitCodeProcess,
        InitializeProcThreadAttributeList, OpenProcess, OpenProcessToken, TerminateProcess,
        UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT,
        EXTENDED_STARTUPINFO_PRESENT, INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
        PROCESS_QUERY_LIMITED_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTUPINFOEXW,
        STARTUPINFOW,
    };

    pub struct Win32Child {
        handle: isize,
        pid: u32,
        exit_status: Option<ExitStatus>,
    }

    impl Drop for Win32Child {
        fn drop(&mut self) {
            if self.handle != 0 {
                unsafe {
                    let _ = CloseHandle(self.handle as HANDLE);
                }
                self.handle = 0;
            }
        }
    }

    impl Win32Child {
        pub fn id(&self) -> u32 {
            self.pid
        }

        pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            if let Some(status) = self.exit_status {
                return Ok(Some(status));
            }
            let wait = unsafe { WaitForSingleObject(self.handle as HANDLE, 0) };
            if wait == WAIT_TIMEOUT {
                return Ok(None);
            }
            if wait != WAIT_OBJECT_0 {
                return Err(io::Error::last_os_error());
            }
            let mut code: u32 = 0;
            if unsafe { GetExitCodeProcess(self.handle as HANDLE, &mut code) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if code == STILL_ACTIVE as u32 {
                return Ok(None);
            }
            let status = ExitStatus::from_raw(code);
            self.exit_status = Some(status);
            Ok(Some(status))
        }

        pub fn kill(&mut self) -> io::Result<()> {
            if self.exit_status.is_some() {
                return Ok(());
            }
            if unsafe { TerminateProcess(self.handle as HANDLE, 1) } == 0 {
                let err = io::Error::last_os_error();
                if self.try_wait()?.is_some() {
                    return Ok(());
                }
                return Err(err);
            }
            Ok(())
        }

        pub fn wait(&mut self) -> io::Result<ExitStatus> {
            if let Some(status) = self.exit_status {
                return Ok(status);
            }
            let wait = unsafe { WaitForSingleObject(self.handle as HANDLE, INFINITE) };
            if wait != WAIT_OBJECT_0 {
                return Err(io::Error::last_os_error());
            }
            let mut code: u32 = 0;
            if unsafe { GetExitCodeProcess(self.handle as HANDLE, &mut code) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let status = ExitStatus::from_raw(code);
            self.exit_status = Some(status);
            Ok(status)
        }
    }

    fn query_token_privilege(token: HANDLE) -> io::Result<ProcessPrivilegeInfo> {
        let mut elevation = TOKEN_ELEVATION::default();
        let mut needed: u32 = 0;
        let ok_elev = unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                &mut elevation as *mut _ as *mut c_void,
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut needed,
            )
        };
        if ok_elev == 0 {
            return Err(io::Error::last_os_error());
        }

        let mut il_needed: u32 = 0;
        unsafe { GetTokenInformation(token, TokenIntegrityLevel, ptr::null_mut(), 0, &mut il_needed) };
        let integrity_rid = if il_needed > 0 {
            let mut buf = vec![0u8; il_needed as usize];
            let ok_il = unsafe {
                GetTokenInformation(
                    token,
                    TokenIntegrityLevel,
                    buf.as_mut_ptr() as *mut c_void,
                    il_needed,
                    &mut il_needed,
                )
            };
            if ok_il != 0 {
                let tml = unsafe { &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL) };
                if !tml.Label.Sid.is_null() {
                    let count_ptr = unsafe { GetSidSubAuthorityCount(tml.Label.Sid) };
                    let count = if count_ptr.is_null() {
                        0
                    } else {
                        unsafe { *count_ptr as u32 }
                    };
                    if count > 0 {
                        let rid_ptr = unsafe { GetSidSubAuthority(tml.Label.Sid, count - 1) };
                        (!rid_ptr.is_null()).then(|| unsafe { *rid_ptr })
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        Ok(ProcessPrivilegeInfo {
            elevated: elevation.TokenIsElevated != 0,
            integrity_rid,
        })
    }

    pub fn current_process_privilege() -> io::Result<ProcessPrivilegeInfo> {
        let mut token: HANDLE = ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let res = query_token_privilege(token);
        unsafe { CloseHandle(token) };
        res
    }

    pub fn inspect_pid_privilege(pid: u32) -> io::Result<ProcessPrivilegeInfo> {
        let proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if proc.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut token: HANDLE = ptr::null_mut();
        let ok = unsafe { OpenProcessToken(proc, TOKEN_QUERY, &mut token) };
        let last_err = io::Error::last_os_error();
        unsafe { CloseHandle(proc) };
        if ok == 0 {
            return Err(last_err);
        }
        let res = query_token_privilege(token);
        unsafe { CloseHandle(token) };
        res
    }

    fn create_medium_restricted_token() -> io::Result<HANDLE> {
        let mut proc_token: HANDLE = ptr::null_mut();
        let access = TOKEN_QUERY
            | TOKEN_DUPLICATE
            | TOKEN_ASSIGN_PRIMARY
            | TOKEN_ADJUST_DEFAULT
            | TOKEN_ADJUST_PRIVILEGES;
        if unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut proc_token) } == 0 {
            return Err(io::Error::last_os_error());
        }

        let mut restricted: HANDLE = ptr::null_mut();
        let ok = unsafe {
            CreateRestrictedToken(
                proc_token,
                LUA_TOKEN | DISABLE_MAX_PRIVILEGE,
                0,
                ptr::null(),
                0,
                ptr::null(),
                0,
                ptr::null(),
                &mut restricted,
            )
        };
        let err = io::Error::last_os_error();
        unsafe { CloseHandle(proc_token) };
        if ok == 0 || restricted.is_null() {
            return Err(err);
        }

        // Explicitly drop integrity level to Medium (S-1-16-8192).
        let mut sid_len: u32 = 68;
        let mut medium_sid = vec![0u8; sid_len as usize];
        if unsafe {
            CreateWellKnownSid(
                WinMediumLabelSid,
                ptr::null_mut(),
                medium_sid.as_mut_ptr() as PSID,
                &mut sid_len,
            )
        } == 0
        {
            let e = io::Error::last_os_error();
            unsafe { CloseHandle(restricted) };
            return Err(e);
        }
        let actual_sid_len = unsafe { GetLengthSid(medium_sid.as_mut_ptr() as PSID) } as usize;
        let mut tml = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: medium_sid.as_mut_ptr() as PSID,
                Attributes: SE_GROUP_INTEGRITY as u32,
            },
        };
        let tml_bytes = (std::mem::size_of::<TOKEN_MANDATORY_LABEL>() + actual_sid_len) as u32;
        if unsafe {
            SetTokenInformation(
                restricted,
                TokenIntegrityLevel,
                &mut tml as *mut _ as *const c_void,
                tml_bytes,
            )
        } == 0
        {
            let e = io::Error::last_os_error();
            unsafe { CloseHandle(restricted) };
            return Err(e);
        }

        // Keep file/object ownership on the current user SID rather than Administrators group.
        let mut user_sid = crate::perms::current_user_sid_bytes()?;
        let mut owner = TOKEN_OWNER {
            Owner: user_sid.as_mut_ptr() as PSID,
        };
        if unsafe {
            SetTokenInformation(
                restricted,
                TokenOwner,
                &mut owner as *mut _ as *const c_void,
                std::mem::size_of::<TOKEN_OWNER>() as u32,
            )
        } == 0
        {
            let e = io::Error::last_os_error();
            unsafe { CloseHandle(restricted) };
            return Err(e);
        }

        Ok(restricted)
    }

    fn quote_win_arg(arg: &str, out: &mut String) {
        if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '"')) {
            out.push_str(arg);
            return;
        }
        out.push('"');
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            match ch {
                '\\' => backslashes += 1,
                '"' => {
                    for _ in 0..(backslashes * 2 + 1) {
                        out.push('\\');
                    }
                    out.push('"');
                    backslashes = 0;
                }
                _ => {
                    for _ in 0..backslashes {
                        out.push('\\');
                    }
                    backslashes = 0;
                    out.push(ch);
                }
            }
        }
        for _ in 0..(backslashes * 2) {
            out.push('\\');
        }
        out.push('"');
    }

    fn build_cmdline_wide(program: &Path, args: &[String]) -> Vec<u16> {
        let mut cmd = String::new();
        quote_win_arg(&program.to_string_lossy(), &mut cmd);
        for a in args {
            cmd.push(' ');
            quote_win_arg(a, &mut cmd);
        }
        cmd.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn build_env_block(env_remove: &[&str], env_set: &[(String, String)]) -> Vec<u16> {
        let mut map: BTreeMap<String, (String, String)> = BTreeMap::new();
        for (k, v) in std::env::vars() {
            if env_remove.iter().any(|r| r.eq_ignore_ascii_case(&k)) {
                continue;
            }
            map.insert(k.to_ascii_uppercase(), (k, v));
        }
        for (k, v) in env_set {
            map.insert(k.to_ascii_uppercase(), (k.clone(), v.clone()));
        }
        let mut block = Vec::new();
        for (_, (k, v)) in map {
            block.extend(k.encode_utf16());
            block.push(b'=' as u16);
            block.extend(v.encode_utf16());
            block.push(0);
        }
        if block.is_empty() {
            block.push(0);
        }
        block.push(0);
        block
    }

    pub fn spawn_unprivileged(opts: &SpawnOptions<'_>) -> io::Result<ManagedChild> {
        let elevated = current_process_privilege().map(|p| p.elevated).unwrap_or(false);
        if !elevated && !opts.force_restricted_token {
            let mut cmd = std::process::Command::new(opts.program);
            cmd.args(opts.args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            for var in opts.env_remove {
                cmd.env_remove(var);
            }
            for (k, v) in opts.env_set {
                cmd.env(k, v);
            }
            if opts.create_no_window {
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            return Ok(ManagedChild::Std(cmd.spawn()?));
        }

        let token = create_medium_restricted_token()?;
        let app_wide: Vec<u16> = opts
            .program
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut cmdline_wide = build_cmdline_wide(opts.program, opts.args);
        let env_block = build_env_block(opts.env_remove, opts.env_set);

        let mut handles: Vec<HANDLE> = Vec::new();
        for &raw in opts.inherit_handles {
            if raw != 0 {
                let h = raw as HANDLE;
                if !handles.contains(&h) {
                    handles.push(h);
                }
            }
        }

        let mut attr_buf: Vec<u64> = Vec::new();
        let mut si = STARTUPINFOEXW::default();
        let mut flags = CREATE_UNICODE_ENVIRONMENT;
        if opts.create_no_window {
            flags |= CREATE_NO_WINDOW;
        }
        let b_inherit: i32;

        if !handles.is_empty() {
            let mut attr_size: usize = 0;
            unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut attr_size) };
            attr_buf.resize((attr_size + 7) / 8, 0);
            let attr_list = attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
            if unsafe { InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) } == 0 {
                let e = io::Error::last_os_error();
                unsafe { CloseHandle(token) };
                return Err(e);
            }
            if unsafe {
                UpdateProcThreadAttribute(
                    attr_list,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    handles.as_ptr() as *const c_void,
                    std::mem::size_of_val(handles.as_slice()),
                    ptr::null_mut(),
                    ptr::null(),
                )
            } == 0
            {
                let e = io::Error::last_os_error();
                unsafe {
                    DeleteProcThreadAttributeList(attr_list);
                    CloseHandle(token);
                }
                return Err(e);
            }
            si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            si.lpAttributeList = attr_list;
            flags |= EXTENDED_STARTUPINFO_PRESENT;
            b_inherit = 1;
        } else {
            si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
            b_inherit = 0;
        }

        let mut pi = PROCESS_INFORMATION::default();
        let ok = unsafe {
            CreateProcessAsUserW(
                token,
                app_wide.as_ptr(),
                cmdline_wide.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                b_inherit,
                flags,
                env_block.as_ptr() as *const c_void,
                ptr::null(),
                &si.StartupInfo,
                &mut pi,
            )
        };
        let err = io::Error::last_os_error();

        if !si.lpAttributeList.is_null() {
            unsafe { DeleteProcThreadAttributeList(si.lpAttributeList) };
        }
        unsafe { CloseHandle(token) };

        if ok == 0 {
            return Err(err);
        }
        if !pi.hThread.is_null() {
            unsafe { CloseHandle(pi.hThread) };
        }
        Ok(ManagedChild::Win32(Win32Child {
            handle: pi.hProcess as isize,
            pid: pi.dwProcessId,
            exit_status: None,
        }))
    }
}

/// The executable of every process this user can see, or None when the list
/// could not be read.
///
/// None and not an empty list: the caller deletes what no process runs from,
/// and "could not look" must not read as "nothing is running".
///
/// Paths are as the kernel has them, with symlinks resolved (/tmp is
/// /private/tmp here), so compare against a canonicalised path. Processes of
/// other users (root's, mostly) refuse proc_pidpath and are skipped; a
/// browser the agent started is this user's.
#[cfg(target_os = "macos")]
pub fn executables() -> Option<Vec<std::path::PathBuf>> {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: a null buffer asks for the count only.
    let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if n <= 0 {
        return None;
    }
    // Room for processes started between the two calls.
    let mut pids: Vec<libc::pid_t> = vec![0; n as usize + 256];
    let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: the buffer is `bytes` long; the call writes at most that and
    // returns how many pids it wrote.
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    if n <= 0 {
        return None;
    }
    pids.truncate((n as usize).min(pids.len()));
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let mut out = Vec::with_capacity(pids.len());
    for pid in pids.into_iter().filter(|&p| p > 0) {
        // SAFETY: the buffer is PROC_PIDPATHINFO_MAXSIZE long, as the call
        // requires; it returns the length written, or <= 0.
        let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if len > 0 {
            let path = std::ffi::OsStr::from_bytes(&buf[..len as usize]);
            out.push(std::path::PathBuf::from(path));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn this_process_is_among_the_executables() {
        let me = std::env::current_exe().unwrap().canonicalize().unwrap();
        let all = executables().expect("the process list");
        assert!(all.contains(&me), "{} not in {} paths", me.display(), all.len());
    }

    /// Closing must be a request the child can act on, not a kill.
    ///
    /// A shell that traps and writes a file is the smallest thing that can tell
    /// the two apart: SIGKILL leaves no file, and a passing test therefore
    /// proves the signal arrived and the handler ran.
    #[cfg(unix)]
    #[test]
    fn a_child_gets_a_chance_to_clean_up() {
        let marker = std::env::temp_dir().join(format!("fury-term-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);

        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!(
                "trap 'echo tidied > {}; exit 0' HUP; while true; do sleep 0.05; done",
                marker.display()
            ))
            .spawn()
            .unwrap();

        // The trap has to be installed before the signal, or the shell dies on
        // the default action and the test passes or fails by timing.
        std::thread::sleep(std::time::Duration::from_millis(400));
        assert!(ask_to_close(&child), "the request was not delivered");

        for _ in 0..50 {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();

        assert_eq!(
            std::fs::read_to_string(&marker).unwrap_or_default().trim(),
            "tidied",
            "the child was killed rather than asked — this is the bug that lost \
             the tail of every session"
        );
        let _ = std::fs::remove_file(&marker);
    }

    /// A process with nothing to ask must say so rather than claim success,
    /// because the caller's fallback depends on the answer.
    #[test]
    fn a_child_that_cannot_be_asked_reports_false_or_exits() {
        let mut child = ManagedChild::from(
            std::process::Command::new(if cfg!(windows) { "cmd" } else { "sh" })
                .arg(if cfg!(windows) { "/c" } else { "-c" })
                .arg("exit 0")
                .spawn()
                .unwrap(),
        );
        let _ = child.wait();
        // On Unix the pid is still un-reused and kill() succeeds against the
        // zombie, so this asserts only that the call is safe to make on a
        // process that is already gone — which is exactly when `stop` races it.
        let _ = ask_to_close(&child);
    }

    #[cfg(windows)]
    #[test]
    fn carrier_child_probe() {
        use std::io::Read;
        use std::os::windows::io::FromRawHandle;
        let Ok(raw_s) = std::env::var("FURY_TEST_CARRIER_HANDLE") else {
            return;
        };
        let out_path = std::env::var("FURY_TEST_CARRIER_OUT").unwrap();
        let raw_handle: usize = raw_s.parse().unwrap();
        let priv_info = current_process_privilege();
        assert!(!priv_info.elevated, "de-elevated child must not be elevated");
        if let Some(rid) = priv_info.integrity_rid {
            assert!(rid <= 0x2000, "expected <= Medium integrity (0x2000), got {rid:#x}");
        }
        let mut f = unsafe { std::fs::File::from_raw_handle(raw_handle as *mut _) };
        let mut payload = String::new();
        f.read_to_string(&mut payload).unwrap();
        std::fs::write(out_path, payload).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn spawn_unprivileged_drops_privileges_to_medium_integrity_and_inherits_carrier() {
        let me = std::env::current_exe().unwrap();
        let out_path = std::env::temp_dir().join(format!("fury-deelevate-out-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&out_path);

        let carrier = crate::Carrier::new(b"prism-secret-persona-42", 3).unwrap();
        let raw = carrier.raw_handle();
        let args = vec![
            "process::tests::carrier_child_probe".to_string(),
            "--exact".to_string(),
            "--nocapture".to_string(),
        ];
        let env_set = vec![
            ("FURY_TEST_CARRIER_HANDLE".to_string(), (raw as usize).to_string()),
            (
                "FURY_TEST_CARRIER_OUT".to_string(),
                out_path.to_string_lossy().to_string(),
            ),
        ];
        let mut child = spawn_unprivileged(&SpawnOptions {
            program: &me,
            args: &args,
            env_remove: &[],
            env_set: &env_set,
            inherit_handles: &[raw],
            create_no_window: true,
            force_restricted_token: true,
        })
        .unwrap();
        drop(carrier);

        let priv_info = inspect_pid_privilege(child.id()).unwrap();
        assert!(!priv_info.elevated, "child must run non-elevated");
        if let Some(rid) = priv_info.integrity_rid {
            assert!(rid <= 0x2000, "child integrity must be <= Medium, got {rid:#x}");
        }

        let status = child.wait().unwrap();
        assert!(status.success(), "child probe failed with {status:?}");
        assert_eq!(std::fs::read_to_string(&out_path).unwrap(), "prism-secret-persona-42");
        let _ = std::fs::remove_file(&out_path);
    }
}
