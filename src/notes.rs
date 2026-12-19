//! Leitura do texto de instalação ("Installation") colado pelo usuário ou
//! encontrado em README/INSTALL do pacote.
//!
//! O autor do mod quase sempre diz a pasta correta no texto ("copy X.asi into
//! your mods folder next to ViceHook.dll", "colocar em plugins/", "vai para
//! scripts/"). O gerenciador usa isso para sugerir o destino na prévia — é o
//! mesmo tipo de regra que o catálogo tem na coluna `destinos`.

use crate::package::{self, Destination};
use std::path::{Path, PathBuf};

/// Vêm de texto de instalação (README/INSTALL do pacote) ou da caixa "Installation".
#[derive(Clone, Default)]
pub struct Notes {
    /// Texto original (tutorial de instalação).
    pub text: String,
    /// Destino sugerido em caixa alta ("PLUGINS", "MODS", ...).
    pub destination: Option<Destination>,
    /// Explicação curta da sugestão (ex.: "pasta 'mods' citada no texto").
    pub reason: Option<String>,
    /// Observações do texto (dependências citadas, avisos).
    pub hints: Vec<String>,
    /// Pastas de destino sugeridas individualmente (ex.: "plugins", "mods").
    pub folders: Vec<&'static str>,
}

fn mentions(text: &str, words: &[&str]) -> bool {
    let lower = text.to_ascii_lowercase();
    words.iter().any(|w| lower.contains(w))
}

fn word_in(text: &str, needle: &str) -> bool {
    text.contains(needle.to_ascii_lowercase().as_str())
}

