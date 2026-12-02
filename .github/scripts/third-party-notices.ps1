[CmdletBinding()]
param([Parameter(Mandatory)][string]$OutputPath, [switch]$Android, [string]$Target = 'x86_64-pc-windows-msvc')

$ErrorActionPreference = 'Stop'
$manifest = Join-Path $PSScriptRoot '../../Cargo.toml'
$label = $Target
if ($Android) {
    $manifest = Join-Path $PSScriptRoot '../../android/Cargo.toml'
    $target = 'aarch64-linux-android'
    $label = 'Android'
}
$metadataJson = & cargo metadata --manifest-path $manifest --locked --format-version 1 --filter-platform $target
if ($LASTEXITCODE -ne 0) { throw "Could not resolve locked dependencies for $target." }
$metadata = ($metadataJson -join "`n") | ConvertFrom-Json -Depth 100 -AsHashtable
$packages = @($metadata.packages | Where-Object { $null -ne $_.source } |
    Sort-Object -Property name, version -CaseSensitive -Culture en-US)
$included = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
$platforms = if ($Android) { @('aarch64-linux-android', 'x86_64-linux-android') } else { @($Target) }
$rootPackage = if ($Android) { 'twinkey-android' } else { 'twinkey' }
foreach ($abi in $platforms) {
    $tree = & cargo tree --manifest-path $manifest --locked --target $abi -p $rootPackage --edges normal,build --prefix none --format '{p}'
    if ($LASTEXITCODE -ne 0) { throw "Could not read the $abi dependency tree." }
    foreach ($line in $tree) {
        if ($line -match '^(\S+) v(\S+)') { [void]$included.Add("$($Matches[1]) $($Matches[2])") }
    }
}
$packages = @($packages | Where-Object { $included.Contains("$($_.name) $($_.version)") })

# Some crate archives omit the workspace-level license. Only fetch known upstreams,
# using the exact source revision recorded by Cargo in the published crate.
$workspaceLicenses = @{
    'https://github.com/madsmtm/objc2' = 'LICENSE.md'
    'https://github.com/DoumanAsh/clipboard-win' = 'LICENSE'
    'https://github.com/longbridge/nsh'          = 'LICENSE-APACHE'
    'https://github.com/longbridge/rust-i18n'    = 'LICENSE'
    'https://github.com/DioxusLabs/taffy'        = 'LICENSE'
    'https://github.com/nicoburns/wuff'          = 'LICENSE'
    'https://github.com/zakarumych/gpu-descriptor' = 'license/APACHE'
    'https://github.com/jni-rs/jni-rs' = 'LICENSE-APACHE'
    'https://github.com/jni-rs/jni-sys' = 'LICENSE-APACHE'
    'https://github.com/rust-windowing/android-ndk-rs' = 'LICENSE-APACHE'
    'https://github.com/rust-mobile/ndk' = 'LICENSE-APACHE'
    'https://github.com/aclysma/profiling' = 'LICENSE-APACHE'
    'https://github.com/erweixin/RaTeX' = 'LICENSE'
    'https://github.com/rustls/rustls-platform-verifier' = 'LICENSE-APACHE'
    'https://github.com/gfx-rs/rspirv' = 'LICENSE'
}
$downloaded = @{}
function Read-PinnedNotice([string]$Url) {
    if (!$downloaded.ContainsKey($Url)) {
        $response = Invoke-WebRequest -Uri $Url -MaximumRetryCount 2 -TimeoutSec 30
        if ($response.Content -is [byte[]]) {
            $downloaded[$Url] = [Text.Encoding]::UTF8.GetString($response.Content)
        } else {
            $downloaded[$Url] = [string]$response.Content
        }
        if ([string]::IsNullOrWhiteSpace($downloaded[$Url])) { throw "Empty notice at $Url." }
    }
    return $downloaded[$Url]
}

$output = [Text.StringBuilder]::new("Third-party notices for TwinKey ($label)`n")
[void]$output.Append("Generated from the dependencies resolved by Cargo.lock for $target.`n")
$scan = [IO.EnumerationOptions]::new()
$scan.RecurseSubdirectories = $true
$scan.AttributesToSkip = [IO.FileAttributes]::ReparsePoint
$scan.IgnoreInaccessible = $false

