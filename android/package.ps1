param(
    [Parameter(Mandatory)][string]$Keystore,
    [string]$KeyAlias = 'twinkey',
    [string]$Nsh = 'nsh'
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if (!$env:NSH_KEYSTORE_PASSWORD) { throw 'Set NSH_KEYSTORE_PASSWORD before packaging.' }
$keystorePath = (Resolve-Path -LiteralPath $Keystore).Path
$nshPath = (Get-Command $Nsh -CommandType Application).Source
$sdk = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { $env:ANDROID_SDK_ROOT }
$androidJar = Join-Path $sdk 'platforms/android-35/android.jar'
Push-Location $PSScriptRoot
try {
    $classes = New-Item -ItemType Directory -Force build/classes
    javac --release 11 -encoding UTF-8 -classpath $androidJar -d $classes.FullName java/VaultPlatform.java
    jar cf build/twinkey-platform.jar -C $classes.FullName .
    Copy-Item ../assets/twinkey.png build/twinkey.png
    & $nshPath package . --target android --abi arm64-v8a,x86_64 --keystore $keystorePath --key-alias $KeyAlias
} finally { Pop-Location }
