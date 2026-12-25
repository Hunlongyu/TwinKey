<p align="center">
  <img src="assets/twinkey-title.png" width="72" height="72" alt="TwinKey 图标">
</p>

<h1 align="center">TwinKey · 双钥</h1>

<p align="center">
  适用于 Windows、macOS、Linux 和 Android 的本地优先双因素验证器。<br>
  账户密钥只保存在本机，离线生成 TOTP 验证码。
</p>

<p align="center">
  <a href="https://github.com/Hunlongyu/TwinKey/releases/latest"><img src="https://img.shields.io/github/v/release/Hunlongyu/TwinKey?label=latest&color=2563eb" alt="最新版本"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20Android-2563eb" alt="支持平台">
  <img src="https://img.shields.io/badge/TOTP-RFC%206238-2563eb" alt="RFC 6238 TOTP">
  <a href="https://github.com/Hunlongyu/TwinKey/releases"><img src="https://img.shields.io/github/downloads/Hunlongyu/TwinKey/total?color=2563eb" alt="下载量"></a>
</p>

<p align="center">
  <a href="README.md">English</a> · <b>简体中文</b>
</p>

<p align="center">
  <img src="docs/preview.png" width="860" alt="TwinKey Windows 界面：带实时验证码的账户列表与账户库设置">
</p>

<p align="center">
  <a href="https://github.com/Hunlongyu/TwinKey/releases/latest/download/TwinKey-windows-x64.zip">下载 Windows 便携版</a> ·
  <a href="https://github.com/Hunlongyu/TwinKey/releases">所有下载</a>
</p>

## 特点

- **本地优先**：密钥和验证码不离开设备，无需注册账号，也不依赖云端服务。
- **四端一致**：Windows、macOS、Linux 和 Android 共用 TOTP 算法、自定义图标与加密备份格式。
- **取码更快**：点击账户行即可复制验证码，常用账户会自动排到前面。
- **加密备份**：可导出受密码保护的 `.twinkey` 文件，或在 Windows 和 Android 上启用 WebDAV 增量备份。
- **迁移方便**：支持从 2FAGuard、Stratum、2FAS 以及标准 `otpauth://` 链接导入。
- **离线可用**：添加账户、生成验证码和锁定账户库都不需要联网。

## 下载

| 平台 | 安装包 | 说明 |
| --- | --- | --- |
| Windows x64 | `TwinKey-windows-x64.zip` | 便携版，解压后运行 `twinkey.exe`，支持 Windows 10/11。 |
| macOS 14+ | `TwinKey-macos-arm64.dmg` 或 `TwinKey-macos-x64.dmg` | M 系列芯片选 Apple Silicon，Intel Mac 选 X64；打开镜像后拖入「应用程序」。 |
| Linux x64 / ARM64 | `TwinKey-linux-x64.deb` 或 `TwinKey-linux-arm64.deb` | 需要 GTK 4.14+，以及已解锁的 Secret Service（如 GNOME Keyring）。 |
| Android 8+ | `TwinKey-android-<版本>-arm64-v8a.apk` 或 `-x86_64.apk` | 多数手机选 arm64，Intel/AMD 设备和模拟器选 x86_64。 |

安装包和 SHA-256 校验值见[最新版本](https://github.com/Hunlongyu/TwinKey/releases/latest)。

## 首次使用

1. 创建账户库并设置至少 6 个字符的账户库密码；Windows 也可以绑定 Windows Hello。
2. 桌面版点「添加账户」后默认打开「二维码 / 链接」，可以选择二维码图片或粘贴 `otpauth://totp/` 链接。Windows 还支持按 `Ctrl+V` 粘贴截图。要使用 Base32 密钥，请切换到「手动输入」，填写服务名称、账户名和密钥。
3. 点击账户行复制当前验证码。按 `Ctrl+L` 立即锁定，应用闲置 5 分钟后也会自动锁定。

手动添加账户时，展开「高级参数」可选择 SHA-1、SHA-256 或 SHA-512，以及 6 位或 8 位验证码。有效期可输入整数或用加减按钮调整，范围为 1–300 秒。默认使用 SHA-1、6 位、30 秒。如果服务持续拒绝验证码，请核对账户参数和系统时间。

在 Android 文件管理器中，选择二维码图片（PNG、JPEG、BMP）或备份文件（`.twinkey`、`.2fabackup`、`.stratum`、`.authpro`、`.2fas`），点「打开方式 → TwinKey」。解锁后核对文件名，再确认导入。文件管理器未列出 TwinKey 时，仍可从应用内选择文件。导入本地文件无需联网。

## 备份与迁移

换机前打开「设置 → 导出加密备份」，设置独立的备份密码并保存 `.twinkey` 文件。在新设备选择「从备份恢复」，输入导出时的备份密码。恢复会合并到现有账户库，并跳过密钥和参数相同的条目。

Windows 和 Android 支持「设置 → WebDAV 自动备份」。TwinKey 会在服务器上创建 `TwinKey/` 目录并上传加密增量，断网后自动续传，也可以在新设备上恢复合并后的账户库。

支持的导入格式：

| 来源 | 格式 |
| --- | --- |
| TwinKey | `.twinkey` 加密导出文件 |
| 2FAGuard | v1 `.2fabackup` |
| Stratum | `.stratum` 或 `.authpro` |
| 2FAS | v4 `.2fas`，无密码备份将密码栏留空 |
| 文本 | UTF-8 `.txt`，每行一条 `otpauth://totp/` 链接 |

仅导入标准 TOTP 条目。遇到 Steam Guard 等不支持的条目时，TwinKey 会提示原因并取消本次导入。

## 隐私与存储

Windows 账户库位于 `%LOCALAPPDATA%\TwinKey\vault-v3.twinkey`，使用当前用户的 Windows DPAPI 加密。设置账户库密码时，TwinKey 会用 Argon2id（64 MiB、3 轮、4 路、随机盐）派生额外密钥；绑定 Windows Hello 的库还需要原凭据签名。密码和派生密钥都不会写入账户库。

Android 使用 AES-256-GCM 加密账户库，密钥保存在 Android Keystore。macOS 和 Linux 的设备密钥保存在登录钥匙串或 Secret Service。卸载或更换设备前，请先导出加密备份。

桌面版优先显示自定义图标或本地缓存。需要下载时，TwinKey 在本地匹配 Iconify 和 [theSVG](https://thesvg.org/docs/api) 的公开目录，只请求目录和匹配到的公开图标 ID。图标请求不会发送账户名、密钥或验证码。Windows 上的图标缓存位于 `%LOCALAPPDATA%\TwinKey\icons`。离线且没有缓存时显示服务首字。

品牌图标依次从 [SVG Logos](https://github.com/gilbarbara/logos)、[theSVG](https://thesvg.org/)、[Simple Icons](https://github.com/simple-icons/simple-icons/blob/develop/DISCLAIMER.md) 和 [Arcticons](https://github.com/Arcticons-Team/Arcticons) 获取，适用各自的许可证和商标规则。
