#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod compat;
mod dependencies;
mod diagnostics;
mod i18n;
mod library;
mod loader;
mod logs;
mod snapshot;
mod notes;
mod remote_catalog;
mod opener;
mod package;
mod theme;
mod ui;
mod updates;
mod waves;

use anyhow::{Context, Result};
use dependencies::Dependency;
use eframe::egui::{self, Color32, CornerRadius, Stroke, Vec2};
use library::{Row, Runner, Status};
use package::{Destination, File, Package};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
};

const TITLE: &str = "VIse Manager";

fn prefs_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|path| PathBuf::from(path).join("Vice Mods").join("runner.json"))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct InstallationPreference {
    engine: PathBuf,
    launcher: Option<PathBuf>,
}

fn saved_runner() -> Option<Runner> {
    let data = fs::read(prefs_path()?).ok()?;
    if let Ok(pref) = serde_json::from_slice::<InstallationPreference>(&data) {
        let mut runner = Runner::open(&pref.engine).ok()?;
        runner.launcher = pref.launcher;
        return Some(runner);
    }
    Runner::open(&serde_json::from_slice::<PathBuf>(&data).ok()?).ok()
}

fn lang_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("Vice Mods").join("lang.txt"))
}

fn saved_lang() -> i18n::Lang {
    lang_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|code| i18n::Lang::from_code(&code))
        .unwrap_or(i18n::Lang::En)
}

fn remember_lang(lang: i18n::Lang) -> Result<()> {
    if let Some(path) = lang_path() {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, lang.code())?;
    }
    Ok(())
}

fn remember(runner: &Runner) -> Result<()> {
    if let Some(path) = prefs_path() {
        fs::create_dir_all(path.parent().unwrap())?;
        let tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        serde_json::to_writer(tmp.as_file(), &InstallationPreference {
            engine: runner.engine.clone(),
            launcher: runner.launcher.clone(),
        })?;
        tmp.persist(path)?;
    }
    Ok(())
}

fn display_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
}

/// Procura um mod gerenciado que corresponde a este pacote e devolve o alvo de
/// atualização (id, nome e arquivos antigos fora do novo plano).
fn find_update_target(runner: &Runner, package: &Package) -> Option<UpdateTarget> {
    let identity = package.identity();
    let name = package
        .catalog
        .as_ref()
        .map(|e| e.nome.clone())
        .unwrap_or_else(|| package.name.clone());
    let plan_paths: Vec<PathBuf> = package
        .plan(Destination::Auto, runner.vise())
        .map(|plan| plan.iter().map(|f| f.to.clone()).collect())
        .unwrap_or_default();
    // Instalar o VISE com o ViceHook oficial no lugar (ou vice-versa): o registro do outro
    // carregador é substituído (alvo de atualização), mesmo com nome/arquivos diferentes.
    let replacing = package::loader_kind(&plan_paths);
    let (id, current_name, files) =
        library::update_target_for(runner, &name, &identity, &plan_paths, replacing).ok()??;
    let keep: Vec<String> = plan_paths
        .iter()
        .map(|p| p.to_string_lossy().replace('\\', "/").to_lowercase())
        .collect();
    let removed = files
        .into_iter()
        .filter(|f| !keep.contains(&f.to_string_lossy().replace('\\', "/").to_lowercase()))
        .collect();
    Some(UpdateTarget {
        id: id.clone(),
        name: current_name,
        removed,
        owned: files_for_update(runner, &id),
    })
}

fn files_for_update(runner: &Runner, id: &str) -> Vec<PathBuf> {
    library::inspect(runner).unwrap_or_default().into_iter().find(|r| r.id.as_deref() == Some(id)).map(|r| r.files).unwrap_or_default()
}

fn dependency_target(runner: &Runner, dep: Dependency, plan: &[File]) -> Result<Option<UpdateTarget>> {
    // Instalar VISE com um registro ViceHook oficial presente (ou ViceHook com um VISE
    // registrado) substitui o registro do outro carregador: ele é o alvo da "atualização".
    let replaces = if dep.is_vicehook() {
        Some("ViceHook")
    } else if dep == Dependency::Nmvi {
        None
    } else {
        Some("VISE")
    };
    let matches: Vec<_> = library::inspect(runner)?.into_iter().filter(|r| {
        let title = r.title.to_lowercase();
        let expected = if dep.is_vicehook() { "vicehook" } else if dep == Dependency::Nmvi { "nmvi" } else { "vise" };
        r.id.is_some()
            && ((title.contains(expected)
                && (!dep.is_vicehook() || !r.files.iter().any(|path| path == Path::new("vise_core.dll")))
                && r.files.iter().any(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(dep.anchor()))))
                || library::replaces_loader(&title, replaces))
    }).collect();
    anyhow::ensure!(matches.len() <= 1, "Mais de um registro possui esta dependência. Resolva os registros antes de substituir.");
    let Some(row) = matches.into_iter().next() else { return Ok(None) };
    let kept: Vec<_> = plan.iter().map(|f| f.to.to_string_lossy().replace('\\', "/").to_lowercase()).collect();
    let removed = row.files.iter().filter(|p| !kept.contains(&p.to_string_lossy().replace('\\', "/").to_lowercase())).cloned().collect();
    Ok(Some(UpdateTarget { id: row.id.unwrap(), name: row.title, removed, owned: row.files }))
}

struct Preview {
    package: Package,
    name: String,
    destination: Destination,
    plan: Result<Vec<File>>,
    review: compat::Review,
    dependency: Option<(Dependency, PathBuf)>,
    merged_hook: Option<Package>,
    /// Sugestão lida do README/INSTALL do pacote ou do texto colado pelo usuário.
    notes: notes::Notes,
    /// De onde veio a sugestão automática (ex.: "README.md").
    notes_source: Option<String>,
    /// Caixa "Installation" editável pelo usuário (tutorial colado).
    installation: String,
    /// Documentos de instrução encontrados no pacote (README, INSTALL, TUTORIAL…).
    instructions: Vec<PathBuf>,
    /// Documento selecionado no combo de instruções.
    instructions_choice: usize,
    /// Já aplicou a sugestão automática no combo de destino?
    notes_applied: bool,
    /// Registro gerenciado que este pacote atualiza (mesmo nome), se houver.
    update_of: Option<UpdateTarget>,
    /// Arquivos ignorados por já serem do carregador instalado (path, dono).
    loader_skips: Vec<(PathBuf, String)>,
    replace_loader: bool,
    exclusive_loader: bool,
    /// Família do carregador escolhida na revisão (detectada ou manual).
    family: Option<loader::Family>,
    /// Detecção automática (família + pistas) para exibir na revisão.
    detection: loader::Detection,
}

/// Rótulo do que cada escolha de família faz com os arquivos sem pasta.
fn family_choice_label(family: Option<loader::Family>) -> String {
    match family {
        Some(loader::Family::Vise) => tr!("VISE — .asi em plugins/ e .luau em scripts/ (carrega ViceHook/SHVI com a ponte)"),
        Some(loader::Family::ViceHook) => tr!("ViceHook — .asi/.dll em mods/ (com ViceMenu.asi ou Kerosene)"),
        None => tr!("Deixar a pasta automática (planos do pacote)"),
    }
}

/// Mod gerenciado identificado como o mesmo pacote que está sendo importado.
#[derive(Clone, Debug)]
struct UpdateTarget {
    id: String,
    name: String,
    /// Arquivos do manifesto atual que o novo plano não mantém (saem na atualização).
    removed: Vec<PathBuf>,
    owned: Vec<PathBuf>,
}

/// Remove do plano os arquivos que já pertencem ao carregador instalado
/// (VISE/ViceHook etc.): eles não podem ser sobrescritos por um mod comum,
/// mas também não devem bloquear a importação do resto do pacote.
fn prune_loader_files(
    runner: Option<&Runner>,
    plan: Result<Vec<File>>,
    skip_record: Option<&str>,
) -> (Result<Vec<File>>, Vec<(PathBuf, String)>) {
    let (Ok(plan), Some(runner)) = (&plan, runner) else {
        return (plan, Vec::new());
    };
    let skips = library::loader_owned(runner, plan, skip_record).unwrap_or_default();
    if skips.is_empty() {
        return (Ok(plan.clone()), skips);
    }
    let kept: Vec<File> = plan
        .iter()
        .filter(|f| !skips.iter().any(|(p, _)| p == &f.to))
        .cloned()
        .collect();
    (Ok(kept), skips)
}

fn preserve_loader_configs(
    runner: Option<&Runner>,
    plan: Result<Vec<File>>,
    replaceable: &[PathBuf],
) -> (Result<Vec<File>>, Vec<(PathBuf, String)>) {
    let (Ok(files), Some(runner)) = (&plan, runner) else { return (plan, Vec::new()) };
    if package::loader_kind(&files.iter().map(|f| f.to.clone()).collect::<Vec<_>>()).is_none() {
        return (Ok(files.clone()), Vec::new());
    }
    let skips: Vec<_> = files.iter().filter(|f| {
        library::shared_loader_config(&f.to)
            && runner.engine.join(&f.to).is_file()
            && !replaceable.iter().any(|path| {
                path.to_string_lossy().replace('\\', "/")
                    .eq_ignore_ascii_case(&f.to.to_string_lossy().replace('\\', "/"))
            })
    })
        .map(|f| (f.to.clone(), tr!("configuração existente"))).collect();
    let kept = files.iter().filter(|f| !skips.iter().any(|(p, _)| *p == f.to)).cloned().collect();
    (Ok(kept), skips)
}

fn push_loader_skips(review: &mut compat::Review, skips: &[(PathBuf, String)]) {
    for (path, owner) in skips {
        review.warnings.push(tr!(
            "Ignorado (já instalado por {}): {}",
            owner,
            display_path(path)
        ));
    }
}

/// Traduz a coluna `destinos` da ficha do catálogo no destino sugerido pelo combo
/// (sugestão; o usuário pode escolher outro no combo).
fn catalog_destination(entry: &package::CatalogEntry) -> Option<package::Destination> {
    let dest = entry.destinos.to_lowercase();
    if dest.contains("plugins") {
        Some(package::Destination::Plugins)
    } else if dest.contains("pasta mods")
        || dest.contains("mods/")
        || dest.contains("mods\\")
        || dest.contains("vicemenu")
    {
        Some(package::Destination::Mods)
    } else if dest.contains("scripts") {
        Some(package::Destination::Scripts)
    } else {
        None
    }
}

impl Preview {
    fn new(
        package: Package,
        runner: Option<&Runner>,
        dependency: Option<(Dependency, PathBuf)>,
        update_of: Option<UpdateTarget>,
    ) -> Self {
        library::set_loader_replacement(false);
        let destination = Destination::Auto;
        let has_vise = runner.is_some_and(Runner::vise);
        let raw_plan = match &dependency {
            Some((release, _)) => release.plan(&package, runner),
            None => package.plan(destination, has_vise),
        };
        let replaceable = update_of.as_ref().map_or(&[][..], |target| target.owned.as_slice());
        let (raw_plan, config_skips) = preserve_loader_configs(runner, raw_plan, replaceable);
        let (plan, mut loader_skips) = if dependency.is_some() { (raw_plan, Vec::new()) } else { prune_loader_files(
            runner, raw_plan, update_of.as_ref().map(|u| u.id.as_str()),
        ) };
        loader_skips.extend(config_skips);
        let mut review = Self::review(runner, &plan, &package, update_of.as_ref());
        push_loader_skips(&mut review, &loader_skips);
        // Destino indicado pela ficha do catálogo (quando o pacote é conhecido).
        if let Some(entry) = &package.catalog
            && let Some(forced) = catalog_destination(entry)
            && plan.as_ref().is_ok_and(|p| p.iter().any(|f| !package::is_document(&f.to)))
        {
            review.warnings.push(tr!(
                "Destino indicado pela ficha {}: {} (sugestão).",
                entry.id,
                i18n::t(forced.label()).to_uppercase()
            ));
        }
        if dependency.as_ref().is_some_and(|(dep, _)| dep.is_vicehook())
            && let Some(runner) = runner
        {
            match library::vicehook_host_change(runner) {
                Ok(Some(_)) => review.warnings.push("O env.ini do Larp More Better receberá LARP_PLUGIN_HOST=ViceHook.dll. O VISE permanece com seu proxy atual.".into()),
                Ok(None) => {}
                Err(err) => review.blocked.push(format!("{err:#}")),
            }
        }
        // README/INSTALL do pacote: usa o texto de instalação antes de qualquer palpite.
        let (package_notes, package_source) = notes::from_package(&package, has_vise);
        // Família do carregador (VISE ou ViceHook): detecta pelo texto, pelos
        // arquivos e pela ficha. Só altera o plano de "arquivos sem pasta" no
        // `recompute`; aqui fica a pista para a revisão.
        let (runner_vise, runner_hook) = runner.map(loader::installed).unwrap_or((false, false));
        let plan_paths: Vec<PathBuf> = plan.as_ref().map(|p| p.iter().map(|f| f.to.clone()).collect()).unwrap_or_default();
        let detection = loader::detect(&loader::Signals {
            text: &package_notes.text,
            files: &plan_paths,
            package_name: &package.name,
            catalog_deps: loader::catalog_deps(&package),
            runner_vise,
            runner_vicehook: runner_hook,
        });
        let family = detection.family;
        let name = dependency
            .as_ref()
            .map(|(release, _)| release.label().to_owned())
            .unwrap_or_else(|| package.name.clone());
        let instructions = notes::instruction_files(&package);
        let mut preview = Self {
            name,
            package,
            destination,
            plan,
            review,
            dependency,
            merged_hook: None,
            notes: package_notes,
            notes_source: package_source,
            installation: String::new(),
            instructions,
            instructions_choice: 0,
            notes_applied: false,
            update_of,
            loader_skips,
            replace_loader: false,
            exclusive_loader: false,
            family,
            detection,
        };
        // A família detectada decide o destino dos "arquivos sem pasta" (ex.:
        // `.asi` solto em mods/ ou plugins/) já na primeira abertura.
        preview.recompute(runner, has_vise);
        preview
    }

    /// Destino sugerido pela ficha do catálogo (texto da coluna `destinos`), só
    /// como sugestão: o combo de destino continua editável.
    fn suggested_destination(&self) -> Option<package::Destination> {
        if let Some(destination) = self.notes.destination {
            return Some(destination);
        }
        let entry = self.package.catalog.as_ref()?;
        catalog_destination(entry)
    }

    /// Recalcula plano e revisão para o destino atual (e o carregador instalado).
    fn recompute(&mut self, runner: Option<&Runner>, _vise: bool) {
        self.set_loader_mode();
        let family = if self.dependency.is_some() { None } else { self.family };
        let plan = match (&self.merged_hook, &self.dependency) {
            (Some(hook), _) => dependencies::merged_vise_plan(&self.package, hook, runner),
            (None, Some((dep, _))) => dep.plan(&self.package, runner),
            (None, None) => self.package.plan_for(self.destination, family),
        };
        let replaceable = self.update_of.as_ref().filter(|_| !self.replace_loader)
            .map_or(&[][..], |target| target.owned.as_slice());
        let (plan, config_skips) = preserve_loader_configs(runner, plan, replaceable);
        let (plan, mut skips) = if self.dependency.is_some() { (plan, Vec::new()) } else { prune_loader_files(
            runner, plan, self.update_of.as_ref().map(|u| u.id.as_str()),
        ) };
        skips.extend(config_skips);
        self.plan = plan;
        self.loader_skips = skips;
        self.review = Self::review(runner, &self.plan, &self.package, self.update_of.as_ref());
        if self.merged_hook.is_some() && let Some(runner) = runner
            && let Err(err) = library::check_merged_vise(runner)
        {
            self.review.blocked.push(err.to_string());
        }
        push_loader_skips(&mut self.review, &self.loader_skips);
        self.publish_destination_hint();
    }

