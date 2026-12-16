//! Optional UAC elevation helpers, UIPI message allowlisting for lower-integrity
//! callers (Explorer, Muelle Settings, taskbar overlays), and de-elevated child
//! execution via Explorer's medium-integrity shell token.

use std::{env, os::windows::ffi::OsStrExt, path::Path};

use windows::{
    Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, HWND, WAIT_TIMEOUT},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::{
            CREATE_NO_WINDOW, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess,
            InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess,
            OpenProcessToken, PROCESS_CREATE_PROCESS, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION,
            STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
        },
        UI::{
            Shell::ShellExecuteW,
            WindowsAndMessaging::{
                AllowSetForegroundWindow, ChangeWindowMessageFilterEx, GetShellWindow,
                GetWindowThreadProcessId, MSGFLT_ALLOW, SW_SHOWNORMAL, WM_COPYDATA, WM_DROPFILES,
            },
        },
    },
    core::{Error, HSTRING, Owned, PCWSTR, PWSTR, Result, w},
};

const WM_COPYGLOBALDATA: u32 = 0x0049;
const PROC_THREAD_ATTRIBUTE_PARENT_PROCESS: usize = 0x0002_0000;

/// Returns `true` when the current process token holds elevated administrator rights.
#[must_use]
pub fn is_current_process_elevated() -> bool {
    // SAFETY: Queries this process's own token; `Owned` closes the handle on return.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let token = Owned::new(token);
        let mut elevation = TOKEN_ELEVATION::default();
        let mut needed = 0u32;
        GetTokenInformation(
            *token,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut needed,
        )
        .is_ok()
            && elevation.TokenIsElevated != 0
    }
}

/// Quotes a single Windows command-line argument following CommandLineToArgvW rules.
#[must_use]
pub fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.bytes().any(|b| matches!(b, b' ' | b'\t' | b'"')) {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 4);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// Relaunches the current executable elevated with `runas` and the given arguments.
pub fn relaunch_elevated(extra_args: &[&str]) -> Result<()> {
    let exe = env::current_exe().map_err(|_| Error::from_thread())?;
    let exe_w = HSTRING::from(exe.as_os_str());
    let joined = extra_args
        .iter()
        .map(|arg| quote_windows_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let params_w = (!joined.is_empty()).then(|| HSTRING::from(joined));
    // SAFETY: Prompting UAC elevation for our own executable path.
    let instance = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(exe_w.as_ptr()),
            params_w
                .as_ref()
                .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
            None,
            SW_SHOWNORMAL,
        )
    };
    if (instance.0 as isize) > 32 {
        Ok(())
    } else {
        Err(Error::from_thread())
    }
}

/// Allows standard Explorer/IPC messages and explicit custom window messages across UIPI
/// so non-elevated Explorer, Settings, and taskbar apps can still reach an elevated Dock.
pub fn allow_uipi_messages(hwnd: HWND, extra_msgs: &[u32]) {
    if hwnd.is_invalid() {
        return;
    }
    let base = [WM_DROPFILES, WM_COPYDATA, WM_COPYGLOBALDATA];
    for &msg in base.iter().chain(extra_msgs.iter()) {
        if msg == 0 {
            continue;
        }
        // SAFETY: Best-effort per-HWND message filter update.
        unsafe {
            let _ = ChangeWindowMessageFilterEx(hwnd, msg, MSGFLT_ALLOW, None);
        }
    }
}