foreach ($package in $packages) {
    $dir = [IO.Path]::GetDirectoryName($package.manifest_path)
    $files = [Collections.Generic.SortedSet[string]]::new([StringComparer]::Ordinal)
    foreach ($file in [IO.Directory]::EnumerateFiles($dir, '*', $scan)) {
        $relative = [IO.Path]::GetRelativePath($dir, $file).Replace('\', '/')
        $name = [IO.Path]::GetFileName($file)
        if ($name -match '^(licen[cs]e|copying|notice|copyright|unlicense)(?:$|[-_.])' -or
            $relative -match '(^|/)licenses/') {
            [void]$files.Add($relative)
        }
    }
    if ($package.license_file) {
        $file = [IO.Path]::GetFullPath($package.license_file, $dir)
        $relative = [IO.Path]::GetRelativePath($dir, $file).Replace('\', '/')
        if ([IO.Path]::IsPathRooted($relative) -or $relative.StartsWith('../')) {
            throw "License file for $($package.name) is outside its crate."
        }
        [void]$files.Add($relative)
    }

    [void]$output.Append("`n==== $($package.name) $($package.version) ====`n$($package.license)`n")
    [void]$output.Append("https://crates.io/crates/$($package.name)/$($package.version)`n")
    $hasLicense = $false
    foreach ($relative in $files) {
        $content = [IO.File]::ReadAllText((Join-Path $dir $relative)).ReplaceLineEndings("`n")
        [void]$output.Append("`n[$relative]`n$content`n")
        if ($relative -match '(^|/)(licen[cs]es?|copying|unlicense)($|[-_./])' -or $package.license_file) {
            $hasLicense = $true
        }
    }
    if ($hasLicense) { continue }

    $repo = $package.repository -replace '\.git$', ''
    if ($repo -and $workspaceLicenses.ContainsKey($repo)) {
        $vcs = Get-Content -Raw -LiteralPath (Join-Path $dir '.cargo_vcs_info.json') | ConvertFrom-Json
        if ($vcs.git.sha1 -cnotmatch '^[0-9a-f]{40}$') { throw "Missing source revision for $($package.name)." }
        $slug = $repo.Substring('https://github.com/'.Length)
        $url = "https://raw.githubusercontent.com/$slug/$($vcs.git.sha1)/$($workspaceLicenses[$repo])"
        if ($repo -ceq 'https://github.com/madsmtm/objc2') {
            # Older crates refer to MIT from the workspace notice; also ship the upstream MIT text.
            $mit = Read-PinnedNotice 'https://raw.githubusercontent.com/madsmtm/objc2/b98d2a3e0f7b7adf83cf12c16e834752f16b0b51/LICENSE-MIT.txt'
            [void]$output.Append("`n[LICENSE-MIT.txt]`n$mit`n")
        }
        if ($package.name -ceq 'ratex-font') {
            foreach ($file in @('KaTeX-fonts-NOTICE.txt', 'SIL-OFL-1.1.txt')) {
                $extra = Read-PinnedNotice "https://raw.githubusercontent.com/$slug/$($vcs.git.sha1)/licenses/$file"
                [void]$output.Append("`n[$file]`n$extra`n")
            }
        }
    } elseif ($package.name -ceq 'cesu8' -and $package.version -ceq '1.1.0') {
        $notice = Read-PinnedNotice 'https://raw.githubusercontent.com/emk/cesu8-rs/f18962a9de5189f21600b7ff2898845157df4447/COPYRIGHT-RUST.txt'
        [void]$output.Append("`n$notice`n")
        $url = 'https://raw.githubusercontent.com/spdx/license-list-data/8a04f0303d95c4f932210b118588c662665bd383/text/Apache-2.0.txt'
    } elseif ($package.name -ceq 'hexf-parse' -and $package.license -ceq 'CC0-1.0') {
        $url = 'https://raw.githubusercontent.com/spdx/license-list-data/8a04f0303d95c4f932210b118588c662665bd383/text/CC0-1.0.txt'
    } elseif ($package.name -ceq 'mac' -and $package.version -ceq '0.1.1') {
        # The upstream README names the author and offers MIT/Apache-2.0, with no license file.
        [void]$output.Append("Author: Jonathan Reem`nhttps://github.com/reem/rust-mac/tree/66afc663b68a65633ea165c742b5a9c6734581c2`n")
        $url = 'https://raw.githubusercontent.com/spdx/license-list-data/8a04f0303d95c4f932210b118588c662665bd383/text/Apache-2.0.txt'
    } else {
        throw "License text missing for $($package.name) $($package.version). Review its upstream notice before release."
    }
    $content = (Read-PinnedNotice $url).ReplaceLineEndings("`n")
    [void]$output.Append("`n[$url]`n$content`n")
}

$destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputPath)
[IO.File]::WriteAllText($destination, $output.ToString(), [Text.UTF8Encoding]::new($false))
Write-Host "Wrote notices for $($packages.Count) packages."
