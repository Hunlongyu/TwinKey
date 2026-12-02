use crate::{
    account::{Account, Hash, sort_accounts},
    session::Session,
    system_auth::HelloProof,
    vault::{self, LocalFile, Location},
};
use data_encoding::BASE32_NOPAD;
use std::{fs, path::PathBuf};

const LOCAL_PASSWORD: &str = "test vault passphrase";

fn open_password_vault(session: &mut Session) {
    let new = session.begin_unlock().unwrap() == LocalFile::New;
    if new {
        session.setup_password().unwrap();
    }
    session
        .unlock_password(LOCAL_PASSWORD, new.then_some(LOCAL_PASSWORD))
        .unwrap();
}

#[test]
fn rfc6238_all_eighteen_vectors() {
    let times = [
        59,
        1111111109,
        1111111111,
        1234567890,
        2000000000,
        20000000000,
    ];
    let cases = [
        (
            Hash::SHA1,
            20,
            [
                "94287082", "07081804", "14050471", "89005924", "69279037", "65353130",
            ],
        ),
        (
            Hash::SHA256,
            32,
            [
                "46119246", "68084774", "67062674", "91819424", "90698825", "77737706",
            ],
        ),
        (
            Hash::SHA512,
            64,
            [
                "90693936", "25091201", "99943326", "93441116", "38618901", "47863826",
            ],
        ),
    ];
    for (alg, length, want) in cases {
        let seed = "1234567890".repeat(7);
        let a = Account::manual(
            "RFC",
            "demo",
            &BASE32_NOPAD.encode(&seed.as_bytes()[..length]),
            alg,
            8,
            30,
        )
        .unwrap();
        for (t, expected) in times.into_iter().zip(want) {
            assert_eq!(a.code(t), expected);
        }
    }
}

#[test]
fn uri_and_period_boundaries() {
    let a = Account::from_uri("otpauth://totp/Acme%3Ahello%2Btag%40example.org?secret=jbswy3dpehpk3pxp&algorithm=SHA256&digits=8&period=60").unwrap();
    assert_eq!(
        (&*a.issuer, &*a.name, a.digits, a.period),
        ("Acme", "hello+tag@example.org", 8, 60)
    );
    assert_eq!(a.code(0), a.code(59));
    assert_ne!(a.code(59), a.code(60));
    for bad in [
        "otpauth://hotp/abc?secret=MY",
        "otpauth://totp/a?secret=XYZ!!",
        "otpauth://totp/x?secret=MY&period=0",
        "otpauth://totp/x?secret=MY&digits=10",
        "otpauth://totp/x",
    ] {
        assert!(Account::from_uri(bad).is_err());
    }
}

#[test]
fn qr_png_decodes_offline() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/public-totp.png");
    let a = crate::qr::Source::File(path).read().unwrap();
    assert_eq!((&*a.issuer, &*a.name), ("Fixture", "demo"));
    assert_eq!(a.code(0), "282760");
}

#[test]
fn equal_count_keeps_display_order() {
    let mut list = samples();
    list[3].copies = 1;
    sort_accounts(&mut list);
    assert_eq!(list[0].issuer, "Figma");
    list[2].copies = 1;
    sort_accounts(&mut list);
    assert_eq!((&*list[0].issuer, &*list[1].issuer), ("Figma", "Google"));
}

#[test]
fn count_only_successful_copies_and_reopen_in_rank_order() {
    let dir = tempfile::tempdir().unwrap();
    let start = || Location::at(dir.path().into()).and_then(Session::at);
    let mut session = start().unwrap();
    open_password_vault(&mut session);
    session
        .mutate(|list| {
            *list = samples();
            Ok(())
        })
        .unwrap();
    let id = session.accounts[4].id;
    assert!(
        session
            .copy_with(id, |_| Err("clipboard busy".into()))
            .is_err()
    );
    assert_eq!(session.accounts[4].copies, 0);
    session
        .copy_with(id, |code| {
            assert_eq!(code.len(), 6);
            assert!(code.bytes().all(|b| b.is_ascii_digit()));
            Ok(None)
        })
        .unwrap();
    drop(session);
    let mut reopened = start().unwrap();
    open_password_vault(&mut reopened);
    assert_eq!(
        (reopened.accounts[0].id, reopened.accounts[0].copies),
        (id, 1)
    );
    reopened.active -= std::time::Duration::from_secs(301);
    assert!(
        reopened
            .copy_with(id, |_| panic!("idle session cannot copy"))
            .is_err()
    );
}

