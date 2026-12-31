//! Download a release zip and swap it into `Interface\AddOns` safely.
//!
//! Layout rules:
//!  - work happens inside `<AddOns>\.addonforge-tmp\` so the final step is a
//!    same-volume rename (atomic per folder), never a slow cross-drive copy;
//!  - existing folders are moved aside first and restored if anything fails;
//!  - the zip crate refuses paths that escape the extraction directory;
//!  - the extracted tree is scanned: a program (exe, dll, Mach-O, app bundle,
//!    symlink) refuses the whole install; a helper script or shortcut the game
//!    never loads (an author's .py build tool, say) is left out and reported,
//!    so nothing runnable ever reaches the AddOns folder;
//!  - SavedVariables live in `WTF\`, which we never touch.

use anyhow::{anyhow, Context};
use futures_util::StreamExt;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const TMP_DIR: &str = ".addonforge-tmp";

/// File types that have no business inside a WoW addon.
const FORBIDDEN_EXT: &[&str] = &[
    "exe", "dll", "sys", "scr", "com", "pif", "cpl", "msi", "msp", "bat", "cmd", "ps1", "psm1",
    "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "jar", "py", "sh", "lnk", "reg", "inf",
    "ocx", "drv", "app", "dmg", "apk", "command", "dylib", "so", "pkg", "scpt", "tool", "terminal",
    "pyw", "mjs", "cjs", "url", "chm", "msc", "msix", "msixbundle", "appx", "appxbundle", "wsc", "ws",
    "psd1", "application", "gadget", "iso", "img", "vhd", "vhdx",
];

/// Scripts and shortcuts WoW never loads. Authors sometimes leave a build or
/// release helper in the zip (Skillet ships a .py), so these are left out of
/// the install instead of refusing the addon. Everything else in
/// FORBIDDEN_EXT is a program and still refuses the whole zip.
const SKIPPABLE_EXT: &[&str] = &[
    "py", "pyw", "sh", "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "mjs", "cjs",
    "wsf", "wsh", "ws", "wsc", "hta", "lnk", "url", "reg", "inf", "command", "tool", "terminal",
];

/// What the safety scan found in an extracted zip.
#[derive(Debug, Default)]
pub struct ScanReport {
    pub files: usize,
    /// Paths (relative to the zip root, `/`-separated) left out of the install.
    pub skipped: Vec<String>,
}

/// macOS bundles are directories; refuse folders with these extensions.
const FORBIDDEN_DIR_EXT: &[&str] = &[
    "app", "bundle", "framework", "kext", "plugin", "workflow", "appex", "prefpane", "saver",
];

/// Clock plus a counter: Update all downloads several addons at once, and two
/// can start in the same clock tick.
fn unique() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{n:x}-{seq}")
}

/// Exclusive lock on the addons folder's temp area, shared by every copy of the
/// app. The OS drops it if the process dies, so it cannot go stale. `wait` false
/// returns None when another copy holds it.
fn lock_tmp(addons_dir: &Path, wait: bool) -> Option<fs::File> {
    let dir = addons_dir.join(TMP_DIR);
    fs::create_dir_all(&dir).ok()?;
    let file = fs::OpenOptions::new().create(true).write(true).truncate(false).open(dir.join("lock")).ok()?;
    if wait {
        file.lock().ok()?;
    } else if file.try_lock().is_err() {
        return None;
    }
    Some(file)
}

/// Run at startup. An install interrupted by a crash leaves the folders it
/// replaced in `<tmp>/<id>/old`. Put back each one whose place is now empty;
/// any other backup is moved to `<tmp>/recovered` so nothing is deleted. A work
/// folder is only removed once all its backups have been moved out.
pub fn clean_tmp(addons_dir: &Path) {
    // Another copy of the app may be mid-install; its folders are not abandoned.
    let Some(_guard) = lock_tmp(addons_dir, false) else {
        crate::logi!("another AddonForge is installing; skipping recovery");
        return;
    };
    let tmp = addons_dir.join(TMP_DIR);
    let Ok(entries) = fs::read_dir(&tmp) else { return };
    let recovered = tmp.join("recovered");
    for entry in entries.flatten() {
        let work = entry.path();
        if !work.is_dir() || work == recovered {
            continue;
        }
        let mut all_moved = true;
        if let Ok(backups) = fs::read_dir(work.join("old")) {
            for backup in backups.flatten() {
                let name = backup.file_name();
                let target = addons_dir.join(&name);
                let moved = if target.exists() {
                    fs::create_dir_all(&recovered).is_ok()
                        && fs::rename(backup.path(), recovered.join(format!("{}-{}", entry.file_name().to_string_lossy(), name.to_string_lossy()))).is_ok()
                } else {
                    fs::rename(backup.path(), &target).is_ok()
                };
                crate::logi!("recovered interrupted install: {} ({})", name.to_string_lossy(), if target.exists() { "kept as a backup" } else { "restored" });
                all_moved &= moved;
            }
        }
        if all_moved {
            let _ = fs::remove_dir_all(&work);
        }
    }
}

/// Extract with limits, so a small archive cannot fill the disk. Entries that
/// would leave the destination are refused.
fn extract_limited(archive: &mut zip::ZipArchive<fs::File>, dest: &Path) -> anyhow::Result<()> {
    const MAX_ENTRIES: usize = 20_000;
    const MAX_BYTES: u64 = 1 << 30; // 1 GiB expanded
    use std::io::Read as _;
    if archive.len() > MAX_ENTRIES {
        anyhow::bail!("archive has {} files, more than the {MAX_ENTRIES} allowed", archive.len());
    }
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        // Manual extraction writes links as regular files, losing the mode
        // information before safety_scan can reject them.
        if entry.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000) {
            anyhow::bail!("archive contains a symbolic link");
        }
        let rel = entry.enclosed_name().ok_or_else(|| anyhow!("unsafe path in archive"))?;
        let out = dest.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        let remaining = MAX_BYTES - total;
        let mut file = fs::File::create(&out)?;
        let written = std::io::copy(&mut (&mut entry).take(remaining + 1), &mut file)?;
        if written > remaining {
            anyhow::bail!("archive expands past the {} MB limit", MAX_BYTES >> 20);
        }
        total += written;
    }
    Ok(())
}

pub async fn download(
    client: &reqwest::Client,
    url: &str,
    dest_dir: &Path,
    filename: &str,
) -> anyhow::Result<PathBuf> {
    fs::create_dir_all(dest_dir)?;
    let safe: String = filename
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    let safe = if safe.to_ascii_lowercase().ends_with(".zip") { safe } else { format!("{safe}.zip") };
    let path = dest_dir.join(format!("{}-{}", unique(), safe));
    let resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("download failed: {url}"))?
        .error_for_status()
        .with_context(|| format!("download refused: {url}"))?;
    let mut file = fs::File::create(&path)?;
    let mut stream = resp.bytes_stream();
    let mut total: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total += chunk.len() as u64;
        if total > 512 * 1024 * 1024 {
            anyhow::bail!("download exceeded 512 MB; refusing");
        }
        file.write_all(&chunk)?;
    }
    file.flush()?;
    Ok(path)
}

