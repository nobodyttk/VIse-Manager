//! Família de carregador de um mod (VISE ou ViceHook) e onde os arquivos
//! deveriam ficar segundo a convenção dessa família.
//!
//! Convenções (repositórios oficiais, dez/2026):
//! - **VISE** (`letilav0/VISE`): `.asi` em `plugins/`, `.luau` em `scripts/`
//!   (`ViceLuau.asi` é uma ponte do ViceHook), overrides de dados em `mods/`.
//!   Núcleo: `vise_core.dll` + proxy `xinput1_4.dll` na pasta do runner.
//! - **ViceHook** (`0x000NULL/vicehook`): tudo na pasta `mods/` ao lado do
//!   `ViceHook.dll` — `.asi` (plugins ViceHook), `scripts/<mod>/main.lua`
//!   (Lua 5.4 do ViceMenu), pastas próprias dos mods. ViceMenu = `ViceMenu.asi`
//!   (ou Kerosene.asi).
//! - As duas famílias coexistem (o VISE traz uma ponte `ViceHook.dll`). Quem
//!   decide o destino é o texto do autor, os arquivos do pacote e o carregador
//!   instalado — nunca um único umbral.

use std::path::{Path, PathBuf};

use crate::package::{self, Destination};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Vise,
    ViceHook,
}

impl Family {
    pub fn label(self) -> &'static str {
        match self {
            Self::Vise => "VISE",
            Self::ViceHook => "ViceHook",
        }
    }
}

/// Resultado da detecção: família (ou nenhuma quando o empate não é decisivo)
/// e as pistas que levaram até ela, para mostrar na revisão.
#[derive(Clone, Debug, Default)]
pub struct Detection {
    pub family: Option<Family>,
    pub reasons: Vec<String>,
}

/// Sinais disponíveis para detectar a família.
pub struct Signals<'a> {
    /// Texto de instalação (README/INSTALL do pacote, ou a caixa colada).
    pub text: &'a str,
    /// Caminhos do plano (relativos à engine) que o autor definiu.
    pub files: &'a [PathBuf],
    /// Nome original do pacote (ZIP/pasta) para a pista do nome.
    pub package_name: &'a str,
    /// Dependências da ficha do catálogo, quando reconhecida.
    pub catalog_deps: &'a str,
    /// A instalação atual já tem VISE?
    pub runner_vise: bool,
    /// A instalação atual já tem ViceHook + menu?
    pub runner_vicehook: bool,
}

/// Texto em minúsculas e sem acentos, para comparar palavras com segurança.
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        out.push(match c {
            'á' | 'à' | 'ã' | 'â' | 'ä' | 'Á' | 'À' | 'Ã' | 'Â' | 'Ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
            'ó' | 'ò' | 'õ' | 'ô' | 'ö' | 'Ó' | 'Ò' | 'Õ' | 'Ô' | 'Ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            'ñ' | 'Ñ' => 'n',
            other => other.to_ascii_lowercase(),
        });
    }
    out
}

/// A palavra aparece no texto **como exigência**? Ignora menções negadas ou
/// opcionais ("não precisa de VISE", "VISE opcional", "sem VISE") para não
/// confundir um mod que só dispença o carregador com um mod que o exige.
pub fn requires(text: &str, keyword: &str) -> bool {
    let chars: Vec<char> = plain(text).chars().collect();
    let kw: Vec<char> = plain(keyword).chars().collect();
    if kw.is_empty() || chars.len() < kw.len() {
        return false;
    }
    let negations = [
        "nao precisa",
        "nao exige",
        "nao requer",
        "nao e necessario",
        "nao necessario",
        "nao e obrigatorio",
        "nao obrigatorio",
        "nao e exigido",
        "nao exigido",
        "opcional",
        "dispens",
        "sem ",
    ];
    for i in 0..=chars.len() - kw.len() {
        if chars[i..i + kw.len()] != kw[..] {
            continue;
        }
        // Só conta a palavra isolada ("vise" não pode ser parte de "visehook").
        if i > 0 && (chars[i - 1].is_ascii_alphanumeric() || chars[i - 1] == '_') {
            continue;
        }
        let end = i + kw.len();
        if end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
            continue;
        }
        let from = i.saturating_sub(46);
        let to = (end + 34).min(chars.len());
        // O contexto imediato (antes e depois) decide se a menção é negada:
        // "não precisa de VISE", "sem VISE", "VISE opcional", "VISE não é necessário".
        let before: String = chars[from..i].iter().collect();
        let after: String = chars[end..to].iter().collect();
        let be = before.trim_end();
        let as_ = after.trim_start();
        let negated = negations.iter().any(|n| {
            let n = n.trim();
            before.contains(n) || be.ends_with(n) || after.contains(n) || as_.starts_with(n)
        });
        let compatibility = ["compativel com", "compatibilidade com", "compatible with"]
            .iter()
            .any(|phrase| be.ends_with(phrase));
        if !negated && !compatibility {
            return true;
        }
    }
    false
}