#[test]
fn encrypted_backup_merge_lock_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let start = || Location::at(dir.path().into()).and_then(Session::at);
    let mut s = start().unwrap();
    assert!(matches!(s.mode, crate::session::Mode::Locked));
    assert!(s.accounts.is_empty());
    assert!(s.mutate(|_| Ok(())).is_err());
    assert!(Location::at(dir.path().into()).is_err());
    open_password_vault(&mut s);
    assert!(s.accounts.is_empty());
    let mut account = samples().remove(1);
    account.copies = 5;
    let icon = twinkey_core::icon::CustomIcon::from_bytes(include_bytes!("../assets/twinkey.png"))
        .unwrap();
    account.icon.set(Some(icon.clone()));
    s.mutate(|list| {
        list.push(account);
        Ok(())
    })
    .unwrap();
    let backup = dir.path().join("archive.twinkey");
    assert!(s.export(&backup, "备份测试123").is_err());
    assert!(!backup.exists());
    let password = "备份测试1234";
    s.export(&backup, password).unwrap();
    assert!(s.export(&s.location.file, password).is_err());
    let bytes = fs::read(&backup).unwrap();
    assert!(!bytes.windows(6).any(|v| v == b"Google"));
    assert!(vault::read_backup(&backup, "wrong password").is_err());
    assert_eq!(s.restore(&backup, password).unwrap(), 0);
    s.mutate(|list| {
        list.clear();
        Ok(())
    })
    .unwrap();
    assert_eq!(s.restore(&backup, password).unwrap(), 1);
    assert_eq!(s.accounts[0].copies, 5);
    assert!(s.accounts[0].icon.custom.as_ref() == Some(&icon));
    s.lock();
    assert!(s.accounts.is_empty());
    drop(s);
    let mut reopened = start().unwrap();
    assert!(reopened.accounts.is_empty());
    assert!(matches!(reopened.mode, crate::session::Mode::Locked));
    open_password_vault(&mut reopened);
    assert!(reopened.accounts[0].icon.custom.as_ref() == Some(&icon));
    assert_eq!(
        (
            reopened.accounts[0].issuer.as_str(),
            reopened.accounts[0].copies
        ),
        ("Google", 5)
    );
    let mut tampered = bytes;
    *tampered.last_mut().unwrap() ^= 1;
    fs::write(&backup, tampered).unwrap();
    assert!(reopened.restore(&backup, password).is_err());
    assert_eq!(reopened.accounts.len(), 1);
}