    fn set_loader_mode(&self) {
        if self.exclusive_loader {
            library::set_exclusive_loader();
        } else {
            library::set_loader_replacement(self.replace_loader);
        }
    }

    /// Coloca no review a sugestão de destino atual (texto colado > README do pacote).
    fn publish_destination_hint(&mut self) {
        const FAMILY_PREFIX: &str = "Carregador do mod detectado";
        const FAMILY_PREFIX_EN: &str = "Detected mod loader";
        self.review.warnings.retain(|w| {
            !w.starts_with("Destino do mod (")
                && !w.starts_with("Mod destination (")
                && !w.starts_with(FAMILY_PREFIX)
                && !w.starts_with(FAMILY_PREFIX_EN)
        });
        if let Some(reason) = &self.notes.reason {
            let source = match &self.notes_source {
                Some(file) => tr!("lido de {}", file),
                None => tr!("lido do texto de instalação"),
            };
            self.review
                .warnings
                .push(tr!("Destino do mod ({}): {}", source, i18n::t(reason)));
        }
        // Família do carregador: linha curta na revisão + dica das pastas.
        if let Some(family) = self.family {
            let mut text = tr!(
                "Carregador do mod detectado: {} — .asi em {}, .luau em {}, .lua em mods/scripts/<mod>/",
                family.label(),
                if family == loader::Family::Vise { "plugins/" } else { "mods/" },
                "scripts/"
            );
            let mut shown = false;
            if let Ok(plan) = &self.plan {
                let paths: Vec<PathBuf> = plan.iter().map(|f| f.to.clone()).collect();
                let misplaced = loader::misplaced(&paths, family);
                if !misplaced.is_empty() {
                    let first = &misplaced[0];
                    text = tr!(
                        "Carregador do mod detectado: {} — {} arquivo(s) fora da pasta convencional (ex.: {} deveria ir para {})",
                        family.label(),
                        misplaced.len(),
                        display_path(&first.path),
                        first.expected
                    );
                    shown = true;
                }
            }
            if !shown {
                // Sem arquivos fora da convenção: o plano já segue a pasta certa;
                // a linha só informa o carregador e as pastas usadas.
            }
            self.review.warnings.push(text);
        }
    }

    /// Família ativa na revisão (manual ou detectada) e as pistas da detecção.
    fn family_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        match self.family {
            Some(family) => lines.push(tr!(
                "Carregador deste mod: {} — {}",
                family.label(),
                family_choice_label(Some(family))
            )),
            None => lines.push(tr!("Carregador deste mod: não identificado (VISE ou ViceHook).")),
        }
        for reason in self.detection.reasons.iter().take(4) {
            lines.push(format!("· {}", i18n::t(reason)));
        }
        if let Ok(plan) = &self.plan
            && let Some(family) = self.family
        {
            let paths: Vec<PathBuf> = plan.iter().map(|f| f.to.clone()).collect();
            let misplaced = loader::misplaced(&paths, family);
            for m in misplaced.iter().take(6) {
                lines.push(tr!(
                    "Arquivo fora da pasta do {}: {} deveria ficar em {}",
                    family.label(),
                    display_path(&m.path),
                    m.expected
                ));
            }
            // Pasta de destino dos arquivos sem pasta (raiz do pacote) segundo a família.
            let loose: Vec<String> = paths
                .iter()
                .filter(|p| p.iter().count() == 1)
                .filter_map(|p| {
                    let destination = loader::loose_destination(p, family)?;
                    Some(format!("{} → {}/", p.to_string_lossy(), destination.label()))
                })
                .take(4)
                .collect();
            if !loose.is_empty() {
                lines.push(tr!("Arquivos sem pasta: {}", loose.join(", ")));
            }
        }
        lines
    }

    /// Aplica (ou remove, se o texto ficar vazio) a sugestão do texto de instalação.
    /// A caixa tem prioridade sobre o README do pacote.
    fn apply_installation(&mut self, vise: bool) {
        let files: Vec<PathBuf> = match &self.plan {
            Ok(plan) => plan
                .iter()
                .filter(|f| !package::is_document(&f.to))
                .map(|f| f.to.clone())
                .collect(),
            Err(_) => Vec::new(),
        };
        let text = self.installation.trim();
        if text.is_empty() {
            let (notes, source) = notes::from_package(&self.package, vise);
            self.notes = notes;
            self.notes_source = source;
        } else {
            self.notes = notes::interpret(text, &files, vise);
            self.notes_source = None;
        }
        self.publish_destination_hint();
    }

    /// Re-detecta a família com o texto de instalação atual (READMe ou caixa
    /// colada). Só troca a família se o texto apontar claramente para a outra.
    fn redetect_family(&mut self, runner: Option<&Runner>) {
        let (runner_vise, runner_hook) = runner.map(loader::installed).unwrap_or((false, false));
        let files: Vec<PathBuf> = self
            .plan
            .as_ref()
            .map(|p| p.iter().map(|f| f.to.clone()).collect())
            .unwrap_or_default();
        let detection = loader::detect(&loader::Signals {
            text: &self.notes.text,
            files: &files,
            package_name: &self.package.name,
            catalog_deps: loader::catalog_deps(&self.package),
            runner_vise,
            runner_vicehook: runner_hook,
        });
        if let Some(family) = detection.family {
            self.family = Some(family);
        }
        if !detection.reasons.is_empty() {
            self.detection = detection;
        }
    }
    fn review(runner: Option<&Runner>, plan: &Result<Vec<File>>, package: &Package, update: Option<&UpdateTarget>) -> compat::Review {
        let mut review = match (runner, plan) {
            (Some(runner), Ok(plan)) => {
                let skip = update.map(|u| u.owned.iter().map(|p| p.to_string_lossy().replace('\\', "/").to_lowercase()).collect()).unwrap_or_default();
                compat::review_skipping(runner, plan, &skip).unwrap_or_else(|err| compat::Review {
                    blocked: vec![format!("{err:#}")],
                    warnings: Vec::new(),
                })
            }
            _ => compat::Review::default(),
        };
        if let Some(entry) = &package.catalog {
            let how = match package.catalog_match {
                Some("arquivo") => "reconhecida pelos arquivos do pacote",
                Some("nome") => "reconhecida pelo nome do pacote",
                Some("pasta") => "reconhecida pela pasta",
                _ => "reconhecida pelo hash do ZIP",
            };
            review.warnings.push(tr!(
                "Ficha LC {} ({}) — {}\nDependências declaradas: {}\nDestino indicado: {}\nConflitos relatados: {}",
                entry.id,
                i18n::t(how),
                entry.nome,
                i18n::data(&entry.dependencias),
                i18n::data(&entry.destinos),
                i18n::data(&entry.conflitos)
            ));
            // Dependências declaradas na ficha que precisam de carregador ausente viram bloqueio,
            // não só aviso (ex.: ficha exige VISE e não há VISE no runner/plano).
            if let (Some(runner), Ok(plan)) = (runner, plan) {
                let req = entry.dependencias.to_lowercase();
                let triagem = entry.triagem.to_lowercase();
                // Fichas de save/mídia/console/ferramenta não são "mods importáveis": o texto de
                // dependências descreve o uso do jogo, não um carregador. Não bloquear por isso.
                let mod_like = triagem == "importavel" || triagem == "confere" || triagem == "manual";
                let in_plan = |n: &str| {
                    plan.iter().any(|f| {
                        f.to.file_name()
                            .is_some_and(|x| x.to_string_lossy().eq_ignore_ascii_case(n))
                    })
                };
                let has_vise = runner.vise() || in_plan("vise_core.dll");
                let has_hook = runner.has_vicehook_runtime() || in_plan("ViceHook.dll");
                // "não precisa de VISE", "VISE opcional", "sem VISE" não contam como exigência.
                let needs = |k: &str| loader::requires(&req, k);
                // Save/mídia/console/ferramenta: o texto de dependências descreve o uso do jogo,
                // não um carregador. Segue só com os avisos (texto da ficha).
                if mod_like {
                    if needs("vise") && !needs("visehook") && !has_vise {
                        review.blocked.push(tr!(
                            "Ficha {} exige VISE, que não foi detectado nesta instalação (nem no pacote). Instale o VISE antes.",
                            entry.id
                        ));
                    }
                    if needs("vicehook") && !has_hook {
                        review.blocked.push(tr!(
                            "Ficha {} exige ViceHook.dll, que não foi detectada nesta instalação nem no pacote.",
                            entry.id
                        ));
                    }
                    if needs("vicemenu") && !in_plan("ViceMenu.asi") && runner.vice_menu_folders().is_empty() {
                        review.warnings.push(tr!("Ficha {} menciona ViceMenu, que não foi detectado.", entry.id));
                    }
                    if needs("kerosene")
                        && !in_plan("Kerosene.asi")
                        && !runner.engine.join("mods/Kerosene.asi").is_file()
                        && !runner.engine.join("plugins/Kerosene.asi").is_file()
                    {
                        review.warnings.push(tr!(
                            "Ficha {} é um addon/plugin Kerosene, mas Kerosene.asi não foi encontrado em mods nem plugins.",
                            entry.id
                        ));
                    }
                }
            }
        }
        review
    }
}

enum Finished {
    Package(Box<Preview>),
    Updated(&'static str),
    /// Mensagem dinâmica (ex.: caminho salvo ou dados do snapshot).
    Message(String),
}

/// Ação pendente de confirmação (segundo clique) para ativar, desativar ou excluir.
struct Confirm {
    id: String,
    enable: bool,
    label: &'static str,
}
impl Confirm {
    fn toggle(id: &str, enable: bool) -> Self {
        Self {
            id: id.to_owned(),
            enable,
            label: if enable { "Ativar" } else { "Desativar" },
        }
    }
    fn delete(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            enable: false,
            label: "Excluir definitivamente",
        }
    }
}

struct App {
    runner: Option<Runner>,
    rows: Vec<Row>,
    selected: Option<usize>,
    query: String,
    preview: Option<Preview>,
    suspended_preview: Option<Preview>,
    worker: Option<Receiver<Result<Finished>>>,
    message: Option<(bool, String)>,
    installed_warnings: Vec<String>,
    dismissed_warnings: std::collections::HashSet<String>,
    diagnostics: diagnostics::Diagnostics,
    confirm: Option<Confirm>,
    delete_plan: Option<library::DeletionPlan>,
    tab: Tab,
    log_book: logs::LogBook,
    log_pick: Option<usize>,
    lang: i18n::Lang,
    /// Consulta de atualização em andamento (thread separada do `worker`).
    update_worker: Option<Receiver<(Result<updates::UpdateInfo>, Vec<dependencies::OfficialRelease>)>>,
    catalog_worker: Receiver<remote_catalog::Catalog>,
    catalog_refresh: std::sync::mpsc::SyncSender<()>,
    remote_catalog: remote_catalog::Catalog,
    official_releases: Vec<dependencies::OfficialRelease>,
    /// Última consulta de atualização concluída (Some = aviso disponível).
    update_info: Option<updates::UpdateInfo>,
    /// Versão que o usuário marcou "Depois" nesta sessão (não mostra mais o aviso).
    update_later: Option<String>,
    /// Já pediu a consulta automática na abertura?
    update_checked: bool,
    /// Última verificação de "jogo aberto" (só para o rótulo do botão).
    game_open: bool,
    /// Último instante em que `game_open` foi consultado.
    game_open_at: Option<std::time::Instant>,
    /// Snapshots guardados da instalação atual.
    snapshots: Vec<snapshot::Snapshot>,
    /// Snapshot selecionado na aba BACKUPS.
    snapshot_pick: Option<String>,
    /// Diferença (snapshot × estado atual) do snapshot selecionado.
    snapshot_diff: Option<Result<snapshot::Diff>>,
    /// Pedido de restauração já armado (primeiro clique); o segundo executa.
    snapshot_armed: Option<String>,
    snapshot_delete: Option<String>,
    /// Painel "Criar snapshot" aberto (escolha entre Mods + Configs e pasta completa).
    snapshot_chooser: bool,
    /// Relatório da última restauração (pasta de retrato + texto).
    snapshot_rollback: Option<(PathBuf, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Mods,
    Logs,
    Backups,
}

impl App {
    fn new(context: &egui::Context, runner: Option<Runner>) -> Self {
        theme::install_fonts(context);
        theme::apply(context);
        let lang = saved_lang();
        i18n::set_lang(lang);
        let (catalog_worker, catalog_refresh) = remote_catalog::start(context.clone());
        let mut app = Self {
            runner,
            rows: Vec::new(),
            selected: None,
            query: String::new(),
            preview: None,
            suspended_preview: None,
            worker: None,
            message: None,
            installed_warnings: Vec::new(),
            dismissed_warnings: Default::default(),
            diagnostics: diagnostics::Diagnostics::default(),
            confirm: None,
            delete_plan: None,
            tab: Tab::Mods,
            log_book: logs::LogBook::default(),
            log_pick: None,
            lang,
            update_worker: None,
            catalog_worker,
            catalog_refresh,
            remote_catalog: remote_catalog::Catalog::default(),
            official_releases: Vec::new(),
            update_info: None,
            update_later: None,
            update_checked: false,
            game_open: false,
            game_open_at: None,
            snapshots: Vec::new(),
            snapshot_pick: None,
            snapshot_diff: None,
            snapshot_armed: None,
            snapshot_delete: None,
            snapshot_chooser: false,
            snapshot_rollback: None,
        };
        app.refresh();
        app
    }

    fn refresh(&mut self) {
        if let Some(runner) = &self.runner {
            let prior = self
                .selected
                .and_then(|i| self.rows.get(i))
                .map(|row| (row.id.clone(), row.title.clone()));
            match library::inspect(runner) {
                Ok(rows) => {
                    self.rows = rows;
                    self.diagnostics = diagnostics::Diagnostics::read(runner);
                    self.installed_warnings = compat::inventory(runner)
                        .map(|v| v.warnings)
                        .unwrap_or_default();
                    self.snapshots = snapshot::snapshots(runner);
                    self.snapshot_rollback = snapshot::last_rollback(runner);
                    if let Some(pick) = &self.snapshot_pick
                        && !self.snapshots.iter().any(|s| &s.id == pick)
                    {
                        self.snapshot_pick = None;
                        self.snapshot_diff = None;
                    }
                    if let Some(pick) = self.snapshot_pick.clone() {
                        self.snapshot_diff = Some(snapshot::diff(runner, &pick));
                    } else {
                        self.snapshot_diff = None;
                    }
                    if self.tab == Tab::Logs {
                        self.log_book = logs::LogBook::read(runner);
                    }
                    self.selected = prior
                        .and_then(|(id, title)| {
                            self.rows.iter().position(|row| {
                                (id.is_some() && row.id == id) || row.title == title
                            })
                        })
                        .or_else(|| (!self.rows.is_empty()).then_some(0));
                }
                Err(err) => self.message = Some((true, format!("{err:#}"))),
            }
        }
    }

