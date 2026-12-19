use crate::{
    library::{self, Runner, Status},
    package::{self, File},
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Review {
    pub blocked: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Default)]
pub struct Inventory {
    paths: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

fn key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").to_lowercase()
}

fn family(path: &Path) -> Option<&'static str> {
    let name = name(path);
    let flat: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if !package::is_script(path) && !package::is_native(path) {
        return None;
    }
    match name.as_str() {
        "calymenu.asi" => return Some("caly"),
        "vicemenu.asi" => return Some("vicemenu"),
        "kerosene.asi" => return Some("kerosene"),
        "octane.dll" | "octane.asi" => return Some("octane"),
        "heavyweight.asi" | "bodykit.asi" => return Some("body"),
        "mandy-love.asi" => return Some("mandy"),
        "vicky-love.asi" => return Some("vicky"),
        "protagonist-swap.dll" | "protagonist_swap.dll" => return Some("protagonist"),
        "ifruit_store.dll" => return Some("store"),
        "doloresgotchi.asi" | "doloresclock.asi" => return Some("dolores"),
        "dynamicweatherseasons.asi" => return Some("seasons"),
        "larp-weather-fix.dll" | "larp-weather-fix.asi" | "dynamic_weather_cycle.luau" => {
            return Some("weather");
        }
        _ => {}
    }
    if flat.starts_with("agiiseuphoria") {
        Some("euphoria")
    } else if flat.starts_with("gorevi") {
        Some("gorevi")
    } else if flat.starts_with("brutalfistfightsvi") || flat.starts_with("epicfistfightsvi") {
        Some("fistfights")
    } else if flat.starts_with("vicecam") {
        Some("vicecam")
    } else if flat == "freecamluau" {
        Some("freecam")
    } else if flat.starts_with("skyline") && package::is_native(path) {
        Some("skyline")
    } else {
        None
    }
}

fn documented_pairs(left: &[PathBuf], right: &[PathBuf]) -> Vec<String> {
    let l: BTreeSet<_> = left.iter().filter_map(|p| family(p)).collect();
    let r: BTreeSet<_> = right.iter().filter_map(|p| family(p)).collect();
    let rules = [
        (
            "caly",
            "vicemenu",
            "CalyMenu e ViceMenu usam F4 e RB + esquerda. Altere os atalhos.",
        ),
        (
            "octane",
            "kerosene",
            "O autor do Octane recomenda desativar Kerosene antes de jogar.",
        ),
        (
            "body",
            "kerosene",
            "Confira se Body Shape do Kerosene está desligado antes de usar outro editor corporal.",
        ),
        (
            "mandy",
            "vicky",
            "Mandy Love e Vicky Love substituem a mesma protagonista. Escolha uma variante.",
        ),
        (
            "protagonist",
            "mandy",
            "Protagonist Swap e Mandy Love podem disputar a aparência da protagonista.",
        ),
        (
            "protagonist",
            "vicky",
            "Protagonist Swap e Vicky Love podem disputar a aparência da protagonista.",
        ),
        (
            "store",
            "dolores",
            "Confira a compatibilidade entre iFruit Store e Doloresgotchi antes de ativar os dois.",
        ),
        (
            "seasons",
            "weather",
            "Há dois controles de clima. Confira o ciclo dinâmico e desative a correção duplicada.",
        ),
        (
            "euphoria",
            "gorevi",
            "Agii's Euphoria e GoreVI: sangue e câmera lenta podem se sobrepor. Desative o efeito duplicado em um deles.",
        ),
        (
            "euphoria",
            "fistfights",
            "Agii's Euphoria e Brutal Fistfights VI: o autor recomenda desligar Better Fist Fights no Euphoria.",
        ),
        (
            "gorevi",
            "fistfights",
            "O GoreVI completo inclui Brutal Fistfights VI. Use uma só edição.",
        ),
        (
            "vicecam",
            "freecam",
            "ViceCam: a documentação orienta desativar o script freecam.luau do VISE.",
        ),
        (
            "vicemenu",
            "kerosene",
            "VICE Menu (ViceMenu) e Kerosene são dois menus de mod diferentes; use um só por vez.",
        ),
        (
            "protagonist",
            "store",
            "Protagonist Swap e Menyoo Store (iFruit Store) aparecem juntos na lista de conflitos da ficha do Protagonist Swap.",
        ),
    ];
    rules
        .iter()
        .filter(|(a, b, _)| (l.contains(a) && r.contains(b)) || (l.contains(b) && r.contains(a)))
        .map(|(_, _, msg)| (*msg).to_owned())
        .collect()
}

