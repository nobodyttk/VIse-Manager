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
    Vice0281,
    Vice019,
    Vice018,
    Vice017,
    Vice016,
    Vice015,
    Vice014,
    Vice013,
    Vise097,
    Vise09,
    Vise08,
    Vise07,
    Vise062,
    Vise06,
    Vise052,
}

struct Release<'a> {
    url: &'a str,
    filename: &'a str,
    sha256: &'a str,
}

impl Release<'_> {
    fn mirror_url(&self) -> Option<String> {
        if let Some(asset) = self.url.strip_prefix("https://github.com/0x000NULL/vicehook/releases/download/") {
            return Some(format!("https://projects.ethanaldrich.net/vicehook/releases/{asset}"));
        }
        if self.url == Dependency::Vise097.release().url {
            return Some(format!("https://ghfast.top/{}", self.url));
        }
        None
    }
}

#[derive(Clone)]
pub struct OfficialRelease {
    pub dependency: Dependency,
    pub label: String,
    url: String,
    filename: String,
    sha256: String,
}

impl OfficialRelease {
    fn asset(&self) -> Release<'_> {
        Release { url: &self.url, filename: &self.filename, sha256: &self.sha256 }
    }
}

pub fn displayed_label(releases: &[OfficialRelease], dependency: Dependency) -> &str {
    releases.iter().find(|entry| entry.dependency == dependency)
        .map_or(dependency.label(), |entry| entry.label.as_str())
}

pub fn merged_vise_plan(vise: &Package, hook: &Package, runner: Option<&Runner>) -> Result<Vec<File>> {
    let mut plan = Dependency::Vise.plan(vise, runner)?;
    let bridge = plan.iter_mut().find(|file| file.to == Path::new("ViceHook.dll"))
        .context("O pacote do VISE não contém ViceHook.dll na raiz.")?;
    bridge.from = hook.payload_file(Path::new("bin/ViceHook.dll"))?;
    Ok(plan)
}

#[derive(serde::Deserialize)]
struct GithubRelease {
    tag_name: String,
    assets: Vec<GithubAsset>,
}

#[derive(serde::Deserialize)]
struct GithubAsset {
    name: String,
    digest: Option<String>,
}

pub fn latest_releases() -> Vec<OfficialRelease> {
    [
        (Dependency::ViceHook, "0x000NULL/vicehook", "ViceHook", "ViceHook-", "-windows-x64.zip"),
        (Dependency::Vise, "letilav0/VISE", "VISE", "VISE-Runner-Bundle-", "-windows-x64.zip"),
        (Dependency::Nmvi, "sjackp/nmvi", "NMVI", "NMVI-Native-Menus-VI-", ".zip"),
    ]
    .into_iter()
    .filter_map(|(dependency, repo, label, prefix, suffix)| {
        let output = package::hidden_command(system_curl().ok()?)
            .args(["--fail", "--silent", "--show-error", "--proto", "=https",
                "--max-time", "8", "--max-filesize", "1048576", "--user-agent", "VIse-Manager"])
            .arg(format!("https://api.github.com/repos/{repo}/releases/latest"))
            .output().ok()?;
        if !output.status.success() {
            return None;
        }
        let release: GithubRelease = serde_json::from_slice(&output.stdout).ok()?;
        let version = release.tag_name.strip_prefix('v').unwrap_or(&release.tag_name);
        if version.split('.').count() != 3
            || !version.split('.').all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return None;
        }
        let filename = format!("{prefix}{version}{suffix}");
        let asset = release.assets.into_iter().find(|asset| asset.name == filename)?;
        let digest = asset.digest.as_deref()?.strip_prefix("sha256:")?;
        if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        Some(OfficialRelease {
            dependency,
            label: format!("{label} {version}"),
            url: format!("https://github.com/{repo}/releases/download/{}/{filename}", release.tag_name),
            filename,
            sha256: digest.to_ascii_lowercase(),
        })
    })
    .collect()
}

fn system_curl() -> Result<PathBuf> {
    #[cfg(windows)]
    return Ok(PathBuf::from(std::env::var_os("SystemRoot").context("SystemRoot indisponível.")?)
        .join("System32/curl.exe"));
    #[cfg(not(windows))]
    Ok(PathBuf::from("curl"))
}

