use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
    process::{Command, Output},
};
use tempfile::TempDir;

pub const MOD_FOLDERS: [&str; 4] = ["mods", "plugins", "scripts", "shvi"];
const ENGINE_TREES: [&str; 7] = [
    "profiles",
    "licenses",
    "nativeuivi-probe",
    "reshade-shaders",
    "reshade-presets",
    "shader-replace",
    "fonts",
];
const ROOT_FILES: [&str; 11] = [
    "vise_core.dll",
    "xinput1_4.dll",
    "vise.ini",
    "vise-vfs.ini",
    "shvi_core.dll",
    "dinput8.dll",
    "winmm.dll",
    "version.dll",
    "dxgi.dll",
    "d3d12.dll",
    "reshade.ini",
];

fn layout_directory(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    MOD_FOLDERS.contains(&name.as_str()) || ENGINE_TREES.contains(&name.as_str())
}

pub fn is_addon(path: &Path) -> bool {
    matches!(extension(path).as_str(), "addon" | "addon64")
}

pub fn is_proxy(path: &Path) -> bool {
    path.file_name().and_then(|p| p.to_str()).is_some_and(|p| {
        matches!(
            p.to_ascii_lowercase().as_str(),
            "xinput1_4.dll"
                | "dxgi.dll"
                | "d3d12.dll"
                | "dinput8.dll"
                | "winmm.dll"
                | "version.dll"
        )
    })
}

pub fn runner_destination(path: &Path) -> bool {
    let mut parts = path.iter();
    let Some(first) = parts.next().and_then(|p| p.to_str()) else {
        return false;
    };
    let first = first.to_ascii_lowercase();
    if parts.next().is_some() {
        layout_directory(&first)
    } else {
        ROOT_FILES.contains(&first.as_str()) || first == "vicehook.dll"
            || is_addon(path)
            || matches!(extension(path).as_str(), "ini" | "ttf")
    }
}

pub fn radio_volume_control<'a>(paths: impl IntoIterator<Item = &'a Path>) -> bool {
    let mut proxy = false;
    let mut style = false;
    for path in paths {
        if let Some(name) = path.file_name() {
            proxy |= name.eq_ignore_ascii_case("winmm.dll");
            style |= name.eq_ignore_ascii_case("radio_style.ini");
        }
        if proxy && style {
            return true;
        }
    }
    false
}

pub fn contains_nmvi(plan: &[File]) -> bool {
    plan.iter().any(|file| {
        let mut parts = file.to.iter();
        parts.next().is_some_and(|p| p.eq_ignore_ascii_case("mods"))
            && parts
                .next()
                .is_some_and(|p| p.eq_ignore_ascii_case("nmvi.asi"))
            && parts.next().is_none()
    })
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Destination {
    #[default]
    Auto,
    Mods,
    Plugins,
    Scripts,
}

impl Destination {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Mods, Self::Plugins, Self::Scripts];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automático",
            Self::Mods => "mods",
            Self::Plugins => "plugins",
            Self::Scripts => "scripts",
        }
    }
}

pub struct Package {
    pub name: String,
    pub catalog: Option<CatalogEntry>,
    /// Como a ficha foi reconhecida: "hash", "arquivo" ou "nome".
    pub catalog_match: Option<&'static str>,
    root: PathBuf,
    _staging: Option<TempDir>,
}

#[derive(Clone, serde::Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub nome: String,
    pub dependencias: String,
    pub conflitos: String,
    pub destinos: String,
    pub triagem: String,
    /// Arquivos principais citados na ficha (coluna `arquivos`), minúsculos.
    #[serde(default)]
    #[allow(dead_code)]
    pub arquivos: String,
}

static CATALOG: std::sync::LazyLock<std::collections::HashMap<String, CatalogEntry>> =
    std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("catalog.json")).expect("Catálogo interno inválido")
    });

fn catalog_entry(archive: &Path) -> Result<Option<&'static CatalogEntry>> {
    Ok(CATALOG.get(&crate::library::hash(archive)?))
}

/// Entrada do índice de reconhecimento por conteúdo (gerado por
/// `tools/catalog_arquivos.py` a partir do catálogo DeepSeek: 440 fichas, LC e FR).
#[derive(serde::Deserialize)]
struct ContentEntry {
    #[serde(default)]
    id: String,
    nome: String,
    #[serde(default)]
    arquivos: Vec<String>,
    destinos: String,
    dependencias: String,
    conflitos: String,
    #[serde(default)]
    triagem: String,
}