/// The folder name WoW expects: the one its `.toc` is named after. A GitHub
/// source archive unpacks as `GatherLite-7.6.3/GatherLite.toc`, so the folder
/// has to become `GatherLite`. Multi-TOC addons (`X.toc`, `X_Forever.toc`)
/// resolve to the shortest stem.
fn canonical_name(dir: &Path) -> Option<String> {
    let current = dir.file_name()?.to_string_lossy().to_string();
    let mut stems: Vec<String> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.to_ascii_lowercase().ends_with(".toc").then(|| n[..n.len() - 4].to_string())
        })
        .collect();
    if stems.is_empty() || stems.iter().any(|s| s.eq_ignore_ascii_case(&current)) {
        return Some(current);
    }
    // Per-flavour TOCs share a base name: `GatherLite_Tbc`, `GatherLite_Vanilla`
    // -> `GatherLite`. Strip a known suffix, then take the most common base.
    const SUFFIXES: &[&str] = &[
        "forever", "camelot", "vanilla", "classic", "era", "anniversary", "tbc", "bcc", "wrath", "wotlk", "wotlkc",
        "cata", "mists", "mop", "standard", "mainline", "retail",
    ];
    let base = |stem: &str| -> String {
        let lower = stem.to_ascii_lowercase();
        for suf in SUFFIXES {
            for sep in ['_', '-'] {
                let tail = format!("{sep}{suf}");
                if lower.ends_with(&tail) && lower.len() > tail.len() {
                    return stem[..stem.len() - tail.len()].to_string();
                }
            }
        }
        stem.to_string()
    };
    let mut counts: Vec<(String, usize)> = Vec::new();
    for stem in &stems {
        let b = base(stem);
        match counts.iter_mut().find(|(name, _)| name.eq_ignore_ascii_case(&b)) {
            Some(entry) => entry.1 += 1,
            None => counts.push((b, 1)),
        }
    }
    counts.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.len().cmp(&y.0.len())).then(x.0.cmp(&y.0)));
    stems.clear();
    Some(counts.remove(0).0)
}

fn has_toc(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .any(|e| e.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".toc"))
        })
        .unwrap_or(false)
}

/// Work out which extracted directories are addon folders.
fn addon_dirs(extracted: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(extracted)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    if dirs.is_empty() {
        anyhow::bail!("zip contains no addon folder");
    }
    // A wrapper directory (e.g. "MyAddon-1.2/") holding the real folders.
    if dirs.len() == 1 && !has_toc(&dirs[0]) {
        let inner: Vec<PathBuf> = fs::read_dir(&dirs[0])?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && has_toc(p))
            .collect();
        if !inner.is_empty() {
            return Ok(inner);
        }
    }
    let with_toc: Vec<PathBuf> = dirs.iter().filter(|d| has_toc(d)).cloned().collect();
    if with_toc.is_empty() {
        anyhow::bail!("zip has folders but none contains a .toc file");
    }
    Ok(with_toc)
}

/// Walk the extracted tree. Programs refuse the whole install; helper scripts
/// the game never loads are deleted from the extracted copy and reported.
pub fn safety_scan(root: &Path) -> anyhow::Result<ScanReport> {
    fn rel(root: &Path, p: &Path) -> String {
        p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
    }
    fn walk(root: &Path, dir: &Path, depth: usize, report: &mut ScanReport, drop: &mut Vec<PathBuf>) -> anyhow::Result<()> {
        if depth > 32 {
            anyhow::bail!("zip nests folders absurdly deep");
        }
        for e in fs::read_dir(dir)?.flatten() {
            let p = e.path();
            let ft = e.file_type()?;
            if ft.is_symlink() {
                anyhow::bail!("zip contains a symbolic link: {}", p.display());
            }
            if ft.is_dir() {
                let lower = e.file_name().to_string_lossy().to_ascii_lowercase();
                if lower.contains('.') && FORBIDDEN_DIR_EXT.contains(&lower.rsplit('.').next().unwrap_or("")) {
                    anyhow::bail!(
                        "SAFETY: refused, the zip contains an application bundle ({}) which no WoW addon needs",
                        rel(root, &p)
                    );
                }
                walk(root, &p, depth + 1, report, drop)?;
                continue;
            }
            report.files += 1;
            let name = e.file_name().to_string_lossy().to_string();
            let lower = name.to_ascii_lowercase();
            // "foo.lua.exe" style double extensions are caught by taking the last one.
            let ext = if lower.contains('.') { lower.rsplit('.').next().unwrap_or("") } else { "" };
            let forbidden = FORBIDDEN_EXT.contains(&ext);
            let skippable = SKIPPABLE_EXT.contains(&ext);
            if forbidden && !skippable {
                anyhow::bail!(
                    "SAFETY: refused, the zip contains an executable file ({}) which no WoW addon needs",
                    rel(root, &p)
                );
            }
            // Windows and macOS also run by "magic": check every file's first
            // bytes, including familiar addon extensions and helper scripts.
            let mut script = skippable;
            {
                // Fail closed: a file we can't read (e.g. mode 0o111) can't be vetted.
                let unreadable = || anyhow!("SAFETY: refused, cannot inspect {}", rel(root, &p));
                let mut f = fs::File::open(&p).map_err(|_| unreadable())?;
                let mut head = [0u8; 4];
                use std::io::Read;
                let n = f.read(&mut head).map_err(|_| unreadable())?;
                // Plain-text addon files can legitimately start with the letters
                // "MZ" (a Lua global such as MZQuests). A real program's header
                // has a control or high byte right after it; text never does.
                let text_file = matches!(ext, "lua" | "xml" | "toc" | "txt" | "md" | "json" | "html" | "css" | "csv");
                let binary_after = head[2..n.max(2)].iter().any(|&b| !(b.is_ascii_graphic() || b == b' ' || b == b'\t' || b == b'\r' || b == b'\n'));
                if n >= 2 && &head[..2] == b"MZ" && (!text_file || binary_after) {
                    anyhow::bail!("SAFETY: refused, {} is a Windows executable in disguise", rel(root, &p));
                }
                // Mach-O 32/64-bit (both byte orders) and universal (32/64-bit) binaries.
                if n == 4
                    && matches!(
                        head,
                        [0xFE, 0xED, 0xFA, 0xCE | 0xCF] | [0xCE | 0xCF, 0xFA, 0xED, 0xFE] | [0xCA, 0xFE, 0xBA, 0xBE | 0xBF]
                    )
                {
                    anyhow::bail!("SAFETY: refused, {} is a macOS executable in disguise", rel(root, &p));
                }
                // A "#!" script (a release helper with no extension) is a script too.
                if n >= 2 && &head[..2] == b"#!" {
                    script = true;
                }
            }
            if script {
                report.skipped.push(rel(root, &p));
                drop.push(p);
            }
        }
        Ok(())
    }
    let mut report = ScanReport::default();
    let mut drop = Vec::new();
    walk(root, root, 0, &mut report, &mut drop)?;
    // Fail closed: a script that can't be removed would be installed.
    for p in &drop {
        fs::remove_file(p).with_context(|| format!("SAFETY: refused, could not leave out {}", rel(root, p)))?;
    }
    report.skipped.sort();
    Ok(report)
}

