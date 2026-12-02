# TwinKey · 双钥

TwinKey 是适用于 Windows、macOS、Linux 和 Android 的双因素验证器。在本机保存账户密钥、离线生成 TOTP 验证码。各平台共用验证码算法、自定义图标和加密备份格式。

[Android 下载与架构选择](#android-安装与迁移) · [macOS 和 Linux 安装](#macos-和-linux-安装) · [下载 Windows x64 便携版](https://github.com/Hunlongyu/TwinKey/releases/latest/download/TwinKey-windows-x64.zip) · [所有版本](https://github.com/Hunlongyu/TwinKey/releases) · [功能与待办](TODO.md)

<p>
  <img src="docs/setup.png" width="250" alt="首次打开的空账户库，可以添加账户或从备份恢复">
  <img src="docs/home.png" width="250" alt="验证码首页，显示示例服务、账户、验证码和剩余秒数">
</p>

## Android 安装与迁移

Android 8.0 及以上按处理器选择安装包。大多数 64 位手机用 `arm64-v8a.apk`，Intel/AMD 的 x86_64 设备或模拟器用 `x86_64.apk`。从 0.2.1 升级可直接覆盖安装并使用原账户库。首次打开时设置至少 6 个字符的账户库密码。可以手动添加账户、粘贴 `otpauth://` 链接或从二维码图片导入。点账户复制验证码，点「管理」编辑、收藏或删除。

从 Windows 迁移时，在电脑的「账户库 → 导出加密备份」保存 `.twinkey` 文件，传到手机后点「从备份恢复」，输入**导出时的备份密码**。手机导出的备份也可以在 Windows 恢复。Android 导出的备份密码至少 8 个字符，建议用密码管理器生成长随机密码。

手机的本地账户库使用 AES-256-GCM 加密，解密需要账户库密码和 Android Keystore 中的设备密钥。应用进入后台或闲置 5 分钟会锁定。卸载或清除应用数据会移除本地库和设备密钥，换机前请先导出加密备份。也可在「账户库 → WebDAV 自动备份」设置自动上传，或选择「恢复账户」读取另一台设备的备份。

## macOS 和 Linux 安装

从对应版本的下载表选择处理器架构。macOS 14 及以上使用 DMG，M 系列芯片选择 Apple Silicon，Intel Mac 选择 Intel X64。打开镜像后将 TwinKey 拖到「应用程序」。当前构建使用临时签名，未进行 Developer ID 公证。

Linux 桌面版使用 GTK 4.14 或更高版本，提供在 Ubuntu 24.04 上原生构建的 Debian 包。Intel/AMD 64 位选择 x64，ARM 64 位选择 ARM64，例如运行 `sudo apt install ./TwinKey-linux-x64.deb`。文件选择使用桌面门户，账户库需要已解锁的 Secret Service（例如 GNOME Keyring）。

首次启动时设置账户库密码。TwinKey 通过 Argon2id 派生密码密钥，并结合 macOS 登录钥匙串或 Linux Secret Service 内独立保存的随机设备密钥，以 AES-256-GCM 加密本地账户库。数据目录为 macOS 的 `~/Library/Application Support/TwinKey` 或 Linux 的 `$XDG_DATA_HOME/TwinKey`（默认 `~/.local/share/TwinKey`）。换机使用加密备份或 WebDAV 恢复。

## Windows 下载与首次使用

**从 v0.1.x 升级时，请先用旧程序导出加密备份。** 在旧版进入「账户库 → 导出加密备份」，保存文件和备份密码；再运行 v0.2.0，在首次解锁后选择「从备份恢复」。新版会创建独立的账户库，请在恢复后核对账号和验证码。

1. 下载 `TwinKey-windows-x64.zip`，解压后运行 `twinkey.exe`。如需校验，在下载目录运行 `Get-FileHash .\TwinKey-windows-x64.zip -Algorithm SHA256`，与同一版本的 `SHA256SUMS.txt` 对照。[发布页](https://github.com/Hunlongyu/TwinKey/releases/latest)
2. 首次建库时选择账户库密码（至少 6 个字符）或 Windows Hello。已有账户库会沿用建库时的方式。重新启动或锁定后，密码库只需输入一次账户库密码，Hello 库使用已绑定的 PIN、指纹或面容解锁。
3. 在首页点「添加账户」，填写服务名称、账户名和服务提供的 Base32 密钥。若服务提供二维码，在「二维码 / 链接」中打开 PNG 或 JPEG 图片，或复制截图后按 `Ctrl+V`。也可以粘贴标准的 `otpauth://totp/` 链接。核对预览后点「添加此账户」。

已有备份也可以在「账户库 → 恢复加密备份」中导入。

## Windows 软件更新

每次启动后首次解锁时，TwinKey 会在后台检查 GitHub 上的最新正式版。发现新版时，首页会通过 Toast 提示版本号。在「账户库 → 软件更新」可以查看详情、安装或手动检查更新。

点击「下载并安装」后，应用会核对更新包的字节数和 SHA-256，再替换便携程序和随附的第三方许可文件。可以点击「立即重启」，也可以在下次打开 TwinKey 时使用新版。离线时仍可正常取码。

## Windows 日常使用

| 操作 | 用法 |
| --- | --- |
| 找到并复制验证码 | 按服务名称搜索，点击账户行复制。列表按成功复制次数排序，常用服务会移到前面。 |
| 管理账户 | 右键点击账户行可编辑名称、收藏或删除。也可聚焦账户行后按 `Shift+F10` 打开菜单。 |
| 锁定账户库 | 按 `Ctrl+L` 立即锁定。应用内闲置 5 分钟后也会自动锁定。 |
| 清理剪贴板 | 验证码到期或锁定时，TwinKey 会检查剪贴板，并尝试清除自己复制且仍未被替换的验证码。Windows 剪贴板历史由系统管理。 |

Windows 和 Android 均按等宽数字显示验证码。当前搜索结果中的账户周期一致时，顶部显示一条细进度条，随剩余时间缩短，验证码刷新时回满。周期混合时，进度条显示在各账户行的底边。

验证码支持 SHA-1、SHA-256、SHA-512，6 位或 8 位数字，有效期为 1–300 秒。如果连续多个验证码都被服务拒绝，请核对账户参数和 Windows 系统时间。[TOTP 标准](https://www.rfc-editor.org/rfc/rfc6238)

## 备份、恢复与批量导入

**换机前**，在「账户库 → 导出加密备份」设置独立的备份密码，保存 `.twinkey` 文件。在新设备上选择「从备份恢复」或「账户库 → 恢复加密备份」，使用导出时设置的密码恢复。账户会与现有库合并，密钥和 TOTP 参数相同的条目自动跳过。

**Windows 和 Android 的 WebDAV 自动备份**可在「账户库 → WebDAV 自动备份」启用。填写服务商提供的 WebDAV 地址、登录凭据和独立的备份密码。TwinKey 会在该地址下自动创建并使用 `TwinKey/` 目录。例如，填写 `https://dav.example.com/dav/`，备份就保存在 `/dav/TwinKey/`。远程服务使用 HTTPS，本机回环地址也支持 HTTP。请保存好备份密码，换机恢复时需要再次输入。

首次启用会备份现有账户。此后新增账户、更换或恢复默认图标时，TwinKey 会在后台上传加密增量，批量导入的新账户合为一份。编辑名称、复制验证码和删除账户均不会触发上传，已上传的历史账户可通过恢复找回。断网时仍可在本地添加账户，应用会在下次解锁或新增账户时续传，也可在设置中点击「重试待传备份」。

**从 WebDAV 恢复**时，在新设备打开同一设置页，选择「恢复账户」，填写相同的 WebDAV 地址、服务器凭据和备份密码。TwinKey 会自动找到备份目录，下载并验证全部增量，再合并到账户库、跳过重复账户。已启用备份的设备可直接点击「从 WebDAV 恢复」。请一并保留远端目录中的 `twinkey-key.twinkey` 和各个增量文件。

| 来源 | 支持的导入格式 |
| --- | --- |
| TwinKey | 使用备份密码加密的 `.twinkey` 导出文件。 |
| 2FAGuard | v1 `.2fabackup` 加密备份，导入服务名称、账户名和标准 TOTP 参数。 |
| Stratum | `.stratum` 或相同格式的 `.authpro` 加密备份，使用 Argon2id 和 AES-GCM。 |
| 2FAS Auth | v4 `.2fas` 备份。对无密码备份，将密码栏留空即可。 |
| 账户链接文本 | 在「账户库 → 导入账户文本」选择 UTF-8 `.txt`，每行一条 `otpauth://totp/` 链接，也支持 2FAGuard 导出的此类文本。 |

导入范围为标准 TOTP。遇到不支持的条目（如 Steam Guard 五字符验证码）或无效的文本行，TwinKey 会提示原因并取消本次导入。

## 账户库存储与隐私

Windows 本机账户库位于 `%LOCALAPPDATA%\TwinKey\vault-v3.twinkey`。账户名、TOTP 密钥及备份设置使用当前用户的 Windows DPAPI 加密。已绑定 Windows Hello 的库额外要求原 Hello 凭据签名。使用账户库密码时，TwinKey 用 Argon2id（64 MiB、3 轮、4 路、每库随机盐）派生 DPAPI 解密所需的额外密钥。密码和派生密钥都不写入账户库。[Windows DPAPI](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata)

先前的 `vault.twinkey` 独立保存在同一目录，仍使用原有加密方式。确认账号已恢复、验证码可用并留有加密备份后，可以自行删除旧库。备份密码也请妥善保管，忘记账户库密码或重置 Windows 凭据时可用备份恢复。

启用 WebDAV 后，登录凭据和独立备份密码随本机账户库加密保存。远端只接收用备份密码加密的账户数据，文件名使用随机编号。验证码始终在本机计算。

在「管理账户 → 更换图标」可选择本地 SVG、PNG、JPEG 或 BMP 图片。预览后点击「保存更改」，也可选择「恢复默认图标」。自定义图标随账户库和 TwinKey 加密备份保存，各平台都可恢复。

桌面版默认服务图标按需从 Iconify 下载。TwinKey 在本机匹配公开品牌目录，请求只包含目录名或匹配到的图标 ID，图标服务可据此得知所请求的品牌。图标缓存位于 `%LOCALAPPDATA%\TwinKey\icons`。离线且没有缓存时，列表显示服务首字，取码仍可使用。[Iconify API](https://github.com/iconify/api)

品牌图标来自 SVG Logos、Simple Icons 和 Arcticons，各自适用相应许可证和商标规则。Arcticons 由 Donnnno 和社区贡献者提供，采用 CC BY-SA 4.0。[SVG Logos](https://github.com/gilbarbara/logos) · [Simple Icons](https://github.com/simple-icons/simple-icons/blob/develop/DISCLAIMER.md) · [Arcticons](https://github.com/Arcticons-Team/Arcticons)

## 从源码构建

Android 构建需要 NSH CLI 0.8.0。安装 CLI 后运行 `nsh component add android` 获取同版本的 Android 运行时。[NSH 0.8.0 下载](https://github.com/longbridge/nsh/releases/tag/v0.8.0)

准备好 JDK 17、Android SDK Platform 35、Build Tools 和 NDK，安装 Rust 的 `aarch64-linux-android` 和 `x86_64-linux-android` 目标，将 `ANDROID_HOME` 指向 SDK。通过环境变量 `NSH_KEYSTORE_PASSWORD` 提供签名库密码，在 Windows PowerShell 7.3 及以上运行 `./android/package.ps1 -Keystore <签名库路径> -KeyAlias <别名>`。脚本使用精简的 NSH Rust 运行时，在 `android/.nsh/out` 输出两份独立签名的 APK。构建单个架构可追加 `-Abi arm64-v8a` 或 `-Abi x86_64`。

Windows 版使用 NSH 的 Win32 后端。在 Windows x64 安装 Rust 的 `x86_64-pc-windows-msvc` 工具链、MSVC C++ 构建工具及 Windows SDK，在仓库根目录运行以下命令。

```powershell
cargo test --locked
cargo build --release --locked
.\target\release\twinkey.exe
```

桌面界面回归可在 PowerShell 7 中运行。先关闭 TwinKey，让测试实例使用独立的数据目录启动。测试者需要在系统弹窗中完成身份验证。`-VerifyIdleLock` 会额外等待 5 分钟，并验证取消和重试解锁的行为。

```powershell
pwsh -NoProfile -File tests/windows-startup.ps1
```

macOS 在安装 Xcode 命令行工具后使用 `cargo build --release --locked`。Linux 编译需要 GTK 4.14、D-Bus 和 GStreamer 开发包。原生构建、密钥环测试和安装包制作步骤见 [桌面构建工作流](.github/workflows/native-desktop.yml)。

## 发布约定

仅在明确要求发布新版本时创建并推送正式版本标签。普通提交和拉取请求不会触发 Actions 打包。标签必须形如 `vX.Y.Z`，三个数字不能有多余前导零，并与根 Cargo、Android Cargo 和 Android NSH 配置中的版本一致。

版本标签触发 Windows x64 便携包、两个独立签名的 Android APK、Apple Silicon 和 Intel DMG，以及 Linux x64 和 ARM64 Debian 包。全部成功后，Release 说明按系统列出下载按钮和更新日志，附件包含覆盖全部安装包的 `SHA256SUMS.txt` 和 Windows 更新清单 `latest.json`。Android 签名使用仓库的 `ANDROID_KEYSTORE_BASE64`、`ANDROID_KEYSTORE_PASSWORD` Secrets，并校验签名证书指纹。[发布工作流](.github/workflows/windows.yml)
