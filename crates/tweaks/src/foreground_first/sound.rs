//! Which programs play or record sound right now: a picture that waits a moment goes unnoticed, a
//! song or a call that does not.

use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, MMDeviceEnumerator, eAll,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoIncrementMTAUsage};
use windows::core::Interface;

/// Process ids with a running stream on any device, microphones included. Empty when Windows
/// has no answer.
pub fn programs() -> Vec<u32> {
    read()
        .inspect_err(|error| log::debug!("foreground first: sound: {error}"))
        .unwrap_or_default()
}

fn read() -> windows::core::Result<Vec<u32>> {
    static COM: std::sync::Once = std::sync::Once::new();
    // SAFETY: keeps COM up for this process from here on, whichever threads come and go.
    COM.call_once(|| drop(unsafe { CoIncrementMTAUsage() }));
    let mut out = Vec::new();
    // SAFETY: COM is up; only reads session states, no stream is opened.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = devices.EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE)?;
        for at in 0..devices.GetCount()? {
            let Ok(manager) =
                devices.Item(at).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
            else {
                continue;
            };
            let sessions = manager.GetSessionEnumerator()?;
            for at in 0..sessions.GetCount()? {
                let Ok(session) = sessions.GetSession(at) else {
                    continue;
                };
                if session.GetState()? == AudioSessionStateActive
                    && let Ok(pid) = session
                        .cast::<IAudioSessionControl2>()
                        .and_then(|session| session.GetProcessId())
                    && pid != 0
                {
                    out.push(pid);
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn asking_for_sound_never_fails_loudly() {
        // A PC without a sound card answers with an empty list.
        for pid in super::programs() {
            assert_ne!(pid, 0);
        }
    }
}