/// Extract `zip_path` and move its addon folders into `addons_dir`,
/// replacing same-named folders. Returns the folder names installed.
/// `protected_folders` maps lowercase folder names to their owning package;
/// ownership only prevents replacing folders that are still present on disk.
/// Take the addons lock and hold it until the returned file is dropped. Blocks
/// while another copy of the app holds it.
pub fn lock_addons(addons_dir: &Path) -> anyhow::Result<fs::File> {
    lock_tmp(addons_dir, true).ok_or_else(|| anyhow!("could not lock the addons folder"))
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn place(
    zip_path: &Path,
    addons_dir: &Path,
    protected_folders: &HashMap<String, String>,
) -> anyhow::Result<Placed> {
    // Held until this install has finished or rolled back, so no other copy of
    // the app can recover or remove its folders in the meantime.
    let _guard = lock_addons(addons_dir)?;
    place_locked(zip_path, addons_dir, protected_folders, false)
}

/// Extraction gives every file the current time and the record is written right
/// after placement, so an untouched folder's files all date from the minutes
/// before it. Anything added, edited or put there separately does not.
pub fn unchanged_since(dir: &Path, installed_at: u64) -> bool {
    const LONGEST_INSTALL: u64 = 15 * 60;
    const CLOCK_STEP: u64 = 2; // FAT drives round file times
    if fs::symlink_metadata(dir).map_or(true, |m| m.file_type().is_symlink()) {
        return false;
    }
    own_files(dir).is_ok_and(|files| !files.is_empty() && files.iter().all(|file| {
        file.metadata().and_then(|m| m.modified()).ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .is_some_and(|t| (installed_at.saturating_sub(LONGEST_INSTALL)..=installed_at.saturating_add(CLOCK_STEP)).contains(&t.as_secs()))
    }))
}

/// Every file inside, leaving out links and what they lead to: ForeverSVFix
/// links SavedVariables into addon folders, and those files change all the time.
fn own_files(dir: &Path) -> std::io::Result<Vec<fs::DirEntry>> {
    let (mut files, mut dirs) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() && !kind.is_symlink() {
                dirs.push(entry.path());
            } else if kind.is_file() {
                files.push(entry);
            }
        }
    }
    Ok(files)
}

/// One digest for the names and contents of a folder's files, bar its marker.
fn contents_digest(dir: &Path, marker: &str) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut files: Vec<(String, PathBuf)> = own_files(dir)?.iter()
        .map(fs::DirEntry::path)
        .map(|p| (p.strip_prefix(dir).unwrap_or(&p).to_string_lossy().replace('\\', "/").to_ascii_lowercase(), p))
        .filter(|(name, _)| name != marker)
        .collect();
    files.sort();
    let mut all = Sha256::new();
    for (name, path) in files {
        let mut one = Sha256::new();
        std::io::copy(&mut fs::File::open(path)?, &mut one)?;
        all.update(name.as_bytes());
        all.update([0]);
        all.update(one.finalize());
    }
    Ok(format!("{:x}", all.finalize()))
}

/// Mark the QuestieTrace folder of an extracted bundle. The marker file goes when
/// the folder does; the digest shows when other files were unpacked over it.
fn mark_trace(dir: &Path) -> std::io::Result<String> {
    let id = unique();
    let name = format!(".addonforge-{id}");
    fs::File::create_new(dir.join(&name))?;
    Ok(format!("{id}:{}", contents_digest(dir, &name)?))
}

/// Does this folder still hold exactly what `mark_trace` saw?
pub fn trace_unchanged(dir: &Path, mark: &str) -> bool {
    let Some((id, digest)) = mark.split_once(':') else { return false };
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return false;
    }
    let name = format!(".addonforge-{id}");
    fs::symlink_metadata(dir.join(&name)).is_ok_and(|m| m.is_file() && m.len() == 0)
        && contents_digest(dir, &name).is_ok_and(|now| now == digest)
}

/// What an install put in place.
#[derive(Debug, Default)]
pub struct Placed {
    pub folders: Vec<String>,
    /// For `trace_unchanged`, when this was a bundle with its own QuestieTrace.
    pub questie_trace_marker: Option<String>,
    /// Helper scripts left out by the safety scan (relative zip paths).
    pub skipped: Vec<String>,
}

