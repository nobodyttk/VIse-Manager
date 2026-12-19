//! Aviso de nova versão no próprio programa, no mesmo espírito do updater do VODKA
//! (skuza-oss/vodka: `launcher/src-tauri/src/updater.rs` e `updater/history.rs`):
//! consulta o release mais recente na API do GitHub, aceita só release estável
//! (tag `vX.Y.Z`, não draft nem prerelease), compara a versão em SemVer e expõe
//! um aviso que a interface mostra com botões "Depois" / "Ver releases".
//!
//! Diferença proposital: o Vice Mods não se substitui sozinho. O aviso aponta
//! para a página de releases; o download/restauração fica a cargo do usuário.
//! A consulta usa o `curl.exe` do Windows (mesma abordagem de `dependencies.rs`).
//!
//! O repositório de releases vem de `VICE_MODS_REPO` (variável de ambiente) ou de
//! `GITHUB_REPO`, para funcionar tanto num fork quanto no repositório oficial.

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Repositório padrão de releases do Vice Mods.
pub const DEFAULT_REPO: &str = "nobodyttk/VIse-Manager";

const MAX_RESPONSE: u64 = 2 * 1024 * 1024;

const ALLOWED_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

pub fn repo() -> String {
    ["VICE_MODS_REPO", "GITHUB_REPO"]
        .iter()
        .find_map(|key| {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        })
        .unwrap_or_else(|| DEFAULT_REPO.to_owned())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_name: String,
    pub release_url: String,
    pub notes: String,
    pub asset_url: Option<String>,
    pub asset_size: Option<u64>,
    pub checksums_url: Option<String>,
    /// "GitHub" (ou outro host) que respondeu.
    pub source: String,
}

/// Só hosts de release conhecidos (https). Nunca abre/baixa outra origem.
pub fn allowed_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    ALLOWED_HOSTS.contains(&host)
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: String,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => std::cmp::Ordering::Equal,
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                (false, false) => compare_prerelease(&self.pre, &other.pre),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// SemVer 2.0.0: identificadores numéricos por valor (beta.2 < beta.10),
/// numéricos antes de alfanuméricos, prefixo curto antes do longo.
fn compare_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    let mut left = a.split('.');
    let mut right = b.split('.');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) => {
                let ord = compare_identifier(x, y);
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn compare_identifier(a: &str, b: &str) -> std::cmp::Ordering {
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    match (numeric(a), numeric(b)) {
        (true, true) => {
            let x = a.trim_start_matches('0');
            let y = b.trim_start_matches('0');
            x.len()
                .cmp(&y.len())
                .then_with(|| x.cmp(y))
                .then_with(|| a.cmp(b))
        }
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}

pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let stripped = stripped
        .split_once('+')
        .map_or(stripped, |(v, _)| v)
        .trim();
    let (core, pre) = match stripped.split_once('-') {
        Some((c, p)) => (c, p.to_owned()),
        None => (stripped, String::new()),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        pre,
    })
}

/// `latest` é mais novo que `current`?
pub fn is_newer(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

/// Tag estável `vX.Y.Z` (ex.: `v0.3.10`): rejeita `0.4.0`, `0.4`, `0.4.0-rc1`, `0.4.0+meta`.
pub fn stable_tag(tag: &str) -> Option<SemVer> {
    let version = parse_semver(tag)?;
    (tag == format!("v{}.{}.{}", version.major, version.minor, version.patch)).then_some(version)
}

fn releases_url(source: &str, repo: &str) -> String {
    match source {
        "GitHub" => format!("https://api.github.com/repos/{repo}/releases/latest"),
        _ => format!("https://{source}/repos/{repo}/releases/latest"),
    }
}

fn page_url(source: &str, repo: &str) -> String {
    match source {
        "GitHub" => format!("https://github.com/{repo}/releases"),
        _ => format!("https://{source}/{repo}/releases"),
    }
}

fn curl() -> std::path::PathBuf {
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        return std::path::PathBuf::from(root).join("System32/curl.exe");
    }
    std::path::PathBuf::from("curl")
}

/// Consulta o release mais recente do repositório (GitHub API).
pub fn check_for(repo: &str) -> Result<UpdateInfo> {
    let api = releases_url("GitHub", repo);
    ensure!(allowed_url(&api), "Endereço de atualização inválido: {}", api);
    let output = crate::package::hidden_command(curl())
        .args([
            "--fail",
            "--location",
            "--silent",
            "--show-error",
            "--connect-timeout",
            "10",
            "--max-time",
            "20",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-filesize",
            "2097152",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "X-GitHub-Api-Version: 2022-11-28",
            "-H",
            concat!("User-Agent: VIse-Manager/", env!("CARGO_PKG_VERSION")),
        ])
        .arg(&api)
        .output()
        .context("O curl do sistema não pôde ser iniciado.")?;
    ensure!(
        output.status.success(),
        "Falha ao consultar atualização: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    ensure!(
        output.stdout.len() as u64 <= MAX_RESPONSE,
        "Resposta de atualização grande demais."
    );
    let release: Release = serde_json::from_slice(&output.stdout)
        .context("Resposta de atualização inválida.")?;
    info("GitHub", repo, release, CURRENT_VERSION)
}

