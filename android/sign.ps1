#requires -Version 7.3
param(
    [Parameter(Mandatory)][string]$Keystore,
    [Parameter(Mandatory)][string]$BuildTools,
    [string]$KeyAlias = 'twinkey',
    [ValidateSet('arm64-v8a','x86_64')][string[]]$Abi = @('arm64-v8a','x86_64'),
    [string]$ExpectedCertificate
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if (!$env:NSH_KEYSTORE_PASSWORD) { throw 'Set NSH_KEYSTORE_PASSWORD before signing.' }
$key = (Resolve-Path -LiteralPath $Keystore).Path
$version = (Get-Content -Raw (Join-Path $PSScriptRoot 'nsh.json') | ConvertFrom-Json).version
foreach ($architecture in $Abi) {
    $aligned = Join-Path $PSScriptRoot "build/$architecture-aligned.apk"
    $apk = Join-Path $PSScriptRoot ".nsh/out/TwinKey-android-$version-$architecture.apk"
    java -jar "$BuildTools/lib/apksigner.jar" sign --ks $key --ks-key-alias $KeyAlias --ks-pass env:NSH_KEYSTORE_PASSWORD --key-pass env:NSH_KEYSTORE_PASSWORD --out $apk $aligned
    $certificate = java -jar "$BuildTools/lib/apksigner.jar" verify --print-certs $apk
    if ($ExpectedCertificate -and !($certificate -match ('certificate SHA-256 digest: ' + [regex]::Escape($ExpectedCertificate) + '$'))) {
        throw 'Unexpected Android signing certificate'
    }
    & "$BuildTools/zipalign.exe" -c -P 16 4 $apk
    Write-Host "$apk ($((Get-Item $apk).Length) bytes)"
}
