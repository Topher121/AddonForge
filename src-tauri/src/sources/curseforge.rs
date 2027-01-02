//! CurseForge (api.curseforge.com), 3rd Party API.
//!
//! The API key is baked into release builds (see `build.rs`); builds without
//! one have CurseForge switched off and every function here says so. Rules we
//! keep because their terms ask for them: API responses are not cached on disk
//! (the only cache is in memory for a few minutes; settings and the log keep just
//! the project id and version name of an install), there is no relay server, authors who disallow third-party distribution are never downloaded
//! around (they stay link-only), and calls are kept to a minimum (one batch
//! request per update check, one request per search).

use super::Remote;
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

include!(concat!(env!("OUT_DIR"), "/cf_key.rs"));

#[cfg_attr(test, allow(dead_code))]
pub const BASE: &str = "https://api.curseforge.com/v1";
/// World of Warcraft's game id on CurseForge.
pub const GAME_ID: u64 = 1;
/// The "WoW Forever" game version type (slug `wow-forever`, version 1.60.1).
pub const FOREVER_TYPE: u64 = 88568;
pub const OPT_OUT: &str = "CURSE_OPTOUT";
const CACHE_TTL: Duration = Duration::from_secs(15 * 60);

/// The key, if this build has one.
pub fn key() -> Option<String> {
    if CF_KEY.is_empty() {
        return None;
    }
    Some(CF_KEY.to_string())
}

pub fn available() -> bool {
    // A test with a stand-in server needs no key: see `base` and `request`.
    #[cfg(test)]
    if STAND_IN.get() {
        return true;
    }
    key().is_some()
}

