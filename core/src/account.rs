use crate::icon::AccountIcon;
use crate::language::text as tr;
use data_encoding::BASE32_NOPAD;
use percent_encoding::percent_decode_str;
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Zeroize)]
pub enum Hash {
    SHA1,
    SHA256,
    SHA512,
}

impl Hash {
    pub fn parse(value: &str) -> Result<Self> {
        match value.to_ascii_uppercase().as_str() {
            "SHA1" => Ok(Self::SHA1),
            "SHA256" => Ok(Self::SHA256),
            "SHA512" => Ok(Self::SHA512),
            _ => Err(tr(
                "仅支持 SHA1、SHA256 和 SHA512。",
                "Supported algorithms are SHA1, SHA256 and SHA512.",
            )
            .into()),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize, ZeroizeOnDrop)]
pub struct Account {
    pub id: u64,
    pub issuer: String,
    pub name: String,
    secret: Vec<u8>,
    pub hash: Hash,
    pub digits: u8,
    pub period: u32,
    pub copies: u64,
    pub favorite: bool,
    #[serde(default, skip_serializing_if = "AccountIcon::is_default")]
    #[zeroize(skip)]
    pub icon: AccountIcon,
}

pub fn fresh_id() -> Result<u64> {
    let mut bytes = [0; 8];
    SystemRandom::new().fill(&mut bytes).map_err(|_| {
        tr(
            "系统随机数不可用。",
            "System random number generator unavailable.",
        )
    })?;
    Ok(u64::from_le_bytes(bytes))
}

impl Account {
    pub fn manual(
        issuer: &str,
        name: &str,
        encoded: &str,
        hash: Hash,
        digits: u8,
        period: u32,
    ) -> Result<Self> {
        let mut clean = Zeroizing::new(encoded.split_whitespace().collect::<String>());
        clean.make_ascii_uppercase();
        let secret = BASE32_NOPAD
            .decode(clean.trim_end_matches('=').as_bytes())
            .map_err(|_| {
                tr(
                    "密钥格式有误。请输入 Base32 字母 A–Z 和数字 2–7。",
                    "Invalid key. Use Base32 letters A–Z and digits 2–7.",
                )
            })?;
        let account = Self {
            id: fresh_id()?,
            issuer: issuer.trim().into(),
            name: name.trim().into(),
            secret,
            hash,
            digits,
            period,
            copies: 0,
            favorite: false,
            icon: AccountIcon::default(),
        };
        account.validate()?;
        Ok(account)
    }

    pub fn validate(&self) -> Result<()> {
        if self.issuer.trim().is_empty() || self.name.trim().is_empty() {
            return Err(tr(
                "请填写服务名称和账户名。",
                "Enter a service name and account name.",
            )
            .into());
        }
        if [&self.issuer, &self.name]
            .iter()
            .any(|s| s.chars().count() > 160 || s.chars().any(char::is_control))
        {
            return Err(tr("服务名称和账户名最多 160 个字符，且不能含控制字符。", "Service and account names must be at most 160 characters and contain no control characters.").into());
        }
        if self.secret.is_empty() || self.secret.len() > 512 {
            return Err(tr(
                "请输入有效的 Base32 密钥（最多 512 字节）。",
                "Enter a valid Base32 key of up to 512 bytes.",
            )
            .into());
        }
        if ![6, 8].contains(&self.digits) || !(1..=300).contains(&self.period) {
            return Err(tr(
                "验证码支持 6 或 8 位，有效期为 1–300 秒。",
                "Use 6 or 8 digits and a period of 1–300 seconds.",
            )
            .into());
        }
        Ok(())
    }

    pub fn from_uri(value: &str) -> Result<Self> {
        let uri = url::Url::parse(value.trim()).map_err(|_| {
            tr(
                "请输入完整的 otpauth://totp/ 链接。",
                "Enter a complete otpauth://totp/ link.",
            )
        })?;
        if uri.scheme() != "otpauth" || uri.host_str() != Some("totp") {
            return Err(tr(
                "此导入入口支持标准 otpauth://totp/ 账户链接。",
                "Enter a standard otpauth://totp/ account link.",
            )
            .into());
        }
        let label = percent_decode_str(uri.path().trim_start_matches('/'))
            .decode_utf8()
            .map_err(|_| tr("账户标签编码无效。", "Invalid account label encoding."))?;
        let (prefix, name) = label.split_once(':').unwrap_or(("", &label));
        let (mut issuer, mut key, mut hash, mut digits, mut period) = (
            prefix.to_owned(),
            Zeroizing::new(String::new()),
            Hash::SHA1,
            6,
            30,
        );
        for (field, v) in uri.query_pairs() {
            match field.as_ref() {
                "issuer" if !v.is_empty() => issuer = v.into_owned(),
                "secret" => *key = v.into_owned(),
                "algorithm" => hash = Hash::parse(&v)?,
                "digits" => {
                    digits = v
                        .parse()
                        .map_err(|_| tr("位数无效。", "Invalid number of digits."))?
                }
                "period" => {
                    period = v
                        .parse()
                        .map_err(|_| tr("有效期无效。", "Invalid period."))?
                }
                _ => (),
            }
        }
        if issuer.trim().is_empty() {
            issuer = "其他服务".into();
        }
        Self::manual(&issuer, name.trim(), &key, hash, digits, period)
    }

    pub fn code(&self, seconds: u64) -> String {
        let alg = match self.hash {
            Hash::SHA1 => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
            Hash::SHA256 => hmac::HMAC_SHA256,
            Hash::SHA512 => hmac::HMAC_SHA512,
        };
        let digest = hmac::sign(
            &hmac::Key::new(alg, &self.secret),
            &(seconds / u64::from(self.period)).to_be_bytes(),
        );
        let bytes = digest.as_ref();
        let offset = (bytes[bytes.len() - 1] & 15) as usize;
        let bin = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff;
        format!(
            "{:0width$}",
            bin % 10u32.pow(self.digits.into()),
            width = self.digits as usize
        )
    }

    pub fn same_token(&self, other: &Self) -> bool {
        self.secret == other.secret
            && self.hash == other.hash
            && self.digits == other.digits
            && self.period == other.period
    }
}

pub fn shared_period(mut periods: impl Iterator<Item = u32>) -> Option<u32> {
    let first = periods.next()?;
    periods.all(|p| p == first).then_some(first)
}

#[cfg(test)]
#[test]
fn countdown_only_groups_equal_periods() {
    for (periods, expected) in [
        (&[][..], None),
        (&[30][..], Some(30)),
        (&[30, 30][..], Some(30)),
        (&[30, 60][..], None),
        (&[60, 60][..], Some(60)),
    ] {
        assert_eq!(shared_period(periods.iter().copied()), expected);
    }
}

pub fn sort_accounts(list: &mut [Account]) {
    list.sort_by_key(|a| std::cmp::Reverse(a.copies));
}
