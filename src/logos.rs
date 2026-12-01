use nsh_core::element::ImageSrc;
use resvg::{tiny_skia, usvg};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

const API: &str = "https://api.iconify.design";
const WEEK: Duration = Duration::from_secs(7 * 86400);
const RETRY: Duration = Duration::from_secs(90);
const LIMIT: usize = 512 * 1024;
const SIDE: u32 = 96;

// Only keys present in the public catalog can become part of a network request.
pub fn brand_key(issuer: &str) -> Option<String> {
    let name = issuer.trim().to_lowercase();
    let name = match name.as_str() {
        "微软"
        | "office 365"
        | "microsoft 365"
        | "microsoft account"
        | "live.com"
        | "outlook.com"
        | "login.microsoftonline.com" => "microsoft",
        "谷歌" | "google workspace" | "gmail.com" => "google",
        "苹果" | "apple id" | "icloud.com" => "apple",
        "亚马逊云" | "amazon web services" | "aws.amazon.com" => "aws",
        "阿里云" => "alibabacloud",
        "腾讯云" => "tencentcloud",
        "github enterprise" => "github",
        "gitlab.com" | "gitlab enterprise" => "gitlab",
        "steamcommunity.com" | "steampowered.com" => "steam",
        "office.com" | "microsoftonline.com" => "microsoft",
        "百度" => "baidu",
        "哔哩哔哩" | "b站" => "bilibili",
        "支付宝" => "alipay",
        "微信" => "wechat",
        "京东" => "jd",
        other => other,
    };
    if name.contains('@') {
        return None;
    }
    let url;
    let mut brand = name;
    if name.contains('.') || name.contains("://") {
        url = if name.starts_with("https://") || name.starts_with("http://") {
            url::Url::parse(name).ok()?
        } else if name.contains("://") {
            return None;
        } else {
            url::Url::parse(&format!("https://{name}")).ok()?
        };
        let host = url.domain()?;
        let tail = host.strip_prefix("www.").unwrap_or(host);
        let tail = tail
            .strip_suffix(".co.uk")
            .or_else(|| tail.strip_suffix(".com.cn"))
            .or_else(|| tail.rsplit_once('.').map(|(base, _)| base))?;
        brand = tail.rsplit('.').next()?;
    }
    if !brand
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || " -_+".contains(c))
    {
        return None;
    }
    let key = compact(brand);
    (!key.is_empty() && key.len() <= 80).then_some(key)
}

fn compact(label: &str) -> String {
    label.chars().filter(char::is_ascii_alphanumeric).collect()
}

enum State {
    Pending,
    Ready(ImageSrc),
    Retry(Instant),
}

pub struct Logos {
    jobs: Sender<String>,
    results: Receiver<(String, Option<Vec<u8>>)>,
    states: HashMap<String, State>,
}

impl Logos {
    pub fn new(dir: PathBuf) -> Self {
        let (jobs, requests) = mpsc::channel::<String>();
        let (results, received) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("brand-icons".into())
            .spawn(move || {
                let agent = ureq::Agent::config_builder()
                    .tls_config(
                        TlsConfig::builder()
                            .provider(TlsProvider::NativeTls)
                            .root_certs(RootCerts::PlatformVerifier)
                            .build(),
                    )
                    .timeout_global(Some(Duration::from_secs(6)))
                    .max_redirects(0)
                    .build()
                    .new_agent();
                let mut catalogs = [
                    Catalog::new("logos"),
                    Catalog::new("simple-icons"),
                    Catalog::new("arcticons"),
                ];
                for key in requests {
                    let pixels = load(&dir, &key, &mut catalogs, &agent);
                    if results.send((key, pixels)).is_err() {
                        break;
                    }
                }
            });
        Self {
            jobs,
            results: received,
            states: HashMap::new(),
        }
    }