// Per thread, so tests running alongside still see a build without a key.
#[cfg(test)]
thread_local!(pub(crate) static STAND_IN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// Where API requests go. Test builds never reach the live API: they get a
/// dead local address unless a test points them at its own stand-in.
fn base() -> String {
    #[cfg(not(test))]
    return BASE.to_string();
    #[cfg(test)]
    return TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(|| "http://127.0.0.1:9/v1".into());
}

#[cfg(test)]
pub(crate) static TEST_BASE: Mutex<Option<String>> = Mutex::new(None);

pub fn project_url(id: u64) -> String {
    format!("https://www.curseforge.com/projects/{id}")
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModInfo {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    /// URL name, e.g. `leatrix-plus` (curseforge.com/wow/addons/<slug>).
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub download_count: u64,
    #[serde(default)]
    pub allow_mod_distribution: Option<bool>,
    #[serde(default)]
    pub links: Links,
    #[serde(default)]
    pub authors: Vec<Author>,
    #[serde(default)]
    pub latest_files: Vec<FileInfo>,
    #[serde(default)]
    pub latest_files_indexes: Vec<FileIndex>,
    #[serde(default)]
    pub categories: Vec<Category>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Category {
    #[serde(default)]
    pub name: String,
}

/// How a list page is ordered. Maps to CurseForge's `sortField`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sort {
    Popularity,
    Downloads,
    DownloadsAscending,
    Updated,
    UpdatedAscending,
    Name,
    NameDescending,
}

impl Sort {
    pub fn parse(s: &str) -> Sort {
        match s {
            "downloads" => Sort::Downloads,
            "downloads-asc" => Sort::DownloadsAscending,
            "updated" => Sort::Updated,
            "updated-asc" => Sort::UpdatedAscending,
            "name" => Sort::Name,
            "name-desc" => Sort::NameDescending,
            _ => Sort::Popularity,
        }
    }
    fn query(self) -> &'static str {
        match self {
            Sort::Popularity => "sortField=2&sortOrder=desc",
            Sort::Downloads => "sortField=6&sortOrder=desc",
            Sort::DownloadsAscending => "sortField=6&sortOrder=asc",
            Sort::Updated => "sortField=3&sortOrder=desc",
            Sort::UpdatedAscending => "sortField=3&sortOrder=asc",
            Sort::Name => "sortField=4&sortOrder=asc",
            Sort::NameDescending => "sortField=4&sortOrder=desc",
        }
    }
}

/// One request's worth of the list: text filter (may be empty), order,
/// one CurseForge category id, and the offset into the result set.
#[derive(Clone, Debug)]
pub struct Page {
    pub query: String,
    pub sort: Sort,
    pub category: Option<u64>,
    pub index: u32,
    pub limit: usize,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Links {
    #[serde(default)]
    pub website_url: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Author {
    #[serde(default)]
    pub name: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    pub id: u64,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub file_name: String,
    /// 1 = release, 2 = beta, 3 = alpha.
    #[serde(default)]
    pub release_type: u8,
    #[serde(default)]
    pub file_date: String,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub sortable_game_versions: Vec<SortableVersion>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SortableVersion {
    #[serde(default)]
    pub game_version_type_id: Option<u64>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct FileIndex {
    #[serde(default)]
    pub file_id: u64,
    #[serde(default)]
    pub release_type: u8,
    #[serde(default)]
    pub game_version_type_id: Option<u64>,
}

#[derive(Deserialize)]
struct Data<T> {
    data: T,
}

#[derive(Deserialize)]
struct Paged<T> {
    data: T,
    #[serde(default)]
    pagination: Pagination,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    #[serde(default)]
    total_count: u64,
}

fn cache() -> &'static Mutex<HashMap<u64, (Instant, ModInfo)>> {
    static CACHE: OnceLock<Mutex<HashMap<u64, (Instant, ModInfo)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached(id: u64) -> Option<ModInfo> {
    let map = cache().lock().ok()?;
    map.get(&id).filter(|(t, _)| t.elapsed() < CACHE_TTL).map(|(_, m)| m.clone())
}

fn remember(mods: &[ModInfo]) {
    if let Ok(mut map) = cache().lock() {
        let now = Instant::now();
        for m in mods {
            map.insert(m.id, (now, m.clone()));
        }
    }
}

fn request(client: &reqwest::Client, method: reqwest::Method, url: String) -> anyhow::Result<reqwest::RequestBuilder> {
    // Test builds without a key can still talk to a test's stand-in server.
    let key = key().or_else(|| cfg!(test).then(|| "test-key".into()))
        .ok_or_else(|| anyhow::anyhow!("CurseForge isn't available in this build"))?;
    Ok(client
        .request(method, url)
        .header("x-api-key", key)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(20)))
}

/// reqwest strips Authorization on a cross-host redirect, but keeps custom headers
/// like `x-api-key`. A redirect leaving the API host could carry the key with it.
pub fn redirect_keeps_key_home(from_host: Option<&str>, to_host: Option<&str>) -> bool {
    const API_HOST: &str = "api.curseforge.com";
    from_host != Some(API_HOST) || to_host == Some(API_HOST)
}

fn api_error(status: u16) -> Option<anyhow::Error> {
    match status {
        401 | 403 => Some(anyhow::anyhow!("CurseForge rejected the API key")),
        404 => Some(anyhow::anyhow!("CurseForge has no such addon")),
        429 => Some(anyhow::anyhow!("CurseForge rate limit hit; try again in a minute")),
        _ => None,
    }
}

pub async fn fetch(client: &reqwest::Client, id: u64) -> anyhow::Result<ModInfo> {
    if let Some(m) = cached(id) {
        return Ok(m);
    }
    let resp = request(client, reqwest::Method::GET, format!("{}/mods/{id}", base()))?.send().await?;
    if let Some(e) = api_error(resp.status().as_u16()) {
        return Err(e);
    }
    let m: Data<ModInfo> = resp.error_for_status()?.json().await?;
    remember(std::slice::from_ref(&m.data));
    Ok(m.data)
}

/// One request for many ids; what comes back is kept in memory for a while.
pub async fn prefetch(client: &reqwest::Client, ids: &[u64]) -> anyhow::Result<usize> {
    let want: Vec<u64> = ids.iter().copied().filter(|id| cached(*id).is_none()).collect();
    if want.is_empty() {
        return Ok(0);
    }
    let mut total = 0;
    for chunk in want.chunks(50) {
        let resp = request(client, reqwest::Method::POST, format!("{}/mods", base()))?
            .json(&serde_json::json!({ "modIds": chunk, "filterPcOnly": true }))
            .send()
            .await?;
        if let Some(e) = api_error(resp.status().as_u16()) {
            return Err(e);
        }
        let m: Data<Vec<ModInfo>> = resp.error_for_status()?.json().await?;
        remember(&m.data);
        total += m.data.len();
    }
    Ok(total)
}

/// An addon folder CurseForge recognised by its fingerprint: the project it
/// belongs to and the name of the exact file that is installed.
#[derive(Clone, Debug, PartialEq)]
pub struct FolderMatch {
    pub mod_id: u64,
    pub file_name: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct FpModule {
    #[serde(default)]
    name: String,
    #[serde(default)]
    fingerprint: u64,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct FpFile {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    mod_id: u64,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    file_name: String,
    #[serde(default)]
    modules: Vec<FpModule>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct FpMatch {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    file: FpFile,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct FpResult {
    #[serde(default)]
    exact_matches: Vec<FpMatch>,
}

/// A match applies only to this game's copy of the folder. Memory only,
/// never written anywhere, gone when the app closes.
fn folder_matches() -> &'static Mutex<HashMap<PathBuf, FolderMatch>> {
    static M: OnceLock<Mutex<HashMap<PathBuf, FolderMatch>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// What the last lookup said about this folder, if anything.
pub fn folder_match(install: &str, folder: &str) -> Option<FolderMatch> {
    let key = Path::new(install).join(folder.to_ascii_lowercase());
    folder_matches().lock().ok()?.get(&key).cloned()
}

/// A release file that holds a folder exactly as it is on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct InstalledFile {
    pub mod_id: u64,
    /// 0 when the answer didn't say.
    pub file_id: u64,
    pub name: String,
}

/// Every exact match per folder, with the fingerprint that was asked about.
/// Kept apart from `folder_matches`: this says which file is installed and
/// never which addon a folder belongs to. Memory only.
type FileMap = HashMap<PathBuf, (u32, Vec<InstalledFile>)>;

fn installed_files() -> &'static Mutex<FileMap> {
    static M: OnceLock<Mutex<FileMap>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The files the last lookup found this folder in.
pub fn folder_files(install: &str, folder: &str) -> Vec<InstalledFile> {
    let key = Path::new(install).join(folder.to_ascii_lowercase());
    installed_files().lock().ok().and_then(|m| m.get(&key).map(|(_, f)| f.clone())).unwrap_or_default()
}

/// Drop the installed files looked up for folders that have just been replaced.
pub fn forget_files(install: &str, folders: &[String]) {
    if let Ok(mut map) = installed_files().lock() {
        for folder in folders {
            map.remove(&Path::new(install).join(folder.to_ascii_lowercase()));
        }
    }
}

/// A folder that changed since it was looked up is no longer that file, even
/// if the next lookup fails.
fn forget_changed_files(install: &str, folders: &[(String, u32)]) {
    if let Ok(mut map) = installed_files().lock() {
        for (folder, fp) in folders {
            let key = Path::new(install).join(folder.to_ascii_lowercase());
            if map.get(&key).is_some_and(|(old, _)| old != fp) {
                map.remove(&key);
            }
        }
    }
}

fn remember_files(install: &str, folders: &[(String, u32)], mut found: HashMap<String, Vec<InstalledFile>>) {
    if let Ok(mut map) = installed_files().lock() {
        for (folder, fp) in folders {
            let name = folder.to_ascii_lowercase();
            let files = found.remove(&name).unwrap_or_default();
            map.insert(Path::new(install).join(name), (*fp, files));
        }
    }
}

pub(crate) fn remember_matches(install: &str, folders: &[(String, u32)], found: HashMap<String, FolderMatch>) {
    if let Ok(mut map) = folder_matches().lock() {
        let root = Path::new(install);
        for (folder, _) in folders {
            map.remove(&root.join(folder.to_ascii_lowercase()));
        }
        map.extend(found.into_iter().map(|(name, hit)| (root.join(name), hit)));
    }
}

/// Does this file hold this folder, under its own name and fingerprint?
fn holds(file: &FpFile, folder: &str, fp: u32) -> bool {
    file.modules.iter().any(|m| m.fingerprint == fp as u64 && m.name.eq_ignore_ascii_case(folder))
}

fn mod_of(m: &FpMatch) -> u64 {
    if m.file.mod_id != 0 { m.file.mod_id } else { m.id }
}

fn name_of(file: &FpFile) -> String {
    match file.display_name.trim() {
        "" => file.file_name.trim().trim_end_matches(".zip").to_string(),
        n => n.to_string(),
    }
}

/// Turn the API's answer into folder -> match. Only exact matches count, and a
/// folder only matches when its own fingerprint is listed as one of the file's
/// modules under its own name.
///
/// `known` are folders whose project we already have. They are only in the
/// request to learn their file, so a file that holds one of them must not
/// take a folder away from a match that doesn't. Questie is no such rival:
/// its releases ship QuestieDB, which is matched as it always was.
fn matches_from(result: &FpResult, asked: &[(String, u32)], known: &[(String, u32)]) -> HashMap<String, FolderMatch> {
    let mut matches: Vec<&FpMatch> = result.exact_matches.iter().collect();
    // Stable, and the last one wins.
    matches.sort_by_key(|m| {
        !known.iter().any(|(folder, fp)| !folder.eq_ignore_ascii_case("Questie") && holds(&m.file, folder, *fp))
    });
    let mut out = HashMap::new();
    for m in matches {
        let mod_id = mod_of(m);
        if mod_id == 0 {
            continue;
        }
        for (folder, fp) in asked {
            if holds(&m.file, folder, *fp) {
                out.insert(folder.to_ascii_lowercase(), FolderMatch { mod_id, file_name: name_of(&m.file) });
            }
        }
    }
    out
}

/// Every file each folder was found in.
fn files_from(result: &FpResult, asked: &[(String, u32)]) -> HashMap<String, Vec<InstalledFile>> {
    let mut out: HashMap<String, Vec<InstalledFile>> = HashMap::new();
    for m in &result.exact_matches {
        let hit = InstalledFile { mod_id: mod_of(m), file_id: m.file.id, name: name_of(&m.file) };
        if hit.mod_id == 0 {
            continue;
        }
        for (folder, fp) in asked {
            if holds(&m.file, folder, *fp) {
                let files = out.entry(folder.to_ascii_lowercase()).or_default();
                if !files.contains(&hit) {
                    files.push(hit.clone());
                }
            }
        }
    }
    out
}

/// Ask CurseForge about folders' fingerprints: ONE request for the lot.
/// `discover` and `known` are (folder name, fingerprint). The first are folders
/// that need to be told which project they are, and the remembered answer is
/// replaced for each of them; `known` ones only need their installed file.
/// Returns how many of `discover` matched.
pub async fn match_fingerprints(
    client: &reqwest::Client,
    install: &str,
    discover: &[(String, u32)],
    known: &[(String, u32)],
) -> anyhow::Result<usize> {
    let all: Vec<(String, u32)> = discover.iter().chain(known).cloned().collect();
    if all.is_empty() {
        return Ok(0);
    }
    forget_changed_files(install, &all);
    let mut fps: Vec<u32> = all.iter().map(|(_, fp)| *fp).collect();
    fps.sort_unstable();
    fps.dedup();
    let resp = request(client, reqwest::Method::POST, format!("{}/fingerprints/{GAME_ID}", base()))?
        .json(&serde_json::json!({ "fingerprints": fps }))
        .send()
        .await?;
    if let Some(e) = api_error(resp.status().as_u16()) {
        return Err(e);
    }
    let r: Data<FpResult> = resp.error_for_status()?.json().await?;
    let found = matches_from(&r.data, discover, known);
    let n = found.len();
    remember_matches(install, discover, found);
    remember_files(install, &all, files_from(&r.data, &all));
    Ok(n)
}

/// Forever addons matching `query`, most popular first. Not cached.
pub async fn search(client: &reqwest::Client, query: &str, limit: usize) -> anyhow::Result<Vec<ModInfo>> {
    let page = Page { query: query.into(), sort: Sort::Popularity, category: None, index: 0, limit };
    Ok(search_page(client, &page).await?.0)
}

/// One page of Forever addons plus CurseForge's total count for the
/// filter. An empty query is the whole list. One request per call,
/// nothing kept beyond the 15-minute in-memory mod cache.
pub async fn search_page(client: &reqwest::Client, page: &Page) -> anyhow::Result<(Vec<ModInfo>, u64)> {
    let q = page.query.trim();
    if !q.is_empty() && q.len() < 2 {
        return Ok((Vec::new(), 0));
    }
    let mut url = format!(
        "{}/mods/search?gameId={GAME_ID}&gameVersionTypeId={FOREVER_TYPE}&{}&pageSize={}&index={}",
        base(),
        page.sort.query(),
        page.limit.clamp(1, 50),
        page.index.min(9950)
    );
    if let Some(c) = page.category {
        url.push_str(&format!("&categoryId={c}"));
    }
    if !q.is_empty() {
        url.push_str("&searchFilter=");
        url.push_str(&urlencoding(q));
    }
    let resp = request(client, reqwest::Method::GET, url)?.send().await?;
    if let Some(e) = api_error(resp.status().as_u16()) {
        return Err(e);
    }
    let m: Paged<Vec<ModInfo>> = resp.error_for_status()?.json().await?;
    remember(&m.data);
    Ok((m.data, m.pagination.total_count))
}

fn urlencoding(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// What `pick_file` decided about a mod.
#[derive(Debug, PartialEq)]
pub enum Pick {
    /// A Forever file with a download link was in the mod's `latestFiles`.
    Ready(Remote),
    /// The Forever file exists (by index) but its details need one more request.
    NeedsFile(u64),
    /// The author has switched off third-party downloads.
    OptOut,
    /// Nothing published for Forever.
    NoForeverFile,
}

fn release_order(prerelease: bool) -> [u8; 3] {
    if prerelease { [2, 1, 3] } else { [1, 2, 3] }
}

fn is_forever(f: &FileInfo) -> bool {
    f.sortable_game_versions.iter().any(|v| v.game_version_type_id == Some(FOREVER_TYPE))
}

fn remote_from(f: &FileInfo) -> Option<Remote> {
    let url = f.download_url.clone().filter(|u| u.starts_with("https://"))?;
    Some(Remote {
        version: f.display_name.clone(),
        download_url: url,
        filename: if f.file_name.is_empty() { format!("curse-{}.zip", f.id) } else { f.file_name.clone() },
        forever: Some(true),
        prerelease: f.release_type != 1,
        file_id: Some(f.id).filter(|id| *id > 0),
    })
}

/// Choose the Forever file for a mod. Stable first unless the user allows
/// pre-releases; the newest file of the chosen kind wins.
pub fn pick_file(m: &ModInfo, prerelease: bool) -> Pick {
    if m.allow_mod_distribution == Some(false) {
        return Pick::OptOut;
    }
    for kind in release_order(prerelease) {
        let best = m
            .latest_files
            .iter()
            .filter(|f| f.release_type == kind && is_forever(f))
            .max_by(|a, b| a.file_date.cmp(&b.file_date).then(a.id.cmp(&b.id)));
        if let Some(f) = best {
            return match remote_from(f) {
                Some(r) => Pick::Ready(r),
                None => Pick::OptOut,
            };
        }
        if let Some(ix) = m
            .latest_files_indexes
            .iter()
            .filter(|i| i.release_type == kind && i.game_version_type_id == Some(FOREVER_TYPE))
            .max_by_key(|i| i.file_id)
        {
            return Pick::NeedsFile(ix.file_id);
        }
    }
    Pick::NoForeverFile
}

/// What CurseForge lists for an addon, for rows we are not allowed to
/// download: the published name of the newest Forever file and nothing else.
/// Never a download link.
#[derive(Clone, Debug, PartialEq)]
pub struct Listing {
    pub version: String,
    pub prerelease: bool,
    pub file_id: Option<u64>,
}

/// The newest Forever file CurseForge lists for `m`, whether or not the author
/// allows third-party downloads. Reads the mod we already hold: no request.
pub fn latest_listing(m: &ModInfo, prerelease: bool) -> Option<Listing> {
    for kind in release_order(prerelease) {
        let best = m
            .latest_files
            .iter()
            .filter(|f| f.release_type == kind && is_forever(f))
            .max_by(|a, b| a.file_date.cmp(&b.file_date).then(a.id.cmp(&b.id)));
        if let Some(f) = best {
            let name = match f.display_name.trim() {
                "" => f.file_name.trim().trim_end_matches(".zip"),
                n => n,
            };
            if !name.is_empty() {
                return Some(Listing {
                    version: name.to_string(),
                    prerelease: f.release_type != 1,
                    file_id: Some(f.id).filter(|id| *id > 0),
                });
            }
        }
    }
    None
}

/// Where to send someone who has to download an addon themselves (link-only
/// rows). Never the bare project page: on a project with several editions its
/// big Download button serves the Main File, which is usually the Retail
/// build, and that is how Retail Leatrix ended up in a Forever install
/// (2026-11-30). `exact` = the URL downloads the newest Forever file itself;
/// otherwise it is the project's file list and the user has to pick the
/// Forever file.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct GetLink {
    pub url: String,
    pub exact: bool,
}

/// The project's URL name: `slug`, else the last part of its website link.
/// Only [a-z0-9-], so nothing odd can end up in the URL.
fn slug_of(m: &ModInfo) -> Option<String> {
    let from_site = m
        .links
        .website_url
        .split("/wow/addons/")
        .nth(1)
        .map(|rest| rest.split(['/', '?', '#']).next().unwrap_or(""));
    [Some(m.slug.as_str()), from_site]
        .into_iter()
        .flatten()
        .map(|s| s.trim().to_ascii_lowercase())
        .find(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
}

/// The newest Forever file id of the preferred kind (stable first unless the
/// user takes pre-releases), from the files and the file index together.
/// File ids only grow, so the highest id is the newest upload.
fn forever_file_id(m: &ModInfo, prerelease: bool) -> Option<u64> {
    for kind in release_order(prerelease) {
        let from_files = m.latest_files.iter().filter(|f| f.release_type == kind && is_forever(f)).map(|f| f.id);
        let from_index = m
            .latest_files_indexes
            .iter()
            .filter(|i| i.release_type == kind && i.game_version_type_id == Some(FOREVER_TYPE))
            .map(|i| i.file_id);
        if let Some(id) = from_files.chain(from_index).filter(|id| *id > 0).max() {
            return Some(id);
        }
    }
    None
}

/// The link for a row AddonForge can't download itself. Reads the mod we
/// already hold (the update check's batch or a search page): no request.
pub fn get_link(m: &ModInfo, prerelease: bool) -> Option<GetLink> {
    let slug = slug_of(m)?;
    Some(match forever_file_id(m, prerelease) {
        Some(file) => GetLink { url: format!("https://www.curseforge.com/wow/addons/{slug}/download/{file}"), exact: true },
        None => GetLink { url: format!("https://www.curseforge.com/wow/addons/{slug}/files/all"), exact: false },
    })
}

/// The best link without the mod's API record (CurseForge off in this build,
/// or not fetched yet): the file list when a curseforge.com/wow/addons/<slug>
/// address is known, else the project page. Never `exact`.
pub fn fallback_link(id: u64, website: Option<&str>) -> GetLink {
    let probe = ModInfo { links: Links { website_url: website.unwrap_or_default().to_string() }, ..Default::default() };
    match slug_of(&probe) {
        Some(slug) => GetLink { url: format!("https://www.curseforge.com/wow/addons/{slug}/files/all"), exact: false },
        None => GetLink { url: project_url(id), exact: false },
    }
}

/// `get_link` from the in-memory cache when the mod is there, else `fallback_link`.
pub fn link_for(id: u64, website: Option<&str>, prerelease: bool) -> GetLink {
    cached(id)
        .and_then(|m| get_link(&m, prerelease))
        .unwrap_or_else(|| fallback_link(id, website))
}

/// Said under a row whose link can't pick the file itself.
pub const PICK_FOREVER: &str = "On CurseForge, pick the file marked Forever, not the main Download button.";

/// The mod as last fetched, while it is still in the in-memory cache. Used by
/// link-only rows, which read the update-check batch instead of asking again.
pub fn cached_info(id: u64) -> Option<ModInfo> {
    cached(id)
}

pub async fn file(client: &reqwest::Client, mod_id: u64, file_id: u64) -> anyhow::Result<FileInfo> {
    let resp = request(client, reqwest::Method::GET, format!("{}/mods/{mod_id}/files/{file_id}", base()))?
        .send()
        .await?;
    if let Some(e) = api_error(resp.status().as_u16()) {
        return Err(e);
    }
    let f: Data<FileInfo> = resp.error_for_status()?.json().await?;
    Ok(f.data)
}

/// What the details window shows for a CurseForge addon: its summary and the
/// changelog of its newest Forever file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changelog {
    pub summary: String,
    /// The file's changelog as HTML, as CurseForge returns it.
    pub html: String,
    pub version: String,
}

fn changelogs() -> &'static Mutex<HashMap<u64, (Instant, Changelog)>> {
    static C: OnceLock<Mutex<HashMap<u64, (Instant, Changelog)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The newest Forever file's changelog. One request when the mod is already in
/// the in-memory cache (it is after an update check or a search), two when it
/// isn't. Kept in memory for the same few minutes as everything else from
/// CurseForge and never written to disk. Works for opted-out authors too: it
/// reads what they published, it never builds a download.
pub async fn changelog(client: &reqwest::Client, id: u64, prerelease: bool) -> anyhow::Result<Option<Changelog>> {
    if let Some(c) = changelogs().lock().ok().and_then(|m| m.get(&id).filter(|(t, _)| t.elapsed() < CACHE_TTL).map(|(_, c)| c.clone())) {
        return Ok(Some(c));
    }
    let m = fetch(client, id).await?;
    let Some(file_id) = forever_file_id(&m, prerelease) else {
        return Ok(None);
    };
    let version = m
        .latest_files
        .iter()
        .find(|f| f.id == file_id)
        .map(|f| f.display_name.trim().to_string())
        .filter(|n| !n.is_empty())
        .or_else(|| latest_listing(&m, prerelease).map(|l| l.version))
        .unwrap_or_default();
    let resp = request(client, reqwest::Method::GET, format!("{}/mods/{id}/files/{file_id}/changelog", base()))?
        .send()
        .await?;
    if let Some(e) = api_error(resp.status().as_u16()) {
        return Err(e);
    }
    let body: Data<Option<String>> = resp.error_for_status()?.json().await?;
    let c = Changelog { summary: m.summary.trim().to_string(), html: body.data.unwrap_or_default(), version };
    if let Ok(mut map) = changelogs().lock() {
        map.insert(id, (Instant::now(), c.clone()));
    }
    Ok(Some(c))
}

/// CurseForge changelog HTML as plain lines: block ends become line breaks,
/// list items become bullets, every other tag is dropped and the common
/// entities decoded. The caller trims and caps it.
pub fn changelog_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let Some(len) = rest[start..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[start + 1..start + len].trim().to_ascii_lowercase();
        let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        match name.as_str() {
            "br" => out.push('\n'),
            "li" if !tag.starts_with('/') => out.push_str("\n- "),
            "p" | "div" | "ul" | "ol" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "pre" | "blockquote" => out.push('\n'),
            _ => {}
        }
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    // Every block tag adds a line break, so "</p>\n<p>" or "</li><li>" left
    // runs of empty lines. Keep at most one blank line, none before a list
    // item, and none at either end.
    let mut tidy: Vec<&str> = Vec::new();
    let decoded = decode_entities(&out);
    for line in decoded.lines().map(str::trim_end) {
        let blank = line.trim().is_empty();
        if blank && tidy.last().is_none_or(|l| l.trim().is_empty()) {
            continue;
        }
        if line.trim_start().starts_with("- ") && tidy.last().is_some_and(|l| l.trim().is_empty()) {
            tidy.pop();
        }
        tidy.push(line);
    }
    while tidy.last().is_some_and(|l| l.trim().is_empty()) {
        tidy.pop();
    }
    tidy.join("\n")
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let end = after.find(';').filter(|&e| e > 0 && e <= 10);
        let decoded = end.and_then(|e| {
            let ent = &after[..e];
            let ch = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => ent
                    .strip_prefix("#x")
                    .or_else(|| ent.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32),
            };
            ch.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &after[e + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub async fn resolve(client: &reqwest::Client, id: u64, prerelease: bool) -> anyhow::Result<Remote> {
    let m = fetch(client, id).await?;
    match pick_file(&m, prerelease) {
        Pick::Ready(r) => Ok(r),
        Pick::NeedsFile(fid) => {
            let f = file(client, id, fid).await?;
            remote_from(&f).ok_or_else(|| anyhow::anyhow!("{OPT_OUT}: the author only distributes this addon through CurseForge's own app"))
        }
        Pick::OptOut => anyhow::bail!("{OPT_OUT}: the author only distributes this addon through CurseForge's own app"),
        Pick::NoForeverFile => anyhow::bail!("CurseForge has no Forever release for this addon"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changelog_html_becomes_plain_lines() {
        let html = "<h3>v1.60.38</h3><ul><li>Fixed <b>bags</b> &amp; banks</li><li>Tooltip&nbsp;shows &lt;name&gt;</li></ul><p>Thanks&#33; &#x263A;</p>a<br>b <script>x</script>&bogus; & done";
        let text = changelog_text(html);
        assert!(text.contains("v1.60.38\n"));
        assert!(text.contains("- Fixed bags & banks"));
        assert!(text.contains("- Tooltip shows <name>"));
        assert!(text.contains("Thanks! \u{263A}"));
        assert!(text.contains("a\nb"));
        assert!(text.contains("&bogus; & done"));
        // An unclosed tag just ends the text instead of looping or panicking.
        assert_eq!(changelog_text("ok <b"), "ok");
        // No runs of blank lines: one at most between paragraphs, none in lists.
        assert_eq!(
            changelog_text("<p>One</p>\n\n<p>Two</p><ul>\n<li>a</li>\n<li>b</li>\n</ul><p></p><p></p>"),
            "One\n\nTwo\n- a\n- b"
        );
        assert_eq!(changelog_text("caf\u{e9} &#233;"), "caf\u{e9} \u{e9}");
    }

    #[test]
    fn link_only_rows_open_the_exact_forever_file_never_the_main_file() {
        // Leatrix Plus on 2026-11-30: Main File 12.1.20 is Retail; the Forever
        // build 1.60.38-forever is file 9820759. Downloads are opted out.
        let m = ModInfo {
            id: 5,
            slug: "leatrix-plus".into(),
            allow_mod_distribution: Some(false),
            latest_files: vec![
                file(9800001, "12.1.20", 1, &[517], None, "2026-11-26"),
                file(9700000, "1.60.30-forever", 1, &[FOREVER_TYPE], None, "2026-11-01"),
            ],
            latest_files_indexes: vec![
                FileIndex { file_id: 9800001, release_type: 1, game_version_type_id: Some(517) },
                FileIndex { file_id: 9820759, release_type: 1, game_version_type_id: Some(FOREVER_TYPE) },
                FileIndex { file_id: 9830000, release_type: 2, game_version_type_id: Some(FOREVER_TYPE) },
            ],
            ..Default::default()
        };
        let exact = GetLink { url: "https://www.curseforge.com/wow/addons/leatrix-plus/download/9820759".into(), exact: true };
        assert_eq!(get_link(&m, false), Some(exact));
        // Pre-release mode prefers the beta Forever file.
        assert_eq!(get_link(&m, true).unwrap().url, "https://www.curseforge.com/wow/addons/leatrix-plus/download/9830000");
        // No Forever file known: the file list, never the project page.
        let retail_only = ModInfo { latest_files_indexes: vec![], latest_files: vec![m.latest_files[0].clone()], ..m.clone() };
        assert_eq!(get_link(&retail_only, false),
            Some(GetLink { url: "https://www.curseforge.com/wow/addons/leatrix-plus/files/all".into(), exact: false }));
        // Slug from the website link when the field is missing; junk is refused.
        let from_site = ModInfo {
            slug: String::new(),
            links: Links { website_url: "https://www.curseforge.com/wow/addons/leatrix-maps".into() },
            ..retail_only.clone()
        };
        assert!(get_link(&from_site, false).unwrap().url.contains("/leatrix-maps/files/all"));
        let junk = ModInfo { slug: "../x?y".into(), links: Links::default(), ..retail_only };
        assert_eq!(get_link(&junk, false), None);
    }

    #[test]
    fn fingerprint_matches_need_the_folder_name_and_its_own_fingerprint() {
        let json = r#"{"exactMatches":[
            {"id":100,"file":{"modId":100,"displayName":"NodeSight-2.0.4","fileName":"NodeSight.zip",
              "modules":[{"name":"NodeSight","fingerprint":11},{"name":"NodeSight_Data","fingerprint":12}]}},
            {"id":200,"file":{"modId":200,"displayName":"","fileName":"Other-1.0.zip",
              "modules":[{"name":"Other","fingerprint":99}]}}
        ]}"#;
        let r: FpResult = serde_json::from_str(json).unwrap();
        let asked = vec![
            ("NodeSight".to_string(), 11),
            ("nodesight_data".to_string(), 12),
            // Same fingerprint under another folder name is not a match.
            ("Renamed".to_string(), 11),
            ("Other".to_string(), 98),
        ];
        let m = matches_from(&r, &asked, &[]);
        assert_eq!(m.len(), 2);
        assert_eq!(m["nodesight"], FolderMatch { mod_id: 100, file_name: "NodeSight-2.0.4".into() });
        assert_eq!(m["nodesight_data"].mod_id, 100);
        assert!(!m.contains_key("renamed") && !m.contains_key("other"));
    }

    #[test]
    fn the_key_never_follows_a_redirect_off_the_api_host() {
        let api = Some("api.curseforge.com");
        assert!(redirect_keeps_key_home(api, api));
        assert!(!redirect_keeps_key_home(api, Some("evil.example")));
        assert!(!redirect_keeps_key_home(api, None));
        assert!(redirect_keeps_key_home(Some("github.com"), Some("objects.githubusercontent.com")));
    }

    fn file(id: u64, name: &str, kind: u8, types: &[u64], url: Option<&str>, date: &str) -> FileInfo {
        FileInfo {
            id,
            display_name: name.into(),
            file_name: format!("{name}.zip"),
            release_type: kind,
            file_date: date.into(),
            download_url: url.map(String::from),
            sortable_game_versions: types.iter().map(|t| SortableVersion { game_version_type_id: Some(*t) }).collect(),
        }
    }

    #[test]
    fn search_sort_directions_reach_the_api() {
        for (value, expected) in [
            ("downloads", "sortField=6&sortOrder=desc"),
            ("downloads-asc", "sortField=6&sortOrder=asc"),
            ("updated", "sortField=3&sortOrder=desc"),
            ("updated-asc", "sortField=3&sortOrder=asc"),
            ("name", "sortField=4&sortOrder=asc"),
            ("name-desc", "sortField=4&sortOrder=desc"),
        ] {
            assert_eq!(Sort::parse(value).query(), expected);
        }
    }

    #[test]
    fn picks_the_newest_stable_forever_file_with_a_link() {
        let m = ModInfo {
            allow_mod_distribution: Some(true),
            latest_files: vec![
                file(1, "v11", 1, &[517], Some("https://edge.forgecdn.net/a.zip"), "2026-01-01"),
                file(2, "v12.3.0", 1, &[517, FOREVER_TYPE], Some("https://edge.forgecdn.net/b.zip"), "2026-10-01"),
                file(3, "v12.3.1", 1, &[FOREVER_TYPE], Some("https://edge.forgecdn.net/c.zip"), "2026-10-20"),
                file(4, "v12.4-beta", 2, &[FOREVER_TYPE], Some("https://edge.forgecdn.net/d.zip"), "2026-10-25"),
            ],
            ..Default::default()
        };
        match pick_file(&m, false) {
            Pick::Ready(r) => {
                assert_eq!(r.version, "v12.3.1");
                assert_eq!(r.forever, Some(true));
                assert!(!r.prerelease);
            }
            other => panic!("{other:?}"),
        }
        match pick_file(&m, true) {
            Pick::Ready(r) => assert_eq!(r.version, "v12.4-beta"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn opted_out_authors_are_never_downloaded() {
        let m = ModInfo {
            allow_mod_distribution: Some(false),
            latest_files: vec![file(9, "x", 1, &[FOREVER_TYPE], Some("https://edge.forgecdn.net/x.zip"), "2026-10-01")],
            ..Default::default()
        };
        assert_eq!(pick_file(&m, false), Pick::OptOut);
        // Allowed on paper but no link on the file: treat the same way.
        let m2 = ModInfo {
            allow_mod_distribution: Some(true),
            latest_files: vec![file(9, "x", 1, &[FOREVER_TYPE], None, "2026-10-01")],
            ..Default::default()
        };
        assert_eq!(pick_file(&m2, false), Pick::OptOut);
    }

    #[test]
    fn falls_back_to_the_index_when_latest_files_lacks_forever() {
        let m = ModInfo {
            allow_mod_distribution: Some(true),
            latest_files: vec![file(1, "retail", 1, &[517], Some("https://edge.forgecdn.net/a.zip"), "2026-10-01")],
            latest_files_indexes: vec![
                FileIndex { file_id: 70, release_type: 3, game_version_type_id: Some(FOREVER_TYPE) },
                FileIndex { file_id: 71, release_type: 1, game_version_type_id: Some(FOREVER_TYPE) },
                FileIndex { file_id: 72, release_type: 1, game_version_type_id: Some(517) },
            ],
            ..Default::default()
        };
        assert_eq!(pick_file(&m, false), Pick::NeedsFile(71));
        let none = ModInfo { allow_mod_distribution: Some(true), ..Default::default() };
        assert_eq!(pick_file(&none, false), Pick::NoForeverFile);
    }

    #[test]
    fn an_opted_out_addon_still_says_what_was_published() {
        // No download link anywhere, but the version name is public information.
        let m = ModInfo {
            allow_mod_distribution: Some(false),
            latest_files: vec![
                file(1, "Bartender4-4.15.9", 1, &[FOREVER_TYPE], None, "2026-10-01"),
                file(2, "Bartender4-4.16.0", 1, &[FOREVER_TYPE], None, "2026-11-02"),
                file(3, "Bartender4-4.16.1-beta", 2, &[FOREVER_TYPE], None, "2026-11-04"),
                file(4, "Bartender4-retail", 1, &[517], None, "2026-11-05"),
            ],
            ..Default::default()
        };
        assert_eq!(pick_file(&m, false), Pick::OptOut, "never downloadable");
        let stable = latest_listing(&m, false).unwrap();
        assert_eq!(stable.version, "Bartender4-4.16.0");
        assert!(!stable.prerelease);
        assert_eq!(latest_listing(&m, true).unwrap().version, "Bartender4-4.16.1-beta");
        // Nothing published for Forever: nothing to say.
        let retail_only = ModInfo {
            latest_files: vec![file(5, "x", 1, &[517], None, "2026-11-05")],
            ..Default::default()
        };
        assert_eq!(latest_listing(&retail_only, false), None);
    }

    #[test]
    fn key_is_absent_in_test_builds_or_round_trips() {
        // Either no key (CI, contributors) or a masked key that unmasks to text.
        match key() {
            None => assert!(!available()),
            Some(k) => assert!(available() && !k.is_empty() && !k.contains('\n')),
        }
        assert_eq!(urlencoding("Leatrix Plus & Maps"), "Leatrix+Plus+%26+Maps");
    }
}
