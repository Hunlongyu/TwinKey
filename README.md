<p align="center">
  <img src="assets/twinkey-title.png" width="72" height="72" alt="TwinKey icon">
</p>

<h1 align="center">TwinKey</h1>

<p align="center">
  A local-first two-factor authenticator for Windows, macOS, Linux, and Android.<br>
  Account secrets stay on your device. TOTP codes are generated offline.
</p>

<p align="center">
  <a href="https://github.com/Hunlongyu/TwinKey/releases/latest"><img src="https://img.shields.io/github/v/release/Hunlongyu/TwinKey?label=latest&color=2563eb" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20Android-2563eb" alt="Platforms">
  <img src="https://img.shields.io/badge/TOTP-RFC%206238-2563eb" alt="RFC 6238 TOTP">
  <a href="https://github.com/Hunlongyu/TwinKey/releases"><img src="https://img.shields.io/github/downloads/Hunlongyu/TwinKey/total?color=2563eb" alt="Downloads"></a>
</p>

<p align="center">
  <b>English</b> · <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <img src="docs/preview.png" width="860" alt="TwinKey on Windows: account list with live codes and the vault settings page">
</p>

<p align="center">
  <a href="https://github.com/Hunlongyu/TwinKey/releases/latest/download/TwinKey-windows-x64.zip">Download for Windows</a> ·
  <a href="https://github.com/Hunlongyu/TwinKey/releases">All downloads</a>
</p>

## Highlights

- **Local by design.** Secrets and codes never leave the device; no account and no cloud service are required.
- **One app, four platforms.** Windows, macOS, Linux, and Android share the TOTP engine, custom icons, and encrypted backup format.
- **Everyday speed.** Click a row to copy its code. Frequently used accounts move to the top automatically.
- **Encrypted backups.** Export a password-protected `.twinkey` file, or enable WebDAV incremental backups for automatic off-device copies.
- **Flexible imports.** Migrate from 2FAGuard, Stratum, 2FAS, or plain `otpauth://` links.
- **Works offline.** Adding accounts, generating codes, and locking the vault all work without a connection.

## Download

| Platform | Package | Notes |
| --- | --- | --- |
| Windows x64 | `TwinKey-windows-x64.zip` | Portable. Unzip and run `twinkey.exe`. Windows 10/11. |
| macOS 14+ | `TwinKey-macos-arm64.dmg` or `TwinKey-macos-x64.dmg` | Apple Silicon or Intel. Drag TwinKey into Applications. |
| Linux x64 / ARM64 | `TwinKey-linux-x64.deb` or `TwinKey-linux-arm64.deb` | GTK 4.14+ and an unlocked Secret Service such as GNOME Keyring. |
| Android 8+ | `TwinKey-android-<version>-arm64-v8a.apk` or `-x86_64.apk` | Use arm64 for most phones, x86_64 for Intel/AMD devices and emulators. |

Install packages and SHA-256 checksums are listed on the [latest release](https://github.com/Hunlongyu/TwinKey/releases/latest) page.

## First run

1. Create the vault and choose a vault password of at least 6 characters, or bind Windows Hello on Windows.
2. On desktop, **Add account** opens **QR code / link** by default. Select a QR code image or paste an `otpauth://totp/` link. On Windows, you can also paste a screenshot with `Ctrl+V`. To use a Base32 secret, select **Manual entry** and enter the service name, account name, and secret.
3. Click any account row to copy its current code. Press `Ctrl+L` to lock immediately; the vault also locks after 5 minutes idle.

For manual entry, expand **Advanced options** to select SHA-1, SHA-256, or SHA-512 and a 6- or 8-digit code. Enter a whole number of seconds from 1 to 300 or use the minus and plus buttons. The defaults are SHA-1, 6 digits, and 30 seconds. If a service keeps rejecting codes, check the account parameters and your system clock.

In an Android file manager, select a QR image (PNG, JPEG, or BMP) or a backup (`.twinkey`, `.2fabackup`, `.stratum`, `.authpro`, or `.2fas`) and choose **Open with → TwinKey**. Unlock the vault, check the file name, and confirm the import. If TwinKey is missing from the list, choose the file inside the app instead. Local imports work offline.

## Backup and migration

Before switching devices, open **Settings → Export encrypted backup** and save the `.twinkey` file with a separate backup password. On the new device, choose **Restore from backup** and enter that password. Restores merge into the current vault and skip duplicate secrets.

WebDAV automatic backup is available on Windows and Android under **Settings → WebDAV automatic backup**. TwinKey stores incremental encrypted updates under a `TwinKey/` directory on your server, retries after reconnects, and can restore the merged vault on another device.

Import formats:

| Source | Format |
| --- | --- |
| TwinKey | `.twinkey` encrypted export |
| 2FAGuard | v1 `.2fabackup` |
| Stratum | `.stratum` or `.authpro` |
| 2FAS | v4 `.2fas` (leave the password empty for unprotected backups) |
| Text | UTF-8 `.txt` with one `otpauth://totp/` link per line |

Only standard TOTP entries are imported. Unsupported entries, such as Steam Guard, are reported and the import is cancelled.

## Privacy and storage

The Windows vault lives at `%LOCALAPPDATA%\TwinKey\vault-v3.twinkey` and is encrypted with Windows DPAPI for the current user. A vault password adds an Argon2id-derived key (64 MiB, 3 iterations, 4 lanes, random salt), while a Windows Hello vault also requires a signature from the bound credential. Passwords and derived keys are never written to the vault.

On Android the vault uses AES-256-GCM with a key held in Android Keystore. On macOS and Linux, the device key lives in the login Keychain or Secret Service. Remove or replace devices only after exporting an encrypted backup.

The desktop app checks for custom and cached icons first. When it needs an icon, TwinKey matches service names locally against public catalogs from Iconify and [theSVG](https://thesvg.org/docs/api). It requests only catalogs and matching public icon IDs. Icon requests never include account names, secrets or codes. On Windows, the cache lives in `%LOCALAPPDATA%\TwinKey\icons`. Offline, the app shows initials for uncached icons.

TwinKey checks [SVG Logos](https://github.com/gilbarbara/logos), [theSVG](https://thesvg.org/), [Simple Icons](https://github.com/simple-icons/simple-icons/blob/develop/DISCLAIMER.md), and [Arcticons](https://github.com/Arcticons-Team/Arcticons) in that order. Each brand icon is subject to its own license and trademark rules.
