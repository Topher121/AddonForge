//! Addon sources. Each resolves "what is the latest release and where is
//! the zip" for one addon. The app talks to these sites directly over
//! HTTPS; nothing goes through a Pocket Forge server.

pub mod curseforge;
pub mod github;
pub mod tukui;
pub mod wago;
pub mod wowi;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
pub enum Source {
    Github(String),
    Wago(String),
    Wowi(u64),
    Tukui(String),
    /// CurseForge project id (only usable in builds that carry the API key).
    Curse(u64),
}

impl Source {
    pub fn kind(&self) -> &'static str {
        match self {
            Source::Github(_) => "github",
            Source::Wago(_) => "wago",
            Source::Wowi(_) => "wowi",
            Source::Tukui(_) => "tukui",
            Source::Curse(_) => "curse",
        }
    }
    pub fn id(&self) -> String {
        match self {
            Source::Github(r) => r.clone(),
            Source::Wago(i) => i.clone(),
            Source::Wowi(i) => i.to_string(),
            Source::Tukui(s) => s.clone(),
            Source::Curse(i) => i.to_string(),
        }
    }
    pub fn label(&self) -> String {
        match self {
            Source::Github(r) => format!("GitHub · {r}"),
            Source::Wago(_) => "Wago".into(),
            Source::Wowi(_) => "WoWInterface".into(),
            Source::Tukui(_) => "TukUI".into(),
            Source::Curse(_) => "CurseForge".into(),
        }
    }
    pub fn url(&self) -> String {
        match self {
            Source::Github(r) => format!("https://github.com/{r}/releases/latest"),
            Source::Wago(i) => format!("https://addons.wago.io/addons/{i}"),
            Source::Wowi(i) => format!("https://www.wowinterface.com/downloads/info{i}"),
            Source::Tukui(s) => format!("https://tukui.org/{s}"),
            Source::Curse(i) => curseforge::project_url(*i),
        }
    }
    /// Rebuild from the strings stored in state.json.
    pub fn from_parts(kind: &str, id: &str) -> Option<Source> {
        match kind {
            "github" => Some(Source::Github(id.to_string())),
            "wago" => Some(Source::Wago(id.to_string())),
            "wowi" => id.parse().ok().map(Source::Wowi),
            "tukui" => Some(Source::Tukui(id.to_string())),
            "curse" => id.parse().ok().map(Source::Curse),
            _ => None,
        }
    }
}

/// The latest release as the source reports it.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Remote {
    pub version: String,
    pub download_url: String,
    pub filename: String,
    /// Some(true) = source says this build supports Forever,
    /// Some(false) = it says it doesn't, None = the source can't tell us.
    pub forever: Option<bool>,
    /// True when this came from a pre-release / beta channel.
    pub prerelease: bool,
    /// CurseForge's id for this exact file; None from every other source.
    pub file_id: Option<u64>,
}

/// Options that can influence resolution.
#[derive(Default, Clone, Debug)]
pub struct ResolveOpts<'a> {
    pub asset_hint: Option<&'a str>,
    pub wago_key: Option<&'a str>,
    pub prerelease: bool,
}

pub async fn resolve(
    client: &reqwest::Client,
    src: &Source,
    opts: ResolveOpts<'_>,
) -> anyhow::Result<Remote> {
    match src {
        Source::Github(repo) => github::resolve(client, repo, opts.asset_hint, opts.prerelease).await,
        Source::Wago(id) => wago::resolve(client, id, opts.wago_key, opts.prerelease).await,
        Source::Wowi(id) => wowi::resolve(client, *id).await,
        Source::Tukui(slug) => tukui::resolve(client, slug).await,
        Source::Curse(id) => curseforge::resolve(client, *id, opts.prerelease).await,
    }
}

/// "v1.2.3" == "1.2.3" for update checks.
pub fn normalize_version(v: &str) -> String {
    v.trim().trim_start_matches(['v', 'V']).trim().to_ascii_lowercase()
}

/// Is the installed version the one the source offers? CurseForge names its
/// files "<Addon>-<version>" ("CozyFire-0.10.7"), so a TOC version of "0.10.7"
/// counts as the same when the file name is the addon name, a separator, and
/// exactly that version. Anything looser (same digits, different suffix such
/// as "-beta") still counts as different.
pub fn same_version(installed: &str, remote: &str) -> bool {
    let strip = |v: &str| {
        let v = normalize_version(v);
        v.strip_suffix(".zip").map(str::to_string).unwrap_or(v)
    };
    let (a, b) = (strip(installed), strip(remote));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    // "<name><sep>[v]<version>" in either direction.
    let wraps = |long: &str, short: &str| {
        let Some(head) = long.strip_suffix(short) else { return false };
        let head = head.strip_suffix('v').unwrap_or(head);
        short.chars().next().is_some_and(|c| c.is_ascii_digit())
            && head.len() > 1
            && head.ends_with(['-', '_', ' '])
    };
    wraps(&b, &a) || wraps(&a, &b)
}