fn info(source: &str, repo: &str, release: Release, current: &str) -> Result<UpdateInfo> {
    let tag = release.tag_name.as_str();
    ensure!(
        !release.draft && !release.prerelease && stable_tag(tag).is_some(),
        "O último release não é estável."
    );
    let page = page_url(source, repo);
    let release_url = format!("{page}/tag/{tag}");
    ensure!(
        release.html_url == release_url,
        "Página de release inesperada: {}",
        release.html_url
    );
    let asset = |name: &str| -> Option<&Asset> {
        let mut matches = release
            .assets
            .iter()
            .filter(|a| a.name.eq_ignore_ascii_case(name));
        let file = matches.next()?;
        (matches.next().is_none() && file.name == name && allowed_url(&file.browser_download_url))
            .then_some(file)
    };
    let zip = asset("VIse-Manager-win64.zip")
        .or_else(|| asset("VIse-Manager.zip"))
        .or_else(|| asset("vice-mods-win64.zip"))
        .or_else(|| asset("vice-mods.zip"));
    let sums = asset("SHA256SUMS.txt");
    let latest_version = tag[1..].to_owned();
    Ok(UpdateInfo {
        current_version: current.to_owned(),
        update_available: is_newer(current, &latest_version),
        latest_version,
        release_name: release
            .name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| tag.to_owned()),
        release_url,
        notes: release.body.unwrap_or_default(),
        asset_url: zip.map(|a| a.browser_download_url.clone()),
        asset_size: zip.map(|a| a.size),
        checksums_url: sums.map(|a| a.browser_download_url.clone()),
        source: source.to_owned(),
    })
}

/// Resumo de uma linha das notas (primeira linha não vazia, sem markdown básico).
pub fn release_summary(info: &UpdateInfo) -> String {
    let line = info
        .notes
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("<!--"));
    let Some(line) = line else {
        return info.release_name.clone();
    };
    let mut text = line.to_owned();
    // [texto](url) -> texto
    while let Some(start) = text.find('[') {
        let Some(mid) = text[start..].find("](") else { break };
        let Some(end) = text[start + mid..].find(')') else { break };
        let label = text[start + 1..start + mid].to_owned();
        let close = start + mid + end;
        text = format!("{}{}{}", &text[..start], label, &text[close + 1..]);
    }
    text = text
        .trim_start_matches(|c: char| "-*+ ".contains(c))
        .replace(['*', '`'], "");
    if text.is_empty() {
        info.release_name.clone()
    } else {
        text
    }
}