/// Like `place`, for callers that already hold the addons lock.
pub fn place_locked(
    zip_path: &Path,
    addons_dir: &Path,
    protected_folders: &HashMap<String, String>,
    mark_questie_bundle: bool,
) -> anyhow::Result<Placed> {
    fs::create_dir_all(addons_dir)?;
    let work = addons_dir.join(TMP_DIR).join(unique());
    let extract_dir = work.join("x");
    let backup_dir = work.join("old");
    fs::create_dir_all(&extract_dir)?;
    fs::create_dir_all(&backup_dir)?;

    // Set when a rollback could not put every folder back. The backups are then
    // kept in the work folder for clean_tmp to recover on the next start.
    let keep_backups = std::cell::Cell::new(false);

    let result = (|| -> anyhow::Result<Placed> {
        let file = fs::File::open(zip_path)?;
        let mut archive = zip::ZipArchive::new(file).context("not a valid zip")?;
        extract_limited(&mut archive, &extract_dir).context("extract failed")?;
        let scan = safety_scan(&extract_dir)?;
        crate::logi!("zip ok: {} files, no executables", scan.files);
        if !scan.skipped.is_empty() {
            crate::logi!("left out helper scripts the game never loads: {}", scan.skipped.join(", "));
        }

        // Compare actual names case-insensitively, including on case-sensitive volumes.
        let on_disk: HashSet<String> = fs::read_dir(addons_dir)?
            .map(|entry| entry.map(|e| e.file_name().to_string_lossy().to_ascii_lowercase()))
            .collect::<std::io::Result<_>>()?;
        // Resolve every final target before moving any installed folder aside.
        let mut targets = HashSet::new();
        let sources: Vec<(PathBuf, String)> = addon_dirs(&extract_dir)?
            .into_iter()
            .map(|src| {
                let original = src.file_name().ok_or_else(|| anyhow!("bad folder name"))?
                    .to_string_lossy().to_string();
                let name = canonical_name(&src).unwrap_or(original);
                if name.starts_with('.') || name.contains("..") || name.contains(['/', '\\', ':']) {
                    anyhow::bail!("refusing suspicious folder name {name}");
                }
                let lower = name.to_ascii_lowercase();
                if !targets.insert(lower.clone()) {
                    anyhow::bail!("ZIP has duplicate addon folder names: {name}");
                }
                if on_disk.contains(&lower) {
                    if let Some(owner) = protected_folders.get(&lower) {
                        anyhow::bail!("cannot replace addon folder {name}: it belongs to {owner}");
                    }
                }
                Ok((src, name))
            })
            .collect::<anyhow::Result<_>>()?;
        // Mark only the extracted bundle, before any live folder is moved.
        // Never stamp a directory found at the destination after the swap.
        let mut questie_trace_marker = None;
        if mark_questie_bundle && targets.contains("questie") {
            if let Some((trace, _)) = sources.iter().find(|(_, name)| name.eq_ignore_ascii_case("QuestieTrace")) {
                questie_trace_marker = Some(mark_trace(trace).context("could not mark the bundled QuestieTrace")?);
            }
        }
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new(); // (target, backup)
        let mut installed = Vec::new();

        let restore = |moved: &Vec<(PathBuf, PathBuf)>| {
            for (target, backup) in moved.iter().rev() {
                let _ = fs::remove_dir_all(target);
                if fs::rename(backup, target).is_err() && backup.exists() {
                    keep_backups.set(true);
                }
            }
        };

        for (src, name) in sources {
            let target = addons_dir.join(&name);
            let backup = backup_dir.join(&name);
            if target.exists() {
                if let Err(e) = fs::rename(&target, &backup) {
                    restore(&moved);
                    return Err(anyhow!("could not move aside {name}: {e} (is WoW running?)"));
                }
                moved.push((target.clone(), backup));
            } else {
                moved.push((target.clone(), backup));
            }
            if let Err(e) = fs::rename(&src, &target) {
                restore(&moved);
                return Err(anyhow!("could not install {name}: {e}"));
            }
            installed.push(name);
        }
        Ok(Placed { folders: installed, skipped: scan.skipped, questie_trace_marker })
    })();

    if !keep_backups.get() {
        let _ = fs::remove_dir_all(&work);
    } else {
        crate::loge!("install rollback incomplete; kept backups in {} for recovery", work.display());
    }
    let _ = fs::remove_file(zip_path);
    // Leave the tmp root tidy if empty.
    let _ = fs::remove_dir(addons_dir.join(TMP_DIR));
    result
}

/// Preview and install local archives from a bounded private copy. The user's
/// download is never passed to place_locked, which consumes its input.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ZipPlan {
    pub digest: String,
    pub folders: Vec<(String, bool)>,
    /// Helper scripts the install will leave out (shown in the preview).
    #[serde(default)]
    pub skipped: Vec<String>,
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn local_zip(path: &Path, addons: &Path, approved: Option<&ZipPlan>) -> anyhow::Result<ZipPlan> {
    let _lock = lock_addons(addons)?;
    local_zip_inner(path, addons, approved, None).map(|(plan, _)| plan)
}

/// Install a ZIP the user approved in the preview. The caller holds the addons
/// lock until the ownership records are saved, as for a download.
pub fn install_local_zip_locked(path: &Path, addons: &Path, approved: &ZipPlan) -> anyhow::Result<Placed> {
    local_zip_inner(path, addons, Some(approved), None).map(|(_, placed)| placed)
}

/// Preview a ZIP and also read each addon folder's TOCs, so the caller can say
/// whether the download is for the selected game before anything installs.
pub fn preview_local_zip(path: &Path, addons: &Path) -> anyhow::Result<(ZipPlan, Vec<crate::wow::AddonFolder>)> {
    let mut tocs = Vec::new();
    let _lock = lock_addons(addons)?;
    let (plan, _) = local_zip_inner(path, addons, None, Some(&mut tocs))?;
    Ok((plan, tocs))
}

fn local_zip_inner(
    path: &Path,
    addons: &Path,
    approved: Option<&ZipPlan>,
    mut tocs: Option<&mut Vec<crate::wow::AddonFolder>>,
) -> anyhow::Result<(ZipPlan, Placed)> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
        anyhow::bail!("Choose a downloaded .zip file");
    }
    let work = addons.join(TMP_DIR).join(unique());
    fs::create_dir_all(&work)?;
    let result = (|| -> anyhow::Result<(ZipPlan, Placed)> {
        let copy = work.join("download.zip");
        let mut input = fs::File::open(path)?.take(512 * 1024 * 1024 + 1);
        let mut output = fs::File::create(&copy)?;
        let size = std::io::copy(&mut input, &mut output)?;
        if size > 512 * 1024 * 1024 { anyhow::bail!("ZIP exceeds the 512 MB limit"); }
        drop(output);
        let mut file = fs::File::open(&copy)?;
        let mut hash = Sha256::new();
        let mut buf = [0u8; 65536];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 { break; }
            hash.update(&buf[..n]);
        }
        let extracted = work.join("preview");
        fs::create_dir_all(&extracted)?;
        let mut archive = zip::ZipArchive::new(fs::File::open(&copy)?)?;
        extract_limited(&mut archive, &extracted)?;
        let scan = safety_scan(&extracted)?;
        let mut seen = HashSet::new();
        let mut folders = Vec::new();
        for dir in addon_dirs(&extracted)? {
            let name = canonical_name(&dir).ok_or_else(|| anyhow!("bad addon folder name"))?;
            if name.starts_with('.') || name.contains("..") || name.contains(['/', '\\', ':'])
                || !seen.insert(name.to_ascii_lowercase()) {
                anyhow::bail!("ZIP has unsafe or duplicate addon folder names");
            }
            if let Some(out) = tocs.as_deref_mut() {
                if let Some(af) = crate::wow::read_addon_dir(&dir, &name) {
                    out.push(af);
                }
            }
            let exists = fs::read_dir(addons)?.flatten().any(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(&name));
            folders.push((name, exists));
        }
        folders.sort();
        let plan = ZipPlan { digest: format!("{:x}", hash.finalize()), folders, skipped: scan.skipped };
        let mut placed = Placed::default();
        if let Some(approved) = approved {
            if approved != &plan { anyhow::bail!("The ZIP or installed folders changed. Preview the ZIP again before installing."); }
            // Only a ZIP with Questie itself gets the bundle's marker.
            placed = place_locked(&copy, addons, &HashMap::new(), true)?;
        }
        Ok((plan, placed))
    })();
    let _ = fs::remove_dir_all(&work);
    result
}

