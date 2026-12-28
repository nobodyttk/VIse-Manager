use crate::package::{self, File, MOD_FOLDERS, safe_relative, safe_target};
use anyhow::{Context, Result, bail, ensure};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, OpenOptions},
    io::{self, Seek, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const STATE: &str = ".vice-mods";
/// Executáveis das engines Larp, VODKA e forks (ordem de preferência).
const ENGINES: [&str; 12] = [
    "larp.exe",
    "larp-znver5.exe",
    "larp-alderlake.exe",
    "vodka.exe",
    "vodka-znver5.exe",
    "vodka-continued.exe",
    "tequila.exe",
    "larpcity.exe",
    "victory.exe",
    "revictory.exe",
    "darner.exe",
    "clancy.exe",
];

/// Engine reconhecida pelo nome do executável e/ou pelo projeto de origem.
/// Todas rodam o mesmo título (`game_scarlett_master.exe`), mas cada uma tem
/// seu executável, suas variáveis de ambiente, seus comandos e sua pasta
/// de mods. Conferido no código dos projetos:
/// - Larp More Better (`larp-launcher.exe` + `recomplauncher.json`).
/// - VODKA (`vodka.exe`, skuza-oss/vodka e forks que usam o mesmo nome).
/// - VODKA-RDNA (`vodka.exe` da VGLALALA; idem, com `vodka-znver5.exe`).
/// - Tequila (`tequila.exe`, recompdev/tequila; fork do VODKA).
/// - VIne-xmem / Victory (`victory.exe`, tommiehansen/VIne-xmem).
/// - Darner (`darner.exe`, TrustNo1/Darner).
/// - Clancy (`clancy.exe` em `bin\`, ka1qux/clancy-larp).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Larp,
    Vodka,
    VodkaRdna,
    Tequila,
    Xnmem,
    Darner,
    Clancy,
}

impl Engine {
    /// Nome exibido no cabeçalho ("LEONIDA · VODKA").
    pub fn label(self) -> &'static str {
        match self {
            Self::Larp => "LARP MORE BETTER",
            Self::Vodka => "VODKA",
            Self::VodkaRdna => "VODKA RDNA",
            Self::Tequila => "TEQUILA",
            Self::Xnmem => "VINE XMEM",
            Self::Darner => "DARNER",
            Self::Clancy => "CLANCY",
        }
    }

    /// Pasta de dados/mods em `%LOCALAPPDATA%` desta engine (ver docs acima).
    pub fn local_mod_folder(self) -> &'static str {
        match self {
            Self::Larp | Self::Vodka | Self::VodkaRdna | Self::Tequila => "larp",
            Self::Xnmem => "victory",
            Self::Darner => "darner",
            Self::Clancy => "clancy",
        }
    }

}

/// Descobre qual engine está instalada. O nome do executável decide; arquivos do
/// projeto só desempatam variantes que compartilham o mesmo exe (VODKA-RDNA,
/// Larp More Better). `bin_dir` é a pasta onde o exe da engine foi encontrado
/// (ex.: `<root>/bin` ou a própria `bin`).
fn detect_engine(root: &Path, engine_dir: &Path) -> Engine {
    let has = |name: &str| engine_dir.join(name).is_file();
    if has("darner.exe") {
        return Engine::Darner;
    }
    if has("clancy.exe") || engine_dir.join("bin/clancy.exe").is_file() {
        return Engine::Clancy;
    }
    if has("tequila.exe") {
        return Engine::Tequila;
    }
    if has("victory.exe") || has("revictory.exe") {
        return Engine::Xnmem;
    }
    if has("vodka.exe") || has("vodka-znver5.exe") || has("vodka-continued.exe") {
        return if has("vodka-znver5.exe") { Engine::VodkaRdna } else { Engine::Vodka };
    }
    if root.join("larp-launcher.exe").is_file() && root.join("recomplauncher.json").is_file() {
        return Engine::Larp;
    }
    if has("larp.exe") || has("larp-znver5.exe") || has("larp-alderlake.exe") || has("larpcity.exe") {
        return Engine::Larp;
    }
    Engine::Larp
}

#[derive(Clone, Debug)]
pub struct Runner {
    pub root: PathBuf,
    pub engine: PathBuf,
    pub launcher: Option<PathBuf>,
}

impl Runner {
    pub fn open(path: &Path) -> Result<Self> {
        let launcher = path.is_file().then(|| fs::canonicalize(path)).transpose()?;
        let path = match &launcher {
            Some(exe) => exe.parent().context("Executável sem diretório.")?,
            None => path,
        };
        let path = fs::canonicalize(path).context("Pasta da instalação não encontrada.")?;
        if ENGINES.iter().any(|name| path.join(name).is_file()) {
            let root = if path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
            {
                path.parent().unwrap_or(&path).to_path_buf()
            } else {
                path.clone()
            };
            return Ok(Self { root, engine: path, launcher });
        }
        let engine = path.join("bin");
        if ENGINES.iter().any(|name| engine.join(name).is_file()) {
            ensure!(
                !package::is_link(&fs::symlink_metadata(&engine)?),
                "A pasta bin é um link. Selecione a pasta real."
            );
            return Ok(Self { root: path, engine, launcher });
        }
        bail!("Selecione a pasta com larp.exe, vodka.exe, tequila.exe, victory.exe, darner.exe, clancy.exe ou a pasta que contém bin.")
    }

    pub fn launcher_program(&self) -> Option<PathBuf> {
        if let Some(path) = &self.launcher {
            return path.is_file().then(|| path.clone());
        }
        let names: &[&str] = match self.engine_kind() {
            Engine::Larp => &["larp-launcher.exe"],
            Engine::Vodka if self.engine.join("vodka-continued.exe").is_file() => &["vodka-continued-launcher.exe"],
            Engine::Clancy => &["Clancy Launcher.exe", "clancy-launcher.exe"],
            _ => &[],
        };
        names.iter().map(|name| self.root.join(name)).find(|path| path.is_file())
    }

    pub fn discover() -> Option<Self> {
        let mut bases = vec![std::env::current_dir().ok()?];
        if let Ok(exe) = std::env::current_exe() {
            bases.extend(exe.ancestors().skip(1).take(4).map(Path::to_path_buf));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            bases.push(PathBuf::from(local));
        }
        let mut candidates = vec![];
        for base in bases {
            if let Ok(runner) = Self::open(&base) {
                candidates.push(runner);
            }
            for entry in fs::read_dir(base).into_iter().flatten().flatten() {
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if (name.contains("larp")
                        || name.contains("vodka")
                        || name.contains("victory")
                        || name.contains("tequila")
                        || name.contains("darner")
                        || name.contains("clancy")
                        || name.contains("xmem"))
                        && let Ok(runner) = Self::open(&entry.path())
                    {
                        candidates.push(runner);
                    }
                }
            }
        }
        candidates.sort_by_key(|r| {
            (
                !r.engine.join("contractor-install.json").exists(),
                !r.root.join("larp-launcher.exe").exists(),
                r.root.clone(),
            )
        });
        candidates.into_iter().next()
    }

    /// Pastas de mods desta instalação, na ordem em que a engine carrega:
    /// - `mods` ao lado do exe da engine e `mods` na raiz da instalação;
    /// - `%LOCALAPPDATA%/<pasta da engine>/mods` (exceto LARP);
    /// - `mods/vise` (VIne-xmem/Victory) para VISE.
    pub fn mod_folders(&self) -> Vec<PathBuf> {
        let mut paths = vec![self.engine.join("mods"), self.root.join("mods")];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let kind = self.engine_kind();
            if kind != Engine::Larp {
                paths.push(PathBuf::from(local).join(kind.local_mod_folder()).join("mods"));
            }
            if kind == Engine::Vodka {
                // Builds antigos do VODKA usavam VODKA em maiúsculas.
                paths.push(PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("VODKA").join("mods"));
            }
            if kind == Engine::Xnmem {
                paths.push(PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("victory").join("mods").join("vise"));
            }
        }
        paths.retain(|folder| folder.is_dir());
        paths.sort();
        paths.dedup();
        paths
    }

    /// VISE detectado: `vise_core.dll` na pasta da engine, numa pasta de mods
    /// (`mods/`), em `mods/vise` (VIne-xmem/Victory) ou num `mods\` da instalação.
    pub fn vise(&self) -> bool {
        if self.engine.join("vise_core.dll").is_file() {
            return true;
        }
        self.mod_folders().iter().any(|folder| {
            folder.join("vise_core.dll").is_file() || folder.join("vise").join("vise_core.dll").is_file()
        })
    }

    /// ViceHook instalado em qualquer pasta de mods que a engine carrega.
    pub fn vicehook(&self) -> bool {
        self.mod_folders().iter().any(|folder| folder.join("ViceHook.dll").is_file())
    }

    pub fn has_vicehook_runtime(&self) -> bool {
        self.engine.join("ViceHook.dll").is_file() || self.vicehook()
    }

    pub fn vice_menu_folders(&self) -> Vec<PathBuf> {
        let mut paths = vec![self.engine.join("mods"), self.root.join("mods")];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            // Cada engine tem sua pasta local (ver `Engine::local_mod_folder`);
            // VODKA usa "larp" (é o namespace do projeto larp no disco).
            paths.push(PathBuf::from(local).join(self.engine_kind().local_mod_folder()).join("mods"));
            // Alguns builds do VODKA antigos usavam VODKA em maiúsculas.
            if self.standard_vodka() {
                paths.push(PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("VODKA").join("mods"));
            }
        }
        paths.sort();
        paths.dedup();
        paths.retain(|folder| {
            folder.join("ViceHook.dll").is_file() && folder.join("ViceMenu.asi").is_file()
        });
        paths
    }

    /// Engine desta instalação (VODKA, Tequila, Darner, Clancy, etc.).
    pub fn engine_kind(&self) -> Engine {
        detect_engine(&self.root, &self.engine)
    }

    pub fn standard_vodka(&self) -> bool {
        self.engine_kind() == Engine::Vodka
    }

    pub fn more_better(&self) -> bool {
        self.engine_kind() == Engine::Larp
            && self.root.join("larp-launcher.exe").is_file()
            && self.root.join("recomplauncher.json").is_file()
    }

    fn store(&self) -> Result<PathBuf> {
        safe_target(&self.engine, Path::new(STATE))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Enabled,
    Disabled,
    Partial,
}

impl Status {
    pub fn label(self) -> String {
        crate::i18n::t(match self {
            Self::Enabled => "Ativo",
            Self::Disabled => "Desativado",
            Self::Partial => "Incompleto",
        })
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub title: String,
    pub origin: &'static str,
    pub status: Status,
    pub files: Vec<PathBuf>,
    pub id: Option<String>,
    pub can_register: bool,
    /// Todos os arquivos do manifesto estão em `disabled/` (mod parado e intacto).
    pub reversible: bool,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    sha256: String,
}
#[derive(Serialize, Deserialize)]
struct Manifest {
    name: String,
    files: Vec<Entry>,
    /// Identidade do pacote (hashes/conteúdo), usada para reconhecer a atualização
    /// do mesmo mod quando o nome muda. Ausente em registros antigos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    package: Option<PackageId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageId {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
}

#[derive(Deserialize)]
struct Contractor {
    files: Vec<ContractorFile>,
}
#[derive(Deserialize)]
struct ContractorFile {
    path: PathBuf,
}

fn contractor_files(runner: &Runner) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let descriptor = runner.engine.join("contractor-install.json");
    if let Ok(text) = fs::read_to_string(descriptor) {
        let m: Contractor = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
        for f in m.files {
            let first = f.path.iter().next().unwrap_or_default().to_string_lossy();
            let name = f.path.file_name().unwrap_or_default().to_string_lossy();
            let is_disguise_icon = first == "scripts"
                && f.path
                    .starts_with(Path::new("scripts").join("lib").join("disguise"))
                && name.starts_with("contractor_");
            if (first == "scripts" || first == "plugins")
                && (name.starts_with("contractor") || is_disguise_icon)
                && safe_target(&runner.engine, &f.path)?.is_file()
            {
                files.push(f.path);
            }
        }
    }
    if files.is_empty() && runner.engine.join("scripts/contractor.luau").is_file() {
        for relative in [
            "scripts/contractor.luau",
            "scripts/contractor_cover.luau",
            "scripts/contractor_moves.luau",
            "plugins/contractor-dress.asi",
            "plugins/contractor-pay.asi",
            "plugins/contractor-helper.bin",
        ] {
            let relative = PathBuf::from(relative);
            if safe_target(&runner.engine, &relative)?.is_file() {
                files.push(relative);
            }
        }
    }
    Ok(files)
}

fn load_manifest(dir: &Path) -> Result<Manifest> {
    let path = safe_target(dir, Path::new("manifest.json"))?;
    let mut manifest: Manifest = serde_json::from_reader(fs::File::open(path)?)?;
    ensure!(!manifest.files.is_empty(), "Registro de mod vazio.");
    for entry in &manifest.files {
        safe_relative(&entry.path)?;
        ensure!(
            package::runner_destination(&entry.path),
            "Destino inválido no registro."
        );
    }
    // Registros antigos podem ter a mesma licença/README em mais de uma pasta do
    // pacote (ex.: plugins/LICENSE e mods/LICENSE): documentos duplicados são fundidos
    // (fica a primeira entrada) para que o mod funcione no gerenciador.
    let mut seen: HashSet<String> = HashSet::new();
    let mut keep = Vec::with_capacity(manifest.files.len());
    for (i, entry) in manifest.files.iter().enumerate() {
        if package::is_document(&entry.path) && !seen.insert(path_key(&entry.path)) {
            continue;
        }
        keep.push(i);
    }
    let mut files = Vec::with_capacity(keep.len());
    let mut source = std::mem::take(&mut manifest.files).into_iter();
    let mut next = 0usize;
    let mut idx = 0usize;
    while let Some(entry) = source.next() {
        if keep.get(next) == Some(&idx) {
            files.push(entry);
            next += 1;
        }
        idx += 1;
    }
    manifest.files = files;
    let mut unique: HashSet<String> = HashSet::new();
    for entry in &manifest.files {
        ensure!(
            unique.insert(path_key(&entry.path)),
            "Caminhos duplicados no registro."
        );
    }
    Ok(manifest)
}

fn path_key(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").to_lowercase()
}

/// Configuração do usuário que os carregadores compartilham (vise.ini, vise-vfs.ini e os
/// perfis em `profiles/*.json`): numa troca de carregador ela fica, a menos que o pacote
/// novo traga a sua própria cópia.
/// Devolve à instalação os configs compartilhados do registro antigo que o plano novo não
/// trouxe e que ficaram parkados no `disabled/` dele. Rodar só depois de a ativação dar
/// certo e antes de apagar a pasta do registro antigo.
fn restore_shared_configs(
    runner: &Runner,
    old_dir: &Path,
    old: &Manifest,
    plan: &[File],
) -> Result<()> {
    let plan_keys: HashSet<String> = plan.iter().map(|f| path_key(&f.to)).collect();
    for e in &old.files {
        if !shared_loader_config(&e.path) || plan_keys.contains(&path_key(&e.path)) {
            continue;
        }
        let parked = basement(old_dir, &e.path)?;
        let live = safe_target(&runner.engine, &e.path)?;
        if !parked.is_file() || live.exists() {
            continue;
        }
        if let Some(parent) = live.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = move_file(&parked, &live);
    }
    Ok(())
}

pub fn shared_loader_config(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.to_ascii_lowercase());
    matches!(name.as_deref(), Some("vise.ini") | Some("vise-vfs.ini"))
        || (package::loader_file(path) && package::extension(path) == "json")
}

fn basement(dir: &Path, path: &Path) -> Result<PathBuf> {
    // Caminhos vindos dos planos podem misturar separadores (`profiles\x.json` no
    // Windows ou `profiles/x.json` em testes/planejamento); normaliza para o mesmo lugar.
    let normalized = path.to_string_lossy().replace('\\', "/");
    safe_target(dir, &Path::new("disabled").join(normalized))
}

fn make_managed(runner: &Runner, dir: &Path, id: String) -> Result<Row> {
    let m = load_manifest(dir)?;
    let mut active = 0;
    let mut passive = 0;
    let mut total = 0;
    for e in &m.files {
        if package::is_document(&e.path) {
            // Licenças, avisos e documentação não são arquivos de runtime: não contam
            // para o estado do mod (CODEX, "Conflitos falsos com licenças").
            continue;
        }
        total += 1;
        let live = safe_target(&runner.engine, &e.path)?.is_file();
        let stored = basement(dir, &e.path)?.is_file();
        active += usize::from(live && !stored);
        passive += usize::from(!live && stored);
    }
    if total == 0 {
        // Só documentação no manifesto: segue o que informa o gerenciador antigo.
        for e in &m.files {
            let live = safe_target(&runner.engine, &e.path)?.is_file();
            let stored = basement(dir, &e.path)?.is_file();
            active += usize::from(live || stored);
        }
        total = m.files.len();
    }
    let status = if active == total {
        Status::Enabled
    } else if passive == total {
        Status::Disabled
    } else {
        Status::Partial
    };
    let reversible = passive == total;
    Ok(Row {
        title: m.name,
        origin: "Gerenciado",
        status,
        id: Some(id),
        files: m.files.into_iter().map(|e| e.path).collect(),
        can_register: false,
        reversible,
    })
}