#[test]
fn import_uri_list_merges_atomically_and_persists() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tokens.txt");
    let first = "otpauth://totp/Demo:one?secret=MY";
    let second = "otpauth://totp/Demo:two?secret=MY&algorithm=SHA256&digits=8&period=60";
    fs::write(
        &path,
        format!("\u{feff} {first}\r\n\r\n{second}\n{second}  \n"),
    )
    .unwrap();
    let mut session = Session::at(Location::at(dir.path().join("local")).unwrap()).unwrap();
    assert!(session.import_uri_list(&path).is_err());
    open_password_vault(&mut session);
    let mut existing = Account::from_uri(first).unwrap();
    existing.favorite = true;
    existing.copies = 7;
    let id = existing.id;
    session
        .mutate(|items| {
            items.push(existing);
            Ok(())
        })
        .unwrap();
    assert_eq!(session.import_uri_list(&path).unwrap(), 1);
    assert_eq!(session.import_uri_list(&path).unwrap(), 0);
    session.lock();
    open_password_vault(&mut session);
    assert_eq!(session.accounts.len(), 2);
    assert_eq!(
        (
            session.accounts[0].id,
            session.accounts[0].copies,
            session.accounts[0].favorite
        ),
        (id, 7, true)
    );
    let a = &session.accounts[1];
    assert_eq!(
        (&*a.name, a.hash, a.digits, a.period),
        ("two", Hash::SHA256, 8, 60)
    );

    let original = fs::read(&session.location.file).unwrap();
    for invalid in [
        "otpauth://hotp/Demo?secret=MY",
        "otpauth://totp/Steam:me?issuer=Steam&secret=MY",
        "invalid line",
    ] {
        fs::write(
            &path,
            format!("\notpauth://totp/new?secret=OA\n\n{invalid}"),
        )
        .unwrap();
        assert!(
            session
                .import_uri_list(&path)
                .is_err_and(|e| e.contains("第 4 行"))
        );
    }
    for invalid in [&b" \r\n"[..], &[0xff, 0xfe, 0][..]] {
        fs::write(&path, invalid).unwrap();
        assert!(session.import_uri_list(&path).is_err());
    }
    fs::write(&path, format!("{first}\n").repeat(vault::MAX_ACCOUNTS + 1)).unwrap();
    assert!(session.import_uri_list(&path).is_err());
    assert_eq!(session.accounts.len(), 2);
    assert_eq!(fs::read(&session.location.file).unwrap(), original);
}

#[test]
fn webdav_queues_each_successful_import_once_and_keeps_concurrent_additions() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::at(Location::at(dir.path().join("local")).unwrap()).unwrap();
    open_password_vault(&mut s);
    let config =
        crate::webdav::Config::new("https://example.com/dav", "", "", "test password").unwrap();
    s.configure_webdav(Some(config)).unwrap();
    let (_, initial, _) = s.next_upload().unwrap();
    let file = dir.path().join("batch.txt");
    fs::write(
        &file,
        "otpauth://totp/One?secret=MY\notpauth://totp/Two?secret=OA",
    )
    .unwrap();
    assert_eq!(s.import_uri_list(&file).unwrap(), 2);
    assert_eq!(s.import_uri_list(&file).unwrap(), 0);
    fs::write(&file, "otpauth://totp/Three?secret=ME\ninvalid").unwrap();
    assert!(s.import_uri_list(&file).is_err());
    s.uploaded(initial).unwrap();
    let (_, batch, accounts) = s.next_upload().unwrap();
    assert_eq!(accounts.len(), 2);
    assert_eq!(s.restore_webdav(samples()).unwrap(), 6);
    s.lock();
    assert!(s.next_upload().is_none());
    open_password_vault(&mut s);
    assert_eq!(s.next_upload().unwrap().1, batch);
    s.uploaded(batch).unwrap();
    assert!(s.next_upload().is_none());
    s.configure_webdav(None).unwrap();
    s.lock();
    open_password_vault(&mut s);
    assert!(s.webdav.is_none());
    assert_eq!(s.accounts.len(), 8);
}

#[test]
fn restore_2faguard_v1_and_reject_damaged_backups() {
    // The public fixture uses the RFC 6238 seeds and was encrypted independently with libsodium.
    let fixture = include_bytes!("../tests/fixtures/public-2faguard-v1.2fabackup");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("renamed.backup");
    fs::write(&path, fixture).unwrap();
    let mut session = Session::at(Location::at(dir.path().join("local")).unwrap()).unwrap();
    open_password_vault(&mut session);
    let password = "示例🔑";
    assert_eq!(session.restore(&path, password).unwrap(), 3);
    assert_eq!(session.restore(&path, password).unwrap(), 0);
    session.lock();
    open_password_vault(&mut session);
    let [sha1, sha256, sha512] = &session.accounts[..] else {
        panic!("expected three accounts")
    };
    assert_eq!(
        (&*sha1.name, sha1.digits, sha1.period),
        ("未设置账户名", 6, 30)
    );
    assert_eq!(
        (&*sha256.issuer, &*sha256.name),
        ("示例", "reader@example.org")
    );
    assert_eq!(sha256.period, 60);
    assert_eq!(sha1.code(59), "287082");
    assert_eq!(sha256.code(119), "46119246");
    assert_eq!(sha512.code(59), "90693936");

    let saved = fs::read(&session.location.file).unwrap();
    assert!(session.restore(&path, "incorrect").is_err());
    let mut tampered = fixture.to_vec();
    *tampered.last_mut().unwrap() ^= 1;
    fs::write(&path, &tampered).unwrap();
    assert!(session.restore(&path, password).is_err());
    for size in [0, 15, 16, 31, 47, 63, 95] {
        fs::write(&path, &fixture[..size]).unwrap();
        assert!(session.restore(&path, password).is_err());
    }
    assert_eq!(session.accounts.len(), 3);
    assert_eq!(fs::read(&session.location.file).unwrap(), saved);
}

