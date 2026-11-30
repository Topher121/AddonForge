//! WoW install discovery and addon folder / TOC scanning.
//!
//! Everything here is local disk only. No network.

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

mod detection;
pub use detection::detect_installations;

/// Interface numbers that mean "WoW: Forever" (1.60.x -> 160xx).
pub const FOREVER_INTERFACE_RANGE: std::ops::RangeInclusive<u32> = 16000..=16999;

/// TOC suffixes the game (and Wago's data endpoint) recognise for Forever.
pub const FOREVER_TOC_SUFFIXES: &[&str] = &["_Forever", "-Forever", "_Camelot", "-Camelot"];

#[derive(Serialize, Clone, Debug)]
pub struct WowInstall {
    /// Absolute path of the product folder, e.g. `...\World of Warcraft\_classic_beta_`.
    pub path: String,
    /// Product code from `.flavor.info`, e.g. `wow_classic_beta`.
    pub product: String,
    /// Our flavour id: `forever` or `other`.
    pub flavor: String,
    /// Human label.
    pub label: String,
}

/// Map Blizzard product codes to the flavour we support.
pub fn product_flavor(product: &str) -> (&'static str, String) {
    // The live client's folder is `_forever_`; its product code was not
    // published in advance, so anything with "forever" in it counts.
    if product != "wow_classic_beta" && product.to_ascii_lowercase().contains("forever") {
        return ("forever", "WoW: Forever".into());
    }
    match product {
        "wow_classic_beta" => ("forever", "WoW: Forever (beta)".into()),
        "wow" => ("other", "Retail".into()),
        "wow_classic_era" => ("other", "Classic Era".into()),
        "wow_anniversary" => ("other", "Anniversary".into()),
        "wow_classic" => ("other", "Classic (progression)".into()),
        other => ("other", other.to_string()),
    }
}

fn read_flavor_info(product_dir: &Path) -> Option<String> {
    let text = fs::read_to_string(product_dir.join(".flavor.info")).ok()?;
    // Format: "Product Flavor!STRING:0\nwow_classic_beta\n"
    text.lines().nth(1).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The game client's own version for this product folder, read from the
/// launcher's `.build.info` one level up: `("1.60.1", 16001)`. The interface
/// number is major*10000 + minor*100 + patch, the same number addons put in
/// `## Interface:`. None when the file or the product's row is missing.
/// `ADDONFORGE_CLIENT_INTERFACE=16002` pretends a patch landed (testing).
pub fn client_interface(product_dir: &Path) -> Option<(String, u32)> {
    if let Some(n) = std::env::var("ADDONFORGE_CLIENT_INTERFACE").ok().and_then(|v| v.trim().parse::<u32>().ok()) {
        return Some((format!("{}.{}.{}", n / 10000, (n / 100) % 100, n % 100), n));
    }
    let product = read_flavor_info(product_dir)?;
    let text = fs::read_to_string(product_dir.parent()?.join(".build.info")).ok()?;
    parse_build_info(&text, &product)
}

/// "1.60.1" from 16001, "12.1.5" from 120105.
pub fn interface_version(n: u32) -> String {
    format!("{}.{}.{}", n / 10000, (n / 100) % 100, n % 100)
}

/// Which game an `## Interface:` number belongs to, in words people know.
pub fn edition_name(n: u32) -> &'static str {
    match n {
        16000..=16999 => "Forever",
        10000..=19999 => "Classic Era",
        20000..=29999 => "Burning Crusade Classic",
        30000..=39999 => "Wrath Classic",
        40000..=49999 => "Cataclysm Classic",
        50000..=59999 => "Mists Classic",
        n if n >= 60000 => "Retail",
        _ => "an unknown version",
    }
}