/// Delete the given addon folders (used by "Remove").
#[cfg_attr(not(test), allow(dead_code))]
pub fn remove_folders(addons_dir: &Path, folders: &[String]) -> anyhow::Result<Vec<String>> {
    // Same lock as installs, so a removal cannot race an install in another copy.
    let _guard = lock_addons(addons_dir)?;
    remove_folders_locked(addons_dir, folders)
}

/// Like `remove_folders`, for callers that already hold the addons lock.
pub fn remove_folders_locked(addons_dir: &Path, folders: &[String]) -> anyhow::Result<Vec<String>> {
    let mut gone = Vec::new();
    for f in folders {
        if f.is_empty() || f.starts_with('.') || f.contains("..") || f.contains(['/', '\\']) {
            anyhow::bail!("refusing to remove suspicious folder name {f}");
        }
        let p = addons_dir.join(f);
        if p.is_dir() {
            fs::remove_dir_all(&p).with_context(|| format!("remove {f}"))?;
            gone.push(f.clone());
        }
    }
    Ok(gone)
}

/// Move the given addon folders to the Recycle Bin / Trash instead of deleting
/// them. Used for addons AddonForge did not install: it never knew what was in
/// them, so the removal has to be reversible. Caller holds the addons lock.
pub fn recycle_folders_locked(addons_dir: &Path, folders: &[String]) -> anyhow::Result<Vec<String>> {
    let mut paths = Vec::new();
    let mut gone = Vec::new();
    for f in folders {
        if f.is_empty() || f.starts_with('.') || f.contains("..") || f.contains(['/', '\\']) {
            anyhow::bail!("refusing to remove suspicious folder name {f}");
        }
        let p = addons_dir.join(f);
        let Ok(meta) = fs::symlink_metadata(&p) else { continue };
        if meta.file_type().is_symlink() {
            anyhow::bail!("{f} is a link, not an addon folder, so it was left alone");
        }
        if !meta.is_dir() {
            continue;
        }
        // The shell's delete is not our code: never hand it a tree that can
        // lead out of AddOns (ForeverSVFix links SavedVariables into folders).
        let links = crate::recycle::unlink_reparse_points(&p).with_context(|| format!("check {f} for links"))?;
        if links > 0 {
            crate::logi!("unlinked {links} link(s) inside {f} before moving it to the {}", crate::recycle::label());
        }
        paths.push(p);
        gone.push(f.clone());
    }
    if paths.is_empty() {
        return Ok(gone);
    }
    crate::recycle::to_trash(&paths).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_preview_reads_each_folders_game_versions() {
        let root = std::env::temp_dir().join(format!("addonforge-edition-{}", unique()));
        let addons = root.join("AddOns");
        fs::create_dir_all(&addons).unwrap();
        // The Retail main file Chris got from CurseForge's project page, plus a
        // folder that ships a _Forever TOC beside a Retail one.
        let zip = addon_zip(&root, &[
            ("Leatrix_Plus/Leatrix_Plus.toc", "## Interface: 120105, 120107\n## Version: 12.1.20"),
            ("Dual/Dual.toc", "## Interface: 120107"),
            ("Dual/Dual_Forever.toc", "## Interface: 16001"),
        ]);
        let (plan, tocs) = preview_local_zip(&zip, &addons).unwrap();
        assert_eq!(plan.folders.len(), 2);
        let get = |n: &str| tocs.iter().find(|a| a.folder == n).unwrap();
        assert_eq!(crate::wow::fits_game(get("Leatrix_Plus"), "forever", Some(16001)), Some(false));
        assert_eq!(crate::wow::fits_game(get("Dual"), "forever", Some(16001)), Some(true));
        // Previewing installs nothing.
        assert!(fs::read_dir(&addons).unwrap().flatten().all(|e| e.file_name().to_string_lossy().starts_with('.')));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn local_import_previews_replaces_and_keeps_download() {
        let root = std::env::temp_dir().join(format!("addonforge-local-{}", unique()));
        let addons = root.join("AddOns");
        fs::create_dir_all(addons.join("Example")).unwrap();
        fs::write(addons.join("Example/old.lua"), "old").unwrap();
        let zip = addon_zip(&root, &[("Example/Example.toc", "## Version: 2"), ("Example/new.lua", "ok"), ("Example_Options/Example_Options.toc", "## Version: 2")]);
        let plan = local_zip(&zip, &addons, None).unwrap();
        assert_eq!(plan.folders, vec![("Example".into(), true), ("Example_Options".into(), false)]);
        assert!(addons.join("Example/old.lua").exists());
        local_zip(&zip, &addons, Some(&plan)).unwrap();
        assert!(zip.exists());
        assert!(addons.join("Example/new.lua").exists());
        assert!(!addons.join("Example/old.lua").exists());
        assert!(addons.join("Example_Options/Example_Options.toc").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn local_import_refuses_changed_and_unsafe_archives() {
        let root = std::env::temp_dir().join(format!("addonforge-local-changed-{}", unique()));
        let addons = root.join("AddOns");
        let zip = addon_zip(&root, &[("Example/Example.toc", "## Version: 1")]);
        let plan = local_zip(&zip, &addons, None).unwrap();
        addon_zip(&root, &[("Example/Example.toc", "## Version: 2")]);
        assert!(local_zip(&zip, &addons, Some(&plan)).is_err());
        assert!(!addons.join("Example").exists());
        addon_zip(&root, &[("Example/Example.toc", "## Version: 2"), ("Example/bad.exe", "bad")]);
        assert!(local_zip(&zip, &addons, None).is_err());
        assert!(zip.exists());
        let _ = fs::remove_dir_all(root);
    }

    fn addon_zip(root: &Path, files: &[(&str, &str)]) -> PathBuf {
        fs::create_dir_all(root).unwrap();
        let path = root.join("release.zip");
        let mut archive = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        for (name, contents) in files {
            archive.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            archive.write_all(contents.as_bytes()).unwrap();
        }
        archive.finish().unwrap();
        path
    }

    #[test]
    fn protected_folder_prevents_changes_to_every_installed_folder() {
        let root = std::env::temp_dir().join(format!("af-owned-{}", unique()));
        let addons = root.join("AddOns");
        for name in ["AAddon", "ZDatabase"] {
            fs::create_dir_all(addons.join(name)).unwrap();
            fs::write(addons.join(name).join("keep.lua"), format!("original {name}")).unwrap();
        }
        let zip = addon_zip(&root, &[
            ("AAddon/AAddon.toc", "## Version: 2\n"),
            ("AAddon/new.lua", "new primary"),
            ("ZDATABASE/ZDatabase.toc", "## Version: 2\n"),
            ("ZDATABASE/new.lua", "new database"),
        ]);
        let protected = HashMap::from([("zdatabase".into(), "github:author/Database".into())]);
        let error = place(&zip, &addons, &protected).unwrap_err().to_string();
        assert!(error.contains("ZDATABASE"), "{error}");
        assert!(error.contains("github:author/Database"), "{error}");
        for name in ["AAddon", "ZDatabase"] {
            assert_eq!(fs::read_to_string(addons.join(name).join("keep.lua")).unwrap(), format!("original {name}"));
            assert!(!addons.join(name).join("new.lua").exists());
            assert!(!addons.join(name).join(format!("{name}.toc")).exists());
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn ownership_guard_checks_the_canonical_source_archive_name() {
        let root = std::env::temp_dir().join(format!("af-owned-canon-{}", unique()));
        let addons = root.join("AddOns");
        fs::create_dir_all(addons.join("SharedData")).unwrap();
        fs::write(addons.join("SharedData").join("keep.lua"), "keep database").unwrap();
        let zip = addon_zip(&root, &[
            ("Project-1.2/SharedData_Forever.toc", "## Version: 2\n"),
        ]);
        let protected = HashMap::from([("shareddata".into(), "folder:SharedData".into())]);
        let error = place(&zip, &addons, &protected).unwrap_err().to_string();
        assert!(error.contains("SharedData"), "{error}");
        assert!(error.contains("folder:SharedData"), "{error}");
        assert_eq!(fs::read_to_string(addons.join("SharedData").join("keep.lua")).unwrap(), "keep database");
        assert!(!addons.join("SharedData").join("SharedData_Forever.toc").exists());
        assert!(!addons.join("Project-1.2").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn missing_protected_folder_can_be_installed_but_is_protected_once_present() {
        let root = std::env::temp_dir().join(format!("af-owned-missing-{}", unique()));
        let addons = root.join("AddOns");
        let protected = HashMap::from([("shareddata".into(), "github:author/Database".into())]);
        let zip = addon_zip(&root, &[
            ("Project-1.2/SharedData_Forever.toc", "## Version: 1\n"),
            ("Project-1.2/data.lua", "original database"),
        ]);
        let installed = place(&zip, &addons, &protected).unwrap().folders;
        assert_eq!(installed, vec!["SharedData"]);
        assert_eq!(fs::read_to_string(addons.join("SharedData").join("SharedData_Forever.toc")).unwrap(), "## Version: 1\n");
        assert_eq!(fs::read_to_string(addons.join("SharedData").join("data.lua")).unwrap(), "original database");
        assert!(!addons.join("Project-1.2").exists());

        fs::create_dir_all(addons.join("AAddon")).unwrap();
        fs::write(addons.join("AAddon").join("keep.lua"), "original primary").unwrap();
        let zip = addon_zip(&root, &[
            ("AAddon/AAddon.toc", "## Version: 2\n"),
            ("AAddon/new.lua", "new primary"),
            ("Project-2.0/SharedData_Forever.toc", "## Version: 2\n"),
            ("Project-2.0/data.lua", "new database"),
        ]);
        let error = place(&zip, &addons, &protected).unwrap_err().to_string();
        assert!(error.contains("SharedData"), "{error}");
        assert!(error.contains("github:author/Database"), "{error}");
        assert_eq!(fs::read_to_string(addons.join("AAddon").join("keep.lua")).unwrap(), "original primary");
        assert!(!addons.join("AAddon").join("new.lua").exists());
        assert!(!addons.join("AAddon").join("AAddon.toc").exists());
        assert_eq!(fs::read_to_string(addons.join("SharedData").join("SharedData_Forever.toc")).unwrap(), "## Version: 1\n");
        assert_eq!(fs::read_to_string(addons.join("SharedData").join("data.lua")).unwrap(), "original database");
        assert!(!addons.join("Project-2.0").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn duplicate_canonical_targets_leave_existing_addons_untouched() {
        let root = std::env::temp_dir().join(format!("af-duplicate-{}", unique()));
        let addons = root.join("AddOns");
        fs::create_dir_all(addons.join("Core")).unwrap();
        fs::write(addons.join("Core/keep.lua"), "original").unwrap();
        let zip = addon_zip(&root, &[
            ("Bundle/Core-1/Core.toc", "## Version: 1\n"),
            ("Bundle/Core-2/Core.toc", "## Version: 2\n"),
        ]);
        let error = place(&zip, &addons, &HashMap::new()).unwrap_err().to_string();
        assert!(error.contains("duplicate"), "{error}");
        assert_eq!(fs::read_to_string(addons.join("Core/keep.lua")).unwrap(), "original");
        assert!(!addons.join("Core/Core.toc").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn addon_folders_are_installed_under_canonical_names() {
        let root = std::env::temp_dir().join(format!("af-folders-{}", unique()));
        let addons = root.join("AddOns");
        fs::create_dir_all(addons.join("Core")).unwrap();
        fs::write(addons.join("Core").join("old.lua"), "old primary").unwrap();
        let zip = addon_zip(&root, &[
            ("Bundle-1.2/Core-2.0/Core_Forever.toc", "## Version: 2\n"),
            ("Bundle-1.2/Core-2.0/new.lua", "new primary"),
            ("Bundle-1.2/Data/Data.toc", "## Version: 3\n"),
            ("Bundle-1.2/Data/new.lua", "new database"),
        ]);
        let mut installed = place(&zip, &addons, &HashMap::new()).unwrap().folders;
        installed.sort();
        assert_eq!(installed, vec!["Core", "Data"]);
        assert_eq!(fs::read_to_string(addons.join("Core").join("Core_Forever.toc")).unwrap(), "## Version: 2\n");
        assert_eq!(fs::read_to_string(addons.join("Data").join("Data.toc")).unwrap(), "## Version: 3\n");
        assert_eq!(fs::read_to_string(addons.join("Core").join("new.lua")).unwrap(), "new primary");
        assert_eq!(fs::read_to_string(addons.join("Data").join("new.lua")).unwrap(), "new database");
        assert!(!addons.join("Core").join("old.lua").exists());
        assert!(!addons.join("Core-2.0").exists());
        assert!(!addons.join("Bundle-1.2").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    /// ForeverSVFix puts a directory link inside addon folders that points at
    /// the user's SavedVariables. Replacing or cleaning up an addon folder must
    /// remove the link, never what it points to.
    #[test]
    #[cfg(windows)]
    fn removing_a_folder_never_follows_a_junction() {
        let root = std::env::temp_dir().join(format!("af-junction-{}", unique()));
        let saved = root.join("WTF").join("SavedVariables");
        fs::create_dir_all(&saved).unwrap();
        fs::write(saved.join("Addon.lua"), "keep me").unwrap();
        let addon = root.join("AddOns").join("Addon");
        fs::create_dir_all(&addon).unwrap();
        let link = addon.join("ForeverSVFixData");
        use std::os::windows::process::CommandExt;
        let made = std::process::Command::new("cmd")
            .creation_flags(0x08000000)
            .args(["/c", "mklink", "/J", &link.to_string_lossy(), &saved.to_string_lossy()])
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink failed: {}", String::from_utf8_lossy(&made.stderr));
        assert!(link.join("Addon.lua").exists(), "junction should expose the file");
        fs::remove_dir_all(&addon).unwrap();
        assert!(!addon.exists());
        assert!(saved.join("Addon.lua").exists(), "the linked SavedVariables file must survive");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn safety_scan_refuses_executables() {
        let root = std::env::temp_dir().join(format!("af-safety-{}", unique()));
        let addon = root.join("Evil");
        fs::create_dir_all(&addon).unwrap();
        fs::write(addon.join("Evil.toc"), "## Interface: 16001\n").unwrap();
        fs::write(addon.join("Evil.lua"), "print(1)\n").unwrap();
        assert!(safety_scan(&root).is_ok());
        fs::write(addon.join("helper.exe"), b"MZ\0\0").unwrap();
        let err = safety_scan(&root).unwrap_err().to_string();
        assert!(err.contains("SAFETY"), "{err}");
        fs::remove_file(addon.join("helper.exe")).unwrap();
        // Disguised: no extension, MZ header.
        fs::write(addon.join("README"), b"MZ\x90\x00").unwrap();
        assert!(safety_scan(&root).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn safety_scan_checks_magic_for_addon_extensions() {
        let root = std::env::temp_dir().join(format!("af-magic-{}", unique()));
        fs::create_dir_all(&root).unwrap();
        for ext in ["lua", "xml", "toc", "png", "blp", "txt", "json"] {
            let file = root.join(format!("payload.{ext}"));
            for bytes in [&b"MZ\x90\0"[..], &[0xCF, 0xFA, 0xED, 0xFE][..]] {
                fs::write(&file, bytes).unwrap();
                let err = safety_scan(&root).unwrap_err().to_string();
                assert!(err.contains("executable in disguise"), "{ext}: {err}");
            }
            fs::remove_file(file).unwrap();
        }
        // Borland-style "MZP\0" is still a program; Lua that starts with the
        // letters MZ is not.
        fs::write(root.join("payload.lua"), b"MZP\0").unwrap();
        assert!(safety_scan(&root).unwrap_err().to_string().contains("executable in disguise"));
        fs::write(root.join("payload.lua"), "MZQuests = {}\n").unwrap();
        fs::write(root.join("notes.txt"), "MZ").unwrap();
        assert!(safety_scan(&root).is_ok(), "text starting with MZ is fine");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn source_archive_folder_takes_its_toc_name() {
        let root = std::env::temp_dir().join(format!("af-canon-{}", unique()));
        let wrapped = root.join("GatherLite-7.6.3");
        fs::create_dir_all(&wrapped).unwrap();
        fs::write(wrapped.join("GatherLite.toc"), "## Interface: 16001\n").unwrap();
        fs::write(wrapped.join("GatherLite_Forever.toc"), "## Interface: 16001\n").unwrap();
        assert_eq!(canonical_name(&wrapped).as_deref(), Some("GatherLite"));
        // Only per-flavour TOCs, no plain one (GatherLite 7.6.3 on GitHub).
        let flavours = root.join("GatherLite-7.6.4");
        fs::create_dir_all(&flavours).unwrap();
        for f in ["GatherLite_Cata.toc", "GatherLite_Tbc.toc", "GatherLite_Vanilla.toc", "GatherLite_Wrath.toc"] {
            fs::write(flavours.join(f), "").unwrap();
        }
        assert_eq!(canonical_name(&flavours).as_deref(), Some("GatherLite"));
        let proper = root.join("BigWigs");
        fs::create_dir_all(&proper).unwrap();
        fs::write(proper.join("BigWigs.toc"), "").unwrap();
        fs::write(proper.join("BigWigs_Forever.toc"), "").unwrap();
        assert_eq!(canonical_name(&proper).as_deref(), Some("BigWigs"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn safety_scan_refuses_mach_o() {
        let root = std::env::temp_dir().join(format!("af-macho-{}", unique()));
        let addon = root.join("Evil");
        fs::create_dir_all(&addon).unwrap();
        fs::write(addon.join("Evil.toc"), "## Interface: 16001\n").unwrap();
        // 64-bit Mach-O header behind a harmless-looking extension.
        fs::write(addon.join("data.bin"), [0xCF, 0xFA, 0xED, 0xFE, 0x07, 0x00]).unwrap();
        let err = safety_scan(&root).unwrap_err().to_string();
        assert!(err.contains("macOS executable"), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn safety_scan_refuses_other_runnable_file_types() {
        let root = std::env::temp_dir().join(format!("af-types-{}", unique()));
        let addon = root.join("Evil");
        fs::create_dir_all(&addon).unwrap();
        fs::write(addon.join("Evil.toc"), "## Interface: 16001
").unwrap();
        fs::write(addon.join("notes.lua"), "-- fine
").unwrap();
        assert!(safety_scan(&root).is_ok());
        for name in ["help.chm", "console.msc", "pack.msix", "disk.iso", "LIB.DLL", "tool.jar", "x.lua.exe"] {
            let file = addon.join(name);
            fs::write(&file, "text, no magic bytes").unwrap();
            let err = safety_scan(&root).unwrap_err().to_string();
            assert!(err.contains("executable file"), "{name}: {err}");
            fs::remove_file(&file).unwrap();
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn safety_scan_leaves_out_helper_scripts_and_keeps_the_addon() {
        // Skillet ships a .py release helper; the addon itself is fine.
        let root = std::env::temp_dir().join(format!("af-skip-{}", unique()));
        let addon = root.join("Skillet");
        fs::create_dir_all(addon.join("tools")).unwrap();
        fs::write(addon.join("Skillet.toc"), "## Interface: 16001
").unwrap();
        fs::write(addon.join("Skillet.lua"), "print(1)
").unwrap();
        for name in ["tools/locale.py", "run.pyw", "open.url", "SHOUT.MJS", "build.BAT", "release"] {
            let body = if name == "release" { "#!/bin/sh
echo hi
" } else { "text, no magic bytes" };
            fs::write(addon.join(name), body).unwrap();
        }
        let report = safety_scan(&root).unwrap();
        assert_eq!(
            report.skipped,
            vec![
                "Skillet/SHOUT.MJS", "Skillet/build.BAT", "Skillet/open.url",
                "Skillet/release", "Skillet/run.pyw", "Skillet/tools/locale.py",
            ]
        );
        assert_eq!(report.files, 8);
        // Left out means gone from the extracted copy, so it can never be installed.
        for name in ["tools/locale.py", "run.pyw", "open.url", "SHOUT.MJS", "build.BAT", "release"] {
            assert!(!addon.join(name).exists(), "{name} should be removed");
        }
        assert!(addon.join("Skillet.lua").exists() && addon.join("Skillet.toc").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn safety_scan_still_refuses_a_program_behind_a_script_name() {
        let root = std::env::temp_dir().join(format!("af-skipmz-{}", unique()));
        let addon = root.join("Evil");
        fs::create_dir_all(&addon).unwrap();
        fs::write(addon.join("Evil.toc"), "## Interface: 16001
").unwrap();
        fs::write(addon.join("helper.py"), [b'M', b'Z', 0x90, 0x00]).unwrap();
        let err = safety_scan(&root).unwrap_err().to_string();
        assert!(err.contains("Windows executable"), "{err}");
        fs::write(addon.join("helper.py"), [0xCF, 0xFA, 0xED, 0xFE]).unwrap();
        let err = safety_scan(&root).unwrap_err().to_string();
        assert!(err.contains("macOS executable"), "{err}");
        // A refused zip removes nothing: the whole install stops instead.
        assert!(addon.join("helper.py").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn place_installs_the_addon_without_its_helper_scripts() {
        let root = std::env::temp_dir().join(format!("af-placeskip-{}", unique()));
        let addons = root.join("AddOns");
        fs::create_dir_all(&addons).unwrap();
        let zip = root.join("Skillet.zip");
        {
            let mut archive = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
            for (name, body) in [
                ("Skillet/Skillet.toc", "## Interface: 16001
"),
                ("Skillet/Skillet.lua", "print(1)
"),
                ("Skillet/tools/locale.py", "print('hi')
"),
            ] {
                archive.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
                archive.write_all(body.as_bytes()).unwrap();
            }
            archive.finish().unwrap();
        }
        let placed = place(&zip, &addons, &HashMap::new()).unwrap();
        assert_eq!(placed.folders, vec!["Skillet"]);
        assert_eq!(placed.skipped, vec!["Skillet/tools/locale.py"]);
        assert!(addons.join("Skillet").join("Skillet.lua").exists());
        assert!(!addons.join("Skillet").join("tools").join("locale.py").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn safety_scan_refuses_app_bundle() {
        let root = std::env::temp_dir().join(format!("af-mac-{}", unique()));
        let addon = root.join("Evil");
        fs::create_dir_all(&addon).unwrap();
        fs::write(addon.join("Evil.toc"), "## Interface: 16001
").unwrap();
        fs::create_dir_all(addon.join("Helper.app").join("Contents")).unwrap();
        let err = safety_scan(&root).unwrap_err().to_string();
        assert!(err.contains("application bundle"), "{err}");
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("af-recovery-{name}-{}", unique()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn interrupted_install_puts_back_the_old_folder() {
        let addons = scratch("restore");
        // A crash after the old folder was moved aside and before the new one landed.
        let old = addons.join(TMP_DIR).join("work1").join("old").join("Questie");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("Questie.lua"), "keep me").unwrap();
        clean_tmp(&addons);
        assert_eq!(fs::read_to_string(addons.join("Questie").join("Questie.lua")).unwrap(), "keep me");
        assert!(!addons.join(TMP_DIR).join("work1").exists());
    }

    #[test]
    fn interrupted_install_keeps_old_folder_when_a_new_one_exists() {
        let addons = scratch("keep");
        fs::create_dir_all(addons.join("Questie")).unwrap();
        fs::write(addons.join("Questie").join("new.lua"), "new").unwrap();
        let old = addons.join(TMP_DIR).join("work2").join("old").join("Questie");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("old.lua"), "old").unwrap();
        clean_tmp(&addons);
        // The new install stays in place, and the old folder is kept for recovery.
        assert!(addons.join("Questie").join("new.lua").exists());
        assert!(addons.join(TMP_DIR).join("recovered").join("work2-Questie").join("old.lua").exists());
    }

    #[test]
    fn extraction_refuses_paths_that_leave_the_folder() {
        let dir = scratch("zip");
        let zip_path = dir.join("evil.zip");
        {
            let file = fs::File::create(&zip_path).unwrap();
            let mut w = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            w.start_file("../escape.txt", opts).unwrap();
            std::io::Write::write_all(&mut w, b"nope").unwrap();
            w.finish().unwrap();
        }
        let mut archive = zip::ZipArchive::new(fs::File::open(&zip_path).unwrap()).unwrap();
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        assert!(extract_limited(&mut archive, &out).is_err());
        assert!(!dir.join("escape.txt").exists());
    }

    #[test]
    fn extraction_refuses_archive_symlinks_before_writing() {
        let dir = scratch("zip-link");
        let zip_path = dir.join("link.zip");
        {
            let mut writer = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
            writer.add_symlink("Addon/link.lua", "../../outside", zip::write::SimpleFileOptions::default()).unwrap();
            writer.finish().unwrap();
        }
        let mut archive = zip::ZipArchive::new(fs::File::open(zip_path).unwrap()).unwrap();
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        let error = extract_limited(&mut archive, &out).unwrap_err().to_string();
        assert!(error.contains("symbolic link"), "{error}");
        assert!(!out.join("Addon/link.lua").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recovery_waits_while_another_copy_holds_the_lock() {
        let addons = scratch("lock");
        let old = addons.join(TMP_DIR).join("work3").join("old").join("Atlas");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("Atlas.lua"), "mid install").unwrap();
        let _held = lock_tmp(&addons, true).unwrap();
        clean_tmp(&addons);
        // Nothing was moved: the other copy is still installing.
        assert!(old.join("Atlas.lua").exists());
        assert!(!addons.join("Atlas").exists());
    }

    #[test]
    fn removal_waits_for_the_install_lock() {
        let addons = scratch("remove-lock");
        let addon = addons.join("Atlas");
        fs::create_dir_all(&addon).unwrap();
        fs::write(addon.join("Atlas.lua"), "x").unwrap();
        // Another copy is installing: it holds the lock.
        let held = lock_tmp(&addons, true).unwrap();
        let (dir, folders) = (addons.clone(), vec!["Atlas".to_string()]);
        let worker = std::thread::spawn(move || remove_folders(&dir, &folders));
        std::thread::sleep(std::time::Duration::from_millis(300));
        // The removal must still be waiting, not deleting under the install.
        assert!(addon.exists());
        drop(held);
        let gone = worker.join().unwrap().unwrap();
        assert_eq!(gone, vec!["Atlas".to_string()]);
        assert!(!addon.exists());
    }
}