fn list_tree(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if package::is_link(&meta) || entry.file_name() == ".data" {
            continue;
        }
        if meta.is_dir() {
            list_tree(&path, out)?;
        } else if meta.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

pub fn inspect(runner: &Runner) -> Result<Vec<Row>> {
    let mut rows = vec![];
    let mut used = HashSet::new();
    let store = runner.store()?;
    if store.is_dir() {
        for dir in fs::read_dir(store)? {
            let dir = dir?;
            if !dir.file_type()?.is_dir()
                || !dir.path().join("manifest.json").is_file()
                || package::is_link(&fs::symlink_metadata(dir.path())?)
            {
                continue;
            }
            let row = make_managed(
                runner,
                &dir.path(),
                dir.file_name().to_string_lossy().into_owned(),
            )?;
            used.extend(row.files.iter().map(|p| path_key(p)));
            rows.push(row);
        }
    }
    let mut contractor = contractor_files(runner)?;
    contractor.retain(|p| !used.contains(&path_key(p)));
    if !contractor.is_empty() {
        used.extend(contractor.iter().map(|p| path_key(p)));
        rows.push(Row {
            title: "O Contratado / The Contractor".into(),
            origin: "Detectado",
            status: Status::Enabled,
            files: contractor,
            id: None,
            can_register: true,
            reversible: false,
        });
    }
    if runner.vise() {
        let managed_core = used.contains("vise_core.dll");
        let mut files = vec![];
        for p in [
            "vise_core.dll",
            "xinput1_4.dll",
            "vise.ini",
            "plugins/vise-luau.asi",
            "scripts/lib/game_ui.luau",
            "scripts/lib/game_ui_native.luau",
            "scripts/lib/list_menu_helpers.luau",
            "scripts/lib/math_helpers.luau",
            "scripts/lib/menu_bridge.luau",
            "scripts/lib/prompt_helpers.luau",
            "scripts/lib/ui_kit_atlas.png",
            "scripts/lib/ui_kit_draw.luau",
            "scripts/lib/ui_kit_font.luau",
            "scripts/lib/vehicle_helpers.luau",
            "scripts/lib/vise_helpers.luau",
            "scripts/lib/world_helpers.luau",
        ] {
            let p = PathBuf::from(p);
            // Uma configuração preservada não representa outro VISE instalado.
            if managed_core && shared_loader_config(&p) {
                continue;
            }
            if !used.contains(&path_key(&p)) && runner.engine.join(&p).is_file() {
                used.insert(path_key(&p));
                files.push(p);
            }
        }
        if !files.is_empty() {
            rows.push(Row {
                title: "VISE".into(),
                origin: "Carregador",
                status: Status::Enabled,
                files,
                id: None,
                can_register: false,
                reversible: false,
            });
        }
    }
    for base in [&runner.engine, &runner.root]
        .into_iter()
        .take(if runner.engine == runner.root { 1 } else { 2 })
    {
        for folder in MOD_FOLDERS {
            let relative_root = if folder == "shvi" {
                Path::new("shvi/plugins")
            } else {
                Path::new(folder)
            };
            let root = safe_target(base, relative_root)?;
            if !root.is_dir() {
                continue;
            }
            let mut found = Vec::new();
            list_tree(&root, &mut found)?;
            let mut groups: BTreeMap<(String, bool), Vec<PathBuf>> = BTreeMap::new();
            for path in found {
                let rel = path.strip_prefix(base)?;
                if base == &runner.engine && used.contains(&path_key(rel)) {
                    continue;
                }
                let file = path.file_name().unwrap_or_default().to_string_lossy();
                let off = rel.components().any(|p| p.as_os_str() == ".disabled")
                    || file.to_lowercase().ends_with(".off")
                    || file.to_lowercase().ends_with(".disabled");
                let real = Path::new(
                    file.strip_suffix(".off")
                        .or_else(|| file.strip_suffix(".disabled"))
                        .unwrap_or(&file),
                );
                let subgroup = path.strip_prefix(&root)?;
                let group = subgroup
                    .iter()
                    .find(|part| *part != ".disabled")
                    .unwrap_or_default();
                let group = Path::new(group);
                let subdir = subgroup.iter().filter(|p| *p != ".disabled").count() > 1;
                let supported = package::is_native(real)
                    || package::is_script(real)
                    || matches!(
                        package::extension(real).as_str(),
                        "rpf" | "ytd" | "yft" | "ytyp" | "ymap" | "zmap" | "zbn"
                    );
                if subdir || supported {
                    let title = if subdir {
                        group.as_os_str()
                    } else {
                        real.file_stem().unwrap_or_default()
                    };
                    groups
                        .entry((title.to_string_lossy().into_owned(), off))
                        .or_default()
                        .push(rel.to_path_buf());
                }
            }
            for ((title, off), files) in groups {
                let can_register = base == &runner.engine
                    && !off
                    && !files.iter().any(|path| package::loader_file(path));
                rows.push(Row {
                    title,
                    origin: if base == &runner.engine {
                        "Detectado"
                    } else {
                        "Detectado na raiz"
                    },
                    status: if off {
                        Status::Disabled
                    } else {
                        Status::Enabled
                    },
                    files,
                    id: None,
                    can_register,
                    reversible: false,
                });
            }
        }
    }
    for entry in fs::read_dir(&runner.engine)? {
        let entry = entry?;
        let path = PathBuf::from(entry.file_name());
        if package::is_addon(&path)
            && !used.contains(&path_key(&path))
            && entry.file_type()?.is_file()
            && !package::is_link(&fs::symlink_metadata(entry.path())?)
        {
            rows.push(Row {
                title: path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                origin: "Add-on ReShade",
                status: Status::Enabled,
                files: vec![path],
                id: None,
                can_register: false,
                reversible: false,
            });
        }
    }
    rows.sort_by_key(|row| row.title.to_lowercase());
    Ok(rows)
}

fn stopped(_runner: &Runner) -> Result<()> {
    #[cfg(windows)]
    {
        ensure!(
            !is_game_running(_runner)?,
            "Feche o jogo antes de alterar os mods desta instalação."
        );
    }
    Ok(())
}

/// Produtos do inventário que dividem o mesmo arquivo (mesmo caminho relativo)
/// com outro mod ativo: dois mods diferentes dizendo que são "dono" de um
/// arquivo só — normalmente a versão antiga que não foi desinstalada. Compara
/// também SHA-256 de arquivos diferentes com o mesmo nome (ex.: `Menu.asi` em
/// `mods/` e em `plugins/`).
///
/// Só considera linhas com arquivos de runtime (`.dll`, `.asi`, `.lua`, `.luau`,
/// `.js`, `.mjs`, `.addon`, `.rpf`, `.ytd`, `.yft`...). Documentação e pastas
/// de `.disabled` não contam.
#[derive(Clone, Debug, serde::Serialize)]
pub struct CoOwned {
    pub path: String,
    pub owners: Vec<String>,
}

/// Retorna grupos de arquivos que pertencem a mais de um mod ativo. Só para
/// exibição (o gerenciador já bloqueia a instalação quando há conflito).
pub fn shared_files(runner: &Runner) -> Result<Vec<CoOwned>> {
    let rows = inspect(runner)?;
    let mut by_path: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in rows
        .iter()
        .filter(|r| r.status == Status::Enabled && r.id.is_some())
    {
        for file in &row.files {
            if crate::compat::inactive(file) {
                continue;
            }
            let ext = package::extension(file);
            let runtime = matches!(
                ext.as_str(),
                "dll" | "asi" | "lua" | "luau" | "js" | "mjs" | "addon" | "addon64" | "rpf" | "ytd" | "yft" | "ytyp" | "ymap" | "zmap" | "zbn"
            );
            if !runtime {
                continue;
            }
            by_path
                .entry(path_key(file))
                .or_default()
                .push(row.title.clone());
        }
    }
    let mut out = Vec::new();
    for (path, mut owners) in by_path {
        owners.sort();
        owners.dedup();
        if owners.len() > 1 {
            out.push(CoOwned { path, owners });
        }
    }
    // Mesmo nome de arquivo em caminhos diferentes, com o mesmo conteúdo
    // (duplicata ativa em janelas separadas da instalação). Só para .asi/.dll.
    let mut by_name: BTreeMap<String, Vec<(PathBuf, String)>> = BTreeMap::new();
    for row in rows
        .iter()
        .filter(|r| r.status == Status::Enabled && r.id.is_some())
    {
        for file in &row.files {
            if !matches!(package::extension(file).as_str(), "dll" | "asi")
                || crate::compat::inactive(file)
            {
                continue;
            }
            let key = file
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let sha = hash(file).unwrap_or_default();
            if sha.is_empty() {
                continue;
            }
            by_name.entry(key).or_default().push((file.clone(), sha));
        }
    }
    for (name, files) in &by_name {
        let mut unique: BTreeMap<&str, Vec<&PathBuf>> = BTreeMap::new();
        for (path, sha) in files {
            unique.entry(sha.as_str()).or_default().push(path);
        }
        for paths in unique.values().filter(|p| p.len() > 1) {
            let mut owners = Vec::new();
            for row in rows
                .iter()
                .filter(|r| r.status == Status::Enabled && r.id.is_some())
            {
                if paths.iter().any(|p| row.files.contains(p)) {
                    owners.push(row.title.clone());
                }
            }
            owners.sort();
            owners.dedup();
            out.push(CoOwned {
                path: format!("{} (cópia em {} caminhos)", name, paths.len()),
                owners,
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out.dedup_by(|a, b| a.path == b.path);
    Ok(out)
}

/// Inventário em JSON/Markdown/texto, no formato de exportação da biblioteca.
/// `lang` só afeta os rótulos de status fixos (Ativo/Desativado/Incompleto).
#[derive(Clone, Debug, serde::Serialize)]
pub struct ExportRow {
    pub title: String,
    pub status: String,
    pub origin: String,
    pub managed: bool,
    pub id: Option<String>,
    pub files: Vec<String>,
}

/// Lista de mods pronta para exportar. Inclui só linhas reais (o carregador VISE
/// e o Contratado como detectados aparecem como o resto).
pub fn export_rows(runner: &Runner) -> Result<Vec<ExportRow>> {
    let rows = inspect(runner)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let files: Vec<String> = row
            .files
            .iter()
            .map(|p| display(p))
            .collect();
        out.push(ExportRow {
            title: row.title,
            status: row.status.label(),
            origin: row.origin.to_owned(),
            managed: row.id.is_some(),
            id: row.id,
            files,
        });
    }
    Ok(out)
}

/// Conteúdo do arquivo exportado. `format` é `"json"`, `"md"` ou `"txt"`.
pub fn export_content(runner: &Runner, format: &str) -> Result<String> {
    let rows = export_rows(runner)?;
    let kind = runner.engine_kind().label();
    let engine = display(&runner.engine);
    let shared = shared_files(runner)?;
    match format {
        "json" => {
            let doc = serde_json::json!({
                "app": "VIse Manager",
                "engine": kind,
                "folder": engine,
                "exported_at": std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                "count": rows.len(),
                "mods": rows,
                "shared_files": shared,
            });
            Ok(format!("{}\n", serde_json::to_string_pretty(&doc)?))
        }
        "md" => {
            let mut text = String::new();
            text.push_str("# Mods instalados\n\n");
            text.push_str(&format!("- Engine: {kind}\n- Pasta: `{engine}`\n- Mods: {}\n\n", rows.len()));
            text.push_str("| Mod | Estado | Origem | Arquivos |\n|---|---|---|---|\n");
            for row in &rows {
                let file_count = row.files.len();
                text.push_str(&format!(
                    "| {} | {} | {} | {} |\n",
                    row.title.replace('|', "\\|"),
                    row.status,
                    row.origin,
                    file_count
                ));
            }
            if !shared.is_empty() {
                text.push_str("\n## Arquivos compartilhados por mais de um mod\n\n");
                for s in &shared {
                    text.push_str(&format!("- `{}`: {}\n", s.path, s.owners.join(", ")));
                }
            }
            Ok(text)
        }
        _ => {
            let mut text = String::new();
            text.push_str(&format!("Mods instalados ({kind} — {engine})\n"));
            text.push_str(&"=".repeat(60).to_string().as_str());
            text.push('\n');
            for row in &rows {
                text.push_str(&format!("{} [{}] — {} ({} arquivos)\n", row.title, row.status, row.origin, row.files.len()));
                for f in &row.files {
                    text.push_str(&format!("    {f}\n"));
                }
            }
            if !shared.is_empty() {
                text.push_str("\nArquivos compartilhados:\n");
                for s in &shared {
                    text.push_str(&format!("- {}: {}\n", s.path, s.owners.join(", ")));
                }
            }
            Ok(text)
        }
    }
}

/// Há um processo de jogo desta instalação aberto? (mesma lista usada para impedir
/// alterações com o jogo rodando). Fora do Windows retorna `false`.
pub fn is_game_running(runner: &Runner) -> Result<bool> {
    #[cfg(windows)]
    {
        let system = PathBuf::from(std::env::var_os("SystemRoot").context("SystemRoot indisponível.")?);
        let result = package::hidden_command(system.join("System32/tasklist.exe"))
            .args(["/FO", "CSV", "/NH"])
            .output()?;
        ensure!(
            result.status.success(),
            "Não foi possível verificar se o jogo está aberto."
        );
        for line in String::from_utf8_lossy(&result.stdout).lines() {
            let mut fields = line.split(char::from(34));
            let image = fields.nth(1).unwrap_or("").to_ascii_lowercase();
            if ENGINES.contains(&image.as_str()) {
                let folder = fields
                    .nth(1)
                    .and_then(|pid| pid.parse().ok())
                    .and_then(process_folder);
                if folder
                    .as_deref()
                    .is_some_and(|folder| path_key(folder) == path_key(&runner.engine))
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    #[cfg(not(windows))]
    {
        let _ = runner;
        Ok(false)
    }
}

/// Executável do título (a própria pasta e o nome do exe desta engine).
const GAME_EXE: &str = "game_scarlett_master.exe";

/// Onde está o executável do jogo. Procura primeiro na pasta configurada no
/// launcher da engine (`launcher-config.json` do VODKA, `settings.txt` do
/// Clancy, etc.), depois `<root>/game`, `D:\gta6`, e por fim nas pastas
/// "irmãs" da instalação (cada um tem a própria cópia do dump). `None` se não
/// achar — aí o botão orienta o usuário.
pub fn game_exe(runner: &Runner) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = launcher_game_dir(runner) {
        dirs.push(dir);
    }
    dirs.push(runner.root.clone());
    dirs.push(runner.root.join("game"));
    dirs.push(runner.root.join("GTA6"));
    dirs.push(runner.engine.join("game"));
    if let Some(parent) = runner.root.parent() {
        if let Ok(entries) = fs::read_dir(parent) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    dirs.push(entry.path());
                }
            }
        }
    }
    for dir in dirs {
        let exe = dir.join(GAME_EXE);
        if exe.is_file() {
            return Some(exe);
        }
    }
    None
}

/// Pasta do jogo (contém `game_scarlett_master.exe`), se conhecida.
pub fn game_dir(runner: &Runner) -> Option<PathBuf> {
    game_exe(runner).and_then(|exe| exe.parent().map(Path::to_path_buf))
}

/// Config do launcher de cada engine, quando registrada pelo próprio launcher.
/// - VODKA/RDNA/Tequila: `%LOCALAPPDATA%/VODKA/launcher-config.json` (usado pelo
///   VODKA; RDNA e Tequila derivam do mesmo código com nome próprio);
/// - Clancy: `settings.txt` do Clancy File (pasta de instalação do launcher);
/// - Darner: `%LOCALAPPDATA%/darner/config.toml`.
fn launcher_configs(runner: &Runner, kind: Engine) -> Vec<PathBuf> {
    // O VODKA e forks guardam `launcher-config.json` ao lado do exe do launcher
    // (Tauri `app.path().app_config_dir()` = `%APPDATA%/<identifier>`) e, em
    // instalações portáteis, na própria pasta do runtime (runtime_dir).
    let mut paths = Vec::new();
    // Primeiro a pasta da própria instalação (portátil ou launcher junto do jogo).
    for dir in [&runner.root, &runner.engine] {
        paths.push(dir.join("launcher-config.json"));
    }
    if let Some(data) = std::env::var_os("APPDATA").map(PathBuf::from) {
        // identifiers dos tauri.conf.json oficiais.
        let vodka = data.join("app.skuza.vodka").join("launcher-config.json");
        let rdna = data.join("app.vglalala.vodka-rdna").join("launcher-config.json");
        let tequila = data.join("app.tequila.launcher").join("launcher-config.json");
        match kind {
            Engine::Vodka => paths.push(vodka),
            Engine::VodkaRdna => {
                paths.push(rdna);
                paths.push(vodka);
            }
            Engine::Tequila => paths.push(tequila),
            _ => {}
        }
    }
    paths
}

/// Configs `.toml` da instalação (larp.toml, vodka.toml, lmb.toml, darner.toml,
/// searner etc.). Lê `game_dir` (string) e `console`. O Larp More Better usa
/// `lmb.toml` com `game_dir = 'C:\...'` e `console = "series-x"`.
fn toml_value(runner: &Runner, key: &str) -> Option<String> {
    for dir in [&runner.root, &runner.engine] {
        let Ok(entries) = fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("toml")) {
                continue;
            }
            if !path.is_file() {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else { continue };
            for line in text.trim_start_matches('\u{feff}').lines() {
                let line = line.split('#').next().unwrap_or("").trim();
                let Some((k, v)) = line.split_once('=') else { continue };
                if !k.trim().eq_ignore_ascii_case(key) {
                    continue;
                }
                let v = v.trim().trim_matches('"').trim_matches('\'').trim();
                if !v.is_empty() {
                    return Some(v.to_owned());
                }
            }
        }
    }
    None
}

fn launcher_game_dir(runner: &Runner) -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let kind = runner.engine_kind();
    // Config `.toml` da instalação/engine (LMB `lmb.toml`, VODKA forks etc.).
    if let Some(dir) = toml_value(runner, "game_dir").filter(|d| Path::new(d).is_dir()) {
        return Some(PathBuf::from(dir));
    }
    if kind == Engine::Clancy {
        if let Some(dir) = clancy_key(runner, "game_dir").filter(|d| Path::new(d).is_dir()) {
            return Some(PathBuf::from(dir));
        }
        return None;
    }
    let mut candidates = launcher_configs(runner, kind);
    if kind == Engine::Xnmem && let Some(local) = &local {
        // O Xmemlauncher guarda o caminho do checkout, não o jogo; o jogo é
        // o GAME= do run.conf usado nas instruções do VIne-xmem.
        candidates.push(local.join("victory").join("run.conf"));
        candidates.push(runner.root.join("run.conf"));
    }
    for path in candidates {
        let Ok(text) = fs::read_to_string(&path) else { continue };
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("conf")) {
            for line in text.lines() {
                let line = line.split('#').next().unwrap_or("").trim();
                if let Some((k, v)) = line.split_once('=')
                    && k.trim() == "GAME"
                    && Path::new(v.trim().trim_matches('"')).join(GAME_EXE).is_file()
                {
                    return Some(PathBuf::from(v.trim().trim_matches('"')));
                }
            }
            continue;
        }
        let Ok(json) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else { continue };
        let dir = json
            .pointer("/paths/gameDir")
            .or_else(|| json.pointer("/paths/game_dir"))
            .or_else(|| json.get("game_dir"))
            .or_else(|| json.get("gameDir"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(dir) = dir {
            let path = PathBuf::from(dir);
            if path.is_dir() {
                return Some(path);
            }
        }
    }
    None
}

/// `launcher.ini` do Clancy (`apps/clancy-launcher/src/paths.rs`: `Root::at(dir).ini()`
/// = `launcher.ini` ao lado do `Clancy Launcher.exe`) — chaves `game_dir` e `console`.
fn clancy_ini(runner: &Runner) -> Option<Vec<(String, String)>> {
    for dir in [&runner.root, &runner.engine] {
        let path = dir.join("launcher.ini");
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let mut pairs = Vec::new();
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.split(';').next().unwrap_or("").trim();
            if let Some((key, value)) = line.split_once('=') {
                pairs.push((key.trim().to_ascii_lowercase(), value.trim().trim_matches('"').to_owned()));
            }
        }
        return Some(pairs);
    }
    None
}

fn clancy_key(runner: &Runner, key: &str) -> Option<String> {
    clancy_ini(runner)?
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
        .filter(|v| !v.is_empty())
}

fn clancy_console(runner: &Runner) -> Option<String> {
    clancy_key(runner, "console")
        .filter(|v| matches!(v.as_str(), "series-x" | "series-s"))
}

/// Variáveis de ambiente que a engine precisa para achar o jogo/console.
/// Todas do próprio código dos projetos (`apps/*`/`crates/*-core/src/config.rs`).
fn engine_env(runner: &Runner) -> Vec<(&'static str, std::ffi::OsString)> {
    let mut env: Vec<(&'static str, std::ffi::OsString)> = Vec::new();
    let kind = runner.engine_kind();
    let game = game_dir(runner);
    if let Some(dir) = &game {
        let var = match kind {
            Engine::Darner => Some("DARNER_GAME_DIR"),
            Engine::Xnmem => Some("VICTORY_GAME_DIR"),
            Engine::Clancy => Some("CLANCY_GAME_DIR"),
            Engine::Larp | Engine::Vodka | Engine::VodkaRdna | Engine::Tequila => Some("LARP_GAME_DIR"),
        };
        if let Some(var) = var {
            env.push((var, dir.clone().into_os_string()));
        }
    }
    env
}

/// Argumentos que iniciam o título (o jogo é passado como exe).
fn run_args(runner: &Runner, game: &Path) -> Vec<String> {
    let kind = runner.engine_kind();
    let game = game.display().to_string();
    match kind {
        Engine::Larp => {
            let mut args = vec!["run".to_owned(), game, "--execute".to_owned()];
            if let Some(console) = console_from_larp_toml(runner) {
                args.push("--console".to_owned());
                args.push(console);
            }
            args
        }
        Engine::Vodka | Engine::VodkaRdna | Engine::Tequila => {
            let mut args = vec!["run".to_owned(), game, "--execute".to_owned()];
            if let Some(console) = launcher_console(runner).or_else(|| console_from_larp_toml(runner)) {
                args.push("--console".to_owned());
                args.push(console);
            }
            args
        }
        Engine::Xnmem => {
            let mut args = vec!["run".to_owned(), game, "--execute".to_owned()];
            if let Some(console) = console_from_larp_toml(runner) {
                args.push("--console".to_owned());
                args.push(console);
            }
            args
        }
        Engine::Darner => {
            let mut args = vec!["run".to_owned(), game, "--execute".to_owned()];
            if let Some(console) = console_from_larp_toml(runner).or_else(|| launcher_console(runner)) {
                args.push("--console".to_owned());
                args.push(console);
            }
            args
        }
        Engine::Clancy => {
            let mut args = vec!["run".to_owned(), game, "--execute".to_owned(), "--console".to_owned()];
            args.push(clancy_console(runner).unwrap_or_else(|| "series-x".to_owned()));
            args
        }
    }
}

/// `console = "series-s"` em larp.toml/vodka.toml/tequila.toml/darner.toml/victory.toml.
fn launcher_console(runner: &Runner) -> Option<String> {
    let kind = runner.engine_kind();
    // Só a config mais próxima da instalação (portátil, depois a do usuário).
    for path in launcher_configs(runner, kind) {
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else { continue };
        for value in [
            json.pointer("/launch/console"),
            json.pointer("/launch_profile/console"),
            json.get("console"),
        ] {
            if let Some(s) = value.and_then(|v| v.as_str())
                && matches!(s.trim().to_ascii_lowercase().as_str(), "series-x" | "series-s")
            {
                return Some(s.trim().to_ascii_lowercase());
            }
        }
        // A config encontrada manda: se não define console, não usa a de otra pasta.
        return None;
    }
    None
}

fn console_from_larp_toml(runner: &Runner) -> Option<String> {
    toml_value(runner, "console").and_then(|v| {
        let lower = v.to_ascii_lowercase();
        matches!(lower.as_str(), "series-x" | "series-s").then_some(lower)
    })
}

/// Executável que inicia o jogo para esta instalação, com argumentos.
/// - Larp More Better: `larp-launcher.exe --play` na raiz (é o start do
///   `recomplauncher.json`; o launcher aplica perfil/config e abre o jogo).
/// - Clancy: `Clancy Launcher.exe` na raiz, se existir.
/// - Demais (VODKA, RDNA, Tequila, Dartner, VIne-xmem, Larp): o próprio exe da
///   engine com o comando `run <exe do jogo> --execute`, mais `--console` quando
///   o launcher/engine tem console configurado. Sem o exe do jogo encontrado,
///   cai para o launcher da raiz (se houver) ou devolve `None`.
fn is_engine_program(program: &Path) -> bool {
    program.file_name().is_some_and(|name| {
        ENGINES.iter().any(|engine| name.eq_ignore_ascii_case(engine))
    })
}

pub fn launch_target(runner: &Runner) -> Option<(PathBuf, Vec<String>)> {
    if runner.launcher.is_some() {
        let program = runner.launcher_program()?;
        let args = if is_engine_program(&program) {
            run_args(runner, &game_exe(runner)?)
        } else {
            Vec::new()
        };
        return Some((program, args));
    }
    if runner.engine.join("vodka-continued.exe").is_file() {
        let launcher = runner.root.join("vodka-continued-launcher.exe");
        if launcher.is_file() {
            return Some((launcher, Vec::new()));
        }
        let program = runner.engine.join("vodka-continued.exe");
        let args = game_exe(runner).map_or_else(Vec::new, |game| run_args(runner, &game));
        return Some((program, args));
    }
    // Launcher próprio do Larp More Better.
    let launcher = runner.root.join("larp-launcher.exe");
    if runner.engine_kind() == Engine::Larp && launcher.is_file() {
        return Some((launcher, vec!["--play".to_owned()]));
    }
    if runner.engine_kind() == Engine::Larp
        && let Some(program) = recomplauncher_start(&runner.root.join("recomplauncher.json"))
    {
        return Some(program);
    }
    // Clancy Launcher na raiz da instalação (quando presente).
    if runner.engine_kind() == Engine::Clancy {
        for name in ["Clancy Launcher.exe", "clancy-launcher.exe"] {
            let exe = runner.root.join(name);
            if exe.is_file() {
                return Some((exe, Vec::new()));
            }
        }
    }
    // Exe da engine (em `bin` ou raiz da engine) + o exe do jogo.
    let kind = runner.engine_kind();
    let exe = engine_exe(kind);
    let program = [runner.engine.join(exe), runner.engine.join("bin").join(exe)]
        .into_iter()
        .find(|p| p.is_file())?;
    let game = game_exe(runner);
    if let Some(game) = game {
        return Some((program, run_args(runner, &game)));
    }
    // Sem o exe do jogo: o exe da engine sem argumentos (mostra o próprio help).
    Some((program, Vec::new()))
}

/// Nome do executável da engine (em `bin` ou na raiz da instalação).
fn engine_exe(kind: Engine) -> &'static str {
    match kind {
        Engine::Larp => "larp.exe",
        Engine::Vodka | Engine::VodkaRdna => "vodka.exe",
        Engine::Tequila => "tequila.exe",
        Engine::Xnmem => "victory.exe",
        Engine::Darner => "darner.exe",
        Engine::Clancy => "clancy.exe",
    }
}

/// Lê `start.program`/`start.args` de um `recomplauncher.json` (formato usado pelo
/// Larp More Better e variantes). Ignora caminhos que saiam da pasta do launcher.
fn recomplauncher_start(path: &Path) -> Option<(PathBuf, Vec<String>)> {
    let text = fs::read_to_string(path).ok()?;
    let json: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let start = json.get("start")?;
    let program = start
        .get("program")
        .and_then(|v| v.as_array())
        .and_then(|list| list.first())
        .and_then(|v| v.as_str())?;
    let program = Path::new(program);
    package::safe_relative(program).ok()?;
    let exe = path.parent()?.join(program);
    if !exe.is_file() {
        return None;
    }
    let args = start
        .get("args")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    Some((exe, args))
}

/// Inicia o jogo pelo executável/launcher da própria instalação (processo
/// destacado; o gerenciador não espera o jogo fechar). Define as variáveis
/// de ambiente da engine (diretório do jogo) para achar o título.
pub fn launch_game(runner: &Runner) -> Result<()> {
    let program = runner.launcher_program().context("Executável do launcher não encontrado.")?;
    let native_engine = is_engine_program(&program);
    let args = launch_target(runner)
        .filter(|(target, _)| target == &program)
        .map_or_else(Vec::new, |(_, args)| args);
    ensure!(
        !native_engine || !args.is_empty(),
        "O executável do jogo não foi encontrado. Abra o launcher para configurar a pasta do jogo."
    );
    let dir = program.parent().context("Executável sem diretório.")?;
    let mut command = package::hidden_command(&program);
    command.args(&args).current_dir(dir);
    if native_engine || runner.launcher.is_none() {
        for (key, value) in engine_env(runner) {
            command.env(key, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS: o jogo/launcher não herda o console do gerenciador.
        command.creation_flags(0x0000_0008);
    }
    command
        .spawn()
        .with_context(|| format!("Não foi possível iniciar {}", display(&program)))?;
    Ok(())
}

#[cfg(windows)]
fn process_folder(pid: u32) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
        fn QueryFullProcessImageNameW(
            process: *mut std::ffi::c_void,
            flags: u32,
            path: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }
    // Query only the executable name, with no write or memory permissions.
    let handle = unsafe { OpenProcess(0x1000, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut path = vec![0u16; 32_768];
    let mut size = path.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut size) };
    unsafe { CloseHandle(handle) };
    if ok == 0 {
        return None;
    }
    path.truncate(size as usize);
    let image = PathBuf::from(OsString::from_wide(&path));
    fs::canonicalize(image.parent()?).ok()
}

pub(crate) fn write_lock(runner: &Runner) -> Result<fs::File> {
    let store = runner.store()?;
    fs::create_dir_all(&store)?;
    let path = safe_target(&store, Path::new("lock"))?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    FileExt::try_lock_exclusive(&lock).context("Outro gerenciador está alterando a instalação.")?;
    stopped(runner)?;
    Ok(lock)
}

pub(crate) fn hash(path: &Path) -> Result<String> {
    let mut sha = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

fn record(dir: &Path, manifest: &Manifest) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut tmp, manifest)?;
    tmp.write_all(b"\n")?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(dir.join("manifest.json"))?;
    Ok(())
}

fn new_id(store: &Path) -> Result<(String, PathBuf)> {
    let id = format!(
        "{}-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
        std::process::id()
    );
    Ok((id.clone(), store.join(id)))
}

fn move_file(source: &Path, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest.parent().context("Destino sem diretório.")?)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn MoveFileW(from: *const u16, to: *const u16) -> i32;
        }
        let encode = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        // Both paths are NUL-terminated. MoveFileW refuses an existing destination.
        ensure!(
            unsafe { MoveFileW(encode(source).as_ptr(), encode(dest).as_ptr()) } != 0,
            "Não foi possível mover {}: {}",
            dest.display(),
            io::Error::last_os_error()
        );
    }
    #[cfg(not(windows))]
    {
        ensure!(!dest.exists(), "Já existe {}", dest.display());
        fs::rename(source, dest)?;
    }
    Ok(())
}