#[test]
fn stratum_encrypted_backup_restores_and_authenticates_before_merge() {
    // The fixture was encrypted with argon2-cffi and AESGCM using public RFC 6238 seeds.
    let fixture = include_bytes!("../tests/fixtures/public-stratum.stratum");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("renamed.backup");
    fs::write(&path, fixture).unwrap();
    let mut session = Session::at(Location::at(dir.path().join("local")).unwrap()).unwrap();
    open_password_vault(&mut session);
    let password = "示例🔑";
    assert_eq!(session.restore(&path, password).unwrap(), 3);
    assert_eq!(session.restore(&path, password).unwrap(), 0);
    session.lock();
    open_password_vault(&mut session);
    let [sha256, sha1, sha512] = &session.accounts[..] else {
        panic!("expected three accounts")
    };
    assert_eq!(
        (&*sha256.issuer, &*sha256.name),
        ("示例", "demo@example.org")
    );
    assert_eq!((sha256.copies, sha256.period), (7, 60));
    assert_eq!(sha1.name, "未设置账户名");
    assert_eq!(sha1.code(59), "287082");
    assert_eq!(sha256.code(119), "46119246");
    assert_eq!(sha512.code(59), "90693936");

    let saved = fs::read(&session.location.file).unwrap();
    assert!(session.restore(&path, "incorrect").is_err());
    let mut tampered = fixture.to_vec();
    *tampered.last_mut().unwrap() ^= 1;
    fs::write(&path, tampered).unwrap();
    assert!(session.restore(&path, password).is_err());
    for size in [16, 31, 43, 59] {
        fs::write(&path, &fixture[..size]).unwrap();
        assert!(session.restore(&path, password).is_err());
    }
    fs::write(&path, b"AuthenticatorPro").unwrap();
    assert!(
        session
            .restore(&path, password)
            .is_err_and(|e| e.contains("旧版"))
    );
    assert_eq!(fs::read(&session.location.file).unwrap(), saved);
}

