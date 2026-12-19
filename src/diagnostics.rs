use crate::library::Runner;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Diagnostics(BTreeMap<String, String>);

fn read_sample(path: &Path) -> String {
    const LIMIT: u64 = 512 * 1024;
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut bytes = Vec::new();
    let _ = (&mut file).take(LIMIT).read_to_end(&mut bytes);
    if size > LIMIT {
        bytes.push(b'\n');
        if file
            .seek(SeekFrom::Start(size.saturating_sub(LIMIT)))
            .is_ok()
        {
            let _ = file.take(LIMIT).read_to_end(&mut bytes);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Diagnostics {
    pub fn read(runner: &Runner) -> Self {
        let mut found = Self::default();
        let engine_log = read_sample(&runner.root.join("logs/play.log.err"));
        found.add_lines("Larp", &engine_log);
        if engine_log.contains("0x887A002B")
            && engine_log.contains("proxy beside larp")
            && read_sample(&runner.engine.join("radio_mod_log.txt")).contains("Overlay klar")
        {
            found.0.insert("winmm".into(),
                "Larp: falha D3D12 0x887A002B após iniciar com o proxy winmm.dll e o overlay do rádio.".into());
        }
        found.add_lines("VISE", &read_sample(&runner.engine.join("vise.log")));
        if read_sample(&runner.engine.join("mods/VI-DualSenseAudio.log"))
            .contains("Route signature mismatch")
        {
            found.0.insert("vi-dualsenseaudio".into(),
                "VI DualSense Audio: a assinatura de roteamento de áudio não correspondeu; o mod não aplicou a alteração.".into());
        }
        found
    }

    pub fn for_files<'a>(&'a self, files: &'a [PathBuf]) -> impl Iterator<Item = &'a str> {
        files.iter().filter_map(move |file| {
            let stem = file.file_stem()?.to_str()?.to_ascii_lowercase();
            self.0.get(&stem).map(String::as_str)
        })
    }

    fn add_lines(&mut self, loader: &str, text: &str) {
        for line in text.lines() {
            let parsed = if let Some((stem, error)) = line
                .trim()
                .strip_prefix("Mod ")
                .and_then(|s| s.split_once(" did not load (Windows error "))
            {
                error
                    .split_once(')')
                    .map(|(code, _)| (stem, crate::tr!("erro Windows {}", code)))
            } else if let Some((file, status)) = line
                .trim()
                .strip_prefix("[ERROR] plugin '")
                .and_then(|s| s.split_once("' "))
                && (status.contains("abi_mismatch")
                    || status.contains("initialization failed")
                    || status.starts_with("rejected host ABI")
                    || status.starts_with("failed to load"))
            {
                Path::new(file)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .map(|stem| (stem, status.to_owned()))
            } else {
                None
            };
            if let Some((stem, text)) = parsed {
                self.0.insert(
                    stem.to_ascii_lowercase(),
                    format!("{loader}: {stem} — {}", crate::i18n::t(&text)),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_real_failure_signatures_and_matches_file_names() {
        let mut report = Diagnostics::default();
        report.add_lines(
            "Larp",
            "Mod RydeMissionsBank did not load (Windows error 126): running without it.",
        );
        report.add_lines("VISE", "[ERROR] plugin 'GrooveAnywhere.asi' rejected host ABI 1.6 (vise_plugin_init returned abi_mismatch)\n[ERROR] plugin 'VI-DualSenseOverlay.asi' initialization failed (vise_plugin_init returned not_supported)");
        let files = [
            PathBuf::from("mods/RydeMissionsBank.asi"),
            PathBuf::from("plugins/GrooveAnywhere.asi"),
            PathBuf::from("plugins/VI-DualSenseOverlay.asi"),
        ];
        assert_eq!(report.for_files(&files).count(), 3);
        assert!(
            report.for_files(&files).any(|line| {
                line.contains("Windows 126") || line.contains("Windows error 126")
            })
        );
        assert!(
            report
                .for_files(&files)
                .any(|line| line.contains("abi_mismatch"))
        );
        assert!(
            report
                .for_files(&files)
                .any(|line| line.contains("not_supported"))
        );
    }
}
