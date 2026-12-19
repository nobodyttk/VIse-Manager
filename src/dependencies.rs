use crate::{
    library::Runner,
    package::{self, Destination, File, Package},
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dependency {
    ViceHook,
    Vise,
    Nmvi,
}

struct Release {
    url: &'static str,
    filename: &'static str,
    sha256: &'static str,
}

impl Dependency {
    pub const ALL: [Self; 3] = [Self::ViceHook, Self::Vise, Self::Nmvi];

    pub fn label(self) -> &'static str {
        match self {
            Self::ViceHook => "ViceHook + ViceMenu 0.14.2",
            Self::Vise => "VISE 0.7.1",
            Self::Nmvi => "NMVI 0.2.0",
        }
    }

    fn release(self) -> Release {
        match self {
            Self::ViceHook => Release {
                url: "https://github.com/0x000NULL/vicehook/releases/download/v0.14.2/ViceHook-0.14.2-windows-x64.zip",
                filename: "ViceHook-0.14.2-windows-x64.zip",
                sha256: "4f49292fbbd9d245a2abe21ee5958385a3c66d6228f0fe56c822621a4e96fc9e",
            },
            Self::Vise => Release {
                url: "https://github.com/letilav0/VISE/releases/download/v0.7.1/VISE-Runner-Bundle-0.7.1-windows-x64.zip",
                filename: "VISE-Runner-Bundle-0.7.1-windows-x64.zip",
                sha256: "fe435141e72282498aea1e2e82fd5a4058b3642964179a5935f323ef9100d2ad",
            },
            Self::Nmvi => Release {
                url: "https://github.com/sjackp/nmvi/releases/download/v0.2.0/NMVI-Native-Menus-VI-0.2.0.zip",
                filename: "NMVI-Native-Menus-VI-0.2.0.zip",
                sha256: "b113e2a02127bc2c18ad560677cab7cdd97526dc4655aa99af2b0958cda02423",
            },
        }
    }

    pub fn download(self) -> Result<(Package, PathBuf)> {
        let base =
            PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA indisponível.")?);
        let cache = package::safe_target(&base, Path::new("Vice Mods/downloads"))?;
        fs::create_dir_all(&cache)?;
        let path = self.download_to(&cache)?;
        Ok((Package::open(&path)?, path))
    }

    fn download_to(self, folder: &Path) -> Result<PathBuf> {
        let release = self.release();
        let dest = package::safe_target(folder, Path::new(release.filename))?;
        if dest.is_file() && verify(&dest, release.sha256)? {
            return Ok(dest);
        }
        let temp = tempfile::NamedTempFile::new_in(folder)?;
        #[cfg(windows)]
        let curl =
            PathBuf::from(std::env::var_os("SystemRoot").context("SystemRoot indisponível.")?)
                .join("System32/curl.exe");
        #[cfg(not(windows))]
        let curl = PathBuf::from("curl");
        let output = package::hidden_command(curl)
            .args([
                "--fail",
                "--location",
                "--silent",
                "--show-error",
                "--connect-timeout",
                "20",
                "--max-time",
                "120",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-filesize",
                "67108864",
                "--output",
            ])
            .arg(temp.path())
            .arg(release.url)
            .output()
            .context("O curl do sistema não pôde ser iniciado.")?;
        ensure!(
            output.status.success(),
            "Falha no download de {}: {}",
            self.label(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
        ensure!(
            verify(temp.path(), release.sha256)?,
            "O SHA-256 não corresponde ao release oficial de {}.",
            self.label()
        );
        // An invalid cached copy is replaced only after the new copy is verified.
        temp.persist(&dest)?;
        Ok(dest)
    }

    pub fn plan(self, package: &Package, runner: Option<&Runner>) -> Result<Vec<File>> {
        match self {
            Self::ViceHook => {
                let mut plan = vec![];
                for name in ["ViceHook.dll", "ViceMenu.asi"] {
                    let source = package.payload_file(&Path::new("bin").join(name))?;
                    plan.push(File {
                        from: source,
                        to: Path::new("mods").join(name),
                    });
                }
                plan.push(File {
                    from: package.payload_file(Path::new("LICENSE"))?,
                    to: PathBuf::from("licenses/ViceHook/LICENSE"),
                });
                if let Some(runner) = runner {
                    let mut missing = Vec::with_capacity(plan.len());
                    for file in plan {
                        let dest = package::safe_target(&runner.engine, &file.to)?;
                        if dest.is_file() && verify(&dest, &digest(&file.from)?)? {
                            continue;
                        }
                        missing.push(file);
                    }
                    return Ok(missing);
                }
                Ok(plan)
            }
            Self::Vise => {
                let mut plan = package.plan(Destination::Auto, runner.is_some_and(Runner::vise))?;
                plan.retain(|f| {
                    f.to.starts_with("plugins")
                        || f.to.starts_with("profiles")
                        || f.to.starts_with("licenses")
                        || f.to.starts_with("scripts/lib")
                        || ["vise.ini", "xinput1_4.dll", "vise_core.dll"]
                            .iter()
                            .any(|n| f.to == Path::new(n))
                });
                ensure!(
                    plan.iter().any(|f| f.to == Path::new("vise_core.dll")),
                    "O pacote VISE não contém o núcleo."
                );
                Ok(plan)
            }
            Self::Nmvi => package.plan(Destination::Auto, runner.is_some_and(Runner::vise)),
        }
    }
}

fn verify(path: &Path, expected: &str) -> Result<bool> {
    Ok(digest(path)? == expected)
}

fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub fn needed<'a>(paths: impl IntoIterator<Item = &'a Path>, runner: &Runner) -> Vec<Dependency> {
    let paths: Vec<_> = paths
        .into_iter()
        .filter(|p| !crate::compat::inactive(p))
        .collect();
    let has = |name| {
        paths
            .iter()
            .any(|p| p.file_name().is_some_and(|f| f.eq_ignore_ascii_case(name)))
    };
    let in_folder = |folder| {
        paths
            .iter()
            .any(|p| p.iter().any(|f| f.eq_ignore_ascii_case(folder)))
    };
    let marina = has("brianmarina.asi");
    let nmvi = marina || has("NMVI.asi");
    let groove = has("GrooveAnywhere.asi");
    let mut result = vec![];
    let menu = has("RydeMissionsBank.asi")
        || in_folder("ryde_missions")
        || has("ViceJobsBank.asi")
        || in_folder("vicejobs");
    let hook = nmvi
        || has("CalyMenu.asi")
        || has("Octane.asi")
        || has("Kerosene.asi")
        || has("ViceMenu.asi");
    // ViceHook presente sem ViceMenu na mesma pasta mods também exige o pacote oficial
    // (o ViceMenu acompanha o ViceHook; sem ele os Lua mods e o menu não carregam).
    let hook_incomplete = (has("ViceHook.dll") || runner.vicehook()) && runner.vice_menu_folders().is_empty();
    if (!has("ViceHook.dll") && !runner.vicehook() && (menu || hook) && runner.vice_menu_folders().is_empty())
        || hook_incomplete
    {
        result.push(Dependency::ViceHook);
    }
    if !has("vise_core.dll")
        && (groove
            || nmvi
            || has("ViceDealerships.asi")
            || has("fr-keep-launcher.asi")
            || paths
                .iter()
                .any(|p| package::extension(p) == "luau" && p.starts_with("scripts")))
        && !runner.vise()
    {
        result.push(Dependency::Vise);
    }
    if marina && !has("NMVI.asi") && !runner.engine.join("mods/NMVI.asi").is_file() {
        result.push(Dependency::Nmvi);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn myryde_recommends_only_its_missing_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Larp");
        fs::create_dir_all(root.join("mods")).unwrap();
        fs::write(root.join("larp.exe"), []).unwrap();
        let runner = Runner::open(&root).unwrap();
        let files = [
            Path::new("mods/RydeMissionsBank.asi"),
            Path::new("mods/scripts/ryde_missions/main.lua"),
        ];
        if runner.vice_menu_folders().is_empty() {
            assert_eq!(needed(files, &runner), vec![Dependency::ViceHook]);
        }
        fs::write(root.join("mods/ViceHook.dll"), []).unwrap();
        fs::write(root.join("mods/ViceMenu.asi"), []).unwrap();
        assert!(needed(files, &runner).is_empty());
    }

    #[test]
    #[ignore = "consulta ao release oficial pelo curl"]
    fn official_downloads() {
        let cache = tempfile::tempdir().unwrap();
        for dep in Dependency::ALL {
            let downloaded = dep.download_to(cache.path()).unwrap();
            assert!(verify(&downloaded, dep.release().sha256).unwrap());
            let pack = Package::open(&downloaded).unwrap();
            let plan = dep.plan(&pack, None).unwrap();
            assert!(!plan.is_empty());
            assert!(
                plan.iter()
                    .all(|f| package::runner_destination(&f.to) || package::is_document(&f.to))
            );
            let reused = dep.download_to(cache.path()).unwrap();
            assert_eq!(reused, downloaded);
            println!(
                "{}: {} arquivos, SHA-256 verificado",
                dep.label(),
                plan.len()
            );
        }
    }
}