static CONTENT: std::sync::LazyLock<Vec<ContentEntry>> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("catalog_content.json"))
        .expect("Índice de conteúdo do catálogo inválido")
});

fn norm(s: &str) -> String {
    s.to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// Reconhece a ficha do catálogo SEM depender do hash do ZIP: pelo nome do
/// arquivo principal (ex.: `QuickArsenal.asi`) e pelo nome do pacote.
///
/// Funciona para qualquer versão recompactada/renomeada do pacote: devolve a
/// ficha LC (se houver no `catalog.json`) ou uma ficha sintética com os dados de
/// `destinos`/`dependencias`/`conflitos` do índice DeepSeek (LC + FR, 440 fichas).
pub fn catalog_by_content(
    archive_name: &str,
    payload: &[String],
    files: &[PathBuf],
) -> Option<(CatalogEntry, &'static str)> {
    let payload_set: Vec<String> = payload.iter().map(|p| norm(p)).collect();
    let file_names: Vec<String> = files
        .iter()
        .filter_map(|p| p.file_name())
        .map(|p| norm(&p.to_string_lossy()))
        .filter(|n| !n.is_empty())
        .collect();
    // Arquivos de apoio nunca identificam uma ficha (comuns a todo pacote).
    let generic = |a: &str| {
        matches!(
            a,
            "vicehookdll"
                | "vicemenudll"
                | "vicemenuasi"
                | "visecoredll"
                | "xinput1_4dll"
                | "viseini"
                | "readmetxt"
                | "readmemd"
                | "installtxt"
                | "installmd"
                | "licensetxt"
                | "license"
                | "licensemd"
                | "thirdpartytxt"
                | "thirdpartynoticestxt"
                | "changelogtxt"
                | "changelogmd"
                | "quickarsenalini"
        )
    };
    let mut by_archive: Vec<(&ContentEntry, usize)> = Vec::new();
    let mut by_name: Vec<(&ContentEntry, usize)> = Vec::new();
    let archive_norm = norm(archive_name);
    for entry in CONTENT.iter() {
        let hits = entry
            .arquivos
            .iter()
            .filter(|a| {
                let na = norm(a);
                !na.is_empty() && !generic(&na) && (payload_set.contains(&na) || file_names.contains(&na))
            })
            .count();
        if hits > 0 {
            by_archive.push((entry, hits));
        }
        let name = norm(&entry.nome);
        if !name.is_empty() && name == archive_norm {
            by_name.push((entry, 1));
        }
    }
    let mut found: Option<(&ContentEntry, &'static str)> = None;
    if !by_archive.is_empty() {
        by_archive.sort_by(|a, b| b.1.cmp(&a.1));
        let best = by_archive[0];
        let distinct: std::collections::HashSet<&str> = by_archive
            .iter()
            .filter(|(_, h)| *h == best.1)
            .map(|(e, _)| e.id.as_str())
            .collect();
        // Empate entre fichas: a mesma duplicada em LC + FR é a mesma ficha
        // (mesmo nome normalizado) — usa a que tem id numérico (LC). Fichas
        // diferentes = ambíguo (não reconhece).
        let names_same = by_archive
            .iter()
            .filter(|(_, h)| *h == best.1)
            .all(|(e, _)| {
                let a = norm(&e.nome);
                let b = norm(&best.0.nome);
                a == b || a.starts_with(&b) || b.starts_with(&a)
            });
        if distinct.len() == 1 || names_same {
            let chosen = if distinct.len() == 1 {
                best.0
            } else {
                by_archive
                    .iter()
                    .filter(|(_, h)| *h == best.1)
                    .map(|(e, _)| *e)
                    .max_by_key(|e| e.id.chars().all(|c| c.is_ascii_digit()))
                    .unwrap_or(best.0)
            };
            found = Some((chosen, "arquivo"));
        }
    }
    if found.is_none() && !by_name.is_empty() {
        by_name.sort_by(|a, b| b.1.cmp(&a.1));
        let best = by_name[0];
        let distinct: std::collections::HashSet<&str> =
            by_name.iter().map(|(e, _)| e.id.as_str()).collect();
        if distinct.len() == 1 {
            found = Some((best.0, "nome"));
        }
    }
    let (entry, how) = found?;
    // Se a ficha LC tem hash no catálogo (índice por hash), usa a ficha completa
    // (com url/notas etc. do LC); o índice de conteúdo só tem os campos de prévia.
    if !entry.id.is_empty()
        && let Some(lc) = CATALOG.values().find(|e| e.id == entry.id)
    {
        return Some((lc.clone(), how));
    }
    Some((
        CatalogEntry {
            id: if entry.id.is_empty() {
                format!("FR {}", entry.nome)
            } else {
                entry.id.clone()
            },
            nome: entry.nome.clone(),
            dependencias: entry.dependencias.clone(),
            conflitos: entry.conflitos.clone(),
            destinos: entry.destinos.clone(),
            triagem: if !entry.triagem.is_empty() {
                entry.triagem.clone()
            } else if entry.destinos.to_lowercase().contains("não se aplica")
                || entry.destinos.to_lowercase().contains("nao se aplica")
            {
                "save_midia".into()
            } else {
                "importavel".into()
            },
            arquivos: entry.arquivos.join(" "),
        },
        how,
    ))
}

#[derive(Clone, Debug)]
pub struct File {
    pub from: PathBuf,
    pub to: PathBuf,
}

pub fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

pub fn is_script(path: &Path) -> bool {
    matches!(extension(path).as_str(), "lua" | "luau" | "js" | "mjs")
}

pub fn is_native(path: &Path) -> bool {
    matches!(extension(path).as_str(), "asi" | "dll")
}

pub fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

pub fn safe_relative(path: &Path) -> Result<()> {
    ensure!(!path.as_os_str().is_empty(), "Caminho vazio no pacote.");
    for part in path.components() {
        let Component::Normal(part) = part else {
            bail!("Caminho fora do pacote: {}", path.display());
        };
        let s = part
            .to_str()
            .context("O caminho tem caracteres inválidos.")?;
        ensure!(
            !s.ends_with([' ', '.'])
                && !s
                    .chars()
                    .any(|c| c.is_control() || ":<>|?*\u{22}".contains(c)),
            "Nome inválido no Windows: {}", s
        );
        let base = s
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        ensure!(
            !matches!(
                base.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ) && !["COM", "LPT"].iter().any(|prefix| {
                base.strip_prefix(prefix)
                    .is_some_and(|tail| tail.chars().count() == 1 && "0123456789¹²³".contains(tail))
            }),
            "Nome reservado no Windows: {}", s
        );
    }
    Ok(())
}

pub fn safe_target(root: &Path, relative: &Path) -> Result<PathBuf> {
    safe_relative(relative)?;
    let mut target = root.to_path_buf();
    for part in relative.components() {
        target.push(part.as_os_str());
        match fs::symlink_metadata(&target) {
            Ok(meta) => ensure!(!is_link(&meta), "Link encontrado em {}", target.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(target)
}

pub fn hidden_command(path: impl AsRef<Path>) -> Command {
    let mut cmd = Command::new(path.as_ref());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let _ = &mut cmd;
    cmd
}

fn tar() -> Command {
    #[cfg(windows)]
    if let Some(windows) = std::env::var_os("SystemRoot") {
        return hidden_command(PathBuf::from(windows).join("System32").join("tar.exe"));
    }
    hidden_command("bsdtar")
}

fn checked(output: Output) -> Result<Output> {
    ensure!(
        output.status.success(),
        "Não foi possível abrir o arquivo. {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output)
}

fn unpack(file: &Path, stage: &Path) -> Result<PathBuf> {
    let archive = stage.join("archive").with_extension(extension(file));
    fs::copy(file, &archive)?;
    let content = stage.join("content");
    fs::create_dir(&content)?;
    let listing = checked(
        tar()
            .arg("-tf")
            .arg(&archive)
            .output()
            .context("O tar do sistema não está disponível.")?,
    )?;
    // Windows tar may use the active console code page. The separators and
    // forbidden ASCII characters survive lossy decoding; the final paths come
    // from the filesystem and are validated again after extraction.
    let names = String::from_utf8_lossy(&listing.stdout);
    for name in names.lines() {
        let name = name.trim_end_matches(['/', '\\']);
        if name == "." {
            continue;
        }
        safe_relative(Path::new(name))?;
    }
    let types = checked(tar().arg("-tvf").arg(&archive).output()?)?;
    ensure!(
        types
            .stdout
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .all(|line| matches!(line.first(), Some(b'-' | b'd'))),
        "O pacote contém links ou arquivos especiais."
    );
    checked(
        tar()
            .args(["-xkf"])
            .arg(&archive)
            .arg("-C")
            .arg(&content)
            .output()?,
    )?;
    Ok(content)
}

fn regular_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        ensure!(!is_link(&meta), "Link encontrado em {}", path.display());
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name == "__MACOSX" {
            continue;
        }
        if meta.is_dir() {
            regular_files(&path, files)?;
        } else if meta.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

fn payload_root(start: PathBuf) -> Result<PathBuf> {
    let mut root = start;
    loop {
        let dirs = fs::read_dir(&root)?.collect::<std::io::Result<Vec<_>>>()?;
        let dirs = dirs
            .iter()
            .filter(|d| {
                let s = d.file_name();
                let s = s.to_string_lossy();
                !s.starts_with('.') && s != "__MACOSX" && d.file_type().is_ok_and(|t| t.is_dir())
            })
            .collect::<Vec<_>>();
        if dirs.len() == 1
            && !dirs[0].file_name().to_str().is_some_and(layout_directory)
            && ![
                "mods", "plugins", "scripts", "stream", "lib", "assets", "data", "profiles",
                "licenses",
            ]
            .iter()
            .any(|folder| root.join(folder).is_dir())
            && fs::read_dir(&root)?
                .filter_map(|e| e.ok())
                .all(|e| e.file_type().is_ok_and(|t| t.is_dir()) || !is_entry_code(&e.path()))
        {
            ensure!(
                !is_link(&fs::symlink_metadata(dirs[0].path())?),
                "O diretório é um link."
            );
            root = dirs[0].path();
        } else {
            return Ok(root);
        }
    }
}

fn is_entry_code(path: &Path) -> bool {
    is_native(path) || is_script(path) || is_addon(path)
}

pub fn is_document(path: &Path) -> bool {
    let ext = extension(path);
    if matches!(ext.as_str(), "md" | "rst" | "pdf") {
        return true;
    }
    // Dados de runtime que usam extensão de texto: nunca são documentação.
    // (ex.: recipe.txt e lang_pt-BR.txt do NMVI/MyRyde, sizes.txt do PersistentCars,
    // lang_*.txt das missões)
    let lname = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let stem_l = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if lname == "recipe.txt"
        || lname == "sizes.txt"
        || lname == "nogo.txt"
        || lname == "places.txt"
        || lname == "game-dir.txt"
        || (lname.starts_with("lang") && lname.ends_with(".txt"))
        || stem_l.starts_with("lang_")
        || matches!(
            ext.as_str(),
            "toml" | "yaml" | "yml" | "json" | "xml" | "csv" | "tsv" | "ini" | "cfg" | "conf"
        )
    {
        return false;
    }
    let textual = matches!(
        ext.as_str(),
        "" | "txt" | "md" | "rst" | "html" | "htm" | "pdf" | "rtf"
    );
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if matches!(name.as_str(), "copying.lesser" | "copying.lib") {
        return true;
    }
    if !textual {
        return false;
    }
    if path
        .iter()
        .take(path.iter().count().saturating_sub(1))
        .any(|part| {
            matches!(
                part.to_string_lossy().to_ascii_lowercase().as_str(),
                "licenses" | "licences" | "license" | "licence"
            )
        })
    {
        return true;
    }
    // Pasta "docs" só é documentação se o arquivo tiver nome de documento.
    let in_docs = path
        .iter()
        .take(path.iter().count().saturating_sub(1))
        .any(|part| part.to_string_lossy().eq_ignore_ascii_case("docs"));
    let stem = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let base = stem.split(['-', '_', '.', ' ']).next().unwrap_or_default();
    let named = matches!(
        base,
        "license"
            | "licence"
            | "licensing"
            | "licenca"
            | "licença"
            | "copying"
            | "ofl"
            | "notice"
            | "notices"
            | "readme"
            | "changelog"
            | "install"
            | "instructions"
            | "credits"
    ) || matches!(stem.as_str(), "third-party-notices" | "third_party_notices");
    named && (textual || in_docs)
}

pub fn excluded(path: &Path) -> bool {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    matches!(
        extension(path).as_str(),
        "exe"
            | "msi"
            | "bat"
            | "cmd"
            | "ps1"
            | "vbs"
            | "sh"
            | "lnk"
            | "url"
            | "reg"
            | "zip"
            | "7z"
            | "rar"
            | "tar"
            | "gz"
            | "log"
    ) || name == "contractor-install.json"
        || name == "thumbs.db"
        || name == "desktop.ini"
}


/// Arquivo do carregador (VISE/ViceHook): config, perfis, proxy e bridges.
pub fn loader_file(path: &Path) -> bool {
    let lower = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('/').filter(|s| !s.is_empty()).collect();
    let Some(name) = parts.last() else {
        return false;
    };
    match *name {
        "vise.ini"
        | "visehook.ini"
        | "vise_core.dll"
        | "vise-bundle.json"
        | "xinput1_4.dll"
        | "vicehook.dll"
        | "vicemenu.asi"
        | "vise-menu.asi"
        | "vise-luau.asi"
        | "vise-mnk.asi"
        | "vise-vfs.asi"
        | "vise-vfs.ini" => true,
        file => parts.contains(&"profiles") && file.ends_with(".json"),
    }
}

/// Qual carregador o plano é (será instalado ou atualizado), pelos arquivos.
pub fn loader_kind(paths: &[PathBuf]) -> Option<&'static str> {
    let has = |n: &str| paths.iter().any(|p| p.file_name().is_some_and(|f| f.eq_ignore_ascii_case(n)));
    if has("vise_core.dll")
        || (has("xinput1_4.dll") && paths.iter().any(|p| p.starts_with("profiles")))
    {
        Some("VISE")
    } else if has("ViceHook.dll") || has("ViceMenu.asi") {
        Some("ViceHook")
    } else {
        None
    }
}

impl Package {
    /// Impressão digital do conteúdo do pacote (caminhos + SHA-256 dos arquivos),
    /// usada para reconhecer com segurança o mesmo mod em atualizações.
    pub fn fingerprint(&self) -> Result<String> {
        let mut files = Vec::new();
        regular_files(&self.root, &mut files)?;
        let mut lines: Vec<String> = Vec::new();
        for file in &files {
            let rel = file.strip_prefix(&self.root)?;
            if is_document(rel) {
                continue;
            }
            let hash = crate::library::hash(file)?;
            lines.push(format!("{}\t{hash}", rel.to_string_lossy().replace('\\', "/").to_lowercase()));
        }
        lines.sort();
        use sha2::{Digest, Sha256};
        let mut sha = Sha256::new();
        for line in &lines {
            sha.update(line.as_bytes());
            sha.update(b"\n");
        }
        Ok(format!("{:x}", sha.finalize()))
    }

    pub fn identity(&self) -> crate::library::PackageId {
        crate::library::PackageId {
            hash: self.fingerprint().ok(),
            files: None,
            name: Some(self.name.clone()),
            catalog: self.catalog.as_ref().map(|e| e.id.clone()),
        }
    }

    pub fn open(source: &Path) -> Result<Self> {
        let meta = fs::symlink_metadata(source).context("Não foi possível abrir a origem.")?;
        ensure!(!is_link(&meta), "Escolha a pasta ou arquivo original.");
        let name = if meta.is_dir() {
            source.file_name()
        } else {
            source.file_stem()
        }
        .context("Sem nome de pacote.")?
        .to_string_lossy()
        .into_owned();
        let (root, staging) = if meta.is_dir() {
            (source.to_path_buf(), None)
        } else if is_entry_code(source) {
            let stage = tempfile::tempdir()?;
            fs::copy(
                source,
                stage
                    .path()
                    .join(source.file_name().context("Arquivo sem nome.")?),
            )?;
            (stage.path().to_owned(), Some(stage))
        } else {
            ensure!(
                matches!(
                    extension(source).as_str(),
                    "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "bz2"
                ),
                "Selecione ZIP, 7Z, RAR, TAR ou uma pasta."
            );
            let stage = tempfile::tempdir()?;
            (unpack(source, stage.path())?, Some(stage))
        };
        // Match the private copy, even when the original was renamed or replaced.
        let catalog = match &staging {
            Some(stage) if !is_entry_code(source) => catalog_entry(
                &stage
                    .path()
                    .join("archive")
                    .with_extension(extension(source)),
            )?,
            _ => None,
        };
        let root = payload_root(root)?;
        // Sem hash no catálogo: reconhece a ficha pelo nome dos arquivos/nome do pacote.
        // Assim o ZIP pode ser recompactado/renomeado sem perder a ficha (sem manter hash).
        let (catalog, catalog_match) = if let Some(entry) = catalog {
            (Some(entry.clone()), Some("hash"))
        } else {
            let mut files = vec![];
            regular_files(&root, &mut files)?;
            let payload: Vec<String> = files
                .iter()
                .filter_map(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .collect();
            let paths: Vec<_> = files
                .iter()
                .filter_map(|p| p.strip_prefix(&root).ok().map(Path::to_path_buf))
                .collect();
            match catalog_by_content(&name, &payload, &paths) {
                Some((entry, how)) => (Some(entry), Some(how)),
                None => (None, None),
            }
        };
        if root.join("ViceJobsBank.asi").is_file() {
            let mut files = vec![];
            regular_files(&root, &mut files)?;
            let archives: Vec<_> = files
                .iter()
                .filter(|p| {
                    p.parent() == Some(root.as_path())
                        && extension(p) == "zip"
                        && p.file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_lowercase()
                            .starts_with("vicejobs-")
                })
                .collect();
            if let Some(inner) = archives.first() {
                ensure!(archives.len() == 1, "Escolha uma única versão do ViceJobs.");
                let stage = tempfile::tempdir()?;
                let content = unpack(inner, stage.path())?;
                let mut scripts = vec![];
                regular_files(&content, &mut scripts)?;
                ensure!(
                    content.join("scripts/vicejobs/main.lua").is_file()
                        && scripts
                            .iter()
                            .all(|p| p.starts_with(content.join("scripts/vicejobs"))),
                    "Estrutura inesperada no ZIP interno do ViceJobs."
                );
                let output = stage.path().join("payload");
                fs::create_dir(&output)?;
                fs::rename(content, output.join("mods"))?;
                fs::copy(
                    root.join("ViceJobsBank.asi"),
                    output.join("mods/ViceJobsBank.asi"),
                )?;
                for doc in files
                    .iter()
                    .filter(|p| p.parent() == Some(root.as_path()) && is_document(p))
                {
                    fs::copy(doc, output.join(doc.file_name().unwrap()))?;
                }
                return Ok(Self {
                    name,
                    catalog,
                    catalog_match,
                    root: output,
                    _staging: Some(stage),
                });
            }
        }
        Ok(Self {
            name,
            catalog,
            catalog_match,
            root,
            _staging: staging,
        })
    }

    /// Pasta raiz extraída do pacote (cópia temporária, só leitura).
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn payload_file(&self, relative: &Path) -> Result<PathBuf> {
        let path = safe_target(&self.root, relative)?;
        ensure!(
            path.is_file(),
            "Arquivo ausente no pacote oficial: {}",
            relative.display()
        );
        Ok(path)
    }

    pub fn plan(&self, destination: Destination, vise: bool) -> Result<Vec<File>> {
        if let Some(entry) = &self.catalog {
            ensure!(
                !matches!(entry.triagem.as_str(), "console" | "save_midia"),
                "{} requer um fluxo separado para console, save ou mídia. Confira a ficha LC {}.",
                entry.nome,
                entry.id
            );
        }
        let mut paths = Vec::new();
        regular_files(&self.root, &mut paths)?;
        let paths: Vec<_> = paths.into_iter().filter(|p| !excluded(p)).collect();
        let vise_bundle = paths.iter().any(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("vise_core.dll")));
        let loose_root = if destination != Destination::Auto {
            destination.label()
        } else if paths.iter().any(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
                matches!(
                    name.to_ascii_lowercase().as_str(),
                    "gloves.asi"
                        | "our-radio.asi"
                        | "hud169.dll"
                        | "vicejobsbank.asi"
                        | "calymenu.asi"
                        | "octane.asi"
                        | "octane.dll"
                        | "kerosene.asi"
                        | "vicemenu.asi"
                        | "nmvi.asi"
                        | "brianmarina.asi"
                        | "rydemissionsbank.asi"
                )
            })
        }) {
            "mods"
        } else if paths.iter().any(|p| is_native(p)) {
            if vise { "plugins" } else { "mods" }
        } else if paths.iter().any(|p| extension(p) == "luau") {
            "scripts"
        } else {
            "mods"
        };
        let has_layout = |root: &Path| {
            fs::read_dir(root)
                .into_iter()
                .flatten()
                .flatten()
                .any(|entry| {
                    entry.file_type().is_ok_and(|t| t.is_dir())
                        && entry.file_name().to_str().is_some_and(layout_directory)
                })
        };
        let radio = radio_volume_control(paths.iter().map(PathBuf::as_path));
        let reshade = paths.iter().any(|path| {
            is_addon(path)
                || path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("ReShade.ini"))
        });
        let wrappers = ["bin", "files", "Install", "runner"]
            .into_iter()
            .filter(|part| {
                let dir = self.root.join(part);
                has_layout(&dir)
                    || fs::read_dir(dir)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .any(|entry| {
                            ROOT_FILES
                                .iter()
                                .any(|name| entry.file_name().eq_ignore_ascii_case(name))
                                || is_addon(&entry.path())
                        })
            })
            .collect::<Vec<_>>();
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for from in paths {
            let relative = from.strip_prefix(&self.root)?;
            let wrapped = wrappers
                .iter()
                .find_map(|wrapper| relative.strip_prefix(wrapper).ok());
            let relative = wrapped.unwrap_or(relative);
            safe_relative(relative)?;
            let first = relative
                .iter()
                .next()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            let rest = relative.iter().skip(1).collect::<PathBuf>();
            let is_layout = layout_directory(&first) && !rest.as_os_str().is_empty();
            let to = if is_document(relative) {
                relative.to_path_buf()
            } else if destination == Destination::Auto
                && first == "scripts"
                && rest.iter().next().is_some_and(|n| {
                    n.eq_ignore_ascii_case("vicejobs") || n.eq_ignore_ascii_case("ryde_missions")
                })
            {
                Path::new("mods").join(relative)
            } else if is_layout {
                if MOD_FOLDERS.contains(&first.as_str()) {
                    Path::new(&first).join(rest)
                } else {
                    relative.to_path_buf()
                }
            } else if rest.as_os_str().is_empty()
                && (ROOT_FILES.contains(&first.as_str())
                    || is_addon(relative)
                    || (reshade && extension(relative) == "ini")
                    || (radio
                        && matches!(
                            first.as_str(),
                            "radio_style.ini" | "oswald-semibold.ttf" | "promptfont.ttf"
                        )))
            {
                relative.to_path_buf()
            } else if destination == Destination::Auto
                && matches!(
                    first.as_str(),
                    "vicedealerships.asi" | "grooveanywhere.asi" | "fr-keep-launcher.asi"
                )
            {
                Path::new("plugins").join(relative)
            } else if destination == Destination::Auto
                && relative
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("ViceHook.dll"))
            {
                if vise_bundle { PathBuf::from("ViceHook.dll") } else { Path::new("mods").join("ViceHook.dll") }
            } else if destination == Destination::Auto && extension(&from) == "luau" {
                Path::new("scripts").join(relative)
            } else if destination == Destination::Auto && extension(&from) == "lua" {
                Path::new("mods").join(relative)
            } else {
                Path::new(loose_root).join(relative)
            };
            ensure!(
                seen.insert(to.to_string_lossy().to_lowercase()),
                "Destino duplicado: {}",
                to.display()
            );
            result.push(File { from, to });
        }
        ensure!(
            result.iter().any(|f| !is_document(&f.to)),
            "Nenhum arquivo de mod encontrado. O pacote contém apenas documentação ou instaladores."
        );
        result.sort_by(|a, b| a.to.cmp(&b.to));
        Ok(result)
    }

    /// Plano com a família do loader escolhida explicitamente:
    /// - `Vise`: `.asi` em `plugins/`, `.luau` em `scripts/` (o que o
    ///   `plan(destination, vise = true)` já faz);
    /// - `ViceHook`: `.asi`/`.dll` em `mods/` (convenção do ViceHook/ViceMenu);
    ///   `.luau` e `.lua` continuam em `scripts/`/`mods/`.
    /// Documentos e arquivos de layout já definidos no pacote não se movem.
    pub fn plan_for(&self, destination: Destination, family: Option<crate::loader::Family>) -> Result<Vec<File>> {
        // `plan(.., vise = true)` já usa `plugins/` para nativos (.asi/.dll) e
        // `scripts/` para `.luau` (convenção VISE); `vise = false` usa `mods/`
        // (ViceHook). O destino explícito do usuário continua vencendo os dois.
        self.plan(destination, family == Some(crate::loader::Family::Vise))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_match_by_content_ignores_zip_hash() {
        // Mesmo com o ZIP renomeado/recompactado (hash diferente), a ficha é
        // reconhecida pelo nome do arquivo principal.
        let entry = catalog_by_content(
            "quick-arsenal-renomeado",
            &["QuickArsenal.asi".into(), "THIRD-PARTY.txt".into()],
            &[PathBuf::from("QuickArsenal.asi")],
        );
        let (entry, how) = entry.expect("Quick Arsenal deve ser reconhecido pelos arquivos");
        assert_eq!(entry.id, "250447");
        assert_eq!(how, "arquivo");
    }

    #[test]
    fn archive_formats_keep_layout_and_unicode() {
        let t = tempfile::tempdir().unwrap();
        let payload = t.path().join("payload");
        fs::create_dir_all(payload.join("plugins")).unwrap();
        fs::write(payload.join("plugins/Ação.asi"), b"fixture").unwrap();
        for format in ["zip", "7zip"] {
            let archive =
                t.path()
                    .join("probe")
                    .with_extension(if format == "zip" { "zip" } else { "7z" });
            let output = tar()
                .args(["--format", format, "-cf"])
                .arg(&archive)
                .arg("-C")
                .arg(&payload)
                .arg("plugins")
                .output()
                .unwrap();
            checked(output).unwrap();
            let pkg = Package::open(&archive).unwrap();
            let files = pkg.plan(Destination::Auto, true).unwrap();
            assert_eq!(files[0].to, Path::new("plugins").join("Ação.asi"));
            assert_eq!(fs::read(&files[0].from).unwrap(), b"fixture");
        }
        // A minimal RAR4 archive with one stored, inert file.
        let hex = "526172211a0700cf907300000d00000000000000973e7400803100070000000700000002ee40e505000021501430110020000000706c7567696e732f70726f62652e6173696669787475726504b07b00000700";
        let bytes: Vec<_> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let archive = t.path().join("probe.rar");
        fs::write(&archive, bytes).unwrap();
        let pkg = Package::open(&archive).unwrap();
        let files = pkg.plan(Destination::Auto, true).unwrap();
        assert_eq!(files[0].to, Path::new("plugins").join("probe.asi"));
        assert_eq!(fs::read(&files[0].from).unwrap(), b"fixture");
    }

    #[test]
    fn unsafe_destinations_are_rejected() {
        for name in [
            "../outside.asi",
            "/outside.asi",
            "file.asi:stream",
            "CON.txt",
            "x/LPT1.log",
        ] {
            assert!(safe_relative(Path::new(name)).is_err(), "{name}");
        }
    }
}

#[cfg(test)]
mod nmvi_tests {
    use super::*;

    fn check_plan(source: &Path) {
        let package = Package::open(source).unwrap();
        for mode in Destination::ALL {
            let plan = package.plan(mode, true).unwrap();
            assert!(contains_nmvi(&plan));
            for expected in [
                "NativeUIVI-probe/stream/clients/marina/recipe.txt",
                "NativeUIVI-probe/stream/clients/marina/client.ini",
                "plugins/vise-vfs.asi",
                "mods/brianmarina.asi",
                "scripts/nmvi_app_personal_vessel.png",
                "vise-vfs.ini",
            ] {
                let expected = Path::new(expected);
                assert!(runner_destination(expected));
                assert!(
                    plan.iter().any(|f| f.to == expected),
                    "missing {expected:?}"
                );
            }
            assert!(
                plan.iter()
                    .all(|f| runner_destination(&f.to) || is_document(&f.to))
            );
        }
    }

    #[test]
    fn marina_layout_in_package() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("package/bin");
        for path in [
            "NativeUIVI-probe/stream/clients/marina/recipe.txt",
            "NativeUIVI-probe/stream/clients/marina/client.ini",
            "plugins/vise-vfs.asi",
            "mods/brianmarina.asi",
            "mods/NMVI.asi",
            "scripts/nmvi_app_personal_vessel.png",
            "vise-vfs.ini",
        ] {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"fixture").unwrap();
        }
        check_plan(t.path());
        let dll = t.path().join("ViceHook.dll");
        fs::write(&dll, b"fixture").unwrap();
        let plugin = Package::open(&dll).unwrap();
        assert_eq!(
            plugin.plan(Destination::Auto, true).unwrap()[0].to,
            Path::new("mods/ViceHook.dll")
        );
    }

    #[test]
    #[ignore = "fixture local do release oficial"]
    fn official_marina_zip() {
        let path = std::env::var_os("VICE_MODS_TEST_MARINA_ZIP")
            .expect("Defina VICE_MODS_TEST_MARINA_ZIP");
        check_plan(Path::new(&path));
    }
}

