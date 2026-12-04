use crate::account::{Account, Hash, Result};
use crate::language::text as tr;
use crate::vault::{MAX_ACCOUNTS, argon2id_key};
use aegis::aegis256::Aegis256;
use ring::aead;
use serde::Deserialize;
use zeroize::ZeroizeOnDrop;

pub mod twofas;

pub const GUARD_MAGIC: &[u8; 16] = b"2FAGuardBackupV1";
pub const STRATUM_MAGIC: &[u8; 16] = b"AUTHENTICATORPRO";

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GuardBackup {
    version: u32,
    tokens: Vec<Token>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StratumBackup {
    authenticators: Vec<StratumAuthenticator>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StratumAuthenticator {
    #[serde(rename = "Type")]
    kind: u32,
    #[serde(flatten)]
    token: Token,
    copy_count: Option<u64>,
}

impl StratumAuthenticator {
    fn account(&self) -> Result<Account> {
        if self.kind != 2 {
            return Err(tr(
                "仅支持标准 TOTP 账户。",
                "Only standard TOTP accounts are supported.",
            )
            .into());
        }
        let mut account = self.token.account()?;
        account.copies = self.copy_count.unwrap_or(0);
        Ok(account)
    }
}

#[derive(Deserialize, ZeroizeOnDrop)]
#[serde(rename_all = "PascalCase")]
struct Token {
    issuer: String,
    username: Option<String>,
    secret: String,
    algorithm: Option<u8>,
    digits: Option<u8>,
    period: Option<u32>,
}

impl Token {
    fn account(&self) -> Result<Account> {
        let issuer = self.issuer.trim();
        // 2FAGuard switches to Steam's five-character code based on the issuer alone.
        if self.issuer.eq_ignore_ascii_case("Steam") {
            return Err(tr(
                "暂不支持 Steam Guard 的五字符验证码。",
                "Five-character Steam Guard codes are unsupported.",
            )
            .into());
        }
        let hash = match self.algorithm.unwrap_or(0) {
            0 => Hash::SHA1,
            1 => Hash::SHA256,
            2 => Hash::SHA512,
            _ => return Err(tr("不支持此验证码算法。", "Unsupported code algorithm.").into()),
        };
        let name = self.username.as_deref().unwrap_or("").trim();
        Account::manual(
            if issuer.is_empty() {
                "其他服务"
            } else {
                issuer
            },
            if name.is_empty() {
                "未设置账户名"
            } else {
                name
            },
            &self.secret,
            hash,
            self.digits.unwrap_or(6),
            self.period.unwrap_or(30),
        )
    }
}

pub fn open_guard(data: &mut [u8], password: &str) -> Result<Vec<Account>> {
    let truncated = tr("2FAGuard 备份不完整。", "Incomplete 2FAGuard backup.");
    let (salt, rest) = data.split_first_chunk_mut::<16>().ok_or(truncated)?;
    let (nonce, sealed) = rest.split_first_chunk_mut::<32>().ok_or(truncated)?;
    let (payload, tag) = sealed.split_last_chunk_mut::<32>().ok_or(truncated)?;
    let key = argon2id_key(password, salt, 67_108, 1)?;
    Aegis256::<32>::new(&key, nonce)
        .decrypt_in_place(payload, tag, &[])
        .map_err(|_| {
            tr(
                "密码不正确，或文件已损坏。",
                "Incorrect password or damaged file.",
            )
        })?;
    decode_guard_accounts(payload)
}

fn decode_guard_accounts(payload: &[u8]) -> Result<Vec<Account>> {
    let backup: GuardBackup = serde_json::from_slice(payload).map_err(|_| {
        tr(
            "2FAGuard 备份中的账户数据无效。",
            "Invalid account data in 2FAGuard backup.",
        )
    })?;
    if backup.version != 1 {
        return Err(tr(
            "仅支持 2FAGuard v1 备份。",
            "Only 2FAGuard v1 backups are supported.",
        )
        .into());
    }
    collect_accounts(&backup.tokens, "2FAGuard", Token::account)
}

pub fn open_stratum(data: &mut [u8], password: &str) -> Result<Vec<Account>> {
    let truncated = tr("Stratum 备份不完整。", "Incomplete Stratum backup.");
    let (salt, rest) = data.split_first_chunk_mut::<16>().ok_or(truncated)?;
    let (iv, sealed) = rest.split_first_chunk_mut::<12>().ok_or(truncated)?;
    if sealed.len() < aead::AES_256_GCM.tag_len() {
        return Err(truncated.into());
    }
    let key = argon2id_key(password, salt, 65_536, 4)?;
    let cipher = aead::UnboundKey::new(&aead::AES_256_GCM, &*key).expect("32-byte AES key");
    let plain = aead::LessSafeKey::new(cipher)
        .open_in_place(
            aead::Nonce::assume_unique_for_key(*iv),
            aead::Aad::empty(),
            sealed,
        )
        .map_err(|_| {
            tr(
                "密码不正确，或文件已损坏。",
                "Incorrect password or damaged file.",
            )
        })?;
    decode_stratum_accounts(plain)
}

fn decode_stratum_accounts(plain: &[u8]) -> Result<Vec<Account>> {
    let backup: StratumBackup = serde_json::from_slice(plain).map_err(|_| {
        tr(
            "Stratum 备份中的账户数据无效。",
            "Invalid account data in Stratum backup.",
        )
    })?;
    collect_accounts(
        &backup.authenticators,
        "Stratum",
        StratumAuthenticator::account,
    )
}

fn collect_accounts<T>(
    tokens: &[T],
    source: &str,
    convert: impl Fn(&T) -> Result<Account>,
) -> Result<Vec<Account>> {
    if tokens.len() > MAX_ACCOUNTS {
        return Err(tr("账户数量超过上限。", "Account limit exceeded.").into());
    }
    tokens
        .iter()
        .enumerate()
        .map(|(i, token)| {
            convert(token).map_err(|e| {
                crate::localized_format!(
                    "{source} 第 {} 个账户无法导入。{e}",
                    "{source} account {} could not be imported. {e}",
                    i + 1
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{decode_guard_accounts, decode_stratum_accounts};

    #[test]
    fn rejects_unknown_versions_and_unsupported_tokens() {
        assert!(decode_guard_accounts(br#"{"Version":2,"Tokens":[]}"#).is_err());
        for unsupported in [
            r#"{"Issuer":"sTeAm","Secret":"MY"}"#,
            r#"{"Issuer":"Demo","Secret":"MY","Algorithm":3}"#,
            r#"{"Issuer":"Demo","Secret":"MY","Digits":5}"#,
            r#"{"Issuer":"Demo","Secret":"MY","Period":0}"#,
            r#"{"Issuer":"Demo","Secret":"!!"}"#,
        ] {
            let data = format!(
                r#"{{"Version":1,"Tokens":[{{"Issuer":"Valid","Secret":"MY"}},{unsupported}]}}"#
            );
            assert!(
                decode_guard_accounts(data.as_bytes()).is_err_and(|e| e.contains("第 2 个账户"))
            );
        }
    }

    #[test]
    fn stratum_requires_explicit_totp_type() {
        for kind in [1, 3, 4, 5, 99] {
            let data = format!(
                r#"{{"Authenticators":[{{"Type":2,"Issuer":"Demo","Secret":"MY"}},{{"Type":{kind},"Issuer":"Demo","Secret":"MY"}}]}}"#
            );
            assert!(
                decode_stratum_accounts(data.as_bytes()).is_err_and(|e| e.contains("第 2 个账户"))
            );
        }
        assert!(
            decode_stratum_accounts(br#"{"Authenticators":[{"Issuer":"Demo","Secret":"MY"}]}"#)
                .is_err()
        );
    }
}
