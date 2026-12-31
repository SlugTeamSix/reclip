#requires -Version 5.1
<#
.SYNOPSIS
Prepare, check, build, sign and package a Windows release, then upload it as a draft.
.DESCRIPTION
Needs Inno Setup 6 and the update key from New-UpdateKey.ps1. Set
RECLIP_UPDATE_KEY if the key is not in .reclip in your user folder.

The first command raises the version if the current one is already released,
commits that change and writes the release files to dist\v<version>. Test them
on a real game and edit NOTES.md there if you like. The second pushes main and
uploads those exact files as a GitHub draft. Only you can publish the draft.
.PARAMETER Version
Use this version instead of the next one, such as 0.1.0 for a stable release.
.PARAMETER Sample
Attach this MP4 instead of the sample from the previous release.
.PARAMETER Draft
Push main and upload the existing package as a draft. Needs the GitHub CLI.
.PARAMETER Notes
Use this Markdown file instead of NOTES.md from the package folder.
.EXAMPLE
.\tools\Release.ps1
.EXAMPLE
.\tools\Release.ps1 -Draft
#>
[CmdletBinding(DefaultParameterSetName = 'Build')]
param(
    [Parameter(ParameterSetName = 'Build')][ValidatePattern('^\d+\.\d+\.\d+(-preview\.\d+)?$')][string]$Version,
    [Parameter(ParameterSetName = 'Build')][string]$Sample,
    [Parameter(ParameterSetName = 'Draft', Mandatory = $true)][switch]$Draft,
    [Parameter(ParameterSetName = 'Draft')][string]$Notes
)

$ErrorActionPreference = 'Stop'
$repository = 'ihyajb/reclip'
$target = 'x86_64-pc-windows-msvc'
$programs = @('reclip.exe', 'reclip-gallery.exe')
# Installed copies download these two by name.
$setupName = 'Reclip-Setup.exe'
$updateName = 'reclip-update.txt'
$root = Split-Path -Parent $PSScriptRoot
$utf8 = New-Object System.Text.UTF8Encoding($false)

function Invoke-Native {
    param([string]$Program, [string[]]$Arguments)
    $output = & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program $($Arguments -join ' ') failed with exit code $LASTEXITCODE." }
    return $output
}