    fn choose_runner(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title(tr!("Selecione o executável do launcher"))
            .add_filter("EXE", &["exe"]);
        if let Some(runner) = &self.runner {
            dialog = dialog.set_directory(&runner.root);
        }
        let Some(launcher) = dialog.pick_file() else {
            return;
        };
        let installation = Runner::open(&launcher).or_else(|error| {
            let Some(folder) = rfd::FileDialog::new()
                .set_title(tr!("Selecione a pasta da instala??o deste launcher"))
                .set_directory(launcher.parent().unwrap_or(Path::new(".")))
                .pick_folder()
            else {
                return Err(error);
            };
            let mut runner = Runner::open(&folder)?;
            runner.launcher = Some(fs::canonicalize(&launcher)?);
            Ok(runner)
        });
        match installation {
            Ok(runner) => {
                self.message = remember(&runner)
                    .err()
                    .map(|err| (true, format!("{err:#}")));
                self.runner = Some(runner);
                self.game_open = false;
                self.game_open_at = None;
                self.preview = None;
                self.selected = None;
                self.rows.clear();
                self.dismissed_warnings.clear();
                self.snapshots.clear();
                self.snapshot_pick = None;
                self.snapshot_diff = None;
                self.snapshot_armed = None;
                self.snapshot_delete = None;
                self.refresh();
            }
            Err(err) => self.message = Some((true, format!("{err:#}"))),
        }
    }

