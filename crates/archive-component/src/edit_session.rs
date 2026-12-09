//! Whether the Windows logon that opened an archive copy can still have an editor running.
use std::collections::HashSet;
use std::sync::OnceLock;
use windows::Win32::Foundation::{HANDLE, LUID};
use windows::Win32::Security::Authentication::Identity::{
    LsaEnumerateLogonSessions, LsaFreeReturnBuffer,
};
use windows::Win32::Security::{
    GetTokenInformation, TOKEN_QUERY, TOKEN_STATISTICS, TokenStatistics,
};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::Owned;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Logon {
    machine: String,
    id: u64,
}

fn machine() -> Option<String> {
    use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::w;
    let mut data = [0u16; 128];
    let mut bytes = size_of_val(&data) as u32;
    // SAFETY: the fixed UTF-16 buffer and its byte capacity are valid for the call.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Cryptography"),
            w!("MachineGuid"),
            RRF_RT_REG_SZ,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&raw mut bytes),
        )
    }
    .ok()
    .ok()?;
    let end = data.iter().position(|&c| c == 0)?;
    (end > 0).then(|| String::from_utf16_lossy(&data[..end]))
}

fn id(value: LUID) -> u64 {
    u64::from(value.LowPart) | (u64::from(value.HighPart.cast_unsigned()) << 32)
}

pub(crate) fn current_logon() -> Option<Logon> {
    static CURRENT: OnceLock<Option<Logon>> = OnceLock::new();
    CURRENT
        .get_or_init(|| {
            let mut token = HANDLE::default();
            // SAFETY: this returns a pseudo-handle for the calling process.
            let process = unsafe { GetCurrentProcess() };
            // SAFETY: the pseudo-handle names this process and the out pointer is valid.
            unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) }.ok()?;
            // SAFETY: the token was just returned by OpenProcessToken.
            let token = unsafe { Owned::new(token) };
            let mut stats = TOKEN_STATISTICS::default();
            let mut length = 0;
            // SAFETY: stats is a correctly sized, aligned output for this information class.
            unsafe {
                GetTokenInformation(
                    *token,
                    TokenStatistics,
                    Some((&raw mut stats).cast()),
                    size_of::<TOKEN_STATISTICS>() as u32,
                    &raw mut length,
                )
            }
            .ok()?;
            Some(Logon {
                machine: machine()?,
                id: id(stats.AuthenticationId),
            })
        })
        .clone()
}

pub(crate) struct ActiveLogons {
    machine: String,
    ids: HashSet<u64>,
}

impl ActiveLogons {
    pub(crate) fn read() -> Option<Self> {
        let machine = machine()?;
        let mut count = 0;
        let mut list = std::ptr::null_mut();
        // SAFETY: both outputs are valid, and LSA owns the allocation until freed below.
        unsafe { LsaEnumerateLogonSessions(&raw mut count, &raw mut list) }
            .ok()
            .ok()?;
        if list.is_null() {
            return None;
        }
        // SAFETY: a successful enumeration returned count LUIDs.
        let ids = unsafe { std::slice::from_raw_parts(list, count as usize) }
            .iter()
            .copied()
            .map(id)
            .collect::<HashSet<_>>();
        // SAFETY: list is the original LSA allocation, released exactly once.
        let _ = unsafe { LsaFreeReturnBuffer(list.cast()) };
        // When Windows restricts the enumeration, an empty/partial answer must not authorize deletion.
        let current = current_logon()?;
        if !ids.contains(&current.id) {
            return None;
        }
        Some(Self { machine, ids })
    }

    pub(crate) fn ended(&self, origin: &Logon) -> bool {
        self.machine == origin.machine && !self.ids.contains(&origin.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_live_or_foreign_logon_is_never_considered_closed() {
        let active = ActiveLogons {
            machine: "this".into(),
            ids: HashSet::from([1, 2]),
        };
        for (machine, id, ended) in [("this", 1, false), ("remote", 4, false), ("this", 4, true)] {
            assert_eq!(
                active.ended(&Logon {
                    machine: machine.into(),
                    id
                }),
                ended
            );
        }
    }
}