/// Detecta a família do mod. Pontuação com pesos: um `.asi` solto não decide
/// sozinho; texto do autor e núcleo/estrutura pesam mais; o carregador
/// instalado é só desempate.
pub fn detect(s: &Signals) -> Detection {
    let lower = s.text.to_lowercase();
    let text = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    let mut vise = 0i32;
    let mut hook = 0i32;
    let mut reasons = Vec::new();

    // 1) Texto de instalação.
    let hook_word = requires(&lower, "vicehook") || requires(&lower, "vicemenu") || requires(&lower, "kerosene");
    let vise_word = text(&["vise_core", "vise.ini", "vise-bundle", "vise-luau", "vise menu."])
        || requires(&lower, "vise");
    if hook_word {
        hook += 3;
        reasons.push("O texto de instalação cita ViceHook/ViceMenu/Kerosene.".to_owned());
    }
    if vise_word {
        vise += 3;
        reasons.push("O texto de instalação cita VISE.".to_owned());
    }
    if text(&["plugins folder", "plugins/", "pasta plugins", "em plugins", "into plugins"]) {
        vise += 2;
        reasons.push("O texto manda copiar para a pasta 'plugins' (VISE).".to_owned());
    }
    if text(&["mods folder", "pasta mods", "em mods", "ao lado do vicehook", "next to vicehook"]) {
        hook += 2;
        reasons.push("O texto manda copiar para a pasta 'mods' (ViceHook).".to_owned());
    }
    if text(&["scripts folder", "pasta scripts", "em scripts"]) {
        vise += 2;
        reasons.push("O texto manda copiar para a pasta 'scripts' (Luau do VISE).".to_owned());
    }

    // 2) Arquivos do pacote.
    let has = |name: &str| {
        s.files
            .iter()
            .any(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
    };
    let count = |ext: &str| s.files.iter().filter(|p| package::extension(p) == ext).count();
    if has("vise_core.dll")
        || has("vise-luau.asi")
        || has("vise-menu.asi")
        || s.files.iter().any(|p| p.starts_with("profiles"))
    {
        vise += 4;
        reasons.push("O pacote traz arquivos do núcleo do VISE (vise_core.dll/VISE Luau).".to_owned());
    }
    if has("ViceHook.dll")
        || has("ViceMenu.asi")
        || has("ViceMenu.ini")
        || has("ViceLua.asi")
        || has("ViceLuau.asi")
    {
        hook += 4;
        reasons.push("O pacote traz arquivos do ViceHook (ViceHook.dll/ViceMenu.asi).".to_owned());
    }
    if has("Kerosene.asi") {
        hook += 3;
        reasons.push("O pacote traz Kerosene.asi (o menu do ViceHook).".to_owned());
    }
    let has_top = |name: &str| {
        s.files.iter().any(|p| {
            p.iter()
                .next()
                .is_some_and(|c| c.eq_ignore_ascii_case(name))
        })
    };
    if has_top("plugins") {
        vise += 2;
        reasons.push("O pacote já vem com pasta 'plugins/' (VISE).".to_owned());
    }
    if has_top("mods") {
        hook += 2;
        reasons.push("O pacote já vem com pasta 'mods/' (ViceHook).".to_owned());
    }
    let meta_lua = s.files.iter().any(|p| {
        let parts: Vec<String> = p
            .iter()
            .map(|c| c.to_string_lossy().to_ascii_lowercase())
            .collect();
        parts.len() >= 3 && parts[0] == "mods" && parts[1] == "scripts"
    });
    if has_top("scripts") && count("lua") > 0 && !meta_lua {
        hook += 2;
        reasons.push("O pacote já vem com pasta 'scripts/' para .lua (mods Lua do ViceMenu).".to_owned());
    }
    if has_top("scripts") && count("luau") > 0 {
        vise += 2;
        reasons.push("O pacote já vem com pasta 'scripts/' para .luau (VISE).".to_owned());
    }

    // 3) Nome do pacote.
    let name = s.package_name.to_lowercase();
    if name.contains("vise") && !name.contains("visehook") {
        vise += 1;
        reasons.push("O nome do pacote cita VISE.".to_owned());
    }
    if name.contains("vicehook") || name.contains("vicemenu") || name.contains("kerosene") {
        hook += 1;
        reasons.push("O nome do pacote cita ViceHook/ViceMenu/Kerosene.".to_owned());
    }

    // 4) Ficha do catálogo.
    let deps = s.catalog_deps.to_lowercase();
    let dep_vise = requires(&deps, "vise");
    let dep_hook = requires(&deps, "vicehook") || requires(&deps, "kerosene");
    if dep_vise && !dep_hook {
        vise += 3;
        reasons.push("A ficha do catálogo declara VISE.".to_owned());
    }
    if dep_hook {
        hook += 3;
        reasons.push("A ficha do catálogo declara ViceHook/Kerosene.".to_owned());
    }

    // 5) Carregador instalado: só desempate, e somente quando a ficha não sabe
    // dizer (mods de s21 CarLoader/ScriptHook/outros usam mods/ sem VISE/ViceHook).
    if vise == hook && s.catalog_deps.trim().is_empty() {
        if s.runner_vise && !s.runner_vicehook {
            vise += 1;
            reasons.push("A instalação tem VISE ativo.".to_owned());
        } else if s.runner_vicehook && !s.runner_vise {
            hook += 1;
            reasons.push("A instalação tem ViceHook ativo.".to_owned());
        }
    }

    let family = if vise > hook {
        Some(Family::Vise)
    } else if hook > vise {
        Some(Family::ViceHook)
    } else {
        None
    };
    Detection { family, reasons }
}

/// Arquivo fora da pasta convencional da família.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Misplaced {
    pub path: PathBuf,
    pub expected: &'static str,
}