    fn do_work(
        &mut self,
        context: &egui::Context,
        work: impl FnOnce() -> Result<Finished> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        self.message = None;
        let context = context.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            context.request_repaint();
        });
    }

    /// Atualiza (a cada 2 s) se o jogo da instalação atual está aberto, só para
    /// o rótulo do botão JOGAR/EM EXECUÇÃO. A checagem usa `tasklist` e sai do
    /// caminho rápido quando nada mudou.
    fn poll_game_state(&mut self) {
        let due = self
            .game_open_at
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(2));
        if !due {
            return;
        }
        self.game_open_at = Some(std::time::Instant::now());
        self.game_open = self
            .runner
            .as_ref()
            .and_then(|runner| library::is_game_running(runner).ok())
            .unwrap_or(false);
    }

    /// Consulta o GitHub em segundo plano para saber se há uma versão nova
    /// do Vice Mods (uma vez por abertura, sem travar a interface).
    fn maybe_check_update(&mut self, context: &egui::Context) {
        if self.update_checked || self.update_worker.is_some() {
            return;
        }
        self.update_checked = true;
        let (tx, rx) = mpsc::channel();
        self.update_worker = Some(rx);
        let context = context.clone();
        let repo = updates::repo();
        std::thread::spawn(move || {
            let releases = dependencies::latest_releases();
            let _ = tx.send((updates::check_for(&repo), releases));
            context.request_repaint();
        });
    }

    fn update_work(&mut self) {
        let Some(worker) = &self.worker else {
            return;
        };
        let result = match worker.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("A operação foi interrompida.")),
        };
        self.worker = None;
        match result {
            Ok(Finished::Package(p)) => self.preview = Some(*p),
            Ok(Finished::Updated(message)) => {
                self.message = Some((false, message.to_owned()));
                self.refresh();
                self.resume_preview();
            }
            Ok(Finished::Message(message)) => {
                self.message = Some((false, message));
                self.refresh();
                self.resume_preview();
            }
            Err(err) => {
                self.message = Some((true, format!("{err:#}")));
                self.refresh();
                self.resume_preview();
            }
        }
    }

    fn open_package(&mut self, context: &egui::Context, path: PathBuf) {
        let runner = self.runner.clone();
        self.preview = None;
        self.do_work(context, move || {
            let package = Package::open(&path)?;
            let update_of = runner.as_ref().and_then(|runner| find_update_target(runner, &package));
            Ok(Finished::Package(Box::new(Preview::new(
                package,
                runner.as_ref(),
                None,
                update_of,
            ))))
        });
    }

    fn resume_preview(&mut self) {
        if let Some(mut preview) = self.suspended_preview.take() {
            let vise = self.runner.as_ref().is_some_and(Runner::vise);
            preview.recompute(self.runner.as_ref(), vise);
            self.preview = Some(preview);
        }
    }

    fn fetch_dependency(&mut self, context: &egui::Context, release: Dependency) {
        let official = self.official_releases.iter().find(|entry| entry.dependency == release).cloned();
        self.fetch_dependency_release(context, release, official, false);
    }

    fn fetch_merged_vise(&mut self, context: &egui::Context) {
        let runner = self.runner.clone();
        let mut releases = self.official_releases.clone();
        self.do_work(context, move || {
            if ![Dependency::Vise, Dependency::ViceHook].iter()
                .all(|dependency| releases.iter().any(|release| release.dependency == *dependency))
            {
                releases.extend(dependencies::latest_releases());
            }

            let vise = releases.iter().find(|release| release.dependency == Dependency::Vise);
            let hook = releases.iter().find(|release| release.dependency == Dependency::ViceHook);
            let vise_version = vise.map_or(Dependency::Vise097, |_| Dependency::Vise);
            let hook_version = hook.map_or(Dependency::Vice0281, |_| Dependency::ViceHook);
            let (package, path) = vise_version.download(vise)?;
            let (hook_package, _) = hook_version.download(hook)?;
            let plan = dependencies::merged_vise_plan(&package, &hook_package, runner.as_ref())?;
            let target = runner.as_ref().map(|runner| dependency_target(runner, Dependency::Vise, &plan))
                .transpose()?.flatten();
            let mut preview = Preview::new(package, runner.as_ref(), Some((Dependency::Vise, path)), target);
            preview.merged_hook = Some(hook_package);
            preview.name = format!(
                "{} + {} (Experimental)",
                dependencies::displayed_label(&releases, vise_version),
                dependencies::displayed_label(&releases, hook_version),
            );
            preview.recompute(runner.as_ref(), runner.as_ref().is_some_and(Runner::vise));
            Ok(Finished::Package(Box::new(preview)))
        });
    }

    fn fetch_dependency_release(
        &mut self,
        context: &egui::Context,
        release: Dependency,
        official: Option<dependencies::OfficialRelease>,
        exclusive: bool,
    ) {
        let runner = self.runner.clone();
        self.suspended_preview = self.preview.take();
        self.do_work(context, move || {
            let (package, path) = release.download(official.as_ref())?;
            let update_of = if let Some(runner) = runner.as_ref().filter(|_| !exclusive) {
                let plan = release.plan(&package, Some(runner))?;
                dependency_target(runner, release, &plan)?
            } else { None };
            let mut preview = Preview::new(
                package,
                runner.as_ref(),
                Some((release, path)),
                update_of,
            );
            if let Some(official) = official {
                preview.name = official.label;
            }
            if exclusive {
                preview.exclusive_loader = true;
                preview.replace_loader = true;
                preview.recompute(runner.as_ref(), runner.as_ref().is_some_and(Runner::vise));
            }
            Ok(Finished::Package(Box::new(preview)))
        });
    }

    /// Cabeçalho: marca, instalação ativa e a faixa de navegação com as ações.
    fn banner(&mut self, ui: &mut egui::Ui) {
        let busy = self.worker.is_some();
        let left = ui.max_rect().left();
        let width = ui.max_rect().width();

        ui.horizontal(|ui| {
            // Marca em branco e laranja, e logo abaixo a instalação
            // em vigor. A marca e a legenda ficam na mesma coluna, sem se sobrepor.
            let mut job = egui::text::LayoutJob::default();
            job.append("VIse ", 0.0, ui::label_format(32.0, 700.0, theme::TEXT));
            job.append("Manager", 0.0, ui::label_format(32.0, 700.0, theme::ACCENT));
            let galley = ui.painter().layout_job(job);
            ui.allocate_ui_with_layout(
                Vec2::new(galley.size().x.max(360.0), galley.size().y + 26.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    selectable_galley(ui, galley.clone(), theme::TEXT);
                    ui.add_space(3.0);
                    let (first, second) = match &self.runner {
                        Some(runner) => installation_line(runner),
                        None => ("NENHUMA INSTALAÇÃO".to_owned(), tr!("Selecione o executável do launcher").to_string()),
                    };
                    for line in [first, second] {
                        let galley = ui.painter().layout_no_wrap(
                            line,
                            theme::label(10.0),
                            theme::MUTED,
                        );
                        selectable_galley(ui, galley, theme::MUTED);
                        ui.add_space(1.0);
                    }
                },
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Max), |ui| {
                ui.add_space(12.0);
                if ui::button(ui, "TROCAR INSTALAÇÃO", ui::Kind::Default, !busy, f32::NAN)
                    .clicked()
                {
                    self.choose_runner();
                }
                ui.add_space(4.0);
                self.game_actions(ui, busy);
                ui.add_space(4.0);
                match &self.runner {
                    Some(_) => {
                        ui::badge(ui, "INSTALAÇÃO ATIVA", theme::SUCCESS);
                        ui::dot(ui, theme::SUCCESS);
                    }
                    None => {
                        ui::badge(ui, "SEM INSTALAÇÃO", theme::WARNING);
                        ui::dot(ui, theme::WARNING);
                    }
                };
            });
        });

        // Faixa de navegação: abas à esquerda, ações à direita.
        ui.add_space(4.0);
        let top = ui.cursor().top();
        ui.painter().rect_filled(
            egui::Rect::from_min_size(
                egui::Pos2::new(left, top),
                Vec2::new(width, 1.0),
            ),
            0,
            theme::HAIRLINE,
        );
        ui.add_space(1.0);
        ui.horizontal(|ui| {
            if ui::tab(ui, "BIBLIOTECA", 0, self.tab == Tab::Mods).clicked() {
                self.tab = Tab::Mods;
            }
            ui.add_space(10.0);
            let clues = self.log_book.total_clues();
            if ui::tab(ui, "LOGS", clues, self.tab == Tab::Logs).clicked() {
                self.tab = Tab::Logs;
                if let Some(runner) = &self.runner {
                    self.log_book = logs::LogBook::read(runner);
                    self.log_pick = None;
                }
            }
            ui.add_space(10.0);
            if ui::tab(ui, "BACKUPS", self.snapshots.len(), self.tab == Tab::Backups).clicked() {
                self.tab = Tab::Backups;
                if let Some(runner) = &self.runner {
                    self.snapshots = snapshot::snapshots(runner);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let enabled = self.runner.is_some() && !busy;
                if ui::button(ui, "ATUALIZAR", ui::Kind::Default, enabled, f32::NAN).clicked() {
                    self.refresh();
                    let _ = self.catalog_refresh.try_send(());
                    // Reconsulta a versão nova do Vice Mods junto com a atualização da lista.
                    self.update_checked = false;
                }
                let mut release = None;
                let menu = ui::button(ui, "DEPENDÊNCIAS", ui::Kind::Default, enabled, f32::NAN);
                egui::Popup::menu(&menu).show(|ui| {
                    ui.set_min_width(280.0);
                    ui.label(tr!("Instalar um único carregador"));
                    ui::hint(ui, "Substitui os carregadores gerenciados, incluindo a mesclagem. Uma cópia de segurança será criada.");
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for dependency in [Dependency::ViceHook, Dependency::Vise, Dependency::Nmvi] {
                            let official = self.official_releases.iter().find(|entry| entry.dependency == dependency);
                            let version = dependencies::displayed_label(&self.official_releases, dependency);
                            let label = if dependency == Dependency::Nmvi {
                                version.to_owned()
                            } else {
                                tr!("Somente {}", version)
                            };
                            if ui.button(label).clicked() {
                                release = Some((dependency, official.cloned(), dependency != Dependency::Nmvi));
                            }
                        }
                        ui.collapsing(tr!("Versões anteriores"), |ui| {
                            for choice in Dependency::CHOICES {
                                if ui.button(i18n::t(choice.label())).clicked() {
                                    release = Some((choice, None, choice != Dependency::Nmvi));
                                }
                            }
                        });
                    });
                });
                if ui::button(ui, "IMPORTAR PASTA", ui::Kind::Default, enabled, f32::NAN).clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_title(tr!("Importar pasta de mod"))
                        .pick_folder()
                {
                    self.open_package(ui.ctx(), path);
                }
                if ui::button(ui, "IMPORTAR MOD", ui::Kind::Primary, enabled, f32::NAN).clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_title(tr!("Importar mod"))
                        .add_filter(
                            &tr!("Pacotes"),
                            &["zip", "7z", "rar", "tar", "gz", "tgz", "xz", "bz2"],
                        )
                        .add_filter(
                            &tr!("Arquivos de mod"),
                            &["asi", "dll", "luau", "lua", "js", "mjs", "addon", "addon64"],
                        )
                        .pick_file()
                {
                    self.open_package(ui.ctx(), path);
                }
                if let Some((choice, official, exclusive)) = release.filter(|_| enabled) {
                    self.fetch_dependency_release(ui.ctx(), choice, official, exclusive);
                }
                if ui::button(ui, "INSTALAR VISE + ViceHook", ui::Kind::Default, enabled, f32::NAN).clicked() && enabled {
                    self.fetch_merged_vise(ui.ctx());
                }
                let export = ui::button(ui, "EXPORTAR", ui::Kind::Default, enabled, f32::NAN);
                egui::Popup::menu(&export).show(|ui| {
                    ui.set_min_width(240.0);
                    ui.label(tr!("Exportar lista de mods"));
                    for (label, format) in [
                        ("Markdown (.md)", "md"),
                        ("JSON (.json)", "json"),
                        ("Texto (.txt)", "txt"),
                    ] {
                        if ui.button(i18n::t(label)).clicked() {
                            self.export_mods(ui.ctx(), format);
                        }
                    }
                });
                if busy {
                    ui.spinner();
                }
                ui.add_space(2.0);
                let next = match self.lang {
                    i18n::Lang::En => i18n::Lang::Pt,
                    i18n::Lang::Pt => i18n::Lang::En,
                };
                let lang_button = ui::button(ui, self.lang.label(), ui::Kind::Default, true, f32::NAN);
                if lang_button.on_hover_text("Idioma / Language").clicked() {
                    self.lang = next;
                    i18n::set_lang(next);
                    let _ = remember_lang(next);
                }
            });
        });
        let bottom = ui.cursor().top() - 1.0;
        ui.painter().rect_filled(
            egui::Rect::from_min_size(
                egui::Pos2::new(left, bottom),
                Vec2::new(width, 1.0),
            ),
            0,
            theme::HAIRLINE,
        );
        ui.add_space(10.0);

        if let Some((error, message)) = &self.message {
            let color = if *error { theme::DANGER } else { theme::SUCCESS };
            if ui::dismissible_notice(ui, message, color) {
                self.message = None;
            }
            ui.add_space(6.0);
        }
        self.update_banner(ui);
        let visible_warnings: Vec<_> = self.installed_warnings.iter()
            .filter(|warning| !self.dismissed_warnings.contains(*warning))
            .collect();
        if !visible_warnings.is_empty() {
            ui::section(ui, &tr!("CONFLITOS NA BIBLIOTECA ({})", visible_warnings.len()));
            egui::ScrollArea::vertical()
                .id_salt("installed-warnings")
                .max_height(110.0)
                .show(ui, |ui| {
                    for warning in visible_warnings {
                        if ui::dismissible_notice(ui, warning, theme::WARNING) {
                            self.dismissed_warnings.insert(warning.clone());
                        }
                    }
                });
            ui.add_space(6.0);
        }
    }

    /// Aviso de nova versão do Vice Mods: "Há uma nova versão (vX.Y.Z)" com
    /// resumo das notas e botões "Depois" / "Ver releases".
    fn update_banner(&mut self, ui: &mut egui::Ui) {
        let Some(info) = &self.update_info else { return };
        if !info.update_available {
            return;
        }
        if self.update_later.as_deref() == Some(info.latest_version.as_str()) {
            return;
        }
        let mut later = ui::dismissible_notice(
            ui,
            &tr!(
                "Nova versão do VIse Manager disponível: v{} (atual v{}). {}",
                info.latest_version,
                info.current_version,
                updates::release_summary(info)
            ),
            theme::ACCENT,
        );
        let mut open = false;
        ui.horizontal(|ui| {
            if ui::button(ui, "DEPOIS", ui::Kind::Default, true, f32::NAN).clicked() {
                later = true;
            }
            if ui::button(ui, "VER RELEASES", ui::Kind::Primary, true, f32::NAN).clicked() {
                open = true;
            }
        });
        if later {
            self.update_later = Some(info.latest_version.clone());
        }
        if open {
            let _ = updates::open(&info.release_url);
        }
        ui.add_space(6.0);
    }

    fn library_view(&mut self, ui: &mut egui::Ui, busy: bool) {
        let width = (ui.available_width() - theme::GUTTER).max(0.0);
        let sidebar = (width * 0.38).min(theme::DETAIL_W);
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = theme::GUTTER;
            ui.allocate_ui_with_layout(
                Vec2::new(sidebar, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| card(ui, |ui| {
                    self.inventory(ui, busy);
                }),
            );
            ui.allocate_ui_with_layout(
                Vec2::new(width - sidebar, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| card(ui, |ui| {
                    self.details(ui, busy);
                }),
            );
        });
    }

    fn catalog_entry<'a>(
        catalog: &'a remote_catalog::Catalog,
        runner: Option<&Runner>,
        ui: &egui::Ui,
        row: &library::Row,
    ) -> Option<&'a remote_catalog::Entry> {
        let key = egui::Id::unique((
            "local_catalog_id", runner.map(|r| &r.engine),
            &row.id, &row.title, &row.files,
        ));
        let catalog_id = ui.data_mut(|data| {
            if let Some(id) = data.get_temp::<Option<String>>(key) {
                return id;
            }
            let id = runner.zip(row.id.as_deref())
                .and_then(|(runner, id)| library::mod_catalog_id(runner, id).ok().flatten())
                .or_else(|| package::catalog_by_content(&row.title, &[], &row.files).map(|(entry, _)| entry.id));
            data.insert_temp(key, id.clone());
            id
        });
        catalog.find(catalog_id.as_deref(), &row.title)
    }

    fn inventory(&mut self, ui: &mut egui::Ui, busy: bool) {
        ui::section(ui, "BIBLIOTECA");
        ui.add_space(2.0);
        ui::search(ui, &mut self.query);
        ui.add_space(2.0);
        ui::divider(ui);
        let query = self.query.trim().to_lowercase();
        let mut shown = 0;
        let mut action = None;
        ui::scroll("library").show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (index, row) in self.rows.iter().enumerate() {
                let title = Self::catalog_entry(&self.remote_catalog, self.runner.as_ref(), ui, row).map_or(row.title.as_str(), |entry| entry.title());
                if !title.to_lowercase().contains(&query)
                    && !row.title.to_lowercase().contains(&query)
                    && !row
                        .files
                        .iter()
                        .any(|p| p.to_string_lossy().to_lowercase().contains(&query))
                {
                    continue;
                }
                shown += 1;
                let (status, color) =
                    if row.status == Status::Enabled && self.diagnostics.for_files(&row.files).next().is_some() {
                        (tr!("Falha no log"), theme::WARNING)
                    } else {
                        (row.status.label(), status_color(row.status))
                    };
                let origin = i18n::t(row.origin);
                let meta = format!("{} · {}", origin.to_uppercase(), status.to_uppercase());
                let meta = if row.origin == "Gerenciado" {
                    status.to_uppercase()
                } else {
                    meta
                };
                ui.push_id(index, |ui| {
                    ui.horizontal(|ui| {
                        let managed = row.id.is_some();
                        let actions_width = 138.0;
                        let text_width = if managed {
                            (ui.available_width() - actions_width - ui.spacing().item_spacing.x).max(48.0)
                        } else {
                            ui.available_width()
                        };
                        ui.allocate_ui_with_layout(
                            Vec2::new(text_width, 50.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                if ui::library_row(ui, ui.scope_id().with("row"), title, &meta, color, self.selected == Some(index)).clicked() {
                                    if self.selected != Some(index) {
                                        self.confirm = None;
                                        self.delete_plan = None;
                                    }
                                    self.selected = Some(index);
                                }
                            },
                        );
                        if let Some(id) = &row.id {
                            let enable = row.status != Status::Enabled;
                            let pending = self.confirm.as_ref().filter(|confirm| &confirm.id == id);
                            let deleting = pending.is_some_and(|confirm| confirm.label == "Excluir definitivamente");
                            let enabled = !busy && !self.game_open;
                            ui.allocate_ui_with_layout(Vec2::new(actions_width, 50.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let toggle = if pending.is_some() && !deleting { tr!("Confirmar") }
                                    else if enable { tr!("Ativar") } else { tr!("Desativar") };
                                if ui.add_enabled(enabled, egui::Button::new(toggle).min_size(Vec2::new(70.0, 26.0))).clicked() {
                                    action = Some((index, id.clone(), Some(enable)));
                                }
                                let label = if deleting { tr!("Confirmar") } else { tr!("Excluir") };
                                let delete = ui.add_enabled(enabled && row.reversible, egui::Button::new(label).min_size(Vec2::new(52.0, 26.0)));
                                if delete.clicked() {
                                    action = Some((index, id.clone(), None));
                                }
                                if !row.reversible {
                                    delete.on_disabled_hover_text(tr!("Disponível depois de desativar o mod."));
                                }
                            });
                        }
                    });
                });
            }
            if shown == 0 {
                ui.add_space(18.0);
                let text = if self.rows.is_empty() {
                    "Nenhum mod detectado."
                } else {
                    "Nenhum resultado."
                };
                ui::hint(ui, text);
            }
        });
        if let Some((index, id, enable)) = action {
            self.selected = Some(index);
            if let Some(enable) = enable {
                self.delete_plan = None;
                self.confirm_or_run(ui.ctx(), &id, enable);
            } else {
                self.confirm_or_delete(ui.ctx(), &id);
            }
        }
    }

    fn details(&mut self, ui: &mut egui::Ui, busy: bool) {
        let Some(row) = self
            .selected
            .and_then(|index| self.rows.get(index))
            .cloned()
        else {
            if self.runner.is_some() {
                ui::empty_state(
                    ui,
                    "BIBLIOTECA",
                    "Selecione um mod na lista para ver arquivos, dependências e ações.",
                );
            } else {
                ui::empty_state(
                    ui,
                    "SELECIONE A INSTALAÇÃO",
                    "Selecione o executável do launcher em TROCAR INSTALAÇÃO.",
                );
            }
            return;
        };
        let enabled = !busy;
        if row.id.is_none() && row.can_register {
            if enabled && ui::big_button(ui, "GERENCIAR MOD", ui::Kind::Primary).clicked()
            {
                let runner = self.runner.clone().unwrap();
                let title = row.title.clone();
                let files = row.files.clone();
                self.do_work(ui.ctx(), move || {
                    library::register_detected(&runner, &title, &files)?;
                    Ok(Finished::Updated(
                        "O mod agora pode ser ativado ou desativado aqui.",
                    ))
                });
            }
            ui::hint(
                ui,
                "Registra os arquivos próprios dele para permitir ativar e desativar pelo gerenciador.",
            );
        } else if row.id.is_none() {
            ui::badge(ui, "SOMENTE LEITURA", theme::MUTED);
            ui::hint(
                ui,
                "Este mod foi instalado fora do gerenciador. Os arquivos são listados, mas não são alterados.",
            );
        }


        let pending = row
            .id
            .as_ref()
            .and_then(|id| self.confirm.as_ref().filter(|c| &c.id == id).map(|c| c.label));
        ui.horizontal(|ui| {
            let label = if row.id.is_some() {
                "GERENCIADO PELO VISE MANAGER"
            } else if row.can_register {
                "INSTALADO FORA · PODE REGISTRAR"
            } else {
                "INSTALADO FORA DO GERENCIADOR"
            };
            let color = if row.id.is_some() {
                theme::SUCCESS
            } else if row.can_register {
                theme::WARNING
            } else {
                theme::MUTED
            };
            ui::badge(ui, label, color);
        });
        ui.add_space(4.0);
        let title = ui.painter().layout(
            Self::catalog_entry(&self.remote_catalog, self.runner.as_ref(), ui, &row)
                .map_or(row.title.as_str(), |entry| entry.title())
                .to_owned(),
            theme::display(30.0),
            theme::TEXT,
            ui.available_width(),
        );
        selectable_galley(ui, title, theme::TEXT);
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui::status_chip(ui, &row.status.label(), status_color(row.status));
            ui::hint(ui, format!("· {}", i18n::t(row.origin)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui::hint(ui, tr!("{} ARQUIVO(S)", row.files.len()));
            });
        });
        ui.add_space(6.0);
        ui::divider(ui);

        ui::scroll("details").show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 9.0;
            if let Some(entry) = Self::catalog_entry(&self.remote_catalog, self.runner.as_ref(), ui, &row) {
                ui.push_id("remote_catalog", |ui| {
                    if !entry.description.trim().is_empty() {
                        ui::section(ui, "SOBRE O MOD");
                        ui.add(egui::Label::new(&entry.description).wrap().selectable(true));
                    }
                    for (heading, lines) in [
                        ("RECURSOS DO MOD", &entry.features),
                        ("CONTROLES DO MOD", &entry.controls),
                        ("INSTALAÇÃO DO MOD", &entry.installation),
                        ("REQUISITOS DO AUTOR", &entry.requirements),
                        ("COMPATIBILIDADE DO MOD", &entry.compatibility),
                        ("CONFIGURAÇÃO DO MOD", &entry.configuration),
                        ("CRÉDITOS DO MOD", &entry.credits),
                        ("NOTAS DO MOD", &entry.notes),
                    ] {
                        if !lines.is_empty() {
                            ui.collapsing(i18n::t(heading), |ui| {
                                for line in lines {
                                    ui.add(egui::Label::new(line).wrap().selectable(true));
                                }
                            });
                        }
                    }
                    ui::divider(ui);
                });
            }
            // Avisos do último log: só aparecem quando o mod está ativo.
            if row.status == Status::Enabled {
                for problem in self.diagnostics.for_files(&row.files) {
                    let warning = tr!("Último log: {}", problem);
                    if !self.dismissed_warnings.contains(&warning)
                        && ui::dismissible_notice(ui, &warning, theme::WARNING)
                    {
                        self.dismissed_warnings.insert(warning);
                    }
                }
            }

            // Dependências sugeridas pelo que está instalado.
            if let Some(runner) = &self.runner {
                let needed = dependencies::needed(row.files.iter().map(PathBuf::as_path), runner);
                if !needed.is_empty() {
                    ui::section(ui, "DEPENDÊNCIAS");
                    for release in needed {
                        if ui::button(
                            ui,
                            &tr!("BAIXAR {}", dependencies::displayed_label(&self.official_releases, release).to_uppercase()),
                            ui::Kind::Default,
                            enabled,
                            f32::NAN,
                        )
                        .clicked()
                        {
                            self.fetch_dependency(ui.ctx(), release);
                        }
                    }
                }
            }

            // Documentação guardada pela importação.
            if let (Some(runner), Some(id)) = (&self.runner, &row.id)
                && let Ok(Some(path)) = library::documentation_folder(runner, id)
            {
                let path = display_path(&path);
                ui::section(ui, "DOCUMENTAÇÃO");
                if ui::button(
                    ui,
                    "COPIAR CAMINHO DA DOCUMENTAÇÃO",
                    ui::Kind::Default,
                    enabled,
                    f32::NAN,
                )
                .on_hover_text(&path)
                .clicked()
                {
                    ui.ctx().copy_text(path);
                }
            }

            // Consequência da última ação armada.
            if row.id.is_some() {
                if row.status == Status::Partial {
                    ui::hint(
                        ui,
                        "Incompleto: ative ou desative para alinhar os arquivos antes de excluir.",
                    );
                } else if row.status == Status::Enabled {
                    ui::hint(ui, "Desative antes de excluir.");
                } else if pending == Some("Excluir definitivamente") {
                    if ui::dismissible_notice(
                        ui,
                        "Clique de novo para excluir: o manifesto, os arquivos guardados e a documentação do mod serão removidos. O jogo não é alterado.",
                        theme::WARNING,
                    ) {
                        self.confirm = None;
                        self.delete_plan = None;
                        return;
                    }
                    if let Some(plan) = self.delete_plan.clone() {
                        ui::section(ui, &tr!("EXCLUSÃO · REGISTRO {}", plan.store));
                        ui::path(ui, tr!("MANIFESTO  {}", plan.manifest), theme::MUTED);
                        if !plan.stored.is_empty() {
                            ui::section(ui, &tr!("ARQUIVOS GUARDADOS EM DISABLED/ ({})", plan.stored.len()));
                            for f in &plan.stored {
                                ui::path(ui, f.clone(), theme::TEXT);
                            }
                        }
                        if !plan.docs.is_empty() {
                            ui::section(ui, &tr!("DOCUMENTAÇÃO E LICENÇAS ({})", plan.docs.len()));
                            for f in &plan.docs {
                                ui::path(ui, f.clone(), theme::TEXT);
                            }
                        }
                        if !plan.live.is_empty() {
                            if ui::dismissible_notice(ui, "Arquivos ainda na instalação não serão apagados:", theme::WARNING) {
                                self.confirm = None;
                                self.delete_plan = None;
                                return;
                            }
                            for f in &plan.live {
                                ui::path(ui, f.clone(), theme::TEXT);
                            }
                        }
                        if let Some(reason) = &plan.reason
                            && ui::dismissible_notice(ui, reason, theme::WARNING)
                        {
                            self.confirm = None;
                            self.delete_plan = None;
                            return;
                        }
                        if !plan.tree.is_empty() {
                            ui::section(ui, "ÁRVORE DO QUE SERÁ APAGADO");
                            egui::ScrollArea::vertical()
                                .id_salt("delete-tree")
                                .max_height(150.0)
                                .show(ui, |ui| {
                                    for (dir, names) in &plan.tree {
                                        ui::path(ui, format!("{dir}/"), theme::TEXT);
                                        for n in names {
                                            ui::path(ui, format!("  {n}"), theme::MUTED);
                                        }
                                    }
                                });
                        }
                        ui.horizontal(|ui| {
                            if ui::button(
                                ui,
                                "COPIAR ÁRVORE",
                                ui::Kind::Default,
                                enabled,
                                f32::NAN,
                            )
                            .clicked()
                                && let Ok(text) = serde_json::to_string_pretty(&plan)
                            {
                                ui.ctx().copy_text(text);
                            }
                            if ui::button(
                                ui,
                                "SALVAR .JSON",
                                ui::Kind::Default,
                                enabled,
                                f32::NAN,
                            )
                            .clicked()
                            {
                                self.export_deletion_plan(&plan);
                            }
                        });
                    }
                }
            }

            // Arquivos do mod, o conteúdo que de fato está na instalação. A lista é
            // limitada para o rodapé com os números não ser empurrado para fora da tela.
            ui.add_space(4.0);
            ui::divider(ui);
            ui::section(ui, "CONTEÚDO NA INSTALAÇÃO");
            for (index, path) in row.files.iter().enumerate() {
                if row.files.len() > 8 && index == 8 {
                    ui::hint(ui, tr!("... e mais {} arquivos", row.files.len() - 8));
                    break;
                }
                ui::path(ui, display_path(path), theme::TEXT);
            }
        });
    }

    fn game_actions(&mut self, ui: &mut egui::Ui, busy: bool) {
        let program = self.runner.as_ref().and_then(Runner::launcher_program);
        let label = if self.game_open { "JOGO ABERTO" } else { "INICIAR JOGO" };
        let enabled = program.is_some() && !busy && !self.game_open;
        let mut button = ui::button(ui, label, ui::Kind::Primary, enabled, f32::NAN);
        if let Some(program) = &program {
            button = button.on_hover_text(display_path(program));
        } else {
            button = button.on_disabled_hover_text(tr!("Selecione o executável do launcher em TROCAR INSTALAÇÃO."));
        }
        if button.clicked()
            && let Some(runner) = &self.runner
            && let Some(program) = program
        {
            match library::launch_game(runner) {
                Ok(()) => {
                    let name = program.file_name().unwrap_or_default().to_string_lossy();
                    self.message = Some((false, tr!("Iniciado: {}", name)));
                    self.game_open_at = None;
                }
                Err(err) => self.message = Some((true, format!("{err:#}"))),
            }
        }
    }

    fn logs_view(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui::section(ui, "LOGS DA INSTALAÇÃO");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui::hint(ui, tr!("{} ARQUIVOS", self.log_book.files.len()));
            });
        });
        ui::divider(ui);
        let Some(runner) = self.runner.clone() else {
            return;
        };
        if self.log_book.files.is_empty() {
            ui::empty_state(
                ui,
                "SEM LOGS",
                "Rode o jogo uma vez com o mod ativo e use ATUALIZAR.",
            );
            return;
        }
        let clues = self.log_book.total_clues();
        ui.horizontal(|ui| {
            if ui::button(ui, "ATUALIZAR LOGS", ui::Kind::Default, true, f32::NAN).clicked() {
                self.log_book = logs::LogBook::read(&runner);
                self.log_pick = None;
            }
            if clues > 0 {
                ui::badge(ui, &tr!("{} LINHAS DE ERRO", clues), theme::WARNING);
            } else {
                ui::badge(ui, "NENHUM ERRO EVIDENTE", theme::SUCCESS);
            }
        });
        ui.add_space(4.0);
        let width = ui.available_width();
        let list_width = theme::SIDEBAR_W.min(width * 0.30);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = theme::GUTTER;
            ui.allocate_ui_with_layout(
                Vec2::new(list_width, ui.available_height()),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    card(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("logs-list")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                for (i, file) in self.log_book.files.iter().enumerate() {
                                    let n = self.log_book.clues.get(&file.path).map_or(0, Vec::len);
                                    let color = if n > 0 { theme::WARNING } else { theme::MUTED };
                                    let meta = if n > 0 {
                                        tr!("{} ERRO(S) · {}", n, human_size(file.size))
                                    } else {
                                        human_size(file.size)
                                    };
                                    if ui::library_row(
                                        ui,
                                        egui::Id::unique(("log", i)),
                                        &file.label,
                                        &meta,
                                        color,
                                        self.log_pick == Some(i),
                                    )
                                    .clicked()
                                    {
                                        self.log_pick = Some(i);
                                    }
                                }
                            });
                    });
                },
            );
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), ui.available_height()),
                egui::Layout::top_down(egui::Align::Min),
                |ui| card(ui, |ui| self.log_content(ui)),
            );
        });
    }

    fn log_content(&mut self, ui: &mut egui::Ui) {
        let Some(pick) = self.log_pick.filter(|i| *i < self.log_book.files.len()) else {
            ui::empty_state(
                ui,
                "LEITURA DE LOGS",
                "Escolha um arquivo à esquerda. A falha costuma citar o .asi, o .dll ou o script.",
            );
            return;
        };
        let file = &self.log_book.files[pick];
        ui.horizontal(|ui| {
            ui::section(ui, "ARQUIVO");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::button(ui, "COPIAR LOG", ui::Kind::Default, true, f32::NAN).clicked() {
                    ui.ctx().copy_text(file.text.clone());
                }
                if ui::button(ui, "COPIAR CAMINHO", ui::Kind::Default, true, f32::NAN).clicked() {
                    ui.ctx().copy_text(display_path(&file.path));
                }
            });
        });
        ui::path(ui, display_path(&file.path), theme::MUTED);
        if file.clipped {
            ui::notice(
                ui,
                "Arquivo grande: o início e o fim são mostrados; o meio foi omitido.",
                theme::WARNING,
            );
        }
        let clues: Vec<String> = self
            .log_book
            .clues
            .get(&file.path)
            .cloned()
            .unwrap_or_default();
        ui::divider(ui);
        if clues.is_empty() {
            ui::hint(ui, "Nenhuma linha de erro evidente neste arquivo.");
        } else {
            ui::section(ui, &tr!("PISTAS DE ERRO ({})", clues.len()));
            egui::ScrollArea::vertical()
                .id_salt("log-clues")
                .max_height(110.0)
                .show(ui, |ui| {
                    for clue in &clues {
                        ui::path(ui, ui::strip_ansi(clue), theme::WARNING);
                    }
                });
            ui::divider(ui);
        }
        egui::ScrollArea::both()
            .id_salt("log-text")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui::path(ui, ui::strip_ansi(&file.text), theme::TEXT);
            });
    }

    fn toggle(&mut self, context: &egui::Context, id: String, enable: bool) {
        let runner = self.runner.clone().unwrap();
        self.do_work(context, move || {
            library::toggle(&runner, &id, enable)?;
            Ok(Finished::Updated(if enable {
                "Mod ativado."
            } else {
                "Mod desativado. Os arquivos foram guardados."
            }))
        });
    }

    /// Primeiro clique arma a confirmação; o segundo executa a ação.
    fn confirm_or_run(&mut self, context: &egui::Context, id: &str, enable: bool) {
        let armed = self
            .confirm
            .as_ref()
            .is_some_and(|c| c.id == id && c.enable == enable && c.label != "Excluir definitivamente");
        if !armed {
            self.confirm = Some(Confirm::toggle(id, enable));
            return;
        }
        self.confirm = None;
        self.toggle(context, id.to_owned(), enable);
    }

    fn confirm_or_delete(&mut self, context: &egui::Context, id: &str) {
        let armed = self
            .confirm
            .as_ref()
            .is_some_and(|c| c.id == id && c.label == "Excluir definitivamente");
        if !armed {
            self.confirm = Some(Confirm::delete(id));
            self.delete_plan = self
                .runner
                .as_ref()
                .and_then(|runner| library::deletion_plan(runner, id).ok());
            return;
        }
        self.confirm = None;
        self.delete_plan = None;
        self.delete_mod(context, id.to_owned());
    }

    /// Exporta a lista de mods (Markdown/JSON/texto) para um arquivo escolhido
    /// pelo usuário. O conteúdo vem de `library::export_content`.
    fn export_mods(&mut self, context: &egui::Context, format: &str) {
        let Some(runner) = self.runner.clone() else {
            return;
        };
        let format = format.to_owned();
        let (title, ext, filter) = match format.as_str() {
            "json" => ("Salvar lista de mods (.json)", "json", "JSON"),
            "md" => ("Salvar lista de mods (.md)", "md", "Markdown"),
            _ => ("Salvar lista de mods (.txt)", "txt", "Texto"),
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title(i18n::t(title))
            .set_file_name("mods-export")
            .add_filter(filter, &[ext])
            .save_file()
        else {
            return;
        };
        let path = if path.extension().is_some() {
            path
        } else {
            path.with_extension(ext)
        };
        self.do_work(context, move || {
            let text = library::export_content(&runner, &format)?;
            fs::write(&path, text).with_context(|| format!("Não foi possível salvar {}", path.display()))?;
            Ok(Finished::Message(format!("Lista de mods salva em {}", display_path(&path))))
        });
    }

    /// Aba BACKUPS: snapshots da instalação (Mods + Configs ou pasta da engine),
    /// com diferenças, criação, restauração (com retrato prévio) e abrir a pasta.
    fn backups_view(&mut self, ui: &mut egui::Ui, busy: bool) {
        ui.horizontal(|ui| {
            ui::section(ui, "SNAPSHOTS DA INSTALAÇÃO");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::button(ui, "PASTA DOS SNAPSHOTS", ui::Kind::Default, true, f32::NAN).clicked()
                    && let Some(runner) = &self.runner
                {
                    let dir = runner.engine.join(".vice-mods-snapshots");
                    if let Err(err) = std::fs::create_dir_all(&dir)
                        .map_err(anyhow::Error::from)
                        .and_then(|()| opener::open_folder(&dir))
                    {
                        self.message = Some((true, format!("{}: {err:#}", display_path(&dir))));
                    }
                }
                ui.add_space(6.0);
                if ui::button(ui, "ATUALIZAR", ui::Kind::Default, true, f32::NAN).clicked() {
                    self.refresh();
                }
            });
        });
        ui::divider(ui);
        let Some(runner) = self.runner.clone() else {
            return;
        };
        if self.snapshots.is_empty() {
            ui::empty_state(
                ui,
                "SEM BACKUPS",
                "Crie um snapshot antes de mexer nos mods: dá para voltar tudo com um clique.",
            );
        } else {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let picked = self.snapshot_pick.clone();
                let mut pick = None;
                for snap in &self.snapshots {
                    let (y, mo, d, h, mi) = snapshot::local_time(snap.at);
                    let when = format!("{d:02}/{mo:02}/{y} {h:02}:{mi:02}");
                    let kind = i18n::t(snap.kind.label());
                    let head = format!("{when} — {kind}");
                    let sub = tr!(
                        "{} arquivos · {} · {}",
                        snap.files,
                        human_size(snap.bytes),
                        if snap.items.is_empty() { tr!("vazio") } else { snap.items.join(", ") }
                    );
                    let active = picked.as_deref() == Some(snap.id.as_str());
                    let response = ui::library_row(
                        ui,
                        egui::Id::unique(("snapshot", snap.id.as_str())),
                        &head,
                        &sub,
                        if active { theme::ACCENT } else { theme::MUTED },
                        active,
                    );
                    if response.clicked() {
                        pick = Some(snap.id.clone());
                    }
                }
                if let Some(id) = pick {
                    if self.snapshot_pick.as_deref() == Some(id.as_str()) {
                        self.snapshot_pick = None;
                        self.snapshot_diff = None;
                    } else {
                        self.snapshot_pick = Some(id.clone());
                        self.snapshot_diff = Some(snapshot::diff(&runner, &id));
                    }
                    self.snapshot_armed = None;
                }
            });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui::button(ui, "CRIAR SNAPSHOT", ui::Kind::Primary, !busy, f32::NAN).clicked() {
                self.snapshot_chooser = true;
            }
        });
        if self.snapshot_chooser {
            self.snapshot_chooser_view(ui, busy);
        }
        ui.add_space(4.0);
        ui::hint(ui, "O snapshot guarda .vice-mods, pastas de mods e configs do loader; o completo copia a pasta da engine sem logs, cache e backups.");
        if let Some((path, text)) = &self.snapshot_rollback {
            ui.add_space(6.0);
            ui::notice(
                ui,
                &tr!(
                    "Última restauração: estado anterior guardado em {}",
                    display_path(path)
                ),
                theme::SUCCESS,
            );
            for line in text.lines() {
                ui::hint(ui, line);
            }
        }
        ui.add_space(6.0);
        ui::divider(ui);
        let Some(pick) = self.snapshot_pick.clone() else {
            ui.add_space(6.0);
            ui::hint(ui, "Escolha um snapshot para ver o que mudou desde ele.");
            return;
        };
        ui::section(ui, "ESCOLHIDO");
        ui.horizontal(|ui| {
            if ui::button(ui, "RESTAURAR", ui::Kind::Primary, !busy, f32::NAN).clicked() {
                if self.snapshot_armed.as_deref() == Some(pick.as_str()) {
                    self.snapshot_armed = None;
                    self.restore_snapshot(ui.ctx(), pick.clone());
                } else {
                    self.snapshot_armed = Some(pick.clone());
                }
            }
            if ui::button(ui, "COMPARAR", ui::Kind::Default, !busy, f32::NAN).clicked() {
                self.snapshot_diff = Some(snapshot::diff(&runner, &pick));
            }
            if !busy && ui::button(ui, "EXCLUIR SNAPSHOT", ui::Kind::Danger, true, f32::NAN).clicked() {
                self.snapshot_armed = None;
                self.snapshot_delete = Some(pick.clone());
            }
        });
        if self.snapshot_delete.as_deref() == Some(pick.as_str()) {
            let modal = egui::Modal::new(egui::Id::unique("snapshot-delete")).show(ui.ctx(), |ui| {
                ui::section(ui, "EXCLUIR SNAPSHOT");
                ui::hint(ui, &tr!("Excluir permanentemente o snapshot {}?", pick));
                ui.horizontal(|ui| {
                    let confirmed = ui::button(ui, "EXCLUIR", ui::Kind::Danger, !busy, f32::NAN).clicked();
                    let cancelled = ui::button(ui, "Cancelar", ui::Kind::Default, true, f32::NAN).clicked();
                    (confirmed && !busy, cancelled)
                }).inner
            });
            let (confirmed, cancelled) = modal.inner;
            if confirmed {
                self.snapshot_delete = None;
                self.do_work(ui.ctx(), move || {
                    snapshot::delete(&runner, &pick)?;
                    Ok(Finished::Message(tr!("Snapshot excluído: {}", pick)))
                });
                return;
            }
            if cancelled || modal.should_close() {
                self.snapshot_delete = None;
            }
        }
        if self.snapshot_armed.as_deref() == Some(pick.as_str()) {
            ui::notice(
                ui,
                "Clique em RESTAURAR de novo para confirmar. O estado atual será guardado em rollback-* antes de sobrescrever.",
                theme::WARNING,
            );
        }
        match &self.snapshot_diff {
            Some(Ok(diff)) if diff.equal => {
                ui.add_space(6.0);
                ui::badge(ui, "IGUAL AO SNAPSHOT", theme::SUCCESS);
            }
            Some(Ok(diff)) => {
                ui.add_space(6.0);
                ui::section(ui, &tr!("MUDANÇAS ({})", diff.changes.len()));
                ui::scroll("snapshot-diff").max_height(220.0).show(ui, |ui| {
                    for change in &diff.changes {
                        ui::hint(ui, change.describe());
                    }
                });
            }
            Some(Err(err)) => {
                ui::notice(ui, &format!("{err:#}"), theme::DANGER);
            }
            None => {}
        }
    }

    /// Painel interno com os dois tipos de snapshot, a explicação do que cada
    /// um guarda e o botão Cancelar.
    fn snapshot_chooser_view(&mut self, ui: &mut egui::Ui, busy: bool) {
        let mut chosen: Option<snapshot::Kind> = None;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("snapshot-chooser"))
            .show(ui.ctx(), |ui| {
                ui::section(ui, "CRIAR SNAPSHOT");
                ui::hint(ui, "O que guardar neste snapshot?");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui::button(ui, "Mods + Configs", ui::Kind::Primary, !busy, f32::NAN).clicked() {
                        chosen = Some(snapshot::Kind::Mods);
                    }
                    if ui::button(ui, "Pasta completa", ui::Kind::Default, !busy, f32::NAN).clicked() {
                        chosen = Some(snapshot::Kind::Full);
                    }
                    if ui::button(ui, "Cancelar", ui::Kind::Default, true, f32::NAN).clicked() {
                        cancel = true;
                    }
                });
                ui.add_space(4.0);
                ui::hint(ui, "Mods + Configs: guarda .vice-mods, pastas de mods e configs do loader.");
                ui::hint(ui, "Pasta completa: copia a pasta da engine sem logs, cache e backups.");
            });
        if let Some(kind) = chosen {
            self.snapshot_chooser = false;
            self.make_snapshot(ui.ctx(), kind);
        } else if cancel || modal.should_close() {
            self.snapshot_chooser = false;
        }
    }

    fn make_snapshot(&mut self, context: &egui::Context, kind: snapshot::Kind) {
        let Some(runner) = self.runner.clone() else {
            return;
        };
        self.do_work(context, move || {
            let snap = snapshot::snapshot(&runner, kind, None)?;
            Ok(Finished::Message(format!(
                "Snapshot criado: {} arquivos ({})",
                snap.files,
                human_size(snap.bytes)
            )))
        });
    }

    fn restore_snapshot(&mut self, context: &egui::Context, id: String) {
        let Some(runner) = self.runner.clone() else {
            return;
        };
        self.do_work(context, move || {
            let dir = snapshot::restore(&runner, &id)?;
            Ok(Finished::Message(format!(
                "Snapshot restaurado. Estado anterior em {}",
                display_path(&dir)
            )))
        });
    }

    /// Pergunta onde guardar o JSON com a árvore exata do que uma exclusão remove.
    fn export_deletion_plan(&mut self, plan: &library::DeletionPlan) {
        let Some(path) = rfd::FileDialog::new()
            .set_title(tr!("Salvar árvore da exclusão (.json)"))
            .set_file_name(format!("exclusao-{}.json", plan.id))
            .add_filter("JSON", &["json"])
            .save_file()
        else {
            return;
        };
        match serde_json::to_string_pretty(plan)
            .ok()
            .and_then(|text| std::fs::write(&path, text).ok().map(|_| ()))
        {
            Some(()) => {
                self.message = Some((false, tr!("Árvore da exclusão salva em {}", display_path(&path))))
            }
            None => self.message = Some((true, tr!("Não foi possível salvar {}", display_path(&path)))),
        }
    }

    fn delete_mod(&mut self, context: &egui::Context, id: String) {
        let runner = self.runner.clone().unwrap();
        self.selected = None;
        self.do_work(context, move || {
            library::delete(&runner, &id)?;
            Ok(Finished::Updated(
                "Mod excluído do gerenciador: registro, arquivos guardados e documentação removidos. Nenhum arquivo do jogo foi tocado.",
            ))
        });
    }

    /// Revisão da importação: o único momento em que o usuário confirma destinos,
    /// dependências e conflitos antes de qualquer arquivo ser copiado.
    fn import_dialog(&mut self, ctx: &egui::Context) {
        // Na primeira abertura, o combo "arquivos sem pasta definida" já começa com o
        // destino sugerido pelo texto de instalação (README do pacote).
        if let Some(preview) = &mut self.preview
            && !preview.notes_applied
        {
            preview.notes_applied = true;
            let suggested = preview.suggested_destination();
            let vise = self.runner.as_ref().is_some_and(Runner::vise);
            if let Some(destination) = suggested
                && destination != preview.destination
            {
                preview.destination = destination;
                preview.recompute(self.runner.as_ref(), vise);
            }
        }
        let Some(preview) = &mut self.preview else {
            return;
        };
        preview.set_loader_mode();
        let mut cancel = false;
        let mut accept = false;
        let mut dependency = None;
        let vise = self.runner.as_ref().is_some_and(Runner::vise);
        egui::Window::new(tr!("REVISAR IMPORTAÇÃO"))
            .title_bar(false)
            .collapsible(false)
            .resizable(true)
            .default_width(620.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                egui::Frame::window(&ctx.style_of(egui::Theme::Dark))
                    .fill(theme::PANEL)
                    .stroke(Stroke::new(1.0, theme::HAIRLINE))
                    .corner_radius(CornerRadius::same(theme::RADIUS))
                    .inner_margin(18),
            )
            .show(ctx, |ui| {
                // Título próprio: o padrão da janela do egui vem em caixa de texto comum,
                // e o resto da interface usa a fonte condensada em caixa alta.
                let title = ui.painter().layout_no_wrap(
                    tr!("REVISAR IMPORTAÇÃO"),
                    theme::label(17.0),
                    theme::TEXT,
                );
                selectable_galley(ui, title, theme::TEXT);
                ui.add_space(10.0);
                ui::divider(ui);
                let available_height = (ctx.content_rect().height() - 150.0).max(120.0);
                egui::ScrollArea::vertical()
                    .id_salt("import_dialog_content")
                    .max_height(available_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                ui::section(ui, "NOME DO MOD");
                ui.add(
                    egui::TextEdit::singleline(&mut preview.name)
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(4.0);
                if let Some((_, cached)) = &preview.dependency {
                    ui::badge(
                        ui,
                        &tr!("{} · SHA-256 CONFERIDO", preview.name.to_uppercase()),
                        theme::SUCCESS,
                    );
                    ui::path(ui, tr!("ZIP guardado em {}", display_path(cached)), theme::MUTED);
                    if preview.merged_hook.is_some() {
                        ui::notice(ui, "Experimental: combina o VISE com a DLL do ViceHook na raiz. O ViceMenu do ViceHook avulso fica fora do pacote. Desative o ViceHook avulso antes de instalar.", theme::WARNING);
                    }
                    if preview.exclusive_loader {
                        ui::notice(ui, "Esta instalação substituirá os carregadores gerenciados, incluindo a mesclagem. Uma cópia de segurança será criada.", theme::WARNING);
                    }
                } else {
                    ui::section(ui, "LOCAL DO MOD (ARQUIVOS SEM PASTA DEFINIDA)");
                    ui::hint(ui, &tr!("O carregador do mod (logo abaixo) define a pasta padrão (VISE: plugins/; ViceHook: mods/). Este combo força uma pasta única para os arquivos sem pasta."));
                    let before = preview.destination;
                    egui::ComboBox::from_id_salt("destination")
                        .selected_text(i18n::t(preview.destination.label()))
                        .show_ui(ui, |ui| {
                            for choice in Destination::ALL {
                                ui.selectable_value(
                                    &mut preview.destination,
                                    choice,
                                    i18n::t(choice.label()),
                                );
                            }
                        });
                    if before != preview.destination {
                        preview.recompute(self.runner.as_ref(), vise);
                    }
                    // Família do carregador: o usuário pode trocar (VISE ou ViceHook)
                    // e o destino dos arquivos sem pasta segue a escolha.
                    if preview.dependency.is_none()
                        && preview
                            .plan
                            .as_ref()
                            .is_ok_and(|p| p.iter().any(|f| !package::is_document(&f.to)))
                    {
                        ui::section(ui, "CARREGADOR DO MOD (VISE OU VICEHOOK)");
                        let before_family = preview.family;
                        let before_destination = preview.destination;
                        for choice in [Some(loader::Family::Vise), Some(loader::Family::ViceHook), None] {
                            ui.radio_value(&mut preview.family, choice, family_choice_label(choice));
                        }
                        for line in preview.family_lines() {
                            ui::hint(ui, &line);
                        }
                        // Sugestão: se a instalação tem o outro carregador, avisa.
                        let (has_vise, has_hook) = self.runner.as_ref().map(loader::installed).unwrap_or((false, false));
                        let other_loader_notice = match preview.family {
                            Some(loader::Family::Vise) if !has_vise && has_hook => Some(tr!("Este mod é do VISE, mas a instalação tem apenas ViceHook. O VISE carrega plugins .asi do ViceHook, mas confirme se o VISE precisa ser instalado.")),
                            Some(loader::Family::ViceHook) if !has_hook && has_vise => Some(tr!("Este mod usa ViceHook, mas a instalação tem apenas VISE. Confira se o mod exige ViceHook.dll.")),
                            _ => None,
                        };
                        if let Some(notice) = other_loader_notice {
                            ui::notice(ui, &notice, theme::WARNING);
                        }
                        if preview.family != before_family || preview.destination != before_destination {
                            preview.recompute(self.runner.as_ref(), vise);
                        }
                    }
                    // Documentos de instrução do pacote (README/INSTALL/TUTORIAL…):
                    // o botão abre o escolhido no leitor do Windows.
                    if !preview.instructions.is_empty() {
                        let mut open_request = None;
                        ui.horizontal(|ui| {
                            let name = |p: &PathBuf| p.to_string_lossy().replace('\\', "/");
                            let choice = preview
                                .instructions_choice
                                .min(preview.instructions.len() - 1);
                            egui::ComboBox::from_id_salt("instructions_file")
                                .width(320.0)
                                .selected_text(name(&preview.instructions[choice]))
                                .show_ui(ui, |ui| {
                                    for (index, file) in preview.instructions.iter().enumerate() {
                                        ui.selectable_value(
                                            &mut preview.instructions_choice,
                                            index,
                                            name(file),
                                        );
                                    }
                                });
                            if ui::button(
                                ui,
                                "ABRIR INSTRUÇÕES (OPEN INSTRUCTIONS)",
                                ui::Kind::Default,
                                true,
                                f32::NAN,
                            )
                            .clicked()
                            {
                                open_request = preview
                                    .instructions
                                    .get(preview.instructions_choice)
                                    .cloned();
                            }
                        });
                        if let Some(relative) = open_request {
                            match preview.package.payload_file(&relative) {
                                Ok(path) => match opener::open_instructions(&path) {
                                    Ok(()) => {
                                        self.message = Some((
                                            false,
                                            tr!(
                                                "Instruções abertas: {}",
                                                relative.to_string_lossy()
                                            ),
                                        ))
                                    }
                                    Err(err) => {
                                        self.message = Some((
                                            true,
                                            tr!("Não foi possível abrir as instruções: {:#}", err),
                                        ))
                                    }
                                },
                                Err(err) => {
                                    self.message = Some((
                                        true,
                                        tr!("Arquivo de instruções ausente no pacote: {:#}", err),
                                    ))
                                }
                            }
                        }
                    }
                    // Caixa opcional: cole aqui o texto "Installation: ..." da ficha.
                    ui::section(ui, "TEXTO DE INSTALAÇÃO (OPCIONAL — COLE AQUI O INSTALLATION:)");
                    let response = ui.add(
                        egui::TextEdit::multiline(&mut preview.installation)
                            .desired_width(f32::INFINITY)
                            .desired_rows(3)
                            .hint_text(tr!("Ex.: Installation: copy QuickArsenal.asi into your mods folder next to ViceHook.dll…")),
                    );
                    if response.changed() {
                        preview.apply_installation(vise);
                        // Re-detecta a família pelo texto colado (ex.: "ao lado do ViceHook.dll").
                        preview.redetect_family(self.runner.as_ref());
                        // Reaplica o destino sugerido na hora (o combo continua editável).
                        if let Some(destination) = preview.suggested_destination()
                            && destination != preview.destination
                        {
                            preview.destination = destination;
                            preview.recompute(self.runner.as_ref(), vise);
                        } else {
                            preview.recompute(self.runner.as_ref(), vise);
                        }
                    }
                    if let Some(source) = preview.notes_source.clone() {
                        ui::hint(ui, &tr!("Texto lido de {} no pacote (você pode sobrescrever acima).", source));
                    }
                }
                ui::divider(ui);
                if !preview.exclusive_loader && preview.merged_hook.is_none() && (preview.dependency.as_ref().is_some_and(|(dep, _)| *dep != Dependency::Nmvi)
                    || preview.package.name.to_ascii_lowercase().starts_with("vise")
                    || preview.package.name.to_ascii_lowercase().starts_with("vicehook"))
                    && preview.plan.as_ref().ok().and_then(|p| package::loader_kind(&p.iter().map(|f| f.to.clone()).collect::<Vec<_>>())).is_some() {
                    ui::section(ui, "CARREGADORES");
                    let previous = preview.replace_loader;
                    ui.radio_value(&mut preview.replace_loader, false, tr!("Manter VISE e ViceHook quando compatível"));
                    ui.radio_value(&mut preview.replace_loader, true, tr!("Substituir o carregador anterior"));
                    ui::hint(ui, &tr!("A coexistência exige destinos separados e um único proxy xinput1_4.dll. Confira os avisos e a compatibilidade das versões."));
                    if preview.replace_loader {
                        ui::hint(ui, &tr!("A versão anterior será substituída. Um backup ficará na pasta .vice-mods."));
                    }
                    if previous != preview.replace_loader {
                        library::set_loader_replacement(preview.replace_loader);
                        if let Some(runner) = self.runner.as_ref() {
                            preview.update_of = if let Some((dep, _)) = preview.dependency.as_ref() {
                                dep.plan(&preview.package, Some(runner)).ok().and_then(|p| dependency_target(runner, *dep, &p).ok().flatten())
                            } else {
                                find_update_target(runner, &preview.package)
                            };
                        }
                        preview.recompute(self.runner.as_ref(), vise);
                    }
                }
                if let Some(update) = &preview.update_of {
                    let extra = if update.removed.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", tr!("{} arquivo(s) antigo(s) saem da instalação", update.removed.len()))
                    };
                    ui::notice(
                        ui,
                        &if preview.dependency.is_some() {
                            tr!("Dependência instalada: {} — a instalação substituirá os arquivos desta versão{}.", update.name, extra)
                        } else { tr!("Mod já instalado: {} — ATUALIZAR substitui a versão atual{}.", update.name, extra) },
                        theme::WARNING,
                    );
                    if preview.dependency.is_some() {
                        if let Ok(plan) = &preview.plan {
                            let replaced: Vec<_> = plan.iter().filter(|f| update.owned.iter().any(|old| old.to_string_lossy().replace('\\', "/").eq_ignore_ascii_case(&f.to.to_string_lossy().replace('\\', "/")))).collect();
                            if !replaced.is_empty() {
                                ui::section(ui, &tr!("{} ARQUIVOS SERÃO SUBSTITUÍDOS", replaced.len()));
                                egui::ScrollArea::vertical().id_salt("replaced_files").max_height(120.0).show(ui, |ui| {
                                    for file in replaced {
                                        ui::path(ui, display_path(&file.to), theme::MUTED);
                                    }
                                });
                            }
                        }
                    }
                }
                if !preview.review.blocked.is_empty() || !preview.review.warnings.is_empty() {
                    egui::ScrollArea::vertical()
                        .id_salt("review")
                        .max_height(120.0)
                        .show(ui, |ui| {
                            for entry in &preview.review.blocked {
                                ui::notice(ui, &tr!("Bloqueio: {}", i18n::t(entry)), theme::DANGER);
                            }
                            for notice in &preview.review.warnings {
                                ui::notice(ui, notice, theme::WARNING);
                            }
                        });
                }
                if !preview.notes.folders.is_empty() {
                    ui::hint(
                        ui,
                        &tr!(
                            "Texto de instalação indica: {}.",
                            preview.notes.folders.join(", ")
                        ),
                    );
                }
                match &preview.plan {
                    Ok(plan) => {
                        if preview.dependency.is_none()
                            && let Some(runner) = &self.runner
                        {
                            let releases = dependencies::needed(
                                plan.iter().map(|file| file.to.as_path()),
                                runner,
                            );
                            for release in releases {
                                if ui::button(
                                    ui,
                                    &tr!("BAIXAR {}", dependencies::displayed_label(&self.official_releases, release).to_uppercase()),
                                    ui::Kind::Default,
                                    true,
                                    f32::NAN,
                                )
                                .clicked()
                                {
                                    dependency = Some(release);
                                }
                            }
                        }

                        if package::contains_nmvi(plan)
                            && let Some(runner) = &self.runner
                        {
                            if !runner.vise() {
                                ui::notice(
                                    ui,
                                    "VISE não detectado. O NMVI usa o VISE 0.7.1 no ambiente testado pelo autor.",
                                    theme::WARNING,
                                );
                            } else {
                                ui::hint(
                                    ui,
                                    "NMVI: o autor testou VISE 0.7.1 com ViceHook 0.14.0 e 0.14.2.",
                                );
                            }
                            if !runner.standard_vodka() {
                                ui::notice(
                                    ui,
                                    "O autor documenta o Vodka padrão. Confirme o funcionamento nesta instalação.",
                                    theme::WARNING,
                                );
                            }
                        }
                        let documents = plan
                            .iter()
                            .filter(|file| package::is_document(&file.to))
                            .count();
                        ui::section(
                            ui,
                            &tr!(
                                "{} ARQUIVOS · DESTINO AO LADO DA ENGINE",
                                plan.len() - documents
                            ),
                        );
                        if documents > 0 {
                            ui::hint(
                                ui,
                                tr!(
                                    "{} documentos guardados separadamente pelo gerenciador",
                                    documents
                                ),
                            );
                        }
                        egui::ScrollArea::vertical()
                            .id_salt("plan")
                            .max_height(280.0)
                            .show(ui, |ui| {
                                for file in plan
                                    .iter()
                                    .filter(|file| !package::is_document(&file.to))
                                {
                                    ui::path(ui, display_path(&file.to), theme::TEXT);
                                }
                            });
                    }
                    Err(err) => {
                        ui::notice(ui, &format!("{err:#}"), theme::DANGER);
                    }
                }
                });
                ui::divider(ui);
                ui.horizontal(|ui| {
                    cancel = ui::button(ui, "CANCELAR", ui::Kind::Default, true, f32::NAN).clicked();
                    let ready = !preview.name.trim().is_empty()
                        && preview
                            .plan
                            .as_ref()
                            .is_ok_and(|p| p.iter().any(|f| !package::is_document(&f.to)))
                        && preview.review.blocked.is_empty();
                    let label = if preview.dependency.is_some() {
                        "INSTALAR DEPENDÊNCIA"
                    } else if preview.update_of.is_some() {
                        "ATUALIZAR MOD"
                    } else {
                        "INSTALAR MOD"
                    };
                    accept =
                        ui::button(ui, label, ui::Kind::Primary, ready && !cancel, f32::NAN).clicked();
                });
            });
        if let Some(release) = dependency {
            self.fetch_dependency(ctx, release);
            return;
        }
        if cancel {
            self.preview = None;
            self.resume_preview();
        }
        if accept {
            let preview = self.preview.take().unwrap();
            let runner = self.runner.clone().unwrap();
            self.do_work(ctx, move || {
                preview.set_loader_mode();
                // Keep the extracted package alive until all copies have completed.
                let plan = preview.plan?;
                let backup = if preview.replace_loader {
                    Some(library::backup_loader_replacement(&runner, &plan, preview.update_of.as_ref().map(|u| u.id.as_str()))?)
                } else { None };
                let vicehook = preview.dependency.as_ref().is_some_and(|(dep, _)| dep.is_vicehook());
                let identity = preview.package.identity();
                // Só acrescenta o contexto do backup quando ele existe: um contexto
                // vazio vira mais tarde o prefixo ": " na cadeia de erro e atrapalha
                // a tradução da mensagem (e aparece feio na tela).
                let kept = |result: Result<()>| match &backup {
                    Some(path) => result.with_context(|| format!("Backup preservado em {}", path.display())),
                    None => result,
                };
                if let Some(update) = &preview.update_of {
                    let result = if preview.merged_hook.is_some() {
                        library::update_merged_vise(&runner, &update.id, preview.name.clone(), &plan, identity)
                    } else {
                        library::update(&runner, &update.id, preview.name.clone(), &plan, identity, vicehook)
                    };
                    kept(result)?;
                    Ok(Finished::Updated("Mod atualizado e ativado."))
                } else {
                    let result = if preview.merged_hook.is_some() {
                        library::import_merged_vise(&runner, preview.name, &plan, identity)
                    } else {
                        library::import_package(&runner, preview.name, &plan, identity, vicehook)
                    };
                    kept(result)?;
                    Ok(Finished::Updated("Mod importado e ativado."))
                }
            });
        }
    }
}

