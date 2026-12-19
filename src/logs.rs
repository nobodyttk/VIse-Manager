//! Coleta de logs da instalação para a aba "Logs" do gerenciador.
//!
//! Hoje o gerenciador só lia `play.log.err` e `vise.log` para extrair uma linha
//! de falha por mod. A aba Logs mostra o que existe no disco: logs do launcher,
//! `vise.log`, `ViceHook.log`, `shvi.log`, `Kerosene\...`, logs de mods na pasta
//! da engine e ao lado de cada DLL/ASI em `mods/`, `plugins/`, `shvi/plugins/`.
//! Também destaca linhas de erro como pista para o mod que não funcionou.

use crate::library::Runner;
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// Quantos bytes ler (início + fim) de cada arquivo de log.
const LIMIT: u64 = 512 * 1024;
/// Alguns logs gigantes do launcher passam de dezenas de MB; lemos só um trecho.
const MAX_TOTAL: u64 = 48 * 1024 * 1024;

pub struct LogFile {
    pub label: String,
    pub path: PathBuf,
    pub size: u64,
    pub text: String,
    pub clipped: bool,
}

#[derive(Default)]
pub struct LogBook {
    pub files: Vec<LogFile>,
    /// linhas de erro encontradas por arquivo de log (pista para o usuário).
    pub clues: BTreeMap<PathBuf, Vec<String>>,
}

fn read_tail(path: &Path) -> (String, bool) {
    let Ok(mut file) = fs::File::open(path) else {
        return (String::new(), false);
    };
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut bytes = Vec::new();
    let _ = (&mut file).take(LIMIT).read_to_end(&mut bytes);
    let mut clipped = false;
    if size > LIMIT {
        clipped = true;
        bytes.push(b'\n');
        let start = size.saturating_sub(LIMIT);
        if file.seek(SeekFrom::Start(start)).is_ok() {
            let mut tail = Vec::new();
            let _ = file.take(LIMIT).read_to_end(&mut tail);
            bytes.extend_from_slice(&tail);
        }
    }
    (String::from_utf8_lossy(&bytes).into_owned(), clipped)
}

/// Linha que parece um erro/alerta relevante para o usuário.
fn error_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    const KEYS: &[&str] = &[
        "error",
        "failed",
        "failure",
        "not found",
        "cannot",
        "can't",
        "denied",
        "crash",
        "exception",
        "did not load",
        "refused",
        "mismatch",
        "panic",
        "fatal",
        "unrecognized",
        "unsupported",
        "not_supported",
        "missing",
        "invalid",
        "0x887a",
        "erro",
        "falha",
    ];
    KEYS.iter().any(|k| lower.contains(k))
}

fn is_log_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".log")
        || n.ends_with(".log.err")
        || n.ends_with(".log.txt")
        || n.ends_with("_log.txt")
        || n.starts_with("log.txt")
        || n == "crashes.log"
        || n.ends_with("-crash.txt")
        || n.ends_with("crash.txt")
}