    pub fn image(&mut self, key: &str) -> Option<ImageSrc> {
        match self.states.get(key) {
            Some(State::Ready(src)) => return Some(src.clone()),
            Some(State::Pending) => return None,
            Some(State::Retry(at)) if Instant::now() < *at => return None,
            _ => {}
        }
        if self.jobs.send(key.to_owned()).is_ok() {
            self.states.insert(key.to_owned(), State::Pending);
        }
        None
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        for (key, pixels) in self.results.try_iter() {
            let state = match pixels {
                Some(data) => {
                    changed = true;
                    State::Ready(ImageSrc::rgba(SIDE, SIDE, data))
                }
                None => State::Retry(Instant::now() + RETRY),
            };
            self.states.insert(key, state);
        }
        changed
    }
}

#[derive(Deserialize)]
struct Collection {
    prefix: String,
    #[serde(default)]
    uncategorized: Vec<String>,
    #[serde(default)]
    categories: HashMap<String, Vec<String>>,
    #[serde(default)]
    aliases: HashMap<String, String>,
}

struct Catalog {
    prefix: &'static str,
    names: HashMap<String, String>,
    refresh: Instant,
}

impl Catalog {
    fn new(prefix: &'static str) -> Self {
        Self {
            prefix,
            names: HashMap::new(),
            refresh: Instant::now(),
        }
    }

    fn parse(&self, data: &[u8]) -> Option<HashMap<String, String>> {
        let list: Collection = serde_json::from_slice(data).ok()?;
        if list.prefix != self.prefix {
            return None;
        }
        let valid = |s: &str| {
            !s.is_empty()
                && s.len() <= 100
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        let mut names = HashMap::new();
        for slug in list
            .uncategorized
            .into_iter()
            .chain(list.categories.into_values().flatten())
        {
            if valid(&slug) {
                names.insert(compact(&slug), slug);
            }
        }
        for (alias, slug) in list.aliases {
            if valid(&alias) && valid(&slug) {
                names.entry(compact(&alias)).or_insert(slug);
            }
        }
        (!names.is_empty()).then_some(names)
    }

    fn update(&mut self, dir: &Path, agent: &ureq::Agent) {
        if Instant::now() < self.refresh {
            return;
        }
        let path = dir.join(format!("{}.json", self.prefix));
        let age = path
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok()?.elapsed().ok());
        if self.names.is_empty()
            && let Some(names) = read(&path).and_then(|bytes| self.parse(&bytes))
        {
            self.names = names;
        }
        if !self.names.is_empty()
            && let Some(age) = age.filter(|t| *t < WEEK)
        {
            self.refresh = Instant::now() + (WEEK - age);
            return;
        }
        self.refresh = Instant::now() + RETRY;
        if let Some(bytes) = fetch(agent, &format!("{API}/collection?prefix={}", self.prefix))
            && let Some(names) = self.parse(&bytes)
        {
            self.names = names;
            self.refresh = Instant::now() + WEEK;
            let _ = store(&path, &bytes);
        }
    }
}

fn read(path: &Path) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() <= LIMIT).then_some(data)
}

fn store(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(data)?;
    file.persist(path)?;
    Ok(())
}

fn fetch(agent: &ureq::Agent, url: &str) -> Option<Vec<u8>> {
    let mut resp = agent.get(url).call().ok()?;
    if resp.status() != 200 {
        return None;
    }
    resp.body_mut()
        .with_config()
        .limit(LIMIT as u64)
        .read_to_vec()
        .ok()
}