#[cfg(test)]
mod dependency_replacement_tests {
    use super::*;

    #[test]
    fn exclusive_install_replaces_combined_and_standalone_loaders() {
        let sandbox = tempfile::tempdir().unwrap();
        let engine = sandbox.path().join("engine");
        fs::create_dir(&engine).unwrap();
        fs::write(engine.join("vodka.exe"), []).unwrap();
        let runner = Runner::open(&engine).unwrap();
        let payload = sandbox.path().join("payload");
        fs::write(&payload, b"fixture").unwrap();
        let plan = |paths: &[&str]| paths.iter().map(|path| File {
            from: payload.clone(),
            to: PathBuf::from(path),
        }).collect::<Vec<_>>();
        let vise = plan(&["vise_core.dll", "ViceHook.dll", "plugins/vise-menu.asi"]);
        let hook = plan(&["mods/ViceHook.dll", "mods/ViceMenu.asi"]);
        library::import(&runner, "VISE + ViceHook (Experimental)".into(), &vise).unwrap();
        library::import(&runner, "Unrelated mod".into(), &plan(&["mods/Example.asi"])).unwrap();
        library::set_exclusive_loader();
        let backup = library::backup_loader_replacement(&runner, &hook, None).unwrap();
        library::import(&runner, "ViceHook only".into(), &hook).unwrap();
        assert!(backup.join("engine/vise_core.dll").is_file());
        assert!(!engine.join("vise_core.dll").exists());
        assert!(!engine.join("ViceHook.dll").exists());
        assert!(engine.join("mods/ViceHook.dll").is_file());
        library::import(&runner, "VISE only".into(), &vise).unwrap();
        assert!(!engine.join("mods/ViceHook.dll").exists());
        assert!(!engine.join("mods/ViceMenu.asi").exists());
        assert!(engine.join("vise_core.dll").is_file());
        assert!(engine.join("mods/Example.asi").is_file());
        let titles: Vec<_> = library::inspect(&runner).unwrap().into_iter().map(|row| row.title).collect();
        assert_eq!(titles, vec!["Unrelated mod", "VISE only"]);
    }

