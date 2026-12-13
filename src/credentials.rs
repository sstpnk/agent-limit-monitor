use std::ffi::c_void;

use crate::diagnose;

const CRED_TYPE_GENERIC: u32 = 1;

#[repr(C)]
struct CredentialW {
    flags: u32,
    type_: u32,
    target_name: *mut u16,
    comment: *mut u16,
    last_written: u64,
    credential_blob_size: u32,
    credential_blob: *mut u8,
    persist: u32,
    attribute_count: u32,
    attributes: *mut c_void,
    target_alias: *mut u16,
    user_name: *mut u16,
}

#[link(name = "Advapi32")]
extern "system" {
    fn CredReadW(
        target_name: *const u16,
        type_: u32,
        reserved_flags: u32,
        credential: *mut *mut CredentialW,
    ) -> i32;
    fn CredFree(buffer: *mut c_void);
    fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
    fn CredDeleteW(target_name: *const u16, type_: u32, flags: u32) -> i32;
}

pub fn write_generic(target: &str, secret: &str) -> Result<(), String> {
    let mut target = wide(target);
    let mut secret = secret.as_bytes().to_vec();
    let credential = CredentialW {
        flags: 0,
        type_: CRED_TYPE_GENERIC,
        target_name: target.as_mut_ptr(),
        comment: std::ptr::null_mut(),
        last_written: 0,
        credential_blob_size: secret.len() as u32,
        credential_blob: secret.as_mut_ptr(),
        persist: 2,
        attribute_count: 0,
        attributes: std::ptr::null_mut(),
        target_alias: std::ptr::null_mut(),
        user_name: std::ptr::null_mut(),
    };
    let ok = unsafe { CredWriteW(&credential, 0) };
    secret.fill(0);
    if ok == 0 {
        Err(std::io::Error::last_os_error().to_string())
    } else {
        Ok(())
    }
}

pub fn delete_generic(target: &str) -> Result<(), String> {
    let target = wide(target);
    if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(1168) {
            return Err(error.to_string());
        }
    }
    Ok(())
}

pub fn read_generic(target: &str) -> Option<String> {
    let target_wide = wide(target);
    let mut credential: *mut CredentialW = std::ptr::null_mut();
    let ok = unsafe { CredReadW(target_wide.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) };
    if ok == 0 || credential.is_null() {
        diagnose::log(format!(
            "unable to read Windows generic credential target {target}"
        ));
        return None;
    }

    let secret = unsafe { credential_secret(&*credential) };
    unsafe { CredFree(credential as *mut c_void) };
    secret
}

unsafe fn credential_secret(credential: &CredentialW) -> Option<String> {
    if credential.credential_blob_size == 0 || credential.credential_blob.is_null() {
        return None;
    }
    decode_secret(std::slice::from_raw_parts(
        credential.credential_blob,
        credential.credential_blob_size as usize,
    ))
}

fn decode_secret(bytes: &[u8]) -> Option<String> {
    if bytes.len() >= 2
        && bytes.len().is_multiple_of(2)
        && bytes.iter().skip(1).step_by(2).all(|byte| *byte == 0)
    {
        let units = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        return String::from_utf16(&units).ok();
    }
    String::from_utf8(bytes.to_vec()).ok()
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_key_round_trips_through_windows_credential_manager() {
        let target = format!("AgentLimitMonitor/Test/{}", std::process::id());
        write_generic(&target, "test-only-not-an-api-key").unwrap();
        let restored = read_generic(&target);
        delete_generic(&target).unwrap();
        assert_eq!(restored.as_deref(), Some("test-only-not-an-api-key"));
        assert_eq!(read_generic(&target), None);
    }
}
