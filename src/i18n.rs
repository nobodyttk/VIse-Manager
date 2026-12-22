//! Textos do app em inglês e português.
//!
//! O código-fonte continua com as frases em português (os testes e as mensagens
//! técnicas usam essas frases). Na hora de mostrar, `t()` troca pela tradução em
//! inglês quando o idioma ativo é `En`. Inglês é o idioma principal (padrão) e
//! português continua disponível como alternativa. Chaves que não estão na
//! tabela (nomes de mods, caminhos, mensagens vindas de fora) passam intactas.
//!
//! O idioma é persistido em `%LOCALAPPDATA%\Vice Mods\lang.txt` (`en` ou `pt`).

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Pt,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Pt => "pt",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code.trim().to_ascii_lowercase().as_str() {
            "en" | "english" | "inglês" | "ingles" => Some(Self::En),
            "pt" | "pt-br" | "português" | "portugues" => Some(Self::Pt),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::En => "EN",
            Self::Pt => "PT",
        }
    }
}

static LANG: AtomicU8 = AtomicU8::new(0); // 0 = En (principal), 1 = Pt

pub fn lang() -> Lang {
    match LANG.load(Ordering::Relaxed) {
        1 => Lang::Pt,
        _ => Lang::En,
    }
}

pub fn set_lang(lang: Lang) {
    LANG.store(
        match lang {
            Lang::En => 0,
            Lang::Pt => 1,
        },
        Ordering::Relaxed,
    );
}

/// Traduz uma frase do catálogo (português → inglês quando o idioma é `En`).
///
/// As chaves são exatamente as frases-fonte em português. Frases ausentes da
/// tabela voltam iguais (é o caso de nomes de mods, caminhos e textos externos).
/// Mensagens compostas por cadeia de erros (`{err:#}` do anyhow junta os
/// contextos com ": ") são traduzidas pedaço a pedaço quando o texto inteiro
/// não casa (ex.: "Backup preservado em C:\…: Feche o jogo antes de …").
pub fn t(s: &str) -> String {
    if lang() == Lang::En {
        if let Some(en) = translate_one(s) {
            return en;
        }
        if let Some(en) = match_chain(s) {
            return en;
        }
    }
    s.to_owned()
}

/// Uma frase: dicionário exato, modelo com `{}` ou "frase (detalhe)".
fn translate_one(s: &str) -> Option<String> {
    if let Some(en) = lookup(s) {
        return Some(en.to_owned());
    }
    if let Some(en) = match_template(s) {
        return Some(en);
    }
    translate_group(s)
}

/// Cadeia ": " (contexto do anyhow): traduz cada segmento que reconhecer.
fn match_chain(s: &str) -> Option<String> {
    if !s.contains(": ") {
        return None;
    }
    let mut changed = false;
    let out: Vec<String> = s
        .split(": ")
        .map(|part| match translate_one(part) {
            Some(en) => {
                changed = true;
                en
            }
            None => part.to_owned(),
        })
        .collect();
    changed.then(|| out.join(": "))
}

/// Texto entre parênteses no fim de uma frase-modelo: "Frase PT (detalhe)."
/// Traduz a parte de fora e os pedaços do detalhe ("rótulo: erro; …").
fn translate_group(s: &str) -> Option<String> {
    let open = s.rfind(" (")?;
    let rest = &s[open + 2..];
    let inside = rest.strip_suffix(").")?;
    let mut changed = false;
    let inside: Vec<String> = inside
        .split("; ")
        .map(|part| match translate_one(part) {
            Some(en) => {
                changed = true;
                en
            }
            None => part.to_owned(),
        })
        .collect();
    let outside = &s[..open];
    let head = translate_one(outside);
    if head.is_none() && !changed {
        return None;
    }
    let head = head.unwrap_or_else(|| outside.to_owned());
    Some(format!("{head} ({}).", inside.join("; ")))
}