/// ViceHook oficial (ou de outro loader) instalado fora do gerenciador, em uma pasta
/// que a engine carrega (`mods/` da engine/raiz ou pastas locais do launcher).
fn has_external_vicehook(runner: &Runner) -> bool {
    let folders = [
        runner.engine.join("mods"),
        runner.root.join("mods"),
        runner.engine.join("bin").join("mods"),
    ];
    let mut all: Vec<PathBuf> = folders.to_vec();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = PathBuf::from(local);
        all.push(local.join(runner.engine_kind().local_mod_folder()).join("mods"));
        all.push(local.join("VODKA").join("mods"));
    }
    all.into_iter().any(|folder| {
        folder.join("ViceHook.dll").is_file() && folder.join("ViceMenu.asi").is_file()
    })
}

fn in_folder(path: &Path, folder: &str) -> bool {
    path.iter().any(|p| p.eq_ignore_ascii_case(folder))
}

pub fn inactive(path: &Path) -> bool {
    in_folder(path, "disabled") || in_folder(path, ".disabled")
}

// Shared by preview, import and reactivation. Do not block removal of old manifests.
pub fn blockers<'a>(runner: &Runner, files: impl Iterator<Item = &'a Path>) -> Vec<String> {
    let paths: Vec<_> = files.filter(|p| !inactive(p)).collect();
    let has = |n: &str| paths.iter().any(|p| name(p) == n);
    let mut issues = Vec::new();
    if paths.iter().any(|p| {
        matches!(
            package::extension(p).as_str(),
            "elf" | "prx" | "sprx" | "pkg"
        ) || in_folder(p, "sce_sys")
            || name(p) == "eboot.bin"
    }) {
        issues.push(
            "Conteúdo de console ou pacote externo. Selecione apenas a variante de PC.".into(),
        );
    }
    if (has("vicemod.json") || paths.iter().any(|p| package::extension(p) == "vmod"))
        && [
            "vicehook.dll",
            "vicemenu.asi",
            "xinput1_4.dll",
            "vicerpf_mods.dll",
        ]
        .iter()
        .any(|n| has(n))
    {
        issues.push("O pacote inclui arquivos do próprio carregador. Separe o host do mod.".into());
    }
    if has("gta6master.dll") || paths.iter().any(|p| package::extension(p) == "ttpf") {
        issues.push("Este pacote exige ferramenta externa ou alteração dos dados do jogo. A cópia direta não é suportada.".into());
    }
    let active = |n: &str| {
        has(n)
            || runner.engine.join("mods").join(n).is_file()
            || runner.root.join("mods").join(n).is_file()
    };
    if paths
        .iter()
        .any(|p| key(p).ends_with("vicerpf/mods.json") || name(p) == "vicerpf-mod.json")
    {
        issues.push("Projeto vicerpf detectado. A instalação requer o fluxo vicerpf/ViceHook indicado pelo autor.".into());
    }
    if runner.root != runner.engine
        && has("vicehook.dll")
        && runner.root.join("mods/ViceHook.dll").is_file()
        && paths.iter().any(|p| key(p) == "mods/vicehook.dll")
    {
        issues.push(
            "ViceHook já existe em mods na raiz do runner. Evite uma segunda cópia em bin/mods."
                .into(),
        );
    }
    if (has("octane.dll") || has("octane.asi")) && active("octane.dll") && active("octane.asi") {
        issues.push(
            "Escolha apenas uma variante do Octane, autônoma (DLL) ou ViceHook (ASI).".into(),
        );
    }
    // DeadVice é variante SHVI + xinput1_4.dll próprio: não colocar junto com VISE sem revisão.
    if (has("deadvice.asi") || paths.iter().any(|p| in_folder(p, "deadvice")))
        && (runner.vise() || has("vise_core.dll"))
    {
        issues.push("DeadVice é uma variante SHVI com xinput1_4.dll próprio e não deve ser colocada junto com o VISE sem revisão. Escolha um loader.".into());
    }
    for path in ["vise-vfs.ini", "plugins/vise-vfs.ini"] {
        let other = if path == "vise-vfs.ini" {
            "plugins/vise-vfs.ini"
        } else {
            "vise-vfs.ini"
        };
        if paths.iter().any(|p| key(p) == path)
            && (runner.engine.join(other).exists() || paths.iter().any(|p| key(p) == other))
        {
            issues.push("Há duas configurações vise-vfs.ini na raiz e em plugins. Preserve uma única configuração.".into());
            break;
        }
    }
    // VISF (250279) declara não funcionar com VISE nem com outros loaders: usa o mesmo xinput1_4.dll.
    if paths.iter().any(|p| name(p) == "visf.dll" || in_folder(p, "visf"))
        && (has("vise_core.dll") || runner.vise())
    {
        issues.push("VISF não funciona com o VISE (mesmo xinput1_4.dll). Escolha um dos loaders.".into());
    }
    // Um só xinput1_4.dll na pasta da engine: um pacote que já o traz não pode ser aplicado
    // por cima do proxy de outro loader sem revisão (VISE, SHVI, VISF/BBC, DeadVice).
    // O pacote oficial do VISE (com vise_core.dll) pode substituir o próprio proxy do VISE.
    let plan_is_vise = paths.iter().any(|p| name(p) == "vise_core.dll");
    let plan_has_proxy = paths.iter().any(|p| name(p) == "xinput1_4.dll" && p.iter().count() == 1);
    let owned_old_proxy = library::loader_replacement_enabled() && plan_is_vise
        && library::inspect(runner).unwrap_or_default().iter().any(|row| {
            row.id.is_some() && library::replaces_loader(&row.title.to_lowercase(), Some("VISE"))
                && row.files.iter().any(|path| key(path) == "xinput1_4.dll")
        });
    if plan_has_proxy
        && runner.engine.join("xinput1_4.dll").is_file()
        && !(plan_is_vise && runner.vise())
        && !owned_old_proxy
    {
        issues.push("Já existe xinput1_4.dll na pasta da engine (proxy de carregador). Não sobrescreva: desative/remova o loader atual antes.".into());
    }
    // VISE e ViceHook oficial: o VISE (>= 0.5.2) traz a própria ponte ViceHook.dll e o
    // mesmo proxy xinput1_4.dll. Os dois oficialmente coexistem (o ViceHook separado em
    // mods/ é carregado antes e o VISE tolera a ponte dele); só vira aviso, não bloqueio.
    // Kerosene duplicado (duas cópias no plano).
    let kerosene_in_plan = paths.iter().filter(|p| name(p) == "kerosene.asi").count();
    if kerosene_in_plan > 1 {
        issues.push("Só um Kerosene por instalação. VICE Menu e Kerosene usam o mesmo arquivo: substitua, não duplique.".into());
    }
    issues
}