/// Turn "https://github.com/owner/repo/..." or "owner/repo" into "owner/repo".
pub fn parse_github_repo(input: &str) -> Option<String> {
    let s = input.trim().trim_end_matches('/');
    let s = s
        .strip_prefix("https://github.com/")
        .or_else(|| s.strip_prefix("http://github.com/"))
        .or_else(|| s.strip_prefix("github.com/"))
        .or_else(|| s.strip_prefix("https://www.github.com/"))
        .unwrap_or(s);
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() < 2 {
        return None;
    }
    let ok = |p: &str| {
        !p.is_empty() && p != "." && p != ".." && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    let (owner, repo) = (parts[0], parts[1].strip_suffix(".git").unwrap_or(parts[1]));
    if ok(owner) && ok(repo) {
        Some(format!("{owner}/{repo}"))
    } else {
        None
    }
}

/// A source that came from outside the app (an imported list). Same rules as
/// typing it into the search box, and Wago is not a source any more.
pub fn checked_source(source: Source) -> Result<Source, String> {
    let bad = |what: &str, id: &str| Err(format!("{what} {id:?} in this list isn't valid"));
    match &source {
        Source::Github(repo) => {
            if parse_github_repo(repo).as_deref() != Some(repo.as_str()) {
                return bad("GitHub repo", repo);
            }
        }
        Source::Tukui(slug) => {
            if slug.is_empty() || !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return bad("TukUI addon", slug);
            }
        }
        Source::Wago(_) => return Err("Wago isn't a source any more".into()),
        Source::Wowi(_) | Source::Curse(_) => {}
    }
    Ok(source)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn curseforge_file_names_match_the_toc_version() {
        // Kevin Rizzo's report 2026-11-30: CozyFire 0.10.7 showed "update available".
        assert!(same_version("0.10.7", "CozyFire-0.10.7"));
        assert!(same_version("12.2.0", "Questie-v12.2.0"));
        assert!(same_version("v1.2.3", "1.2.3"));
        assert!(same_version("Bartender4-4.16.0", "4.16.0"));
        assert!(same_version("1.0.0", "Better Forever Chat 1.0.0"));
        assert!(same_version("2.1.4", "Better-Vendor-Price-2.1.4.zip"));
        // Still different: another version, a suffix, or a longer number.
        assert!(!same_version("0.10.6", "CozyFire-0.10.7"));
        assert!(!same_version("0.10.7", "CozyFire-0.10.7-beta"));
        assert!(!same_version("0.7", "CozyFire-0.10.7"));
        assert!(!same_version("10.7", "CozyFire-0.10.7"));
        assert!(!same_version("", "CozyFire-0.10.7"));
        assert!(!same_version("1.60.38", "1.60.38-forever"));
    }

    #[test]
    fn imported_sources_are_checked() {
        let github = |r: &str| Source::Github(r.into());
        assert!(checked_source(github("BigWigsMods/BigWigs")).is_ok());
        for repo in ["../../user", "a/b/../../c", "a/b?x=1", "https://github.com/a/b", "nope", "a/.."] {
            assert!(checked_source(github(repo)).is_err(), "{repo}");
        }
        assert!(checked_source(Source::Tukui("elvui".into())).is_ok());
        assert!(checked_source(Source::Tukui("../elvui".into())).is_err());
        assert!(checked_source(Source::Wago("abc".into())).is_err());
        assert!(checked_source(Source::Wowi(1)).is_ok());
        assert!(checked_source(Source::Curse(1)).is_ok());
    }

    #[test]
    fn github_suffix_is_removed_only_once() {
        assert_eq!(parse_github_repo("author/project.git.git").as_deref(), Some("author/project.git"));
        assert!(checked_source(Source::Github("author/project.git.git".into())).is_err());
        assert!(checked_source(Source::Github("author/project".into())).is_ok());
    }

    #[test]
    fn version_matching_keeps_channels_and_boundaries_distinct() {
        for (a, b) in [("1.2", "Addon-11.2"), ("1.2", "Addon-1.2-beta"), ("", ""), ("1.2.0", "1.2")] {
            assert!(!same_version(a, b), "{a} / {b}");
            assert!(!same_version(b, a), "{b} / {a}");
        }
        assert!(same_version(" V1.2.3 ", "Addon_v1.2.3.ZIP"));
    }

    #[test]
    fn parses_github_inputs() {
        assert_eq!(parse_github_repo("BigWigsMods/BigWigs").as_deref(), Some("BigWigsMods/BigWigs"));
        assert_eq!(parse_github_repo("https://github.com/BigWigsMods/BigWigs/releases/tag/v1").as_deref(), Some("BigWigsMods/BigWigs"));
        assert_eq!(parse_github_repo("github.com/a/b.git").as_deref(), Some("a/b"));
        assert_eq!(parse_github_repo("nope"), None);
        assert_eq!(parse_github_repo("https://gitlab.com/a/b"), None);
    }
}
