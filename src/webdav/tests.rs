use super::*;
use crate::{account::samples, session::Session, system_auth::Binding, vault::Location};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
};

// Minimal collection serving actual HTTP requests, with one deliberately lost MOVE response.
#[derive(Default)]
struct Collection {
    created: bool,
    files: BTreeMap<String, Vec<u8>>,
    drop_next_move: bool,
}

impl Collection {
    fn serve(&mut self, mut stream: TcpStream) -> bool {
        let mut input = BufReader::new(&stream);
        let mut start = String::new();
        if input.read_line(&mut start).unwrap() == 0 {
            return false;
        }
        let mut request = start.split_whitespace();
        let method = request.next().unwrap();
        let name = request
            .next()
            .unwrap()
            .strip_prefix("/dav/TwinKey/")
            .unwrap();
        let mut headers = BTreeMap::new();
        for line in input.by_ref().lines() {
            let line = line.unwrap();
            if line.is_empty() {
                break;
            }
            let (key, value) = line.split_once(':').unwrap();
            headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
        }
        let len = headers
            .get("content-length")
            .map_or(0, |s| s.parse().unwrap());
        let mut data = vec![0; len];
        input.read_exact(&mut data).unwrap();
        let (status, body) = if headers.get("authorization").map(String::as_str)
            != Some("Basic dXNlcjpwYXNz")
        {
            (401, vec![])
        } else if method == "MKCOL" {
            assert!(name.is_empty());
            if std::mem::replace(&mut self.created, true) {
                (405, vec![])
            } else {
                (201, vec![])
            }
        } else if !self.created {
            (404, vec![])
        } else {
            match method {
                "GET" => self
                    .files
                    .get(name)
                    .map_or((404, vec![]), |v| (200, v.clone())),
                "PUT" => {
                    assert_eq!(headers["if-none-match"], "*");
                    if self.files.contains_key(name) {
                        (412, vec![])
                    } else {
                        self.files.insert(name.into(), data);
                        (201, vec![])
                    }
                }
                "MOVE" => {
                    assert_eq!(headers["overwrite"], "F");
                    let destination = Url::parse(&headers["destination"]).unwrap();
                    let filename = destination.path().strip_prefix("/dav/TwinKey/").unwrap();
                    if self.files.contains_key(filename) {
                        (412, vec![])
                    } else {
                        let contents = self.files.remove(name).unwrap();
                        self.files.insert(filename.into(), contents);
                        if std::mem::take(&mut self.drop_next_move) {
                            return true;
                        }
                        (201, vec![])
                    }
                }
                "DELETE" => {
                    assert!(name.ends_with(".part"));
                    self.files.remove(name);
                    (204, vec![])
                }
                "PROPFIND" => {
                    assert_eq!(headers["depth"], "1");
                    let mut xml = String::from(r#"<D:multistatus xmlns:D="DAV:">"#);
                    for name in std::iter::once("").chain(self.files.keys().map(String::as_str)) {
                        xml.push_str(&format!(
                            "<D:response><D:href>/dav/TwinKey/{name}</D:href></D:response>"
                        ));
                    }
                    xml.push_str("</D:multistatus>");
                    (207, xml.into_bytes())
                }
                other => panic!("unexpected method {other}"),
            }
        };
        write!(
            stream,
            "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(&body).unwrap();
        true
    }
}

#[test]
fn incremental_backup_survives_restart_and_restores_atomically() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let store = Arc::new(Mutex::new(Collection::default()));
    let shared = store.clone();
    let server = thread::spawn(move || {
        for stream in listener.incoming() {
            if !shared.lock().unwrap().serve(stream.unwrap()) {
                break;
            }
        }
    });
    let config = Config::new(
        &format!("http://{address}/dav"),
        "user",
        "pass",
        "a portable backup password",
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    assert!(restore(&config, &AtomicBool::new(false)).is_err());
    assert!(!store.lock().unwrap().created);
    let open = |name| {
        let mut s = Session::at(Location::at(dir.path().join(name)).unwrap()).unwrap();
        s.finish_unlock(
            vault::inspect(&s.location.file).unwrap(),
            Binding::Hello {
                challenge: [1; 32],
                entropy: zeroize::Zeroizing::new([2; 32]),
            },
        )
        .unwrap();
        s
    };
    let mut local = open("first");
    let items = samples();
    local
        .mutate(|a| {
            a.push(items[0].clone());
            Ok(())
        })
        .unwrap();
    assert!(local.next_upload().is_none());
    local.configure_webdav(Some(config.clone())).unwrap();
    let (cfg, first, accounts) = local.next_upload().unwrap();
    upload(&cfg, first, &accounts).unwrap();
    local.uploaded(first).unwrap();
    let initial = store.lock().unwrap().files.clone();
    assert_eq!(initial.len(), 2);

    local.copy_with(items[0].id, |_| Ok(None)).unwrap();
    assert!(local.next_upload().is_none());
    local
        .mutate(|a| {
            a.push(items[1].clone());
            Ok(())
        })
        .unwrap();
    let (cfg, next, accounts) = local.next_upload().unwrap();
    assert_eq!(accounts.len(), 1);
    assert!(accounts[0].same_token(&items[1]));
    store.lock().unwrap().drop_next_move = true;
    assert!(upload(&cfg, next, &accounts).is_err());
    drop(local);
    let mut local = open("first");
    let (cfg, retry, accounts) = local.next_upload().unwrap();
    assert_eq!(retry, next);
    upload(&cfg, retry, &accounts).unwrap();
    local.uploaded(retry).unwrap();
    assert!(local.next_upload().is_none());
    {
        let remote = store.lock().unwrap();
        assert_eq!(remote.files.len(), 3);
        for (name, data) in initial {
            assert_eq!(remote.files[&name], data);
        }
        for data in remote.files.values() {
            assert!(data.starts_with(b"TWINKEY1"));
            assert!(!data.windows(6).any(|v| v == b"GitHub"));
        }
    }
    let mut second = open("second");
    let cancelled = AtomicBool::new(false);
    assert_eq!(
        second
            .restore_webdav(restore(&config, &cancelled).unwrap())
            .unwrap(),
        2
    );
    assert_eq!(
        second
            .restore_webdav(restore(&config, &cancelled).unwrap())
            .unwrap(),
        0
    );
    assert!(
        second
            .accounts
            .iter()
            .all(|a| items[..2].iter().any(|b| a.same_token(b)))
    );
    let mut wrong = config.clone();
    wrong.backup_password.push('X');
    assert!(upload(&wrong, [0; 16], &items).is_err());
    assert!(restore(&wrong, &cancelled).is_err());
    wrong.password.push('X');
    assert!(
        restore(&wrong, &cancelled)
            .err()
            .unwrap()
            .contains("拒绝访问")
    );
    let name = format!("twinkey-{}.twinkey", HEXLOWER.encode(&next));
    *store
        .lock()
        .unwrap()
        .files
        .get_mut(&name)
        .unwrap()
        .last_mut()
        .unwrap() ^= 1;
    let mut empty = open("empty");
    assert!(
        restore(&config, &cancelled)
            .and_then(|a| empty.restore_webdav(a))
            .is_err()
    );
    assert!(empty.accounts.is_empty());
    drop(TcpStream::connect(address).unwrap());
    server.join().unwrap();
}

#[test]
fn accepts_only_direct_batch_files_and_safe_directory_addresses() {
    let base = "https://host/dav/";
    let name = "twinkey-0123456789abcdef0123456789abcdef.twinkey";
    let mut xml = String::from(r#"<multistatus xmlns="DAV:">"#);
    for href in [
        format!("/dav/{name}"),
        format!("https://other/dav/{name}"),
        format!("sub/{name}"),
        "../elsewhere".into(),
        KEY_FILE.into(),
    ] {
        xml.push_str(&format!("<response><href>{href}</href></response>"));
    }
    xml.push_str("</multistatus>");
    assert_eq!(
        list_backup_files(base, &xml).unwrap(),
        BTreeSet::from([KEY_FILE.into(), name.into()])
    );
    assert!(list_backup_files(base, "<html/>").is_err());
    for addr in [
        "https://user:pass@host/dav",
        "http://example.com",
        "file:///tmp",
        "https://host/dav?token=secret",
    ] {
        assert!(Config::new(addr, "", "", "1234567890").is_err());
    }
}

#[test]
fn appends_one_backup_directory_to_the_given_service_address() {
    for (address, expected) in [
        ("https://host", "https://host/TwinKey/"),
        ("https://host/dav", "https://host/dav/TwinKey/"),
        ("https://host/dav/", "https://host/dav/TwinKey/"),
        ("https://host/dav/TwinKey", "https://host/dav/TwinKey/"),
        ("https://host/dav/TwinKey/", "https://host/dav/TwinKey/"),
        (
            "https://host/user%20files/dav",
            "https://host/user%20files/dav/TwinKey/",
        ),
    ] {
        assert_eq!(
            Config::new(address, "", "", "test password")
                .unwrap()
                .directory,
            expected
        );
    }
}
