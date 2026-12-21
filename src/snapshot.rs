//! Snapshots da instalação: uma cópia do estado de mods/configs (ou da pasta da
//! engine inteira) guardada em `.vice-mods-snapshots/`, com comparação e
//! restauração. Antes de restaurar, o estado atual é preservado em
//! `rollback-<id>/` para que a restauração também possa ser desfeita.
//!
//! O snapshot nunca inclui a própria pasta de snapshots, logs, cache, backups
//! nem screenshots.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::library::{self, Runner};
use crate::package;

const DIR: &str = ".vice-mods-snapshots";
/// Quantos snapshots de cada tipo ficam guardados; os mais antigos saem.
const QUOTA_MODS: usize = 10;
const QUOTA_FULL: usize = 5;
const INDEX: &str = "index.json";
const MANIFEST: &str = "manifest.json";

/// Nomes (relativos à engine) que o snapshot "Mods + Configs" guarda, além do
/// estado gerenciado (`.vice-mods`): pastas de mods e configurações do loader.
const MOD_NAMES: &[&str] = &[
    "mods",
    "plugins",
    "scripts",
    "shvi",
    "profiles",
    "vise.ini",
    "vise-vfs.ini",
    "ViceHook.ini",
    "lmb.toml",
    "vodka.toml",
    "tequila.toml",
    "darner.toml",
    "victory.toml",
    "clancy.toml",
    "launcher-config.json",
    "recomplauncher.json",
];