const RADIO_LMB: &str = "Radio Volume Control usa um proxy winmm.dll feito para AMD 4.7.3. Neste Larp More Better o overlay foi seguido de uma falha D3D12. O mod fica desativado neste runner.";

fn apply(runner: &Runner, dir: &Path, enabled: bool) -> Result<()> {
    let m = load_manifest(dir)?;
    apply_impl(runner, dir, &m, enabled)
}

fn apply_impl(runner: &Runner, dir: &Path, m: &Manifest, enabled: bool) -> Result<()> {
    if enabled {
        let issues = crate::compat::blockers(runner, m.files.iter().map(|e| e.path.as_path()));
        ensure!(issues.is_empty(), "{}", issues.join("\n"));
    }
    ensure!(
        !enabled
            || !runner.more_better()
            || !package::radio_volume_control(m.files.iter().map(|f| f.path.as_path())),
        "{RADIO_LMB}"
    );
    let mut moves = vec![];
    for e in &m.files {
        let live = safe_target(&runner.engine, &e.path)?;
        let parked = basement(dir, &e.path)?;
        // Licenças, avisos e documentação não são runtime: se faltarem ou divergirem,
        // não travam ativar/desativar (registros antigos podem tê-las copiado).
        if package::is_document(&e.path) {
            if enabled && parked.is_file() && !live.exists() {
                moves.push((parked.clone(), live.clone()));
            } else if !enabled && live.is_file() && !parked.exists() {
                moves.push((live.clone(), parked.clone()));
            }
            continue;
        }
        ensure!(
            live.is_file() ^ parked.is_file(),
            "Arquivo ausente ou em conflito: {}",
            e.path.display()
        );
        let existing = if live.is_file() { &live } else { &parked };
        ensure!(
            hash(existing)? == e.sha256,
            "Arquivo alterado fora do gerenciador: {}",
            e.path.display()
        );
        if enabled && parked.is_file() {
            moves.push((parked.clone(), live));
        } else if !enabled && live.is_file() {
            moves.push((live, parked.clone()));
        }
    }
    for (i, (from, to)) in moves.iter().enumerate() {
        if let Err(err) = move_file(from, to) {
            let mut failed = false;
            for (old, new) in moves[..i].iter().rev() {
                failed |= move_file(new, old).is_err();
            }
            if failed {
                bail!(
                    "{err}. Alguns arquivos ficaram pendentes; atualize a lista e tente novamente."
                );
            }
            return Err(err);
        }
    }
    Ok(())
}

pub fn documentation_folder(runner: &Runner, id: &str) -> Result<Option<PathBuf>> {
    let path = safe_target(&runner.store()?, &Path::new(id).join("docs"))?;
    Ok(path.is_dir().then_some(path))
}

pub fn mod_catalog_id(runner: &Runner, id: &str) -> Result<Option<String>> {
    let dir = safe_target(&runner.store()?, Path::new(id))?;
    Ok(load_manifest(&dir)?.package.and_then(|p| p.catalog))
}

pub fn toggle(runner: &Runner, id: &str, enable: bool) -> Result<()> {
    let _lock = write_lock(runner)?;
    let dir = safe_target(&runner.store()?, Path::new(id))?;
    apply(runner, &dir, enable)
}

/// Conteúdo que uma exclusão vai remover: o registro (`.vice-mods/<id>`) e os
/// arquivos do jogo que hoje estão colocados por ele (somente leitura).
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct DeletionPlan {
    pub name: String,
    pub id: String,
    pub store: String,
    pub manifest: String,
    pub stored: Vec<String>,
    pub live: Vec<String>,
    pub docs: Vec<String>,
    /// Pasta -> arquivos, para exibir como árvore.
    pub tree: std::collections::BTreeMap<String, Vec<String>>,
    pub removable: bool,
    pub reason: Option<String>,
}

