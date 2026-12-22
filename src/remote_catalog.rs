use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::Deserialize;
use std::{collections::HashMap, fs, io::Read, path::Path, sync::mpsc};

const URL: &str = "https://raw.githubusercontent.com/nobodyttk/VIse-Manager-Catalog/main/catalog.json";
const EMBEDDED: &[u8] = include_bytes!("libertycity_catalog.json");
const MAX_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
pub struct Entry {
    id: String,
    name: String,
    #[serde(default)]
    images: Vec<String>,
    pub description: String,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub controls: Vec<String>,
    #[serde(default)]
    pub installation: Vec<String>,
    #[serde(default)]
    pub requirements: Vec<String>,
    #[serde(default)]
    pub compatibility: Vec<String>,
    #[serde(default)]
    pub configuration: Vec<String>,
    #[serde(default)]
    pub credits: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Default)]
pub struct Catalog {
    entries: HashMap<String, Entry>,
    names: HashMap<String, Option<String>>,
    package_keys: HashMap<String, Option<String>>,
}

impl Catalog {
    pub fn find(&self, id: Option<&str>, title: &str) -> Option<&Entry> {
        if let Some(entry) = id.and_then(|id| self.entries.get(id)) {
            return Some(entry);
        }
        let name = title.trim();
        if let Some(id) = self.names.get(&name.to_ascii_lowercase()) {
            return self.entries.get(id.as_ref()?);
        }

        let key = libertycity_package_key(name)?.to_ascii_lowercase();
        self.entries.get(self.package_keys.get(&key)?.as_ref()?)
    }
}

impl Entry {
    pub fn title(&self) -> &str {
        self.name.trim()
    }
}

fn index_key(index: &mut HashMap<String, Option<String>>, key: &str, id: &str) {
    index.entry(key.to_ascii_lowercase())
        .and_modify(|existing| {
            if existing.as_deref() != Some(id) {
                *existing = None;
            }
        })
        .or_insert_with(|| Some(id.to_owned()));
}

// LibertyCity uses the same slug and timestamp for package files and thumbnails,
// followed by a per-file numeric suffix.
fn libertycity_package_key(name: &str) -> Option<&str> {
    let stem = name.split_once('.').map_or(name, |(stem, _)| stem);
    let (key, suffix) = stem.rsplit_once('_')?;
    let (slug, timestamp) = key.rsplit_once('_')?;
    (!slug.is_empty()
        && timestamp.len() == 10
        && timestamp.bytes().all(|byte| byte.is_ascii_digit())
        && !suffix.is_empty()
        && suffix.bytes().all(|byte| byte.is_ascii_digit()))
    .then_some(key)
}

fn read(path: &Path) -> Result<Catalog> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    parse(&bytes)
}

fn parse(bytes: &[u8]) -> Result<Catalog> {
    #[derive(Deserialize)]
    struct Document {
        rows: Vec<Entry>,
    }
    ensure!(bytes.len() as u64 <= MAX_BYTES, "Catálogo remoto grande demais");
    let document: Document = serde_json::from_slice(bytes)?;
    ensure!(!document.rows.is_empty(), "Catálogo remoto vazio");
    let mut catalog = Catalog::default();
    for entry in document.rows {
        ensure!(!entry.id.is_empty() && entry.id.bytes().all(|b| b.is_ascii_digit())
            && !entry.name.trim().is_empty(), "Ficha remota inválida");
        index_key(&mut catalog.names, entry.title(), &entry.id);
        for key in entry.images.iter().filter_map(|url| {
            url.strip_prefix("https://files.libertycity.net/")
                .and_then(|path| path.rsplit('/').next())
                .and_then(libertycity_package_key)
        }) {
            index_key(&mut catalog.package_keys, key, &entry.id);
        }
        ensure!(catalog.entries.insert(entry.id.clone(), entry).is_none(), "ID de ficha duplicado");
    }
    Ok(catalog)
}

pub fn start(ctx: egui::Context) -> (mpsc::Receiver<Catalog>, mpsc::SyncSender<()>) {
    let (tx, rx) = mpsc::channel();
    let (request, requests) = mpsc::sync_channel(1);
    let _ = request.try_send(());
    std::thread::spawn(move || {
        let directory = std::env::var_os("LOCALAPPDATA")
            .map(|base| std::path::PathBuf::from(base).join("Vice Mods"));
        let cache = directory.as_ref().map(|path| path.join("libertycity-catalog.json"));
        let initial = cache.as_deref().and_then(|path| read(path).ok())
            .map(Ok).unwrap_or_else(|| parse(EMBEDDED));
        if let Ok(catalog) = initial {
            if tx.send(catalog).is_err() { return; }
            ctx.request_repaint();
        }
        let (Some(directory), Some(cache)) = (directory, cache) else { return };
        while requests.recv().is_ok() {
            if let Ok(catalog) = refresh(&directory, &cache) {
                if tx.send(catalog).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        }
    });
    (rx, request)
}

fn refresh(directory: &Path, cache: &Path) -> Result<Catalog> {
    fs::create_dir_all(directory)?;
    let temp = tempfile::NamedTempFile::new_in(directory)?;
    let curl = if cfg!(windows) {
        std::path::PathBuf::from(std::env::var_os("SystemRoot").context("SystemRoot indisponível")?)
            .join("System32/curl.exe")
    } else {
        "curl".into()
    };
    let result = crate::package::hidden_command(curl)
        .args(["--disable", "--fail", "--silent", "--show-error", "--max-time", "20",
            "--proto", "=https", "--header", "Cache-Control: no-cache", "--max-filesize", "16777216", "--output"])
        .arg(temp.path())
        .arg(URL)
        .output()?;
    ensure!(result.status.success(), "Falha ao atualizar catálogo");
    let catalog = read(temp.path())?;
    temp.persist(cache)?;
    Ok(catalog)
}

#[test]
fn embedded_catalog_works_without_cache() {
    let catalog = parse(EMBEDDED).expect("Invalid embedded catalog");
    assert!(catalog.find(Some("250993"), "").is_some());
}

#[test]
fn finds_libertycity_package_by_thumbnail_slug_and_timestamp() {
    let catalog = parse(br#"{"rows":[{
        "id":"250995",
        "name":"LuvGun - Love Shotgun for GTA 6",
        "description":"Description",
        "images":["https://files.libertycity.net/download/gta6_diff/thumbs/2026-12/luvgun-love-shotgun-dlja-gta-6_1797958733_305553.webp"]
    }]}"#).unwrap();
    let package = "luvgun-love-shotgun-dlja-gta-6_1797958733_974120";
    assert_eq!(catalog.find(None, package).unwrap().id, "250995");
    assert!(catalog.find(None, "luvgun-love-shotgun-dlja-gta-6_1797958734_974120").is_none());
}
