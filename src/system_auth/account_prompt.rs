use super::system_error;
use crate::account::Result;
use std::{ffi::c_void, ptr};
use windows::{
    Win32::{
        Foundation::{
            ERROR_CANCELLED, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, ERROR_SUCCESS,
            GetLastError, HANDLE, HWND, WIN32_ERROR,
        },
        Security::{
            AllocateLocallyUniqueId,
            Authentication::Identity::{
                GetUserNameExW, LSA_STRING, LsaConnectUntrusted, LsaDeregisterLogonProcess,
                LsaFreeReturnBuffer, LsaLogonUser, LsaLookupAuthenticationPackage,
                LsaNtStatusToWinError, NameSamCompatible, SECURITY_LOGON_TYPE,
            },
            Credentials::{
                CRED_PACK_FLAGS, CREDUI_INFOW, CREDUIWIN_IN_CRED_ONLY,
                CredPackAuthenticationBufferW, CredUIPromptForWindowsCredentialsW,
            },
            EqualSid, GetTokenInformation, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_SOURCE,
            TOKEN_USER, TokenUser,
        },
        System::{
            Com::CoTaskMemFree,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
    core::{HSTRING, Owned, PCWSTR, PSTR, PWSTR, w},
};
use zeroize::Zeroize;

// Keep the credential provider's serialized output opaque and erase it on every exit.
#[derive(Default)]
struct PromptBuffer {
    data: *mut c_void,
    size: u32,
}

impl Drop for PromptBuffer {
    fn drop(&mut self) {
        if !self.data.is_null() {
            unsafe {
                std::slice::from_raw_parts_mut(self.data.cast::<u8>(), self.size as usize)
                    .zeroize();
                CoTaskMemFree(Some(self.data));
            }
        }
    }
}

struct LogonAuthority(HANDLE);

impl LogonAuthority {
    fn connect() -> Result<Self> {
        let mut handle = HANDLE::default();
        unsafe { LsaConnectUntrusted(&mut handle) }
            .ok()
            .map_err(system_error)?;
        Ok(Self(handle))
    }

    fn negotiate_package(&self) -> Result<u32> {
        let mut name = *b"Negotiate\0";
        let package_name = LSA_STRING {
            Length: (name.len() - 1) as u16,
            MaximumLength: name.len() as u16,
            Buffer: PSTR(name.as_mut_ptr()),
        };
        let mut package = 0;
        unsafe { LsaLookupAuthenticationPackage(self.0, &package_name, &mut package) }
            .ok()
            .map_err(system_error)?;
        Ok(package)
    }
}

impl Drop for LogonAuthority {
    fn drop(&mut self) {
        unsafe {
            let _ = LsaDeregisterLogonProcess(self.0);
        }
    }
}

fn current_account_name() -> Result<HSTRING> {
    let mut len = 0;
    unsafe { GetUserNameExW(NameSamCompatible, None, &mut len) };
    if unsafe { GetLastError() } != ERROR_MORE_DATA || len == 0 {
        return Err("无法读取当前 Windows 登录账户，请重试。".into());
    }
    let mut name = vec![0u16; len as usize];
    if !unsafe { GetUserNameExW(NameSamCompatible, Some(PWSTR(name.as_mut_ptr())), &mut len) } {
        return Err("无法读取当前 Windows 登录账户，请重试。".into());
    }
    Ok(HSTRING::from_wide(&name[..len as usize]))
}

// This is an input hint for CredUI. The password is always empty here.
fn account_hint(name: &HSTRING) -> Result<Vec<u8>> {
    let mut len = 0;
    let name = PCWSTR(name.as_ptr());
    let sizing =
        unsafe { CredPackAuthenticationBufferW(CRED_PACK_FLAGS(0), name, w!(""), None, &mut len) };
    if let Err(error) = sizing
        && error.code() != ERROR_INSUFFICIENT_BUFFER.to_hresult()
    {
        return Err(system_error(error));
    }
    let mut bytes = vec![0; len as usize];
    unsafe {
        CredPackAuthenticationBufferW(
            CRED_PACK_FLAGS(0),
            name,
            w!(""),
            Some(bytes.as_mut_ptr()),
            &mut len,
        )
    }
    .map_err(system_error)?;
    bytes.truncate(len as usize);
    Ok(bytes)
}

pub(super) fn verify(hwnd: HWND) -> Result<()> {
    let info = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as u32,
        hwndParent: hwnd,
        pszCaptionText: w!("TwinKey"),
        pszMessageText: w!("请验证当前 Windows 登录账户，以解锁 TwinKey 账户库。"),
        ..Default::default()
    };
    let mut buffer = PromptBuffer::default();
    let hint = account_hint(&current_account_name()?)?;
    let lsa = LogonAuthority::connect()?;
    let mut package = lsa.negotiate_package()?;
    let response = unsafe {
        CredUIPromptForWindowsCredentialsW(
            Some(&info),
            0,
            &mut package,
            Some(hint.as_ptr().cast()),
            hint.len() as u32,
            &mut buffer.data,
            &mut buffer.size,
            None,
            CREDUIWIN_IN_CRED_ONLY,
        )
    };
    match WIN32_ERROR(response) {
        ERROR_SUCCESS if !buffer.data.is_null() && buffer.size != 0 => {}
        ERROR_CANCELLED => return Err("验证已取消，账户库仍已锁定。".into()),
        _ => {
            return Err(format!(
                "Windows 未返回有效的账户凭据（{response}）。请重试。"
            ));
        }
    }
    let token = logon(&lsa, package, &buffer)?;
    drop(buffer);
    let mut current = Owned::<HANDLE>::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut *current) }
        .map_err(system_error)?;
    require_same_user(*current, *token)
}

