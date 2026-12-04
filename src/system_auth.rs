use crate::{account::Result, vault};
use ring::digest;
use twinkey_core::language::text as tr;
use windows::{
    Security::{
        Credentials::{
            KeyCredentialCreationOption, KeyCredentialManager as Manager,
            KeyCredentialStatus as Status,
        },
        Cryptography::CryptographicBuffer,
    },
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
        System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    },
    core::{Array, HSTRING, PCWSTR},
};
use zeroize::{Zeroize, Zeroizing};

pub type Challenge = [u8; 32];

pub struct HelloProof {
    pub challenge: Challenge,
    pub entropy: Zeroizing<[u8; 32]>,
}

pub(crate) fn protect(
    bytes: &[u8],
    entropy: &[u8; 32],
    encrypt: bool,
) -> Result<Zeroizing<Vec<u8>>> {
    let entropy = blob(entropy);
    let input = blob(bytes);
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI reads these slices synchronously and owns the returned LocalAlloc buffer.
    unsafe {
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        let entropy = Some(std::ptr::from_ref(&entropy));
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
        result.map_err(|_| tr("Windows 无法保护或打开此账户库，请确认当前登录身份和文件完整性。", "Windows could not protect or open this vault. Check the current identity and file integrity."))?;
        if output.pbData.is_null() {
            return Err(tr("Windows 返回了空数据。", "Windows returned empty data.").into());
        }
        let slice = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let owned = Zeroizing::new(slice.to_vec());
        slice.zeroize();
        LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(owned)
    }
}

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    }
}

fn system_error(error: windows::core::Error) -> String {
    twinkey_core::localized_format!(
        "Windows 身份验证暂时不可用（0x{:08X}）。请重试。",
        "Windows authentication unavailable (0x{:08X}). Try again.",
        error.code().0 as u32
    )
}

fn check_status(status: Status) -> Result<()> {
    match status {
        Status::Success => Ok(()),
        Status::UserCanceled | Status::UserPrefersPassword => {
            Err(tr("验证已取消，账户库仍已锁定。", "Verification canceled. Vault remains locked.").into())
        }
        Status::NotFound => Err(
            tr("找不到此库使用的 Windows Hello 凭据。请检查 Windows 登录身份或使用加密备份恢复。", "Windows Hello credential missing. Check your Windows identity or restore an encrypted backup.")
                .into(),
        ),
        Status::SecurityDeviceLocked => {
            Err(tr("Windows Hello 已锁定，请按 Windows 提示恢复后重试。", "Windows Hello is locked. Follow the Windows recovery instructions and try again.").into())
        }
        _ => Err(tr("Windows Hello 验证失败，请重试。", "Windows Hello verification failed. Try again.").into()),
    }
}

// Run on a dedicated MTA worker so the NSH window keeps processing messages during the prompt.
pub fn sign(saved: Option<Challenge>) -> Result<HelloProof> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(system_error)?;
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() };
        }
    }
    let _apartment = Apartment;
    // Existing Hello vaults require their original signing key.
    if saved.is_none()
        && !Manager::IsSupportedAsync()
            .and_then(|op| op.join())
            .map_err(system_error)?
    {
        return Err(tr(
            "此设备尚未配置 Windows Hello。可返回设置账户库密码。",
            "Windows Hello is not configured. Go back to set a vault password.",
        )
        .into());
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
        return Err(tr(
            "Windows Hello 返回了空签名。",
            "Windows Hello returned an empty signature.",
        )
        .into());
    }
    let mut entropy = Zeroizing::new([0u8; 32]);
    entropy.copy_from_slice(digest::digest(&digest::SHA256, &bytes).as_ref());
    bytes[..].zeroize();
    Ok(HelloProof { challenge, entropy })
}

#[cfg(test)]
mod tests {
    use super::*;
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