pub fn deletion_plan(runner: &Runner, id: &str) -> Result<DeletionPlan> {
    let store = runner.store()?;
    let dir = safe_target(&store, Path::new(id))?;
    let m = load_manifest(&dir)?;
    let mut plan = DeletionPlan {
        name: m.name.clone(),
        id: id.into(),
        store: display(&store),
        manifest: display(&safe_target(&dir, Path::new("manifest.json"))?),
        ..Default::default()
    };
    let mut problems = vec![];
    for e in &m.files {
        let live = safe_target(&runner.engine, &e.path)?;
        let parked = basement(&dir, &e.path)?;
        if package::is_document(&e.path) {
            plan.docs.push(display(&e.path));
            if parked.is_file() {
                plan.stored.push(display(&e.path));
            }
            continue;
        }
        if live.is_file() {
            plan.live.push(display(&e.path));
            problems.push(format!("{} ainda está na instalação (mod ativo)", e.path.display()));
            continue;
        }
        if parked.is_file() {
            plan.stored.push(display(&e.path));
            if hash(&parked).ok() != Some(e.sha256.clone()) {
                problems.push(format!("{} foi alterado fora do gerenciador", e.path.display()));
            }
        }
    }

    // Arquivos de runtime que ficaram para trás em uma pasta do mod (script/plugin
    // apagado pelo jogo) — exibidos para o usuário decidir.
    for e in &m.files {
        if package::is_document(&e.path) {
            continue;
        }
        let live = safe_target(&runner.engine, &e.path)?;
        if live.is_file() {
            continue;
        }
        let folder = live.parent();
        if let (Some(folder), Some(stem)) = (folder, e.path.file_stem()) {
            let stem = stem.to_string_lossy().to_ascii_lowercase();
            if let Ok(entries) = fs::read_dir(folder) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file()
                        && p.file_stem()
                            .is_some_and(|s| s.to_string_lossy().to_ascii_lowercase() == stem)
                    {
                        let name = display(&p);
                        if !plan.live.contains(&name) {
                            plan.live.push(name);
                        }
                    }
                }
            }
        }
    }
    // Restos de exclusões anteriores: subpastas vazias em disabled/, docs e a própria pasta
    // do registro (a exclusão antiga apagava só os arquivos e deixava o esqueleto).
    let _ = remove_empty_dirs(&safe_target(&dir, Path::new("disabled"))?);
    plan.live.sort();
    plan.stored.sort();
    plan.docs.sort();
    plan.docs.dedup();
    // Árvore: diretório-pai -> nomes dos arquivos (é o que o usuário vê no disco).
    let mut tree = std::collections::BTreeMap::<String, Vec<String>>::new();
    for path in plan.stored.iter().chain(plan.live.iter()).chain(plan.docs.iter()) {
        let p = Path::new(path);
        let parent = p
            .parent()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
        tree.entry(parent)
            .or_default()
            .push(p.file_name().unwrap_or_default().to_string_lossy().into_owned());
    }
    for names in tree.values_mut() {
        names.sort();
        names.dedup();
    }
    plan.tree = tree;
    // Se o arquivo do manifesto não existe nem na instalação nem no disabled/ (o
    // jogo/usuário apagou), o registro ainda pode ser excluído — mas o usuário vê
    // a árvore do que sobrou e decide.
    let mut leftovers = vec![];
    for e in &m.files {
        if package::is_document(&e.path) {
            continue;
        }
        let live = safe_target(&runner.engine, &e.path)?;
        let parked = basement(&dir, &e.path)?;
        if !live.is_file() && !parked.is_file() {
            leftovers.push(display(&e.path));
        }
    }
    plan.live.extend(leftovers);
    // Arquivos irmãos em pastas do mod que o manifesto não conhece são resíduo, não
    // impedem a exclusão (não serão apagados por ela).
    let active = m
        .files
        .iter()
        .any(|e| !package::is_document(&e.path) && safe_target(&runner.engine, &e.path).is_ok_and(|p| p.is_file()));
    let changed = problems.iter().any(|p| p.contains("alterado fora"));
    plan.removable = !active && !changed;
    plan.reason = None;
    if active {
        plan.reason = Some("Desative o mod antes de excluir: arquivos ainda estão na instalação.".into());
    } else if changed {
        plan.reason = problems
            .iter()
            .find(|p| p.contains("alterado fora"))
            .cloned();
    } else if !plan.live.is_empty() {
        plan.reason = Some("Somente leitura: arquivos irmãos encontrados nas pastas do mod não são apagados pela exclusão.".into());
    }
    if !plan.live.is_empty() {
        plan.reason = Some("Desative o mod antes de excluir: arquivos ainda estão na instalação.".into());
    } else if let Some(first) = problems.first() {
        plan.reason = Some(first.clone());
    }
    let docs = safe_target(&dir, Path::new("docs"))?;
    if docs.is_dir() {
        // pasta de documentação — também removida
        plan.docs.push(display(&docs));
    }
    Ok(plan)
}

/// Remove pastas vazias dentro de `root` (de baixo para cima). Nunca apaga `root`.
fn remove_empty_dirs(root: &Path) -> bool {
    if !root.is_dir() {
        return false;
    }
    let mut removed = false;
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                removed |= remove_empty_dirs(&p);
                if fs::remove_dir(&p).is_ok() {
                    removed = true;
                }
            }
        }
    }
    removed
}

fn display(path: &Path) -> String {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

/// Apaga um mod gerenciado de forma definitiva (registro, arquivos guardados e
/// documentação de licença). Só é permitido quando o mod está desativado e todos
/// os arquivos estão em `disabled/` com o SHA-256 registrado: um mod ativo, par-
/// cial ou editado fora do gerenciador precisa ser conferido antes. Os arquivos
/// ao lado da engine nunca são removidos pela exclusão.
pub fn delete(runner: &Runner, id: &str) -> Result<()> {
    let _lock = write_lock(runner)?;
    let store = runner.store()?;
    let dir = safe_target(&store, Path::new(id))?;
    {
        let meta = fs::symlink_metadata(&dir)?;
        ensure!(!package::is_link(&meta), "O registro do mod é um link.");
    }
    ensure!(
        dir.join("manifest.json").is_file(),
        "Mod gerenciado não encontrado."
    );
    let m = load_manifest(&dir)?;
    for e in &m.files {
        // Licenças/avisos/documentação não são runtime: não impedem a exclusão.
        if package::is_document(&e.path) {
            continue;
        }
        let live = safe_target(&runner.engine, &e.path)?;
        let parked = basement(&dir, &e.path)?;
        ensure!(
            !live.exists(),
            "Desative o mod antes de excluir: {} ainda está na instalação.",
            e.path.display()
        );
        ensure!(
            parked.is_file(),
            "Arquivo ausente no mod guardado: {}",
            e.path.display()
        );
        ensure!(
            hash(&parked)? == e.sha256,
            "Arquivo alterado fora do gerenciador: {}. A exclusão foi cancelada para não perder dados.",
            e.path.display()
        );
    }
    for path in ["disabled", "docs"] {
        let sub = safe_target(&dir, Path::new(path))?;
        if fs::symlink_metadata(&sub).is_ok_and(|meta| meta.is_dir()) {
            fs::remove_dir_all(&sub)?;
        }
    }
    fs::remove_file(safe_target(&dir, Path::new("manifest.json"))?)?;
    fs::remove_dir(&dir).context("Não foi possível remover o registro do mod.")?;
    Ok(())
}

#[allow(dead_code)]
pub fn destination_conflicts(runner: &Runner, plan: &[File]) -> Result<Vec<String>> {
    destination_conflicts_skipping(runner, plan, &HashSet::new())
}

thread_local! { static REPLACE_LOADER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
thread_local! { static EXCLUSIVE_LOADER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

pub fn set_loader_replacement(replace: bool) {
    REPLACE_LOADER.with(|mode| mode.set(replace));
    EXCLUSIVE_LOADER.with(|mode| mode.set(false));
}
pub fn set_exclusive_loader() {
    set_loader_replacement(true);
    EXCLUSIVE_LOADER.with(|mode| mode.set(true));
}
pub fn loader_replacement_enabled() -> bool { REPLACE_LOADER.with(|mode| mode.get()) }

fn replaces_loader_row(row: &Row, kind: Option<&str>) -> bool {
    if EXCLUSIVE_LOADER.with(|mode| mode.get()) {
        return kind.is_some() && package::loader_kind(&row.files).is_some();
    }
    replaces_loader(&row.title.to_lowercase(), kind)
}

/// Retém cópias antes de uma troca explícita. O diretório não é temporário.
pub fn backup_loader_replacement(runner: &Runner, plan: &[File], target: Option<&str>) -> Result<PathBuf> {
    let store = runner.store()?;
    fs::create_dir_all(&store)?;
    let (_, unique) = new_id(&store)?;
    let name = unique.file_name().context("Nome do backup inválido")?.to_string_lossy();
    let backup = safe_target(&store, &PathBuf::from(format!("loader-backup-{name}")))?;
    fs::create_dir(&backup)?;
    let kind = package::loader_kind(&plan.iter().map(|f| f.to.clone()).collect::<Vec<_>>());
    let rows: Vec<_> = inspect(runner)?.into_iter().filter(|row| row.id.is_some() && (row.id.as_deref() == target || replaces_loader_row(row, kind))).collect();
    let mut paths: HashSet<PathBuf> = plan.iter().filter(|f| !package::is_document(&f.to)).map(|f| f.to.clone()).collect();
    for row in &rows { paths.extend(row.files.iter().cloned()); }
    for path in paths {
        let live = safe_target(&runner.engine, &path)?;
        if live.is_file() {
            ensure!(!package::is_link(&fs::symlink_metadata(&live)?), "Arquivo de backup é um link.");
            let dest = safe_target(&backup, &Path::new("engine").join(&path))?;
            fs::create_dir_all(dest.parent().context("Pasta de backup inválida")?)?;
            fs::copy(live, dest)?;
        }
    }
    fn copy_record_tree(source: &Path, dest: &Path) -> Result<()> {
        fs::create_dir_all(dest)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let meta = fs::symlink_metadata(entry.path())?;
            ensure!(!package::is_link(&meta), "Registro contém link.");
            let target = dest.join(entry.file_name());
            if meta.is_dir() { copy_record_tree(&entry.path(), &target)?; }
            else if meta.is_file() { fs::copy(entry.path(), target)?; }
        }
        Ok(())
    }
    for row in rows {
        let id = row.id.context("Registro sem id")?;
        let source = safe_target(&store, Path::new(&id))?;
        let dest = safe_target(&backup, &Path::new("records").join(&id))?;
        copy_record_tree(&source, &dest)?;
    }
    let env = runner.root.join("env.ini");
    if env.is_file() { fs::copy(env, backup.join("env.ini"))?; }
    Ok(backup)
}

pub fn replaces_loader(title: &str, plan_loader: Option<&str>) -> bool {
    if !REPLACE_LOADER.with(|mode| mode.get()) { return false; }
    match plan_loader {
        // VISE assume o lugar de um registro ViceHook/ViceMenu (e de versões antigas do
        // próprio VISE 0.5/0.6, que tiveram bundle em ./bin em vez de registro VISE).
        Some("VISE") => {
            title.contains("vicehook")
                || title.contains("vicemenu")
                || (title.contains("vise 0.5") && !title.contains("vise 0.7"))
                || (title.contains("vise 0.6") && !title.contains("vise 0.7"))
        }
        // ViceHook oficial (0.17+) assume também o lugar de um registro VISE instalado:
        // o ViceHook traz sua própria cópia de ViceHook.dll/ViceMenu.asi e o VISE some.
        Some("ViceHook") => {
            title.contains("vicehook")
                || title.contains("vicemenu")
                || (title.contains("vise")
                    && (title.contains("vise 0.")
                        || title.contains("vise-0")
                        || title.contains("vise_0")
                        || title.contains("vise-runner-bundle")))
        }
        _ => false,
    }
}

pub fn destination_conflicts_skipping(
    runner: &Runner,
    plan: &[File],
    skip: &HashSet<String>,
) -> Result<Vec<String>> {
    let replacing = package::loader_kind(&plan.iter().map(|f| f.to.clone()).collect::<Vec<_>>());
    let mut existing: HashSet<_> = HashSet::new();
    for row in inspect(runner)?.into_iter().filter(|r| r.id.is_some()) {
        // Instalar o carregador POR CIMA de um registro do carregador (VISE sobre ViceHook,
        // ou o contrário) reutiliza os arquivos dele: vise.ini, profiles, xinput1_4.dll,
        // ViceHook.dll, ViceMenu.asi. Não bloqueia; a revisão avisa sobre os restos.
        if replaces_loader_row(&row, replacing) {
            continue;
        }
        existing.extend(row.files.into_iter().map(|p| path_key(&p)).filter(|p| !skip.contains(p)));
    }
    let mut conflicts = crate::compat::blockers(runner, plan.iter().map(|f| f.to.as_path()));
    if runner.more_better() && package::radio_volume_control(plan.iter().map(|f| f.to.as_path())) {
        conflicts.push(RADIO_LMB.to_owned());
    }

    let runtime = || plan.iter().filter(|file| !package::is_document(&file.to));
    let saves_only = runtime().next().is_some()
        && runtime().all(|f| {
            let name =
                f.to.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase();
            name.starts_with("sgta")
                || matches!(package::extension(&f.to).as_str(), "sav" | "save" | "bak")
        });
    if saves_only {
        conflicts.push("Pacote de saves detectado. O caminho de importação depende do launcher e do perfil do jogador.".into());
    }
    for file in runtime() {
        match safe_target(&runner.engine, &file.to) {
            Ok(live) => {
                // Instalar o VISE por cima de um registro ViceHook (ou vice-versa) substitui o
                // carregador: os arquivos dele (vise.ini, profiles, ViceHook.dll, xinput1_4.dll)
                // são reutilizados em vez de bloquear a importação. A revisão avisa se sobram
                // restos do outro carregador.
                let replacing_loader = package::loader_file(&file.to)
                    && (replacing == Some("VISE") || replacing == Some("ViceHook"));
                let reserved = existing.contains(&path_key(&file.to));
                let occupied = live.exists() && !skip.contains(&path_key(&file.to));
                if reserved || (occupied && !(replacing_loader && REPLACE_LOADER.with(|mode| mode.get())
                    && !EXCLUSIVE_LOADER.with(|mode| mode.get()))) {
                    conflicts.push(format!(
                        "Destino ocupado ou reservado: {}",
                        file.to.display()
                    ));
                } else if let Some(parent) = live
                    .ancestors()
                    .skip(1)
                    .take_while(|p| *p != runner.engine)
                    .find(|p| p.is_file())
                {
                    conflicts.push(format!("Um arquivo ocupa a pasta {}", parent.display()));
                }
            }
            Err(err) => conflicts.push(err.to_string()),
        }
    }
    Ok(conflicts)
}

pub fn vicehook_host_change(runner: &Runner) -> Result<Option<(PathBuf, String)>> {
    if !runner.more_better() {
        return Ok(None);
    }
    let path = safe_target(&runner.root, Path::new("env.ini"))?;
    let existing = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err).context("Não foi possível ler env.ini"),
    };
    let mut has_assignment = false;
    for line in existing.trim_start_matches('\u{feff}').lines() {
        if let Some((key, value)) = line.split('#').next().and_then(|line| line.split_once('='))
            && key.trim().eq_ignore_ascii_case("LARP_PLUGIN_HOST")
        {
            ensure!(
                value.trim().eq_ignore_ascii_case("ViceHook.dll"),
                "env.ini já define outro LARP_PLUGIN_HOST. Revise esse valor antes de instalar o ViceHook."
            );
            has_assignment = true;
        }
    }
    if has_assignment {
        return Ok(None);
    }
    let mut updated = existing.trim_end().to_string();
    if !updated.is_empty() {
        updated.push_str("\r\n");
    }
    updated.push_str("LARP_PLUGIN_HOST=ViceHook.dll\r\n");
    Ok(Some((path, updated)))
}

#[allow(dead_code)]
pub fn import(runner: &Runner, name: String, plan: &[File]) -> Result<()> {
    import_impl(runner, name, plan, false, None, false)
}

#[allow(dead_code)]
pub fn import_vicehook(runner: &Runner, name: String, plan: &[File]) -> Result<()> {
    import_impl(runner, name, plan, true, None, false)
}

/// Importa com a identidade do pacote gravada no registro (permite atualizar depois).
pub fn import_package(
    runner: &Runner,
    name: String,
    plan: &[File],
    package: PackageId,
    vicehook: bool,
) -> Result<()> {
    import_impl(runner, name, plan, vicehook, Some(package), false)
}

pub fn check_merged_vise(runner: &Runner) -> Result<()> {
    for path in ["mods/ViceHook.dll", "mods/ViceMenu.asi", "plugins/ViceHook.dll", "plugins/ViceMenu.asi", "ViceMenu.asi"] {
        ensure!(
            !safe_target(&runner.engine, Path::new(path))?.exists(),
            "Desative o ViceHook avulso antes de mesclar: {path}"
        );
    }
    Ok(())
}

pub fn import_merged_vise(runner: &Runner, name: String, plan: &[File], package: PackageId) -> Result<()> {
    import_impl(runner, name, plan, false, Some(package), true)
}

