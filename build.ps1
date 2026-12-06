# AddonForge build + deliver (the owner's studio convention, cloned from MechaBud's build-apk.ps1)
#
#   .\build.ps1                       # bump build number AND patch version (0.4.1 -> 0.4.2), test, build, write build\latest.json
#   .\build.ps1 -SetVersion 0.5.0     # set the semver instead (tauri.conf.json, Cargo.toml, package.json)
#   .\build.ps1 -KeepVersion          # bump only the build number (local test builds)
#   .\build.ps1 -Note "what changed"  # release note for latest.json + the GitHub release (omitted = keep previous)
#   .\build.ps1 -SkipTests
#   .\build.ps1 -Release              # also publish the GitHub release (tag v<ver>-b<n>) with the exe + latest.json
#   .\build.ps1 -DeliverOnly -Release # no bump/build: publish the newest build\*.exe as it is
#
# Output: build\AddonForge-v<ver>-b<build>.exe (old builds archived, keep 5)
# Distribution: GitHub Releases only (a Windows tool, not a web app).
# Users get new builds through the app's own self-update banner (reads latest.json from the latest release).
param([string]$SetVersion = "", [string]$Note = "", [switch]$SkipTests, [switch]$DeliverOnly, [switch]$Release, [string]$ConfirmTag = "", [switch]$Unsigned, [switch]$KeepVersion, [switch]$NoWinget)
if ($Unsigned -and $Release) { throw "-Release needs a signed build; drop -Unsigned." }
$ErrorActionPreference = "Stop"
$root  = $PSScriptRoot
$tauri = Join-Path $root "src-tauri"
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"

function WriteUtf8NoBom($path, $text) { [IO.File]::WriteAllText($path, $text, (New-Object Text.UTF8Encoding $false)) }

# ---- code signing (Azure Artifact Signing, publisher Pocket Forge Studios Ltd) ----
# Microsoft's signtool plug-in and the account settings live in private\signing\
# (git-ignored: dlib\ = Microsoft.ArtifactSigning.Client bin\x64, signing.json).
# Credentials come from the Azure CLI sign-in (az login), never from a file.
# Contributors without it build with -Unsigned; -Release refuses unsigned files.
$signDir  = Join-Path $root "private\signing"
$signDlib = Join-Path $signDir "dlib\Azure.CodeSigning.Dlib.dll"
$signMeta = Join-Path $signDir "signing.json"
$signTool = $null
$signArgs = $null
if (-not $Unsigned) {
    $signTool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Recurse -Filter signtool.exe -ErrorAction SilentlyContinue |
        Where-Object FullName -match '\\x64\\' | Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
    if (-not $signTool) { throw "signtool.exe not found (Windows SDK). Build with -Unsigned for a local test build." }
    if (-not (Test-Path $signDlib) -or -not (Test-Path $signMeta)) { throw "signing plug-in or settings missing in $signDir. Build with -Unsigned for a local test build." }
    if (-not (Get-Command az -ErrorAction SilentlyContinue)) { throw "Azure CLI (az) not found; it supplies the signing sign-in." }
    $signArgs = @("sign", "/fd", "SHA256", "/tr", "http://timestamp.acs.microsoft.com", "/td", "SHA256", "/dlib", $signDlib, "/dmdf", $signMeta)
}
function Test-Signed($file) {
    $s = Get-AuthenticodeSignature $file
    return ($s.Status -eq "Valid" -and $s.SignerCertificate.Subject -match 'O=Pocket Forge Studios Ltd')
}
function Sign-File($file) {
    if (Test-Signed $file) { return }
    & $signTool @signArgs $file | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "signing failed for $file (no credential? az login --tenant <studio tenant>)" }
    if (-not (Test-Signed $file)) { throw "$file is not validly signed by Pocket Forge Studios Ltd after signing" }
    Write-Host "signed $(Split-Path $file -Leaf)" -ForegroundColor Green
}

# ---- version + build number ---------------------------------------------
$confPath = Join-Path $tauri "tauri.conf.json"
$conf = Get-Content $confPath -Raw | ConvertFrom-Json
if (-not $SetVersion -and -not $DeliverOnly -and -not $KeepVersion) {
    # Every build gets its own version (0.4.0 -> 0.4.1): winget and Windows'
    # Apps list tell releases apart by version, not by our build number.
    if ($conf.version -notmatch '^(\d+)\.(\d+)\.(\d+)$') { throw "version must be x.y.z (got '$($conf.version)')" }
    $SetVersion = "$($Matches[1]).$($Matches[2]).$([int]$Matches[3] + 1)"
}
$version = if ($SetVersion) { $SetVersion } else { $conf.version }
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw "version must be x.y.z (got '$version')" }

