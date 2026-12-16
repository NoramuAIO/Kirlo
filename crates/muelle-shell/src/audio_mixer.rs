//! Windows Core Audio per-application session enumeration and volume/mute control
//! (`IAudioSessionManager2` / `ISimpleAudioVolume`) for the Control Center Volume Mixer.

use std::collections::BTreeMap;

use windows::{
    Win32::{
        Foundation::{CloseHandle, RPC_E_CHANGED_MODE, S_OK},
        Media::Audio::{
            AudioSessionStateActive, AudioSessionStateExpired, IAudioSessionControl2,
            IAudioSessionEnumerator, IAudioSessionManager2, IMMDeviceEnumerator,
            ISimpleAudioVolume, MMDeviceEnumerator, eConsole, eRender,
        },
        System::{
            Com::{
                CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
                CoInitializeEx, CoTaskMemFree, CoUninitialize,
            },
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
    },
    core::{BOOL, Interface, PWSTR},
};

/// Canonical session identifier for Windows System Sounds.
pub const SYSTEM_SOUNDS_ID: &str = "system";

/// One application (or System Sounds) playing/registered on the default playback device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioAppSession {
    pub id: String,
    pub name: String,
    pub exe_path: Option<String>,
    pub is_system_sounds: bool,
    pub volume_percent: u8,
    pub muted: bool,
}

#[derive(Clone, Debug)]
struct RawSession {
    id: String,
    name: String,
    exe_path: Option<String>,
    is_system_sounds: bool,
    volume_percent: u8,
    muted: bool,
    active: bool,
}

fn session_key(is_system_sounds: bool, exe_path: Option<&str>, pid: u32) -> String {
    if is_system_sounds {
        SYSTEM_SOUNDS_ID.to_owned()
    } else if let Some(path) = exe_path.filter(|p| !p.trim().is_empty()) {
        path.to_ascii_lowercase()
    } else {
        format!("pid:{pid}")
    }
}

fn aggregate_sessions(raw: Vec<RawSession>) -> Vec<AudioAppSession> {
    let mut grouped: BTreeMap<String, (AudioAppSession, bool)> = BTreeMap::new();
    for item in raw {
        match grouped.get_mut(&item.id) {
            Some((existing, existing_active)) => {
                // Prefer active stream readings when multi-process apps (e.g. Chrome/Spotify) expose
                // both an idle process handle and an actively playing audio stream.
                if (item.active && !*existing_active)
                    || (item.active == *existing_active
                        && item.volume_percent > existing.volume_percent)
                {
                    existing.volume_percent = item.volume_percent;
                    existing.muted = item.muted;
                    *existing_active = item.active;
                }
                if existing.exe_path.is_none() && item.exe_path.is_some() {
                    existing.exe_path = item.exe_path;
                }
            }
            None => {
                let id = item.id.clone();
                grouped.insert(
                    id,
                    (
                        AudioAppSession {
                            id: item.id,
                            name: item.name,
                            exe_path: item.exe_path,
                            is_system_sounds: item.is_system_sounds,
                            volume_percent: item.volume_percent,
                            muted: item.muted,
                        },
                        item.active,
                    ),
                );
            }
        }
    }
    let mut list: Vec<AudioAppSession> = grouped.into_values().map(|(s, _)| s).collect();
    list.sort_by(|a, b| {
        b.is_system_sounds
            .cmp(&a.is_system_sounds)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    list
}

fn process_image_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Queries only limited image path metadata for a live PID and closes handle immediately.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        (!path.trim().is_empty()).then_some(path)
    }
}

fn with_default_session_enumerator<T>(
    f: impl FnOnce(&IAudioSessionEnumerator) -> T,
    default: T,
) -> T {
    // SAFETY: Standard STA COM initialization balanced only on `hr.is_ok()`.
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let uninit = hr.is_ok();
    if hr.is_err() && hr != RPC_E_CHANGED_MODE {
        return default;
    }
    let result = unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .ok()
            .and_then(|enumerator| enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok())
            .and_then(|device| {
                device
                    .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
                    .ok()
            })
            .and_then(|mgr| mgr.GetSessionEnumerator().ok())
            .map(|seq| f(&seq))
            .unwrap_or(default)
    };
    if uninit {
        // SAFETY: Matches `hr.is_ok()` from `CoInitializeEx` above.
        unsafe { CoUninitialize() };
    }
    result
}