fn native_duplicate(a: &Path, b: &Path) -> bool {
    package::is_native(a) && package::is_native(b) && name(a) == name(b) && key(a) != key(b)
}

fn resource(path: &Path) -> bool {
    (in_folder(path, "stream")
        || in_folder(path, "shader-replace")
        || package::extension(path) == "rpf")
        && matches!(
            package::extension(path).as_str(),
            "rpf"
                | "zmap"
                | "zbn"
                | "ztyp"
                | "zdr"
                | "ztd"
                | "yft"
                | "ytd"
                | "ymap"
                | "ytyp"
                | "dxil"
        )
}

fn root_runtime_names(runner: &Runner) -> Vec<PathBuf> {
    fs::read_dir(&runner.engine)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .map(|entry| PathBuf::from(entry.file_name()))
        .filter(|path| {
            package::is_proxy(path) || package::is_native(path) || package::is_addon(path)
        })
        .collect()
}

pub fn inventory(runner: &Runner) -> Result<Inventory> {
    let mut paths: Vec<_> = library::inspect(runner)?
        .into_iter()
        .filter(|row| row.status == Status::Enabled)
        .flat_map(|row| {
            row.files.into_iter().map(move |p| {
                if row.origin == "Detectado na raiz" {
                    runner.root.join(p)
                } else {
                    p
                }
            })
        })
        .collect();
    paths.extend(root_runtime_names(runner));
    paths.retain(|p| !inactive(p));
    paths.sort();
    paths.dedup_by(|a, b| key(a) == key(b));
    let mut warnings = documented_pairs(&paths, &paths);
    let mut entries = BTreeSet::new();
    let mut by_name = BTreeMap::<String, Vec<&PathBuf>>::new();
    let mut skyline = Vec::new();
    for p in &paths {
        if package::is_native(p) || resource(p) {
            by_name.entry(name(p)).or_default().push(p);
        }
        if family(p) == Some("skyline") {
            skyline.push(p);
        }
    }
    for files in by_name.values().filter(|files| files.len() > 1) {
        for (i, a) in files.iter().enumerate() {
            for b in files.iter().skip(i + 1) {
                if native_duplicate(a, b) {
                    entries.insert(format!(
                        "Nome de plugin repetido: {} e {}.",
                        a.display(),
                        b.display()
                    ));
                } else if resource(a) && resource(b) && key(a) != key(b) {
                    entries.insert(format!(
                        "Possível sobreposição de recurso: {} e {}.",
                        a.display(),
                        b.display()
                    ));
                }
            }
        }
    }
    if skyline.len() > 1 {
        entries.insert(
            "Mais de uma variante do Skyline está ativa. O autor orienta usar somente uma.".into(),
        );
    }
    warnings.extend(entries);
    Ok(Inventory { paths, warnings })
}