fn render(svg: &[u8]) -> Option<(Vec<u8>, bool)> {
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(|_, _, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(std::str::from_utf8(svg).ok()?, &options).ok()?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let side = SIDE as f32;
    let scale = side / w.max(h);
    let transform = tiny_skia::Transform::from_row(
        scale,
        0.,
        0.,
        scale,
        (side - w * scale) / 2.,
        (side - h * scale) / 2.,
    );
    let mut pixmap = tiny_skia::Pixmap::new(SIDE, SIDE)?;
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    if !pixmap.pixels().iter().any(|p| p.alpha() > 0) {
        return None;
    }
    Some((pixmap.take_demultiplied(), w > 2.3 * h))
}

fn load(dir: &Path, key: &str, catalogs: &mut [Catalog], agent: &ureq::Agent) -> Option<Vec<u8>> {
    let path = dir.join(format!("brand-{key}.svg"));
    if let Some((pixels, _)) = read(&path).and_then(|bytes| render(&bytes)) {
        return Some(pixels);
    }
    let mut best = None;
    for catalog in catalogs {
        catalog.update(dir, agent);
        let slug = if catalog.prefix == "logos" {
            catalog
                .names
                .get(&format!("{key}icon"))
                .or_else(|| catalog.names.get(key))
        } else {
            catalog.names.get(key)
        };
        let Some(slug) = slug else { continue };
        let url = format!("{API}/{}/{slug}.svg?height={SIDE}", catalog.prefix);
        if let Some(bytes) = fetch(agent, &url)
            && let Some((pixels, wide)) = render(&bytes)
        {
            best = Some((bytes, pixels, catalog.prefix, url));
            if !wide {
                break;
            }
        }
    }
    let (mut bytes, pixels, prefix, url) = best?;
    // Keep provenance with the downloaded artwork, including in single-EXE installs.
    let source = match prefix {
        "arcticons" => {
            "Arcticons by Donnnno and contributors, https://github.com/Arcticons-Team/Arcticons (CC BY-SA 4.0, https://creativecommons.org/licenses/by-sa/4.0/)"
        }
        "simple-icons" => "Simple Icons, https://simpleicons.org (see individual brand licenses)",
        _ => "SVG Logos by Gil Barbara and contributors, https://github.com/gilbarbara/logos",
    };
    let _ = write!(bytes, "\n<!-- {source}. Source: {url} -->");
    let _ = store(&path, &bytes);
    Some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_service_names_without_using_account_identifiers() {
        for (issuer, key) in [
            ("GitLab", "gitlab"),
            ("https://accounts.google.com/signin", "google"),
            ("Microsoft 365", "microsoft"),
            ("阿里云", "alibabacloud"),
            ("bitwarden.com", "bitwarden"),
            ("GitHub Enterprise", "github"),
        ] {
            assert_eq!(brand_key(issuer).as_deref(), Some(key));
        }
        assert_eq!(brand_key("private@example.org"), None);
        assert_eq!(brand_key("otpauth://totp/test?secret=abc"), None);
    }

    #[test]
    fn match_only_public_catalog_names_and_aliases() {
        let index = Catalog::new("logos").parse(br#"{"prefix":"logos","uncategorized":["google-icon"],
            "categories":{"web":["gitlab-icon"]},"aliases":{"g-suite":"google-icon","bad":"../local"}}"#).unwrap();
        assert_eq!(index["gsuite"], "google-icon");
        assert_eq!(index["gitlabicon"], "gitlab-icon");
        assert!(!index.contains_key("bad"));
    }

    #[test]
    fn cached_svg_renders_without_network_or_catalogs() {
        let dir = tempfile::tempdir().unwrap();
        store(&dir.path().join("brand-test.svg"),
            br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 5"><rect width="10" height="5" fill="red"/></svg>"#).unwrap();
        let pixels = load(
            dir.path(),
            "test",
            &mut [],
            &ureq::Agent::new_with_defaults(),
        )
        .unwrap();
        assert_eq!(pixels.len(), (SIDE * SIDE * 4) as usize);
        assert_eq!(pixels[3], 0);
        let middle = (SIDE * SIDE / 2 * 4) as usize;
        assert_eq!(&pixels[middle..middle + 4], &[255, 0, 0, 255]);
        assert!(render(b"<html>service temporarily unavailable</html>").is_none());
    }
}
