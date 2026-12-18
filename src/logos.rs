use nsh_core::element::ImageSrc;
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
use twinkey_core::icon::{ICON_SIDE as SIDE, render_svg as render};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

const ICONIFY: &str = "https://api.iconify.design";
const THESVG: &str = "https://thesvg.org";
const CATALOGS: [&str; 4] = ["logos", "thesvg", "simple-icons", "arcticons"];
const WEEK: Duration = Duration::from_secs(7 * 86400);
const RETRY: Duration = Duration::from_secs(90);
const LIMIT: usize = 512 * 1024;
const CACHED_SVG_LIMIT: usize = LIMIT + 512; // Allow room for the source comment.
const THESVG_REGISTRY_LIMIT: usize = 4 * 1024 * 1024;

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
                            .provider(if cfg!(windows) {
                                TlsProvider::NativeTls
                            } else {
                                TlsProvider::Rustls
                            })
                            .root_certs(RootCerts::PlatformVerifier)
                            .build(),
                    )
                    .timeout_global(Some(Duration::from_secs(6)))
                    .max_redirects(0)
                    .build()
                    .new_agent();
                let mut catalogs = CATALOGS.map(Catalog::new);
                for key in requests {
                    let pixels = load(&dir, &key, &mut catalogs, |url, limit| {
                        fetch(&agent, url, limit)
                    });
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

#[derive(Deserialize)]
struct TheSvgRegistry {
    icons: Vec<TheSvgIcon>,
}

#[derive(Deserialize)]
struct TheSvgIcon {
    slug: String,
    title: Option<String>,
    #[serde(default)]
    aliases: Vec<String>,
}

fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn parse_thesvg(data: &[u8]) -> Option<HashMap<String, String>> {
    let mut registry: TheSvgRegistry = serde_json::from_slice(data).ok()?;
    registry.icons.retain(|icon| valid_slug(&icon.slug));
    // A title can also be another icon's alias. Prefer slugs, then titles, then aliases.
    let mut names = HashMap::new();
    for icon in &registry.icons {
        for alias in &icon.aliases {
            if let Some(key) = brand_key(alias) {
                names.entry(key).or_insert_with(|| icon.slug.clone());
            }
        }
    }
    for icon in &registry.icons {
        if let Some(key) = icon.title.as_deref().and_then(brand_key) {
            names.insert(key, icon.slug.clone());
        }
    }
    for icon in registry.icons {
        names.insert(compact(&icon.slug), icon.slug);
    }
    (!names.is_empty()).then_some(names)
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
        if self.prefix == "thesvg" {
            return parse_thesvg(data);
        }
        let list: Collection = serde_json::from_slice(data).ok()?;
        if list.prefix != self.prefix {
            return None;
        }
        let mut names = HashMap::new();
        for slug in list
            .uncategorized
            .into_iter()
            .chain(list.categories.into_values().flatten())
        {
            if valid_slug(&slug) {
                names.insert(compact(&slug), slug);
            }
        }
        for (alias, slug) in list.aliases {
            if valid_slug(&alias) && valid_slug(&slug) {
                names.entry(compact(&alias)).or_insert(slug);
            }
        }
        (!names.is_empty()).then_some(names)
    }

    fn update(&mut self, dir: &Path, fetch: &mut impl FnMut(&str, usize) -> Option<Vec<u8>>) {
        if Instant::now() < self.refresh {
            return;
        }
        let (url, limit) = match self.prefix {
            "thesvg" => (format!("{THESVG}/api/registry.json"), THESVG_REGISTRY_LIMIT),
            prefix => (format!("{ICONIFY}/collection?prefix={prefix}"), LIMIT),
        };
        let path = dir.join(format!("{}.json", self.prefix));
        let age = path
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok()?.elapsed().ok());
        if self.names.is_empty()
            && let Some(names) = read(&path, limit).and_then(|bytes| self.parse(&bytes))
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
        if let Some(bytes) = fetch(&url, limit)
            && let Some(names) = self.parse(&bytes)
        {
            self.names = names;
            self.refresh = Instant::now() + WEEK;
            let _ = store(&path, &bytes);
        }
    }
}