#[test]
fn twofas_v4_restores_password_protected_and_plaintext_accounts() {
    // Independent PBKDF2/AESGCM fixture with public RFC 6238 seeds.
    let fixture = include_bytes!("../tests/fixtures/public-twofas-v4.2fas");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("renamed.backup");
    let mut session = Session::at(Location::at(dir.path().join("local")).unwrap()).unwrap();
    open_password_vault(&mut session);
    fs::write(&path, fixture).unwrap();
    let password = "示例🔑";
    assert_eq!(session.restore(&path, password).unwrap(), 2);
    assert_eq!(session.restore(&path, password).unwrap(), 0);
    session.lock();
    open_password_vault(&mut session);
    let [a, b] = &session.accounts[..] else {
        panic!("expected two accounts")
    };
    assert_eq!((&*a.issuer, &*a.name), ("示例服务", "reader@example.org"));
    assert_eq!(a.code(59), "287082");
    assert_eq!((&*b.issuer, &*b.name, b.period), ("Demo", "example", 60));
    assert_eq!(b.code(119), "46119246");
    let before = fs::read(&session.location.file).unwrap();
    assert!(session.restore(&path, "wrong").is_err());
    let clear = serde_json::json!({
        "name":"Public", "secret":"MY", "otp":{"account":"demo", "tokenType":"TOTP"}
    });
    for field in ["reference", "servicesEncrypted"] {
        let mut broken: serde_json::Value = serde_json::from_slice(fixture).unwrap();
        let mut changed = broken[field].as_str().unwrap().to_owned();
        changed.replace_range(..1, if changed.starts_with('A') { "B" } else { "A" });
        broken[field] = changed.into();
        broken["services"] = serde_json::json!([clear]);
        fs::write(&path, serde_json::to_vec(&broken).unwrap()).unwrap();
        assert!(session.restore(&path, password).is_err());
    }
    let mut plain = serde_json::json!({"schemaVersion":4, "services":[clear, {
        "name":"Counter", "secret":"OA", "otp":{"tokenType":"HOTP"}
    }]});
    fs::write(&path, serde_json::to_vec(&plain).unwrap()).unwrap();
    assert!(
        session
            .restore(&path, "")
            .is_err_and(|e| e.contains("第 2 个账户"))
    );
    plain["services"] = serde_json::json!([clear]);
    plain["schemaVersion"] = 5.into();
    fs::write(&path, serde_json::to_vec(&plain).unwrap()).unwrap();
    assert!(session.restore(&path, "").is_err());
    plain["schemaVersion"] = 4.into();
    fs::write(&path, format!("\u{feff}  {plain}")).unwrap();
    assert!(session.restore(&path, password).is_err());
    assert_eq!(fs::read(&session.location.file).unwrap(), before);
    assert_eq!(session.restore(&path, "").unwrap(), 1);
}

#[test]
fn restore_portable_backup_to_windows_user_preserves_ranking() {
    let dir = tempfile::tempdir().unwrap();
    let start = || Location::at(dir.path().join("local")).and_then(Session::at);
    let backup = dir.path().join("backup.twinkey");
    let password = "backup test passphrase";
    let mut items = samples();
    items[3].copies = 9;
    let first_id = items[3].id;
    vault::write(
        &backup,
        &vault::Key::create(password).unwrap(),
        &items,
        true,
    )
    .unwrap();
    let mut s = start().unwrap();
    assert!(s.restore(&backup, password).is_err());
    assert!(!s.location.file.exists());
    open_password_vault(&mut s);
    assert!(s.restore(&backup, "incorrect").is_err());
    assert!(s.accounts.is_empty());
    assert_eq!(s.restore(&backup, password).unwrap(), items.len());
    assert_eq!(s.accounts[0].id, first_id);
    drop(s);
    let mut reopened = start().unwrap();
    assert!(matches!(reopened.mode, crate::session::Mode::Locked));
    open_password_vault(&mut reopened);
    assert_eq!(
        (reopened.accounts[0].id, reopened.accounts[0].copies),
        (first_id, 9)
    );
}

#[test]
fn new_vault_uses_a_separate_file_and_rejects_retired_formats() {
    let dir = tempfile::tempdir().unwrap();
    let previous = dir.path().join("vault.twinkey");
    let old = b"TWINKEY2\0example";
    fs::write(&previous, old).unwrap();
    let mut s = Session::at(Location::at(dir.path().into()).unwrap()).unwrap();
    assert_eq!(vault::inspect(&s.location.file).unwrap(), LocalFile::New);
    open_password_vault(&mut s);
    assert_eq!(fs::read(previous).unwrap(), old);
    s.lock();
    for retired in [b"TWINKEY1".as_slice(), old, b"TWINKEY2\x01", b"TWINKEY3\0"] {
        fs::write(&s.location.file, retired).unwrap();
        assert!(vault::inspect(&s.location.file).is_err());
        assert!(s.setup_password().is_err());
        assert_eq!(fs::read(&s.location.file).unwrap(), retired);
    }
}