fn import_impl(
    runner: &Runner,
    name: String,
    plan: &[File],
    vicehook: bool,
    package: Option<PackageId>,
    merged: bool,
) -> Result<()> {
    ensure!(!name.trim().is_empty(), "Informe o nome do mod.");
    ensure!(
        plan.iter().any(|file| !package::is_document(&file.to)),
        "Nenhum arquivo de mod para importar."
    );
    let _lock = write_lock(runner)?;
    if merged {
        check_merged_vise(runner)?;
    }
    let store = runner.store()?;
    let (_, dir) = new_id(&store)?;
    // Primeira instalação de um carregador: pode tomar o lugar do outro carregador
    // (registro e arquivos) e reaproveitar vise.ini/profiles/xinput1_4.dll dele.
    let replacing = package::loader_kind(&plan.iter().map(|f| f.to.clone()).collect::<Vec<_>>());
    let replaced: Vec<Row> = match replacing {
        Some(kind) => inspect(runner)?
            .into_iter()
            .filter(|r| r.id.is_some() && replaces_loader_row(r, Some(kind)))
            .collect(),
        None => Vec::new(),
    };
    let take = !replaced.is_empty();
    let exclusive = EXCLUSIVE_LOADER.with(|mode| mode.get());
    if exclusive {
        for row in &replaced {
            if row.status == Status::Partial {
                let old_dir = safe_target(&store, Path::new(row.id.as_deref().context("Registro sem id")?))?;
                for path in &row.files {
                    ensure!(
                        !safe_target(&runner.engine, path)?.exists() && !basement(&old_dir, path)?.exists(),
                        "O registro de {} está incompleto. Confira os arquivos antes de substituir o carregador.",
                        row.title
                    );
                }
            }
        }
    }
    let old_files: Vec<PathBuf> = replaced.iter().flat_map(|r| r.files.clone()).collect();
    let skip: HashSet<String> = old_files.iter().map(|p| path_key(p)).collect();
    let conflicts = destination_conflicts_skipping(runner, plan, &skip)?;
    ensure!(conflicts.is_empty(), "{}", conflicts.join("\n"));
    // Sobras do carregador anterior (binários que o plano novo não traz) só são
    // removidas depois que tudo for validado e a cópia estiver pronta.
    let mut stale: Vec<PathBuf> = Vec::new();
    if take && !exclusive {
        let plan_keys: HashSet<String> = plan.iter().map(|f| path_key(&f.to)).collect();
        for p in &old_files {
            if package::is_document(p) || plan_keys.contains(&path_key(p)) {
                continue;
            }
            if !matches!(package::extension(p).as_str(), "dll" | "asi") {
                continue;
            }
            // Configs de usuário compartilhadas (vise.ini, vise-vfs.ini, profiles/*.json)
            // ficam, mesmo que o plano novo não as traga.
            if shared_loader_config(p) {
                continue;
            }
            stale.push(p.clone());
        }
    }
    let host = if vicehook {
        vicehook_host_change(runner)?
    } else {
        None
    };
    let host = host
        .map(|(path, text)| -> Result<_> {
            let mut temp = tempfile::NamedTempFile::new_in(&runner.root)?;
            temp.write_all(text.as_bytes())?;
            temp.as_file().sync_all()?;
            let existing = if path.is_file() {
                let mut backup = tempfile::Builder::new()
                    .prefix("env-before-vicehook-")
                    .suffix(".ini")
                    .tempfile_in(&store)?;
                io::copy(&mut fs::File::open(&path)?, &mut backup)?;
                backup.as_file().sync_all()?;
                let _ = backup.keep()?;
                true
            } else {
                false
            };
            Ok((path, temp, existing))
        })
        .transpose()?;
    let tmp = tempfile::tempdir_in(&store)?;
    let mut manifest = Manifest {
        name: name.trim().into(),
        files: Vec::new(),
        package,
    };
    for file in plan {
        let document = package::is_document(&file.to);
        let target = if document {
            safe_target(tmp.path(), &Path::new("docs").join(&file.to))?
        } else {
            basement(tmp.path(), &file.to)?
        };
        fs::create_dir_all(target.parent().context("Destino sem pasta.")?)?;
        let meta = fs::symlink_metadata(&file.from)?;
        ensure!(
            meta.is_file() && !package::is_link(&meta),
            "A origem foi alterada."
        );
        fs::copy(&file.from, &target)?;
        if !document {
            manifest.files.push(Entry {
                path: file.to.clone(),
                sha256: hash(&target)?,
            });
        }
    }
    record(tmp.path(), &manifest)?;
    move_file(tmp.path(), &dir)?;
    if take {
        // Carregador novo assume o lugar do anterior: os registros antigos são
        // desativados (arquivos guardados em disabled/), a ativação do novo reusa os
        // caminhos deles e, ao final, os registros antigos e sobras saem. Se algo falhar,
        // restaura o registro anterior intacto.
        let mut deactivated = Vec::new();
        for row in replaced.iter().filter(|row| !exclusive || row.status == Status::Enabled) {
            if let Some(id) = &row.id {
                let old_dir = safe_target(&store, Path::new(id))?;
                let manifest_old = load_manifest(&old_dir)?;
                let result = apply_impl(runner, &old_dir, &manifest_old, false);
                if exclusive && let Err(err) = result {
                    for id in deactivated {
                        let _ = apply(runner, &safe_target(&store, Path::new(id))?, true);
                    }
                    let _ = fs::remove_dir_all(&dir);
                    return Err(err);
                }
                if row.status == Status::Enabled {
                    deactivated.push(id.as_str());
                }
            }
        }
        // Restos soltos do carregador anterior que o plano novo traz (ex.: vise.ini e
        // profiles da instalação VISE 0.5.2 sem registro, xinput1_4.dll): o plano novo
        // manda nesses caminhos. Os restos são guardados fora do runner e devolvidos se
        // a ativação falhar; se der certo, saem de vez.
        let mut leftovers: Vec<(PathBuf, PathBuf)> = Vec::new();
        let save_dir = tempfile::tempdir_in(&store)?;
        for file in plan.iter().filter(|_| !exclusive) {
            if package::is_document(&file.to) {
                continue;
            }
            let live = safe_target(&runner.engine, &file.to)?;
            if !live.is_file() {
                continue;
            }
            let keep = save_dir.path().join(format!("leftover-{}", leftovers.len()));
            if fs::rename(&live, &keep).is_ok() {
                leftovers.push((keep, live));
            }
        }
        let err = apply(runner, &dir, true).err();
        if err.is_some() {
            for (keep, live) in leftovers.iter().rev() {
                let _ = fs::rename(keep, live);
            }
        }
        let _ = save_dir.close();
        if let Some(err) = err {
            for row in replaced.iter().filter(|row| !exclusive || row.status == Status::Enabled) {
                if let Some(id) = &row.id {
                    let old_dir = safe_target(&store, Path::new(id))?;
                    if let Ok(manifest_old) = load_manifest(&old_dir) {
                        let _ = apply_impl(runner, &old_dir, &manifest_old, true);
                    }
                }
            }
            let _ = apply(runner, &dir, false);
            let _ = fs::remove_dir_all(&dir);
            bail!("{err}");
        }
        for row in &replaced {
            if let Some(id) = &row.id {
                let old_dir = safe_target(&store, Path::new(id))?;
                if let Ok(manifest_old) = load_manifest(&old_dir) {
                    restore_shared_configs(runner, &old_dir, &manifest_old, plan)?;
                }
                let _ = fs::remove_dir_all(&old_dir);
            }
        }
        for p in &stale {
            let _ = fs::remove_file(safe_target(&runner.engine, p)?);
        }
    } else {
        apply(runner, &dir, true)?;
    }
    if let Some((path, temp, existing)) = host {
        let result = if existing {
            temp.persist(&path)
        } else {
            temp.persist_noclobber(&path)
        };
        if let Err(err) = result {
            apply(runner, &dir, false)
                .context("A atualização de env.ini falhou e o ViceHook não pôde ser desativado")?;
            return Err(err).context(
                "Não foi possível atualizar env.ini. Os arquivos do ViceHook ficaram desativados.",
            );
        }
    }
    Ok(())
}

/// Arquivos do plano que já pertencem a outro registro gerenciado de carregador
/// (VISE, ViceHook etc.). O carregador instalado manda: o pacote do mod importa
/// o resto de seus arquivos, e estes são ignorados em vez de bloquear tudo.
pub fn loader_owned(
    runner: &Runner,
    plan: &[File],
    skip_record: Option<&str>,
) -> Result<Vec<(PathBuf, String)>> {
    let rows = inspect(runner)?;
    let mut out = Vec::new();
    for file in plan {
        if package::is_document(&file.to) {
            continue;
        }
        let key = path_key(&file.to);
        for row in &rows {
            let Some(id) = &row.id else { continue };
            if skip_record.is_some_and(|skip| skip == id) {
                continue;
            }
            let title = row.title.to_lowercase();
            // Carregador novo no lugar do antigo: os arquivos do carregador substituído
            // (ex.: ViceHook oficial ao instalar o VISE) NÃO são "do carregador instalado";
            // entram no plano (o update/takeover cuida deles).
            let plan_kind = package::loader_kind(&plan.iter().map(|f| f.to.clone()).collect::<Vec<_>>());
            if replaces_loader(&title, plan_kind) {
                continue;
            }
            let loader = title.contains("vise") || title.contains("vicehook");
            if loader && row.files.iter().any(|p| path_key(p) == key) {
                out.push((file.to.clone(), row.title.clone()));
                break;
            }
        }
    }
    Ok(out)
}

/// Procura um registro gerenciado que corresponda ao mesmo pacote. Critérios:
/// - mesma identidade de pacote (hash do conteúdo, arquivos ou ficha do catálogo);
/// - mesmo nome (case-insensitive);
/// - registros antigos (sem identidade): o conjunto de arquivos do plano é igual
///   ao do registro, ou contém todos os arquivos dele (atualização usual). Para
///   registros de carregador (VISE/ViceHook) só vale "o plano contém o registro",
///   nunca "o plano está contido". É o candidato a "atualizar mod".
/// - carregador novo no lugar do antigo: instalar o VISE quando há um registro ViceHook
///   oficial (ou vice-versa) substitui aquele registro (o carregador novo assume o lugar;
///   arquivos do antigo que sobram saem da instalação).
pub fn update_target_for(
    runner: &Runner,
    name: &str,
    package: &PackageId,
    plan_paths: &[PathBuf],
    replacing: Option<&str>,
) -> Result<Option<(String, String, Vec<PathBuf>)>> {
    let store = runner.store()?;
    if !store.is_dir() {
        return Ok(None);
    }
    let wanted = name.trim().to_lowercase();
    let plan_keys: HashSet<String> = plan_paths
        .iter()
        .filter(|p| !package::is_document(p))
        .map(|p| path_key(p))
        .collect();
    let mut best: Option<(String, String, Vec<PathBuf>, u8)> = None;
    for dir in fs::read_dir(&store)? {
        let dir = dir?;
        if !dir.file_type()?.is_dir() || !dir.path().join("manifest.json").is_file() {
            continue;
        }
        let Ok(m) = load_manifest(&dir.path()) else {
            continue;
        };
        let same_name = !wanted.is_empty() && m.name.trim().to_lowercase() == wanted;
        let same_package = match (&m.package, package) {
            (Some(a), b) => {
                (a.hash.is_some() && a.hash == b.hash)
                    || (a.files.is_some() && a.files == b.files)
                    || (a.catalog.is_some() && a.catalog == b.catalog)
            }
            _ => false,
        };
        let title = m.name.to_lowercase();
        let loader = title.contains("vise") || title.contains("vicehook");
        // Carregador novo no lugar do antigo: o registro do outro carregador é o alvo,
        // mesmo com nome e arquivos diferentes (VISE 0.7.1 sobre ViceHook 0.14.2 etc.).
        let replaces = replaces_loader(&title, replacing) && !same_package;
        let old_keys: HashSet<String> = m
            .files
            .iter()
            .filter(|e| !package::is_document(&e.path))
            .map(|e| path_key(&e.path))
            .collect();
        let old_in_plan = !old_keys.is_empty() && old_keys.iter().all(|k| plan_keys.contains(k));
        let plan_in_old = !plan_keys.is_empty() && plan_keys.iter().all(|k| old_keys.contains(k));
        let legacy_match = m.package.is_none()
            && !plan_keys.is_empty()
            && (old_in_plan || (plan_in_old && !loader && old_keys.len() == plan_keys.len()));
        let score = u8::from(same_package) * 4
            + u8::from(legacy_match) * 2
            + u8::from(same_name)
            + u8::from(replaces);
        if score == 0 {
            continue;
        }
        if best.as_ref().is_none_or(|(_, _, _, s)| score > *s) {
            let files = m.files.into_iter().map(|e| e.path).collect();
            best = Some((
                dir.file_name().to_string_lossy().into_owned(),
                m.name,
                files,
                score,
            ));
        }
    }
    Ok(best.map(|(id, name, files, _)| (id, name, files)))
}

/// Atualiza um mod já gerenciado: desativa o registro atual (os arquivos vão
/// para `disabled/`), aplica o novo plano e regrava o manifesto com a nova
/// identidade do pacote. Os caminhos do registro atual podem ser reutilizados.
pub fn update(
    runner: &Runner,
    id: &str,
    name: String,
    plan: &[File],
    package: PackageId,
    vicehook: bool,
) -> Result<()> {
    update_impl(runner, id, name, plan, package, vicehook, false)
}

pub fn update_merged_vise(runner: &Runner, id: &str, name: String, plan: &[File], package: PackageId) -> Result<()> {
    update_impl(runner, id, name, plan, package, false, true)
}