#[cfg(test)]
pub fn review(runner: &Runner, plan: &[File]) -> Result<Review> {
    review_skipping(runner, plan, &std::collections::HashSet::new())
}

pub fn review_skipping(runner: &Runner, plan: &[File], skip: &std::collections::HashSet<String>) -> Result<Review> {
    let blocked = library::destination_conflicts_skipping(runner, plan, skip)?;
    let paths: Vec<_> = plan
        .iter()
        .filter(|f| !inactive(&f.to))
        .map(|f| f.to.clone())
        .collect();
    let current = inventory(runner)?.paths;
    let mut warnings = BTreeSet::new();
    let plan_loader = package::loader_kind(&paths);
    if plan_loader == Some("VISE") && has_external_vicehook(runner) {
        warnings.insert("ViceHook oficial já está em mods/. O VISE traz a própria ponte ViceHook.dll e os dois podem coexistir: o ViceHook separado carrega antes e fica com o menu (F4) e os plugins; para scripts .luau use o ViceLuau.asi (ViceHook 0.17+) ou remova o ViceHook oficial.".into());
    }
    if plan_loader == Some("ViceHook") && runner.vise() {
        warnings.insert("O VISE já está instalado e traz sua própria ponte ViceHook.dll. O ViceHook oficial separado fica em mods/ e carrega antes da ponte; os dois coexistem, mas o menu e os plugins passam a ser do ViceHook. Para atualizar o VISE, desative antes o ViceHook oficial.".into());
    }
    warnings.extend(documented_pairs(&paths, &current));
    warnings.extend(documented_pairs(&paths, &paths));

    let mut by_name = BTreeMap::<String, Vec<&PathBuf>>::new();
    let mut skyline_count = 0;
    for p in current.iter().chain(&paths) {
        if package::is_native(p) || resource(p) {
            by_name.entry(name(p)).or_default().push(p);
        }
        skyline_count += usize::from(family(p) == Some("skyline"));
    }
    for file in &paths {
        if family(file) == Some("skyline") && skyline_count > 1 {
            warnings.insert(
                "Já há outra variante do Skyline no plano ou na instalação. Use somente uma."
                    .into(),
            );
        }
        if let Some(others) = by_name.get(&name(file)) {
            for other in others {
                if native_duplicate(file, other) {
                    warnings.insert(format!("Mesmo nome de plugin em locais diferentes: {} e {}. O Larp pode escolher só um.", file.display(), other.display()));
                } else if resource(file) && resource(other) && key(file) != key(other) {
                    warnings.insert(format!(
                        "Possível sobreposição de recurso: {} e {}.",
                        file.display(),
                        other.display()
                    ));
                }
            }
        }
    }
    let includes = |wanted: &str| paths.iter().any(|p| name(p) == wanted);
    if includes("vicejobsbank.asi") || paths.iter().any(|p| in_folder(p, "vicejobs")) {
        if !includes("vicejobsbank.asi") && !runner.engine.join("mods/ViceJobsBank.asi").is_file() {
            warnings.insert(
                "O ViceJobs precisa de ViceJobsBank.asi em mods para processar pagamentos.".into(),
            );
        }
        if !paths
            .iter()
            .any(|p| key(p) == "mods/scripts/vicejobs/main.lua")
            && !runner
                .engine
                .join("mods/scripts/vicejobs/main.lua")
                .is_file()
        {
            warnings.insert(
                "Falta mods/scripts/vicejobs/main.lua. Confira o ZIP interno do ViceJobs.".into(),
            );
        }
        warnings.insert("ViceJobs requer ViceHook 0.9.0+ e ViceMenu na mesma pasta mods do plugin. Reinicie o jogo após atualizar.".into());
    }
    if includes("vicedealerships.asi") || includes("fr-keep-launcher.asi") {
        warnings.insert("Confira VODKA e enable_overlay = true no vise.ini. ViceDealerships recomenda VISE 0.7.1+.".into());
    }
    if includes("nmvi.asi") || includes("brianmarina.asi") {
        warnings.insert("NMVI 0.2.0 requer ViceHook 0.3.2+ e recomenda VISE 0.7.1. Preserve client.ini, recipe.txt e o provedor VFS.".into());
    }
    if includes("calymenu.asi") {
        warnings.insert(
            "CalyMenu requer ViceHook 0.9.0+ e jogo 1.0.2.1. Preserve CalyMenu.ini.".into(),
        );
    }
    if includes("dynamicweatherseasons.asi") {
        warnings.insert("Confira se Dynamic Weather Fix está desativado no launcher.".into());
    }
    if includes("hdr-larp.addon64") || paths.iter().any(|p| name(p) == "larp-hdr.addon64") {
        warnings.insert("HDR Larp: se o launcher/fork já liga HDR (LARP_HDR=1) ou hdr_tonemap embutido, o add-on sai de cena; precisa de ReShade 6.8.0+ com add-ons.".into());
    }
    if paths.iter().any(|p| name(p) == "all-languages.asi")
        && paths.iter().any(|p| name(p) == "language_arabic.asi" || in_folder(p, "lang"))
    {
        warnings.insert("all-languages.asi e traduções (árabe, lituana, etc.) mexem em idioma/fontes: ative só uma por vez.".into());
    }
    if includes("realbrands.asi") && includes("realplaces.asi") {
        warnings.insert("Real Brands e Real Places usam a mesma engine de substituição de strings; possível sobreposição.".into());
    }
    if paths.iter().any(|p| name(p) == "controllericons.asi")
        && (includes("dxgi.dll") || runner.engine.join("dxgi.dll").is_file())
    {
        warnings.insert("Controller Icons e Menyoo DX12 ambos usam dxgi.dll: confira o encadeamento/backup do proxy existente.".into());
    }
    if includes("grooveanywhere.asi") {
        warnings.insert("GrooveAnywhere exige VISE 0.7.1 ou superior segundo o autor.".into());
    }
    if (includes("vi-dualsenseaudio.dll") || includes("vi-dualsenseoverlay.asi"))
        && !runner.standard_vodka()
    {
        warnings.insert("VI DualSense Audio foi testado pelo autor no Vodka. A rota de áudio pode não corresponder neste runner.".into());
    }
    if includes("rydemissionsbank.asi") || paths.iter().any(|p| in_folder(p, "ryde_missions")) {
        let paired = includes("vicehook.dll") && includes("vicemenu.asi");
        let target = runner.engine.join("mods");
        let runtime = runner.vice_menu_folders();
        if !paired && runtime.is_empty() {
            warnings.insert("MyRyde requer ViceHook 0.9.0+ e ViceMenu. Os dois arquivos do carregador não foram encontrados juntos.".into());
        } else if !paired && !runtime.contains(&target) {
            warnings.insert(format!("O MyRyde precisa ficar na mesma pasta mods que o ViceMenu. O ViceMenu foi encontrado em {}.", runtime[0].display()));
        }
        warnings.insert(
            "MyRyde: ative Lua mods no ViceMenu, entre num carro e buzine para ficar disponível."
                .into(),
        );
    }

    if paths
        .iter()
        .any(|p| package::extension(p) == "luau" && in_folder(p, "scripts"))
        && !runner.vise()
        && !includes("vise_core.dll")
    {
        warnings
            .insert("Arquivos Luau em scripts: o VISE não foi detectado nesta instalação.".into());
    }
    if paths.iter().any(|p| in_folder(p, "shvi"))
        && !runner.engine.join("shvi_core.dll").is_file()
        && !includes("shvi_core.dll")
        && !runner.vise()
    {
        warnings
            .insert("Pacote ScriptHook VI: nenhum carregador SHVI ou VISE foi encontrado.".into());
    }
    if paths
        .iter()
        .any(|p| package::is_addon(p) || in_folder(p, "reshade-shaders"))
        && !runner.engine.join("ReShade.ini").is_file()
    {
        warnings.insert(
            "Pacote ReShade: confira o runtime e o suporte a add-ons na pasta da engine.".into(),
        );
    }
    if paths.iter().any(|p| package::extension(p) == "rpf") {
        warnings.insert("O pacote contém RPF. A cópia não combina alterações internas de dois arquivos nem garante que o carregador o monte.".into());
    }
    if paths
        .iter()
        .any(|p| package::is_proxy(p) && p.iter().count() == 1)
    {
        warnings.insert("O pacote traz um proxy DLL para a pasta da engine. Confira qual carregador deve controlar esse arquivo.".into());
    }
    // Conflitos documentados nas fichas LC (catalogo-mods.md / CODEX.md).
    if includes("vicepeds.asi") {
        warnings.insert("VicePeds: NPCs no modo história; o autor alerta que pode chegar ao crash se misturado com outros mods de NPC/ped. Use em partida nova e desative se o jogo travar.".into());
    }
    if includes("vi_radio.asi") {
        warnings.insert("vi_radio.asi: use uma única versão/estação de rádio por vez (Radio Volume Control, Custom Radio, Our Radio e pacotes VISE substituem o mesmo arquivo).".into());
    }
    if includes("ifruit_store.dll") {
        warnings.insert("Há um ifruit_store.dll (iFruit Store/Menyoo Store/Doloresgotchi): use apenas um mod que fornece este arquivo.".into());
    }
    if includes("leonida_map.asi") || paths.iter().any(|p| in_folder(p, "leonida_map")) {
        warnings.insert("Leonida Map: evite ativar junto com Leonida Interactive Map; os dois alteram o mapa.".into());
    }
    if includes("vicehook.dll") && includes("kerosene.asi") && !includes("vicemenu.asi") {
        warnings.insert("Kerosene não executa Lua mods; para Lua (mods/scripts/<mod>/main.lua) é preciso ViceHook + ViceMenu na mesma pasta mods.".into());
    }
    if paths
        .iter()
        .any(|p| p.file_name() == Some(OsStr::new("brianmarina.asi")))
        && !runner.vicehook()
        && !includes("vicehook.dll")
    {
        warnings.insert("A Marina requer ViceHook. O DLL não foi encontrado em mods.".into());
    }
    Ok(Review {
        blocked,
        warnings: warnings.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{Destination, Package};

    #[test]
    fn review_reports_hard_conflicts_and_documented_overlaps() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("game/bin");
        for folder in ["plugins", "mods/stream/old", "scripts"] {
            fs::create_dir_all(bin.join(folder)).unwrap();
        }
        for path in [
            "larp.exe",
            "xinput1_4.dll",
            "plugins/Example.asi",
            "scripts/agiis_euphoria.luau",
            "mods/stream/old/shared.zmap",
        ] {
            fs::write(bin.join(path), b"fixture").unwrap();
        }
        let runner = Runner::open(&bin).unwrap();
        let package = temp.path().join("pack");
        fs::create_dir_all(package.join("mods/stream/new")).unwrap();
        for path in [
            "xinput1_4.dll",
            "mods/example.asi",
            "mods/GoreVI.asi",
            "mods/stream/new/shared.zmap",
        ] {
            fs::write(package.join(path), b"test package").unwrap();
        }
        let package = Package::open(&package).unwrap();
        let plan = package.plan(Destination::Auto, true).unwrap();
        let review = review(&runner, &plan).unwrap();
        assert!(
            review
                .blocked
                .iter()
                .any(|message| message.contains("xinput1_4.dll"))
        );
        assert!(
            review
                .warnings
                .iter()
                .any(|message| message.contains("Mesmo nome de plugin"))
        );
        assert!(
            review
                .warnings
                .iter()
                .any(|message| message.contains("Euphoria e GoreVI"))
        );
        assert!(
            review
                .warnings
                .iter()
                .any(|message| message.contains("shared.zmap"))
        );
        assert_eq!(fs::read(bin.join("xinput1_4.dll")).unwrap(), b"fixture");
        fs::write(bin.join("mods/GoreVI.asi"), b"fixture").unwrap();
        let existing = inventory(&runner).unwrap();
        assert!(
            existing
                .warnings
                .iter()
                .any(|warning| warning.contains("Euphoria e GoreVI"))
        );
    }

    #[test]
    fn specialized_packages_are_not_treated_as_simple_copies() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("larp.exe"), []).unwrap();
        let runner = Runner::open(t.path()).unwrap();
        for name in ["vicerpf-mod.json", "SGTA50000"] {
            let plan = [File {
                from: t.path().join(name),
                to: Path::new("mods").join(name),
            }];
            assert_eq!(review(&runner, &plan).unwrap().blocked.len(), 1);
        }
    }
}