/// Diz se cada arquivo está na pasta convencional da família e, se não, onde
/// deveria estar. Considera só arquivos de código (`.asi`, `.luau`, `.lua`).
pub fn misplaced(files: &[PathBuf], family: Family) -> Vec<Misplaced> {
    let mut out = Vec::new();
    for path in files {
        let parts: Vec<String> = path
            .iter()
            .map(|c| c.to_string_lossy().to_ascii_lowercase())
            .collect();
        let Some(_name) = parts.last() else { continue };
        if package::is_document(path) || parts.iter().any(|p| p == "disabled") {
            continue;
        }
        let ext = package::extension(path);
        let top = parts[0].as_str();
        let meta_lua = parts.len() >= 3 && top == "mods" && parts[1] == "scripts";
        let expected = match family {
            Family::Vise => match ext.as_str() {
                "asi" if top != "plugins" => Some("plugins/"),
                "luau" if top != "scripts" => Some("scripts/"),
                "lua" if !meta_lua => Some("mods/scripts/<mod>/"),
                _ => None,
            },
            Family::ViceHook => match ext.as_str() {
                "asi" if top == "plugins" => Some("mods/"),
                "asi" if top != "mods" => Some("mods/"),
                // ViceHook >= 0.17 roda .luau em scripts/ (ViceLuau.asi), mas o
                // padrão continua scripts/; o resto vai para mods/.
                "luau" if top != "scripts" => Some("scripts/"),
                "lua" if !meta_lua && top != "mods" => Some("mods/scripts/<mod>/"),
                _ => None,
            },
        };
        if let Some(expected) = expected {
            out.push(Misplaced {
                path: path.clone(),
                expected,
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out.dedup_by(|a, b| a.path == b.path);
    out
}

/// Destino que a família prefere para um arquivo solto na raiz (sem pasta).
/// Devolve `None` quando a convenção não define (ex.: `.ini` fica ao lado).
pub fn loose_destination(file: &Path, family: Family) -> Option<Destination> {
    match (package::extension(file).as_str(), family) {
        ("asi", Family::Vise) => Some(Destination::Plugins),
        ("asi", Family::ViceHook) => Some(Destination::Mods),
        ("luau", Family::Vise) => Some(Destination::Scripts),
        ("luau", Family::ViceHook) => Some(Destination::Scripts),
        ("lua", _) => Some(Destination::Mods),
        ("dll", Family::Vise) => Some(Destination::Plugins),
        ("dll", Family::ViceHook) => Some(Destination::Mods),
        _ => None,
    }
}

/// Carregadores presentes na instalação: `(VISE ativo, ViceHook + menu)`.
pub fn installed(runner: &crate::library::Runner) -> (bool, bool) {
    let vise = runner.vise();
    let hook = runner.has_vicehook_runtime();
    (vise, hook)
}

/// Dependências do catálogo (ou vazio quando o pacote não foi reconhecido).
pub fn catalog_deps(package: &package::Package) -> &str {
    package
        .catalog
        .as_ref()
        .map(|e| e.dependencias.as_str())
        .unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signals<'a>(
        text: &'a str,
        files: &'a [PathBuf],
        name: &'a str,
        deps: &'a str,
    ) -> Signals<'a> {
        Signals {
            text,
            files,
            package_name: name,
            catalog_deps: deps,
            runner_vise: false,
            runner_vicehook: false,
        }
    }

    #[test]
    fn family_from_readme_text() {
        let d = detect(&signals(
            "Copy Foo.asi into your mods folder next to ViceHook.dll.",
            &[PathBuf::from("mods/Foo.asi")],
            "Foo-v1.0.zip",
            "",
        ));
        assert_eq!(d.family, Some(Family::ViceHook), "{d:?}");
        let d = detect(&signals(
            "Copy Bar.asi into the plugins folder. Requires VISE.",
            &[PathBuf::from("plugins/Bar.asi")],
            "",
            "",
        ));
        assert_eq!(d.family, Some(Family::Vise), "{d:?}");
        let d = detect(&signals(
            "Put the script in the scripts folder (VISE Luau).",
            &[PathBuf::from("scripts/foo.luau")],
            "",
            "",
        ));
        assert_eq!(d.family, Some(Family::Vise), "{d:?}");
    }

    #[test]
    fn family_from_package_layout_and_zip_name() {
        let d = detect(&signals("", &[PathBuf::from("plugins/Mod.asi")], "", ""));
        assert_eq!(d.family, Some(Family::Vise));
        let d = detect(&signals("", &[PathBuf::from("mods/Mod.asi")], "", ""));
        assert_eq!(d.family, Some(Family::ViceHook));
        let d = detect(&signals("", &[PathBuf::from("Mod.asi")], "VISE-Mod-v2", ""));
        assert_eq!(d.family, Some(Family::Vise));
        let d = detect(&signals("", &[PathBuf::from("Mod.asi")], "ViceHook-Pack", ""));
        assert_eq!(d.family, Some(Family::ViceHook));
    }

    #[test]
    fn family_from_catalog_dependencies_and_runner_tiebreak() {
        let d = detect(&signals(
            "copy the file",
            &[PathBuf::from("Mod.asi")],
            "pack",
            "VISE 0.5.0 ou mais recente",
        ));
        assert_eq!(d.family, Some(Family::Vise), "{d:?}");
        let d = detect(&signals(
            "copy the file",
            &[PathBuf::from("Mod.asi")],
            "pack",
            "ViceHook 0.9.0+ (se usa ViceMenu, já tem)",
        ));
        assert_eq!(d.family, Some(Family::ViceHook), "{d:?}");
        // Sem pista de texto/arquivos/ficha: desempata pelo carregador instalado.
        let files = [PathBuf::from("Mod.asi")];
        let mut s = signals("copy the file", &files, "pack", "");
        s.runner_vise = true;
        assert_eq!(detect(&s).family, Some(Family::Vise));
        let mut s = signals("copy the file", &files, "pack", "");
        s.runner_vicehook = true;
        assert_eq!(detect(&s).family, Some(Family::ViceHook));
    }

    #[test]
    fn mixed_package_with_both_loaders_prefers_text() {
        // Pacote que traz ViceHook + mod: o texto manda copiar para mods/.
        let d = detect(&signals(
            "copy the mods folder contents to mods next to ViceHook.dll",
            &[
                PathBuf::from("mods/ViceHook.dll"),
                PathBuf::from("mods/MyMod.asi"),
            ],
            "MyMod",
            "",
        ));
        assert_eq!(d.family, Some(Family::ViceHook), "{d:?}");
    }

    #[test]
    fn misplaced_asi_and_luau() {
        let files = vec![
            PathBuf::from("mods/X.asi"),
            PathBuf::from("plugins/X.asi"),
            PathBuf::from("plugins/Y.luau"),
            PathBuf::from("mods/Z.lua"),
            PathBuf::from("mods/scripts/Mini/main.lua"),
            PathBuf::from("plugins/readme.txt"),
        ];
        let vise = misplaced(&files, Family::Vise);
        assert!(vise.iter().any(|m| m.path == Path::new("mods/X.asi") && m.expected == "plugins/"));
        assert!(vise.iter().any(|m| m.path == Path::new("plugins/Y.luau") && m.expected == "scripts/"));
        assert!(!vise.iter().any(|m| m.path.ends_with("main.lua")), "{vise:?}");
        let hook = misplaced(&files, Family::ViceHook);
        assert!(hook.iter().any(|m| m.path == Path::new("plugins/X.asi") && m.expected == "mods/"));
        assert!(!hook.iter().any(|m| m.path == Path::new("mods/X.asi")));
        // `mods/scripts/Mini/main.lua` é o layout Lua do ViceMenu: fica.
        assert!(!hook.iter().any(|m| m.path.ends_with("main.lua")), "{hook:?}");
        // Documentação nunca é "errada".
        assert!(!hook.iter().any(|m| m.path.ends_with("readme.txt")));
    }

    #[test]
    fn loose_destination_follows_family() {
        assert_eq!(loose_destination(Path::new("Mod.asi"), Family::Vise), Some(Destination::Plugins));
        assert_eq!(loose_destination(Path::new("Mod.asi"), Family::ViceHook), Some(Destination::Mods));
        assert_eq!(loose_destination(Path::new("Mod.luau"), Family::Vise), Some(Destination::Scripts));
        assert_eq!(loose_destination(Path::new("Mod.ini"), Family::Vise), None);
    }

    #[test]
    fn negated_or_optional_loader_mentions_do_not_count_as_requirement() {
        assert!(requires("VISE 0.9.5 ou mais recente; build 1.0.2.1", "vise"));
        assert!(!requires("s21 Carloader; VODKA; Menyoo; não precisa de VISE.", "vise"));
        assert!(!requires("VODKA ou LarpMoreBetter; Menyoo para spawn; VISE não necessário.", "vise"));
        assert!(!requires("VODKA v0.8.1+; LARP; VISE opcional (autosave em-engine).", "vise"));
        assert!(!requires("sem VISE funciona em modo reduzido.", "vise"));
        assert!(requires("(opcional) copie o arquivo. Para o script depende de VISE instalado.", "vise"));
        assert!(!requires("ViceHook.dll não é necessário.", "vicehook"));
        assert!(requires("ViceHook 0.28.1 or newer; build 1.0.2.1.", "vicehook"));
        // s21 CarLoader: a ficha nega o VISE e o carregador instalado não deve
        // desempatar para VISE (o mod vai para mods/).
        let files = [PathBuf::from("golfgti.dll")];
        let mut s = signals("Install: copy golfgti.dll into your mods folder", &files, "golfgti", "s21 Carloader; VODKA ou LarpMoreBetter; Menyoo; não precisa de VISE.");
        s.runner_vise = true;
        let d = detect(&s);
        assert_ne!(d.family, Some(Family::Vise), "{d:?}");
        // Ficha sem pista: o carregador instalado desempata.
        let mut s = signals("copy the file", &files, "pack", "VODKA; build 1.0.2.1");
        s.runner_vise = true;
        assert_eq!(detect(&s).family, None, "ficha sem pista não desempata pelo carregador instalado");
    }
}