fn update_impl(
    runner: &Runner,
    id: &str,
    name: String,
    plan: &[File],
    package: PackageId,
    vicehook: bool,
    merged: bool,
) -> Result<()> {
    ensure!(!name.trim().is_empty(), "Informe o nome do mod.");
    ensure!(
        plan.iter().any(|file| !package::is_document(&file.to)),
        "Nenhum arquivo de mod para importar."
    );
    let _lock = write_lock(runner)?;
    let store = runner.store()?;
    let dir = safe_target(&store, Path::new(id))?;
    ensure!(
        dir.join("manifest.json").is_file(),
        "Mod gerenciado não encontrado."
    );
    let mut old = load_manifest(&dir)?;
    if merged {
        check_merged_vise(runner)?;
        let root_hook = Path::new("ViceHook.dll");
        let live = safe_target(&runner.engine, root_hook)?;
        if let Some(entry) = old.files.iter_mut().find(|entry| path_key(&entry.path) == "vicehook.dll")
            && let Some(file) = plan.iter().find(|file| file.to == root_hook)
            && live.is_file()
        {
            let verified = hash(&file.from)?;
            if hash(&live)? == verified {
                entry.sha256 = verified;
            }
        }
    }
    // Instalando o VISE por cima do registro ViceHook (ou vice-versa): o registro antigo é
    // absorvido pelo novo carregador. Os arquivos do outro que o novo plano não trouxer
    // saem da instalação (ex.: mods/ViceHook.dll, mods/ViceMenu.asi ao instalar o VISE),
    // senão continuariam carregando antes da ponte e disputando o F4.
    let replacing = package::loader_kind(&plan.iter().map(|f| f.to.clone()).collect::<Vec<_>>());
    let takeover = replaces_loader(&old.name.to_lowercase(), replacing);
    let plan_keys: HashSet<String> = plan.iter().map(|f| path_key(&f.to)).collect();
    // Configs do carregador antigo que o plano novo NÃO traz, para devolver no erro.
    // (VISE/ViceHook compartilham vise.ini e profiles: config do usuário fica.)
    let mut backups: Vec<(PathBuf, tempfile::NamedTempFile)> = Vec::new();
    if takeover {
        for e in &old.files {
            if package::is_document(&e.path)
                || plan_keys.contains(&path_key(&e.path))
                || !matches!(package::extension(&e.path).as_str(), "dll" | "asi")
            {
                continue;
            }
            let live = safe_target(&runner.engine, &e.path)?;
            if !live.is_file() {
                continue;
            }
            let mut copy = tempfile::NamedTempFile::new_in(&store)?;
            io::copy(&mut fs::File::open(&live)?, &mut copy)?;
            copy.as_file().sync_all()?;
            backups.push((e.path.clone(), copy));
        }
    }
    let skip: HashSet<String> = old.files.iter().map(|e| path_key(&e.path)).collect();
    // Desativa antes: valida os arquivos atuais e libera os caminhos.
    apply_impl(runner, &dir, &old, false)?;
    // Carregador substituído: os configs compartilhados do antigo que o plano novo não
    // traz (ex.: vise.ini de um VISE quando o ViceHook assume) vão para um temporário
    // antes de o `disabled/` ser refeito; saem de vez só se a ativação der certo.
    let mut kept_configs: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new();
    let hold = tempfile::tempdir_in(&store)?;
    if takeover {
        for e in &old.files {
            if !shared_loader_config(&e.path) || plan_keys.contains(&path_key(&e.path)) {
                continue;
            }
            let parked = basement(&dir, &e.path)?;
            if !parked.is_file() {
                continue;
            }
            let hold_path = hold.path().join(format!("config-{}", kept_configs.len()));
            if fs::rename(&parked, &hold_path).is_ok() {
                kept_configs.push((parked, hold_path, e.path.clone()));
            }
        }
    }
    let conflicts = destination_conflicts_skipping(runner, plan, &skip)?;
    if !conflicts.is_empty() {
        for (parked, hold_path, _) in &kept_configs {
            let _ = fs::rename(hold_path, parked);
        }
        let _ = apply_impl(runner, &dir, &old, true);
        bail!("{}", conflicts.join("\n"));
    }
    let host = if vicehook {
        vicehook_host_change(runner)?
    } else {
        None
    };
    // Carregador substituído: o que ficou em jogo e não está no plano novo sai da
    // instalação (já está guardado no antigo `disabled/`; a troca de registro só falha
    // se o novo não conseguir aplicar, e os arquivos do antigo são restaurados lá).
    if takeover {
        for e in &old.files {
            if package::is_document(&e.path) || plan_keys.contains(&path_key(&e.path)) {
                continue;
            }
            // Configs do usuário do carregador antigo que o novo plano não traz e que
            // podem pertencer ao novo também (vise.ini e profiles são compartilhados:
            // VISE e ViceHook oficiais leem vise.ini) — só remove binários (DLL/ASI).
            if !matches!(package::extension(&e.path).as_str(), "dll" | "asi" | "ini") {
                continue;
            }
            if shared_loader_config(&e.path) {
                continue;
            }
            let _ = fs::remove_file(safe_target(&runner.engine, &e.path)?);
        }
    }
    // Prepara o pacote novo numa pasta temporária (e.,g. cópia verificada).
    let tmp = tempfile::tempdir_in(&store)?;
    let mut manifest = Manifest {
        name: name.trim().into(),
        files: Vec::new(),
        package: Some(package),
    };
    let mut docs_temp = Vec::new();
    for file in plan {
        let meta = fs::symlink_metadata(&file.from)?;
        ensure!(
            meta.is_file() && !package::is_link(&meta),
            "A origem foi alterada."
        );
        if package::is_document(&file.to) {
            let target = safe_target(tmp.path(), &Path::new("docs").join(&file.to))?;
            fs::create_dir_all(target.parent().context("Destino sem pasta.")?)?;
            fs::copy(&file.from, &target)?;
            docs_temp.push(file.to.clone());
            continue;
        }
        let target = basement(tmp.path(), &file.to)?;
        fs::create_dir_all(target.parent().context("Destino sem pasta.")?)?;
        fs::copy(&file.from, &target)?;
        manifest.files.push(Entry {
            path: file.to.clone(),
            sha256: hash(&target)?,
        });
    }
    // Remove do jogo documentos antigos que não existem mais no pacote.
    for e in &old.files {
        if package::is_document(&e.path) && !docs_temp.iter().any(|d| path_key(d) == path_key(&e.path)) {
            let live = safe_target(&runner.engine, &e.path)?;
            if live.is_file() {
                let _ = fs::remove_file(&live);
            }
        }
    }
    // Substitui o conteúdo guardado do registro.
    let disabled = dir.join("disabled");
    if disabled.is_dir() {
        let _ = fs::remove_dir_all(&disabled);
    }
    if tmp.path().join("disabled").is_dir() {
        let mut parked = Vec::new();
        list_tree(tmp.path(), &mut parked)?;
        for from in parked {
            let rel = from.strip_prefix(tmp.path())?;
            let to = dir.join(rel);
            fs::create_dir_all(to.parent().context("Destino sem diretório.")?)?;
            fs::rename(&from, &to)?;
        }
    }
    let docs = dir.join("docs");
    if docs.is_dir() {
        let _ = fs::remove_dir_all(&docs);
    }
    if tmp.path().join("docs").is_dir() {
        let mut docs_files = Vec::new();
        list_tree(&tmp.path().join("docs"), &mut docs_files)?;
        for from in docs_files {
            let rel = from.strip_prefix(tmp.path())?;
            let to = dir.join(rel);
            fs::create_dir_all(to.parent().context("Destino sem diretório.")?)?;
            fs::rename(&from, &to)?;
        }
    }
    drop(tmp);
    let manifest_path = dir.join("manifest.json");
    let temp_manifest = safe_target(&dir, Path::new("manifest.json.new"))?;
    fs::write(&temp_manifest, serde_json::to_vec_pretty(&manifest)?)?;
    #[cfg(windows)]
    {
        let from = temp_manifest.clone();
        let to = manifest_path.clone();
        let _ = fs::remove_file(&manifest_path);
        fs::rename(&from, &to)?;
    }
    #[cfg(not(windows))]
    {
        fs::rename(&temp_manifest, &manifest_path)?;
    }
    // Carregador novo sobre o antigo: restos soltos nos caminhos do plano (ex.: vise.ini
    // e profiles da instalação VISE 0.5.2 sem dono, xinput1_4.dll) precisam sair antes
    // da ativação, senão `apply` vê arquivo em jogo E arquivo guardado. Vão para um
    // temporário e só saem de vez se a ativação der certo.
    let mut leftovers: Vec<(PathBuf, PathBuf)> = Vec::new();
    let save_dir = tempfile::tempdir_in(&store)?;
    for e in &manifest.files {
        if !takeover {
            break;
        }
        // Caminho que o registro antigo já detinha: o `apply_impl(..., false)` acima
        // guardou o arquivo em `disabled/`, nada solto para limpar.
        if skip.contains(&path_key(&e.path)) {
            continue;
        }
        let live = safe_target(&runner.engine, &e.path)?;
        if !live.is_file() {
            continue;
        }
        let keep = save_dir.path().join(format!("leftover-{}", leftovers.len()));
        if fs::rename(&live, &keep).is_ok() {
            leftovers.push((keep, live));
        }
    }
    // Ativa os arquivos do pacote novo.
    let activated = apply_impl(runner, &dir, &manifest, true);
    if activated.is_err() {
        for (keep, live) in leftovers.iter().rev() {
            let _ = fs::rename(keep, live);
        }
    }
    let _ = save_dir.close();
    if let Err(err) = activated {
        // Carregador no lugar do antigo: o novo não subiu — devolve os arquivos e o
        // manifesto antigos (o registro não pode ficar com o manifesto novo pela metade).
        if takeover {
            for (parked, hold_path, _) in &kept_configs {
                let _ = fs::create_dir_all(parked.parent().unwrap_or(&dir));
                let _ = fs::rename(hold_path, parked);
            }
            let _ = fs::write(dir.join("manifest.json"), serde_json::to_vec_pretty(&old)?);
            for e in &old.files {
                let Ok(parked) = basement(&dir, &e.path) else { continue };
                if !parked.is_file() {
                    continue;
                }
                let Ok(target) = safe_target(&runner.engine, &e.path) else { continue };
                if let Some(parent) = target.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = move_file(&parked, &target);
            }
            for (path, copy) in &backups {
                let _ = copy.as_file().try_clone().and_then(|mut f| {
                    f.rewind()?;
                    let Ok(target) = safe_target(&runner.engine, path) else { return Ok(()) };
                    let mut out = fs::File::create(target)?;
                    io::copy(&mut f, &mut out)?;
                    Ok(())
                });
            }
            for (_, hold_path, path) in &kept_configs {
                if let Ok(target) = safe_target(&runner.engine, path) {
                    let _ = fs::rename(hold_path, &target);
                }
            }
        }
        return Err(err);
    }
    // Take-over concluído: os configs compartilhados do carregador antigo que o plano
    // novo não trouxe voltam para a instalação.
    for (_, hold_path, path) in &kept_configs {
        let Ok(target) = safe_target(&runner.engine, path) else { continue };
        if target.exists() {
            continue;
        }
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::rename(hold_path, &target);
    }
    let _ = hold.close();
    if let Some((path, text)) = host {
        let mut temp = tempfile::NamedTempFile::new_in(&runner.root)?;
        temp.write_all(text.as_bytes())?;
        temp.as_file().sync_all()?;
        let result = if path.is_file() {
            temp.persist(&path)
        } else {
            temp.persist_noclobber(&path)
        };
        if let Err(err) = result {
            let _ = apply_impl(runner, &dir, &manifest, false);
            return Err(err).context(
                "Não foi possível atualizar env.ini. Os arquivos do ViceHook ficaram desativados.",
            );
        }
    }
    Ok(())
}