    #[test]
    fn side_mission_markers_accepts_root_vicehook_without_vicemenu() {
        let sandbox = tempfile::tempdir().unwrap();
        let engine = sandbox.path().join("engine");
        let bundle = sandbox.path().join("markers");
        fs::create_dir_all(&engine).unwrap();
        fs::create_dir_all(&bundle).unwrap();
        fs::write(engine.join("larp.exe"), []).unwrap();
        fs::write(bundle.join("SideMissionMarkers.asi"), b"markers").unwrap();
        let runner = Runner::open(&engine).unwrap();
        let mut package = Package::open(&bundle).unwrap();
        package.catalog = Some(package::CatalogEntry {
            id: "250803".into(),
            nome: "Side Mission Markers".into(),
            dependencias: "ViceHook 0.28.1 ou mais recente (VODKA/VIctory/larp); build Xbox 1.0.2.1.".into(),
            conflitos: String::new(),
            destinos: "pasta mods/".into(),
            triagem: "importavel".into(),
            arquivos: "SideMissionMarkers.asi".into(),
        });
        let plan = Ok(vec![File {
            from: bundle.join("SideMissionMarkers.asi"),
            to: "mods/SideMissionMarkers.asi".into(),
        }]);
        assert!(Preview::review(Some(&runner), &plan, &package, None).blocked
            .iter().any(|message| message.contains("250803") && message.contains("ViceHook.dll")));
        fs::write(engine.join("ViceHook.dll"), b"hook").unwrap();
        let review = Preview::review(Some(&runner), &plan, &package, None);
        assert!(review.blocked.is_empty(), "{:?}", review.blocked);
    }

