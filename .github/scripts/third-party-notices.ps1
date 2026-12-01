[CmdletBinding()]
param([Parameter(Mandatory)][string]$OutputPath)

$ErrorActionPreference = 'Stop'
$manifest = Join-Path $PSScriptRoot '../../Cargo.toml'
$target = 'x86_64-pc-windows-msvc'
$metadataJson = & cargo metadata --manifest-path $manifest --locked --format-version 1 --filter-platform $target
if ($LASTEXITCODE -ne 0) { throw 'Could not resolve locked Windows dependencies.' }
$metadata = ($metadataJson -join "`n") | ConvertFrom-Json -Depth 100
$packages = @($metadata.packages | Where-Object { $_.id -ne $metadata.resolve.root } |
    Sort-Object -Property name, version -CaseSensitive -Culture en-US)

# Some crate archives omit the workspace-level license. Only fetch known upstreams,
# using the exact source revision recorded by Cargo in the published crate.
$workspaceLicenses = @{
    'https://github.com/DoumanAsh/clipboard-win' = 'LICENSE'
    'https://github.com/longbridge/nsh'          = 'LICENSE-APACHE'
    'https://github.com/longbridge/rust-i18n'    = 'LICENSE'
    'https://github.com/DioxusLabs/taffy'        = 'LICENSE'
    'https://github.com/nicoburns/wuff'          = 'LICENSE'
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

$output = [Text.StringBuilder]::new("Third-party notices for TwinKey (Windows x64)`n")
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
