use super::collect_accounts;
use crate::account::{Account, Hash, Result};
use crate::language::text as tr;
use data_encoding::BASE64;
use ring::{aead, pbkdf2};
use serde::Deserialize;
use std::num::NonZeroU32;
use zeroize::{ZeroizeOnDrop, Zeroizing};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Backup {
    schema_version: u32,
    services: Option<Vec<Service>>,
    services_encrypted: Option<String>,
    reference: Option<String>,
}

#[derive(Deserialize, ZeroizeOnDrop)]
struct Service {
    name: String,
    secret: String,
    otp: Otp,
}

#[derive(Deserialize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct Otp {
    token_type: Option<String>,
    issuer: Option<String>,
    account: Option<String>,
    label: Option<String>,
    algorithm: Option<String>,
    digits: Option<u8>,
    period: Option<u32>,
}

impl Service {
    fn account(&self) -> Result<Account> {
        let otp = &self.otp;
        if !otp
            .token_type
            .as_deref()
            .unwrap_or("TOTP")
            .eq_ignore_ascii_case("TOTP")
        {
            return Err(tr(
                "仅支持标准 TOTP 账户。",
                "Only standard TOTP accounts are supported.",
            )
            .into());
        }
        // 2FAS displays the editable service name and falls back from account to label.
        let issuer = [Some(self.name.as_str()), otp.issuer.as_deref()]
            .into_iter()
            .flatten()
            .find(|s| !s.trim().is_empty())
            .unwrap_or("其他服务");
        let name = [otp.account.as_deref(), otp.label.as_deref()]
            .into_iter()
            .flatten()
            .find(|s| !s.trim().is_empty())
            .unwrap_or("未设置账户名");
        Account::manual(
            issuer,
            name,
            &self.secret,
            Hash::parse(otp.algorithm.as_deref().unwrap_or("SHA1"))?,
            otp.digits.unwrap_or(6),
            otp.period.unwrap_or(30),
        )
    }
}

pub fn open(json: &[u8], password: &str) -> Result<Vec<Account>> {
    let backup: Backup = serde_json::from_slice(json).map_err(|_| {
        tr(
            "2FAS Auth 备份结构无效。",
            "Invalid 2FAS Auth backup structure.",
        )
    })?;
    if backup.schema_version != 4 {
        return Err(tr(
            "仅支持 2FAS Auth v4 备份。",
            "Only 2FAS Auth v4 backups are supported.",
        )
        .into());
    }
    let services = match (backup.services_encrypted, backup.reference) {
        (Some(encrypted), Some(reference)) => {
            // The reference and service list each have their own authenticated envelope.
            decrypt_record(&reference, password)?;
            let plain = decrypt_record(&encrypted, password)?;
            serde_json::from_slice(&plain).map_err(|_| {
                tr(
                    "2FAS Auth 备份中的账户数据无效。",
                    "Invalid account data in 2FAS Auth backup.",
                )
            })?
        }
        (None, None) if password.is_empty() => backup.services.ok_or(tr(
            "2FAS Auth 备份缺少账户列表。",
            "Missing account list in 2FAS Auth backup.",
        ))?,
        (None, None) => {
            return Err(tr(
                "这是无密码的 2FAS Auth 备份，请将密码留空后导入。",
                "This 2FAS Auth backup is unprotected. Leave the password blank.",
            )
            .into());
        }
        _ => {
            return Err(tr(
                "2FAS Auth 加密备份不完整。",
                "Incomplete encrypted 2FAS Auth backup.",
            )
            .into());
        }
    };
    collect_accounts(&services, "2FAS Auth", Service::account)
}

fn decrypt_record(encoded: &str, password: &str) -> Result<Zeroizing<Vec<u8>>> {
    let invalid = tr(
        "2FAS Auth 加密数据格式无效。",
        "Invalid encrypted 2FAS Auth data.",
    );
    let mut parts = encoded.split(':');
    let (Some(data), Some(salt), Some(iv), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(invalid.into());
    };
    let mut data = Zeroizing::new(BASE64.decode(data.as_bytes()).map_err(|_| invalid)?);
    let salt = BASE64.decode(salt.as_bytes()).map_err(|_| invalid)?;
    let iv = BASE64.decode(iv.as_bytes()).map_err(|_| invalid)?;
    let nonce = aead::Nonce::try_assume_unique_for_key(&iv).map_err(|_| invalid)?;
    if salt.is_empty() || data.len() < aead::AES_256_GCM.tag_len() {
        return Err(invalid.into());
    }
    let mut key = Zeroizing::new([0; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(10_000).unwrap(),
        &salt,
        password.as_bytes(),
        &mut *key,
    );
    let cipher = aead::UnboundKey::new(&aead::AES_256_GCM, &*key).expect("32-byte AES key");
    let length = aead::LessSafeKey::new(cipher)
        .open_in_place(nonce, aead::Aad::empty(), &mut data)
        .map_err(|_| {
            tr(
                "密码不正确，或文件已损坏。",
                "Incorrect password or damaged file.",
            )
        })?
        .len();
    data.truncate(length);
    Ok(data)
}