/// Abre uma URL no navegador padrão. Só aceita hosts de release conhecidos.
pub fn open(url: &str) -> Result<()> {
    ensure!(allowed_url(url), "Endereço não permitido: {}", url);
    #[cfg(windows)]
    {
        let status = crate::package::hidden_command("cmd")
            .args(["/C", "start", "", url])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .context("Não foi possível abrir o navegador.")?;
        ensure!(status.success(), "O navegador não aceitou o endereço.");
    }
    #[cfg(not(windows))]
    {
        let _ = url;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(tag: &str) -> Release {
        let repo = DEFAULT_REPO;
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            name: None,
            body: None,
            html_url: format!("https://github.com/{repo}/releases/tag/{tag}"),
            assets: [
                ("vice-mods-win64.zip", 42),
                ("SHA256SUMS.txt", 10),
            ]
            .into_iter()
            .map(|(name, size)| Asset {
                name: name.into(),
                size,
                browser_download_url: format!("https://github.com/{repo}/releases/download/{tag}/{name}"),
            })
            .collect(),
        }
    }

    #[test]
    fn new_release_name_is_detected_and_newer_version_notified() {
        let mut release = fixture("v0.4.0");
        release.assets[0].name = "VIse-Manager-win64.zip".into();
        release.assets[0].browser_download_url = format!("https://github.com/{DEFAULT_REPO}/releases/download/v0.4.0/VIse-Manager-win64.zip");
        let result = info("GitHub", DEFAULT_REPO, release, "0.3.2").unwrap();
        assert!(result.update_available);
        assert!(result.asset_url.unwrap().ends_with("/VIse-Manager-win64.zip"));
        assert_eq!(releases_url("GitHub", DEFAULT_REPO), "https://api.github.com/repos/nobodyttk/VIse-Manager/releases/latest");
    }

    #[test]
    fn semver_ordering_handles_v_prefix_and_prereleases() {
        assert!(is_newer("0.1.1", "0.2.0"));
        assert!(is_newer("0.1.1", "v0.2.0"));
        assert!(is_newer("0.2.9", "0.2.10"));
        assert!(is_newer("0.2.0-beta.1", "0.2.0"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.2.0", "0.1.9"));
        assert!(!is_newer("0.2.0", "0.2.0-rc.1"));
        assert!(!is_newer("0.2.0", "not-a-version"));
    }

    #[test]
    fn prerelease_numbers_compare_by_value() {
        assert!(is_newer("0.6.0-beta.2", "0.6.0-beta.10"));
        assert!(!is_newer("0.6.0-beta.10", "0.6.0-beta.2"));
        assert!(is_newer("1.0.0-alpha.99999999999999999999998", "1.0.0-alpha.99999999999999999999999"));
    }

    #[test]
    fn stable_tag_is_canonical_vx_y_z() {
        assert!(stable_tag("v0.3.10").is_some());
        assert!(stable_tag("v1.0.0").is_some());
        for tag in ["0.4.0", "v0.4", "v00.4.0", "V0.4.0", "v0.4.0-rc.1", "v0.4.0+meta", "v0.4.0 ", "latest"] {
            assert!(stable_tag(tag).is_none(), "{tag}");
        }
    }

    #[test]
    fn accepts_only_releases_from_the_expected_repository_and_hosts() {
        let repo = DEFAULT_REPO;
        let ok = info("GitHub", repo, fixture("v0.4.0"), "0.3.2").unwrap();
        assert!(ok.update_available);
        assert_eq!(ok.release_url, format!("https://github.com/{repo}/releases/tag/v0.4.0"));
        assert_eq!(ok.asset_url.as_deref(), Some(format!("https://github.com/{repo}/releases/download/v0.4.0/vice-mods-win64.zip").as_str()));
        assert!(ok.checksums_url.is_some());

        // Página/URL de outro repositório é rejeitada.
        let mut bad = fixture("v0.4.0");
        bad.html_url = "https://github.com/evil/vice-mods/releases/tag/v0.4.0".into();
        assert!(info("GitHub", repo, bad, "0.3.2").is_err());

        // Pré-release e draft são ignorados.
        let mut pre = fixture("v0.4.0");
        pre.prerelease = true;
        assert!(info("GitHub", repo, pre, "0.3.2").is_err());
        let mut draft = fixture("v0.4.0");
        draft.draft = true;
        assert!(info("GitHub", repo, draft, "0.3.2").is_err());

        // Tag sem o padrão estável é rejeitada.
        let loose = fixture("v0.4");
        assert!(info("GitHub", repo, loose, "0.3.2").is_err());
        let mut fixed = fixture("v0.4.0");
        fixed.html_url = format!("https://github.com/{repo}/releases/tag/v0.4.0");
        assert!(info("GitHub", repo, fixed, "0.3.2").is_ok());

        // Asset com link de outro host é descartado (não abre/baixa).
        let mut foreign = fixture("v0.4.0");
        foreign.assets[0].browser_download_url = "https://evil.example.com/x.zip".into();
        let result = info("GitHub", repo, foreign, "0.3.2").unwrap();
        assert!(result.asset_url.is_none());
    }

    #[test]
    fn same_or_older_release_is_not_an_update() {
        let same = info("GitHub", DEFAULT_REPO, fixture("v0.3.2"), "0.3.2").unwrap();
        assert!(!same.update_available);
        let older = info("GitHub", DEFAULT_REPO, fixture("v0.3.1"), "0.3.2").unwrap();
        assert!(!older.update_available);
    }

    #[test]
    fn release_summary_is_a_plain_single_line() {
        let mut release = fixture("v0.4.0");
        release.body = Some("## Novidades\n\n- **Novo**: `x` e [link](https://example.com)\n".into());
        let parsed = info("GitHub", DEFAULT_REPO, release, "0.3.2").unwrap();
        assert_eq!(release_summary(&parsed), "Novo: x e link");
        let mut empty = fixture("v0.4.0");
        empty.name = Some("Vice Mods v0.4.0".into());
        let parsed = info("GitHub", DEFAULT_REPO, empty, "0.3.2").unwrap();
        assert_eq!(release_summary(&parsed), "Vice Mods v0.4.0");
    }

    #[test]
    fn only_known_release_hosts_are_allowed() {
        assert!(allowed_url("https://github.com/x/y/releases"));
        assert!(allowed_url("https://api.github.com/repos/x/y/releases/latest"));
        assert!(!allowed_url("http://github.com/x/y"));
        assert!(!allowed_url("https://github.com.evil.example/x"));
        assert!(!allowed_url("https://evil.example.com/x.zip"));
        assert!(!allowed_url("file:///C:/Windows/System32/calc.exe"));
    }

    #[test]
    #[ignore = "consulta ao GitHub pelo curl"]
    fn live_latest_release_is_usable() {
        let info = check_for(&repo()).expect("GitHub responde");
        println!("{} {} update={}", info.latest_version, info.release_url, info.update_available);
        assert!(allowed_url(&info.release_url));
    }
}
