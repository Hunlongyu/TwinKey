param(
    [string]$Executable = (Join-Path $PSScriptRoot '../target/release/twinkey.exe'),
    [string]$ScreenshotDirectory,
    [switch]$VerifyIdleLock
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class VaultWindowState {
    [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint message, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint message, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool ScreenToClient(IntPtr h, ref Point p);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, IntPtr title);
    [DllImport("user32.dll")] public static extern int GetMenuItemCount(IntPtr menu);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetMenuString(IntPtr menu, uint index, System.Text.StringBuilder text, int length, uint flags);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [StructLayout(LayoutKind.Sequential)] public struct Point { public int x, y; }
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern int GetWindowLongW(IntPtr h, int index);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out Rect rect);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect rect);
    [StructLayout(LayoutKind.Sequential)] public struct Rect {public int left, top, right, bottom;}
}
'@
$exe = (Get-Item -LiteralPath $Executable).FullName
$previousData = $env:LOCALAPPDATA
$data = [IO.Directory]::CreateTempSubdirectory('TwinKey-startup-').FullName
$app = $null
$second = $null
[void][VaultWindowState]::SetProcessDPIAware()

function Find-Control($window, [string]$name, $type) {
    $byName = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, $name)
    $byType = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, $type)
    $window.FindFirst([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.AndCondition]::new($byName, $byType))
}

function Wait-Control([string]$name, $type, [int]$timeoutSeconds = 5) {
    $deadline = [DateTime]::UtcNow.AddSeconds($timeoutSeconds)
    do {
        $item = Find-Control $window $name $type
        if ($item) { return $item }
        Start-Sleep -Milliseconds 80
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Control missing: $name"
}

function Press([string]$name) {
    $item = Wait-Control $name ([Windows.Automation.ControlType]::Button)
    $item.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
    Start-Sleep -Milliseconds 180
}

function Fill([string]$name, [string]$value) {
    $item = Wait-Control $name ([Windows.Automation.ControlType]::Edit)
    $item.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue($value)
    Start-Sleep -Milliseconds 80
}

function Get-OptionPattern([string]$name) {
    $radio = Wait-Control $name ([Windows.Automation.ControlType]::RadioButton)
    $radio.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern)
}

function Get-PeriodPattern {
    $period = Wait-Control '有效期（秒）' ([Windows.Automation.ControlType]::Spinner)
    $period.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern)
}