/// Enumerates non-expired per-application playback sessions on the default audio endpoint.
#[must_use]
pub fn list_audio_sessions() -> Vec<AudioAppSession> {
    with_default_session_enumerator(
        |seq| {
            let mut raw = Vec::new();
            // SAFETY: Enumerates Core Audio sessions owned by COM for this scope.
            unsafe {
                let count = seq.GetCount().unwrap_or(0);
                for idx in 0..count {
                    let Ok(ctrl) = seq.GetSession(idx) else {
                        continue;
                    };
                    if matches!(ctrl.GetState(), Ok(state) if state == AudioSessionStateExpired) {
                        continue;
                    }
                    let active =
                        matches!(ctrl.GetState(), Ok(state) if state == AudioSessionStateActive);
                    let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                        continue;
                    };
                    let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() else {
                        continue;
                    };
                    let is_system_sounds = ctrl2.IsSystemSoundsSession() == S_OK;
                    let pid = ctrl2.GetProcessId().unwrap_or(0);
                    let exe_path = if is_system_sounds {
                        None
                    } else {
                        process_image_path(pid)
                    };
                    let display_raw = ctrl.GetDisplayName().ok().and_then(|pw| {
                        let s = pw.to_string().ok();
                        CoTaskMemFree(Some(pw.0.cast()));
                        s
                    });
                    let id = session_key(is_system_sounds, exe_path.as_deref(), pid);
                    let name = if is_system_sounds {
                        "System Sounds".to_owned()
                    } else if let Some(path) = exe_path.as_deref() {
                        crate::names::display_name(path)
                    } else if let Some(disp) =
                        display_raw.filter(|d| !d.trim().is_empty() && !d.starts_with('@'))
                    {
                        disp
                    } else {
                        format!("App ({pid})")
                    };
                    let level = vol.GetMasterVolume().unwrap_or(1.0).clamp(0.0, 1.0);
                    let muted = vol.GetMute().unwrap_or(BOOL(0)).as_bool();
                    raw.push(RawSession {
                        id,
                        name,
                        exe_path,
                        is_system_sounds,
                        volume_percent: (level * 100.0).round() as u8,
                        muted,
                        active,
                    });
                }
            }
            aggregate_sessions(raw)
        },
        Vec::new(),
    )
}

fn with_matching_session_volumes(
    session_id: &str,
    mut apply: impl FnMut(&ISimpleAudioVolume) -> bool,
) -> bool {
    with_default_session_enumerator(
        |seq| {
            let mut applied = false;
            // SAFETY: Enumerates Core Audio sessions and mutates matched `ISimpleAudioVolume` handles.
            unsafe {
                let count = seq.GetCount().unwrap_or(0);
                for idx in 0..count {
                    let Ok(ctrl) = seq.GetSession(idx) else {
                        continue;
                    };
                    if matches!(ctrl.GetState(), Ok(state) if state == AudioSessionStateExpired) {
                        continue;
                    }
                    let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                        continue;
                    };
                    let is_sys = ctrl2.IsSystemSoundsSession() == S_OK;
                    let pid = ctrl2.GetProcessId().unwrap_or(0);
                    let exe = if is_sys {
                        None
                    } else {
                        process_image_path(pid)
                    };
                    if session_key(is_sys, exe.as_deref(), pid) == session_id
                        && let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>()
                        && apply(&vol)
                    {
                        applied = true;
                    }
                }
            }
            applied
        },
        false,
    )
}

/// Sets the master volume (`0..=100`) on every active/inactive session matching `session_id`.
pub fn set_audio_session_volume(session_id: &str, volume_percent: u8) -> bool {
    let target = (f32::from(volume_percent.min(100)) / 100.0).clamp(0.0, 1.0);
    with_matching_session_volumes(session_id, |vol| unsafe {
        vol.SetMasterVolume(target, std::ptr::null()).is_ok()
    })
}

/// Sets mute state on every non-expired Core Audio session matching `session_id`.
pub fn set_audio_session_mute(session_id: &str, muted: bool) -> bool {
    with_matching_session_volumes(session_id, |vol| unsafe {
        vol.SetMute(muted, std::ptr::null()).is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_multiprocess_apps_and_orders_system_sounds_first() {
        let sessions = aggregate_sessions(vec![
            RawSession {
                id: r"c:\program files\spotify\spotify.exe".into(),
                name: "Spotify".into(),
                exe_path: Some(r"C:\Program Files\Spotify\Spotify.exe".into()),
                is_system_sounds: false,
                volume_percent: 25,
                muted: false,
                active: false,
            },
            RawSession {
                id: r"c:\program files\spotify\spotify.exe".into(),
                name: "Spotify".into(),
                exe_path: Some(r"C:\Program Files\Spotify\Spotify.exe".into()),
                is_system_sounds: false,
                volume_percent: 68,
                muted: false,
                active: true,
            },
            RawSession {
                id: SYSTEM_SOUNDS_ID.into(),
                name: "System Sounds".into(),
                exe_path: None,
                is_system_sounds: true,
                volume_percent: 40,
                muted: true,
                active: false,
            },
            RawSession {
                id: r"c:\program files\brave\brave.exe".into(),
                name: "Brave".into(),
                exe_path: Some(r"C:\Program Files\Brave\brave.exe".into()),
                is_system_sounds: false,
                volume_percent: 90,
                muted: false,
                active: true,
            },
        ]);

        assert_eq!(sessions.len(), 3);
        assert_eq!(sessions[0].id, SYSTEM_SOUNDS_ID);
        assert!(sessions[0].is_system_sounds);
        assert_eq!(sessions[1].name, "Brave");
        assert_eq!(sessions[2].name, "Spotify");
        assert_eq!(sessions[2].volume_percent, 68);
    }

    #[test]
    fn session_key_normalizes_exe_case_and_system_sounds() {
        assert_eq!(session_key(true, None, 0), SYSTEM_SOUNDS_ID);
        assert_eq!(
            session_key(false, Some(r"C:\Games\App.EXE"), 12),
            r"c:\games\app.exe"
        );
        assert_eq!(session_key(false, None, 4412), "pid:4412");
    }
}
