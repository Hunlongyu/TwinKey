use crate::{session::Session, system_auth::HelloProof, tests::samples, vault::Location};
use data_encoding::HEXLOWER;
use std::sync::atomic::AtomicBool;
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
};
use twinkey_core::webdav::*;
use url::Url;

// Minimal collection serving actual HTTP requests, with one deliberately lost MOVE response.
#[derive(Default)]
struct Collection {
    created: bool,
    missing_parent_exception: Option<&'static str>,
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
        } else if !self.created
            && method == "GET"
            && let Some(exception) = self.missing_parent_exception
        {
            let xml = format!(
                r#"<d:error xmlns:d="DAV:" xmlns:s="http://ns.jianguoyun.com"><s:exception>{exception}</s:exception></d:error>"#
            );
            (409, xml.into_bytes())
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
                    assert!(name.ends_with(".upload"));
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
                    assert!(name.ends_with(".upload"));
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

fn serve_collection() -> (Config, Arc<Mutex<Collection>>, impl FnOnce()) {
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
    let config = Config::new(&format!("http://{address}/dav"), "user", "pass", "test1234").unwrap();
    (config, store, move || {
        drop(TcpStream::connect(address).unwrap());
        server.join().unwrap();
    })
}

#[test]
fn nutstore_missing_parent_allows_initial_backup_but_other_conflicts_do_not() {
    let (config, store, stop) = serve_collection();
    let cancelled = AtomicBool::new(false);
    let items = samples();
    store.lock().unwrap().missing_parent_exception = Some("Conflict");
    let error = upload(&config, [1; 16], &items).unwrap_err();
    assert!(error.contains("读取备份文件") && error.contains("HTTP 409"));
    assert!(!store.lock().unwrap().created);

    store.lock().unwrap().missing_parent_exception = Some("AncestorsNotFound");
    assert!(restore(&config, &cancelled).is_err());
    assert!(!store.lock().unwrap().created);
    upload(&config, [1; 16], &items).unwrap();
    assert_eq!(store.lock().unwrap().files.len(), 2);
    assert_eq!(restore(&config, &cancelled).unwrap().len(), items.len());
    stop();
}

#[test]
fn incremental_backup_survives_restart_and_restores_atomically() {
    let (config, store, stop) = serve_collection();
    let dir = tempfile::tempdir().unwrap();
    assert!(restore(&config, &AtomicBool::new(false)).is_err());
    assert!(!store.lock().unwrap().created);
    let open = |name| {
        let mut s = Session::at(Location::at(dir.path().join(name)).unwrap()).unwrap();
        let challenge = [1; 32];
        let saved = match s.begin_unlock().unwrap() {
            crate::vault::LocalFile::New => None,
            crate::vault::LocalFile::Hello(saved) => Some(saved),
            _ => panic!("expected a Hello vault"),
        };
        s.finish_hello(
            saved,
            HelloProof {
                challenge,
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
    // A change after the original batch was uploaded must survive a fresh restore,
    // then removing the icon must override its older batch in any listing order.
    let icon = twinkey_core::icon::CustomIcon::from_bytes(br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#).unwrap();
    for custom in [Some(icon), None] {
        local
            .mutate(|rows| {
                rows.iter_mut()
                    .find(|a| a.id == items[0].id)
                    .unwrap()
                    .icon
                    .set(custom.clone());
                Ok(())
            })
            .unwrap();
        let (cfg, id, batch) = local.next_upload().unwrap();
        assert_eq!(batch.len(), 1);
        upload(&cfg, id, &batch).unwrap();
        local.uploaded(id).unwrap();
        let archive = restore(&config, &cancelled).unwrap();
        assert!(
            archive
                .iter()
                .find(|a| a.same_token(&items[0]))
                .unwrap()
                .icon
                .custom
                == custom
        );
        assert_eq!(second.restore_webdav(archive).unwrap(), 0);
        assert!(
            second
                .accounts
                .iter()
                .find(|a| a.same_token(&items[0]))
                .unwrap()
                .icon
                .custom
                == custom
        );
        assert!(second.next_upload().is_none());
    }
    let wrong = Config::new(&config.directory, "user", "pass", "test1234X").unwrap();
    assert!(upload(&wrong, [0; 16], &items).is_err());
    assert!(restore(&wrong, &cancelled).is_err());
    let wrong = Config::new(&config.directory, "user", "passX", "test1234").unwrap();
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
    stop();
}