function Choose-AccountAction([string]$issuer, [string]$action) {
    $row = Wait-Control "复制 $issuer 验证码" ([Windows.Automation.ControlType]::Button)
    $bounds = $row.Current.BoundingRectangle
    $p = [VaultWindowState+Point]::new()
    $p.x = [int]($bounds.Left + $bounds.Width / 2)
    $p.y = [int]($bounds.Top + $bounds.Height / 2)
    if (![VaultWindowState]::ScreenToClient($handle, [ref]$p)) { throw 'Cannot locate account row.' }
    $position = [IntPtr](($p.x -band 65535) -bor (($p.y -band 65535) -shl 16))
    [void][VaultWindowState]::PostMessage($handle, 0x204, [IntPtr]2, $position)
    [void][VaultWindowState]::PostMessage($handle, 0x205, [IntPtr]::Zero, $position)
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    do {
        $menu = [IntPtr]::Zero
        while (($menu = [VaultWindowState]::FindWindowEx([IntPtr]::Zero, $menu, '#32768', [IntPtr]::Zero)) -ne [IntPtr]::Zero) {
            [uint32]$menuProcess = 0
            [void][VaultWindowState]::GetWindowThreadProcessId($menu, [ref]$menuProcess)
            if ($menuProcess -ne $app.Id) { continue }
            # Read this native popup's HMENU and select the command by its actual label.
            $items = [VaultWindowState]::SendMessage($menu, 0x1e1, [IntPtr]::Zero, [IntPtr]::Zero)
            for ($i = 0; $i -lt [VaultWindowState]::GetMenuItemCount($items); $i++) {
                $label = [Text.StringBuilder]::new(100)
                [void][VaultWindowState]::GetMenuString($items, $i, $label, $label.Capacity, 0x400)
                if ($label.ToString() -ne $action) { continue }
                [void][VaultWindowState]::SendMessage($menu, 0x1e5, [IntPtr]$i, [IntPtr]::Zero)
                [void][VaultWindowState]::PostMessage($menu, 0x100, [IntPtr]13, [IntPtr]::Zero)
                Start-Sleep -Milliseconds 180
                return
            }
        }
        Start-Sleep -Milliseconds 60
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Missing account menu item: $action"
}

function Save-Screenshot([string]$name) {
    if (!$ScreenshotDirectory) { return }
    $rect = [VaultWindowState+Rect]::new()
    if (![VaultWindowState]::GetClientRect($handle, [ref]$rect)) { throw 'Could not measure the window.' }
    $bitmap = [Drawing.Bitmap]::new($rect.right, $rect.bottom)
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    $dc = $graphics.GetHdc()
    try {
        if (![VaultWindowState]::PrintWindow($handle, $dc, 3)) { throw 'Could not capture the window.' }
        $graphics.ReleaseHdc($dc)
        $dc = [IntPtr]::Zero
        $bitmap.Save((Join-Path $ScreenshotDirectory $name), [Drawing.Imaging.ImageFormat]::Png)
    } finally {
        if ($dc -ne [IntPtr]::Zero) { $graphics.ReleaseHdc($dc) }
        $graphics.Dispose()
        $bitmap.Dispose()
    }
}

function Assert-NoLanguageControls($window) {
    foreach ($language in @('English', '简体中文')) {
        if (Find-Control $window $language ([Windows.Automation.ControlType]::Button)) {
            throw "Unexpected language switch on authentication screen: $language"
        }
    }
}

function Wait-ForVaultWindow($process) {
    # Allow a tester to complete the native Hello prompt on enrolled devices.
    $deadline = [DateTime]::UtcNow.AddSeconds(90)
    do {
        $process.Refresh()
        if ($process.HasExited) { throw "TwinKey exited before displaying the vault (exit $($process.ExitCode))." }
        if ($process.MainWindowHandle -ne [IntPtr]::Zero) {
            $window = [Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)
            if (Find-Control $window '添加账户' ([Windows.Automation.ControlType]::Button)) { return $window }
            if (Find-Control $window '设置账户库密码' ([Windows.Automation.ControlType]::Button)) {
                Assert-NoLanguageControls $window
                Press '设置账户库密码'
            }
            if (Find-Control $window '账户库密码' ([Windows.Automation.ControlType]::Edit)) {
                Assert-NoLanguageControls $window
                Fill '账户库密码' $testVaultPassword
                if (Find-Control $window '确认账户库密码' ([Windows.Automation.ControlType]::Edit)) {
                    Fill '确认账户库密码' $testVaultPassword
                    if (Find-Control $window '保存并解锁' ([Windows.Automation.ControlType]::Button)) { Press '保存并解锁' }
                } else {
                    if (Find-Control $window '解锁' ([Windows.Automation.ControlType]::Button)) { Press '解锁' }
                }
            }
        }
        Start-Sleep -Milliseconds 150
    } while ([DateTime]::UtcNow -lt $deadline)
    throw 'TwinKey is running but has not displayed a vault window.'
}

try {
    $env:LOCALAPPDATA = $data
    $vaultDir = New-Item -Force -ItemType Directory (Join-Path $data TwinKey)
    Set-Content -LiteralPath (Join-Path $vaultDir.FullName language) -Value zh-CN -Encoding utf8
    $testVaultPassword = [Guid]::NewGuid().ToString()
    # Launch as a foreground desktop app. Only observe initially: showing a
    # hidden host from the test would mask a missing application window.
    $app = Start-Process -FilePath $exe -WindowStyle Normal -PassThru
    $window = Wait-ForVaultWindow $app
    $handle = $app.MainWindowHandle
    if (Find-Control $window '主密码' ([Windows.Automation.ControlType]::Edit)) { throw 'Unexpected app registration screen.' }
    if (!(Find-Control $window '从备份恢复' ([Windows.Automation.ControlType]::Button))) { throw 'First-launch recovery is missing.' }
    $style = [VaultWindowState]::GetWindowLongW($handle, -16)
    if ($style -band 0x00010000) { throw 'System maximize box is still present.' }
    # NSH retains WS_CAPTION for DWM animations. The client area must still cover the title bar.
    $outer = [VaultWindowState+Rect]::new()
    $origin = [VaultWindowState+Point]::new()
    if (![VaultWindowState]::GetWindowRect($handle, [ref]$outer)) { throw 'Cannot measure the window.' }
    $origin.x = $outer.left
    $origin.y = $outer.top
    if (![VaultWindowState]::ScreenToClient($handle, [ref]$origin) -or $origin.y -ne 0) {
        throw 'System caption occupies the top of the window.'
    }
    $minimize = Find-Control $window '最小化' ([Windows.Automation.ControlType]::Button)
    $bounds = $minimize.Current.BoundingRectangle
    $x = [int]($bounds.Left - $bounds.Width)
    $y = [int]($bounds.Top + $bounds.Height / 2)
    $screenPoint = [IntPtr](($x -band 65535) -bor (($y -band 65535) -shl 16))
    if ([VaultWindowState]::SendMessage($handle, 0x84, [IntPtr]::Zero, $screenPoint) -ne [IntPtr]2) { throw 'Title bar does not provide a native drag area.' }
    Press '设置'
    Press '深色'
    Save-Screenshot 'settings-dark.png'
    Press '浅色'
    Save-Screenshot 'settings-light.png'
    Press '跟随系统'
    Press 'English'
    $null = Wait-Control 'Developer · Hunlongyu' ([Windows.Automation.ControlType]::Button)
    $null = Wait-Control 'https://github.com/Hunlongyu/TwinKey' ([Windows.Automation.ControlType]::Button)
    $null = Wait-Control 'Settings' ([Windows.Automation.ControlType]::Button)
    Press '简体中文'
    Press '验证码'
    Save-Screenshot 'setup.png'
    Press '最小化'
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    while (![VaultWindowState]::IsIconic($handle)) {
        if ([DateTime]::UtcNow -ge $deadline) { throw 'Window did not minimize.' }
        Start-Sleep -Milliseconds 100
    }
    $second = Start-Process -FilePath $exe -WindowStyle Normal -PassThru
    if (!$second.WaitForExit(10000) -or $second.ExitCode -ne 0) { throw 'Second launch did not hand off to the running instance.' }
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    while ([VaultWindowState]::IsIconic($handle)) {
        if ([DateTime]::UtcNow -ge $deadline) { throw 'Second launch left the vault minimized.' }
        Start-Sleep -Milliseconds 100
    }
    if (Find-Control $window '搜索服务名称' ([Windows.Automation.ControlType]::Edit)) { throw 'New vault is not empty.' }
    Press '添加账户'
    $qrTab = Wait-Control '二维码 / 链接' ([Windows.Automation.ControlType]::Button)
    $manualTab = Wait-Control '手动输入' ([Windows.Automation.ControlType]::Button)
    if ($qrTab.Current.BoundingRectangle.Right -gt $manualTab.Current.BoundingRectangle.Left) {
        throw 'QR code / link must appear to the left of Manual entry.'
    }
    $null = Wait-Control '从剪贴板读取' ([Windows.Automation.ControlType]::Button)
    $null = Wait-Control '账户链接' ([Windows.Automation.ControlType]::Edit)
    Save-Screenshot 'add-account.png'
    Press '手动输入'
    Fill '服务名称' 'GitHub'
    Fill '账户名' 'work@example.com'
    Fill '设置密钥' 'JBSWY3DPEHPK3PXP'
    Press '高级参数'
    if (!(Get-OptionPattern 'SHA1').Current.IsSelected -or !(Get-OptionPattern '6 位').Current.IsSelected -or
        (Get-PeriodPattern).Current.Value -ne '30') { throw 'Incorrect default TOTP parameters.' }
    (Get-OptionPattern 'SHA256').Select()
    (Get-OptionPattern '8 位').Select()
    foreach ($invalid in @('301', '30.5')) {
        (Get-PeriodPattern).SetValue($invalid)
        $null = Wait-Control '有效期请输入 1–300 的整数。' ([Windows.Automation.ControlType]::Text)
        if ($invalid -eq '301') { Press '高级参数' }
        Press '保存账户'
        if ((Get-PeriodPattern).Current.Value -ne $invalid) { throw "Invalid period silently changed: $invalid" }
    }
    (Get-PeriodPattern).SetValue('60')
    Press '高级参数'
    Press '高级参数'
    if (!(Get-OptionPattern 'SHA256').Current.IsSelected -or !(Get-OptionPattern '8 位').Current.IsSelected -or
        (Get-PeriodPattern).Current.Value -ne '60') { throw 'Advanced options changed after reopening.' }
    Save-Screenshot 'advanced.png'
    # Keep a shared period across the list for the eight-row layout assertion below.
    (Get-PeriodPattern).SetValue('30')
    Press '保存账户'
    Choose-AccountAction 'GitHub' '加入收藏'
    Choose-AccountAction 'GitHub' '取消收藏'
    $services = @('Google','Microsoft','Figma','Linear','Notion','Dropbox','GitLab')
    for ($i = 0; $i -lt $services.Length; $i++) {
        $service = $services[$i]
        $key = 'JBSWY3DPEHPK3PX' + [char](65 + $i)
        Press '添加账户'
        $null = Wait-Control '从剪贴板读取' ([Windows.Automation.ControlType]::Button)
        Fill '账户链接' ("otpauth://totp/{0}:studio%40example.com?secret={1}" -f $service, $key)
        Press '读取链接'
        Press '添加此账户'
    }
    $lastRow = Wait-Control '复制 GitLab 验证码' ([Windows.Automation.ControlType]::Button)
    $firstRow = Wait-Control '复制 GitHub 验证码' ([Windows.Automation.ControlType]::Button)
    $searchBounds = (Wait-Control '搜索服务名称' ([Windows.Automation.ControlType]::Edit)).Current.BoundingRectangle
    $addBounds = (Wait-Control '添加账户' ([Windows.Automation.ControlType]::Button)).Current.BoundingRectangle
    if ($searchBounds.Right -gt $addBounds.Left -or $searchBounds.Top -ge $addBounds.Bottom -or
        $searchBounds.Bottom -le $addBounds.Top -or $addBounds.Bottom -gt $firstRow.Current.BoundingRectangle.Top) {
        throw 'Search must be to the left of Add on the same row above the account list.'
    }
    foreach ($name in @('锁定账户库','全部','收藏')) {
        if (Find-Control $window $name ([Windows.Automation.ControlType]::Button)) { throw "Unexpected home control: $name" }
    }
    if (Find-Control $window '按复制次数' ([Windows.Automation.ControlType]::Text)) { throw 'Sort caption is still visible.' }
    $heading = Find-Control $window '验证码' ([Windows.Automation.ControlType]::Text)
    if ($heading -and $heading.Current.BoundingRectangle.Top -lt $firstRow.Current.BoundingRectangle.Top) {
        throw 'Redundant codes heading is still visible.'
    }
    $footer = Wait-Control '设置' ([Windows.Automation.ControlType]::Button)
    $scale = [VaultWindowState]::GetDpiForWindow($handle) / 96.0
    if ($window.Current.BoundingRectangle.Height -ge (748 * $scale - 1) -and
        $lastRow.Current.BoundingRectangle.Bottom -gt $footer.Current.BoundingRectangle.Top) {
        throw 'Eight complete account rows must fit in the default portrait window.'
    }
    Save-Screenshot 'home.png'
    Fill '搜索服务名称' 'ooG'
    if (Find-Control $window '复制 GitHub 验证码' ([Windows.Automation.ControlType]::Button)) { throw 'Search did not filter the list.' }
    if (!(Find-Control $window '复制 Google 验证码' ([Windows.Automation.ControlType]::Button))) { throw 'Search missed the matching account.' }
    Fill '搜索服务名称' 'example.com'
    $null = Wait-Control '没有匹配的服务' ([Windows.Automation.ControlType]::Text)
    Fill '搜索服务名称' ''
    $null = Wait-Control '复制 GitHub 验证码' ([Windows.Automation.ControlType]::Button)
    Choose-AccountAction 'GitHub' '编辑账户'
    Fill '服务名称' 'Renamed'
    Press '保存更改'
    if ($VerifyIdleLock) {
        $idleWait = [Diagnostics.Stopwatch]::StartNew()
        while (!(Find-Control $window '使用 Windows 验证解锁' ([Windows.Automation.ControlType]::Button))) {
            if ($app.HasExited) { throw "TwinKey closed during the idle test (exit $($app.ExitCode))." }
            if ($idleWait.Elapsed.TotalSeconds -ge 315) { throw 'The idle vault did not lock.' }
            Start-Sleep -Seconds 1
        }
        if (Find-Control $window '复制 Renamed 验证码' ([Windows.Automation.ControlType]::Button)) { throw 'Locked vault exposed an account.' }
        Write-Host 'Cancel the next Windows Security prompt to verify the vault stays locked.'
        Press '使用 Windows 验证解锁'
        $null = Wait-Control '验证已取消，账户库仍已锁定。' ([Windows.Automation.ControlType]::Text) 90
        if (Find-Control $window '复制 Renamed 验证码' ([Windows.Automation.ControlType]::Button)) { throw 'Canceled verification exposed an account.' }
        Write-Host 'Verify the current Windows account on the next system prompt to unlock the test vault.'
        Press '使用 Windows 验证解锁'
        $null = Wait-ForVaultWindow $app
    }
    Choose-AccountAction 'Renamed' '删除账户…'
    Press '保留账户'
    Choose-AccountAction 'Renamed' '删除账户…'
    Press '确认删除'
    if (Find-Control $window '复制 Renamed 验证码' ([Windows.Automation.ControlType]::Button)) { throw 'Confirmed deletion left the account visible.' }
    Press '设置'
    $null = Wait-Control '恢复加密备份' ([Windows.Automation.ControlType]::Button)
    Start-Sleep -Milliseconds 900
    Save-Screenshot 'vault.png'
    if (!(Find-Control $window '恢复加密备份' ([Windows.Automation.ControlType]::Button))) { throw 'Backup controls missing.' }
    Press '导出加密备份'
    $null = Wait-Control '备份密码' ([Windows.Automation.ControlType]::Edit)
    $null = Wait-Control '确认备份密码' ([Windows.Automation.ControlType]::Edit)
    Press '返回'
    Press '关闭窗口'
    if (!$app.WaitForExit(10000) -or $app.ExitCode -ne 0) { throw 'Closing the vault did not exit TwinKey cleanly.' }
    $app.Dispose()
    $app = Start-Process -FilePath $exe -WindowStyle Normal -PassThru
    $window = Wait-ForVaultWindow $app
    $null = Wait-Control '复制 Google 验证码' ([Windows.Automation.ControlType]::Button)
    if (Find-Control $window '复制 Renamed 验证码' ([Windows.Automation.ControlType]::Button)) { throw 'Deleted account returned after restart.' }
    Press '关闭窗口'
    if (!$app.WaitForExit(10000) -or $app.ExitCode -ne 0) { throw 'Restarted window did not close.' }
    "PASS: Windows startup, empty vault, window controls, enrollment, advanced TOTP options, import, toolbar layout, search, rename, delete, backup form and cold restart. Idle lock verified: $VerifyIdleLock."
} finally {
    foreach ($p in @($second, $app)) {
        if ($null -ne $p -and !$p.HasExited) { $p.Kill(); $p.WaitForExit() }
        if ($null -ne $p) { $p.Dispose() }
    }
    $env:LOCALAPPDATA = $previousData
    $tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
    $testRoot = [IO.Path]::GetFullPath($data)
    if ([IO.Path]::GetDirectoryName($testRoot) -eq $tempRoot.TrimEnd('\') -and
        [IO.Path]::GetFileName($testRoot).StartsWith('TwinKey-startup-')) {
        [IO.Directory]::Delete($testRoot, $true)
    }
}