#[test]
fn hello_vault_requires_its_original_signing_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::at(Location::at(dir.path().into()).unwrap()).unwrap();
    let challenge = [7u8; 32];
    let signed = |value| HelloProof {
        challenge,
        entropy: zeroize::Zeroizing::new([value; 32]),
    };
    s.finish_hello(None, signed(11)).unwrap();
    s.mutate(|list| {
        *list = samples();
        Ok(())
    })
    .unwrap();
    s.lock();
    let format = LocalFile::Hello(challenge);
    assert_eq!(vault::inspect(&s.location.file).unwrap(), format);
    assert_eq!(s.begin_unlock().unwrap(), format);
    assert!(s.setup_password().is_err());
    assert!(s.unlock_password(LOCAL_PASSWORD, None).is_err());
    assert!(s.finish_hello(None, signed(11)).is_err());
    assert!(s.finish_hello(Some(challenge), signed(12)).is_err());
    assert!(s.accounts.is_empty());
    s.finish_hello(Some(challenge), signed(11)).unwrap();
    assert_eq!(s.accounts.len(), 6);
}

#[test]
fn password_vault_unlocks_directly_after_lock_timeout_and_restart() {
    let password = "123456";
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::at(Location::at(dir.path().into()).unwrap()).unwrap();
    s.setup_password().unwrap();
    assert!(s.unlock_password("short", Some("short")).is_err());
    assert!(s.unlock_password(password, Some("mismatch")).is_err());
    assert!(vault::validate_backup_password(password).is_err());
    assert!(!s.location.file.exists());
    s.unlock_password(password, Some(password)).unwrap();
    s.mutate(|list| {
        *list = samples();
        Ok(())
    })
    .unwrap();
    let sealed = fs::read(&s.location.file).unwrap();
    let format = vault::inspect(&s.location.file).unwrap();
    assert!(matches!(format, LocalFile::Password(_)));
    s.lock();
    assert!(
        s.finish_hello(
            None,
            HelloProof {
                challenge: [1; 32],
                entropy: zeroize::Zeroizing::new([2; 32])
            }
        )
        .is_err()
    );
    assert_eq!(s.begin_unlock().unwrap(), format);
    assert!(s.mutate(|_| Ok(())).is_err());
    assert!(s.unlock_password("incorrect passphrase", None).is_err());
    assert!(s.accounts.is_empty());
    assert_eq!(fs::read(&s.location.file).unwrap(), sealed);
    s.unlock_password(password, None).unwrap();
    assert_eq!(s.accounts.len(), 6);
    s.active -= std::time::Duration::from_secs(301);
    assert!(s.idle());
    s.lock();
    assert_eq!(s.begin_unlock().unwrap(), format);
    s.unlock_password(password, None).unwrap();
    drop(s);
    let mut reopened = Session::at(Location::at(dir.path().into()).unwrap()).unwrap();
    assert_eq!(reopened.begin_unlock().unwrap(), format);
    reopened.unlock_password(password, None).unwrap();
    assert_eq!(reopened.accounts.len(), 6);
}

#[test]
fn new_windows_vault_waits_for_password_and_times_out() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::at(Location::at(dir.path().into()).unwrap()).unwrap();
    s.setup_password().unwrap();
    assert!(!s.location.file.exists());
    s.active -= std::time::Duration::from_secs(301);
    assert!(
        s.unlock_password(LOCAL_PASSWORD, Some(LOCAL_PASSWORD))
            .is_err()
    );
    assert!(matches!(s.mode, crate::session::Mode::Locked));
    assert!(!s.location.file.exists());
}

pub(crate) fn samples() -> Vec<Account> {
    ["GitHub", "Google", "Microsoft", "Figma", "Linear", "Notion"]
        .into_iter()
        .enumerate()
        .map(|(index, service)| {
            let demo_secret =
                BASE32_NOPAD.encode(format!("TwinKey public example {index}").as_bytes());
            let name = [
                "studio-demo",
                "demo@example.com",
                "work@example.com",
                "design@example.com",
                "demo@studio.example",
                "team@example.com",
            ][index];
            let mut account =
                Account::manual(service, name, &demo_secret, Hash::SHA1, 6, 30).unwrap();
            account.favorite = index == 0 || index == 3;
            account
        })
        .collect()
}