impl Dependency {
    #[cfg(test)]
    pub const ALL: [Self; 3] = [Self::ViceHook, Self::Vise, Self::Nmvi];

    pub fn label(self) -> &'static str {
        match self {
            Self::ViceHook => "ViceHook + ViceMenu 0.14.2",
            Self::Vise => "VISE 0.7.1",
            Self::Nmvi => "NMVI 0.2.0",
            Self::Vice0281 => "ViceHook 0.28.1",
            Self::Vice019 => "ViceHook 0.19.0",
            Self::Vice018 => "ViceHook 0.18.0",
            Self::Vice017 => "ViceHook 0.17.0",
            Self::Vice016 => "ViceHook 0.16.0",
            Self::Vice015 => "ViceHook 0.15.0",
            Self::Vice014 => "ViceHook 0.14.0",
            Self::Vice013 => "ViceHook 0.13.0",
            Self::Vise097 => "VISE 0.9.7",
            Self::Vise09 => "VISE 0.9.0",
            Self::Vise08 => "VISE 0.8.0",
            Self::Vise07 => "VISE 0.7.0",
            Self::Vise062 => "VISE 0.6.2",
            Self::Vise06 => "VISE 0.6.0",
            Self::Vise052 => "VISE 0.5.2",

        }
    }

    pub const CHOICES: [Self; 18] = [Self::ViceHook, Self::Vise, Self::Nmvi, Self::Vice0281, Self::Vice019, Self::Vice018, Self::Vice017, Self::Vice016, Self::Vice015, Self::Vice014, Self::Vice013, Self::Vise097, Self::Vise09, Self::Vise08, Self::Vise07, Self::Vise062, Self::Vise06, Self::Vise052];

    pub fn is_vicehook(self) -> bool { matches!(self, Self::ViceHook | Self::Vice0281 | Self::Vice019 | Self::Vice018 | Self::Vice017 | Self::Vice016 | Self::Vice015 | Self::Vice014 | Self::Vice013) }

    pub fn anchor(self) -> &'static str {
        if self.is_vicehook() { "vicehook.dll" } else if self == Self::Nmvi { "nmvi.asi" } else { "vise_core.dll" }
    }

    fn release(self) -> Release<'static> {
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
            Self::Vice0281 => Release { url: "https://github.com/0x000NULL/vicehook/releases/download/v0.28.1/ViceHook-0.28.1-windows-x64.zip", filename: "ViceHook-0.28.1-windows-x64.zip", sha256: "1f680106b9502a3d7cdaec89749875ab07e2cb22f9b08ca73a4272abf6870834" },
            Self::Vice019 => Release { url: "https://github.com/0x000NULL/vicehook/releases/download/v0.19.0/ViceHook-0.19.0-windows-x64.zip", filename: "ViceHook-0.19.0-windows-x64.zip", sha256: "37493d61d3ef9b5b9c15f8d40140da1c1e6bc9d5ed7d80e8d1bb5e2074a13db9" },
            Self::Vice018 => Release { url: "https://github.com/0x000NULL/vicehook/releases/download/v0.18.0/ViceHook-0.18.0-windows-x64.zip", filename: "ViceHook-0.18.0-windows-x64.zip", sha256: "e867c96399dd0d56584a245642f0fa811d411cd100a9ebb5941800bca266c9fa" },
            Self::Vice017 => Release { url: "https://github.com/0x000NULL/vicehook/releases/download/v0.17.0/ViceHook-0.17.0-windows-x64.zip", filename: "ViceHook-0.17.0-windows-x64.zip", sha256: "a8b412d630ae227b20fa67519c8aa5416a8bbc1b15a0f3e7bb9c2d67bf2bdd98" },
            Self::Vice016 => Release { url: "https://github.com/0x000NULL/vicehook/releases/download/v0.16.0/ViceHook-0.16.0-windows-x64.zip", filename: "ViceHook-0.16.0-windows-x64.zip", sha256: "4fa126e6b98758d00d206f69216d058ff5ecac5e9813737cae55c7c8803a2311" },
            Self::Vice015 => Release { url: "https://github.com/0x000NULL/vicehook/releases/download/v0.15.0/ViceHook-0.15.0-windows-x64.zip", filename: "ViceHook-0.15.0-windows-x64.zip", sha256: "5f35da6a9e4788bd4fc4a3ece8a729143221390f12138390295e70a8fda650ca" },
            Self::Vice014 => Release { url: "https://github.com/0x000NULL/vicehook/releases/download/v0.14.0/ViceHook-0.14.0-windows-x64.zip", filename: "ViceHook-0.14.0-windows-x64.zip", sha256: "c49565a51da332bc838ce322700faa8c8259f4898b311d6ed2ce27e52a61a6f4" },
            Self::Vice013 => Release { url: "https://github.com/0x000NULL/vicehook/releases/download/v0.13.0/ViceHook-0.13.0-windows-x64.zip", filename: "ViceHook-0.13.0-windows-x64.zip", sha256: "725f55add1ff8e90c45ffe5382a5797b8c4266d627b22d7039505d7f0b505c1f" },
            Self::Vise097 => Release { url: "https://github.com/letilav0/VISE/releases/download/v0.9.7/VISE-Runner-Bundle-0.9.7-windows-x64.zip", filename: "VISE-Runner-Bundle-0.9.7-windows-x64.zip", sha256: "22a939caae53e8982e54e299b98d354dc501dd2632234c28a84c3f2228f204e8" },
            Self::Vise09 => Release { url: "https://github.com/letilav0/VISE/releases/download/v0.9.0/VISE-Runner-Bundle-0.9.0-windows-x64.zip", filename: "VISE-Runner-Bundle-0.9.0-windows-x64.zip", sha256: "267dc614118ade7307a99246eaee01c975920d6eba5134f08eb2efddff7bce6d" },
            Self::Vise08 => Release { url: "https://github.com/letilav0/VISE/releases/download/v0.8.0/VISE-Runner-Bundle-0.8.0-windows-x64.zip", filename: "VISE-Runner-Bundle-0.8.0-windows-x64.zip", sha256: "307b6ffc63b6cdb5e80cef568051075104ba65164b2d52c5b6fd64345b084982" },
            Self::Vise07 => Release { url: "https://github.com/letilav0/VISE/releases/download/v0.7.0/VISE-Runner-Bundle-0.7.0-windows-x64.zip", filename: "VISE-Runner-Bundle-0.7.0-windows-x64.zip", sha256: "d1ddfb7445850dcedd5c878cdb4b8bff5840b5a0667f5c795371a9e5050bd9ec" },
            Self::Vise062 => Release { url: "https://github.com/letilav0/VISE/releases/download/v0.6.2/VISE-Runner-Bundle-0.6.2-windows-x64.zip", filename: "VISE-Runner-Bundle-0.6.2-windows-x64.zip", sha256: "55b56d9967b983a8c5e0f09a433e051b9914887eb33e6e427603b5f421fc5cb2" },
            Self::Vise06 => Release { url: "https://github.com/letilav0/VISE/releases/download/v0.6.0/VISE-Runner-Bundle-0.6.0-windows-x64.zip", filename: "VISE-Runner-Bundle-0.6.0-windows-x64.zip", sha256: "b4ca6e45c62f8eab523cbfc78bdc386831e7e908ee271f745964c14f002515ae" },
            Self::Vise052 => Release { url: "https://github.com/letilav0/VISE/releases/download/v0.5.2/VISE-Runner-Bundle-0.5.2-windows-x64.zip", filename: "VISE-Runner-Bundle-0.5.2-windows-x64.zip", sha256: "715c8f97e31bfd4db2ae50a44c9996ab4cdf128b8e2601503694243ea89fef4e" },
            Self::Nmvi => Release {
                url: "https://github.com/sjackp/nmvi/releases/download/v0.2.0/NMVI-Native-Menus-VI-0.2.0.zip",
                filename: "NMVI-Native-Menus-VI-0.2.0.zip",
                sha256: "b113e2a02127bc2c18ad560677cab7cdd97526dc4655aa99af2b0958cda02423",
            },
        }
    }

    pub fn download(self, official: Option<&OfficialRelease>) -> Result<(Package, PathBuf)> {
        let base =
            PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA indisponível.")?);
        let cache = package::safe_target(&base, Path::new("Vice Mods/downloads"))?;
        fs::create_dir_all(&cache)?;
        let path = if let Some(official) = official {
            self.download_release(&cache, official.asset())?
        } else {
            self.download_to(&cache)?
        };
        Ok((Package::open(&path)?, path))
    }

    fn download_to(self, folder: &Path) -> Result<PathBuf> {
        self.download_release(folder, self.release())
    }

    fn download_release(self, folder: &Path, release: Release<'_>) -> Result<PathBuf> {
        let dest = package::safe_target(folder, Path::new(release.filename))?;
        if dest.is_file() && verify(&dest, release.sha256)? {
            return Ok(dest);
        }
        let mirror = release.mirror_url();
        let mut failures = Vec::new();
        for url in std::iter::once(release.url).chain(mirror.as_deref()) {
            match self.fetch_verified(folder, url, release.sha256) {
                Ok(temp) => {
                    // Replace the cache only after verifying the full archive.
                    temp.persist(&dest)?;
                    return Ok(dest);
                }
                Err(error) => failures.push(format!("{url}: {error:#}")),
            }
        }
        anyhow::bail!("Falha no download de {}: {}", release.filename, failures.join("\n"))
    }

    fn fetch_verified(&self, folder: &Path, url: &str, sha256: &str) -> Result<tempfile::NamedTempFile> {
        let temp = tempfile::NamedTempFile::new_in(folder)?;
        let output = package::hidden_command(system_curl()?)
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
            .arg(url)
            .output()
            .context("O curl do sistema não pôde ser iniciado.")?;
        ensure!(
            output.status.success(),
            "Falha no download de {}: {}",
            self.label(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
        ensure!(
            verify(temp.path(), sha256)?,
            "O SHA-256 não corresponde ao release oficial de {}.",
            self.label()
        );
        Ok(temp)
    }

    pub fn plan(self, package: &Package, runner: Option<&Runner>) -> Result<Vec<File>> {
        match self {
            Self::ViceHook | Self::Vice0281 | Self::Vice019 | Self::Vice018 | Self::Vice017 | Self::Vice016 | Self::Vice015 | Self::Vice014 | Self::Vice013 => {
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
                Ok(plan)
            }
            Self::Vise | Self::Vise097 | Self::Vise09 | Self::Vise08 | Self::Vise07 | Self::Vise062 | Self::Vise06 | Self::Vise052 => {
                let mut plan = package.plan(Destination::Auto, runner.is_some_and(Runner::vise))?;
                plan.retain(|f| {
                    f.to.starts_with("plugins")
                        || f.to.starts_with("profiles")
                        || f.to.starts_with("licenses")
                        || f.to.starts_with("scripts/lib")
                        || ["vise.ini", "xinput1_4.dll", "vise_core.dll", "ViceHook.dll"]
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
    if (menu && !has("ViceMenu.asi") && runner.vice_menu_folders().is_empty())
        || (hook && !has("ViceHook.dll") && !runner.has_vicehook_runtime())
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
    #[ignore = "baixa versões adicionais dos autores"]
    fn selectable_recent_releases_have_supported_layout() {
        let cache = tempfile::tempdir().unwrap();
        for dep in [Dependency::Vice019, Dependency::Vise09] {
            let path = dep.download_to(cache.path()).unwrap();
            let pack = Package::open(&path).unwrap();
            let plan = dep.plan(&pack, None).unwrap();
            assert!(!plan.is_empty(), "{}", dep.label());
        }
    }

    #[test]
    #[ignore = "baixa os releases atuais dos três projetos oficiais"]
    fn latest_official_downloads() {
        let cache = tempfile::tempdir().unwrap();
        let releases = latest_releases();
        assert_eq!(releases.len(), 3);
        for release in releases {
            let path = release.dependency.download_release(cache.path(), release.asset()).unwrap();
            let package = Package::open(&path).unwrap();
            assert!(!release.dependency.plan(&package, None).unwrap().is_empty());
            println!("{}", release.label);
        }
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