/// Does this addon folder say it runs on the selected game? `Some(false)` only
/// when its TOCs list interface numbers and none of them is for this game;
/// `None` when it can't tell (no numbers, or the game's own number unknown).
/// Forever: a Forever-range number or a `_Forever`/`_Camelot` TOC. Other
/// games: a number with the same major.minor as the client's.
pub fn fits_game(af: &AddonFolder, flavor: &str, client: Option<u32>) -> Option<bool> {
    if af.supports_forever() && flavor == "forever" {
        return Some(true);
    }
    if af.interfaces.is_empty() {
        return None;
    }
    if flavor == "forever" {
        return Some(false);
    }
    let c = client?;
    Some(af.interfaces.iter().any(|n| n / 100 == c / 100))
}

fn parse_build_info(text: &str, product: &str) -> Option<(String, u32)> {
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next()?.split('|').map(|h| h.split('!').next().unwrap_or("")).collect();
    let col = |name: &str| header.iter().position(|h| h.eq_ignore_ascii_case(name));
    let (pc, vc) = (col("Product")?, col("Version")?);
    let ac = col("Active");
    for line in lines {
        let cells: Vec<&str> = line.split('|').collect();
        if cells.get(pc).map(|p| p.trim()) != Some(product) {
            continue;
        }
        if ac.and_then(|a| cells.get(a)).map(|a| a.trim()) == Some("0") {
            continue;
        }
        let version = cells.get(vc)?.trim();
        let nums: Vec<u32> = version.split('.').take(3).map(|p| p.parse().ok()).collect::<Option<_>>()?;
        if nums.len() != 3 || nums[1] > 99 || nums[2] > 99 {
            return None;
        }
        return Some((nums.iter().map(|n| n.to_string()).collect::<Vec<_>>().join("."), nums[0] * 10000 + nums[1] * 100 + nums[2]));
    }
    None
}

/// True when ForeverSVFix (a beta SavedVariables workaround tool) is set up
/// on this install: it keeps `WTF\ForeverSVFix\` and puts a `ForeverSVFixData`
/// link inside each addon it patched. Updating an addon replaces its folder,
/// so the user has to run Apply / Refresh in that tool again.
pub fn svfix_present(product_dir: &Path) -> bool {
    if product_dir.join("WTF").join("ForeverSVFix").is_dir() {
        return true;
    }
    let addons = product_dir.join("Interface").join("AddOns");
    match std::fs::read_dir(addons) {
        Ok(entries) => entries
            .flatten()
            .take(2000)
            .any(|e| e.path().join("ForeverSVFixData").exists()),
        Err(_) => false,
    }
}

/// Describe a product folder the user picked or we discovered.
pub fn describe_install(product_dir: &Path) -> Option<WowInstall> {
    if !product_dir.join("Interface").join("AddOns").is_dir()
        && !product_dir.join("Interface").is_dir()
        && !product_dir.join("WTF").is_dir()
    {
        // Not a WoW product folder at all.
        if read_flavor_info(product_dir).is_none() {
            return None;
        }
    }
    let product = read_flavor_info(product_dir).unwrap_or_else(|| {
        // Fall back to the folder name, e.g. "_classic_beta_" -> "classic_beta".
        let name = product_dir
            .file_name()
            .map(|s| s.to_string_lossy().trim_matches('_').to_string())
            .unwrap_or_default();
        format!("wow_{name}")
    });
    let (mut flavor, mut label) = product_flavor(&product);
    // A `_forever_` folder is Forever whatever its .flavor.info says.
    let folder = product_dir.file_name().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if folder == "_forever_" && flavor != "forever" {
        flavor = "forever";
        label = "WoW: Forever".into();
    }
    Some(WowInstall {
        path: product_dir.to_string_lossy().to_string(),
        product,
        flavor: flavor.to_string(),
        label,
    })
}

#[cfg(windows)]
const ROOT_PATTERNS: &[&str] = &[
    "Program Files (x86)\\World of Warcraft",
    "Program Files\\World of Warcraft",
    "World of Warcraft",
    "Games\\World of Warcraft",
    "Blizzard\\World of Warcraft",
    "Battle.net\\World of Warcraft",
];

/// Candidate `World of Warcraft` folders: every drive x ROOT_PATTERNS.
#[cfg(windows)]
fn root_dirs() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for letter in b'C'..=b'Z' {
        let drive = format!("{}:\\", letter as char);
        if !Path::new(&drive).is_dir() {
            continue;
        }
        for pat in ROOT_PATTERNS {
            roots.push(PathBuf::from(&drive).join(pat));
        }
    }
    roots
}

