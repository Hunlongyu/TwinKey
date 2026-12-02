#requires -Version 7.3
param(
    [Parameter(Mandatory)][string]$Keystore,
    [string]$KeyAlias = 'twinkey',
    [string]$Nsh = 'nsh',
    [ValidateSet('arm64-v8a','x86_64')][string[]]$Abi = @('arm64-v8a','x86_64')
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if (!$env:NSH_KEYSTORE_PASSWORD) { throw 'Set NSH_KEYSTORE_PASSWORD before packaging.' }
$key = (Resolve-Path -LiteralPath $Keystore).Path
$nshBin = Split-Path (Get-Command $Nsh -CommandType Application).Source
$componentInfo = Join-Path $nshBin '../components/android.json'
if (Test-Path -LiteralPath $componentInfo) {
    $runtimeVersion = (Get-Content -Raw -LiteralPath $componentInfo | ConvertFrom-Json).version
    $platformId = cargo pkgid --locked --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml') nsh-platform-android
    $requiredVersion = ($platformId -split '[#@]')[-1]
    if ($runtimeVersion -ne $requiredVersion) {
        throw "TwinKey requires the NSH $requiredVersion Android runtime. Found $runtimeVersion beside $Nsh."
    }
}
$dex = (Resolve-Path (Join-Path $nshBin '../runtime/android/release/classes.dex')).Path
$sdk = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { $env:ANDROID_SDK_ROOT }
$bt = (Get-ChildItem (Join-Path $sdk 'build-tools') -Directory | Where-Object { $_.Name -as [version] } | Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1).FullName
$ndk = if ($env:ANDROID_NDK_HOME) { $env:ANDROID_NDK_HOME } else {
    (Get-ChildItem (Join-Path $sdk 'ndk') -Directory | Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1).FullName
}
$bin = Join-Path $ndk 'toolchains/llvm/prebuilt/windows-x86_64/bin'
Push-Location $PSScriptRoot
try {
    $meta = Get-Content -Raw nsh.json | ConvertFrom-Json
    $jar = Join-Path $sdk "platforms/android-$($meta.android.targetSdk)/android.jar"
    foreach ($dir in @('build/classes','build/dex','build/res/mipmap-nodpi','.nsh/out')) {
        [void](New-Item -Force -ItemType Directory $dir)
    }
    Copy-Item ../assets/twinkey.png build/res/mipmap-nodpi/ic_launcher.png
    Copy-Item ../assets/twinkey.png build/twinkey.png
    javac --release 11 -encoding UTF-8 -classpath $jar -d build/classes java/VaultPlatform.java
    jar cf build/twinkey-platform.jar -C build/classes .
    java -cp "$bt/lib/d8.jar" com.android.tools.r8.D8 --release --min-api 26 --lib $jar --output build/dex build/twinkey-platform.jar
    & "$bt/aapt2.exe" compile --dir build/res -o build/resources.zip
    & "$bt/aapt2.exe" link -I $jar --manifest AndroidManifest.xml --min-sdk-version 26 --target-sdk-version $meta.android.targetSdk --version-code $meta.build --version-name $meta.version -o build/base.apk build/resources.zip
    & ../.github/scripts/third-party-notices.ps1 -Android -OutputPath .nsh/out/THIRD-PARTY-NOTICES.txt

    foreach ($architecture in $Abi) {
        $triple = if ($architecture -eq 'arm64-v8a') { 'aarch64-linux-android' } else { 'x86_64-linux-android' }
        $suffix = $triple.Replace('-','_')
        $clang = Join-Path $bin "${triple}26-clang.cmd"
        foreach ($entry in @{ "CC_$suffix"=$clang; "AR_$suffix"=(Join-Path $bin llvm-ar.exe); "CARGO_TARGET_$($suffix.ToUpperInvariant())_LINKER"=$clang }.GetEnumerator()) {
            [Environment]::SetEnvironmentVariable($entry.Key,$entry.Value,'Process')
        }
        cargo build --locked --release --target $triple
        $unsigned = "build/$architecture-unsigned.apk"
        $aligned = "build/$architecture-aligned.apk"
        $apk = ".nsh/out/TwinKey-android-$($meta.version)-$architecture.apk"
        Copy-Item build/base.apk $unsigned
        $zip = [IO.Compression.ZipFile]::Open((Resolve-Path $unsigned), 'Update')
        try {
            $files = [ordered]@{
                'classes.dex' = $dex
                'classes2.dex' = 'build/dex/classes.dex'
                "lib/$architecture/libnsh.so" = "target/$triple/release/libtwinkey_android.so"
                'assets/THIRD-PARTY-NOTICES.txt' = '.nsh/out/THIRD-PARTY-NOTICES.txt'
            }
            foreach ($name in $files.Keys) {
                [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,(Resolve-Path $files[$name]).Path,$name,'Optimal')
            }
        } finally { $zip.Dispose() }
        & "$bt/zipalign.exe" -f -P 16 4 $unsigned $aligned
        java -jar "$bt/lib/apksigner.jar" sign --ks $key --ks-key-alias $KeyAlias --ks-pass env:NSH_KEYSTORE_PASSWORD --key-pass env:NSH_KEYSTORE_PASSWORD --out $apk $aligned
        java -jar "$bt/lib/apksigner.jar" verify $apk
        & "$bt/zipalign.exe" -c -P 16 4 $apk
        Write-Host "$apk ($((Get-Item $apk).Length) bytes)"
    }
} finally { Pop-Location }