function Get-Sha256 {
    param([string]$Path)
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

# A tag that names another commit means this version was already released.
function Test-Released {
    param([string]$Tag, [string]$Commit)
    $found = @()
    if (Invoke-Native git @('tag', '--list', $Tag)) {
        $found += Invoke-Native git @('rev-list', '-n', '1', $Tag)
    }
    $remote = @(Invoke-Native git @('ls-remote', 'origin', "refs/tags/$Tag", "refs/tags/$Tag^{}"))
    # The peeled ^{} line of an annotated tag comes last and names the commit.
    if ($remote) { $found += ($remote[-1] -split '\s+')[0] }
    return [bool]($found | Where-Object { $_ -ne $Commit })
}

function Get-Label {
    param([string]$Version)
    if ($Version -match '-preview\.(\d+)$') { return "Preview $($Matches[1])" }
    return $Version
}

# 0.1.0-preview.9 becomes 0.1.0-preview.10 and 0.1.0 becomes 0.1.1.
function Get-NextVersion {
    param([string]$Version)
    if ($Version -notmatch '^(.*\.)(\d+)$') { throw "Cannot raise $Version. Use -Version." }
    return "$($Matches[1])$([int]$Matches[2] + 1)"
}

function Get-PreviousTag {
    param([string]$Tag)
    return Invoke-Native git @('describe', '--tags', '--abbrev=0', '--match', 'v*', '--exclude', $Tag, 'HEAD')
}

# Update every file that names the current version and commit just those.
function Set-Version {
    param([string]$Old, [string]$New)
    $quoted = [regex]::Escape($Old)
    $label = Get-Label $New
    $heading = if ($label -like 'Preview *') { "   /   Local $($label.ToLowerInvariant())" } else { '' }
    $edits = [ordered]@{
        'Cargo.toml'               = @(, @("(?m)^version = `"$quoted`"", "version = `"$New`""))
        'Cargo.lock'               = @(, @("(?m)^(name = `"reclip-\w+`"\r?\nversion = `")$quoted`"", "`${1}$New`""))
        'packaging\START-HERE.txt' = @(, @("$quoted(   /   Local preview \d+)?", "$New$heading"))
        'README.md'                = @(@("v$quoted(?=[/)])", "v$New"),
            @('Download (Preview \d+|\d[\w.-]*) for Windows', "Download $label for Windows"))
    }
    # Check every pattern before writing anything.
    $results = [ordered]@{}
    foreach ($file in $edits.Keys) {
        $text = [System.IO.File]::ReadAllText((Join-Path $root $file))
        foreach ($edit in $edits[$file]) {
            if ($text -notmatch $edit[0]) { throw "Cannot find where $file names $Old." }
            $text = $text -replace $edit[0], $edit[1]
        }
        $results[$file] = $text
    }
    foreach ($file in $results.Keys) { [System.IO.File]::WriteAllText((Join-Path $root $file), $results[$file], $utf8) }
    [void](Invoke-Native git (@('commit', '--quiet', '-m', "Prepare $label", '--') + @($edits.Keys)))
}

# Reuse the previous release's sample, checked against its published hash.
function Get-Sample {
    param([string]$Previous)
    $path = Join-Path $root 'dist\reclip-sample.mp4'
    if (Test-Path -LiteralPath $path) { return $path }
    Write-Host "Downloading the sample from $Previous"
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $ProgressPreference = 'SilentlyContinue'
    $url = "https://github.com/$repository/releases/download/$Previous"
    $partial = "$path.$PID.part"
    $sums = "$path.$PID.sums"
    [void](New-Item -ItemType Directory -Force -Path (Split-Path -Parent $path))
    try {
        Invoke-WebRequest -UseBasicParsing -Uri "$url/SHA256SUMS.txt" -OutFile $sums
        Invoke-WebRequest -UseBasicParsing -Uri "$url/reclip-sample.mp4" -OutFile $partial
        if (-not (Select-String -LiteralPath $sums -SimpleMatch "$(Get-Sha256 $partial)  reclip-sample.mp4" -Quiet)) {
            throw 'The downloaded sample does not match its published checksum.'
        }
        Move-Item -LiteralPath $partial -Destination $path
    }
    finally {
        Remove-Item -LiteralPath $partial, $sums -Force -ErrorAction SilentlyContinue
    }
    return $path
}

# A starting point for the release notes, from the commits since the last tag.
function Get-Notes {
    param([string]$Version, [string]$Previous)
    $encoding = [Console]::OutputEncoding
    try {
        [Console]::OutputEncoding = $utf8
        $subjects = @(Invoke-Native git @('log', '--reverse', '--no-merges', '--format=%s', "$Previous..HEAD"))
    }
    finally { [Console]::OutputEncoding = $encoding }
    $changes = $subjects | ForEach-Object { ($_ -replace '\s*\[skip ci\]', '').Trim() } |
        Where-Object { $_ -notmatch '^Prepare (Preview )?\d' } | ForEach-Object { "- $_" }
    $url = "https://github.com/$repository"
    return (@(
            "[**Download Reclip $(Get-Label $Version) for Windows x64**]($url/releases/download/v$Version/$setupName)", '',
            "Run **$setupName**. It needs no administrator rights and keeps your settings and clips. It has no Windows code signature, so Windows may warn you first. Installed copies can update from inside Reclip.", '',
            "To run it without installing, use the [portable ZIP]($url/releases/download/v$Version/reclip-windows-x64.zip). Quit Reclip from the tray and extract the whole ZIP. Keep both programs together.", '',
            '## What changed', '') + $changes + @('', "[All changes]($url/compare/$Previous...v$Version)", '')) -join "`n"
}

# Every crate linked into the Windows programs needs an entry in the notices.
function Assert-Notices {
    param([string]$Path)
    $text = [System.IO.File]::ReadAllText($Path)
    $listed = New-Object 'System.Collections.Generic.HashSet[string]'
    foreach ($match in [regex]::Matches($text, '(?m)^(\S+ \d+\.\d+\.\d+\S*) {2,}\S')) {
        [void]$listed.Add($match.Groups[1].Value)
    }
    $tree = Invoke-Native cargo @('tree', '--locked', '--target', $target, '-e', 'normal', '--prefix', 'none',
        '-p', 'reclip-recorder', '-p', 'reclip-gallery', '-f', '{p}')
    $missing = @($tree | ForEach-Object {
            if ($_ -match '^(\S+) v(\d\S*)' -and $Matches[1] -notlike 'reclip-*') { "$($Matches[1]) $($Matches[2])" }
        } | Sort-Object -Unique | Where-Object { -not $listed.Contains($_) })
    if ($missing) { throw "Add these crates to packaging\THIRD-PARTY-NOTICES.txt: $($missing -join ', ')" }
    $font = [System.IO.File]::ReadAllText((Join-Path $root 'assets\fonts\OFL.txt'))
    if (-not ($text -replace '\s+', ' ').Contains(($font -replace '\s+', ' ').Trim())) {
        throw 'packaging\THIRD-PARTY-NOTICES.txt is missing assets\fonts\OFL.txt.'
    }
}

# The checks and the release build use separate target folders, so they can
# run at the same time. Each compiler gets a third of the processor threads.
function Invoke-Checks {
    param([string]$Config, [string]$Logs)
    $jobs = [Math]::Max(1, [Math]::Floor([Environment]::ProcessorCount / 3))
    $steps = [ordered]@{
        format  = 'fmt --all -- --check'
        lint    = "clippy --locked --workspace --all-targets --target-dir target\release-lint -j $jobs -- -D warnings"
        test    = "test --locked --workspace -j $jobs"
        release = "build --locked --release --workspace --target-dir target\release-package -j $jobs --config `"$Config`""
    }
    [void](New-Item -ItemType Directory -Force -Path $Logs)
    $timer = [System.Diagnostics.Stopwatch]::StartNew()
    $running = @{}
    $failed = @()
    try {
        foreach ($name in $steps.Keys) {
            $process = Start-Process -FilePath cargo -ArgumentList $steps[$name] -WorkingDirectory $root `
                -NoNewWindow -PassThru -RedirectStandardOutput (Join-Path $Logs "$name.out.log") `
                -RedirectStandardError (Join-Path $Logs "$name.log")
            # Windows PowerShell loses the exit code unless the handle is read early.
            [void]$process.Handle
            $running[$name] = $process
        }
        while ($running.Count) {
            Start-Sleep -Milliseconds 300
            foreach ($name in @($running.Keys)) {
                $process = $running[$name]
                if (-not $process.HasExited) { continue }
                $process.WaitForExit()
                $running.Remove($name)
                $passed = $process.ExitCode -eq 0
                $result = if ($passed) { 'passed' } else { 'FAILED' }
                Write-Host ("  {0,-8} {1} after {2:n0} s" -f $name, $result, $timer.Elapsed.TotalSeconds)
                if (-not $passed) { $failed += $name }
            }
        }
    }
    finally {
        foreach ($process in $running.Values) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
    }
    foreach ($name in $failed) {
        Write-Host "--- $name"
        Get-Content -LiteralPath (Join-Path $Logs "$name.out.log"), (Join-Path $Logs "$name.log") -Tail 40 | Out-Host
    }
    if ($failed) { throw "Failed: $($failed -join ', '). Full logs are in $Logs." }
}

function Assert-Program {
    param([string]$Path, [string]$Version)
    $name = Split-Path -Leaf $Path
    $reported = (& $Path --version | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or -not $reported.EndsWith(" $Version")) { throw "$name reported '$reported', expected $Version." }
    $resource = "$((Get-Item -LiteralPath $Path).VersionInfo.ProductVersion)".Trim()
    if ($resource -ne $Version) { throw "$name has product version '$resource', expected $Version." }
    $bytes = [System.Text.Encoding]::GetEncoding(28591).GetString([System.IO.File]::ReadAllBytes($Path))
    foreach ($text in @('.pdb', 'VCRUNTIME140', 'MSVCP140', $env:USERPROFILE, $root)) {
        if ($bytes.IndexOf($text, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "$name contains '$text'." }
    }
}

function Get-InnoSetup {
    $command = Get-Command iscc -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    foreach ($base in @("$env:LOCALAPPDATA\Programs", ${env:ProgramFiles(x86)}, $env:ProgramFiles)) {
        $path = Join-Path $base 'Inno Setup 6\ISCC.exe'
        if (Test-Path -LiteralPath $path) { return $path }
    }
    throw 'Install Inno Setup 6 with "winget install JRSoftware.InnoSetup".'
}

# The private key has to match the public one that is built into Reclip.
function Get-UpdateKey {
    $path = if ($env:RECLIP_UPDATE_KEY) { $env:RECLIP_UPDATE_KEY } else { Join-Path $env:USERPROFILE '.reclip\update-key.pem' }
    if (-not (Test-Path -LiteralPath $path)) { throw "The update key is not at $path. Restore your backup. Installed copies accept no other key." }
    $text = (Get-Content -LiteralPath $path | Where-Object { $_ -notmatch '^-' }) -join ''
    $key = [System.Security.Cryptography.CngKey]::Import([Convert]::FromBase64String($text), [System.Security.Cryptography.CngKeyBlobFormat]::Pkcs8PrivateBlob)
    $blob = $key.Export([System.Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
    $public = -join ($blob[8..71] | ForEach-Object { $_.ToString('x2') })
    if ($public -ne [System.IO.File]::ReadAllText((Join-Path $root 'packaging\update-key.txt')).Trim()) {
        throw "$path does not match packaging\update-key.txt."
    }
    return $key
}

# Describe the setup program for installed copies, which check this signature
# before they run anything.
function New-UpdateFile {
    param([string]$Setup, [string]$Version, [string]$Output, [System.Security.Cryptography.CngKey]$Key)
    $lines = @('reclip-update 1', "version $Version", "file $(Split-Path -Leaf $Setup)",
        "size $((Get-Item -LiteralPath $Setup).Length)", "sha256 $(Get-Sha256 $Setup)")
    $text = ($lines -join "`n") + "`n"
    $signer = New-Object System.Security.Cryptography.ECDsaCng $Key
    try {
        $signer.HashAlgorithm = [System.Security.Cryptography.CngAlgorithm]::Sha256
        $signature = $signer.SignData($utf8.GetBytes($text))
    }
    finally { $signer.Dispose() }
    $hex = -join ($signature | ForEach-Object { $_.ToString('x2') })
    [System.IO.File]::WriteAllText($Output, "${text}signature $hex`n", $utf8)
}

function New-Setup {
    param([string]$Version, [string]$Stage, [string]$Output)
    if ($Version -notmatch '^(\d+\.\d+\.\d+)(?:-preview\.(\d+))?$') { throw "Cannot number $Version." }
    $numeric = "$($Matches[1]).$([int]$Matches[2])"
    [void](Invoke-Native (Get-InnoSetup) @('/Q', "/DVersion=$Version", "/DNumeric=$numeric", "/DStage=$Stage", "/DOutput=$Output",
            "/DIcon=$(Join-Path $root 'assets\windows\reclip.ico')", (Join-Path $root 'packaging\setup.iss')))
    $setup = Join-Path $Output $setupName
    $resource = "$((Get-Item -LiteralPath $setup).VersionInfo.ProductVersion)".Trim()
    if ($resource -ne $Version) { throw "$setupName has product version '$resource', expected $Version." }
    return $setup
}

function New-Package {
    param([string]$Version, [string]$Commit, [string]$Output, [string]$Sample, [string]$Previous)
    $dist = Split-Path -Parent $Output
    # Find both before the long build.
    [void](Get-InnoSetup)
    $key = Get-UpdateKey
    # Private to this run, so it cannot collide with or remove anything else.
    $work = Join-Path $dist ".work-$PID"
    [void](New-Item -ItemType Directory -Path $work)
    try {
        # Hide local folders in panic messages. Cargo adds these flags to the
        # ones in .cargo\config.toml. JSON strings are also valid in TOML.
        $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
        $flags = @("--remap-path-prefix=$root=reclip", "--remap-path-prefix=$cargoHome=cargo") |
            ForEach-Object { ConvertTo-Json -Compress $_ }
        $config = Join-Path $work 'paths.toml'
        [System.IO.File]::WriteAllText($config, "[target.$target]`nrustflags = [$($flags -join ', ')]`n", $utf8)

        Write-Host 'Checking and building'
        Invoke-Checks -Config $config -Logs (Join-Path $dist 'logs')

        Write-Host 'Packaging'
        $stage = Join-Path $work 'stage'
        $release = Join-Path $work 'release'
        [void](New-Item -ItemType Directory -Path $stage, $release)
        foreach ($name in $programs) {
            Copy-Item -LiteralPath (Join-Path $root "target\release-package\release\$name") -Destination $stage
        }
        $documents = [ordered]@{
            'START-HERE.txt'          = 'packaging\START-HERE.txt'
            'LICENSE.txt'             = 'LICENSE'
            'THIRD-PARTY-NOTICES.txt' = 'packaging\THIRD-PARTY-NOTICES.txt'
        }
        foreach ($name in $documents.Keys) {
            $text = [System.IO.File]::ReadAllText((Join-Path $root $documents[$name])) -replace "`r?`n", "`r`n"
            [System.IO.File]::WriteAllText((Join-Path $stage $name), $text, $utf8)
        }
        $zip = Join-Path $release 'reclip-windows-x64.zip'
        $contents = @($programs) + @($documents.Keys) | ForEach-Object { Join-Path $stage $_ }
        Compress-Archive -LiteralPath $contents -DestinationPath $zip
        $setup = New-Setup -Version $Version -Stage $stage -Output $release
        $update = Join-Path $release $updateName
        New-UpdateFile -Setup $setup -Version $Version -Output $update -Key $key
        $assets = @($setup, $zip, $update)

        $copy = Join-Path $release 'reclip-sample.mp4'
        Copy-Item -LiteralPath $Sample -Destination $copy
        $assets += $copy
        $label = (Get-Label $Version).ToLowerInvariant() -replace ' ', '-'
        $source = Join-Path $release "reclip-$label-source.zip"
        [void](Invoke-Native git @('-c', 'core.autocrlf=false', 'archive', '--format=zip',
                "--prefix=reclip-$label/", "--output=$source", $Commit))
        $assets += $source

        # Test the files people will actually download.
        $extracted = Join-Path $work 'extracted'
        Expand-Archive -LiteralPath $zip -DestinationPath $extracted
        foreach ($file in $contents) {
            $name = Split-Path -Leaf $file
            if ((Get-Sha256 $file) -ne (Get-Sha256 (Join-Path $extracted $name))) { throw "$name changed in the ZIP." }
        }
        foreach ($name in $programs) { Assert-Program -Path (Join-Path $extracted $name) -Version $Version }

        # Ask the new recorder itself whether installed copies would accept it.
        $answer = (& (Join-Path $extracted 'reclip.exe') --check-update-file $release | Out-String).Trim()
        if ($answer -ne 'accepted') { throw "The signed update was $answer" }

        # A long build leaves time to edit. The source must still match.
        if ((Invoke-Native git @('rev-parse', 'HEAD')) -ne $Commit -or (Invoke-Native git @('status', '--porcelain'))) {
            throw 'The source changed during the build. Commit it and run this again.'
        }
        $sums = $assets | ForEach-Object { "$(Get-Sha256 $_)  $(Split-Path -Leaf $_)`n" }
        [System.IO.File]::WriteAllText((Join-Path $release 'SHA256SUMS.txt'), ($sums -join ''), $utf8)
        [System.IO.File]::WriteAllText((Join-Path $release 'COMMIT.txt'), "$Commit`n", $utf8)
        [System.IO.File]::WriteAllText((Join-Path $release 'NOTES.md'), (Get-Notes -Version $Version -Previous $Previous), $utf8)
        Move-Item -LiteralPath $release -Destination $Output
    }
    finally {
        $key.Dispose()
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}

function Publish-Draft {
    param([string]$Version, [string]$Commit, [string]$Tag, [string]$Output, [string]$NotesFile)
    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
        throw 'Install the GitHub CLI with "winget install GitHub.cli", then run "gh auth login".'
    }
    if (-not (Test-Path -LiteralPath $Output)) { throw "Build the package first. $Output does not exist." }
    $built = [System.IO.File]::ReadAllText((Join-Path $Output 'COMMIT.txt')).Trim()
    if ($built -ne $Commit) { throw "The package was built from $built, but HEAD is $Commit. Build it again." }
    $sums = Join-Path $Output 'SHA256SUMS.txt'
    $assets = @(Get-Content -LiteralPath $sums | ForEach-Object {
            $hash, $name = $_ -split '  ', 2
            $path = Join-Path $Output $name
            if ((Get-Sha256 $path) -ne $hash) { throw "$name no longer matches SHA256SUMS.txt." }
            $path
        }) + $sums
    if (-not $NotesFile) { $NotesFile = Join-Path $Output 'NOTES.md' }
    if ((Invoke-Native git @('branch', '--show-current')) -ne 'main') { throw 'Switch to main first.' }

    # This also confirms the GitHub login before anything is pushed.
    $releases = Invoke-Native gh @('release', 'list', '--repo', $repository, '--limit', '100', '--json', 'tagName', '--jq', '.[].tagName')
    if ($releases -contains $Tag) { throw "GitHub already has a release or draft for $Tag." }
    # GitHub needs the commit before a release can point to it.
    [void](Invoke-Native git @('push', '--quiet', 'origin', 'main'))

    $title = "Reclip $($Version -replace '-preview\.', ' preview ') $([char]0x00B7) Windows x64"
    $arguments = @('release', 'create', $Tag) + $assets + @('--repo', $repository, '--draft', '--target', $Commit,
        '--title', $title, '--notes-file', $NotesFile)
    if ($Version.Contains('-')) { $arguments += '--prerelease' }
    Write-Host "Draft created: $(Invoke-Native gh $arguments)"
    Write-Host 'Review it on GitHub and publish it there when you are ready.'
}

# Resolve paths before changing folder, so they are relative to the caller.
if ($Sample) { $Sample = (Resolve-Path -LiteralPath $Sample).ProviderPath }
if ($Notes) { $Notes = (Resolve-Path -LiteralPath $Notes).ProviderPath }

Push-Location -LiteralPath $root
try {
    $manifest = [System.IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'))
    if ($manifest -notmatch '(?ms)^\[workspace\.package\][^\[]*?^version = "([^"]+)"') { throw 'Cargo.toml has no workspace version.' }
    $current = $Matches[1]
    if (Invoke-Native git @('status', '--porcelain')) { throw 'Commit or stash your changes first.' }
    $commit = Invoke-Native git @('rev-parse', 'HEAD')
    $released = Test-Released -Tag "v$current" -Commit $commit

    if ($Draft) {
        if ($released) { throw "$current is already released. Run this without -Draft first." }
        Publish-Draft -Version $current -Commit $commit -Tag "v$current" -Output (Join-Path $root "dist\v$current") -NotesFile $Notes
        return
    }

    if (-not ((Invoke-Native rustc @('-vV')) -contains "host: $target")) { throw "Use the $target Rust toolchain." }
    # These make builds that trust a test server and key.
    if ($env:RECLIP_TEST_SERVER -or $env:RECLIP_TEST_KEY) { throw 'Clear RECLIP_TEST_SERVER and RECLIP_TEST_KEY first.' }
    # Either variable would silently replace the flags in .cargo\config.toml.
    if ($env:RUSTFLAGS -or $env:CARGO_ENCODED_RUSTFLAGS) { throw 'Clear RUSTFLAGS and CARGO_ENCODED_RUSTFLAGS first.' }
    Assert-Notices -Path (Join-Path $root 'packaging\THIRD-PARTY-NOTICES.txt')

    $next = if ($Version) { $Version } elseif ($released) { Get-NextVersion $current } else { $current }
    $tag = "v$next"
    if ($next -ne $current) {
        if (Test-Released -Tag $tag -Commit $commit) { throw "$next is already released." }
        Set-Version -Old $current -New $next
        $commit = Invoke-Native git @('rev-parse', 'HEAD')
        Write-Host "Raised the version from $current to $next"
    }
    elseif ($released) { throw "$next is already released." }

    $output = Join-Path $root "dist\$tag"
    if (Test-Path -LiteralPath $output) {
        $built = [System.IO.File]::ReadAllText((Join-Path $output 'COMMIT.txt')).Trim()
        if ($built -eq $commit) { throw "$output is already built from this commit. Test it, then use -Draft." }
        # Keep the older build and any edited notes.
        $kept = "$tag-$($built.Substring(0, 7))-$(Get-Date -Format 'yyyyMMdd-HHmmss')"
        Rename-Item -LiteralPath $output -NewName $kept
        Write-Host "Kept the previous build in dist\$kept"
    }
    $previous = Get-PreviousTag $tag
    if (-not $Sample) { $Sample = Get-Sample $previous }

    Write-Host "Reclip $next from $($commit.Substring(0, 7))"
    New-Package -Version $next -Commit $commit -Output $output -Sample $Sample -Previous $previous
    Get-ChildItem -LiteralPath $output | Select-Object Name, Length | Format-Table -AutoSize | Out-Host
    Write-Host "Ready in $output"
    Write-Host "Next, run $setupName or extract the ZIP and test it with a real game."
    Write-Host 'Edit NOTES.md there if you like, then run .\tools\Release.ps1 -Draft'
}
finally {
    Pop-Location
}