#[cfg(test)]
mod catalog_layout_tests {
    use super::*;

    #[test]
    fn shvi_reshade_and_shader_layouts() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("package");
        for (source, _) in [
            ("Install/shvi/plugins/DeadVice.asi", ""),
            ("Install/shvi/plugins/DeadVice.ini", ""),
            ("Install/xinput1_4.dll", ""),
            ("renderer.addon64", ""),
            ("ReShade.ini", ""),
            ("reshade-shaders/Shaders/Filter.fx", ""),
            ("shader-replace/0123456789abcdef.compute.dxil", ""),
        ] {
            let file = root.join(source);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"fixture").unwrap();
        }
        let p = Package::open(&root).unwrap();
        let plan = p.plan(Destination::Plugins, true).unwrap();
        for expected in [
            "shvi/plugins/DeadVice.asi",
            "shvi/plugins/DeadVice.ini",
            "xinput1_4.dll",
            "renderer.addon64",
            "ReShade.ini",
            "reshade-shaders/Shaders/Filter.fx",
            "shader-replace/0123456789abcdef.compute.dxil",
        ] {
            let expected = Path::new(expected);
            assert!(
                plan.iter().any(|f| f.to == expected),
                "missing {expected:?}"
            );
            assert!(runner_destination(expected));
        }
    }
}