fn add_file(book: &mut LogBook, label: Option<&str>, path: &Path, seen: &mut Vec<PathBuf>, budget: &mut u64) {
    let key = path.to_string_lossy().to_ascii_lowercase();
    if seen.iter().any(|p| p.to_string_lossy().to_ascii_lowercase() == key) {
        return;
    }
    let Ok(meta) = fs::metadata(path) else { return };
    if !meta.is_file() {
        return;
    }
    let size = meta.len();
    if *budget == 0 {
        return;
    }
    *budget = budget.saturating_sub(size.min(MAX_TOTAL).max(1));
    seen.push(path.to_path_buf());
    let (text, clipped) = read_tail(path);
    let clues: Vec<String> = text
        .lines()
        .filter(|l| error_line(l))
        .take(200)
        .map(|l| l.trim().chars().take(300).collect())
        .collect();
    book.clues.insert(path.to_path_buf(), clues);
    let label = label
        .map(str::to_owned)
        .unwrap_or_else(|| {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
    book.files.push(LogFile {
        label,
        path: path.to_path_buf(),
        size,
        text,
        clipped,
    });
}

fn scan_logs(dir: &Path, depth: u8, book: &mut LogBook, seen: &mut Vec<PathBuf>, budget: &mut u64) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut names: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    names.sort();
    for p in names {
        if p.is_dir() {
            scan_logs(&p, depth - 1, book, seen, budget);
        } else if is_log_name(&p.file_name().unwrap_or_default().to_string_lossy()) {
            add_file(book, None, &p, seen, budget);
        }
    }
}

impl LogBook {
    /// Coleta os logs do runner. Nunca falha: arquivos ausentes são ignorados.
    pub fn read(runner: &Runner) -> Self {
        let mut book = Self::default();
        let mut seen = Vec::new();
        let mut budget = MAX_TOTAL;
        let engine = &runner.engine;
        let root = &runner.root;

        // Logs bem conhecidos do launcher/engine e dos carregadores (CODEX/pergunte §6).
        let launcher = [
            (root.join("logs/play.log.err"), "Larp · play.log.err"),
            (root.join("logs/play.log.err.prev"), "Larp · play.log.err.prev"),
            (root.join("logs/play.log"), "Larp · play.log"),
            (root.join("logs/launcher.log"), "Launcher · launcher.log"),
            (root.join("logs/system.log"), "Launcher · system.log"),
            (root.join("data/7952987A/crashes.log"), "Larp · crashes.log"),
            (engine.join("vise.log"), "VISE · vise.log"),
            (engine.join("mods/ViceHook.log"), "ViceHook · mods/ViceHook.log"),
            (engine.join("mods/ViceHook-crash.txt"), "ViceHook · crash"),
            (engine.join("ViceHook.log"), "ViceHook · ViceHook.log"),
            (engine.join("shvi/shvi.log"), "ScriptHook VI · shvi/shvi.log"),
            (engine.join("shvi.log"), "ScriptHook VI · shvi.log"),
            (engine.join("Kerosene.log"), "Kerosene · Kerosene.log"),
            (engine.join("mods/Kerosene.log"), "Kerosene · mods/Kerosene.log"),
            (engine.join("mods/vicerpf_mods.log"), "vicerpf · vicerpf_mods.log"),
            (engine.join("vicerpf_mods.log"), "vicerpf · vicerpf_mods.log"),
            (engine.join("radio_mod_log.txt"), "Rádio · radio_mod_log.txt"),
            (engine.join("ReShade.log"), "ReShade · ReShade.log"),
        ];
        for (path, label) in launcher {
            add_file(&mut book, Some(label), &path, &mut seen, &mut budget);
        }

        // Varredura: logs de mods dentro das pastas de mods do runner.
        for rel in ["mods", "plugins", "scripts", "shvi", "bin/mods", "bin/plugins"] {
            let dir = engine.join(rel);
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            let mut names: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            names.sort();
            for entry in names {
                if entry.is_dir() {
                    // Arquivos de log dentro da pasta (ex.: mods/Kerosene/*.log) e,
                    // para mods de script (mods/scripts/<mod>/...), um nível extra.
                    let depth = if rel.contains("scripts") { 2 } else { 1 };
                    scan_logs(&entry, depth, &mut book, &mut seen, &mut budget);
                } else if is_log_name(&entry.file_name().unwrap_or_default().to_string_lossy()) {
                    add_file(&mut book, None, &entry, &mut seen, &mut budget);
                }
            }
        }

        // Raiz do runner e da engine (ex.: logs de instaladores, runner.log).
        for dir in [root, engine] {
            let Ok(entries) = fs::read_dir(dir) else { continue };
            let mut names: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            names.sort();
            for p in names {
                if p.is_file() && is_log_name(&p.file_name().unwrap_or_default().to_string_lossy()) {
                    add_file(&mut book, None, &p, &mut seen, &mut budget);
                }
            }
        }

        book
    }

    pub fn total_clues(&self) -> usize {
        self.clues.values().map(Vec::len).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_error_lines_and_finds_logs() {
        assert!(error_line("[ERROR] plugin 'x.asi' rejected host ABI"));
        assert!(error_line("Mod Foo did not load (Windows error 126)"));
        assert!(error_line("[WARN] failed to parse vise.ini"));
        assert!(!error_line("[INFO] loaded plugin vise-menu.asi"));
        assert!(is_log_name("ViceHook.log"));
        assert!(is_log_name("radio_mod_log.txt"));
        assert!(is_log_name("ViceHook-crash.txt"));
        assert!(!is_log_name("recipe.txt"));
    }
}
