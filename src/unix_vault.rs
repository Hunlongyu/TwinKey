use crate::{account::Result, vault::random};
#[cfg(target_os = "macos")]
use apple_native_keyring_store::keychain::Store;
use keyring_core::{Entry, Error, api::CredentialStoreApi};
use ring::{aead, hmac};
use twinkey_core::language::text as tr;
#[cfg(target_os = "linux")]
use zbus_secret_service_keyring_store::Store;
use zeroize::Zeroizing;

const CONTEXT: &[u8] = b"TwinKey Unix vault v1";

fn entry(salt: &[u8; 16]) -> Result<Entry> {
    // Reconnect on each unlock so a temporarily unavailable Secret Service can recover.
    let user = data_encoding::HEXLOWER.encode(salt);
    Store::new()
        .and_then(|store| store.build("io.github.hunlongyu.twinkey", &user, None))
        .map_err(|_| tr("无法访问系统密钥环。", "Could not access system keyring.").into())
}

pub fn bind(
    salt: &[u8; 16],
    password_key: &[u8; 32],
    creating: bool,
) -> Result<Zeroizing<[u8; 32]>> {
    let entry = entry(salt)?;
    let device =
        match entry.get_secret() {
            Ok(bytes) => Zeroizing::new(bytes),
            Err(Error::NoEntry) if creating => {
                let bytes = Zeroizing::new(random::<32>()?);
                entry.set_secret(bytes.as_ref()).map_err(|_| {
                    tr(
                        "无法向系统密钥环保存设备密钥，请先解锁密钥环。",
                        "Could not save device key. Unlock the system keyring first.",
                    )
                })?;
                Zeroizing::new(bytes.to_vec())
            }
            Err(Error::NoEntry) => {
                return Err(tr(
                    "系统密钥环中找不到此账户库的设备密钥，请从加密备份恢复。",
                    "Device key missing from system keyring. Restore from an encrypted backup.",
                )
                .into());
            }
            Err(_) => return Err(tr(
                "无法读取设备密钥，请确认系统密钥环已运行并解锁。",
                "Could not read device key. Check that the system keyring is running and unlocked.",
            )
            .into()),
        };
    if device.len() != 32 {
        return Err(tr("设备密钥格式无效。", "Invalid device key format.").into());
    }
    let mac = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, password_key), &device);
    let mut key = Zeroizing::new([0; 32]);
    key.copy_from_slice(mac.as_ref());
    Ok(key)
}

fn cipher(key: &[u8; 32]) -> aead::LessSafeKey {
    aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).expect("AES-256 key"))
}

pub fn seal(mut plain: Zeroizing<Vec<u8>>, key: &[u8; 32]) -> Result<Zeroizing<Vec<u8>>> {
    let nonce = random::<12>()?;
    cipher(key)
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(CONTEXT),
            &mut *plain,
        )
        .map_err(|_| tr("无法加密账户库。", "Could not encrypt vault."))?;
    plain.extend_from_slice(&nonce);
    Ok(plain)
}

pub fn open(bytes: Vec<u8>, key: &[u8; 32]) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(bytes);
    let end = bytes
        .len()
        .checked_sub(12)
        .ok_or(tr("账户库数据不完整。", "Incomplete vault data."))?;
    let (ciphertext, nonce) = bytes.split_at_mut(end);
    let len = cipher(key)
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce.try_into().unwrap()),
            aead::Aad::from(CONTEXT),
            ciphertext,
        )
        .map_err(|_| {
            tr(
                "密码不正确或账户库已损坏。",
                "Incorrect password or damaged vault.",
            )
        })?
        .len();
    bytes.truncate(len);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        account::{Account, Hash},
        session::Session,
        vault::Location,
    };

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_secret_service_entries_with_the_keyring_3_default_target() {
        let salt = random::<16>().unwrap();
        let user = data_encoding::HEXLOWER.encode(&salt);
        let attributes = std::collections::HashMap::from([("target", "default")]);
        let legacy = Store::new()
            .unwrap()
            .build("io.github.hunlongyu.twinkey", &user, Some(&attributes))
            .unwrap();
        legacy.set_secret(&[42; 32]).unwrap();
        let found = bind(&salt, &[7; 32], false);
        legacy.delete_credential().unwrap();
        found.unwrap();
    }

    #[test]
    fn native_keyring_and_password_reopen_the_encrypted_vault() {
        let dir = tempfile::tempdir().unwrap();
        let session = || Session::at(Location::at(dir.path().into()).unwrap()).unwrap();
        let mut first = session();
        first.setup_password().unwrap();
        first
            .unlock_password("test-only-password", Some("test-only-password"))
            .unwrap();
        let account =
            Account::manual("Example", "Fixture", "JBSWY3DPEHPK3PXP", Hash::SHA1, 6, 30).unwrap();
        first
            .mutate(|items| {
                items.push(account);
                Ok(())
            })
            .unwrap();
        let bytes = std::fs::read(&first.location.file).unwrap();
        assert!(!bytes.windows(7).any(|w| w == b"Fixture"));
        drop(first);
        let mut second = session();
        let crate::vault::LocalFile::Password(salt) = second.begin_unlock().unwrap() else {
            panic!("missing password vault")
        };
        assert!(second.unlock_password("wrong password", None).is_err());
        second.unlock_password("test-only-password", None).unwrap();
        assert_eq!(second.accounts[0].issuer, "Example");
        second.lock();
        entry(&salt).unwrap().delete_credential().unwrap();
        second.begin_unlock().unwrap();
        assert!(second.unlock_password("test-only-password", None).is_err());
    }
}