pub fn register_detected(runner: &Runner, title: &str, files: &[PathBuf]) -> Result<()> {
    let _lock = write_lock(runner)?;
    let rows = inspect(runner)?;
    let row = rows
        .iter()
        .find(|r| r.can_register && r.title == title && r.files == files)
        .context("O mod detectado mudou ou não está disponível para registro.")?;
    let claimed: HashSet<_> = rows
        .iter()
        .filter(|r| r.id.is_some())
        .flat_map(|r| r.files.iter().map(|p| path_key(p)))
        .collect();
    let store = runner.store()?;
    let (_, dir) = new_id(&store)?;
    let mut manifest = Manifest {
        name: row.title.clone(),
        files: Vec::new(),
        package: None,
    };
    for path in &row.files {
        ensure!(
            !claimed.contains(&path_key(path)),
            "Este arquivo já é gerenciado."
        );
        let live = safe_target(&runner.engine, path)?;
        manifest.files.push(Entry {
            sha256: hash(&live)?,
            path: path.clone(),
        });
    }
    let tmp = tempfile::tempdir_in(&store)?;
    record(tmp.path(), &manifest)?;
    move_file(tmp.path(), &dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{Destination, Package};

    #[test]
    fn shared_files_reports_active_mods_with_the_same_owner_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("runner");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("vodka.exe"), []).unwrap();
        let runner = Runner::open(&root).unwrap();
        let a = temp.path().join("a.dll");
        let b = temp.path().join("b.asi");
        fs::write(&a, b"aaa").unwrap();
        fs::write(&b, b"bbb").unwrap();
        import(&runner, "Mod A".into(), &[File { from: a, to: "mods/Shared.dll".into() }]).unwrap();
        // O segundo import não pode ocupar o mesmo destino; aqui simula dois
        // registros antigos (manifestos) apontando para o mesmo arquivo.
        let store = runner.store().unwrap();
        let first = fs::read_dir(&store).unwrap().flatten().next().unwrap().path();
        let mut m: serde_json::Value = serde_json::from_str(&fs::read_to_string(first.join("manifest.json")).unwrap()).unwrap();
        m["name"] = "Mod B".into();
        let second = store.join("manual-b");
        // O mesmo arquivo de destino: o segundo registro diz que é dono também.
        fs::create_dir_all(second.join("disabled/mods")).unwrap();
        fs::write(second.join("manifest.json"), m.to_string()).unwrap();
        let shared = shared_files(&runner).unwrap();
        assert!(shared.iter().any(|s| s.path == "mods/shared.dll" && s.owners.len() == 2), "{shared:?}");
        let json = export_content(&runner, "json").unwrap();
        assert!(json.contains("\"shared_files\""));
        assert!(json.contains("Mod A"));
        let md = export_content(&runner, "md").unwrap();
        assert!(md.contains("| Mod A |"));
        assert!(md.contains("Mod B"));
    }

    #[test]
    fn coexistence_keeps_both_loaders_in_either_order() {
        for vise_first in [false, true] {
            set_loader_replacement(false);
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("runner");
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("vodka.exe"), []).unwrap();
            let runner = Runner::open(&root).unwrap();
            let vise = temp.path().join("vise");
            fs::create_dir_all(vise.join("plugins")).unwrap();
            for (path, data) in [("vise_core.dll", b"vise".as_slice()), ("xinput1_4.dll", b"proxy"), ("ViceHook.dll", b"bridge"), ("plugins/vise-luau.asi", b"luau")] { fs::write(vise.join(path), data).unwrap(); }
            let hook = temp.path().join("hook");
            fs::create_dir_all(hook.join("mods")).unwrap();
            fs::write(hook.join("mods/ViceHook.dll"), b"hook").unwrap();
            fs::write(hook.join("mods/ViceMenu.asi"), b"menu").unwrap();
            let pv = Package::open(&vise).unwrap();
            let ph = Package::open(&hook).unwrap();
            let a = pv.plan(Destination::Auto, true).unwrap();
            let b = ph.plan(Destination::Auto, false).unwrap();
            if vise_first { import(&runner, "VISE".into(), &a).unwrap(); import(&runner, "ViceHook".into(), &b).unwrap(); }
            else { import(&runner, "ViceHook".into(), &b).unwrap(); import(&runner, "VISE".into(), &a).unwrap(); }
            assert_eq!(fs::read(root.join("ViceHook.dll")).unwrap(), b"bridge");
            assert_eq!(fs::read(root.join("mods/ViceHook.dll")).unwrap(), b"hook");
            assert!(root.join("vise_core.dll").is_file());
            assert_eq!(inspect(&runner).unwrap().iter().filter(|r| r.id.is_some()).count(), 2);
        }
    }

    #[test]
    fn replacement_backup_keeps_originals_and_failed_conflict_keeps_loader() {
        set_loader_replacement(false);
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("runner");
        fs::create_dir_all(root.join("mods")).unwrap();
        fs::write(root.join("vodka.exe"), []).unwrap();
        let runner = Runner::open(&root).unwrap();
        let hook = temp.path().join("hook");
        fs::create_dir_all(hook.join("mods")).unwrap();
        fs::write(hook.join("mods/ViceHook.dll"), b"original hook").unwrap();
        fs::write(hook.join("mods/ViceMenu.asi"), b"original menu").unwrap();
        let p = Package::open(&hook).unwrap();
        let old_plan = p.plan(Destination::Auto, false).unwrap();
        import_package(&runner, "ViceHook 0.14.2".into(), &old_plan, p.identity(), false).unwrap();
        let id = inspect(&runner).unwrap().into_iter().find_map(|r| r.id).unwrap();
        let vise = temp.path().join("vise");
        fs::create_dir_all(vise.join("plugins")).unwrap();
        fs::write(vise.join("vise_core.dll"), b"new vise").unwrap();
        fs::write(vise.join("plugins/other.asi"), b"new plugin").unwrap();
        fs::create_dir_all(root.join("plugins")).unwrap();
        fs::write(root.join("plugins/other.asi"), b"unmanaged").unwrap();
        let new = Package::open(&vise).unwrap();
        let plan = new.plan(Destination::Auto, false).unwrap();
        set_loader_replacement(true);
        let backup = backup_loader_replacement(&runner, &plan, Some(&id)).unwrap();
        assert_eq!(fs::read(backup.join("engine/mods/ViceHook.dll")).unwrap(), b"original hook");
        assert!(backup.join("records").join(&id).join("manifest.json").is_file());
        assert!(update(&runner, &id, "VISE".into(), &plan, new.identity(), false).is_err());
        assert_eq!(fs::read(root.join("mods/ViceHook.dll")).unwrap(), b"original hook");
        assert_eq!(fs::read(root.join("plugins/other.asi")).unwrap(), b"unmanaged");
        set_loader_replacement(false);
    }

    fn fake_runner(root: &Path) -> Runner {
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin/larp.exe"), []).unwrap();
        Runner::open(root).unwrap()
    }

    #[test]
    fn loader_owned_files_are_identified_by_owner_record() {
        let sandbox = tempfile::tempdir().unwrap();
        let runner = fake_runner(&sandbox.path().join("Larp"));
        let vise = sandbox.path().join("VISE");
        fs::create_dir_all(vise.join("plugins")).unwrap();
        fs::create_dir_all(vise.join("profiles")).unwrap();
        fs::write(vise.join("vise_core.dll"), b"core").unwrap();
        fs::write(vise.join("xinput1_4.dll"), b"proxy").unwrap();
        fs::write(vise.join("vise.ini"), b"ini").unwrap();
        fs::write(vise.join("plugins/vise-luau.asi"), b"luau").unwrap();
        fs::write(vise.join("profiles/1.0.2.1.json"), b"{}").unwrap();
        fs::write(vise.join("profiles/natives.1.0.2.1.json"), b"{}").unwrap();
        let package = Package::open(&vise).unwrap();
        let plan = package.plan(Destination::Auto, true).unwrap();
        import(&runner, "VISE 0.7.1".into(), &plan).unwrap();
        // Um mod que traz os mesmos arquivos do VISE: só os próprios ficam no plano.
        let mod_src = sandbox.path().join("ModComVise");
        fs::create_dir_all(mod_src.join("plugins")).unwrap();
        fs::create_dir_all(mod_src.join("profiles")).unwrap();
        fs::write(mod_src.join("xinput1_4.dll"), b"proxy").unwrap();
        fs::write(mod_src.join("vise_core.dll"), b"core").unwrap();
        fs::write(mod_src.join("vise.ini"), b"ini").unwrap();
        fs::write(mod_src.join("plugins/vise-luau.asi"), b"luau").unwrap();
        fs::write(mod_src.join("profiles/1.0.2.1.json"), b"{}").unwrap();
        fs::write(mod_src.join("profiles/natives.1.0.2.1.json"), b"{}").unwrap();
        fs::write(mod_src.join("plugins/mod.asi"), b"mod").unwrap();
        let package2 = Package::open(&mod_src).unwrap();
        let plan2 = package2.plan(Destination::Auto, true).unwrap();
        let skips = loader_owned(&runner, &plan2, None).unwrap();
        assert_eq!(skips.len(), 6, "skips: {skips:?}");
        assert!(skips.iter().all(|(_, owner)| owner == "VISE 0.7.1"));
        assert!(!skips.iter().any(|(p, _)| p.ends_with("mod.asi")));
        // O próprio registro VISE não está "bloqueado" contra si mesmo (alvo de atualização).
        let vise_id = inspect(&runner).unwrap().into_iter().find(|r| r.id.is_some()).unwrap().id.unwrap();
        let own = loader_owned(&runner, &plan, Some(&vise_id)).unwrap();
        assert!(own.is_empty());
    }

    #[test]
    fn vise_takes_over_the_managed_vicehook_record() {
        set_loader_replacement(true);
        let sandbox = tempfile::tempdir().unwrap();
        let runner = fake_runner(&sandbox.path().join("Larp"));
        // ViceHook oficial gerenciado (mods/ViceHook.dll + mods/ViceMenu.asi).
        let hook = sandbox.path().join("ViceHook");
        fs::create_dir_all(hook.join("mods")).unwrap();
        fs::write(hook.join("mods/ViceHook.dll"), b"hook").unwrap();
        fs::write(hook.join("mods/ViceMenu.asi"), b"menu").unwrap();
        let hook_pkg = Package::open(&hook).unwrap();
        let hook_plan = hook_pkg.plan(Destination::Auto, false).unwrap();
        import(&runner, "ViceHook + ViceMenu 0.14.2".into(), &hook_plan).unwrap();
        // VISE 0.7.1 oficial: vise.ini, profiles, xinput1_4.dll, vise_core.dll, ponte e plugins.
        let vise = sandbox.path().join("VISE");
        for dir in ["plugins", "profiles"] {
            fs::create_dir_all(vise.join(dir)).unwrap();
        }
        for (path, body) in [
            ("vise.ini", &b"ini"[..]),
            ("profiles/1.0.2.1.json", b"{}"),
            ("profiles/natives.1.0.2.1.json", b"{}"),
            ("xinput1_4.dll", b"proxy"),
            ("vise_core.dll", b"core"),
            ("ViceHook.dll", b"bridge"),
            ("plugins/vise-menu.asi", b"menu"),
            ("plugins/vise-luau.asi", b"luau"),
        ] {
            fs::write(vise.join(path), body).unwrap();
        }
        let vise_pkg = Package::open(&vise).unwrap();
        let vise_plan = vise_pkg.plan(Destination::Auto, true).unwrap();
        // Nada do ViceHook registrado bloqueia o VISE (nem vise.ini nem profiles).
        let conflicts = destination_conflicts(&runner, &vise_plan).unwrap();
        assert!(conflicts.is_empty(), "conflitos: {conflicts:?}");
        // O registro ViceHook é reconhecido como alvo da atualização (substituído).
        let identity = vise_pkg.identity();
        let paths: Vec<PathBuf> = vise_plan.iter().map(|f| f.to.clone()).collect();
        let target = update_target_for(&runner, "VISE 0.7.1", &identity, &paths, Some("VISE"))
            .unwrap()
            .expect("registro ViceHook é o alvo");
        assert_eq!(target.1, "ViceHook + ViceMenu 0.14.2");
        // Import direto (sem update): toma o lugar do registro antigo.
        import(&runner, "VISE 0.7.1".into(), &vise_plan).unwrap();
        assert!(runner.engine.join("vise_core.dll").is_file());
        assert!(runner.engine.join("vise.ini").is_file());
        assert_eq!(fs::read(runner.engine.join("xinput1_4.dll")).unwrap(), b"proxy");
        // O registro ViceHook antigo sumiu; o VISE está ativo e o mods/ViceMenu.asi
        // (que o plano do VISE não traz) saiu da instalação.
        let rows = inspect(&runner).unwrap();
        assert!(!rows.iter().any(|r| r.title.contains("ViceHook + ViceMenu") && r.id.is_some()));
        assert!(rows.iter().any(|r| r.title == "VISE 0.7.1"));
        assert!(!runner.engine.join("mods/ViceMenu.asi").exists());
        // A bridge do VISE fica junto do núcleo; o ViceMenu antigo saiu.
        assert!(runner.engine.join("ViceHook.dll").is_file());
    }

    #[test]
    fn vicehook_takes_over_the_managed_vise_record() {
        set_loader_replacement(true);
        let sandbox = tempfile::tempdir().unwrap();
        let runner = fake_runner(&sandbox.path().join("Larp"));
        let vise = sandbox.path().join("VISE 0.7.1");
        for dir in ["plugins", "profiles"] {
            fs::create_dir_all(vise.join(dir)).unwrap();
        }
        for (path, body) in [
            ("vise.ini", &b"ini"[..]),
            ("profiles/1.0.2.1.json", b"{}"),
            ("xinput1_4.dll", b"proxy"),
            ("vise_core.dll", b"core"),
            ("ViceHook.dll", b"bridge"),
            ("plugins/vise-menu.asi", b"menu"),
            ("plugins/vise-luau.asi", b"luau"),
        ] {
            fs::write(vise.join(path), body).unwrap();
        }
        let vise_pkg = Package::open(&vise).unwrap();
        let vise_plan = vise_pkg.plan(Destination::Auto, false).unwrap();
        import(&runner, "VISE 0.7.1".into(), &vise_plan).unwrap();
        assert!(runner.engine.join("vise_core.dll").is_file());
        // Agora o ViceHook oficial 0.19 por cima do VISE: take-over do registro.
        let hook = sandbox.path().join("ViceHook 0.19");
        fs::create_dir_all(hook.join("mods")).unwrap();
        fs::write(hook.join("mods/ViceHook.dll"), b"hook19").unwrap();
        fs::write(hook.join("mods/ViceMenu.asi"), b"menu19").unwrap();
        let hook_pkg = Package::open(&hook).unwrap();
        let hook_plan = hook_pkg.plan(Destination::Auto, false).unwrap();
        let paths: Vec<PathBuf> = hook_plan.iter().map(|f| f.to.clone()).collect();
        let conflicts = destination_conflicts_skipping(&runner, &hook_plan, &HashSet::new()).unwrap();
        assert!(conflicts.is_empty(), "conflitos: {conflicts:?}");
        let target = update_target_for(&runner, "ViceHook 0.19", &hook_pkg.identity(), &paths, Some("ViceHook"))
            .unwrap()
            .expect("registro VISE é o alvo");
        assert_eq!(target.1, "VISE 0.7.1");
        import(&runner, "ViceHook 0.19".into(), &hook_plan).unwrap();
        assert_eq!(fs::read(runner.engine.join("mods/ViceHook.dll")).unwrap(), b"hook19");
        assert_eq!(fs::read(runner.engine.join("mods/ViceMenu.asi")).unwrap(), b"menu19");
        // O binário do VISE que o plano do ViceHook não traz sai da instalação; o
        // vise.ini compartilhado fica (config do usuário).
        assert!(!runner.engine.join("vise_core.dll").exists());
        assert!(!runner.engine.join("plugins/vise-menu.asi").exists());
        assert!(!runner.engine.join("xinput1_4.dll").exists());
        assert!(runner.engine.join("vise.ini").is_file());
        let rows = inspect(&runner).unwrap();
        assert!(rows.iter().any(|r| r.title == "ViceHook 0.19"));
        assert!(!rows.iter().any(|r| r.title == "VISE 0.7.1"));
    }

    #[test]
    fn legacy_records_match_by_same_file_set_not_subset() {
        let sandbox = tempfile::tempdir().unwrap();
        let runner = fake_runner(&sandbox.path().join("Larp"));
        let vise = sandbox.path().join("VISE");
        fs::create_dir_all(vise.join("plugins")).unwrap();
        fs::write(vise.join("vise_core.dll"), b"core").unwrap();
        fs::write(vise.join("xinput1_4.dll"), b"proxy").unwrap();
        fs::write(vise.join("plugins/vise-luau.asi"), b"luau").unwrap();
        let package = Package::open(&vise).unwrap();
        let plan = package.plan(Destination::Auto, true).unwrap();
        import(&runner, "VISE 0.7.1".into(), &plan).unwrap();

        // Mod pequeno que só traz xinput1_4.dll: NÃO é uma atualização do VISE.
        let small = sandbox.path().join("Small");
        fs::create_dir_all(small.join("mods")).unwrap();
        fs::write(small.join("xinput1_4.dll"), b"other").unwrap();
        fs::write(small.join("mods/small.asi"), b"small").unwrap();
        let package2 = Package::open(&small).unwrap();
        let plan2 = package2.plan(Destination::Auto, true).unwrap();
        let paths2: Vec<_> = plan2.iter().map(|f| f.to.clone()).collect();
        let legacy = PackageId::default();
        assert!(update_target_for(&runner, "Small", &legacy, &paths2, None).unwrap().is_none());
        // Mas os arquivos do VISE já instalados são ignorados no plano.
        let skips = loader_owned(&runner, &plan2, None).unwrap();
        assert_eq!(skips.len(), 1);
        assert!(skips[0].0.ends_with("xinput1_4.dll"));

        // O mesmo pacote VISE reimportado (registro antigo, sem identidade) → atualização.
        let paths1: Vec<_> = plan.iter().map(|f| f.to.clone()).collect();
        let target = update_target_for(&runner, "vise", &legacy, &paths1, None).unwrap().unwrap();
        assert_eq!(target.1, "VISE 0.7.1");
    }

    #[test]
    fn update_replaces_files_and_reuses_own_paths() {
        let sandbox = tempfile::tempdir().unwrap();
        let runner = fake_runner(&sandbox.path().join("Larp"));
        let v1 = sandbox.path().join("ModA");
        fs::create_dir_all(v1.join("plugins")).unwrap();
        fs::create_dir_all(v1.join("mods")).unwrap();
        fs::write(v1.join("plugins/a.asi"), b"old a").unwrap();
        fs::write(v1.join("mods/old.asi"), b"old only").unwrap();
        let package = Package::open(&v1).unwrap();
        let plan = package.plan(Destination::Auto, true).unwrap();
        import_package(&runner, "Mod A".into(), &plan, package.identity(), false).unwrap();
        let rows = inspect(&runner).unwrap();
        let id = rows[0].id.clone().unwrap();
        assert!(runner.engine.join("plugins/a.asi").is_file());
        assert!(runner.engine.join("mods/old.asi").is_file());

        let v2 = sandbox.path().join("ModA-v2");
        fs::create_dir_all(v2.join("plugins")).unwrap();
        fs::create_dir_all(v2.join("mods")).unwrap();
        fs::write(v2.join("plugins/a.asi"), b"new a").unwrap();
        fs::write(v2.join("mods/new.asi"), b"new only").unwrap();
        let package2 = Package::open(&v2).unwrap();
        let plan2 = package2.plan(Destination::Auto, true).unwrap();
        let identity2 = package2.identity();
        let target = update_target_for(&runner, "Mod A", &identity2, &plan2.iter().map(|f| f.to.clone()).collect::<Vec<_>>(), None).unwrap().unwrap();
        assert_eq!(target.0, id);
        update(&runner, &id, "Mod A".into(), &plan2, identity2.clone(), false).unwrap();
        assert_eq!(fs::read(runner.engine.join("plugins/a.asi")).unwrap(), b"new a");
        assert!(runner.engine.join("mods/new.asi").is_file());
        assert!(!runner.engine.join("mods/old.asi").exists());
        let rows = inspect(&runner).unwrap();
        assert_eq!(rows[0].status, Status::Enabled);
        assert_eq!(rows[0].files.len(), 2);
        // A identidade nova reconhece o alvo, e o caminho de atualização é reutilizável.
        let again = update_target_for(&runner, "Mod A", &identity2, &plan2.iter().map(|f| f.to.clone()).collect::<Vec<_>>(), None).unwrap();
        assert_eq!(again.unwrap().0, id);
        toggle(&runner, &id, false).unwrap();
        toggle(&runner, &id, true).unwrap();
        assert!(runner.engine.join("plugins/a.asi").is_file());
        assert!(runner.engine.join("mods/new.asi").is_file());
        // O nome antigo (sem a identidade) também é reconhecido.
        let legacy = PackageId::default();
        assert!(update_target_for(&runner, "mod a", &legacy, &[], None).unwrap().is_some());
    }

    #[test]
    fn reactivation_checks_new_variant_and_keeps_parked_files() {
        let temp = tempfile::tempdir().unwrap();
        let runner = fake_runner(&temp.path().join("game"));
        let src = temp.path().join("Octane.asi");
        fs::write(&src, b"mod").unwrap();
        let package = Package::open(&src).unwrap();
        let plan = package.plan(Destination::Auto, true).unwrap();
        assert_eq!(plan[0].to, Path::new("mods/Octane.asi"));
        import(&runner, "Octane".into(), &plan).unwrap();
        let id = inspect(&runner).unwrap()[0].id.clone().unwrap();
        toggle(&runner, &id, false).unwrap();
        let other = runner.engine.join("mods/Octane.dll");
        fs::write(&other, b"other").unwrap();
        assert!(
            toggle(&runner, &id, true)
                .unwrap_err()
                .to_string()
                .contains("Octane")
        );
        assert_eq!(fs::read(&other).unwrap(), b"other");
        fs::remove_file(other).unwrap();
        toggle(&runner, &id, true).unwrap();
        assert_eq!(
            fs::read(runner.engine.join("mods/Octane.asi")).unwrap(),
            b"mod"
        );
    }

    #[test]
    fn console_payload_cannot_be_mixed_with_pc_plugin() {
        let temp = tempfile::tempdir().unwrap();
        let runner = fake_runner(&temp.path().join("game"));
        let src = temp.path().join("mixed");
        fs::create_dir_all(&src).unwrap();
        for n in ["test.asi", "patch.ELF"] {
            fs::write(src.join(n), []).unwrap();
        }
        let pack = Package::open(&src).unwrap();
        let plan = pack.plan(Destination::Auto, false).unwrap();
        assert!(import(&runner, "mixed".into(), &plan).is_err());
        assert!(!runner.engine.join("mods/test.asi").exists());
    }

    #[test]
    #[ignore = "requer ZIP local da ficha 250158"]
    fn vicejobs_release_roundtrip() {
        let temp = tempfile::tempdir().unwrap();
        let runner = fake_runner(&temp.path().join("game"));
        let pack = Package::open(Path::new(
            "docs/deepseek/raw/packages/lc/vicejobs_1797334796_916175.zip",
        ))
        .unwrap();
        assert_eq!(pack.catalog.as_ref().unwrap().id, "250158");
        let plan = pack.plan(Destination::Auto, true).unwrap();
        import(&runner, "ViceJobs".into(), &plan).unwrap();
        for n in [
            "mods/ViceJobsBank.asi",
            "mods/scripts/vicejobs/main.lua",
            "mods/scripts/vicejobs/lang_pt-BR.txt",
        ] {
            assert!(runner.engine.join(n).is_file(), "{n}");
        }
        let id = inspect(&runner).unwrap()[0].id.clone().unwrap();
        toggle(&runner, &id, false).unwrap();
        toggle(&runner, &id, true).unwrap();
        assert!(
            runner
                .engine
                .join("mods/scripts/vicejobs/main.lua")
                .is_file()
        );
    }

    #[test]
    fn install_toggle_and_keep_conflicts() {
        let sandbox = tempfile::tempdir().unwrap();
        let runner = fake_runner(&sandbox.path().join("Larp"));
        let source = sandbox.path().join("Pacote");
        fs::create_dir_all(source.join("plugins")).unwrap();
        fs::create_dir_all(source.join("mods/stream/car")).unwrap();
        fs::write(source.join("plugins/car.asi"), b"fake plugin").unwrap();
        fs::write(source.join("mods/stream/car/model.yft"), b"fake model").unwrap();
        fs::write(source.join("install.cmd"), b"never run").unwrap();
        let package = Package::open(&source).unwrap();
        let plan = package.plan(Destination::Auto, true).unwrap();
        assert_eq!(plan.len(), 2);
        import(&runner, package.name.clone(), &plan).unwrap();
        let rows = inspect(&runner).unwrap();
        let row = &rows[0];
        assert_eq!(row.status, Status::Enabled);
        assert_eq!(row.files.len(), 2);
        assert!(import(&runner, "Conflicting package".into(), &plan).is_err());
        let id = row.id.as_ref().unwrap();
        toggle(&runner, id, false).unwrap();
        assert_eq!(inspect(&runner).unwrap()[0].status, Status::Disabled);
        assert!(!runner.engine.join("plugins/car.asi").exists());
        assert!(import(&runner, "Also conflicts while disabled".into(), &plan).is_err());
        toggle(&runner, id, true).unwrap();
        assert_eq!(
            fs::read(runner.engine.join("plugins/car.asi")).unwrap(),
            b"fake plugin"
        );
        assert!(runner.engine.join("mods/stream/car/model.yft").is_file());
        fs::write(runner.engine.join("plugins/car.asi"), b"user edit").unwrap();
        assert!(toggle(&runner, id, false).is_err());
        assert_eq!(
            fs::read(runner.engine.join("plugins/car.asi")).unwrap(),
            b"user edit"
        );
    }

    #[test]
    fn detect_and_register_contractor_without_claiming_vise() {
        let t = tempfile::tempdir().unwrap();
        let runner = fake_runner(t.path());
        fs::create_dir(runner.engine.join("scripts")).unwrap();
        fs::create_dir(runner.engine.join("plugins")).unwrap();
        for path in [
            "scripts/contractor.luau",
            "plugins/contractor-pay.asi",
            "vise_core.dll",
            "plugins/vise-luau.asi",
        ] {
            fs::write(runner.engine.join(path), b"fixture").unwrap();
        }
        fs::write(runner.engine.join("contractor-install.json"),
            r#"{"files":[{"path":"scripts/contractor.luau"},{"path":"plugins/contractor-pay.asi"},{"path":"vise_core.dll"}]}"#).unwrap();
        fs::create_dir_all(t.path().join("mods")).unwrap();
        fs::write(t.path().join("mods/ViceMenu.asi"), b"fixture").unwrap();
        let rows = inspect(&runner).unwrap();
        assert!(
            rows.iter()
                .any(|row| row.title == "ViceMenu" && row.origin == "Detectado na raiz")
        );
        let detected = rows.iter().find(|row| row.can_register).unwrap();
        assert_eq!(detected.files.len(), 2);
        let row = inspect(&runner).unwrap().into_iter().find(|row| row.can_register).unwrap();
        register_detected(&runner, &row.title, &row.files).unwrap();
        let managed = inspect(&runner)
            .unwrap()
            .into_iter()
            .find_map(|row| row.id)
            .unwrap();
        toggle(&runner, &managed, false).unwrap();
        assert!(runner.engine.join("vise_core.dll").is_file());
        assert!(runner.engine.join("plugins/vise-luau.asi").is_file());
        assert!(!runner.engine.join("scripts/contractor.luau").exists());
    }

    #[test]
    fn legacy_manifest_documents_do_not_block_delete() {
        let t = tempfile::tempdir().unwrap();
        let runner = fake_runner(&t.path().join("Larp"));
        let source = t.path().join("mod-src");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("car.asi"), b"plugin").unwrap();
        let package = Package::open(&source).unwrap();
        let plan = package.plan(Destination::Auto, true).unwrap();
        import(&runner, "Car".into(), &plan).unwrap();
        let id = inspect(&runner).unwrap()[0].id.clone().unwrap();
        // Simula um manifesto antigo com licença registrada e o arquivo já removido do disco.
        let dir = runner.store().unwrap().join(&id);
        let mut m: Manifest = serde_json::from_reader(fs::File::open(dir.join("manifest.json")).unwrap()).unwrap();
        m.files.push(Entry {
            path: PathBuf::from("plugins/LICENSE"),
            sha256: "0".repeat(64),
        });
        fs::write(dir.join("manifest.json"), serde_json::to_vec(&m).unwrap()).unwrap();
        let row = inspect(&runner).unwrap().remove(0);
        assert_eq!(row.status, Status::Enabled);
        toggle(&runner, &id, false).unwrap();
        let row = inspect(&runner).unwrap().remove(0);
        assert_eq!(row.status, Status::Disabled);
        delete(&runner, &id).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn delete_requires_disabled_and_intact_files() {
        let t = tempfile::tempdir().unwrap();
        let runner = fake_runner(&t.path().join("Larp"));
        let source = t.path().join("mod-src");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("car.asi"), b"plugin").unwrap();
        fs::write(source.join("README.txt"), b"docs").unwrap();
        let package = Package::open(&source).unwrap();
        let plan = package.plan(Destination::Auto, true).unwrap();
        import(&runner, "Car".into(), &plan).unwrap();
        let row = inspect(&runner).unwrap().remove(0);
        let id = row.id.clone().unwrap();
        assert!(!row.reversible);
        assert!(delete(&runner, &id).is_err());
        let live: Vec<_> = row
            .files
            .iter()
            .map(|p| runner.engine.join(p))
            .filter(|p| p.is_file())
            .collect();
        assert_eq!(live.len(), 1, "mod ativo continua instalado após exclusão negada");
        toggle(&runner, &id, false).unwrap();
        let row = inspect(&runner).unwrap().remove(0);
        assert!(row.reversible);
        let live_file = runner.engine.join(&row.files[0]);
        let parked = runner.store().unwrap().join(&id).join("disabled").join(&row.files[0]);
        fs::write(&parked, b"user edit").unwrap();
        assert!(delete(&runner, &id).is_err());
        fs::write(
            &parked,
            b"plugin",
        )
        .unwrap();
        delete(&runner, &id).unwrap();
        assert!(!runner.store().unwrap().join(&id).exists());
        assert!(inspect(&runner).unwrap().is_empty());
        assert!(!live_file.exists());
        // Reimportar depois de excluir funciona e cria um registro novo.
        import(&runner, "Car".into(), &plan).unwrap();
        let id2 = inspect(&runner).unwrap()[0].id.clone().unwrap();
        assert_ne!(id, id2);
    }

    #[test]
    fn nmvi_assets_move_with_their_mod() {
        let t = tempfile::tempdir().unwrap();
        let runner = fake_runner(&t.path().join("Larp"));
        let source = t.path().join("fixture");
        for file in [
            "mods/NMVI.asi",
            "plugins/vise-vfs.asi",
            "vise-vfs.ini",
            "NativeUIVI-probe/stream/clients/marina/recipe.txt",
        ] {
            let path = source.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"fixture").unwrap();
        }
        let package = Package::open(&source).unwrap();
        let plan = package.plan(Destination::Auto, true).unwrap();
        fs::create_dir_all(runner.engine.join("plugins")).unwrap();
        fs::write(runner.engine.join("plugins/vise-vfs.asi"), b"stock VFS").unwrap();
        assert!(import(&runner, "Marina".into(), &plan).is_err());
        assert_eq!(
            fs::read(runner.engine.join("plugins/vise-vfs.asi")).unwrap(),
            b"stock VFS"
        );
        assert!(!runner.engine.join("mods/NMVI.asi").exists());
        fs::remove_file(runner.engine.join("plugins/vise-vfs.asi")).unwrap();
        import(&runner, "Marina".into(), &plan).unwrap();
        let row = inspect(&runner).unwrap().pop().unwrap();
        let id = row.id.as_ref().unwrap();
        assert_eq!(row.status, Status::Enabled);
        toggle(&runner, id, false).unwrap();
        assert!(!runner.engine.join("vise-vfs.ini").exists());
        toggle(&runner, id, true).unwrap();
        assert!(
            runner
                .engine
                .join("NativeUIVI-probe/stream/clients/marina/recipe.txt")
                .is_file()
        );
    }

    #[test]
    fn vicehook_import_preserves_vise_and_merges_lmb_host_setting() {
        let t = tempfile::tempdir().unwrap();
        let runner = fake_runner(t.path());
        fs::write(runner.root.join("larp-launcher.exe"), []).unwrap();
        fs::write(runner.root.join("recomplauncher.json"), b"{}").unwrap();
        fs::write(runner.engine.join("xinput1_4.dll"), b"existing VISE proxy").unwrap();
        fs::write(runner.root.join("env.ini"), b"LARP_HDR=1\r\n").unwrap();
        let payload = t.path().join("fixture.dll");
        fs::write(&payload, b"fixture").unwrap();
        let files = [
            File {
                from: payload.clone(),
                to: "mods/ViceHook.dll".into(),
            },
            File {
                from: payload,
                to: "mods/ViceMenu.asi".into(),
            },
        ];
        import_vicehook(&runner, "ViceHook oficial".into(), &files).unwrap();
        assert_eq!(
            fs::read_to_string(runner.root.join("env.ini")).unwrap(),
            "LARP_HDR=1\r\nLARP_PLUGIN_HOST=ViceHook.dll\r\n"
        );
        assert_eq!(
            fs::read(runner.engine.join("xinput1_4.dll")).unwrap(),
            b"existing VISE proxy"
        );
        assert!(runner.engine.join("mods/ViceMenu.asi").is_file());
        assert!(vicehook_host_change(&runner).unwrap().is_none());
        assert!(
            fs::read_dir(runner.store().unwrap())
                .unwrap()
                .flatten()
                .any(|p| p
                    .file_name()
                    .to_string_lossy()
                    .starts_with("env-before-vicehook-"))
        );
        fs::write(
            runner.root.join("env.ini"),
            b"LARP_PLUGIN_HOST=Other.dll\r\n",
        )
        .unwrap();
        assert!(vicehook_host_change(&runner).is_err());
    }

    #[test]
    fn radio_proxy_keeps_its_assets_and_is_blocked_on_lmb() {
        let t = tempfile::tempdir().unwrap();
        let runner = fake_runner(&t.path().join("Larp"));
        fs::write(runner.root.join("larp-launcher.exe"), []).unwrap();
        fs::write(runner.root.join("recomplauncher.json"), b"{}").unwrap();
        let source = t.path().join("RadioVolumeControl");
        fs::create_dir_all(source.join("fonts")).unwrap();
        for name in [
            "winmm.dll",
            "radio_style.ini",
            "Oswald-SemiBold.ttf",
            "promptfont.ttf",
            "fonts/Oswald-OFL.txt",
        ] {
            fs::write(source.join(name), b"fixture").unwrap();
        }
        let plan = Package::open(&source)
            .unwrap()
            .plan(Destination::Plugins, true)
            .unwrap();
        for path in [
            "winmm.dll",
            "radio_style.ini",
            "Oswald-SemiBold.ttf",
            "promptfont.ttf",
            "fonts/Oswald-OFL.txt",
        ] {
            assert!(plan.iter().any(|f| f.to == Path::new(path)));
            assert!(package::runner_destination(Path::new(path)));
        }
        assert_eq!(
            destination_conflicts(&runner, &plan).unwrap(),
            vec![RADIO_LMB.to_string()]
        );
        assert!(import(&runner, "Rádio".into(), &plan).is_err());
        assert!(!runner.engine.join("winmm.dll").exists());
    }

    #[test]
    fn repeated_license_names_do_not_conflict_and_each_copy_is_retained() {
        let temp = tempfile::tempdir().unwrap();
        let runner = fake_runner(&temp.path().join("Larp"));
        fs::create_dir_all(runner.engine.join("plugins")).unwrap();
        fs::write(
            runner.engine.join("plugins/licence"),
            b"existing unrelated licence",
        )
        .unwrap();
        for name in ["First", "Second"] {
            let source = temp.path().join(name);
            fs::create_dir_all(source.join("plugins")).unwrap();
            fs::write(source.join("plugins/LICENCE"), name).unwrap();
            fs::write(
                source.join("plugins").join(format!("{name}.asi")),
                b"plugin",
            )
            .unwrap();
            let package = Package::open(&source).unwrap();
            let plan = package.plan(Destination::Auto, true).unwrap();
            assert!(destination_conflicts(&runner, &plan).unwrap().is_empty());
            import(&runner, name.into(), &plan).unwrap();
            let row = inspect(&runner)
                .unwrap()
                .into_iter()
                .find(|row| row.title == name)
                .unwrap();
            assert_eq!(row.files.len(), 1);
            let docs = documentation_folder(&runner, row.id.as_ref().unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(
                fs::read_to_string(docs.join("plugins/LICENCE")).unwrap(),
                name
            );
            assert!(
                !destination_conflicts(&runner, &plan).unwrap().is_empty(),
                "real plugin remains protected"
            );
        }
        assert_eq!(
            fs::read(runner.engine.join("plugins/licence")).unwrap(),
            b"existing unrelated licence"
        );
        assert!(runner.engine.join("plugins/First.asi").is_file());
        assert!(runner.engine.join("plugins/Second.asi").is_file());
    }

    #[test]
    #[ignore = "fixture local de aceitação, somente leitura"]
    fn real_installation() {
        let path = std::env::var_os("VICE_MODS_TEST_RUNNER").expect("Defina VICE_MODS_TEST_RUNNER");
        let runner = Runner::open(Path::new(&path)).unwrap();
        let rows = inspect(&runner).unwrap();
        assert!(rows.iter().any(|row| {
            row.title.starts_with("O Contratado")
                && row
                    .files
                    .iter()
                    .any(|f| f.ends_with(Path::new("scripts/contractor.luau")))
        }));
        for row in rows {
            println!(
                "{}: {} ({})",
                row.title,
                row.files.len(),
                row.status.label()
            );
        }
    }

    #[test]
    fn launch_target_prefers_larp_launcher_with_play_and_reads_recomplauncher() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("larp.exe"), b"exe").unwrap();
        let runner = Runner::open(root.path()).unwrap();
        let engine = runner.engine.clone();
        let base = runner.root.clone();
        // Sem launcher: cai para o executável da engine, sem argumentos.
        assert_eq!(
            launch_target(&runner),
            Some((engine.join("larp.exe"), Vec::new()))
        );
        // Launcher presente: --play é o start do recomplauncher.json oficial.
        fs::write(base.join("larp-launcher.exe"), b"exe").unwrap();
        assert_eq!(
            launch_target(&runner),
            Some((base.join("larp-launcher.exe"), vec!["--play".to_owned()]))
        );
    }

    #[test]
    fn recomplauncher_json_controls_program_and_arguments_without_leaving_the_folder() {
        let root = tempfile::tempdir().unwrap();
        let start = root.path().join("launcher");
        fs::create_dir_all(start.join("tools")).unwrap();
        fs::write(start.join("tools/run.exe"), b"exe").unwrap();
        fs::write(
            start.join("recomplauncher.json"),
            r#"{"start":{"program":["tools/run.exe"],"args":["--play","--profile","custom"]}}"#,
        )
        .unwrap();
        let (program, args) = recomplauncher_start(&start.join("recomplauncher.json")).unwrap();
        assert_eq!(program, start.join("tools/run.exe"));
        assert_eq!(args, vec!["--play".to_owned(), "--profile".to_owned(), "custom".to_owned()]);
        // Escape da pasta do launcher é rejeitado (e o executável nem é usado).
        fs::write(
            start.join("recomplauncher.json"),
            r#"{"start":{"program":["../tools/run.exe"],"args":[]}}"#,
        )
        .unwrap();
        assert!(recomplauncher_start(&start.join("recomplauncher.json")).is_none());
        // Programa inexistente também é ignorado.
        fs::write(
            start.join("recomplauncher.json"),
            r#"{"start":{"program":["tools/missing.exe"]}}"#,
        )
        .unwrap();
        assert!(recomplauncher_start(&start.join("recomplauncher.json")).is_none());
    }

    #[test]
    fn selected_launcher_takes_precedence_and_never_switches_to_the_engine() {
        let (_sandbox, runner) = engine_root("larp.exe");
        assert!(runner.launcher_program().is_none());
        assert!(launch_game(&runner).is_err());

        let launcher = runner.root.join("Custom Launcher.exe");
        fs::write(&launcher, []).unwrap();
        fs::write(runner.root.join("larp-launcher.exe"), []).unwrap();
        let selected = Runner::open(&launcher).unwrap();
        assert_eq!(selected.engine, runner.engine);
        assert_eq!(launch_target(&selected), Some((launcher.clone(), Vec::new())));

        fs::remove_file(&launcher).unwrap();
        assert!(selected.launcher_program().is_none());
        assert!(launch_game(&selected).is_err());
    }

    #[test]
    fn selected_engine_receives_game_arguments_even_with_a_launcher_present() {
        let (_sandbox, runner) = engine_root("larp.exe");
        let engine = runner.engine.join("larp.exe");
        fs::write(runner.root.join("larp-launcher.exe"), []).unwrap();
        let game = runner.root.join(GAME_EXE);
        fs::write(&game, []).unwrap();

        let selected = Runner::open(&engine).unwrap();
        assert_eq!(launch_target(&selected), Some((engine, run_args(&runner, &game))));
    }

    #[test]
    fn vodka_continued_selected_folder_uses_its_launcher() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("vodka-continued.exe"), []).unwrap();
        fs::write(temp.path().join("vodka-continued-launcher.exe"), []).unwrap();
        let runner = Runner::open(temp.path()).unwrap();
        assert_eq!(runner.engine_kind(), Engine::Vodka);
        let (program, args) = launch_target(&runner).unwrap();
        assert_eq!(program, runner.root.join("vodka-continued-launcher.exe"));
        assert!(args.is_empty());
    }

    #[test]
    fn launch_target_without_any_executable_is_none() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("larp.exe"), b"exe").unwrap();
        let runner = Runner::open(root.path()).unwrap();
        fs::remove_file(bin.join("larp.exe")).unwrap();
        assert!(launch_target(&runner).is_none());
        assert!(launch_game(&runner).is_err());
    }

    fn engine_root(exe: &str) -> (tempfile::TempDir, Runner) {
        let sandbox = tempfile::tempdir().unwrap();
        let root = sandbox.path().join("Engine");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin").join(exe), []).unwrap();
        let runner = Runner::open(&root).unwrap();
        (sandbox, runner)
    }

    #[test]
    fn engines_are_recognized_by_their_executable() {
        for (exe, expected) in [
            ("larp.exe", Engine::Larp),
            ("vodka.exe", Engine::Vodka),
            ("vodka-znver5.exe", Engine::VodkaRdna),
            ("tequila.exe", Engine::Tequila),
            ("victory.exe", Engine::Xnmem),
            ("darner.exe", Engine::Darner),
            ("clancy.exe", Engine::Clancy),
        ] {
            let (_sandbox, runner) = engine_root(exe);
            assert_eq!(runner.engine_kind(), expected, "{exe}");
        }
        let (_sandbox, runner) = engine_root("vodka.exe");
        assert!(runner.standard_vodka());
        assert!(!runner.more_better());
        // Larp More Better exige o launcher + recomplauncher.json.
        fs::write(runner.root.join("larp-launcher.exe"), []).unwrap();
        fs::write(runner.root.join("recomplauncher.json"), b"{}").unwrap();
        assert_eq!(runner.engine_kind(), Engine::Vodka);
    }

    #[test]
    fn launch_commands_follow_each_engine_cli() {
        let (_sandbox, runner) = engine_root("vodka.exe");
        let game = runner.root.join("GTA6");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("game_scarlett_master.exe"), []).unwrap();
        // Config local da instalação tem prioridade sobre a config da máquina.
        fs::write(
            runner.root.join("launcher-config.json"),
            format!(r#"{{"paths":{{"gameDir":{:?}}}}}"#, game.display().to_string()),
        )
        .unwrap();
        let (program, args) = launch_target(&runner).unwrap();
        assert_eq!(program, runner.engine.join("vodka.exe"));
        assert_eq!(
            args,
            vec![
                "run".to_owned(),
                game.join("game_scarlett_master.exe").display().to_string(),
                "--execute".to_owned()
            ]
        );
        // Console do launcher (launcher-config.json) entra como --console.
        fs::write(
            runner.root.join("launcher-config.json"),
            format!(r#"{{"paths":{{"gameDir":{:?}}},"launch":{{"console":"series-s"}}}}"#, game.display().to_string()),
        )
        .unwrap();
        let (_, args) = launch_target(&runner).unwrap();
        assert!(args.ends_with(&["--console".to_owned(), "series-s".to_owned()]));

        // Darner: o jogo pode vir do DARNER_GAME_DIR, mas o alvo usa o exe do jogo.
        let (_sandbox, darner) = engine_root("darner.exe");
        let game = darner.root.join("GTA6");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("game_scarlett_master.exe"), []).unwrap();
        let (program, args) = launch_target(&darner).unwrap();
        assert_eq!(program, darner.engine.join("darner.exe"));
        assert_eq!(args[0], "run");
        assert_eq!(args[2], "--execute");
        assert_eq!(engine_env(&darner)[0].0, "DARNER_GAME_DIR");
    }

    #[test]
    fn lmb_toml_and_clancy_ini_give_the_game_folder_and_console() {
        let (_sandbox, runner) = engine_root("larp.exe");
        let game = runner.root.join("GTA6");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("game_scarlett_master.exe"), []).unwrap();
        fs::write(
            runner.root.join("lmb.toml"),
            format!(
                "[meta]\nconsole = \"series-x\"\ngame_dir = '{}'\n",
                game.display()
            ),
        )
        .unwrap();
        assert_eq!(game_dir(&runner), Some(game.clone()));
        let (program, args) = launch_target(&runner).unwrap();
        assert_eq!(program, runner.engine.join("larp.exe"));
        assert_eq!(args, vec![
            "run".to_owned(),
            game.join("game_scarlett_master.exe").display().to_string(),
            "--execute".to_owned(),
            "--console".to_owned(),
            "series-x".to_owned()
        ]);

        let (_sandbox, clancy) = engine_root("clancy.exe");
        fs::remove_file(clancy.engine.join("clancy.exe")).unwrap();
        fs::create_dir_all(clancy.engine.join("bin")).unwrap();
        fs::write(clancy.engine.join("bin/clancy.exe"), []).unwrap();
        fs::write(
            clancy.root.join("launcher.ini"),
            format!("game_dir = {}\nconsole = series-s\n", game.display()),
        )
        .unwrap();
        assert_eq!(clancy.engine_kind(), Engine::Clancy);
        assert_eq!(game_dir(&clancy), Some(game.clone()));
        let (program, args) = launch_target(&clancy).unwrap();
        assert_eq!(program, clancy.engine.join("bin/clancy.exe"));
        assert_eq!(args[args.len() - 1], "series-s");
        assert_eq!(args, vec![
            "run".to_owned(),
            game.join("game_scarlett_master.exe").display().to_string(),
            "--execute".to_owned(),
            "--console".to_owned(),
            "series-s".to_owned()
        ]);
    }
}