/// Extrai sugestões de texto livre de instruções.
///
/// Regras (em ordem de prioridade, porque um README cita outras pastas de
/// passagem, ex.: "delete the old copy from plugins/ first"):
/// 1. "next to ViceHook.dll" / "ao lado do ViceHook" -> mods
/// 2. "copy ... into your plugins folder" / "pasta plugins" -> plugins
/// 3. "scripts folder" / "pasta scripts" (Luau) -> scripts
/// 4. "shvi\plugins" / "shvi" -> shvi
/// 5. "mods folder" / "pasta mods" -> mods
/// 6. Senão, pela extensão do arquivo principal citado: `.asi` -> plugins se o
///    texto fala de VISE e ViceHook não é o carregador citado; `.luau` -> scripts;
///    `.lua` -> mods/scripts; `.dll` -> mods.
///
/// Retorna o destino de "arquivos sem pasta definida" (o combo da prévia) e as
/// notas para exibir. `files` é o plano já calculado — usado para o fallback por
/// extensão. `has_vise` reflete a instalação atual.
pub fn interpret(text: &str, files: &[PathBuf], has_vise: bool) -> Notes {
    let mut notes = Notes {
        text: text.trim().to_owned(),
        ..Default::default()
    };
    let text = notes.text.clone();
    if text.is_empty() {
        return notes;
    }
    let lower = text.to_lowercase();
    let files_have = |ext: &str| files.iter().any(|p| package::extension(p) == ext);

    // Dependências citadas no texto.
    if mentions(&lower, &["vicehook"]) {
        notes
            .hints
            .push("O texto cita ViceHook: confirme se o ViceHook (ViceHook.dll + ViceMenu.asi) está instalado.".into());
    }
    if mentions(&lower, &["vise", "vise_core", "vise.ini"]) && !mentions(&lower, &["vicehook"]) {
        notes
            .hints
            .push("O texto cita VISE: o mod depende do VISE (vise_core.dll + xinput1_4.dll).".into());
    }
    if mentions(&lower, &["kerosene"]) {
        notes
            .hints
            .push("O texto cita Kerosene: é um addon/plugin do Kerosene.".into());
    }
    if mentions(&lower, &["reshade"]) {
        notes
            .hints
            .push("O texto cita ReShade: o arquivo vai ao lado do exe do jogo (bin/).".into());
    }

    let next_to_hook = word_in(&lower, "vicehook.dll")
        && mentions(&lower, &["next to", "ao lado", "same folder", "mesma pasta", "junto"]);
    let plugins=folder_mention(&lower, "plugins") || mentions(&lower, &["plugins folder", "pasta plugins", "em plugins", "to plugins"]);
    let mods_folder = folder_mention(&lower, "mods") || mentions(&lower, &["mods folder", "pasta mods", "em mods", "to mods"]);
    let scripts_folder = folder_mention(&lower, "scripts") || mentions(&lower, &["scripts folder", "pasta scripts", "em scripts", "to scripts"]);
    let shvi_folder = folder_mention(&lower, "shvi");
    let mods_scripts = lower.contains("mods/scripts") || lower.contains("mods\\scripts") || lower.contains("scripts/<") || lower.contains("scripts\\<");

    if mods_scripts {
        notes.destination = Some(Destination::Auto);
        notes.reason = Some("O texto indica mods/scripts/<mod> (mod Lua do ViceMenu).".into());
        notes.folders = vec!["mods/scripts"];
    } else if shvi_folder {
        notes.destination = Some(Destination::Auto);
        notes.reason = Some("O texto indica a pasta shvi (plugin do ScriptHook VI).".into());
        notes.folders = vec!["shvi"];
    } else if next_to_hook || mods_folder {
        notes.destination = Some(Destination::Mods);
        notes.reason = Some(if next_to_hook {
            "O texto manda copiar para a pasta 'mods', ao lado do ViceHook.dll.".into()
        } else {
            "O texto cita a pasta 'mods'.".into()
        });
        notes.folders = vec!["mods"];
    } else if plugins {
        notes.destination = Some(Destination::Plugins);
        notes.reason = Some("O texto cita a pasta 'plugins'.".into());
        notes.folders = vec!["plugins"];
    } else if scripts_folder {
        notes.destination = Some(Destination::Scripts);
        notes.reason = Some("O texto cita a pasta 'scripts'.".into());
        notes.folders = vec!["scripts"];
    } else if files_have("luau") {
        notes.destination = Some(Destination::Scripts);
        notes.reason = Some("Arquivo .luau presente: a pasta padrão é scripts.".into());
    } else if files_have("lua") {
        notes.reason = Some("Arquivo .lua: idealmente mods/scripts/<mod> (ViceMenu).".into());
    } else if files_have("asi") || files_have("dll") {
        let vise_only = mentions(&lower, &["vise"]) && !mentions(&lower, &["vicehook"]);
        if files_have("asi") && has_vise && vise_only {
            notes.destination = Some(Destination::Plugins);
            notes.reason = Some("Arquivo .asi e texto cita VISE: plugins.".into());
        } else {
            notes.destination = Some(Destination::Mods);
            notes.reason = Some("Arquivo .asi/.dll sem pasta citada: mods.".into());
        }
    }

    notes
}

fn folder_mention(lower: &str, folder: &str) -> bool {
    // "plugins/" ou "plugins\" em qualquer lugar após uma palavra de colocação
    let p = format!("{folder}/");
    let b = format!("{folder}\\");
    if lower.contains(&p) || lower.contains(&b) {
        return true;
    }
    false
}

/// Lê README/INSTALL/TUTORIAL (txt/md) na raiz do pacote e tenta extrair o texto
/// de instalação: primeiro a seção "Installation"/"Instalação"; se não houver,
/// o arquivo curto inteiro (até 8 KB) para os primeiros arquivos de texto.
pub fn from_package(package: &package::Package, has_vise: bool) -> (Notes, Option<String>) {
    let Some((text, source)) = read_install_notes(package) else {
        return (Notes::default(), None);
    };
    let files = collect_plan_paths(package, has_vise);
    let mut notes = interpret(&text, &files, has_vise);
    notes.text = text;
    (notes, source)
}

/// Junta o caminho de destino dos arquivos que o pacote produziria (sem
/// dependência de Runner). Usado só para o fallback por extensão.
fn collect_plan_paths(package: &package::Package, has_vise: bool) -> Vec<std::path::PathBuf> {
    match package.plan(Destination::Auto, has_vise) {
        Ok(plan) => plan.into_iter().map(|f| f.to).collect(),
        Err(_) => Vec::new(),
    }
}