/// Traduz textos livres de fichas do catálogo (dados do site em PT).
///
/// Primeiro tenta o dicionário (`t`). Se não bater, aplica traduções de frases
/// comuns de ficha (do mais longo para o mais curto) — suficiente para deixar
/// em inglês os termos padronizados de dependência/destino/conflito. O texto
/// que não casa nenhuma frase continua no original (dado do site).
pub fn data(s: &str) -> String {
    if lang() != Lang::En {
        return s.to_owned();
    }
    let exact = t(s);
    if exact != s {
        return exact;
    }
    let mut pairs: Vec<&(&str, &str)> = DATA_PHRASES.iter().collect();
    pairs.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    let mut result = String::with_capacity(s.len() + 16);
    let mut rest = s;
    while !rest.is_empty() {
        if let Some((pt, en)) = pairs.iter().find(|(pt, _)| rest.starts_with(pt)) {
            result.push_str(en);
            rest = &rest[pt.len()..];
            continue;
        }
        let mut chars = rest.chars();
        let first = chars.next().unwrap();
        if first.is_alphabetic() {
            let mut word = String::new();
            word.push(first);
            let mut consumed = first.len_utf8();
            for ch in chars {
                if ch.is_alphabetic() {
                    word.push(ch);
                    consumed += ch.len_utf8();
                } else {
                    break;
                }
            }
            let lower = word.to_lowercase();
            match DATA_WORDS.iter().find(|(pt, _)| *pt == lower) {
                Some((_, en)) => {
                    if word.chars().count() > 1 && word.chars().all(|c| !c.is_lowercase()) {
                        result.push_str(&en.to_uppercase());
                    } else if first.is_uppercase() {
                        let mut out = en.chars();
                        if let Some(c) = out.next() {
                            result.extend(c.to_uppercase());
                        }
                        result.push_str(out.as_str());
                    } else {
                        result.push_str(en);
                    }
                }
                None => result.push_str(&word),
            }
            rest = &rest[consumed..];
        } else {
            result.push(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    result
}

/// Casa um texto contra os modelos da tabela que têm `{}` (ex.: "{} ARQUIVO(S)").
/// Os pedaços capturados são recolocados no modelo em inglês, na mesma ordem.
fn match_template(s: &str) -> Option<String> {
    for (pt, en) in TABLE {
        if !pt.contains("{}") || pt.matches("{}").count() != en.matches("{}").count() {
            continue;
        }
        let parts: Vec<&str> = pt.split("{}").collect();
        if parts.len() < 2 {
            continue;
        }
        if !s.starts_with(parts[0]) || !s.ends_with(parts[parts.len() - 1]) {
            continue;
        }
        let mut captures: Vec<&str> = Vec::with_capacity(parts.len() - 1);
        let mut rest = &s[parts[0].len()..];
        let tail = parts[parts.len() - 1];
        if !tail.is_empty() {
            rest = &rest[..rest.len() - tail.len()];
        }
        let mut ok = true;
        for (i, part) in parts.iter().enumerate().skip(1) {
            if i == parts.len() - 1 {
                captures.push(rest);
                break;
            }
            match rest.find(part) {
                Some(pos) => {
                    captures.push(&rest[..pos]);
                    rest = &rest[pos + part.len()..];
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }
        let mut out = String::new();
        for (i, part) in en.split("{}").enumerate() {
            out.push_str(part);
            if let Some(cap) = captures.get(i) {
                // Captura pode conter uma cadeia de erro ("contexto: erro"); traduz
                // os pedaços reconhecíveis. A guarda de tamanho evita laço infinito
                // com modelos degenerados ("{}" sozinho).
                let cap = if cap.len() < s.len() {
                    match translate_one(cap) {
                        Some(en) => en,
                        None => match_chain(cap).unwrap_or_else(|| (*cap).to_owned()),
                    }
                } else {
                    (*cap).to_owned()
                };
                out.push_str(&cap);
            }
        }
        return Some(out);
    }
    None
}

/// Preenche os `{}` do modelo com os argumentos, na ordem (como `format!`).
pub fn fill(template: &str, args: &[String]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    let mut index = 0;
    while let Some(pos) = rest.find("{}") {
        out.push_str(&rest[..pos]);
        match args.get(index) {
            Some(arg) => out.push_str(arg),
            None => out.push_str("{}"),
        }
        rest = &rest[pos + 2..];
        index += 1;
    }
    out.push_str(rest);
    out
}

fn lookup(s: &str) -> Option<&'static str> {
    TABLE
        .iter()
        .find(|(pt, _)| *pt == s)
        .map(|(_, en)| *en)
}

/// Traduz e formata. Uso: `tr!("{} arquivo(s)", n)`.
#[macro_export]
macro_rules! tr {
    ($s:literal) => {
        $crate::i18n::t($s)
    };
    ($s:literal, $($arg:expr),+ $(,)?) => {
        $crate::i18n::fill(&$crate::i18n::t($s), &[$($arg.to_string()),+])
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_is_the_default_language() {
        assert_eq!(lang(), Lang::En);
        assert_eq!(t("Ativar"), "Enable");
    }

    #[test]
    fn catalog_data_phrases_translate() {
        assert_eq!(data("VISE 0.6.0 ou mais recente."), "VISE 0.6.0 or newer.");
        assert_eq!(data("Não informado."), "Not informed.");
        assert!(data("Pasta scripts/ do VISE (copiar a pasta scripts do archive e mesclar).").starts_with("VISE scripts/ folder"));
        assert_eq!(data("POD-06"), "POD-06");
    }

    #[test]
    fn unknown_text_passes_unchanged() {
        assert_eq!(t("nome de um mod qualquer"), "nome de um mod qualquer");
    }

    #[test]
    fn game_closed_message_is_translated() {
        set_lang(Lang::En);
        assert_eq!(
            t("Feche o jogo antes de alterar os mods desta instalação."),
            "Close the game before changing the mods in this installation."
        );
    }

    #[test]
    fn composed_error_chain_translates_each_piece() {
        set_lang(Lang::En);
        let chain = "Backup preservado em C:\\backup: Feche o jogo antes de alterar os mods desta instalação.";
        assert_eq!(
            t(chain),
            "Backup kept at C:\\backup: Close the game before changing the mods in this installation."
        );
        // Contexto + causa genérica: modelo inteiro casou e a causa desconhecida fica.
        assert_eq!(
            t("Não foi possível mover C:\\x: O sistema não pôde encontrar o arquivo."),
            "Could not move C:\\x: O sistema não pôde encontrar o arquivo."
        );
    }

    #[test]
    fn error_group_translates_head_and_parts() {
        set_lang(Lang::En);
        let msg = "Não foi possível abrir C:\\x\\README.md (Notepad: erro A; associação padrão: erro B; Abrir com: erro C).";
        assert_eq!(
            t(msg),
            "Could not open C:\\x\\README.md (Notepad: erro A; default association: erro B; Open with: erro C)."
        );
    }

    #[test]
    fn translated_phrases_cover_main_messages() {
        set_lang(Lang::En);
        let cases = [
            ("Lista de mods salva em C:\\x.md", "Mod list saved to C:\\x.md"),
            ("MUDANÇAS (3)", "CHANGES (3)"),
            ("Pasta da engine completa", "Full engine folder"),
            ("Feche o jogo antes de criar um snapshot.", "Close the game before creating a snapshot."),
            ("Não foi possível iniciar o jogo.exe", "Could not start o jogo.exe"),
            ("Endereço não permitido: https://x", "Address not allowed: https://x"),
        ];
        for (pt, en) in cases {
            assert_eq!(t(pt), en, "{pt}");
        }
    }
}

/// Tabela português → inglês. Mantida em ordem lógica (navegação, biblioteca,
/// ações, logs, importação, erros) para facilitar a revisão.
static TABLE: &[(&str, &str)] = &[
    // Navegação e cabeçalho
    ("BIBLIOTECA", "LIBRARY"),
    ("LOGS", "LOGS"),
    ("LOGS DA INSTALAÇÃO", "INSTALLATION LOGS"),
    ("ATUALIZAR", "REFRESH"),
    ("DEPENDÊNCIAS", "DEPENDENCIES"),
    ("IMPORTAR PASTA", "IMPORT FOLDER"),
    ("IMPORTAR MOD", "IMPORT MOD"),
    ("Importar mod", "Import mod"),
    ("Importar pasta de mod", "Import mod folder"),
    ("TROCAR INSTALAÇÃO", "CHANGE INSTALLATION"),
    ("INSTALAÇÃO ATIVA", "INSTALLATION ACTIVE"),
    ("SEM INSTALAÇÃO", "NO INSTALLATION"),
    ("NENHUMA INSTALAÇÃO", "NO INSTALLATION"),
    ("SELECIONE A PASTA DO JOGO", "SELECT THE GAME FOLDER"),
    ("SELECIONE A INSTALAÇÃO", "SELECT THE INSTALLATION"),
    (
        "Aponte a pasta do Larp More Better ou do Vodka em TROCAR INSTALAÇÃO.",
        "Point to the Larp More Better or Vodka folder via CHANGE INSTALLATION.",
    ),
    ("Larp More Better", "Larp More Better"),
    ("Vodka", "Vodka"),
    ("CONTEXTO", "CONTEXT"),
    ("SOMENTE LEITURA", "READ-ONLY"),
    ("O CONTRATADO", "THE CONTRACTOR"),
    ("GERENCIAR O CONTRATADO", "MANAGE THE CONTRACTOR"),
    ("GERENCIAR MOD", "MANAGE MOD"),
    ("O mod agora pode ser ativado ou desativado aqui.", "You can now enable or disable this mod here."),
    (
        "Selecione um mod na lista para ver arquivos, dependências e ações.",
        "Select a mod in the list to see files, dependencies and actions.",
    ),
    (
        "Selecione um mod. Ativar, desativar e excluir ficam aqui, separados dos arquivos.",
        "Select a mod. Enable, disable and delete live here, apart from the files.",
    ),
    ("Nenhum mod detectado.", "No mods detected."),
    ("Nenhum resultado.", "No results."),
    (
        "Processando arquivos…",
        "Processing files…",
    ),
    ("Buscar mod ou arquivo", "Search mod or file"),
    ("{} ARQUIVO(S)", "{} FILE(S)"),
    ("{} ARQUIVOS", "{} FILES"),
    (
        "Último log: {problem}",
        "Last log: {problem}",
    ),
    // Status e origem
    ("Ativo", "Enabled"),
    ("Desativado", "Disabled"),
    ("Incompleto", "Incomplete"),
    ("Gerenciado", "Managed"),
    ("Detectado", "Detected"),
    ("Carregador", "Loader"),
    ("Detectado na raiz", "Detected in root"),
    ("Add-on ReShade", "ReShade add-on"),
    ("GERENCIADO PELO VISE MANAGER", "MANAGED BY VISE MANAGER"),
    ("INSTALADO FORA · PODE REGISTRAR", "INSTALLED OUTSIDE · CAN REGISTER"),
    ("INSTALADO FORA DO GERENCIADOR", "INSTALLED OUTSIDE THE MANAGER"),
    (
        "Registra os arquivos próprios dele para permitir ativar e desativar pelo gerenciador.",
        "Registers its own files so the manager can enable and disable them.",
    ),
    (
        "Este mod foi instalado fora do gerenciador. Os arquivos são listados, mas não são alterados.",
        "This mod was installed outside the manager. Files are listed but not modified.",
    ),
    // Ações
    ("ATIVAR MOD", "ENABLE MOD"),
    ("DESATIVAR MOD", "DISABLE MOD"),
    ("EXCLUIR MOD", "DELETE MOD"),
    ("CONFIRMAR EXCLUSÃO", "CONFIRM DELETION"),
    ("Ativar", "Enable"),
    ("SOBRE O MOD", "ABOUT THE MOD"),
    ("RECURSOS DO MOD", "FEATURES"),
    ("CONTROLES DO MOD", "CONTROLS"),
    ("INSTALAÇÃO DO MOD", "INSTALLATION"),
    ("REQUISITOS DO AUTOR", "AUTHOR REQUIREMENTS"),
    ("COMPATIBILIDADE DO MOD", "COMPATIBILITY"),
    ("CONFIGURAÇÃO DO MOD", "CONFIGURATION"),
    ("CRÉDITOS DO MOD", "CREDITS"),
    ("NOTAS DO MOD", "NOTES"),
    ("REQUISITOS DO CATÁLOGO", "CATALOG REQUIREMENTS"),
    ("CONFLITOS RELATADOS", "REPORTED CONFLICTS"),
    ("Excluir", "Delete"),
    ("Confirmar", "Confirm"),
    ("Desativar", "Disable"),
    ("Excluir definitivamente", "Delete permanently"),
    ("AÇÃO PRINCIPAL", "MAIN ACTION"),
    ("EXCLUIR", "DELETE"),
    ("Desative antes de excluir.", "Disable before deleting."),
    ("Remove o registro e os arquivos guardados. O jogo não muda.", "Removes the registry entry and stored files. The game is unchanged."),
    ("Disponível depois de desativar o mod.", "Available after disabling the mod."),
    ("Indisponível: os arquivos não estão todos guardados.", "Unavailable: not all files are stored."),
    ("Clique novamente para confirmar. O jogo precisa estar fechado.", "Click again to confirm. The game must be closed."),
    (
        "Clique de novo para excluir: o manifesto, os arquivos guardados e a documentação do mod serão removidos. O jogo não é alterado.",
        "Click again to delete: the manifest, stored files and mod documentation will be removed. The game is not modified.",
    ),
    // Documentação / dependências
    ("DOCUMENTAÇÃO", "DOCUMENTATION"),
    ("DOCUMENTAÇÃO E LICENÇAS ({})", "DOCUMENTATION AND LICENSES ({})"),
    ("COPIAR CAMINHO DA DOCUMENTAÇÃO", "COPY DOCUMENTATION PATH"),
    ("COPIAR CAMINHO", "COPY PATH"),
    ("COPIAR LOG", "COPY LOG"),
    ("COPIAR ÁRVORE", "COPY TREE"),
    ("CONFLITOS NA BIBLIOTECA ({})", "LIBRARY CONFLICTS ({})"),
    ("INSTALAR DEPENDÊNCIA", "INSTALL DEPENDENCY"),
    ("INSTALAR MOD", "INSTALL MOD"),
    ("BAIXAR {}", "DOWNLOAD {}"),
    (
        "VISE não detectado. O NMVI usa o VISE 0.7.1 no ambiente testado pelo autor.",
        "VISE not detected. NMVI uses VISE 0.7.1 in the author's tested environment.",
    ),
    (
        "O autor documenta o Vodka padrão. Confirme o funcionamento nesta instalação.",
        "The author documents standard Vodka. Confirm it works in this installation.",
    ),
    (
        "O env.ini do Larp More Better receberá LARP_PLUGIN_HOST=ViceHook.dll. O VISE permanece com seu proxy atual.",
        "The Larp More Better env.ini will get LARP_PLUGIN_HOST=ViceHook.dll. VISE keeps its current proxy.",
    ),
    // Exclusão
    ("EXCLUSÃO · REGISTRO {}", "DELETION · REGISTRY {}"),
    ("MANIFESTO  {}", "MANIFEST  {}"),
    ("ARQUIVOS GUARDADOS EM DISABLED/ ({})", "FILES STORED IN DISABLED/ ({})"),
    ("ÁRVORE DO QUE SERÁ APAGADO", "TREE OF WHAT WILL BE DELETED"),
    ("CONTEÚDO NA INSTALAÇÃO", "CONTENT IN THE INSTALLATION"),
    (
        "Arquivos ainda na instalação não serão apagados:",
        "Files still in the installation will not be deleted:",
    ),
    (
        "Arquivo ainda está na instalação (mod ativo)",
        "File is still in the installation (mod active)",
    ),
    (
        "... e mais {} arquivos",
        "... and {} more files",
    ),
    (
        "Salvar árvore da exclusão (.json)",
        "Save deletion tree (.json)",
    ),
    (
        "Árvore da exclusão salva em {}",
        "Deletion tree saved to {}",
    ),
    (
        "Não foi possível salvar {}",
        "Could not save {}",
    ),
    (
        "Mod excluído do gerenciador: registro, arquivos guardados e documentação removidos. Nenhum arquivo do jogo foi tocado.",
        "Mod removed from the manager: registry, stored files and documentation deleted. No game file was touched.",
    ),
    ("ZIP guardado em {}", "ZIP stored at {}"),
    (
        "{} · SHA-256 CONFERIDO",
        "{} · SHA-256 VERIFIED",
    ),
    // Importação
    ("REVISAR IMPORTAÇÃO", "REVIEW IMPORT"),
    ("NOME DO MOD", "MOD NAME"),
    (
        "LOCAL DO MOD (ARQUIVOS SEM PASTA DEFINIDA)",
        "MOD LOCATION (FILES WITHOUT A DEFINED FOLDER)",
    ),
    (
        "TEXTO DE INSTALAÇÃO (OPCIONAL — COLE AQUI O INSTALLATION:)",
        "INSTALLATION TEXT (OPTIONAL — PASTE THE INSTALLATION: HERE)",
    ),
    (
        "Ex.: Installation: copy QuickArsenal.asi into your mods folder next to ViceHook.dll…",
        "Ex.: Installation: copy QuickArsenal.asi into your mods folder next to ViceHook.dll…",
    ),
    (
        "Texto lido de {} no pacote (você pode sobrescrever acima).",
        "Text read from {} in the package (you can overwrite it above).",
    ),
    (
        "Texto de instalação indica: {}.",
        "Installation text says: {}.",
    ),
    ("lido de {}", "read from {}"),
    ("lido do texto de instalação", "read from the installation text"),
    ("reconhecida pelo hash do ZIP", "recognized by ZIP hash"),
    ("reconhecida pelos arquivos do pacote", "recognized by the package files"),
    ("reconhecida pelo nome do pacote", "recognized by the package name"),
    ("reconhecida pela pasta", "recognized by the folder"),
    (
        "Ficha LC {} ({}) — {}\nDependências declaradas: {}\nDestino indicado: {}\nConflitos relatados: {}",
        "LC entry {} ({}) — {}\nDeclared dependencies: {}\nIndicated destination: {}\nReported conflicts: {}",
    ),
    (
        "Destino indicado pela ficha {}: {} (sugestão).",
        "Destination indicated by entry {}: {} (suggestion).",
    ),
    ("Destino do mod ({}): {}", "Mod destination ({}): {}"),
    (
        "Ficha {} exige VISE, que não foi detectado nesta instalação (nem no pacote). Instale o VISE antes.",
        "Entry {} requires VISE, which was not detected in this installation (or in the package). Install VISE first.",
    ),
    (
        "Ficha {} exige ViceHook/ViceMenu, que não foram detectados nesta instalação (nem no pacote).",
        "Entry {} requires ViceHook/ViceMenu, which were not detected in this installation (or in the package).",
    ),
    (
        "Ficha {} é um addon/plugin Kerosene, mas Kerosene.asi não foi encontrado em mods nem plugins.",
        "Entry {} is a Kerosene add-on/plugin, but Kerosene.asi was not found in mods or plugins.",
    ),
    // Carregador do mod (VISE ou ViceHook) na revisão da importação.
    (
        "CARREGADOR DO MOD (VISE OU VICEHOOK)",
        "MOD LOADER (VISE OR VICEHOOK)",
    ),
    (
        "VISE — .asi em plugins/ e .luau em scripts/ (carrega ViceHook/SHVI com a ponte)",
        "VISE — .asi in plugins/ and .luau in scripts/ (loads ViceHook/SHVI through its bridge)",
    ),
    (
        "ViceHook — .asi/.dll em mods/ (com ViceMenu.asi ou Kerosene)",
        "ViceHook — .asi/.dll in mods/ (with ViceMenu.asi or Kerosene)",
    ),
    (
        "Deixar a pasta automática (planos do pacote)",
        "Keep the automatic folder (package layout)",
    ),
    ("Carregador deste mod: {} — {}", "This mod's loader: {} — {}"),
    (
        "Carregador deste mod: não identificado (VISE ou ViceHook).",
        "This mod's loader: not identified (VISE or ViceHook).",
    ),
    (
        "Carregador do mod detectado: {} — .asi em {}, .luau em {}, .lua em mods/scripts/<mod>/",
        "Detected mod loader: {} — .asi in {}, .luau in {}, .lua in mods/scripts/<mod>/",
    ),
    (
        "Carregador do mod detectado: {} — {} arquivo(s) fora da pasta convencional (ex.: {} deveria ir para {})",
        "Detected mod loader: {} — {} file(s) outside the conventional folder (e.g.: {} should go to {})",
    ),
    (
        "Arquivo fora da pasta do {}: {} deveria ficar em {}",
        "File outside the {} folder: {} should be in {}",
    ),
    (
        "Este mod é do VISE, mas a instalação tem apenas ViceHook. O VISE carrega plugins .asi do ViceHook, mas confirme se o VISE precisa ser instalado.",
        "This is a VISE mod, but the installation only has ViceHook. VISE loads ViceHook .asi plugins, but check whether VISE needs to be installed.",
    ),
    (
        "Este mod é do ViceHook, mas a instalação tem apenas VISE. O ViceHook.dll + ViceMenu.asi podem ser necessários na pasta mods/.",
        "This is a ViceHook mod, but the installation only has VISE. ViceHook.dll + ViceMenu.asi may be needed in the mods/ folder.",
    ),
    (
        "O carregador do mod (logo abaixo) define a pasta padrão (VISE: plugins/; ViceHook: mods/). Este combo força uma pasta única para os arquivos sem pasta.",
        "The mod loader (just below) sets the default folder (VISE: plugins/; ViceHook: mods/). This combo forces a single folder for files without a folder.",
    ),
    ("Carregador do mod detectado", "Detected mod loader"),
    ("Arquivos sem pasta: {}", "Files without a folder: {}"),
    (
        "O texto de instalação cita ViceHook/ViceMenu/Kerosene.",
        "The installation text mentions ViceHook/ViceMenu/Kerosene.",
    ),
    ("O texto de instalação cita VISE.", "The installation text mentions VISE."),
    (
        "O texto manda copiar para a pasta 'plugins' (VISE).",
        "The text tells you to copy to the 'plugins' folder (VISE).",
    ),
    (
        "O texto manda copiar para a pasta 'mods' (ViceHook).",
        "The text tells you to copy to the 'mods' folder (ViceHook).",
    ),
    (
        "O texto manda copiar para a pasta 'scripts' (Luau do VISE).",
        "The text tells you to copy to the 'scripts' folder (VISE Luau).",
    ),
    (
        "O pacote traz arquivos do núcleo do VISE (vise_core.dll/VISE Luau).",
        "The package contains VISE core files (vise_core.dll/VISE Luau).",
    ),
    (
        "O pacote traz arquivos do ViceHook (ViceHook.dll/ViceMenu.asi).",
        "The package contains ViceHook files (ViceHook.dll/ViceMenu.asi).",
    ),
    (
        "O pacote traz Kerosene.asi (o menu do ViceHook).",
        "The package contains Kerosene.asi (the ViceHook menu).",
    ),
    ("O pacote já vem com pasta 'plugins/' (VISE).", "The package already has a 'plugins/' folder (VISE)."),
    ("O pacote já vem com pasta 'mods/' (ViceHook).", "The package already has a 'mods/' folder (ViceHook)."),
    (
        "O pacote já vem com pasta 'scripts/' para .lua (mods Lua do ViceMenu).",
        "The package already has a 'scripts/' folder for .lua (ViceMenu Lua mods).",
    ),
    (
        "O pacote já vem com pasta 'scripts/' para .luau (VISE).",
        "The package already has a 'scripts/' folder for .luau (VISE).",
    ),
    ("O nome do pacote cita VISE.", "The package name mentions VISE."),
    (
        "O nome do pacote cita ViceHook/ViceMenu/Kerosene.",
        "The package name mentions ViceHook/ViceMenu/Kerosene.",
    ),
    ("A ficha do catálogo declara VISE.", "The catalog entry declares VISE."),
    (
        "A ficha do catálogo declara ViceHook/Kerosene.",
        "The catalog entry declares ViceHook/Kerosene.",
    ),
    ("A instalação tem VISE ativo.", "The installation has VISE active."),
    ("A instalação tem ViceHook ativo.", "The installation has ViceHook active."),
    ("CANCELAR", "CANCEL"),
    (
        "Selecione ZIP, 7Z, RAR, TAR ou uma pasta.",
        "Select ZIP, 7Z, RAR, TAR or a folder.",
    ),
    // Combo de destino
    ("Automático", "Automatic"),
    ("mods", "mods"),
    ("plugins", "plugins"),
    ("scripts", "scripts"),
    // Logs
    ("LEITURA DE LOGS", "LOG VIEWER"),
    (
        "Rode o jogo uma vez com o mod ativo e use ATUALIZAR.",
        "Run the game once with the mod enabled and use REFRESH.",
    ),
    ("SEM LOGS", "NO LOGS"),
    (
        "Selecione a instalação para ler os logs do carregador.",
        "Select the installation to read loader logs.",
    ),
    ("ATUALIZAR LOGS", "REFRESH LOGS"),
    ("{} LINHAS DE ERRO", "{} ERROR LINES"),
    ("NENHUM ERRO EVIDENTE", "NO OBVIOUS ERROR"),
    ("ARQUIVO", "FILE"),
    (
        "Escolha um arquivo à esquerda. A falha costuma citar o .asi, o .dll ou o script.",
        "Choose a file on the left. The failure usually names the .asi, .dll or script.",
    ),
    (
        "Nenhuma linha de erro evidente neste arquivo.",
        "No obvious error line in this file.",
    ),
    ("PISTAS DE ERRO ({})", "ERROR CLUES ({})"),
    ("{} ERRO(S) · {}", "{} ERROR(S) · {}"),
    (
        "Arquivo grande: o início e o fim são mostrados; o meio foi omitido.",
        "Large file: the start and end are shown; the middle was omitted.",
    ),
    (
        "Escolha um arquivo à esquerda. A falha costuma citar o .asi, o .dll ou o script.",
        "Choose a file on the left. The failure usually names the .asi, .dll or script.",
    ),

    ("Bloqueio: {}", "Blocked: {}"),
    ("{} ARQUIVOS · DESTINO AO LADO DA ENGINE", "{} FILES · DESTINATION NEXT TO THE ENGINE"),
    ("{} documentos guardados separadamente pelo gerenciador", "{} documents archived separately by the manager"),
    ("A Marina requer ViceHook. O DLL não foi encontrado em mods.", "Marina requires ViceHook. The DLL was not found in mods."),
    ("Agii's Euphoria e Brutal Fistfights VI: o autor recomenda desligar Better Fist Fights no Euphoria.", "Agii's Euphoria and Brutal Fistfights VI: the author recommends turning off Better Fist Fights in Euphoria."),
    ("Agii's Euphoria e GoreVI: sangue e câmera lenta podem se sobrepor. Desative o efeito duplicado em um deles.", "Agii's Euphoria and GoreVI: blood and slow motion may overlap. Disable the duplicate effect in one of them."),
    ("Arquivos Luau em scripts: o VISE não foi detectado nesta instalação.", "Luau files in scripts: VISE was not detected in this installation."),
    ("CalyMenu e ViceMenu usam F4 e RB + esquerda. Altere os atalhos.", "CalyMenu and ViceMenu both use F4 and RB + left. Change the shortcuts."),
    ("CalyMenu requer ViceHook 0.9.0+ e jogo 1.0.2.1. Preserve CalyMenu.ini.", "CalyMenu requires ViceHook 0.9.0+ and game 1.0.2.1. Preserve CalyMenu.ini."),
    ("Confira VODKA e enable_overlay = true no vise.ini. ViceDealerships recomenda VISE 0.7.1+.", "Check VODKA and enable_overlay = true in vise.ini. ViceDealerships recommends VISE 0.7.1+."),
    ("Confira a compatibilidade entre iFruit Store e Doloresgotchi antes de ativar os dois.", "Check compatibility between iFruit Store and Doloresgotchi before enabling both."),
    ("Confira se Body Shape do Kerosene está desligado antes de usar outro editor corporal.", "Make sure Kerosene Body Shape is off before using another body editor."),
    ("Confira se Dynamic Weather Fix está desativado no launcher.", "Make sure Dynamic Weather Fix is disabled in the launcher."),
    ("Conteúdo de console ou pacote externo. Selecione apenas a variante de PC.", "Console content or external package. Select only the PC variant."),
    ("Controller Icons e Menyoo DX12 ambos usam dxgi.dll: confira o encadeamento/backup do proxy existente.", "Controller Icons and Menyoo DX12 both use dxgi.dll: check the chaining/backup of the existing proxy."),
    ("DeadVice é uma variante SHVI com xinput1_4.dll próprio e não deve ser colocada junto com o VISE sem revisão. Escolha um loader.", "DeadVice is an SHVI variant with its own xinput1_4.dll and should not be placed alongside VISE without review. Choose one loader."),
    ("Escolha apenas uma variante do Octane, autônoma (DLL) ou ViceHook (ASI).", "Choose only one Octane variant, standalone (DLL) or ViceHook (ASI)."),
    ("Este pacote exige ferramenta externa ou alteração dos dados do jogo. A cópia direta não é suportada.", "This package requires an external tool or changes to game data. Direct copy is not supported."),
    ("Falta mods/scripts/vicejobs/main.lua. Confira o ZIP interno do ViceJobs.", "mods/scripts/vicejobs/main.lua is missing. Check the ViceJobs inner ZIP."),
    ("GrooveAnywhere exige VISE 0.7.1 ou superior segundo o autor.", "GrooveAnywhere requires VISE 0.7.1 or higher according to the author."),
    ("HDR Larp: se o launcher/fork já liga HDR (LARP_HDR=1) ou hdr_tonemap embutido, o add-on sai de cena; precisa de ReShade 6.8.0+ com add-ons.", "HDR Larp: if the launcher/fork already enables HDR (LARP_HDR=1) or built-in hdr_tonemap, the add-on steps aside; it needs ReShade 6.8.0+ with add-ons."),
    ("Há dois controles de clima. Confira o ciclo dinâmico e desative a correção duplicada.", "There are two weather controls. Check the dynamic cycle and disable the duplicate fix."),
    ("Há duas configurações vise-vfs.ini na raiz e em plugins. Preserve uma única configuração.", "There are two vise-vfs.ini configurations, in the root and in plugins. Keep only one configuration."),
    ("Há um ifruit_store.dll (iFruit Store/Menyoo Store/Doloresgotchi): use apenas um mod que fornece este arquivo.", "There is an ifruit_store.dll (iFruit Store/Menyoo Store/Doloresgotchi): use only one mod that provides this file."),
    ("Já existe xinput1_4.dll na pasta da engine (proxy de carregador). Não sobrescreva: desative/remova o loader atual antes.", "xinput1_4.dll already exists in the engine folder (loader proxy). Do not overwrite: disable/remove the current loader first."),
    ("Já há outra variante do Skyline no plano ou na instalação. Use somente uma.", "There is already another Skyline variant in the plan or installation. Use only one."),
    ("Kerosene não executa Lua mods; para Lua (mods/scripts/<mod>/main.lua) é preciso ViceHook + ViceMenu na mesma pasta mods.", "Kerosene does not run Lua mods; for Lua (mods/scripts/<mod>/main.lua) you need ViceHook + ViceMenu in the same mods folder."),
    ("Leonida Map: evite ativar junto com Leonida Interactive Map; os dois alteram o mapa.", "Leonida Map: avoid enabling together with Leonida Interactive Map; both alter the map."),
    ("Mais de uma variante do Skyline está ativa. O autor orienta usar somente uma.", "More than one Skyline variant is active. The author advises using only one."),
    ("Mandy Love e Vicky Love substituem a mesma protagonista. Escolha uma variante.", "Mandy Love and Vicky Love replace the same protagonist. Choose one variant."),
    ("Mesmo nome de plugin em locais diferentes: {} e {}. O Larp pode escolher só um.", "Same plugin name in different locations: {} and {}. Larp may pick only one."),
    ("MyRyde requer ViceHook 0.9.0+ e ViceMenu. Os dois arquivos do carregador não foram encontrados juntos.", "MyRyde requires ViceHook 0.9.0+ and ViceMenu. The two loader files were not found together."),
    ("MyRyde: ative Lua mods no ViceMenu, entre num carro e buzine para ficar disponível.", "MyRyde: enable Lua mods in ViceMenu, get in a car and honk to make it available."),
    ("NMVI 0.2.0 requer ViceHook 0.3.2+ e recomenda VISE 0.7.1. Preserve client.ini, recipe.txt e o provedor VFS.", "NMVI 0.2.0 requires ViceHook 0.3.2+ and recommends VISE 0.7.1. Preserve client.ini, recipe.txt and the VFS provider."),
    ("Nome de plugin repetido: {} e {}.", "Duplicate plugin name: {} and {}."),
    ("O GoreVI completo inclui Brutal Fistfights VI. Use uma só edição.", "Full GoreVI includes Brutal Fistfights VI. Use only one edition."),
    ("O MyRyde precisa ficar na mesma pasta mods que o ViceMenu. O ViceMenu foi encontrado em {}.", "MyRyde must be in the same mods folder as ViceMenu. ViceMenu was found at {}."),
    ("O ViceJobs precisa de ViceJobsBank.asi em mods para processar pagamentos.", "ViceJobs needs ViceJobsBank.asi in mods to process payments."),
    ("O autor do Octane recomenda desativar Kerosene antes de jogar.", "The Octane author recommends disabling Kerosene before playing."),
    ("O pacote contém RPF. A cópia não combina alterações internas de dois arquivos nem garante que o carregador o monte.", "The package contains RPF. The copy does not combine internal changes of two files nor guarantee the loader mounts it."),
    ("O pacote inclui arquivos do próprio carregador. Separe o host do mod.", "The package includes loader files themselves. Separate the host from the mod."),
    ("O pacote traz um proxy DLL para a pasta da engine. Confira qual carregador deve controlar esse arquivo.", "The package brings a proxy DLL for the engine folder. Check which loader should control that file."),
    ("Pacote ReShade: confira o runtime e o suporte a add-ons na pasta da engine.", "ReShade package: check the runtime and add-on support in the engine folder."),
    ("Pacote ScriptHook VI: nenhum carregador SHVI ou VISE foi encontrado.", "ScriptHook VI package: no SHVI or VISE loader was found."),
    ("Possível sobreposição de recurso: {} e {}.", "Possible resource overlap: {} and {}."),
    ("Projeto vicerpf detectado. A instalação requer o fluxo vicerpf/ViceHook indicado pelo autor.", "vicerpf project detected. The installation requires the vicerpf/ViceHook flow indicated by the author."),
    ("Protagonist Swap e Mandy Love podem disputar a aparência da protagonista.", "Protagonist Swap and Mandy Love may compete for the protagonist's appearance."),
    ("Protagonist Swap e Menyoo Store (iFruit Store) aparecem juntos na lista de conflitos da ficha do Protagonist Swap.", "Protagonist Swap and Menyoo Store (iFruit Store) appear together in the Protagonist Swap entry's conflict list."),
    ("Protagonist Swap e Vicky Love podem disputar a aparência da protagonista.", "Protagonist Swap and Vicky Love may compete for the protagonist's appearance."),
    ("Real Brands e Real Places usam a mesma engine de substituição de strings; possível sobreposição.", "Real Brands and Real Places use the same string-replacement engine; possible overlap."),
    ("Só um Kerosene por instalação. VICE Menu e Kerosene usam o mesmo arquivo: substitua, não duplique.", "Only one Kerosene per installation. VICE Menu and Kerosene use the same file: replace, do not duplicate."),
    ("VI DualSense Audio foi testado pelo autor no Vodka. A rota de áudio pode não corresponder neste runner.", "VI DualSense Audio was tested by the author on Vodka. The audio route may not match in this runner."),
    ("VICE Menu (ViceMenu) e Kerosene são dois menus de mod diferentes; use um só por vez.", "VICE Menu (ViceMenu) and Kerosene are two different mod menus; use only one at a time."),
    ("VISF não funciona com o VISE (mesmo xinput1_4.dll). Escolha um dos loaders.", "VISF does not work with VISE (same xinput1_4.dll). Choose one of the loaders."),
    ("ViceCam: a documentação orienta desativar o script freecam.luau do VISE.", "ViceCam: the docs advise disabling VISE's freecam.luau script."),
    ("ViceHook já existe em mods na raiz do runner. Evite uma segunda cópia em bin/mods.", "ViceHook already exists in mods at the runner root. Avoid a second copy in bin/mods."),
    ("ViceJobs requer ViceHook 0.9.0+ e ViceMenu na mesma pasta mods do plugin. Reinicie o jogo após atualizar.", "ViceJobs requires ViceHook 0.9.0+ and ViceMenu in the same mods folder as the plugin. Restart the game after updating."),
    ("VicePeds: NPCs no modo história; o autor alerta que pode chegar ao crash se misturado com outros mods de NPC/ped. Use em partida nova e desative se o jogo travar.", "VicePeds: NPCs in story mode; the author warns it can crash if mixed with other NPC/ped mods. Use in a new game and disable if the game freezes."),
    ("all-languages.asi e traduções (árabe, lituana, etc.) mexem em idioma/fontes: ative só uma por vez.", "all-languages.asi and translations (Arabic, Lithuanian, etc.) touch language/fonts: enable only one at a time."),
    ("vi_radio.asi: use uma única versão/estação de rádio por vez (Radio Volume Control, Custom Radio, Our Radio e pacotes VISE substituem o mesmo arquivo).", "vi_radio.asi: use a single radio version/station at a time (Radio Volume Control, Custom Radio, Our Radio and VISE packages replace the same file)."),
    ("A pasta bin é um link. Selecione a pasta real.", "The bin folder is a link. Select the real folder."),
    ("Arquivo alterado fora do gerenciador: {}", "File changed outside the manager: {}"),
    ("Arquivo ausente ou em conflito: {}", "File missing or in conflict: {}"),
    ("Caminhos duplicados no registro.", "Duplicate paths in the registry."),
    ("Desative o mod antes de excluir: arquivos ainda estão na instalação.", "Disable the mod before deleting: files are still in the installation."),
    ("Destino inválido no registro.", "Invalid destination in the registry."),
    ("Destino sem diretório.", "Destination has no directory."),
    ("Executável sem diretório.", "Executable has no directory."),
    ("Feche o jogo antes de alterar os mods desta instalação.", "Close the game before changing the mods in this installation."),
    ("Não foi possível mover {}: {}", "Could not move {}: {}"),
    ("Não foi possível verificar se o jogo está aberto.", "Could not check whether the game is open."),
    ("Outro gerenciador está alterando a instalação.", "Another manager is modifying the installation."),
    ("Pasta da instalação não encontrada.", "Installation folder not found."),
    ("Registro de mod vazio.", "Empty mod registry."),
    ("Somente leitura: arquivos irmãos encontrados nas pastas do mod não são apagados pela exclusão.", "Read-only: sibling files found in the mod folders are not deleted by removal."),
    ("SystemRoot indisponível.", "SystemRoot unavailable."),
    ("Radio Volume Control usa um proxy winmm.dll feito para AMD 4.7.3. Neste Larp More Better o overlay foi seguido de uma falha D3D12. O mod fica desativado neste runner.", "Radio Volume Control uses a winmm.dll proxy made for AMD 4.7.3. On this Larp More Better the overlay was followed by a D3D12 failure. The mod stays disabled on this runner."),
    ("{} ainda está na instalação (mod ativo)", "{} is still in the installation (mod active)"),
    ("{} foi alterado fora do gerenciador", "{} was changed outside the manager"),
    ("Um arquivo ocupa a pasta {}", "A file occupies the folder {}"),
    ("Já existe {}", "Already exists {}"),
    ("O registro do mod é um link.", "The mod registry is a link."),
    ("Pacote de saves detectado. O caminho de importação depende do launcher e do perfil do jogador.", "Save package detected. The import path depends on the launcher and the player's profile."),
    ("Arquivo ausente no pacote oficial: {}", "File missing in the official package: {}"),
    ("Arquivo sem nome.", "Unnamed file."),
    ("Caminho fora do pacote: {}", "Path outside the package: {}"),
    ("Caminho vazio no pacote.", "Empty path in the package."),
    ("Catálogo interno inválido", "Invalid internal catalog"),
    ("Destino duplicado: {}", "Duplicate destination: {}"),
    ("Escolha a pasta ou arquivo original.", "Choose the original folder or file."),
    ("Escolha uma única versão do ViceJobs.", "Choose a single ViceJobs version."),
    ("Estrutura inesperada no ZIP interno do ViceJobs.", "Unexpected structure in the ViceJobs inner ZIP."),
    ("Link encontrado em {}", "Link found at {}"),
    ("Nenhum arquivo de mod encontrado. O pacote contém apenas documentação ou instaladores.", "No mod files found. The package contains only documentation or installers."),
    ("Nome inválido no Windows: {}", "Invalid Windows name: {}"),
    ("Nome reservado no Windows: {}", "Reserved Windows name: {}"),
    ("Não foi possível abrir a origem.", "Could not open the source."),
    ("Não foi possível abrir o arquivo. {}", "Could not open the file. {}"),
    ("O caminho tem caracteres inválidos.", "The path has invalid characters."),
    ("O pacote contém links ou arquivos especiais.", "The package contains links or special files."),
    ("O tar do sistema não está disponível.", "The system tar is not available."),
    ("Sem nome de pacote.", "Package has no name."),
    ("Índice de conteúdo do catálogo inválido", "Invalid catalog content index"),
    ("Arquivo .asi e texto cita VISE: plugins.", ".asi file and text mentions VISE: plugins."),
    ("Arquivo .asi/.dll sem pasta citada: mods.", ".asi/.dll file without a mentioned folder: mods."),
    ("Arquivo .lua: idealmente mods/scripts/<mod> (ViceMenu).", ".lua file: ideally mods/scripts/<mod> (ViceMenu)."),
    ("Arquivo .luau presente: a pasta padrão é scripts.", ".luau file present: the default folder is scripts."),
    ("O texto cita Kerosene: é um addon/plugin do Kerosene.", "Text mentions Kerosene: it is a Kerosene add-on/plugin."),
    ("O texto cita ReShade: o arquivo vai ao lado do exe do jogo (bin/).", "Text mentions ReShade: the file goes next to the game exe (bin/)."),
    ("O texto cita VISE: o mod depende do VISE (vise_core.dll + xinput1_4.dll).", "Text mentions VISE: the mod depends on VISE (vise_core.dll + xinput1_4.dll)."),
    ("O texto cita ViceHook: confirme se o ViceHook (ViceHook.dll + ViceMenu.asi) está instalado.", "Text mentions ViceHook: confirm ViceHook (ViceHook.dll + ViceMenu.asi) is installed."),
    ("O texto cita a pasta 'mods'.", "Text mentions the 'mods' folder."),
    ("O texto cita a pasta 'plugins'.", "Text mentions the 'plugins' folder."),
    ("O texto cita a pasta 'scripts'.", "Text mentions the 'scripts' folder."),
    ("O texto indica a pasta shvi (plugin do ScriptHook VI).", "Text indicates the shvi folder (ScriptHook VI plugin)."),
    ("O texto indica mods/scripts/<mod> (mod Lua do ViceMenu).", "Text indicates mods/scripts/<mod> (ViceMenu Lua mod)."),
    ("O texto manda copiar para a pasta 'mods', ao lado do ViceHook.dll.", "Text says to copy into the 'mods' folder, next to ViceHook.dll."),
    ("Falha no download de {}: {}", "Download failed for {}: {}"),
    ("LOCALAPPDATA indisponível.", "LOCALAPPDATA unavailable."),
    ("O SHA-256 não corresponde ao release oficial de {}.", "SHA-256 does not match the official release of {}."),
    ("O curl do sistema não pôde ser iniciado.", "The system curl could not be started."),
    ("O pacote VISE não contém o núcleo.", "The VISE package does not contain the core."),
    ("O gerenciador exige o jogo fechado para mudar arquivos e nunca sobrescreve um destino existente.", "The manager requires the game to be closed to change files and never overwrites an existing destination."),
    ("A operação foi interrompida.", "The operation was interrupted."),
    ("O env.ini do Larp More Better receberá LARP_PLUGIN_HOST=ViceHook.dll. O VISE permanece com seu proxy atual.", "The Larp More Better env.ini will receive LARP_PLUGIN_HOST=ViceHook.dll. VISE keeps its current proxy."),
    ("env.ini já define outro LARP_PLUGIN_HOST. Revise esse valor antes de instalar o ViceHook.", "env.ini already defines another LARP_PLUGIN_HOST. Review that value before installing ViceHook."),
    ("A atualização de env.ini falhou e o ViceHook não pôde ser desativado", "env.ini update failed and ViceHook could not be disabled"),
    ("Não foi possível atualizar env.ini. Os arquivos do ViceHook ficaram desativados.", "Could not update env.ini. ViceHook files were left disabled."),
    ("Não foi possível ler env.ini", "Could not read env.ini"),
    ("Não foi possível remover o registro do mod.", "Could not remove the mod registry."),
    ("Mod gerenciado não encontrado.", "Managed mod not found."),
    ("Instalação do Contratado não encontrada.", "Contractor installation not found."),
    ("A origem foi alterada.", "The source was changed."),
    ("Arquivo ausente no mod guardado: {}", "File missing in the stored mod: {}"),
    ("Arquivo alterado fora do gerenciador: {}. A exclusão foi cancelada para não perder dados.", "File changed outside the manager: {}. Deletion was cancelled to avoid data loss."),
    ("Mod ativado.", "Mod enabled."),
    ("Mod desativado. Os arquivos foram guardados.", "Mod disabled. Files were stored."),
    ("Mod importado e ativado.", "Mod imported and enabled."),
    ("Este arquivo já é gerenciado.", "This file is already managed."),
    ("Informe o nome do mod.", "Enter the mod name."),
    ("Nenhum arquivo de mod para importar.", "No mod files to import."),
    ("erro Windows {}", "Windows error {}"),
    ("{loader}: {stem} — {text}", "{loader}: {stem} — {text}"),
    ("Falha no log", "Log failure"),
    ("Pasta do Larp More Better ou Vodka", "Larp More Better or Vodka folder"),
    ("Pacotes", "Packages"),
    ("Arquivos de mod", "Mod files"),
    ("Rádio · radio_mod_log.txt", "Radio · radio_mod_log.txt"),
    ("Nome inválido no Windows: {}", "Invalid Windows name: {}"),
    ("Nome reservado no Windows: {}", "Reserved Windows name: {}"),
    ("O diretório é um link.", "The directory is a link."),
    ("{} requer um fluxo separado para console, save ou mídia. Confira a ficha LC {}.", "{} requires a separate flow for console, save or media. Check LC entry {}."),
    ("Incompleto: ative ou desative para alinhar os arquivos antes de excluir.", "Incomplete: enable or disable to align the files before deleting."),
    ("NMVI: o autor testou VISE 0.7.1 com ViceHook 0.14.0 e 0.14.2.", "NMVI: the author tested VISE 0.7.1 with ViceHook 0.14.0 and 0.14.2."),
    ("SALVAR .JSON", "SAVE .JSON"),
    ("Larp: falha D3D12 0x887A002B após iniciar com o proxy winmm.dll e o overlay do rádio.", "Larp: D3D12 failure 0x887A002B after starting with the winmm.dll proxy and the radio overlay."),
    ("VI DualSense Audio: a assinatura de roteamento de áudio não correspondeu; o mod não aplicou a alteração.", "VI DualSense Audio: the audio routing signature did not match; the mod did not apply the change."),
    ("Processando arquivos…", "Processing files…"),
    ("Arquivo grande: o início e o fim são mostrados; o meio foi omitido.", "Large file: the start and end are shown; the middle was omitted."),
    ("Arquivos ainda na instalação não serão apagados:", "Files still in the installation will not be deleted:"),
    ("Clique de novo para excluir: o manifesto, os arquivos guardados e a documentação do mod serão removidos. O jogo não é alterado.", "Click again to delete: the manifest, stored files and mod documentation will be removed. The game is not modified."),
    ("Este mod foi instalado fora do gerenciador. Os arquivos são listados, mas não são alterados.", "This mod was installed outside the manager. Files are listed but not modified."),
    ("LOCAL DO MOD (ARQUIVOS SEM PASTA DEFINIDA)", "MOD LOCATION (FILES WITHOUT A DEFINED FOLDER)"),
    ("ABRIR INSTRUÇÕES (OPEN INSTRUCTIONS)", "OPEN INSTRUCTIONS"),
    ("Instruções abertas: {}", "Instructions opened: {}"),
    ("Não foi possível abrir as instruções: {:#}", "Could not open the instructions: {:#}"),
    ("Arquivo de instruções ausente no pacote: {:#}", "Instruction file missing from the package: {:#}"),
    ("Nenhuma linha de erro evidente neste arquivo.", "No obvious error line in this file."),
    ("O autor documenta o Vodka padrão. Confirme o funcionamento nesta instalação.", "The author documents standard Vodka. Confirm it works in this installation."),
    ("Registra os arquivos próprios dele para permitir ativar e desativar pelo gerenciador.", "Registers its own files so the manager can enable and disable them."),
    ("Selecione um mod. Ativar, desativar e excluir ficam aqui, separados dos arquivos.", "Select a mod. Enable, disable and delete live here, apart from the files."),
    ("TEXTO DE INSTALAÇÃO (OPCIONAL — COLE AQUI O INSTALLATION:)", "INSTALLATION TEXT (OPTIONAL — PASTE THE INSTALLATION: HERE)"),
    ("VISE não detectado. O NMVI usa o VISE 0.7.1 no ambiente testado pelo autor.", "VISE not detected. NMVI uses VISE 0.7.1 in the author's tested environment."),
    ("Não informado.", "Not informed."),
    ("não informado", "not informed"),
    ("Nao informado", "Not informed"),
    ("Nenhum declarado.", "None declared."),
    ("nenhum declarado", "none declared"),
    ("ViceHook.", "ViceHook."),
    ("VISE.", "VISE."),
    ("Pasta mods ao lado de ViceHook.dll.", "mods folder next to ViceHook.dll."),
    ("Pasta mods do Vodka.", "Vodka's mods folder."),
    ("Pasta mods do VODKA (launcher: Mods > Open folder).", "VODKA's mods folder (launcher: Mods > Open folder)."),
    ("Pasta mods/ ao lado de vodka.exe (VODKA launcher: Mods > Open folder).", "mods/ folder next to vodka.exe (VODKA launcher: Mods > Open folder)."),
    ("Pasta plugins/ ao lado de vodka.exe (arquivo GrooveAnywhere.asi).", "plugins/ folder next to vodka.exe (file GrooveAnywhere.asi)."),
    ("Falha no log", "Log failure"),
    ("{} documentos guardados separadamente pelo gerenciador", "{} documents archived separately by the manager"),
    ("Destino ocupado ou reservado: {}", "Destination occupied or reserved: {}"),
    ("Desative o mod antes de excluir: {} ainda está na instalação.", "Disable the mod before deleting: {} is still in the installation."),
    ("ATUALIZAR MOD", "UPDATE MOD"),
    ("INSTALAR DEPENDÊNCIA", "INSTALL DEPENDENCY"),
    ("Mod já instalado: {} — ATUALIZAR substitui a versão atual{}.", "Mod already installed: {} — UPDATE replaces the current version{}."),
    ("{} arquivo(s) antigo(s) saem da instalação", "{} old file(s) leave the installation"),
    ("Mod atualizado e ativado.", "Mod updated and enabled."),
    ("Mod importado e ativado.", "Mod imported and enabled."),
    ("Mod já instalado: {} — instalar substitui a versão atual.", "Mod already installed: {} — installing replaces the current version."),
    ("Ignorado (já instalado por {}): {}", "Skipped (already installed by {}): {}"),
    ("Dependência instalada: {} — a instalação substituirá os arquivos desta versão{}.", "Installed dependency: {} — installation will replace the files from this version{}."),
    ("Será substituído: {}", "Will be replaced: {}"),
    ("{} ARQUIVOS SERÃO SUBSTITUÍDOS", "{} FILES WILL BE REPLACED"),
    ("CARREGADORES", "LOADERS"),
    ("configuração existente", "existing configuration"),
    ("A versão anterior será substituída. Um backup ficará na pasta .vice-mods.", "The previous version will be replaced. A backup will be kept in the .vice-mods folder."),
    ("Manter VISE e ViceHook quando compatível", "Keep VISE and ViceHook when compatible"),
    ("Substituir o carregador anterior", "Replace the previous loader"),
    ("A coexistência exige destinos separados e um único proxy xinput1_4.dll. Confira os avisos e a compatibilidade das versões.", "Coexistence requires separate destinations and a single xinput1_4.dll proxy. Review the warnings and version compatibility."),
    ("Escolha uma versão", "Choose a version"),
    ("Confira a compatibilidade com seu runner e mods.", "Check compatibility with your runner and mods."),
    ("DEPOIS", "LATER"),
    ("VER RELEASES", "VIEW RELEASES"),
    ("Nova versão do VIse Manager disponível: v{} (atual v{}). {}", "New VIse Manager version available: v{} (current v{}). {}"),
    ("Falha ao consultar atualização: {}", "Could not check for updates: {}"),
    ("O último release não é estável.", "The latest release is not stable."),
    ("Resposta de atualização inválida.", "Invalid update response."),
    ("Resposta de atualização grande demais.", "Update response is too large."),
    ("JOGO", "GAME"),
    ("Selecione o executável do launcher", "Select the launcher executable"),
    ("Selecione a pasta da instala??o deste launcher", "Select the installation folder for this launcher"),
    ("Selecione o executável do launcher em TROCAR INSTALAÇÃO.", "Select the launcher executable in CHANGE INSTALLATION."),
    ("Iniciado: {}", "Started: {}"),
    ("INICIAR JOGO", "START GAME"),
    ("JOGO ABERTO", "GAME RUNNING"),
    ("EM EXECUÇÃO", "RUNNING"),
    ("EXECUTÁVEL NÃO ENCONTRADO", "EXECUTABLE NOT FOUND"),
    ("Jogo iniciado por {}", "Game started with {}"),
    ("O jogo já está aberto ({}).", "The game is already running ({})."),
    ("Processo ativo: {}", "Active process: {}"),
    ("Abre {} pela pasta da instalação.", "Launches {} from the installation folder."),
    ("Selecione a instalação para iniciar o jogo por aqui.", "Select the installation to start the game from here."),
    ("Não encontrei larp-launcher.exe, vodka.exe ou outro executável da engine nesta instalação.", "Could not find larp-launcher.exe, vodka.exe, tequila.exe, victory.exe, darner.exe, clancy.exe or another engine executable in this installation."),
    ("Pasta da engine ou da instalação", "Engine or installation folder"),
    ("Aponte a pasta da instalação (Larp More Better, Vodka, Tequila, Victory, Darner, Clancy…) em TROCAR INSTALAÇÃO.", "Point to the installation folder (Larp More Better, Vodka, Tequila, Victory, Darner, Clancy…) via CHANGE INSTALLATION."),
    ("O executável do jogo (game_scarlett_master.exe) não foi encontrado. Coloque a pasta do jogo ao lado da instalação ou abra o launcher da engine uma vez para salvar o caminho.", "The game executable (game_scarlett_master.exe) was not found. Put the game folder next to the installation or open the engine launcher once to save the path."),
    ("O jogo (game_scarlett_master.exe) não foi encontrado nas pastas conhecidas; coloque a pasta do jogo ao lado da instalação ou abra o launcher da engine uma vez.", "The game (game_scarlett_master.exe) was not found in the known folders; put the game folder next to the installation or open the engine launcher once."),
    // Backups / snapshots
    ("BACKUPS", "BACKUPS"),
    ("SNAPSHOTS DA INSTALAÇÃO", "INSTALLATION SNAPSHOTS"),
    ("SEM BACKUPS", "NO BACKUPS"),
    ("CRIAR SNAPSHOT", "CREATE SNAPSHOT"),
    ("EXCLUIR SNAPSHOT", "DELETE SNAPSHOT"),
    ("Fechar aviso", "Dismiss notice"),
    ("Ficha {} exige ViceHook.dll, que não foi detectada nesta instalação nem no pacote.", "Entry {} requires ViceHook.dll, which was not found in this installation or in the package."),
    ("Ficha {} menciona ViceMenu, que não foi detectado.", "Entry {} mentions ViceMenu, which was not detected."),
    ("Este mod usa ViceHook, mas a instalação tem apenas VISE. Confira se o mod exige ViceHook.dll.", "This mod uses ViceHook, but only VISE was detected. Check whether the mod requires ViceHook.dll."),
    ("{} (mais recente)", "{} (latest)"),
    ("Mesclar VISE + ViceHook (experimental)", "Merge VISE + ViceHook (experimental)"),
    ("INSTALAR VISE + ViceHook", "Install VISE + ViceHook"),
    ("Instalar um único carregador", "Install one loader"),
    ("Somente {}", "{} only"),
    ("Versões anteriores", "Older versions"),
    ("Substitui os carregadores gerenciados, incluindo a mesclagem. Uma cópia de segurança será criada.", "Replaces managed loaders, including the merged installation. A backup will be created."),
    ("Esta instalação substituirá os carregadores gerenciados, incluindo a mesclagem. Uma cópia de segurança será criada.", "This installation will replace managed loaders, including the merged installation. A backup will be created."),
    ("O registro de {} está incompleto. Confira os arquivos antes de substituir o carregador.", "The record for {} is incomplete. Check its files before replacing the loader."),
    ("Experimental: combina o VISE com a DLL do ViceHook na raiz. O ViceMenu do ViceHook avulso fica fora do pacote. Desative o ViceHook avulso antes de instalar.", "Experimental: combines VISE with the ViceHook DLL in the game folder. The standalone ViceMenu is excluded. Disable standalone ViceHook before installing."),
    ("Desative o ViceHook avulso antes de mesclar: {}", "Disable standalone ViceHook before merging: {}"),
    ("Excluir permanentemente o snapshot {}?", "Permanently delete snapshot {}?"),
    ("Snapshot excluído: {}", "Snapshot deleted: {}"),
    ("RESTAURAR", "RESTORE"),
    ("COMPARAR", "COMPARE"),
    ("ESCOLHIDO", "SELECTED"),
    ("PASTA DOS SNAPSHOTS", "SNAPSHOTS FOLDER"),
    ("IGUAL AO SNAPSHOT", "SAME AS SNAPSHOT"),
    ("Criar snapshot", "Create snapshot"),
    ("O que guardar neste snapshot?", "What should this snapshot keep?"),
    ("Mods + Configs: guarda .vice-mods, pastas de mods e configs do loader.", "Mods + Configs: keeps .vice-mods, mod folders and loader configs."),
    ("Pasta completa: copia a pasta da engine sem logs, cache e backups.", "Full folder: copies the engine folder without logs, cache and backups."),
    ("Pasta completa", "Full folder"),
    ("Cancelar", "Cancel"),
    ("Clique em RESTAURAR de novo para confirmar. O estado atual será guardado em rollback-* antes de sobrescrever.", "Click RESTORE again to confirm. The current state will be saved to rollback-* before being overwritten."),
    ("O snapshot guarda .vice-mods, pastas de mods e configs do loader; o completo copia a pasta da engine sem logs, cache e backups.", "The snapshot keeps .vice-mods, mod folders and loader configs; the full one copies the engine folder without logs, cache and backups."),
    ("Escolha um snapshot para ver o que mudou desde ele.", "Pick a snapshot to see what changed since it."),
    ("Crie um snapshot antes de mexer nos mods: dá para voltar tudo com um clique.", "Create a snapshot before changing mods: you can roll everything back in one click."),
    ("Selecione a instalação para criar snapshots dos mods.", "Select the installation to create mod snapshots."),
    // Exportação
    ("EXPORTAR", "EXPORT"),
    ("Exportar lista de mods", "Export mod list"),
    ("Salvar lista de mods (.json)", "Save mod list (.json)"),
    ("Salvar lista de mods (.md)", "Save mod list (.md)"),
    ("Salvar lista de mods (.txt)", "Save mod list (.txt)"),
    ("Texto", "Text"),
    ("JSON (.json)", "JSON (.json)"),
    ("Markdown (.md)", "Markdown (.md)"),
    ("Texto (.txt)", "Text (.txt)"),
    ("Mods + Configs", "Mods + Configs"),
    // Mensagens de snapshot, avisos e erros que apareciam só em português.
    ("Pasta da engine completa", "Full engine folder"),
    ("Novo: {}", "New: {}"),
    ("Alterado: {}", "Changed: {}"),
    ("Removido: {}", "Removed: {}"),
    ("Feche o jogo antes de criar um snapshot.", "Close the game before creating a snapshot."),
    ("Feche o jogo antes de restaurar um snapshot.", "Close the game before restoring a snapshot."),
    ("Não foi possível copiar {}", "Could not copy {}"),
    ("Identificador inválido.", "Invalid identifier."),
    ("Snapshot não encontrado: {}", "Snapshot not found: {}"),
    ("Não foi possível guardar {}", "Could not save {}"),
    ("Arquivo ausente no snapshot: {}", "File missing from the snapshot: {}"),
    ("Não foi possível substituir {}", "Could not replace {}"),
    ("Não foi possível restaurar {}", "Could not restore {}"),
    ("Lista de mods salva em {}", "Mod list saved to {}"),
    ("{} arquivos · {} · {}", "{} files · {} · {}"),
    ("vazio", "empty"),
    ("Última restauração: estado anterior guardado em {}", "Last restore: previous state kept at {}"),
    ("MUDANÇAS ({})", "CHANGES ({})"),
    ("Snapshot criado: {} arquivos ({})", "Snapshot created: {} files ({})"),
    ("Snapshot restaurado. Estado anterior em {}", "Snapshot restored. Previous state at {}"),
    ("O Contratado agora pode ser ativado ou desativado aqui.", "The Contractor can now be enabled or disabled here."),
    ("Mais de um registro possui esta dependência. Resolva os registros antes de substituir.", "More than one record has this dependency. Resolve the records before replacing."),
    ("Backup preservado em {}", "Backup kept at {}"),
    ("Selecione a pasta com larp.exe, vodka.exe, tequila.exe, victory.exe, darner.exe, clancy.exe ou a pasta que contém bin.", "Select the folder with larp.exe, vodka.exe, tequila.exe, victory.exe, darner.exe, clancy.exe or the folder that contains bin."),
    ("{} (cópia em {} caminhos)", "{} (copy in {} paths)"),
    ("Executável do jogo não encontrado.", "Game executable not found."),
    ("Não foi possível iniciar {}", "Could not start {}"),
    ("{}. Alguns arquivos ficaram pendentes; atualize a lista e tente novamente.", "{}. Some files were left pending; refresh the list and try again."),
    ("Nome do backup inválido", "Invalid backup name"),
    ("Arquivo de backup é um link.", "Backup file is a link."),
    ("Pasta de backup inválida", "Invalid backup folder"),
    ("Registro contém link.", "Record contains a link."),
    ("Registro sem id", "Record without id"),
    ("Destino sem pasta.", "Destination has no folder."),
    ("Endereço de atualização inválido: {}", "Invalid update address: {}"),
    ("Página de release inesperada: {}", "Unexpected release page: {}"),
    ("Endereço não permitido: {}", "Address not allowed: {}"),
    ("Não foi possível abrir o navegador.", "Could not open the browser."),
    ("O navegador não aceitou o endereço.", "The browser did not accept the address."),
    ("O documento de instruções não está mais disponível neste pacote.", "The instructions document is no longer available in this package."),
    ("Notepad: {}", "Notepad: {}"),
    ("associação padrão: {}", "default association: {}"),
    ("Abrir com: {}", "Open with: {}"),
    ("Não foi possível abrir {}", "Could not open {}"),
    ("Arquivo não é um documento de texto: {}", "File is not a text document: {}"),
    ("Notepad não disponível fora do Windows", "Notepad not available outside Windows"),
    ("Abrir com não disponível fora do Windows", "Open with not available outside Windows"),
    ("ShellExecuteW retornou {} para {}", "ShellExecuteW returned {} for {}"),
    ("ShellExecuteW indisponível fora do Windows", "ShellExecuteW unavailable outside Windows"),
    ("Associação padrão indisponível fora do Windows", "Default association unavailable outside Windows"),
];


/// Frases comuns das fichas do catálogo (PT → EN), aplicadas na ordem (do mais
/// longo para o mais curto). Mantém nomes próprios (VISE, ViceHook, VODKA...).
static DATA_PHRASES: &[(&str, &str)] = &[
    ("Não informado. Importante: ficar perto do veículo e não deixá-lo sozinho por muito tempo — sair do carro por muito tempo faz perder a corrida, e se afastar muito a pé encerra o turno.", "Not informed. Important: stay close to the vehicle and do not leave it alone for too long — leaving the car for a long time loses the race, and walking far away ends the shift."),
    ("não se aplica — imagem para uso externo ao jogo (não há instalação)", "not applicable — image for use outside the game (no installation)"),
    ("não se aplica — vídeo para uso externo ao jogo (não há instalação)", "not applicable — video for use outside the game (no installation)"),
    ("nenhuma (mídia, não é mod)", "none (media, not a mod)"),
    ("não se aplica", "not applicable"),
    ("Nenhuma informada.", "None informed."),
    ("Nenhum declarado.", "None declared."),
    ("nenhum declarado", "none declared"),
    ("Nenhum informado.", "None informed."),
    ("nenhum informado", "none informed"),
    ("Não informado.", "Not informed."),
    ("não informado", "not informed"),
    ("Nao informado.", "Not informed."),
    ("nao informado", "not informed"),
    ("nenhum conflito declarado", "no declared conflict"),
    ("não há conflitos", "no conflicts"),
    ("sem conflitos", "no conflicts"),
    ("ou mais recente", "or newer"),
    ("ou mais novo", "or newer"),
    ("ou mais nova", "or newer"),
    ("ou superior", "or higher"),
    ("ou mais novos", "or newer"),
    ("a mesma pasta mods onde esta ViceHook.dll", "the same mods folder as ViceHook.dll"),
    ("a mesma pasta mods do ViceHook", "the same mods folder as ViceHook.dll"),
    ("pasta mods ao lado de ViceHook.dll", "mods folder next to ViceHook.dll"),
    ("Pasta mods ao lado de ViceHook.dll.", "mods folder next to ViceHook.dll."),
    ("Pasta scripts/ do VISE (copiar a pasta scripts do archive e mesclar).", "VISE scripts/ folder (copy the scripts folder from the archive and merge)."),
    ("Pasta scripts da instalação do VISE.", "VISE installation scripts folder."),
    ("pasta de scripts do VISE (ao lado do vise.ini, junto ao exe do jogo)", "VISE scripts folder (next to vise.ini, next to the game exe)"),
    ("pasta de plugins do VISE (onde fica vise_core.dll)", "VISE plugins folder (where vise_core.dll lives)"),
    ("Pasta plugins/ do VISE", "VISE plugins/ folder"),
    ("pasta scripts/ do VISE", "VISE scripts/ folder"),
    ("pasta de mods do launcher VODKA", "VODKA launcher mods folder"),
    ("pasta mods do VODKA", "VODKA mods folder"),
    ("pasta mods do Vodka", "Vodka mods folder"),
    ("Pasta mods do VODKA (launcher: Mods > Open folder).", "VODKA mods folder (launcher: Mods > Open folder)."),
    ("Pasta mods/ ao lado de vodka.exe (VODKA launcher: Mods > Open folder).", "mods/ folder next to vodka.exe (VODKA launcher: Mods > Open folder)."),
    ("Pasta plugins/ ao lado de vodka.exe (arquivo GrooveAnywhere.asi).", "plugins/ folder next to vodka.exe (file GrooveAnywhere.asi)."),
    ("pasta mods do jogo (a que tem ViceHook.dll)", "game mods folder (the one with ViceHook.dll)"),
    ("pasta mods do jogo (a mesma de ViceHook.dll)", "game mods folder (same one as ViceHook.dll)"),
    ("pasta mods ao lado do .exe principal do launcher (criar se nao existir)", "mods folder next to the launcher's main .exe (create it if missing)"),
    ("Raiz do VODKA: pasta mods/ e pasta plugins/.", "VODKA root: mods/ folder and plugins/ folder."),
    ("Pasta que contém darner.exe (mesclar as pastas plugins e scripts do ZIP).", "Folder containing darner.exe (merge the plugins and scripts folders from the ZIP)."),
    ("Ver instruções dentro do archive (a ficha não informa caminhos).", "See instructions inside the archive (the entry does not list paths)."),
    ("Substitui o Bink2Scarlett.dll original.", "Replaces the original Bink2Scarlett.dll."),
    ("ViceHook e Kerosene (ViceHook vem incluído no Kerosene).", "ViceHook and Kerosene (ViceHook is included in Kerosene)."),
    ("ViceMenu para ajustar distâncias e pagamentos de cada profissão", "ViceMenu to adjust distances and payments for each job"),
    ("VODKA\\scripts\\ (pasta de scripts do VODKA)", "VODKA\\scripts\\ (VODKA scripts folder)"),
    ("VODKA Launcher (testado na v0.7.7); VISE VI Script Extender recomendado v0.7.1+.", "VODKA Launcher (tested on v0.7.7); VISE VI Script Extender recommended v0.7.1+."),
    ("vicerpf instalado primeiro.", "vicerpf installed first."),
    ("VISE com plugins/vise-luau.asi instalado; Pear Desktop.", "VISE with plugins/vise-luau.asi installed; Pear Desktop."),
    ("VISE (instalar pelo launcher VODKA: Mods > VISE); VODKA 0.7.x; build do jogo 1.0.2.1", "VISE (install via the VODKA launcher: Mods > VISE); VODKA 0.7.x; game build 1.0.2.1"),
    ("Qualquer um na rede pode abrir a página; não encaminhar a porta para a internet.", "Anyone on the network can open the page; do not forward the port to the internet."),
    ("Pode sobrescrever saves existentes ao copiar a pasta victory/darner.", "Can overwrite existing saves when copying the victory/darner folder."),
    ("Pode sobrescrever o save existente ao copiar a pasta victory.", "Can overwrite the existing save when copying the victory folder."),
    ("Pode sobrescrever saves existentes ao copiar a pasta victory.", "Can overwrite existing saves when copying the victory folder."),
    ("Se aparecer 'Plugin off', verificar se o Menyoo carregou ifruit_gameshark.dll.", "If 'Plugin off' appears, check whether Menyoo loaded ifruit_gameshark.dll."),
    ("Pasta mods do Vodka.", "Vodka mods folder."),
    ("Pasta mods do VODKA.", "VODKA mods folder."),
    ("Pasta mods/", "mods/ folder"),
    ("Pasta plugins/", "plugins/ folder"),
    ("Pasta scripts/", "scripts/ folder"),
    ("Pasta mods", "mods folder"),
    ("Pasta plugins", "plugins folder"),
    ("Pasta scripts", "scripts folder"),
    ("Pasta do jogo", "game folder"),
    ("Pasta raiz", "root folder"),
    ("pasta mods", "mods folder"),
    ("pasta plugins", "plugins folder"),
    ("pasta scripts", "scripts folder"),
    ("pasta do jogo", "game folder"),
    ("ao lado de ViceHook.dll", "next to ViceHook.dll"),
    ("ao lado de", "next to"),
    ("copiar a pasta", "copy the folder"),
    ("copiar os arquivos", "copy the files"),
    ("copiar o conteúdo", "copy the contents"),
    ("copiar o arquivo", "copy the file"),
    ("copiar a", "copy the"),
    ("copiar", "copy"),
    ("mesclar", "merge"),
    ("do archive", "from the archive"),
    ("do ZIP", "from the ZIP"),
    ("do zip", "from the zip"),
    ("do arquivo", "from the file"),
    ("no archive", "in the archive"),
    ("no ZIP", "in the ZIP"),
    ("na pasta", "in the folder"),
    ("para a pasta", "to the folder"),
    ("em plugins/", "in plugins/"),
    ("em plugins", "in plugins"),
    ("em mods/", "in mods/"),
    ("em mods", "in mods"),
    ("em scripts/", "in scripts/"),
    ("em scripts", "in scripts"),
    ("na raiz", "in the root"),
    ("na pasta raiz", "in the root folder"),
    ("pasta do runner", "runner folder"),
    ("pasta da engine", "engine folder"),
    ("pasta bin", "bin folder"),
    ("instalador", "installer"),
    ("instalar o VISE", "install VISE"),
    ("instalar VISE", "install VISE"),
    ("instalar o ViceHook", "install ViceHook"),
    ("instalar", "install"),
    ("instalação", "installation"),
    ("instalado", "installed"),
    ("rodar", "run"),
    ("executar", "run"),
    ("extrair", "extract"),
    ("descompactar", "unpack"),
    ("arrastar", "drag"),
    ("sincronismo automático", "automatic sync"),
    ("ninguém", "nobody"),
    ("testado", "tested"),
    ("testada", "tested"),
    ("compatível", "compatible"),
    ("conflita", "conflicts"),
    ("conflitos", "conflicts"),
    ("conflito", "conflict"),
    ("não testado", "not tested"),
    ("não testada", "not tested"),
    ("versão do jogo", "game version"),
    ("versão", "version"),
    ("autor", "author"),
    ("ficha", "entry"),
    ("requer", "requires"),
    ("exige", "requires"),
    ("precisa de", "needs"),
    ("precisa", "needs"),
    ("dependências", "dependencies"),
    ("dependência", "dependency"),
    ("aplicativo", "application"),
    ("imagens", "images"),
    ("imagem", "image"),
    ("mídia", "media"),
    ("midia", "media"),
    ("jogo", "game"),
    ("menu", "menu"),
    ("a raiz", "the root"),
    ("a pasta", "the folder"),
    ("o arquivo", "the file"),
    ("os arquivos", "the files"),
    ("arquivos", "files"),
    ("arquivo", "file"),
    ("carregar", "load"),
    ("carregador", "loader"),
    ("salvar", "save"),
    ("saves", "saves"),
    ("save", "save"),
    ("perfil", "profile"),
    ("jogador", "player"),
    ("alternativa", "alternative"),
    ("recomendado", "recommended"),
    ("recomendada", "recommended"),
    ("obrigatório", "required"),
    ("opcional", "optional"),
    ("antes de", "before"),
    ("depois de", "after"),
    ("durante", "during"),
    ("não", "not"),
    ("Não", "Not"),
];

/// Palavras comuns das fichas (PT → EN), aplicadas com fronteira de palavra
/// depois das frases. Capitalização do texto original é preservada.
static DATA_WORDS: &[(&str, &str)] = &[
    ("a", "a"),
    ("o", "the"),
    ("e", "and"),
    ("de", "of"),
    ("do", "of the"),
    ("da", "of the"),
    ("dos", "of the"),
    ("das", "of the"),
    ("em", "in"),
    ("no", "in the"),
    ("na", "in the"),
    ("nos", "in the"),
    ("nas", "in the"),
    ("para", "to"),
    ("pra", "to"),
    ("com", "with"),
    ("que", "that"),
    ("por", "by"),
    ("pelo", "by the"),
    ("pela", "by the"),
    ("ou", "or"),
    ("se", "if"),
    ("ao", "to the"),
    ("aos", "to the"),
    ("um", "a"),
    ("uma", "a"),
    ("uns", "some"),
    ("umas", "some"),
    ("não", "not"),
    ("nao", "not"),
    ("já", "already"),
    ("ja", "already"),
    ("só", "only"),
    ("so", "only"),
    ("é", "is"),
    ("eh", "is"),
    ("são", "are"),
    ("sao", "are"),
    ("ser", "be"),
    ("tem", "has"),
    ("ter", "have"),
    ("pode", "can"),
    ("podem", "can"),
    ("mais", "more"),
    ("sem", "without"),
    ("como", "as"),
    ("também", "also"),
    ("tambem", "also"),
    ("até", "up to"),
    ("ate", "up to"),
    ("outro", "other"),
    ("outros", "others"),
    ("outra", "another"),
    ("outras", "others"),
    ("mesmo", "same"),
    ("mesma", "same"),
    ("mesmos", "same"),
    ("mesmas", "same"),
    ("sobre", "onto"),
    ("entre", "between"),
    ("após", "after"),
    ("apos", "after"),
    ("antes", "before"),
    ("depois", "after"),
    ("dentro", "inside"),
    ("fora", "outside"),
    ("onde", "where"),
    ("quando", "when"),
    ("cada", "each"),
    ("tudo", "everything"),
    ("todos", "all"),
    ("todas", "all"),
    ("todo", "all"),
    ("toda", "all"),
    ("ficar", "stay"),
    ("fique", "stay"),
    ("fazer", "do"),
    ("usar", "use"),
    ("usa", "uses"),
    ("use", "use"),
    ("agora", "now"),
    ("este", "this"),
    ("esta", "this"),
    ("estes", "these"),
    ("estas", "these"),
    ("esse", "this"),
    ("essa", "this"),
    ("seu", "your"),
    ("sua", "your"),
    ("seus", "your"),
    ("suas", "your"),
    ("qualquer", "any"),
    ("devem", "should"),
    ("deve", "should"),
    ("precisa", "needs"),
    ("precisam", "need"),
    ("nada", "nothing"),
    ("nenhum", "no"),
    ("nenhuma", "no"),
    ("primeiro", "first"),
    ("primeira", "first"),
    ("segundo", "second"),
    ("segunda", "second"),
    ("novo", "new"),
    ("nova", "new"),
    ("novos", "new"),
    ("novas", "new"),
    ("recente", "recent"),
    ("recentes", "recent"),
    ("antigo", "old"),
    ("antiga", "old"),
    ("instalar", "install"),
    ("instale", "install"),
    ("instalado", "installed"),
    ("instalada", "installed"),
    ("instalação", "installation"),
    ("instalacao", "installation"),
    ("arquivo", "file"),
    ("arquivos", "files"),
    ("pasta", "folder"),
    ("pastas", "folders"),
    ("jogo", "game"),
    ("jogos", "games"),
    ("script", "script"),
    ("scripts", "scripts"),
    ("plugin", "plugin"),
    ("plugins", "plugins"),
    ("mod", "mod"),
    ("mods", "mods"),
    ("menu", "menu"),
    ("menus", "menus"),
    ("versão", "version"),
    ("versao", "version"),
    ("build", "build"),
    ("builds", "builds"),
    ("camada", "layer"),
    ("camadas", "layers"),
    ("copiar", "copy"),
    ("copie", "copy"),
    ("colocar", "place"),
    ("coloque", "place"),
    ("colocado", "placed"),
    ("mover", "move"),
    ("mova", "move"),
    ("remover", "remove"),
    ("remova", "remove"),
    ("apagar", "delete"),
    ("apague", "delete"),
    ("baixar", "download"),
    ("baixe", "download"),
    ("extrair", "extract"),
    ("extraia", "extract"),
    ("descompactar", "unpack"),
    ("rodar", "run"),
    ("rode", "run"),
    ("executar", "run"),
    ("executa", "runs"),
    ("arrastar", "drag"),
    ("arraste", "drag"),
    ("abrir", "open"),
    ("abra", "open"),
    ("fechar", "close"),
    ("feche", "close"),
    ("reiniciar", "restart"),
    ("funciona", "works"),
    ("funcionar", "work"),
    ("funcionam", "work"),
    ("testado", "tested"),
    ("testada", "tested"),
    ("compatível", "compatible"),
    ("compativel", "compatible"),
    ("compatíveis", "compatible"),
    ("conflita", "conflicts"),
    ("conflito", "conflict"),
    ("conflitos", "conflicts"),
    ("requer", "requires"),
    ("exige", "requires"),
    ("exigido", "required"),
    ("exigida", "required"),
    ("recomenda", "recommends"),
    ("recomendado", "recommended"),
    ("recomendada", "recommended"),
    ("recomendáveis", "recommended"),
    ("opcional", "optional"),
    ("obrigatório", "required"),
    ("obrigatorio", "required"),
    ("inclui", "includes"),
    ("incluído", "included"),
    ("incluida", "included"),
    ("embutido", "built-in"),
    ("contém", "contains"),
    ("contem", "contains"),
    ("tenha", "have"),
    ("usando", "using"),
    ("usado", "used"),
    ("usada", "used"),
    ("evitar", "avoid"),
    ("evite", "avoid"),
    ("desligar", "disable"),
    ("desligado", "disabled"),
    ("desligada", "disabled"),
    ("desativar", "disable"),
    ("desativado", "disabled"),
    ("desative", "disable"),
    ("ativar", "enable"),
    ("ativado", "enabled"),
    ("ative", "enable"),
    ("ligado", "on"),
    ("ligar", "turn on"),
    ("ligue", "turn on"),
    ("desligue", "turn off"),
    ("selecionar", "select"),
    ("selecione", "select"),
    ("escolher", "choose"),
    ("escolha", "choose"),
    ("marcar", "check"),
    ("marque", "check"),
    ("manter", "keep"),
    ("mantenha", "keep"),
    ("preserve", "keep"),
    ("preservar", "keep"),
    ("substituir", "replace"),
    ("substitui", "replaces"),
    ("substitua", "replace"),
    ("substituição", "replacement"),
    ("sobrescrever", "overwrite"),
    ("sobrescreve", "overwrites"),
    ("mesclar", "merge"),
    ("mescle", "merge"),
    ("criar", "create"),
    ("crie", "create"),
    ("criado", "created"),
    ("salvar", "save"),
    ("salve", "save"),
    ("save", "save"),
    ("saves", "saves"),
    ("perfil", "profile"),
    ("jogador", "player"),
    ("jogadores", "players"),
    ("launcher", "launcher"),
    ("carregador", "loader"),
    ("carregar", "load"),
    ("carrega", "loads"),
    ("carregado", "loaded"),
    ("carregada", "loaded"),
    ("aplicar", "apply"),
    ("aplicado", "applied"),
    ("aplicativo", "application"),
    ("app", "app"),
    ("imagem", "image"),
    ("imagens", "images"),
    ("vídeo", "video"),
    ("mídia", "media"),
    ("midia", "media"),
    ("exemplo", "example"),
    ("forma", "way"),
    ("modo", "mode"),
    ("tela", "screen"),
    ("botão", "button"),
    ("botao", "button"),
    ("botões", "buttons"),
    ("arquivo.", "file."),
    ("erro", "error"),
    ("falha", "failure"),
    ("falhar", "fail"),
    ("problema", "problem"),
    ("aparecer", "appear"),
    ("aparece", "appears"),
    ("mostrar", "show"),
    ("mostra", "shows"),
    ("recurso", "feature"),
    ("recursos", "features"),
    ("opção", "option"),
    ("opções", "options"),
    ("opcao", "option"),
    ("configuração", "configuration"),
    ("configuracoes", "configurations"),
    ("config", "config"),
    ("raiz", "root"),
    ("item", "item"),
    ("lado", "side"),
    ("utilizar", "use"),
    ("utiliza", "uses"),
    ("utilizado", "used"),
    ("neste", "in this"),
    ("nesta", "in this"),
    ("nesse", "in this"),
    ("nesses", "in these"),
    ("assim", "so"),
    ("então", "then"),
    ("entao", "then"),
    ("junto", "together"),
    ("juntos", "together"),
    ("última", "last"),
    ("último", "last"),
    ("ultima", "last"),
    ("ultimo", "last"),
    ("conforme", "as"),
    ("ambos", "both"),
    ("ambas", "both"),
    ("dois", "two"),
    ("duas", "two"),
    ("três", "three"),
    ("tres", "three"),
    ("porque", "because"),
    ("pois", "because"),
    ("caso", "if"),
    ("possível", "possible"),
    ("possivel", "possible"),
    ("provavelmente", "probably"),
    ("new", "new"),
    ("compatibilidade", "compatibility"),
    ("iniciar", "start"),
    ("apenas", "only"),
    ("diretório", "directory"),
    ("diretamente", "directly"),
    ("controle", "control"),
    ("controles", "controls"),
    ("padrão", "default"),
    ("cópia", "copy"),
    ("compactado", "compressed"),
    ("suportado", "supported"),
    ("suportados", "supported"),
    ("necessário", "required"),
    ("testados", "tested"),
    ("enviar", "send"),
    ("conta", "account"),
    ("telefone", "phone"),
    ("rodando", "running"),
    ("própria", "own"),
    ("próprio", "own"),
    ("automaticamente", "automatically"),
    ("câmera", "camera"),
    ("teclado", "keyboard"),
    ("pausa", "pause"),
    ("história", "story"),
    ("suporte", "support"),
    ("nome", "name"),
    ("avisa", "warns"),
    ("configurações", "settings"),
    ("ainda", "still"),
    ("aberto", "open"),
    ("pede", "asks"),
    ("antigas", "old"),
    ("versões", "versions"),
    ("lugar", "place"),
    ("abre", "opens"),
    ("voltar", "back"),
    ("código", "code"),
    ("nunca", "never"),
    ("música", "music"),
    ("substituindo", "replacing"),
    ("suporta", "supports"),
    ("encontra", "finds"),
    ("completo", "full"),
    ("volante", "steering wheel"),
    ("contra", "against"),
    ("executável", "executable"),
    ("biblioteca", "library"),
    ("personagem", "character"),
    ("missões", "missions"),
    ("missão", "mission"),
    ("oficial", "official"),
    ("verificados", "verified"),
    ("baseado", "based"),
    ("deixar", "leave"),
    ("desliga", "disables"),
    ("emulador", "emulator"),
    ("opcionais", "optional"),
    ("incluindo", "including"),
    ("aviso", "warning"),
    ("declarados", "declared"),
    ("atualizar", "update"),
    ("lista", "list"),
    ("apontar", "point"),
    ("teclas", "keys"),
    ("nomes", "names"),
    ("pacote", "package"),
    ("gatilhos", "triggers"),
    ("texto", "text"),
    ("funcional", "functional"),
    ("mantendo", "keeping"),
    ("direto", "direct"),
    ("funções", "functions"),
    ("variante", "variant"),
    ("numa", "in a"),
    ("modifica", "modifies"),
    ("roupa", "outfit"),
    ("corpo", "body"),
    ("suportados", "supported"),
    ("navegador", "browser"),
    ("inteiro", "full"),
    ("carregamento", "loading"),
    ("injetor", "injector"),
    ("acha", "finds"),
    ("ajustes", "settings"),
    ("início", "start"),
    ("compartilhado", "shared"),
    ("cita", "mentions"),
    ("adiciona", "adds"),
    ("corrige", "fixes"),
    ("remove", "removes"),
    ("detecta", "detects"),
    ("incompatível", "incompatible"),
    ("progresso", "progress"),
    ("altera", "changes"),
    ("enquanto", "while"),
    ("aberta", "open"),
    ("tiver", "if"),
    ("volta", "returns"),
    ("trocar", "swap"),
    ("registra", "registers"),
    ("teste", "test"),
    ("linha", "line"),
    ("ficam", "are"),
    ("funcionando", "working"),
    ("algumas", "some"),
    ("testou", "tested"),
    ("idioma", "language"),
    ("usuário", "user"),
    ("dados", "data"),
    ("modelo", "model"),
    ("reinstalar", "reinstall"),
    ("restaurar", "restore"),
    ("dinheiro", "money"),
    ("confirmar", "confirm"),
    ("parte", "part"),
    ("separadamente", "separately"),
    ("personagens", "characters"),
    ("testes", "tests"),
    ("somente", "only"),
    ("memória", "memory"),
    ("alvo", "target"),
    ("guarda", "keeps"),
    ("ordem", "order"),
    ("portátil", "portable"),
    ("cores", "colors"),
    ("capítulo", "chapter"),
    ("volta", "returns"),
    ("escolhe", "chooses"),
    ("enquanto", "while"),
    ("verificar", "check"),
    ("verifica", "checks"),
    ("sempre", "always"),
    ("difícil", "difficult"),
    ("simples", "simple"),
    ("vário", "various"),
    ("várias", "multiple"),
    ("vários", "several"),
    ("quatro", "four"),
    ("direita", "right"),
    ("esquerda", "left"),
    ("carro", "car"),
    ("veículo", "vehicle"),
    ("veículos", "vehicles"),
    ("rua", "street"),
    ("mapa", "map"),
    ("roupas", "outfits"),
    ("cabeça", "head"),
    ("tamanho", "size"),
    ("fonte", "source"),
    ("textos", "texts"),
    ("página", "page"),
    ("porta", "port"),
    ("internet", "internet"),
    ("rede", "network"),
    ("online", "online"),
    ("conexão", "connection"),
    ("acesso", "access"),
    ("permissão", "permission"),
    ("senha", "password"),
    ("usuário", "user"),
    ("comando", "command"),
    ("comandos", "commands"),
    ("janela", "window"),
    ("janelas", "windows"),
    ("tecla", "key"),
    ("atalho", "shortcut"),
    ("atalhos", "shortcuts"),
    ("clique", "click"),
    ("ajuste", "adjust"),
    ("ajustar", "adjust"),
    ("configurar", "configure"),
    ("configure", "configure"),
    ("habilitar", "enable"),
    ("habilite", "enable"),
    ("execute", "run"),
    ("localiza", "locates"),
    ("copia", "copies"),
    ("localizar", "locate"),
    ("considere", "consider"),
    ("considere", "consider"),
];