$buildFile = Join-Path $root "build\.buildnum"
$build = 0
if (Test-Path $buildFile) { $build = [int](Get-Content $buildFile -Raw).Trim() }
if (-not $DeliverOnly) {
    $build++
    New-Item -ItemType Directory -Force (Join-Path $root "build") | Out-Null
    WriteUtf8NoBom $buildFile "$build"
}

if ($SetVersion) {
    foreach ($f in @($confPath, (Join-Path $root "package.json"))) {
        $t = Get-Content $f -Raw
        $t = $t -replace '"version":\s*"[^"]+"', "`"version`": `"$version`""
        WriteUtf8NoBom $f $t
    }
    $cargo = Join-Path $tauri "Cargo.toml"
    $t = Get-Content $cargo -Raw
    $t = $t -replace '(?m)^version = "[^"]+"', "version = `"$version`""
    WriteUtf8NoBom $cargo $t
}
Write-Host "AddonForge v$version build $build" -ForegroundColor Cyan

# ---- verify + build -----------------------------------------------------
if ($DeliverOnly) {
    $exe = Get-ChildItem (Join-Path $root "build") -Filter "AddonForge-v*.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $exe) { throw "nothing in build\ to deliver" }
    $name = $exe.Name; $out = $exe.FullName
    $setupName = ($name -replace "^AddonForge-", "AddonForge-Setup-")
    if ($name -match '-v(\d+\.\d+\.\d+)-b(\d+)\.exe$') { $version = $Matches[1]; $build = [int]$Matches[2] }
    $sizeMB = [math]::Round($exe.Length / 1MB, 1)
    Write-Host "reusing $name ($sizeMB MB)" -ForegroundColor Cyan
} else {
Push-Location $tauri
try {
    # Security gate (studio rule): refuses to build if any protection is weakened.
    node (Join-Path $root "scripts\security-check.mjs")
    if ($LASTEXITCODE -ne 0) { throw "SECURITY CHECK FAILED - not building. Fix the config; never weaken a protection to get a build out." }
    # Apps from build 32 only use GitHub's catalogue when catalog/forever.json.sig
    # matches it. Re-sign after every catalogue edit:
    #   node scripts/sign-release.js --text catalog/forever.json
    if ($env:ADDONFORGE_RELEASE_KEY) {
        node (Join-Path $root "scripts\sign-release.js") --verify --text (Join-Path $root "catalog\forever.json")
        if ($LASTEXITCODE -ne 0) { throw "catalog/forever.json.sig does not match the catalogue - re-sign it (node scripts/sign-release.js --text catalog/forever.json) and commit both" }
    } else {
        Write-Warning "ADDONFORGE_RELEASE_KEY not set: catalogue signature not checked"
    }
    if (-not $SkipTests) {
        cargo test | Select-Object -Last 3
        if ($LASTEXITCODE -ne 0) { throw "cargo test failed - not building" }
    }
} finally { Pop-Location }

Push-Location $root
try {
    $env:ADDONFORGE_BUILD = "$build"   # baked into the exe (selfupdate::build)
    # Panic locations in dependencies can retain the local account path even
    # with debug symbols stripped. Remap it before compiling public artifacts.
    $previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
    $releaseFlags = @()
    if ($previousFlags) { $releaseFlags += $previousFlags.Split([char]31) }
    elseif ($env:RUSTFLAGS) { $releaseFlags += ($env:RUSTFLAGS -split '\s+' | Where-Object { $_ }) }
    $profilePath = [Environment]::GetFolderPath('UserProfile')
    if (-not $profilePath) { throw "Cannot locate the build profile for private-path remapping" }
    $releaseFlags += "--remap-path-prefix=$profilePath=C:\build-user"
    $releaseFlags += "--remap-path-prefix=$($profilePath.Replace('\', '/'))=C:/build-user"
    $env:CARGO_ENCODED_RUSTFLAGS = $releaseFlags -join [char]31
    try {
        # exe + NSIS installer (bundle targets in tauri.conf.json). When signing,
        # Tauri runs signCommand on the app exe before packing it and on the
        # installer afterwards, so the installed copy is signed too.
        $tauriArgs = @()
        if (-not $Unsigned) {
            $signConf = Join-Path $tauri "target\sign-config.json"
            New-Item -ItemType Directory -Force (Split-Path $signConf) | Out-Null
            $sc = @{ bundle = @{ windows = @{ signCommand = @{ cmd = $signTool; args = @($signArgs + "%1") } } } }
            WriteUtf8NoBom $signConf ($sc | ConvertTo-Json -Depth 6)
            $tauriArgs = @("--config", $signConf)
        }
        npx tauri build @tauriArgs
        if ($LASTEXITCODE -ne 0) { throw "tauri build failed" }
    } finally { $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags }
} finally { Pop-Location }

$exe = Join-Path $tauri "target\release\addonforge.exe"
if (-not (Test-Path $exe)) { throw "expected $exe" }
if (-not $Unsigned) { Sign-File $exe }   # no-op if Tauri already signed it

# ---- archive old builds, keep 5 ------------------------------------------
$name = "AddonForge-v$version-b$build.exe"
$out  = Join-Path $root "build\$name"
Copy-Item $exe $out -Force
Get-ChildItem (Join-Path $root "build") -Filter "AddonForge-v*.exe" |
    Sort-Object LastWriteTime -Descending | Select-Object -Skip 5 | Remove-Item -Force
$sizeMB = [math]::Round((Get-Item $out).Length / 1MB, 1)
Write-Host "built $out ($sizeMB MB)" -ForegroundColor Green
$setupSrc = Get-ChildItem (Join-Path $tauri "target\release\bundle\nsis") -Filter "*-setup.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if ($setupSrc) {
    $setupName = "AddonForge-Setup-v$version-b$build.exe"
    if (-not $Unsigned) { Sign-File $setupSrc.FullName }
    Copy-Item $setupSrc.FullName (Join-Path $root "build\$setupName") -Force
    Get-ChildItem (Join-Path $root "build") -Filter "AddonForge-Setup-*.exe" | Sort-Object LastWriteTime -Descending | Select-Object -Skip 5 | Remove-Item -Force
    Write-Host "built installer build\$setupName" -ForegroundColor Green
}
}

# ---- release note ----------------------------------------------------------
# -Note "..." sets the note used for latest.json + the GitHub release; omitted = keep the previous one.
$notePath = Join-Path $root "build\.note"
$whatsNew = $Note
if ($whatsNew -eq "" -and (Test-Path $notePath)) { $whatsNew = (Get-Content $notePath -Raw).Trim() }
WriteUtf8NoBom $notePath $whatsNew

# ---- notes history (build\.history.json) ----------------------------------
# Newest first, last 8 builds. The app shows every note between the build a
# user last ran and the one they just got, so skipped builds are not lost.
$historyPath = Join-Path $root "build\.history.json"
$history = @()
# PS 5.1 hands a JSON array back as ONE object; ForEach-Object unrolls it.
if (Test-Path $historyPath) { $history = @((Get-Content $historyPath -Raw | ConvertFrom-Json) | ForEach-Object { $_ }) }
$history = @($history | Where-Object { $_.build -ne $build })
$history = @([pscustomobject]@{ version = $version; build = $build; notes = $whatsNew }) + $history
$history = @($history | Sort-Object -Property build -Descending | Select-Object -First 8)
WriteUtf8NoBom $historyPath (ConvertTo-Json @($history) -Depth 3)

# ---- latest.json (self-update manifest) ----------------------------------
# The app fetches https://github.com/Topher121/AddonForge/releases/latest/download/latest.json
$tag = "v$version-b$build"
$latest = [ordered]@{
    version  = $version
    build    = $build
    filename = $name
    url      = "https://github.com/Topher121/AddonForge/releases/download/$tag/$name"
    size     = (Get-Item $out).Length
    sha256   = (Get-FileHash $out -Algorithm SHA256).Hash.ToLower()
    notes    = $whatsNew
    history  = @($history)
}
$latestPath = Join-Path $root "build\latest.json"
WriteUtf8NoBom $latestPath ($latest | ConvertTo-Json -Depth 4)

# Sign the manifest with the offline release key (kept outside the repo; see
# scripts/sign-release.js). A release without a signature would leave every
# updated install refusing updates, so -Release stops without one.
$sigPath = "$latestPath.sig"
if ($env:ADDONFORGE_RELEASE_KEY) {
    & node (Join-Path $root "scripts\sign-release.js") $latestPath
    if ($LASTEXITCODE -ne 0) { throw "signing latest.json failed" }
    & node (Join-Path $root "scripts\sign-release.js") --verify $latestPath
    if ($LASTEXITCODE -ne 0) { throw "signature check failed after signing" }
} elseif ($Release) {
    throw "Not publishing: set ADDONFORGE_RELEASE_KEY to the release key path so latest.json is signed."
}

# ---- Defender gate: never publish a file Defender flags -------------------
# Scans the exact exe (and installer) about to be released. Read-only with
# respect to Defender: no settings, exclusions or restores. Any detection on
# these files stops the build before anything reaches GitHub.
$gateStart = Get-Date
$gateFiles = @($out)
if ($setupName -and (Test-Path (Join-Path $root "build\$setupName"))) { $gateFiles += (Join-Path $root "build\$setupName") }
foreach ($f in $gateFiles) {
    try { Start-MpScan -ScanType CustomScan -ScanPath $f -ErrorAction Stop }
    catch { throw "Defender scan could not run on $f ($($_.Exception.Message)). Not publishing." }
}
Start-Sleep -Seconds 3
# No time filter: a repeat detection of a known threat keeps its original
# InitialDetectionTime, so any detection that names these files blocks the
# release. Fails closed; the file names carry the version, so old history
# cannot block a new build by accident.
$gateHits = @(Get-MpThreatDetection | Where-Object {
    $r = $_.Resources -join " "
    $gateFiles | Where-Object { $r -like "*$(Split-Path $_ -Leaf)*" }
})
if ($gateHits.Count -gt 0) {
    $names = $gateHits | ForEach-Object { try { (Get-MpThreat -ThreatID $_.ThreatID).ThreatName } catch { "threat $($_.ThreatID)" } }
    throw "DEFENDER FLAGGED the release build: $($names -join ', '). Not publishing. Report the exact name to the maintainer; do not add exclusions."
}
Write-Host "Defender gate: clean ($($gateFiles.Count) file(s))" -ForegroundColor Green

# Sign-off: publishing needs the maintainer to type the exact tag. Testing on the
# exact file and the Defender gate are required first, and this check does not
# replace them. Usage: build.ps1 -Release -ConfirmTag <tag>
if ($Release -and $ConfirmTag -ne $tag) {
    throw "Not publishing $($tag): pass -ConfirmTag $($tag) once the exact file has been tried and the maintainer has signed off."
}
if ($Release) {
    foreach ($f in $gateFiles) {
        if (-not (Test-Signed $f)) { throw "Not publishing: $f is not signed by Pocket Forge Studios Ltd." }
    }
}
if ($Release) {
    Push-Location $root
    try {
        $assets = @($out, $latestPath, $sigPath)
        $setupPath = Join-Path $root "build\$setupName"
        if ($setupName -and (Test-Path $setupPath)) { $assets += $setupPath }
        gh release create $tag @assets --title "AddonForge $tag" --notes "$whatsNew"
        if ($LASTEXITCODE -ne 0) { throw "gh release create failed" }
        Write-Host "published GitHub release $tag" -ForegroundColor Green
        # Refresh the website from main (a tag-triggered run cannot deploy to Pages).
        gh workflow run site.yml --ref main
        if ($LASTEXITCODE -ne 0) { Write-Host "could not start the Website workflow; run it from the Actions tab" -ForegroundColor Yellow }
        # winget listing for the same signed installer. Never blocks a release.
        if (-not $NoWinget -and $setupName -and (Test-Path $setupPath)) {
            node (Join-Path $root "scripts\winget-pr.mjs") $version $tag $setupPath
            if ($LASTEXITCODE -ne 0) { Write-Host "winget PR step failed; rerun: node scripts\winget-pr.mjs $version $tag `"$setupPath`"" -ForegroundColor Yellow }
            else { Write-Host "commit the new packaging\winget folder" -ForegroundColor Cyan }
        }
    } finally { Pop-Location }
}