fn read_install_notes(package: &package::Package) -> Option<(String, Option<String>)> {
    let candidates: Vec<_> = [
        "README.md",
        "README.txt",
        "README",
        "INSTALL.md",
        "INSTALL.txt",
        "INSTALL",
        "Installation.md",
        "Installation.txt",
        "install.txt",
        "readme.txt",
        "readme.md",
        "tutorial.txt",
    ]
    .iter()
    .map(|name| package.payload_file(Path::new(name)))
    .filter_map(|r| r.ok())
    .collect();
    let files: Vec<_> = candidates
        .iter()
        .filter(|p| p.is_file() && p.metadata().map(|m| m.len() <= 128 * 1024).unwrap_or(false))
        .collect();
    let mut all = String::new();
    let mut used = Vec::new();
    for path in &files {
        if let Ok(bytes) = std::fs::read(path) {
            let text = String::from_utf8_lossy(&bytes);
            all.push_str(&text);
            all.push('\n');
            if let Some(name) = path.file_name() {
                used.push(name.to_string_lossy().into_owned());
            }
        }
    }
    let trimmed = extract_section(&all).unwrap_or(all);
    // Limita o texto exibido.
    let mut text: String = trimmed.trim().chars().take(8 * 1024).collect();
    if text.trim().is_empty() {
        return None;
    }
    // remove linhas de marcação markdown
    text = text
        .lines()
        .map(|l| l.trim_start_matches('#').trim_start_matches(['-', '*', '>']).trim().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    Some((text, (!used.is_empty()).then(|| used.join(" + "))))
}

/// Isola a seção "Installation"/"Instalação" de um README combinado.
/// Mantém linhas até o próximo cabeçalho markdown.
fn extract_section(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().position(|l| {
        let l = l.trim().to_lowercase();
        let bare = l.trim_start_matches('#').trim();
        bare.starts_with("installation")
            || bare.starts_with("instalação")
            || bare.starts_with("instalacao")
            || bare.starts_with("install instructions")
            || bare.starts_with("how to install")
            || bare.starts_with("como instalar")
            || bare.starts_with("install:")
    })?;
    let heading_level = lines[start].trim().chars().take_while(|c| *c == '#').count();
    let mut out = Vec::new();
    for line in lines.iter().skip(start + 1) {
        let t = line.trim();
        if t.starts_with('#') {
            let level = t.chars().take_while(|c| *c == '#').count();
            if level <= heading_level.max(1) {
                break;
            }
        }
        out.push(*line);
    }
    let s = out.join("\n");
    (!s.trim().is_empty()).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_destination_from_installation_text() {
        let text = "Installation:\n\nInstall ViceHook if it is not already installed.\nOpen the ZIP archive and copy QuickArsenal.asi into your mods folder next to ViceHook.dll.\nLaunch the game, enter story mode on foot, and press U.\n\nUpdating:";
        let notes = interpret(text, &[PathBuf::from("plugins/QuickArsenal.asi")], true);
        assert_eq!(notes.destination, Some(Destination::Mods));
        assert!(notes.reason.unwrap().contains("mods"));
        assert!(notes.hints.iter().any(|h| h.contains("ViceHook")));

        let plugins = "Copy the .asi into the plugins folder.\nThis plugin requires VISE.";
        let notes = interpret(plugins, &[PathBuf::from("plugins/Foo.asi")], true);
        assert_eq!(notes.destination, Some(Destination::Plugins));

        let luau = "Put the script in the scripts folder (VISE Luau).";
        let notes = interpret(luau, &[PathBuf::from("scripts/foo.luau")], true);
        assert_eq!(notes.destination, Some(Destination::Scripts));

        let lua = "Place the folder inside mods/scripts/my_mod";
        let notes = interpret(lua, &[PathBuf::from("mods/scripts/my_mod/main.lua")], true);
        assert_eq!(notes.destination, Some(Destination::Auto));
        assert!(notes.reason.unwrap().contains("mods/scripts"));
    }

    #[test]
    fn extracts_markdown_installation_section() {
        let md = "# My Mod\n\nA cool mod.\n\n## Installation\n\nCopy Foo.asi into your mods folder next to ViceHook.dll.\n\n## Controls\n\nPress U.";
        let section = extract_section(md).unwrap();
        assert!(section.contains("Foo.asi"));
        assert!(!section.contains("Press U"));
    }
}