    #[test]
    fn catalogued_vise_bundle_can_install_on_a_clean_runner() {
        let sandbox = tempfile::tempdir().unwrap();
        let engine = sandbox.path().join("engine");
        let bundle = sandbox.path().join("vise");
        fs::create_dir_all(&engine).unwrap();
        fs::create_dir_all(&bundle).unwrap();
        fs::write(engine.join("vodka.exe"), []).unwrap();
        fs::write(bundle.join("vise_core.dll"), b"vise").unwrap();
        fs::write(bundle.join("ViceHook.dll"), b"bridge").unwrap();
        let runner = Runner::open(&engine).unwrap();
        let mut package = Package::open(&bundle).unwrap();
        let catalog: std::collections::HashMap<String, package::CatalogEntry> =
            serde_json::from_str(include_str!("catalog.json")).unwrap();
        package.catalog = catalog.into_values().find(|entry| entry.id == "249494");
        assert!(package.catalog.is_some());
        let preview = Preview::new(package, Some(&runner), Some((Dependency::Vise08, bundle)), None);
        assert!(preview.review.blocked.is_empty(), "{:?}", preview.review.blocked);
        assert!(loader::requires("Requer ViceHook e ViceMenu", "vicemenu"));
    }

    #[test]
    fn experimental_merge_adopts_verified_manual_hook_without_vicemenu() {
        let sandbox = tempfile::tempdir().unwrap();
        let engine = sandbox.path().join("engine");
        let vise_dir = sandbox.path().join("vise");
        let hook_dir = sandbox.path().join("hook");
        for path in [&engine, &vise_dir, &hook_dir.join("bin")] {
            fs::create_dir_all(path).unwrap();
        }
        fs::write(engine.join("vodka.exe"), []).unwrap();
        fs::write(vise_dir.join("vise_core.dll"), b"vise").unwrap();
        fs::write(vise_dir.join("ViceHook.dll"), b"old bridge").unwrap();
        fs::write(hook_dir.join("bin/ViceHook.dll"), b"official hook").unwrap();
        fs::write(hook_dir.join("bin/ViceMenu.asi"), b"menu").unwrap();
        fs::write(hook_dir.join("bin/ViceMenu.ini"), b"ini").unwrap();
        fs::create_dir(hook_dir.join("docs")).unwrap();
        let runner = Runner::open(&engine).unwrap();
        let vise = Package::open(&vise_dir).unwrap();
        let hook = Package::open(&hook_dir).unwrap();
        let old_plan = Dependency::Vise.plan(&vise, Some(&runner)).unwrap();
        library::import(&runner, "VISE 0.9.5".into(), &old_plan).unwrap();
        fs::write(engine.join("ViceHook.dll"), b"official hook").unwrap();
        let plan = dependencies::merged_vise_plan(&vise, &hook, Some(&runner)).unwrap();
        assert_eq!(plan.len(), 2);
        let target = dependency_target(&runner, Dependency::Vise, &plan).unwrap().unwrap();
        fs::create_dir_all(engine.join("mods")).unwrap();
        fs::write(engine.join("mods/ViceHook.dll"), b"second hook").unwrap();
        assert!(library::update_merged_vise(&runner, &target.id, "VISE merge".into(), &plan, vise.identity()).is_err());
        fs::remove_file(engine.join("mods/ViceHook.dll")).unwrap();
        library::update_merged_vise(&runner, &target.id, "VISE merge".into(), &plan, vise.identity()).unwrap();
        fs::write(engine.join("vise.ini"), b"preserved settings").unwrap();
        assert_eq!(fs::read(engine.join("ViceHook.dll")).unwrap(), b"official hook");
        assert!(!engine.join("ViceMenu.asi").exists());
        assert!(!engine.join("ViceMenu.ini").exists());
        let rows = library::inspect(&runner).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, Status::Enabled);
        assert_eq!(fs::read(engine.join("vise.ini")).unwrap(), b"preserved settings");
    }

    #[test]
    fn vise_update_preserves_profiles_outside_its_record() {
        let sandbox = tempfile::tempdir().unwrap();
        let root = sandbox.path().join("engine");
        fs::create_dir_all(root.join("profiles")).unwrap();
        fs::write(root.join("vodka.exe"), []).unwrap();
        let runner = Runner::open(&root).unwrap();
        let core = sandbox.path().join("vise_core.dll");
        fs::write(&core, b"old").unwrap();
        library::import(&runner, "VISE 0.9.0".into(), &[File {
            from: core,
            to: "vise_core.dll".into(),
        }]).unwrap();

        let bundle = sandbox.path().join("VISE");
        fs::create_dir_all(bundle.join("profiles")).unwrap();
        fs::write(bundle.join("vise_core.dll"), b"new").unwrap();
        for profile in ["profiles/1.0.2.1.json", "profiles/natives.1.0.2.1.json"] {
            fs::write(root.join(profile), b"{\"existing\":true}").unwrap();
            fs::write(bundle.join(profile), b"{}").unwrap();
        }
        let package = Package::open(&bundle).unwrap();
        let plan = Dependency::Vise.plan(&package, Some(&runner)).unwrap();
        let update = dependency_target(&runner, Dependency::Vise, &plan).unwrap().unwrap();
        let preview = Preview::new(package, Some(&runner), Some((Dependency::Vise, bundle)), Some(update));
        assert!(preview.review.blocked.is_empty(), "{:?}", preview.review.blocked);
        assert_eq!(preview.loader_skips.len(), 2);
        assert!(preview.plan.unwrap().iter().all(|file| !file.to.starts_with("profiles")));
    }

    #[test]
    fn vise_bundle_installed_over_the_vicehook_registration() {
        // Caminho real do app: runner com ViceHook 0.14.2 gerenciado + restos de um VISE
        // 0.5.2 (profiles e vise.ini sem registro); bundle oficial VISE 0.7.1 importado.
        let sandbox = tempfile::tempdir().unwrap();
        let root = sandbox.path().join("vodka");
        std::fs::create_dir_all(root.join("mods")).unwrap();
        std::fs::write(root.join("vodka.exe"), []).unwrap();
        let runner = Runner::open(&root).unwrap();
        let hook = sandbox.path().join("ViceHook");
        std::fs::create_dir_all(hook.join("mods")).unwrap();
        std::fs::write(hook.join("mods/ViceHook.dll"), b"hook").unwrap();
        std::fs::write(hook.join("mods/ViceMenu.asi"), b"menu").unwrap();
        let hook_pkg = Package::open(&hook).unwrap();
        let hook_plan = hook_pkg.plan(Destination::Auto, false).unwrap();
        library::import_package(&runner, "ViceHook + ViceMenu 0.14.2".into(), &hook_plan, hook_pkg.identity(), true).unwrap();
        // Restos do VISE 0.5.2 (config + perfis) fora de qualquer registro.
        std::fs::write(root.join("vise.ini"), b"old").unwrap();
        std::fs::create_dir_all(root.join("profiles")).unwrap();
        std::fs::write(root.join("profiles/1.0.2.1.json"), b"{}").unwrap();
        std::fs::write(root.join("profiles/natives.1.0.2.1.json"), b"{}").unwrap();
        // Bundle VISE 0.7.1 oficial.
        let vise = sandbox.path().join("VISE");
        for dir in ["plugins", "profiles"] {
            std::fs::create_dir_all(vise.join(dir)).unwrap();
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
            std::fs::write(vise.join(path), body).unwrap();
        }
        let vise_pkg = Package::open(&vise).unwrap();
        library::set_loader_replacement(true);
        let update_of = find_update_target(&runner, &vise_pkg);
        assert!(update_of.is_some(), "o registro ViceHook é o alvo da atualização");
        let mut preview = Preview::new(vise_pkg, Some(&runner), None, update_of);
        preview.replace_loader = true;
        preview.recompute(Some(&runner), runner.vise());
        assert!(preview.review.blocked.is_empty(), "bloqueios: {:?}", preview.review.blocked);
        let plan = preview.plan.unwrap();
        library::update(&runner, &preview.update_of.as_ref().unwrap().id, preview.name, &plan, preview.package.identity(), true).unwrap();
        assert!(root.join("vise_core.dll").is_file());
        assert!(root.join("vise.ini").is_file());
        assert!(root.join("xinput1_4.dll").is_file());
        assert!(root.join("plugins/vise-menu.asi").is_file());
        let rows = library::inspect(&runner).unwrap();
        assert!(rows.iter().any(|r| r.title == "VISE"), "{:?}", rows.iter().map(|r| r.title.clone()).collect::<Vec<_>>());
        assert!(!rows.iter().any(|r| r.title.contains("ViceHook + ViceMenu")));
    }

    #[test]
    #[ignore = "requer releases locais ViceHook 0.14.2 e 0.19.0"]
    fn upgrades_managed_vicehook_without_skipping_loader() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("larp.exe"), []).unwrap();
        let runner = Runner::open(root.path()).unwrap();
        let cache = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("Vice Mods/downloads");
        let old = Package::open(&cache.join("ViceHook-0.14.2-windows-x64.zip")).unwrap();
        let old_plan = Dependency::ViceHook.plan(&old, Some(&runner)).unwrap();
        library::import_package(&runner, "ViceHook + ViceMenu 0.14.2".into(), &old_plan, old.identity(), true).unwrap();
        let old_hash = library::hash(&runner.engine.join("mods/ViceHook.dll")).unwrap();
        let new = Package::open(&cache.join("ViceHook-0.19.0-windows-x64.zip")).unwrap();
        let new_plan = Dependency::Vice019.plan(&new, Some(&runner)).unwrap();
        let target = dependency_target(&runner, Dependency::Vice019, &new_plan).unwrap().unwrap();
        let id = target.id.clone();
        let preview = Preview::new(new, Some(&runner), Some((Dependency::Vice019, cache.join("ViceHook-0.19.0-windows-x64.zip"))), Some(target));
        assert!(preview.loader_skips.is_empty());
        assert!(preview.review.blocked.is_empty(), "{:?}", preview.review.blocked);
        let plan = preview.plan.unwrap();
        assert!(plan.iter().any(|f| f.to == Path::new("mods/ViceHook.dll")));
        library::update(&runner, &id, preview.name, &plan, preview.package.identity(), true).unwrap();
        assert_ne!(library::hash(&runner.engine.join("mods/ViceHook.dll")).unwrap(), old_hash);
        assert!(runner.engine.join("mods/ViceMenu.asi").is_file());
    }

    #[test]
    #[ignore = "cópia de um runner real; defina VICE_MODS_REAL_RUNNER e VISE_MODS_VISE_ZIP"]
    fn real_runner_vise_bundle_takes_over_vicehook() {
        // Validação de ponta a ponta numa CÓPIA do runner do usuário: instala o VISE 0.7.1
        // pelo mesmo caminho do app (preview + update) e confere que o registro ViceHook
        // vira o registro do VISE.
        let real = std::env::var_os("VICE_MODS_REAL_RUNNER").expect("Defina VICE_MODS_REAL_RUNNER");
        let zip = std::env::var_os("VISE_MODS_VISE_ZIP").expect("Defina VISE_MODS_VISE_ZIP");
        let sandbox = tempfile::tempdir().unwrap();
        let root = sandbox.path().join("vodka");
        fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
            std::fs::create_dir_all(to).unwrap();
            for entry in std::fs::read_dir(from).unwrap().flatten() {
                let path = entry.path();
                let target = to.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    copy_dir(&path, &target);
                } else if path.extension().is_none_or(|e| e != "exe") {
                    std::fs::copy(&path, &target).unwrap();
                } else {
                    std::fs::write(&target, []).unwrap();
                }
            }
        }
        copy_dir(std::path::Path::new(&real), &root);
        let runner = Runner::open(&root).unwrap();
        let before = library::inspect(&runner).unwrap();
        eprintln!("ANTES: {:?}", before.iter().map(|r| r.title.clone()).collect::<Vec<_>>());
        let package = Package::open(std::path::Path::new(&zip)).unwrap();
        let update_of = find_update_target(&runner, &package);
        assert!(update_of.is_some(), "o registro do ViceHook deveria ser o alvo");
        let preview = Preview::new(package, Some(&runner), None, update_of);
        assert!(preview.review.blocked.is_empty(), "bloqueios: {:?}", preview.review.blocked);
        let plan = preview.plan.unwrap();
        library::update(&runner, &preview.update_of.as_ref().unwrap().id, preview.name, &plan, preview.package.identity(), true).unwrap();
        let after = library::inspect(&runner).unwrap();
        eprintln!("DEPOIS: {:?}", after.iter().map(|r| r.title.clone()).collect::<Vec<_>>());
        assert!(after.iter().any(|r| r.title.starts_with("VISE-Runner-Bundle")), "{:?}", after.iter().map(|r| r.title.clone()).collect::<Vec<_>>());
        assert_eq!(after.iter().filter(|r| r.title.starts_with("VISE-Runner-Bundle")).count(), 1);
        assert!(!after.iter().any(|r| r.title.contains("ViceHook + ViceMenu")));
        assert!(root.join("vise_core.dll").is_file());
        assert!(root.join("xinput1_4.dll").is_file());
        assert!(root.join("vise.ini").is_file());
        assert!(root.join("plugins/vise-menu.asi").is_file());
        // Os mods de terceiros continuam registrados.
        assert!(after.iter().any(|r| r.title.to_lowercase().contains("arsenal")));
        // O binário antigo do ViceHook que o plano novo não trouxe sai da instalação.
        assert!(!root.join("mods/ViceMenu.asi").exists());
        // A ponte ViceHook.dll do bundle substitui a do ViceHook antigo.
        let bridge = library::hash(&root.join("mods/ViceHook.dll")).unwrap();
        let original = std::path::Path::new(&real).join("mods/ViceHook.dll");
        if original.is_file() {
            assert_ne!(bridge, library::hash(&original).unwrap());
        }
    }

    /// Monta um runner mínimo (pasta + exe) com o carregador indicado instalado.
    fn runner_with_loader(root: &std::path::Path, vise: bool, vicehook: bool) -> Runner {
        std::fs::create_dir_all(root.join("mods")).unwrap();
        std::fs::write(root.join("vodka.exe"), []).unwrap();
        if vise {
            for (path, body) in [
                ("vise_core.dll", &b"core"[..]),
                ("xinput1_4.dll", b"proxy"),
                ("vise.ini", b"ini"),
            ] {
                std::fs::write(root.join(path), body).unwrap();
            }
            std::fs::create_dir_all(root.join("plugins")).unwrap();
        }
        if vicehook {
            std::fs::write(root.join("mods/ViceHook.dll"), b"hook").unwrap();
            std::fs::write(root.join("mods/ViceMenu.asi"), b"menu").unwrap();
        }
        Runner::open(root).unwrap()
    }

    #[test]
    fn loader_family_routes_loose_asi_to_mods_or_plugins() {
        let sandbox = tempfile::tempdir().unwrap();
        // Pacote com um .asi solto e um README que cita o ViceHook.
        let pkg_dir = sandbox.path().join("LooseMod");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(pkg_dir.join("Loose.asi"), b"asi").unwrap();
        std::fs::write(
            pkg_dir.join("README.md"),
            "# Loose\n## Installation\nCopy Loose.asi into your mods folder next to ViceHook.dll.\n",
        )
        .unwrap();

        // Runner só com VISE: a detecção pelo README vence o carregador instalado (ViceHook).
        let vise_root = sandbox.path().join("vise-runner");
        let vise_runner = runner_with_loader(&vise_root, true, false);
        let mut preview = Preview::new(package::Package::open(&pkg_dir).unwrap(), Some(&vise_runner), None, None);
        assert_eq!(preview.family, Some(loader::Family::ViceHook), "{:?}", preview.detection);
        preview.family = Some(loader::Family::Vise);
        preview.recompute(Some(&vise_runner), true);
        assert!(preview.plan.as_ref().unwrap().iter().any(|f| f.to == std::path::Path::new("plugins/Loose.asi")), "{:?}", preview.plan);
        preview.family = Some(loader::Family::ViceHook);
        preview.recompute(Some(&vise_runner), true);
        assert!(preview.plan.as_ref().unwrap().iter().any(|f| f.to == std::path::Path::new("mods/Loose.asi")), "{:?}", preview.plan);

        // Runner com ViceHook instalado: o README manda para mods/.
        let hook_root = sandbox.path().join("hook-runner");
        let hook_runner = runner_with_loader(&hook_root, false, true);
        let preview = Preview::new(package::Package::open(&pkg_dir).unwrap(), Some(&hook_runner), None, None);
        assert_eq!(preview.family, Some(loader::Family::ViceHook));
        assert!(preview.plan.as_ref().unwrap().iter().any(|f| f.to == std::path::Path::new("mods/Loose.asi")), "{:?}", preview.plan);
        assert!(preview.review.warnings.iter().any(|w| w.contains("ViceHook")));
    }

    #[test]
    fn loader_family_by_package_layout_without_readme() {
        let sandbox = tempfile::tempdir().unwrap();
        let pkg_dir = sandbox.path().join("LayoutMod");
        std::fs::create_dir_all(pkg_dir.join("plugins")).unwrap();
        std::fs::create_dir_all(pkg_dir.join("scripts")).unwrap();
        std::fs::write(pkg_dir.join("plugins/Layout.asi"), b"asi").unwrap();
        std::fs::write(pkg_dir.join("scripts/layout.luau"), b"luau").unwrap();
        let root = sandbox.path().join("runner");
        let runner = runner_with_loader(&root, true, false);
        let preview = Preview::new(package::Package::open(&pkg_dir).unwrap(), Some(&runner), None, None);
        assert_eq!(preview.family, Some(loader::Family::Vise), "{:?}", preview.detection);
        let plan = preview.plan.unwrap();
        assert!(plan.iter().any(|f| f.to == std::path::Path::new("plugins/Layout.asi")));
        assert!(plan.iter().any(|f| f.to == std::path::Path::new("scripts/layout.luau")));
    }

    #[test]
    fn catalog_hint_suggests_destination_without_hash_or_blocking() {
        // Ficha nova da leitura LC de 21/12/2026 (250814): reconhecida só pelo
        // nome do arquivo (sem SHA), sugere plugins/ e o combo continua livre.
        let sandbox = tempfile::tempdir().unwrap();
        let pkg_dir = sandbox.path().join("first-person-camera-control");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(pkg_dir.join("first-person-camera-control.asi"), b"asi").unwrap();
        let root = sandbox.path().join("runner");
        let runner = runner_with_loader(&root, true, false);
        let mut preview = Preview::new(package::Package::open(&pkg_dir).unwrap(), Some(&runner), None, None);
        let entry = preview.package.catalog.as_ref().expect("ficha 250814 reconhecida pelo arquivo");
        assert_eq!(entry.id, "250814");
        assert_eq!(preview.suggested_destination(), Some(package::Destination::Plugins));
        assert!(preview.review.warnings.iter().any(|w| w.contains("250814")), "{:?}", preview.review.warnings);
        // O carregador inferido da ficha (VISE) manda o .asi solto para plugins/.
        assert_eq!(preview.family, Some(loader::Family::Vise));
        assert!(preview.plan.as_ref().unwrap().iter().any(|f| f.to == std::path::Path::new("plugins/first-person-camera-control.asi")));
        // O usuário ainda pode escolher outra pasta (combo editável, sem bloqueio).
        preview.destination = package::Destination::Mods;
        preview.recompute(Some(&runner), true);
        assert!(preview.plan.as_ref().unwrap().iter().any(|f| f.to == std::path::Path::new("mods/first-person-camera-control.asi")));
        assert!(preview.review.blocked.is_empty(), "{:?}", preview.review.blocked);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        while let Ok(catalog) = self.catalog_worker.try_recv() {
            self.remote_catalog = catalog;
        }
        self.update_work();
        self.poll_game_state();
        self.maybe_check_update(&ui.ctx().clone());
        if let Some(rx) = &self.update_worker {
            match rx.try_recv() {
                Ok((result, releases)) => {
                    self.update_worker = None;
                    for release in releases {
                        self.official_releases.retain(|entry| entry.dependency != release.dependency);
                        self.official_releases.push(release);
                    }
                    match result {
                        Ok(info) => self.update_info = Some(info),
                        Err(_) => {}
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.update_worker = None,
            }
        }
        let ctx = ui.ctx().clone();
        if self.worker.is_none()
            && self.runner.is_some()
            && self.preview.is_none()
            && let Some(path) = ctx.input(|input| {
                input
                    .raw
                    .dropped_files
                    .first()
                    .map(|file| file.path().to_path_buf())
            })
        {
            self.open_package(&ctx, path);
        }

        let screen = ui.max_rect();
        theme::paint_backdrop(ui.painter(), screen);
        let mut content = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(screen.shrink(theme::PAGE_MARGIN))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        content.set_clip_rect(screen);

        self.banner(&mut content);

        let busy = self.worker.is_some();
        content.add_enabled_ui(self.preview.is_none(), |ui| {
            match self.tab {
                Tab::Mods => self.library_view(ui, busy),
                Tab::Backups => {
                    if self.runner.is_some() {
                        self.backups_view(ui, busy);
                    } else {
                        ui::empty_state(
                            ui,
                            "BACKUPS",
                            "Selecione a instalação para criar snapshots dos mods.",
                        );
                    }
                }
                Tab::Logs => {
                    if self.runner.is_some() {
                        self.logs_view(ui);
                    } else {
                        ui::empty_state(
                            ui,
                            "LOGS",
                            "Selecione a instalação para ler os logs do carregador.",
                        );
                    }
                }
            }
        });

        self.import_dialog(&ctx);
    }
}

fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn status_color(status: Status) -> Color32 {
    match status {
        Status::Enabled => theme::SUCCESS,
        Status::Disabled => theme::MUTED,
        Status::Partial => theme::WARNING,
    }
}

/// Desenha uma linha de texto já medida, sem quebrar palavras (selecionável/copiável).
fn selectable_galley(
    ui: &mut egui::Ui,
    galley: std::sync::Arc<egui::Galley>,
    _color: Color32,
) {
    ui.add(egui::Label::new(galley).selectable(true));
}

/// Distribui a largura entre lista, ficha e ações. As colunas laterais encolhem
/// proporcionalmente e a ficha absorve o que sobra: nenhuma soma passa da janela,
/// mesmo na largura mínima do app.
/// Carto de coluna: fundo quase opaco por cima das ondas, borda de 1 px.
fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme::with_alpha(theme::PANEL, 243))
        .stroke(Stroke::new(1.0, theme::HAIRLINE))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(theme::CARD_PAD)
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui);
        });
}

