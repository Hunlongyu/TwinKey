# TwinKey · 双钥

TwinKey 是 Windows x64 桌面双因素验证器。在电脑上保存账户密钥、离线生成 TOTP 验证码，用 Windows 身份验证解锁。首页按服务名称搜索，点击账户即可复制当前验证码。

[下载 Windows x64 便携版](https://github.com/Hunlongyu/TwinKey/releases/latest/download/TwinKey-windows-x64.zip) · [版本说明](https://github.com/Hunlongyu/TwinKey/releases/latest) · [功能与待办](TODO.md)

<p>
  <img src="docs/setup.png" width="250" alt="首次打开的空账户库，可以添加账户或从备份恢复">
  <img src="docs/home.png" width="250" alt="验证码首页，显示示例服务、账户、验证码和剩余秒数">
</p>

## 下载与首次使用

1. 下载 `TwinKey-windows-x64.zip`，解压后运行 `twinkey.exe`。如需校验，在下载目录运行 `Get-FileHash .\TwinKey-windows-x64.zip -Algorithm SHA256`，与同一版本的 `SHA256SUMS.txt` 对照。[发布页](https://github.com/Hunlongyu/TwinKey/releases/latest)
2. 在 Windows 安全中心完成身份验证。Windows Hello 可使用 PIN、指纹或面容。如果当前会话无法使用 Hello，未绑定 Hello 的库会使用系统账户验证弹窗，自动填入当前 Windows 登录账户。弹窗显示“密码”时，输入该账户的密码。
3. 在首页点「添加账户」，填写服务名称、账户名和服务提供的 Base32 密钥。若服务提供二维码，在「二维码 / 链接」中打开 PNG 或 JPEG 图片，或复制截图后按 `Ctrl+V`。也可以粘贴标准的 `otpauth://totp/` 链接。核对预览后点「添加此账户」。

已有备份可在首次解锁后选「从备份恢复」。使用旧版主密码库的用户，首次迁移时还需输入原主密码。

## 软件更新

从 v0.1.1 起，每次启动后首次解锁时，TwinKey 会在后台检查 GitHub 上的最新正式版。发现新版时，首页会显示「查看更新」。也可以在「账户库 → 软件更新」手动检查。

点击「下载并安装」后，应用会核对更新包的字节数和 SHA-256，再替换便携程序和随附的第三方许可文件。可以点击「立即重启」，也可以在下次打开 TwinKey 时使用新版。离线时仍可正常取码。

**v0.1.0 用户需要手动升级一次。** 关闭旧版，下载并解压新版便携包即可继续使用本机账户库。[下载最新便携版](https://github.com/Hunlongyu/TwinKey/releases/latest/download/TwinKey-windows-x64.zip)

## 日常使用

| 操作 | 用法 |
| --- | --- |
| 找到并复制验证码 | 按服务名称搜索，点击账户行复制。列表按成功复制次数排序，常用服务会移到前面。 |
| 管理账户 | 右键点击账户行可编辑名称、收藏或删除。也可聚焦账户行后按 `Shift+F10` 打开菜单。 |
| 锁定账户库 | 按 `Ctrl+L` 立即锁定。应用内闲置 5 分钟后也会自动锁定。 |
| 清理剪贴板 | 验证码到期或锁定时，TwinKey 会检查剪贴板，并尝试清除自己复制且仍未被替换的验证码。Windows 剪贴板历史由系统管理。 |

验证码支持 SHA-1、SHA-256、SHA-512，6 位或 8 位数字，有效期为 1–300 秒。如果连续多个验证码都被服务拒绝，请核对账户参数和 Windows 系统时间。[TOTP 标准](https://www.rfc-editor.org/rfc/rfc6238)

## 备份、恢复与批量导入

**换机前**，在「账户库 → 导出加密备份」设置独立的备份密码，保存 `.twinkey` 文件。在新设备上选择「从备份恢复」或「账户库 → 恢复加密备份」，使用导出时设置的密码恢复。账户会与现有库合并，密钥和 TOTP 参数相同的条目自动跳过。

| 来源 | 支持的导入格式 |
| --- | --- |
| TwinKey | 使用备份密码加密的 `.twinkey` 文件。旧版备份使用原主密码。 |
| 2FAGuard | v1 `.2fabackup` 加密备份，导入服务名称、账户名和标准 TOTP 参数。 |
| Stratum | `.stratum` 或相同格式的 `.authpro` 加密备份，使用 Argon2id 和 AES-GCM。 |
| 2FAS Auth | v4 `.2fas` 备份。对无密码备份，将密码栏留空即可。 |
| 账户链接文本 | 在「账户库 → 导入账户文本」选择 UTF-8 `.txt`，每行一条 `otpauth://totp/` 链接，也支持 2FAGuard 导出的此类文本。 |

导入范围为标准 TOTP。遇到不支持的条目（如 Steam Guard 五字符验证码）或无效的文本行，TwinKey 会提示原因并取消本次导入。

## 账户库存储与隐私

本机账户库位于 `%LOCALAPPDATA%\TwinKey\vault.twinkey`，密钥、账户名、收藏和复制次数均由当前 Windows 用户的 DPAPI 保护。绑定 Windows Hello 后，程序还需要原 Hello 凭据签名才能解密。如果凭据因系统重置等原因丢失，可在新库中恢复先前导出的加密备份。本地库采用原子替换写入，同一时间由一个应用实例持有。[Windows DPAPI](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata)

服务图标按需从 Iconify 下载。TwinKey 在本机匹配公开品牌目录，请求只包含目录名或匹配到的图标 ID，图标服务可据此得知所请求的品牌。账户名和密钥保存在本机，验证码也在本机计算。图标缓存位于 `%LOCALAPPDATA%\TwinKey\icons`。离线且没有缓存时，列表显示服务首字，取码仍可使用。[Iconify API](https://github.com/iconify/api)

品牌图标来自 SVG Logos、Simple Icons 和 Arcticons，各自适用相应许可证和商标规则。Arcticons 由 Donnnno 和社区贡献者提供，采用 CC BY-SA 4.0。[SVG Logos](https://github.com/gilbarbara/logos) · [Simple Icons](https://github.com/simple-icons/simple-icons/blob/develop/DISCLAIMER.md) · [Arcticons](https://github.com/Arcticons-Team/Arcticons)

## 从源码构建

TwinKey 使用 Rust 和 NSH 的 Win32 后端。在 Windows x64 安装 Rust 的 `x86_64-pc-windows-msvc` 工具链、MSVC C++ 构建工具及 Windows SDK，在仓库根目录运行以下命令。

```powershell
cargo test --locked
cargo build --release --locked
.\target\release\twinkey.exe
```

桌面界面回归可在 PowerShell 7 中运行。先关闭 TwinKey，让测试实例使用独立的数据目录启动。测试者需要在系统弹窗中完成身份验证。`-VerifyIdleLock` 会额外等待 5 分钟，并验证取消和重试解锁的行为。

```powershell
pwsh -NoProfile -File tests/windows-startup.ps1
```

GitHub Actions 在推送和拉取请求时运行 Windows 测试并打包。推送与 Cargo 版本一致的正式版标签（例如 `v0.1.1`）后，Actions 会发布便携版 ZIP、`SHA256SUMS.txt` 和供客户端检查更新的 NSH 清单 `latest.json`。[构建记录](https://github.com/Hunlongyu/TwinKey/actions/workflows/windows.yml)
