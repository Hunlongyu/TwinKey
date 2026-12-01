use crate::{account::Result, vault};
use ring::digest;
use windows::{
    Security::{
        Credentials::{
            KeyCredentialCreationOption, KeyCredentialManager as Manager,
            KeyCredentialStatus as Status,
            UI::{UserConsentVerificationResult as Verification, UserConsentVerifier},
        },
        Cryptography::CryptographicBuffer,
    },
    Win32::{
        Foundation::{HLOCAL, HWND, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
        System::WinRT::{
            IUserConsentVerifierInterop, RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
        },
        UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId, IsWindowVisible},
    },
    core::{Array, HSTRING, PCWSTR, factory},
};
use windows_future::IAsyncOperation;
use zeroize::{Zeroize, Zeroizing};

mod account_prompt;

pub type Challenge = [u8; 32];

pub enum Binding {
    WindowsUser,
    Hello {
        challenge: Challenge,
        entropy: Zeroizing<[u8; 32]>,
    },
}

impl Binding {
    pub fn challenge(&self) -> Option<Challenge> {
        match self {
            Self::WindowsUser => None,
            Self::Hello { challenge, .. } => Some(*challenge),
        }
    }
    pub fn protect(&self, bytes: &[u8], encrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
        let entropy = match self {
            Self::WindowsUser => None,
            Self::Hello { entropy, .. } => Some(blob(entropy.as_ref())),
        };
        let input = blob(bytes);
        let mut output = CRYPT_INTEGER_BLOB::default();
        // DPAPI reads these slices synchronously and owns the returned LocalAlloc buffer.
        unsafe {
            let flags = CRYPTPROTECT_UI_FORBIDDEN;
            let entropy = entropy.as_ref().map(std::ptr::from_ref);
            let result = if encrypt {
                CryptProtectData(
                    &input,
                    PCWSTR::null(),
                    entropy,
                    None,
                    None,
                    flags,
                    &mut output,
                )
            } else {
                CryptUnprotectData(&input, None, entropy, None, None, flags, &mut output)
            };
            result
                .map_err(|_| "Windows 无法保护或打开此账户库，请确认当前登录身份和文件完整性。")?;
            if output.pbData.is_null() {
                return Err("Windows 返回了空数据。".into());
            }
            let slice = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
            let owned = Zeroizing::new(slice.to_vec());
            slice.zeroize();
            LocalFree(Some(HLOCAL(output.pbData.cast())));
            Ok(owned)
        }
    }
}

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    }
}

fn system_error(error: windows::core::Error) -> String {
    format!(
        "Windows 身份验证暂时不可用（0x{:08X}）。请重试。",
        error.code().0 as u32
    )
}

fn verified_user(
    result: Verification,
    verify_account: impl FnOnce() -> Result<()>,
) -> Result<Binding> {
    match result {
        Verification::Verified => Ok(Binding::WindowsUser),
        Verification::Canceled => Err("验证已取消，账户库仍已锁定。".into()),
        Verification::DeviceNotPresent | Verification::NotConfiguredForUser => {
            verify_account().map(|()| Binding::WindowsUser)
        }
        Verification::DeviceBusy => Err("Windows Hello 正忙，请稍后重试。".into()),
        Verification::DisabledByPolicy => Err("Windows Hello 已被系统策略禁用。".into()),
        Verification::RetriesExhausted => Err("验证尝试次数过多，请稍后重试。".into()),
        _ => Err("Windows 身份验证失败，账户库仍已锁定。".into()),
    }
}

// NSH owns the HWND. Match the visible TwinKey window in this process, even at cold startup.
fn verification_window() -> Result<HWND> {
    let title = HSTRING::from(crate::WINDOW_TITLE);
    let mut after = None;
    while let Ok(hwnd) = unsafe { FindWindowExW(None, after, PCWSTR::null(), &title) } {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
        if process == std::process::id() && unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return Ok(hwnd);
        }
        after = Some(hwnd);
    }
    Err("请切换到 TwinKey 窗口，再次点击解锁。".into())
}

fn verify_for_window() -> Result<Binding> {
    let hwnd = verification_window()?;
    let verifier = match factory::<UserConsentVerifier, IUserConsentVerifierInterop>() {
        Ok(verifier) => verifier,
        // Windows 10 does not expose the window-scoped Hello consent interface.
        Err(error) if error.code() == windows::Win32::Foundation::E_NOINTERFACE => {
            return account_prompt::verify(hwnd).map(|()| Binding::WindowsUser);
        }
        Err(error) => return Err(system_error(error)),
    };
    let message = HSTRING::from("请验证身份以解锁 TwinKey 账户库。");
    let request: IAsyncOperation<Verification> =
        unsafe { verifier.RequestVerificationForWindowAsync(hwnd, &message) }
            .map_err(system_error)?;
    verified_user(request.join().map_err(system_error)?, || {
        account_prompt::verify(hwnd)
    })
}