#[cfg(test)]
mod loader_takeover_tests {
    use super::*;
    use crate::package::{Destination, Package};
    use std::collections::HashSet;

    #[test]
    fn vise_bundle_installed_over_existing_profiles_and_vise_ini_is_not_blocked() {
        library::set_loader_replacement(true);
        // Cenário real: runner com ViceHook 0.14.2 em mods/ e restos de um VISE 0.5.2
        // (profiles/*.json + vise.ini) fora de registro; bundle oficial VISE 0.7.1 predado.
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("vodka/bin");
        for folder in ["mods", "plugins", "profiles"] {
            fs::create_dir_all(bin.join(folder)).unwrap();
        }
        for path in [
            "vodka.exe",
            "vise.ini",
            "profiles/1.0.2.1.json",
            "profiles/natives.1.0.2.1.json",
            "mods/ViceHook.dll",
            "mods/ViceMenu.asi",
        ] {
            fs::write(bin.join(path), b"existing").unwrap();
        }
        let runner = Runner::open(&bin).unwrap();
        let pack = temp.path().join("pack");
        for path in [
            "vise.ini",
            "vise_core.dll",
            "xinput1_4.dll",
            "ViceHook.dll",
            "profiles/1.0.2.1.json",
            "profiles/natives.1.0.2.1.json",
            "plugins/vise-menu.asi",
            "plugins/vise-luau.asi",
            "mods/readme.txt",
        ] {
            let p = pack.join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"new").unwrap();
        }
        let package = Package::open(&pack).unwrap();
        let plan = package.plan(Destination::Auto, runner.vise()).unwrap();
        let active: Vec<_> = plan.iter().map(|f| f.to.clone()).collect();
        // Nada de "Destino ocupado" para os arquivos do carregador.
        let blocked = library::destination_conflicts_skipping(&runner, &plan, &HashSet::new()).unwrap();
        assert!(blocked.is_empty(), "bloqueios inesperados: {blocked:?}");
        // O plano continua com todos os arquivos (inclusive vise.ini e profiles).
        assert_eq!(package::loader_kind(&active), Some("VISE"));
        assert!(plan.iter().any(|f| f.to == Path::new("vise.ini")));
        assert!(plan.iter().any(|f| f.to == Path::new("profiles/1.0.2.1.json")));
    }

    #[test]
    fn a_regular_mod_cannot_overwrite_loader_files() {
        // Um mod comum que traz vise.ini ou profiles continua bloqueado.
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("vodka/bin");
        fs::create_dir_all(bin.join("mods")).unwrap();
        for path in ["vodka.exe", "vise.ini", "profiles/1.0.2.1.json"] {
            let p = bin.join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"existing").unwrap();
        }
        let runner = Runner::open(&bin).unwrap();
        let pack = temp.path().join("pack");
        fs::create_dir_all(pack.join("mods")).unwrap();
        fs::create_dir_all(pack.join("profiles")).unwrap();
        fs::write(pack.join("mods/CoolMod.asi"), b"mod").unwrap();
        fs::write(pack.join("vise.ini"), b"hijack").unwrap();
        fs::write(pack.join("profiles/1.0.2.1.json"), b"hijack").unwrap();
        let package = Package::open(&pack).unwrap();
        let plan = package.plan(Destination::Auto, runner.vise()).unwrap();
        let blocked = library::destination_conflicts_skipping(&runner, &plan, &HashSet::new()).unwrap();
        assert!(blocked.iter().any(|m| m.contains("vise.ini")), "{blocked:?}");
    }
}