/// Candidate `World of Warcraft` folders: /Applications and ~/Applications.
/// No /Volumes scan: it duplicates / via "Macintosh HD" and touching external
/// or network volumes triggers privacy prompts. Those users pick the folder.
#[cfg(target_os = "macos")]
fn root_dirs() -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from("/Applications/World of Warcraft")];
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join("Applications").join("World of Warcraft"));
    }
    roots
}

/// Elsewhere: no guesses, the user picks the folder.
#[cfg(not(any(windows, target_os = "macos")))]
fn root_dirs() -> Vec<PathBuf> {
    Vec::new()
}

/// Find existing clients from Battle.net metadata and conventional locations.
pub fn find_installs() -> Vec<WowInstall> {
    let mut found = detect_installations();
    // Forever first, then the rest, stable by path.
    found.sort_by(|a, b| {
        (a.flavor != "forever")
            .cmp(&(b.flavor != "forever"))
            .then(a.path.cmp(&b.path))
    });
    found
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct AddonFolder {
    pub folder: String,
    pub title: String,
    pub version: Option<String>,
    pub author: Option<String>,
    pub notes: Option<String>,
    pub interfaces: Vec<u32>,
    pub wago: Option<String>,
    pub curse: Option<u64>,
    pub wowi: Option<u64>,
    pub website: Option<String>,
    /// True when a `_Forever` / `_Camelot` TOC exists.
    pub forever_toc: bool,
    /// True when any Interface number is in the Forever range.
    pub forever_interface: bool,
    pub dependencies: Vec<String>,
    /// `## X-Part-Of: Parent` — this folder is a module of another addon.
    pub part_of: Option<String>,
    /// `## Group: Parent` — a grouping hint, used only with a required dependency.
    pub group: Option<String>,
    /// `## IconTexture:` — a file path under Interface\AddOns\ or a game-internal icon name.
    pub icon_texture: Option<String>,
}

impl AddonFolder {
    pub fn supports_forever(&self) -> bool {
        self.forever_toc || self.forever_interface
    }
}

/// Strip WoW colour / texture escape codes from a TOC title.
pub fn clean_title(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '|' {
            match chars.peek() {
                Some('c') | Some('C') => {
                    chars.next();
                    for _ in 0..8 {
                        chars.next();
                    }
                }
                Some('r') | Some('R') => {
                    chars.next();
                }
                Some('T') | Some('t') => {
                    // |Tpath:size|t  -> skip to the closing |t
                    chars.next();
                    while let Some(n) = chars.next() {
                        if n == '|' {
                            if let Some('t') | Some('T') = chars.peek() {
                                chars.next();
                                break;
                            }
                        }
                    }
                }
                Some('|') => {
                    chars.next();
                    out.push('|');
                }
                _ => {}
            }
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_toc(path: &Path, into: &mut AddonFolder) -> bool {
    let Ok(bytes) = fs::read(path) else { return false };
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_start_matches('\u{feff}');
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("##") else { continue };
        let Some((k, v)) = rest.split_once(':') else { continue };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        match key.as_str() {
            "title" => {
                if into.title.is_empty() {
                    into.title = clean_title(val);
                }
            }
            "version" => {
                if into.version.is_none() {
                    into.version = Some(val.to_string());
                }
            }
            "author" => {
                if into.author.is_none() {
                    into.author = Some(clean_title(val));
                }
            }
            "notes" => {
                if into.notes.is_none() {
                    into.notes = Some(clean_title(val));
                }
            }
            "interface" => {
                for n in val.split(',').filter_map(|s| s.trim().parse::<u32>().ok()) {
                    if !into.interfaces.contains(&n) {
                        into.interfaces.push(n);
                    }
                }
            }
            "x-wago-id" => {
                if into.wago.is_none() {
                    into.wago = Some(val.to_string());
                }
            }
            "x-curse-project-id" => {
                if into.curse.is_none() {
                    into.curse = val.parse().ok();
                }
            }
            "x-wowi-id" => {
                if into.wowi.is_none() {
                    into.wowi = val.parse().ok();
                }
            }
            "x-website" | "x-project" | "x-github" => {
                if into.website.is_none() {
                    into.website = Some(val.to_string());
                }
            }
            "dependencies" | "requireddeps" => {
                for d in val.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    into.dependencies.push(d.to_string());
                }
            }
            "x-part-of" => {
                if into.part_of.is_none() {
                    into.part_of = Some(val.to_string());
                }
            }
            "group" => {
                if into.group.is_none() {
                    into.group = Some(val.to_string());
                }
            }
            "icontexture" => {
                if into.icon_texture.is_none() {
                    into.icon_texture = Some(val.to_string());
                }
            }
            _ => {}
        }
    }
    true
}

/// Scan `<install>\Interface\AddOns` and parse each folder's TOC.
/// Read one addon folder's TOCs (Forever-suffix TOC first, then the plain one,
/// then any *.toc). None when the folder holds no TOC at all.
pub fn read_addon_dir(p: &Path, name: &str) -> Option<AddonFolder> {
    let name = name.to_string();
    let mut af = AddonFolder { folder: name.clone(), ..Default::default() };
    // Forever-specific TOC first so its Interface/Version win.
    for suf in FOREVER_TOC_SUFFIXES {
        let candidate = p.join(format!("{name}{suf}.toc"));
        if candidate.is_file() {
            af.forever_toc = true;
            parse_toc(&candidate, &mut af);
        }
    }
    let generic = p.join(format!("{name}.toc"));
    let mut any = af.forever_toc;
    if generic.is_file() {
        any |= parse_toc(&generic, &mut af);
    }
    if !any {
        // Case-insensitive fallback: any *.toc in the folder.
        if let Ok(inner) = fs::read_dir(p) {
            for f in inner.flatten() {
                let fname = f.file_name().to_string_lossy().to_string();
                if fname.to_ascii_lowercase().ends_with(".toc") {
                    any |= parse_toc(&f.path(), &mut af);
                    let stem = fname.trim_end_matches(".toc").trim_end_matches(".TOC");
                    if FOREVER_TOC_SUFFIXES.iter().any(|s| stem.ends_with(s)) {
                        af.forever_toc = true;
                    }
                }
            }
        }
    }
    if !any {
        return None; // not an addon folder
    }
    if af.title.is_empty() {
        af.title = name.clone();
    }
    af.forever_interface = af.interfaces.iter().any(|n| FOREVER_INTERFACE_RANGE.contains(n));
    Some(af)
}

pub fn scan_addons(install: &Path) -> Vec<AddonFolder> {
    let addons = install.join("Interface").join("AddOns");
    let Ok(rd) = fs::read_dir(&addons) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.starts_with("Blizzard_") {
            continue;
        }
        if let Some(af) = read_addon_dir(&p, &name) {
            out.push(af);
        }
    }
    out.sort_by(|a, b| a.folder.to_ascii_lowercase().cmp(&b.folder.to_ascii_lowercase()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retail_only_folders_do_not_fit_forever() {
        let f = |ifaces: &[u32], forever_toc: bool| AddonFolder {
            interfaces: ifaces.to_vec(),
            forever_toc,
            forever_interface: ifaces.iter().any(|n| FOREVER_INTERFACE_RANGE.contains(n)),
            ..Default::default()
        };
        // Leatrix Plus 12.1.20 (the Retail main file): Incompatible in Forever.
        assert_eq!(fits_game(&f(&[120105, 120107], false), "forever", Some(16001)), Some(false));
        assert_eq!(fits_game(&f(&[16001], false), "forever", Some(16001)), Some(true));
        assert_eq!(fits_game(&f(&[11509, 16001, 120107], false), "forever", None), Some(true));
        assert_eq!(fits_game(&f(&[120107], true), "forever", Some(16001)), Some(true));
        assert_eq!(fits_game(&f(&[], false), "forever", Some(16001)), None);
        assert_eq!(fits_game(&f(&[11509], false), "classic", Some(11509)), Some(true));
        assert_eq!(fits_game(&f(&[120107], false), "classic", Some(11509)), Some(false));
        assert_eq!(fits_game(&f(&[120107], false), "classic", None), None);
        assert_eq!(edition_name(120107), "Retail");
        assert_eq!(edition_name(11509), "Classic Era");
        assert_eq!(interface_version(120105), "12.1.5");
    }

    #[test]
    fn reads_the_client_interface_from_build_info() {
        let text = "Branch!STRING:0|Active!DEC:1|Build Key!HEX:16|Version!STRING:0|Product!STRING:0\n\
                    eu|1|abc|12.1.5.70961|wow\n\
                    eu|1|def|1.15.9.70576|wow_classic_era\n\
                    eu|1|123|1.60.1.71139|wowf\n";
        assert_eq!(parse_build_info(text, "wowf"), Some(("1.60.1".into(), 16001)));
        assert_eq!(parse_build_info(text, "wow_classic_era"), Some(("1.15.9".into(), 11509)));
        assert_eq!(parse_build_info(text, "wow_classic_beta"), None);
        assert_eq!(parse_build_info("garbage", "wowf"), None);
        assert_eq!(parse_build_info("Product!STRING:0|Version!STRING:0\nwowf|1.x.1\n", "wowf"), None);
    }

    #[test]
    fn scans_group_with_required_dependencies_and_prefers_forever_metadata() {
        let root = std::env::temp_dir().join(format!("af-group-toc-{}", std::process::id()));
        let addon = root.join("Interface").join("AddOns").join("EllesmereUIActionBars");
        fs::create_dir_all(&addon).unwrap();
        fs::write(
            addon.join("EllesmereUIActionBars_Camelot.toc"),
            "## Interface: 16001\n## Group: \n## gRoUp:  EllesmereUI  \n\
             ## RequiredDeps: EllesmereUI\n## OptionalDeps: OptionalAddon\n",
        ).unwrap();
        fs::write(
            addon.join("EllesmereUIActionBars.toc"),
            "## Group: OtherSuite\n## Dependencies: LibStub\n",
        ).unwrap();

        let folders = scan_addons(&root);
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].group.as_deref(), Some("EllesmereUI"));
        assert_eq!(folders[0].dependencies, vec!["EllesmereUI", "LibStub"]);
        assert!(folders[0].part_of.is_none());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn live_forever_folder_is_recognised() {
        assert_eq!(product_flavor("wow_classic_beta").0, "forever");
        assert_eq!(product_flavor("wow_forever").0, "forever");
        assert_eq!(product_flavor("wow_classic_forever"), ("forever", "WoW: Forever".to_string()));
        assert_eq!(product_flavor("wow_classic_era").0, "other");
        let root = std::env::temp_dir().join(format!("af-forever-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let live = root.join("_forever_");
        std::fs::create_dir_all(live.join("Interface").join("AddOns")).unwrap();
        // Unknown product code in .flavor.info: the folder name still wins.
        std::fs::write(live.join(".flavor.info"), "Product Flavor!STRING:0\nwow_something_new\n").unwrap();
        let info = describe_install(&live).unwrap();
        assert_eq!(info.flavor, "forever");
        assert_eq!(info.label, "WoW: Forever");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn svfix_detected_by_wtf_marker_or_addon_link() {
        let root = std::env::temp_dir().join(format!("af-svfix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Interface").join("AddOns").join("Plain")).unwrap();
        assert!(!svfix_present(&root));
        std::fs::create_dir_all(root.join("Interface").join("AddOns").join("Plain").join("ForeverSVFixData")).unwrap();
        assert!(svfix_present(&root));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("WTF").join("ForeverSVFix")).unwrap();
        assert!(svfix_present(&root));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn strips_colour_codes() {
        assert_eq!(clean_title("|cff33ff99BigWigs|r Boss Mods"), "BigWigs Boss Mods");
        assert_eq!(clean_title("Plain"), "Plain");
        assert_eq!(clean_title("|TInterface\\Icons\\x:16|t Name"), "Name");
    }
}