/// "LEONIDA · LARP MORE BETTER" e a pasta da instalação escolhida.
fn installation_line(runner: &Runner) -> (String, String) {
    let name = runner
        .root
        .file_name()
        .map(|name| name.to_string_lossy().to_uppercase())
        .unwrap_or_default();
    let engine = runner.engine_kind().label();
    let features = match (runner.vise(), runner.vicehook()) {
        (true, true) => " · VISE + VICEHOOK",
        (true, false) => " · VISE",
        (false, true) => " · VICEHOOK",
        (false, false) => "",
    };
    // A legenda precisa caber em duas linhas curtas: corta o nome da pasta, que é o
    // trecho menos informativo e o único de tamanho imprevisível.
    let mut name = name;
    if name.len() > 20 {
        name.truncate(17);
        name.push_str("...");
    }
    (format!("LEONIDA · {engine}"), format!("{name}{features}"))
}

/// Indica, na ficha, que o próximo clique confirma a ação já armada.
fn main() -> eframe::Result {
    let path = std::env::args_os().nth(1).map(PathBuf::from);
    let runner = path
        .as_deref()
        .and_then(|path| Runner::open(path).ok())
        .or_else(saved_runner)
        .or_else(Runner::discover);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([1000.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        TITLE,
        options,
        Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx, runner)))),
    )
}