fn read(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() <= limit).then_some(data)
}

fn store(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(data)?;
    file.persist(path)?;
    Ok(())
}

fn fetch(agent: &ureq::Agent, url: &str, limit: usize) -> Option<Vec<u8>> {
    let mut resp = agent.get(url).call().ok()?;
    if resp.status() != 200 {
        return None;
    }
    resp.body_mut()
        .with_config()
        .limit(limit as u64)
        .read_to_vec()
        .ok()
}

fn load(
    dir: &Path,
    key: &str,
    catalogs: &mut [Catalog],
    mut fetch: impl FnMut(&str, usize) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let path = dir.join(format!("brand-{key}.svg"));
    if let Some((pixels, _)) = read(&path, CACHED_SVG_LIMIT).and_then(|bytes| render(&bytes)) {
        return Some(pixels);
    }
    let mut best = None;
    for catalog in catalogs {
        catalog.update(dir, &mut fetch);
        let slug = if catalog.prefix == "logos" {
            catalog
                .names
                .get(&format!("{key}icon"))
                .or_else(|| catalog.names.get(key))
        } else {
            catalog.names.get(key)
        };
        let Some(slug) = slug else { continue };
        let url = match catalog.prefix {
            "thesvg" => format!("{THESVG}/icons/{slug}/default.svg"),
            prefix => format!("{ICONIFY}/{prefix}/{slug}.svg?height={SIDE}"),
        };
        if let Some(bytes) = fetch(&url, LIMIT)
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
        "thesvg" => "theSVG, https://thesvg.org (see individual brand licenses)",
        "arcticons" => {
            "Arcticons by Donnnno and contributors, https://github.com/Arcticons-Team/Arcticons (CC BY-SA 4.0, https://creativecommons.org/licenses/by-sa/4.0/)"
        }
        "simple-icons" => "Simple Icons, https://simpleicons.org (see individual brand licenses)",
        _ => "SVG Logos by Gil Barbara and contributors, https://github.com/gilbarbara/logos",
    };
    // Some registry slugs contain consecutive hyphens, which XML comments forbid.
    let url = url.replace("--", "-%2D");
    let _ = write!(bytes, "\n<!-- {source}. Source: {url} -->");
    let _ = store(&path, &bytes);
    Some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="red"/></svg>"#;

    #[test]
    fn thesvg_matches_only_valid_slugs_and_prefers_exact_names() {
        let registry = br#"{"icons":[
            {"slug":"twitter","title":"Twitter"},
            {"slug":"x","title":"X","aliases":["Twitter"]},
            {"slug":"k8s-ingress","title":"Ingress","aliases":["ing"]},
            {"slug":"ing-badge","title":"ING"},
            {"slug":"../private","title":"Private","aliases":["Personal"]},
            {"slug":"test?query","title":"Test"},
            {"slug":"bad#fragment","title":"Bad"}
        ]}"#;
        let names = parse_thesvg(registry).unwrap();
        assert_eq!(names["twitter"], "twitter");
        assert_eq!(names["ing"], "ing-badge");
        assert_eq!(names["k8singress"], "k8s-ingress");
        for key in ["private", "personal", "test", "bad"] {
            assert!(!names.contains_key(key));
        }
        assert!(parse_thesvg(br#"{"icons":[]}"#).is_none());
    }

    #[test]
    fn thesvg_uses_public_ids_and_reuses_registry_and_icon_offline() {
        let dir = tempfile::tempdir().unwrap();
        let mut catalogs = CATALOGS.map(Catalog::new);
        let pixels = load(
            dir.path(),
            "twofauth",
            &mut catalogs,
            |url, limit| match url {
                "https://api.iconify.design/collection?prefix=logos" => None,
                "https://thesvg.org/api/registry.json" => {
                    let mut data = br#"{"icons":[{
                        "slug":"2fauth", "title":"2FAuth", "aliases":["twofauth"],
                        "url":"https://example.org/", "variants":["default"]
                    }]}"#
                        .to_vec();
                    data.resize(LIMIT + 1, b' ');
                    assert!(limit >= data.len());
                    Some(data)
                }
                "https://thesvg.org/icons/2fauth/default.svg" => {
                    assert_eq!(limit, LIMIT);
                    Some(SVG.to_vec())
                }
                _ => panic!("unexpected request: {url}"),
            },
        )
        .unwrap();
        let cached = fs::read_to_string(dir.path().join("brand-twofauth.svg")).unwrap();
        assert!(cached.contains("Source: https://thesvg.org/icons/2fauth/default.svg"));

        let mut fresh = [Catalog::new("thesvg")];
        let offline = |url: &str, _| panic!("unexpected request: {url}");
        assert!(load(dir.path(), "privateissuer", &mut fresh, offline).is_none());
        assert_eq!(fresh[0].names["twofauth"], "2fauth");
        assert_eq!(
            load(dir.path(), "twofauth", &mut fresh, offline),
            Some(pixels)
        );
    }

    #[test]
    fn cached_source_comment_keeps_a_full_size_svg_readable() {
        let dir = tempfile::tempdir().unwrap();
        let mut catalogs = [Catalog::new("thesvg")];
        let pixels = load(dir.path(), "demobrand", &mut catalogs, |url, _| match url {
            "https://thesvg.org/api/registry.json" => {
                Some(br#"{"icons":[{"slug":"demo---brand"}]}"#.to_vec())
            }
            "https://thesvg.org/icons/demo---brand/default.svg" => {
                let mut svg = SVG.to_vec();
                svg.resize(LIMIT, b' ');
                Some(svg)
            }
            _ => panic!("unexpected request: {url}"),
        })
        .unwrap();
        assert_eq!(
            load(dir.path(), "demobrand", &mut [], |_, _| panic!(
                "cache miss"
            )),
            Some(pixels)
        );
    }

    #[test]
    fn invalid_thesvg_artwork_falls_back_to_iconify() {
        let dir = tempfile::tempdir().unwrap();
        let mut catalogs = CATALOGS.map(Catalog::new);
        let mut attempted = false;
        let pixels = load(dir.path(), "demo", &mut catalogs, |url, _| match url {
            "https://api.iconify.design/collection?prefix=logos" => None,
            "https://thesvg.org/api/registry.json" => {
                Some(br#"{"icons":[{"slug":"demo"}]}"#.to_vec())
            }
            "https://thesvg.org/icons/demo/default.svg" => {
                attempted = true;
                Some(b"not an svg".to_vec())
            }
            "https://api.iconify.design/collection?prefix=simple-icons" => {
                Some(br#"{"prefix":"simple-icons","uncategorized":["demo"]}"#.to_vec())
            }
            "https://api.iconify.design/simple-icons/demo.svg?height=96" => Some(SVG.to_vec()),
            _ => panic!("unexpected request: {url}"),
        });
        assert!(attempted && pixels.is_some());
        let cached = fs::read_to_string(dir.path().join("brand-demo.svg")).unwrap();
        assert!(cached.contains("Simple Icons"));
    }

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
        let pixels = load(dir.path(), "test", &mut [], |_, _| panic!("cache miss")).unwrap();
        assert_eq!(pixels.len(), (SIDE * SIDE * 4) as usize);
        assert_eq!(pixels[3], 0);
        let middle = (SIDE * SIDE / 2 * 4) as usize;
        assert_eq!(&pixels[middle..middle + 4], &[255, 0, 0, 255]);
        assert!(render(b"<html>service temporarily unavailable</html>").is_none());
    }
}
