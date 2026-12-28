// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! The password of a zip, as the bytes the tool that packed it made of the text.
//!
//! A zip doesn't say how those were made: some tools write UTF-8, others the code page of the
//! Windows they ran on, so a Chinese password that is right was refused (#2867). Plain ASCII is
//! the same in all of them.

/// `password` as the tools write it, UTF-8 first; each form once.
pub(super) fn forms(password: &str) -> Vec<Vec<u8>> {
    let mut forms = vec![password.as_bytes().to_vec()];
    for form in in_system_pages(password).into_iter().flatten() {
        if !forms.contains(&form) {
            forms.push(form);
        }
    }
    forms
}

/// `password` in the code pages of this Windows.
#[cfg(windows)]
fn in_system_pages(password: &str) -> [Option<Vec<u8>>; 2] {
    use windows::Win32::Globalization::{CP_ACP, CP_OEMCP};
    [CP_ACP, CP_OEMCP].map(|page| in_page(password, page).filter(|_| !password.is_ascii()))
}

/// Other systems write UTF-8 only.
#[cfg(not(windows))]
const fn in_system_pages(_: &str) -> [Option<Vec<u8>>; 0] {
    []
}

/// `text` in code page `page`; `None` if a character has no place in it.
#[cfg(windows)]
fn in_page(text: &str, page: u32) -> Option<Vec<u8>> {
    use windows::Win32::Globalization::WideCharToMultiByte;
    use windows::core::{BOOL, PCSTR};
    let wide: Vec<u16> = text.encode_utf16().collect();
    // At most four bytes for a unit, in any code page.
    let mut out = vec![0u8; wide.len() * 4];
    let mut lossy = BOOL(0);
    // SAFETY: a pure conversion between two slices passed with their lengths; the flag pointer is
    // valid for the call.
    let len = unsafe {
        WideCharToMultiByte(
            page,
            0,
            &wide,
            Some(&mut out),
            PCSTR::null(),
            Some(&raw mut lossy),
        )
    };
    out.truncate(usize::try_from(len).ok().filter(|&len| len > 0)?);
    (!lossy.as_bool()).then_some(out)
}