fn logon(lsa: &LogonAuthority, package: u32, buffer: &PromptBuffer) -> Result<Owned<HANDLE>> {
    let mut name = *b"TwinKey\0";
    let origin = LSA_STRING {
        Buffer: PSTR(name.as_mut_ptr()),
        Length: 7,
        MaximumLength: 8,
    };
    let mut source = TOKEN_SOURCE {
        SourceName: name.map(|b| b as i8),
        ..Default::default()
    };
    unsafe { AllocateLocallyUniqueId(&mut source.SourceIdentifier) }.map_err(system_error)?;
    let mut profile = ptr::null_mut();
    let mut token = Owned::<HANDLE>::default();
    let status = unsafe {
        LsaLogonUser(
            lsa.0,
            &origin,
            SECURITY_LOGON_TYPE::Interactive,
            package,
            buffer.data,
            buffer.size,
            None,
            &source,
            &mut profile,
            &mut 0,
            &mut Default::default(),
            &mut *token,
            &mut Default::default(),
            &mut 0,
        )
    };
    unsafe {
        if !profile.is_null() {
            let _ = LsaFreeReturnBuffer(profile);
        }
    }
    if status.is_err() || token.is_invalid() {
        let error = unsafe { LsaNtStatusToWinError(status) };
        return Err(format!("Windows 账户验证失败（{error}），账户库仍已锁定。"));
    }
    Ok(token)
}

// TokenUser contains a pointer into the same allocation. Keep it aligned and stationary.
#[repr(C)]
struct TokenUserBuffer {
    user: TOKEN_USER,
    sid: [u8; SECURITY_MAX_SID_SIZE as usize],
}

fn token_user(token: HANDLE) -> Result<Box<TokenUserBuffer>> {
    let mut buffer = Box::new(TokenUserBuffer {
        user: TOKEN_USER::default(),
        sid: [0; SECURITY_MAX_SID_SIZE as usize],
    });
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(ptr::from_mut(&mut *buffer).cast()),
            size_of::<TokenUserBuffer>() as u32,
            &mut 0,
        )
    }
    .map_err(system_error)?;
    Ok(buffer)
}

fn require_same_user(current: HANDLE, verified: HANDLE) -> Result<()> {
    let current = token_user(current)?;
    let verified = token_user(verified)?;
    unsafe { EqualSid(current.user.User.Sid, verified.user.User.Sid) }
        .map_err(|_| "请选择当前登录的 Windows 账户，账户库仍已锁定。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_hint_contains_the_logged_in_account_and_an_empty_password() {
        use windows::Win32::Security::Credentials::CredUnPackAuthenticationBufferW;
        let name = current_account_name().unwrap();
        let hint = account_hint(&name).unwrap();
        assert!(
            LogonAuthority::connect()
                .unwrap()
                .negotiate_package()
                .is_ok()
        );
        let mut user = vec![0u16; name.len() + 1];
        let mut domain = user.clone();
        let mut password = [1u16; 2];
        let mut user_len = user.len() as u32;
        let mut domain_len = domain.len() as u32;
        let mut password_len = password.len() as u32;
        unsafe {
            CredUnPackAuthenticationBufferW(
                CRED_PACK_FLAGS(0),
                hint.as_ptr().cast(),
                hint.len() as u32,
                Some(PWSTR(user.as_mut_ptr())),
                &mut user_len,
                Some(PWSTR(domain.as_mut_ptr())),
                Some(&mut domain_len),
                Some(PWSTR(password.as_mut_ptr())),
                &mut password_len,
            )
        }
        .unwrap();
        let read_string = |buffer: &[u16]| {
            String::from_utf16(&buffer[..buffer.iter().position(|&c| c == 0).unwrap()]).unwrap()
        };
        let domain = read_string(&domain);
        let user = read_string(&user);
        let unpacked = if domain.is_empty() {
            user
        } else {
            format!("{domain}\\{user}")
        };
        assert!(!unpacked.is_empty() && unpacked == name.to_string());
        assert_eq!(password[0], 0);
    }

    #[test]
    fn matches_the_current_token_owner_and_rejects_an_invalid_token() {
        let mut token = Owned::<HANDLE>::default();
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut *token) }.unwrap();
        assert!(require_same_user(*token, *token).is_ok());
        assert!(require_same_user(*token, HANDLE::default()).is_err());
    }
}