fn check_status(status: Status) -> Result<()> {
    match status {
        Status::Success => Ok(()),
        Status::UserCanceled | Status::UserPrefersPassword => {
            Err("验证已取消，账户库仍已锁定。".into())
        }
        Status::NotFound => Err(
            "找不到此库使用的 Windows Hello 凭据。请检查 Windows 登录身份或使用加密备份恢复。"
                .into(),
        ),
        Status::SecurityDeviceLocked => {
            Err("Windows Hello 已锁定，请按 Windows 提示恢复后重试。".into())
        }
        _ => Err("Windows Hello 验证失败，请重试。".into()),
    }
}

// Run on a dedicated MTA worker so the NSH window keeps processing messages during the prompt.
pub fn authenticate(saved: Option<Challenge>) -> Result<Binding> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(system_error)?;
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() };
        }
    }
    let _apartment = Apartment;
    // A pinned vault always requires its original signing key. Without key support,
    // DPAPI-only vaults require fresh consent from the Windows Security dialog.
    if saved.is_none()
        && !Manager::IsSupportedAsync()
            .and_then(|op| op.join())
            .map_err(system_error)?
    {
        return verify_for_window();
    }
    let name = HSTRING::from("TwinKey.SystemAccount.v1");
    let open = || {
        Manager::OpenAsync(&name)
            .and_then(|op| op.join())
            .map_err(system_error)
    };
    let mut result = open()?;
    if result.Status().map_err(system_error)? == Status::NotFound && saved.is_none() {
        result = Manager::RequestCreateAsync(&name, KeyCredentialCreationOption::FailIfExists)
            .and_then(|op| op.join())
            .map_err(system_error)?;
        if result.Status().map_err(system_error)? == Status::CredentialAlreadyExists {
            result = open()?;
        }
    }
    check_status(result.Status().map_err(system_error)?)?;
    let challenge = match saved {
        Some(value) => value,
        None => vault::random()?,
    };
    let buffer = CryptographicBuffer::CreateFromByteArray(&challenge).map_err(system_error)?;
    let signature = result
        .Credential()
        .and_then(|key| key.RequestSignAsync(&buffer))
        .and_then(|op| op.join())
        .map_err(system_error)?;
    check_status(signature.Status().map_err(system_error)?)?;
    let mut bytes = Array::new();
    CryptographicBuffer::CopyToByteArray(&signature.Result().map_err(system_error)?, &mut bytes)
        .map_err(system_error)?;
    if bytes.is_empty() {
        return Err("Windows Hello 返回了空签名。".into());
    }
    let mut entropy = Zeroizing::new([0u8; 32]);
    entropy.copy_from_slice(digest::digest(&digest::SHA256, &bytes).as_ref());
    bytes[..].zeroize();
    Ok(Binding::Hello { challenge, entropy })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_windows_verification_unlocks_a_dpapi_vault() {
        assert!(matches!(
            verified_user(Verification::Verified, || panic!(
                "unexpected second prompt"
            )),
            Ok(Binding::WindowsUser)
        ));
        for error in [
            Verification::DisabledByPolicy,
            Verification::DeviceBusy,
            Verification::RetriesExhausted,
            Verification::Canceled,
            Verification(99),
        ] {
            assert!(
                verified_user(error, || panic!(
                    "a rejected Hello request must stay rejected"
                ))
                .is_err()
            );
        }
        for unavailable in [
            Verification::DeviceNotPresent,
            Verification::NotConfiguredForUser,
        ] {
            assert!(verified_user(unavailable, || Err("canceled or denied".into())).is_err());
            assert!(matches!(
                verified_user(unavailable, || Ok(())),
                Ok(Binding::WindowsUser)
            ));
        }
    }

    #[test]
    fn hello_signature_requires_success() {
        assert!(check_status(Status::Success).is_ok());
        for error in [
            Status::UserCanceled,
            Status::SecurityDeviceLocked,
            Status::NotFound,
            Status::UnknownError,
            Status::UserPrefersPassword,
        ] {
            assert!(check_status(error).is_err());
        }
    }
}