/// Diretórios pesados/transitórios que nenhum snapshot copia.
const IGNORED_DIRS: &[&str] = &[
    DIR,
    "logs",
    "cache",
    "backups",
    "screenshots",
    ".git",
    "node_modules",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// Pastas de mods, configs do carregador e registros `.vice-mods`.
    Mods,
    /// Toda a pasta da engine menos os diretórios ignorados.
    Full,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mods => "Mods + Configs",
            Self::Full => "Pasta da engine completa",
        }
    }
    fn quota(self) -> usize {
        match self {
            Self::Mods => QUOTA_MODS,
            Self::Full => QUOTA_FULL,
        }
    }
    fn tag(self) -> &'static str {
        match self {
            Self::Mods => "m",
            Self::Full => "f",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub id: String,
    /// Instante em segundos desde 1970 (UTC), usado para ordenar e mostrar.
    pub at: u64,
    pub kind: Kind,
    pub bytes: u64,
    pub files: usize,
    /// Tudo que o snapshot toca, para mostrar o conteúdo na lista.
    #[serde(default)]
    pub items: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Change {
    pub path: String,
    pub state: &'static str,
}

impl Change {
    pub fn describe(&self) -> String {
        match self.state {
            "added" => format!("Novo: {}", self.path),
            "changed" => format!("Alterado: {}", self.path),
            "removed" => format!("Removido: {}", self.path),
            other => format!("{other}: {}", self.path),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Diff {
    pub changes: Vec<Change>,
    pub equal: bool,
}

#[derive(Serialize, Deserialize)]
struct ManifestEntry {
    path: PathBuf,
    bytes: u64,
    sha256: String,
}

#[derive(Serialize, Deserialize)]
struct ManifestFile {
    kind: Kind,
    files: Vec<ManifestEntry>,
    bytes: u64,
    #[serde(default)]
    includes_managed_state: bool,
}

struct Index {
    entries: Vec<Snapshot>,
}

fn dir_of(runner: &Runner) -> PathBuf {
    runner.engine.join(DIR)
}

fn ignored_dir(name: &str) -> bool {
    IGNORED_DIRS
        .iter()
        .any(|d| d.eq_ignore_ascii_case(name))
}

fn key(rel: &Path) -> String {
    rel.to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase()
}

fn display(rel: &Path) -> String {
    rel.to_string_lossy().replace('\\', "/")
}

/// Instante atual em segundos UTC e, derivado, a data/hora para o nome do
/// snapshot (`20261221-102000`). Sem crates externos: cálculo civil direto.
fn now_stamp() -> (u64, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (days, rem) = (secs / 86_400, secs % 86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (y, mo, d) = civil(days);
    (secs, format!("{y:04}{mo:02}{d:02}-{h:02}{m:02}{s:02}"))
}

/// Converte segundos desde 1970 em data/hora (UTC) para exibir na interface.
pub fn local_time(secs: u64) -> (u64, u64, u64, u64, u64) {
    let (days, rem) = (secs / 86_400, secs % 86_400);
    let (y, m, d) = civil(days);
    (y, m, d, rem / 3600, (rem % 3600) / 60)
}

/// Data civil a partir de dias desde 1970-01-01 (algoritmo de Howard Hinnant).
fn civil(z: u64) -> (u64, u64, u64) {
    let z = z + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current)? {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if package::is_link(&meta) {
                continue;
            }
            let name = entry.file_name();
            if meta.is_dir() {
                if ignored_dir(&name.to_string_lossy()) {
                    continue;
                }
                stack.push(path);
            } else if meta.is_file() {
                // `lock` é a trava transitória do gerenciador; o `lock` só existe
                // na raiz de `.vice-mods`, nunca dentro de um registro de mod.
                if name.eq_ignore_ascii_case("lock")
                    && path.parent().is_some_and(|p| {
                        p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(".vice-mods"))
                    })
                {
                    continue;
                }
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(())
}

fn is_loose_config(name: &str) -> bool {
    let ext = package::extension(Path::new(name));
    matches!(ext.as_str(), "ini" | "json" | "toml" | "addon" | "addon64")
        && !name.to_ascii_lowercase().starts_with("unins")
}

/// Arquivos que entram num snapshot, em pares `(origem, relativo à engine)`.
fn sources(runner: &Runner, kind: Kind) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let engine = &runner.engine;
    match kind {
        Kind::Mods => {
            let add_tree = |from: &Path,
                                out: &mut Vec<(PathBuf, PathBuf)>,
                                seen: &mut HashSet<String>|
             -> Result<()> {
                let mut files = Vec::new();
                walk_files(from, &mut files)?;
                for file in files {
                    let rel = file.strip_prefix(engine)?.to_path_buf();
                    if seen.insert(key(&rel)) {
                        out.push((file, rel));
                    }
                }
                Ok(())
            };
            // Estado gerenciado, inclusive o que estiver desativado (disabled/).
            // O arquivo `lock` (trava transitória do gerenciador) e outros
            // auxiliares da raiz da loja não fazem parte do estado.
            add_tree(&engine.join(".vice-mods"), &mut out, &mut seen)?;
            for name in MOD_NAMES {
                let path = engine.join(name);
                if path.is_dir() {
                    add_tree(&path, &mut out, &mut seen)?;
                } else if path.is_file() {
                    let rel = PathBuf::from(name);
                    if seen.insert(key(&rel)) {
                        out.push((path, rel));
                    }
                }
            }
            // Arquivos soltos da raiz que acompanham a instalação (configs e
            // add-ons de ReShade). Executáveis e DLLs de runtime da engine ficam
            // para o snapshot completo.
            for entry in fs::read_dir(engine)? {
                let entry = entry?;
                let p = entry.path();
                if !entry.file_type()?.is_file() || package::is_link(&fs::symlink_metadata(&p)?) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_loose_config(&name) {
                    let rel = PathBuf::from(&name);
                    if seen.insert(key(&rel)) {
                        out.push((p, rel));
                    }
                }
            }
        }
        Kind::Full => {
            let mut files = Vec::new();
            walk_files(engine, &mut files)?;
            for file in files {
                let rel = file.strip_prefix(engine)?.to_path_buf();
                if seen.insert(key(&rel)) {
                    out.push((file, rel));
                }
            }
        }
    }
    Ok(out)
}

fn load_index(runner: &Runner) -> Index {
    let path = dir_of(runner).join(INDEX);
    let Ok(text) = fs::read_to_string(&path) else {
        return Index { entries: Vec::new() };
    };
    match serde_json::from_str::<Vec<Snapshot>>(text.trim_start_matches('\u{feff}')) {
        Ok(mut entries) => {
            entries.retain(|e| !e.id.is_empty() && !e.id.contains(['/', '\\', ':']));
            entries.sort_by(|a, b| b.at.cmp(&a.at));
            Index { entries }
        }
        Err(_) => Index { entries: Vec::new() },
    }
}

fn save_index(runner: &Runner, index: &Index) -> Result<()> {
    let dir = dir_of(runner);
    fs::create_dir_all(&dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    serde_json::to_writer_pretty(&mut tmp, &index.entries)?;
    tmp.write_all(b"\n")?;
    tmp.as_file().sync_all()?;
    tmp.persist(dir.join(INDEX)).map_err(|e| e.error)?;
    Ok(())
}

pub fn snapshots(runner: &Runner) -> Vec<Snapshot> {
    load_index(runner).entries
}

pub fn delete(runner: &Runner, id: &str) -> Result<()> {
    let _lock = library::write_lock(runner)?;
    let mut index = load_index(runner);
    ensure!(index.entries.iter().any(|entry| entry.id == id), "Snapshot não encontrado: {id}");
    ensure!(id != "." && id != ".." && !id.starts_with("rollback-"), "Identificador inválido.");
    let dir = dir_of(runner);
    let bucket = package::safe_target(&dir, Path::new(id))?;
    ensure!(bucket.is_dir(), "Snapshot não encontrado: {id}");
    let pending = tempfile::tempdir_in(&dir)?;
    let staged = pending.path().join("snapshot");
    fs::rename(&bucket, &staged)?;
    index.entries.retain(|entry| entry.id != id);
    if let Err(err) = save_index(runner, &index) {
        if let Err(rename_err) = fs::rename(&staged, &bucket) {
            let saved = pending.keep();
            bail!("{err:#}. Não foi possível repor o snapshot: {rename_err}. Cópia em {}", saved.display());
        }
        return Err(err);
    }
    pending.close()?;
    Ok(())
}

/// Cria um snapshot do tipo pedido. `extra` é o caminho relativo (à engine) de
/// uma pasta adicional para incluir (por exemplo, a pasta de mods de uma
/// instalação fora da engine). Pode ser `None`.
pub fn snapshot(runner: &Runner, kind: Kind, extra: Option<&Path>) -> Result<Snapshot> {
    ensure!(
        !library::is_game_running(runner)?,
        "Feche o jogo antes de criar um snapshot."
    );
    let _lock = library::write_lock(runner)?;
    let dir = dir_of(runner);
    fs::create_dir_all(&dir)?;
    let index = load_index(runner);
    let (at, stamp) = now_stamp();
    let mut id = format!("{stamp}-{}", kind.tag());
    let mut n = 1;
    while index.entries.iter().any(|e| e.id == id) || dir.join(&id).exists() {
        n += 1;
        id = format!("{stamp}-{}-{n}", kind.tag());
    }
    let bucket = dir.join(&id);
    fs::create_dir_all(&bucket)?;
    let mut files = sources(runner, kind)?;
    if let Some(extra) = extra.filter(|e| !e.as_os_str().is_empty()) {
        let rel_extra = extra
            .strip_prefix(&runner.engine)
            .map(Path::to_path_buf)
            .unwrap_or_else(|_| extra.to_path_buf());
        package::safe_relative(&rel_extra)?;
        let mut seen: HashSet<String> = files.iter().map(|(_, rel)| key(rel)).collect();
        let mut extra_files = Vec::new();
        walk_files(&runner.engine.join(&rel_extra), &mut extra_files)?;
        for file in extra_files {
            let rel = file.strip_prefix(&runner.engine)?.to_path_buf();
            if seen.insert(key(&rel)) {
                files.push((file, rel));
            }
        }
    }
    let mut entries = Vec::with_capacity(files.len());
    let mut bytes = 0u64;
    let mut items: Vec<String> = Vec::new();
    for (from, rel) in &files {
        let dest = bucket.join("files").join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(from, &dest)
            .with_context(|| format!("Não foi possível copiar {}", from.display()))?;
        let size = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
        bytes += size;
        entries.push(ManifestEntry {
            path: rel.clone(),
            bytes: size,
            sha256: library::hash(&dest)?,
        });
        let top = rel
            .iter()
            .next()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !top.is_empty() && !items.iter().any(|i| i == &top) {
            items.push(top);
        }
    }
    let manifest = ManifestFile {
        kind,
        files: entries,
        bytes,
        includes_managed_state: true,
    };
    let mut tmp = tempfile::NamedTempFile::new_in(&bucket)?;
    serde_json::to_writer_pretty(&mut tmp, &manifest)?;
    tmp.write_all(b"\n")?;
    tmp.as_file().sync_all()?;
    tmp.persist(bucket.join(MANIFEST)).map_err(|e| e.error)?;
    let snap = Snapshot {
        id,
        at,
        kind,
        bytes,
        files: manifest.files.len(),
        items,
    };
    // Quota por tipo: os mais antigos saem (nunca o recém-criado). A conta é
    // feita com o snapshot novo já na lista.
    let mut all = index.entries.clone();
    all.push(snap.clone());
    let mut removed = Vec::new();
    for mode in [Kind::Mods, Kind::Full] {
        let mut same: Vec<&Snapshot> = all.iter().filter(|e| e.kind == mode).collect();
        same.sort_by(|a, b| a.at.cmp(&b.at));
        let excess = same.len().saturating_sub(mode.quota());
        for old in same.into_iter().take(excess) {
            if old.id != snap.id && !removed.contains(&old.id) {
                removed.push(old.id.clone());
            }
        }
    }
    all.retain(|e| !removed.contains(&e.id));
    for old in &removed {
        let _ = fs::remove_dir_all(dir.join(old));
    }
    save_index(runner, &Index { entries: all })?;
    Ok(snap)
}

fn load_manifest(runner: &Runner, id: &str) -> Result<ManifestFile> {
    ensure!(
        !id.contains(['/', '\\', ':']) && !id.is_empty(),
        "Identificador inválido."
    );
    let bucket = dir_of(runner).join(id);
    let text = fs::read_to_string(bucket.join(MANIFEST))
        .with_context(|| format!("Snapshot não encontrado: {id}"))?;
    let manifest: ManifestFile = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
    for entry in &manifest.files {
        package::safe_relative(&entry.path)?;
    }
    Ok(manifest)
}

/// Arquivos atualmente cobertos pelo mesmo escopo do snapshot: `relativo ->
/// caminho absoluto`, só os que existem. `kind` decide o escopo.
fn scope_files(runner: &Runner, kind: Kind, extra: Option<&Path>) -> Result<BTreeMap<String, PathBuf>> {
    let mut map = BTreeMap::new();
    match kind {
        Kind::Mods => {
            let add = |dir: &Path, map: &mut BTreeMap<String, PathBuf>| -> Result<()> {
                let mut files = Vec::new();
                walk_files(dir, &mut files)?;
                for file in files {
                    let rel = file.strip_prefix(&runner.engine)?.to_path_buf();
                    map.insert(key(&rel), file);
                }
                Ok(())
            };
            add(&runner.engine.join(".vice-mods"), &mut map)?;
            for name in MOD_NAMES {
                let path = runner.engine.join(name);
                if path.is_dir() {
                    add(&path, &mut map)?;
                }
            }
            for entry in fs::read_dir(&runner.engine)? {
                let entry = entry?;
                let p = entry.path();
                if !entry.file_type()?.is_file() || package::is_link(&fs::symlink_metadata(&p)?) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_loose_config(&name) {
                    map.insert(key(Path::new(&name)), p);
                }
            }
        }
        Kind::Full => {
            let mut files = Vec::new();
            walk_files(&runner.engine, &mut files)?;
            for file in files {
                let rel = file.strip_prefix(&runner.engine)?.to_path_buf();
                map.insert(key(&rel), file);
            }
        }
    }
    if let Some(extra) = extra.filter(|e| !e.as_os_str().is_empty()) {
        let mut files = Vec::new();
        walk_files(&runner.engine.join(extra), &mut files)?;
        for file in files {
            let rel = file.strip_prefix(&runner.engine)?.to_path_buf();
            map.insert(key(&rel), file);
        }
    }
    Ok(map)
}

fn live_files(runner: &Runner, manifest: &ManifestFile) -> Result<BTreeMap<String, PathBuf>> {
    let mut live = scope_files(runner, manifest.kind, None)?;
    if manifest.kind == Kind::Full && !manifest.includes_managed_state {
        // Full snapshots antigos não guardavam a biblioteca nem os mods desativados.
        live.retain(|path, _| !path.starts_with(".vice-mods/"));
        for row in library::inspect(runner)?.into_iter().filter(|row| row.id.is_some()) {
            for path in row.files {
                live.remove(&key(&path));
            }
        }
    }
    Ok(live)
}

/// Compara o snapshot com o estado atual da pasta da engine.
pub fn diff(runner: &Runner, id: &str) -> Result<Diff> {
    let manifest = load_manifest(runner, id)?;
    let bucket = dir_of(runner).join(id).join("files");
    let snapshot_map: BTreeMap<String, &ManifestEntry> =
        manifest.files.iter().map(|e| (key(&e.path), e)).collect();
    // Caminhos existentes agora: os do escopo, mais os do snapshot que ainda existem.
    let mut live = live_files(runner, &manifest)?;
    for e in &manifest.files {
        let path = package::safe_target(&runner.engine, &e.path)?;
        if path.is_file() {
            live.entry(key(&e.path)).or_insert(path);
        } else {
            live.remove(&key(&e.path));
        }
    }
    let mut changes = Vec::new();
    for (k, entry) in &snapshot_map {
        match live.get(k) {
            None => changes.push(Change {
                path: display(&entry.path),
                state: "removed",
            }),
            Some(path) => {
                let stored = bucket.join(&entry.path);
                if !stored.is_file() {
                    changes.push(Change {
                        path: display(&entry.path),
                        state: "changed",
                    });
                } else if library::hash(path).ok().as_deref() != Some(entry.sha256.as_str())
                    || library::hash(path).ok() != library::hash(&stored).ok()
                {
                    changes.push(Change {
                        path: display(&entry.path),
                        state: "changed",
                    });
                }
            }
        }
    }
    for (k, path) in &live {
        if !snapshot_map.contains_key(k) {
            changes.push(Change {
                path: display(path.strip_prefix(&runner.engine).unwrap_or(path)),
                state: "added",
            });
        }
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path).then(a.state.cmp(b.state)));
    changes.dedup_by(|a, b| a.path == b.path && a.state == b.state);
    let equal = changes.is_empty();
    Ok(Diff { changes, equal })
}

/// Restaura o snapshot. Antes de mexer, copia o estado atual de cada caminho
/// que será tocado para `rollback-<id>/files/`; arquivos atuais que o snapshot
/// não tem vão para `rollback-<id>/removed/`. Devolve a pasta do retrato.
pub fn restore(runner: &Runner, id: &str) -> Result<PathBuf> {
    ensure!(
        !library::is_game_running(runner)?,
        "Feche o jogo antes de restaurar um snapshot."
    );
    let _lock = library::write_lock(runner)?;
    let manifest = load_manifest(runner, id)?;
    let dir = dir_of(runner);
    let bucket = dir.join(id).join("files");
    let (_, stamp) = now_stamp();
    let rollback = dir.join(format!("rollback-{id}-{stamp}"));
    let mut current = 0usize;
    for e in &manifest.files {
        let live = package::safe_target(&runner.engine, &e.path)?;
        if live.is_file() {
            let saved = rollback.join("files").join(&e.path);
            if let Some(p) = saved.parent() {
                fs::create_dir_all(p)?;
            }
            fs::copy(&live, &saved)
                .with_context(|| format!("Não foi possível guardar {}", live.display()))?;
            current += 1;
        }
    }
    let snapshot_keys: HashSet<String> = manifest.files.iter().map(|e| key(&e.path)).collect();
    let live_now = live_files(runner, &manifest)?;
    let mut removed = 0usize;
    for (k, live) in &live_now {
        if snapshot_keys.contains(k) {
            continue;
        }
        let rel = live.strip_prefix(&runner.engine)?.to_path_buf();
        let saved = rollback.join("removed").join(&rel);
        if let Some(p) = saved.parent() {
            fs::create_dir_all(p)?;
        }
        fs::copy(live, &saved)?;
        fs::remove_file(live)?;
        removed += 1;
    }
    for e in &manifest.files {
        let source = package::safe_target(&bucket, &e.path)?;
        if !source.is_file() {
            bail!("Arquivo ausente no snapshot: {}", e.path.display());
        }
        let live = package::safe_target(&runner.engine, &e.path)?;
        if let Some(p) = live.parent() {
            fs::create_dir_all(p)?;
        }
        if live.is_file() {
            fs::remove_file(&live)
                .with_context(|| format!("Não foi possível substituir {}", live.display()))?;
        }
        fs::copy(&source, &live)
            .with_context(|| format!("Não foi possível restaurar {}", live.display()))?;
    }
    fs::create_dir_all(&rollback)?;
    let meta = format!(
        "snapshot {id}\narquivos restaurados: {}\narquivos atuais guardados: {current}\narquivos novos removidos: {removed}\n",
        manifest.files.len()
    );
    fs::write(rollback.join("rollback.txt"), meta)?;
    Ok(rollback)
}

/// Pasta do retrato mais recente (o que a última restauração guardou), se houver.
pub fn last_rollback(runner: &Runner) -> Option<(PathBuf, String)> {
    let dir = dir_of(runner);
    let mut found: Option<(PathBuf, SystemTime)> = None;
    for entry in fs::read_dir(&dir).ok()?.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("rollback-") {
            continue;
        }
        let modified = fs::metadata(entry.path().join("rollback.txt"))
            .and_then(|m| m.modified())
            .unwrap_or(UNIX_EPOCH);
        if found.as_ref().is_none_or(|(_, t)| modified > *t) {
            found = Some((entry.path(), modified));
        }
    }
    let (path, _) = found?;
    let text = fs::read_to_string(path.join("rollback.txt")).ok()?;
    Some((path, text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Runner, import};

    fn runner() -> (tempfile::TempDir, Runner) {
        let sandbox = tempfile::tempdir().unwrap();
        let root = sandbox.path().join("engine");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("vodka.exe"), []).unwrap();
        let runner = Runner::open(&root).unwrap();
        (sandbox, runner)
    }

    #[test]
    fn restored_plugin_without_record_can_be_managed() {
        let (_sandbox, runner) = runner();
        let path = runner.engine.join("plugins/GpsArrows.asi");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"test plugin").unwrap();
        let snap = snapshot(&runner, Kind::Mods, None).unwrap();
        fs::remove_file(&path).unwrap();
        restore(&runner, &snap.id).unwrap();
        let row = library::inspect(&runner).unwrap().into_iter()
            .find(|row| row.title == "GpsArrows").unwrap();
        assert!(row.can_register);
        library::register_detected(&runner, &row.title, &row.files).unwrap();
        let row = library::inspect(&runner).unwrap().into_iter()
            .find(|row| row.title == "GpsArrows").unwrap();
        let id = row.id.unwrap();
        library::toggle(&runner, &id, false).unwrap();
        assert!(!path.exists());
        library::toggle(&runner, &id, true).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"test plugin");
    }

    #[test]
    fn delete_removes_only_the_selected_snapshot() {
        let (_sandbox, runner) = runner();
        let other = snapshot(&runner, Kind::Mods, None).unwrap();
        let selected = snapshot(&runner, Kind::Mods, None).unwrap();
        let rollback = restore(&runner, &selected.id).unwrap();
        delete(&runner, &selected.id).unwrap();
        assert!(!dir_of(&runner).join(&selected.id).exists());
        assert_eq!(snapshots(&runner)[0].id, other.id);
        assert_eq!(snapshots(&runner).len(), 1);
        assert!(rollback.join("rollback.txt").is_file());
    }

    #[test]
    fn mods_snapshot_roundtrip_and_diff() {
        let (_sandbox, runner) = runner();
        fs::create_dir_all(runner.engine.join("mods")).unwrap();
        fs::write(runner.engine.join("mods/Example.dll"), b"one").unwrap();
        fs::write(runner.engine.join("mods/Example.ini"), b"cfg").unwrap();
        fs::write(runner.engine.join("vise.ini"), b"v1").unwrap();
        let snap = snapshot(&runner, Kind::Mods, None).unwrap();
        // mods/ tem os dois arquivos; a raiz tem vise.ini. Os configs da engine
        // (ex.: vodka.exe) não entram no snapshot de Mods.
        assert_eq!(snap.files, 3, "files={:?}", load_manifest(&runner, &snap.id).unwrap().files.iter().map(|e| e.path.display().to_string()).collect::<Vec<_>>());
        assert!(diff(&runner, &snap.id).unwrap().equal);
        // Alterar por fora: o diff aponta o arquivo.
        fs::write(runner.engine.join("mods/Example.dll"), b"changed").unwrap();
        let d = diff(&runner, &snap.id).unwrap();
        assert!(!d.equal);
        assert!(d.changes.iter().any(|c| c.state == "changed" && c.path.ends_with("Example.dll")));
        // Arquivar um novo: apontado como novo.
        fs::write(runner.engine.join("mods/other.asi"), b"new").unwrap();
        let d = diff(&runner, &snap.id).unwrap();
        assert!(d.changes.iter().any(|c| c.state == "added" && c.path.ends_with("other.asi")));
        // Restaurar: volta o conteúdo antigo, remove o novo, preserva o atual no rollback.
        let rollback = restore(&runner, &snap.id).unwrap();
        assert_eq!(fs::read(runner.engine.join("mods/Example.dll")).unwrap(), b"one");
        assert!(!runner.engine.join("mods/other.asi").exists());
        assert_eq!(fs::read(rollback.join("files/mods/Example.dll")).unwrap(), b"changed");
        assert_eq!(fs::read(rollback.join("removed/mods/other.asi")).unwrap(), b"new");
        assert!(diff(&runner, &snap.id).unwrap().equal);
    }

    #[test]
    fn removed_snapshot_file_shows_as_removed() {
        let (_sandbox, runner) = runner();
        fs::create_dir_all(runner.engine.join("mods")).unwrap();
        fs::write(runner.engine.join("mods/Gone.asi"), b"x").unwrap();
        let snap = snapshot(&runner, Kind::Mods, None).unwrap();
        fs::remove_file(runner.engine.join("mods/Gone.asi")).unwrap();
        let d = diff(&runner, &snap.id).unwrap();
        assert!(d.changes.iter().any(|c| c.state == "removed" && c.path.ends_with("Gone.asi")));
    }

    #[test]
    fn full_snapshot_includes_engine_exe_and_skips_logs() {
        let (_sandbox, runner) = runner();
        fs::create_dir_all(runner.engine.join("logs")).unwrap();
        fs::write(runner.engine.join("logs/play.log"), b"log").unwrap();
        fs::write(runner.engine.join("config.txt"), b"cfg").unwrap();
        let snap = snapshot(&runner, Kind::Full, None).unwrap();
        let manifest = load_manifest(&runner, &snap.id).unwrap();
        let paths: Vec<String> = manifest.files.iter().map(|e| key(&e.path)).collect();
        assert!(paths.iter().any(|p| p == "config.txt"));
        assert!(paths.iter().any(|p| p == "vodka.exe"));
        assert!(!paths.iter().any(|p| p.starts_with("logs/")));
    }

    #[test]
    fn snapshot_quota_drops_the_oldest() {
        let (_sandbox, runner) = runner();
        fs::create_dir_all(runner.engine.join("mods")).unwrap();
        fs::write(runner.engine.join("mods/a.asi"), b"a").unwrap();
        // Preenche o índice com snapshots "antigos" (ids e `at` crescentes) e
        // cria um novo: o mais antigo precisa sair.
        let mut index = load_index(&runner);
        // `at` recente é o "agora" real; os antigos ficam antes dele.
        let now = now_stamp().0;
        let base = now.saturating_sub(1_000_000);
        let mut oldest = String::new();
        for i in 0..QUOTA_MODS {
            let id = format!("old-{i:03}");
            if i == 0 {
                oldest = id.clone();
            }
            let bucket = dir_of(&runner).join(&id);
            fs::create_dir_all(bucket.join("files/mods")).unwrap();
            index.entries.push(Snapshot {
                id,
                at: base + i as u64,
                kind: Kind::Mods,
                bytes: 1,
                files: 0,
                items: vec!["mods".into()],
            });
        }
        save_index(&runner, &index).unwrap();
        let snap = snapshot(&runner, Kind::Mods, None).unwrap();
        let kept = snapshots(&runner);
        assert_eq!(kept.len(), QUOTA_MODS);
        assert!(kept.iter().any(|s| s.id == snap.id));
        assert!(!kept.iter().any(|s| s.id == oldest));
        assert!(!dir_of(&runner).join(&oldest).exists());
    }

    #[test]
    fn managed_mod_roundtrip_through_import() {
        let (_sandbox, runner) = runner();
        let payload = _sandbox.path().join("Managed.dll");
        fs::write(&payload, b"m1").unwrap();
        let payload_ini = _sandbox.path().join("Managed.ini");
        fs::write(&payload_ini, b"c1").unwrap();
        let plan = vec![
            crate::package::File {
                from: payload,
                to: PathBuf::from("plugins/Managed.dll"),
            },
            crate::package::File {
                from: payload_ini,
                to: PathBuf::from("mods/Managed.ini"),
            },
        ];
        import(&runner, "Managed".into(), &plan).unwrap();
        let snap = snapshot(&runner, Kind::Full, None).unwrap();
        // Desativa o mod pelo gerenciador: os arquivos vão para .vice-mods.
        let id = library::inspect(&runner).unwrap()[0].id.clone().unwrap();
        library::toggle(&runner, &id, false).unwrap();
        assert!(!runner.engine.join("plugins/Managed.dll").exists());
        library::delete(&runner, &id).unwrap();
        let rollback = restore(&runner, &snap.id).unwrap();
        assert!(rollback.is_dir());
        assert_eq!(fs::read(runner.engine.join("plugins/Managed.dll")).unwrap(), b"m1");
        let row = library::inspect(&runner).unwrap().into_iter()
            .find(|row| row.id.as_deref() == Some(&id)).unwrap();
        assert_eq!(row.status, library::Status::Enabled);
    }
}