/// Runs `exe` with `args` de-elevated by adopting `GetShellWindow()` (Explorer) as
/// parent process via `PROC_THREAD_ATTRIBUTE_PARENT_PROCESS`. Returns `Ok(Some(code))`
/// on completion or `Ok(None)` when `timeout_ms` expires and the child is terminated.
pub fn run_de_elevated_exe(
    exe: &Path,
    args: &[&str],
    timeout_ms: Option<u32>,
) -> Result<Option<u32>> {
    // SAFETY: Owns the Explorer parent handle, attribute list buffer, and spawned handles.
    unsafe {
        let shell = GetShellWindow();
        if shell.is_invalid() {
            return Err(Error::from_thread());
        }
        let mut shell_pid = 0u32;
        GetWindowThreadProcessId(shell, Some(&mut shell_pid));
        if shell_pid == 0 {
            return Err(Error::from_thread());
        }
        let parent = OpenProcess(PROCESS_CREATE_PROCESS, false, shell_pid)?;
        let parent = Owned::new(parent);

        let mut list_size = 0usize;
        let init_probe = InitializeProcThreadAttributeList(None, 1, None, &mut list_size);
        if init_probe.is_ok() && list_size == 0 {
            return Err(Error::from_thread());
        }
        let last_err = windows::Win32::Foundation::GetLastError();
        if init_probe.is_err() && last_err != ERROR_INSUFFICIENT_BUFFER {
            return Err(Error::from_thread());
        }

        let mut buffer = vec![0u64; list_size.div_ceil(size_of::<u64>()).max(1)];
        let attr_list = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(attr_list), 1, None, &mut list_size)?;

        struct AttrGuard(LPPROC_THREAD_ATTRIBUTE_LIST);
        impl Drop for AttrGuard {
            fn drop(&mut self) {
                unsafe { DeleteProcThreadAttributeList(self.0) };
            }
        }
        let _guard = AttrGuard(attr_list);

        let mut parent_handle = *parent;
        UpdateProcThreadAttribute(
            attr_list,
            0,
            PROC_THREAD_ATTRIBUTE_PARENT_PROCESS,
            Some((&raw mut parent_handle).cast()),
            size_of::<HANDLE>(),
            None,
            None,
        )?;

        let exe_str = exe.to_string_lossy();
        let mut cmd = quote_windows_arg(&exe_str);
        for arg in args {
            cmd.push(' ');
            cmd.push_str(&quote_windows_arg(arg));
        }
        let mut cmd_w: Vec<u16> = std::ffi::OsStr::new(&cmd)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let exe_w = HSTRING::from(exe.as_os_str());

        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.lpAttributeList = attr_list;

        let mut pi = PROCESS_INFORMATION::default();
        let flags = PROCESS_CREATION_FLAGS(EXTENDED_STARTUPINFO_PRESENT.0 | CREATE_NO_WINDOW.0);
        CreateProcessW(
            PCWSTR(exe_w.as_ptr()),
            Some(PWSTR(cmd_w.as_mut_ptr())),
            None,
            None,
            false,
            flags,
            None,
            None,
            &si.StartupInfo,
            &mut pi,
        )?;

        let process = Owned::new(pi.hProcess);
        let _thread = Owned::new(pi.hThread);
        let _ = AllowSetForegroundWindow(pi.dwProcessId);

        let wait_ms = timeout_ms.unwrap_or(windows::Win32::System::Threading::INFINITE);
        if WaitForSingleObject(*process, wait_ms) == WAIT_TIMEOUT {
            let _ = TerminateProcess(*process, 1);
            return Ok(None);
        }
        let mut code = 0u32;
        if GetExitCodeProcess(*process, &raw mut code).is_err() {
            code = 0;
        }
        Ok(Some(code))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_windows_arg_handles_spaces_quotes_and_backslashes() {
        assert_eq!(quote_windows_arg("simple"), "simple");
        assert_eq!(quote_windows_arg("--shell-worker"), "--shell-worker");
        assert_eq!(
            quote_windows_arg(r#"C:\Program Files\Muelle\app.exe"#),
            r#""C:\Program Files\Muelle\app.exe""#
        );
        assert_eq!(
            quote_windows_arg(r#"say "hi" \"there\"\"#),
            r#""say \"hi\" \\\"there\\\"\\""#
        );
        assert_eq!(quote_windows_arg(""), r#""""#);
    }

    #[test]
    fn is_current_process_elevated_returns_without_panicking() {
        let _ = is_current_process_elevated();
    }
}
