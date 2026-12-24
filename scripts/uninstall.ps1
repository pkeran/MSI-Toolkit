#Requires -Version 5.1
<#
.SYNOPSIS
    MSI-Toolkit clean script uninstaller.
    Stops daemon/UI, removes scheduled task, Run key, Start Menu & Desktop shortcuts,
    Windows Apps & Features entry, and C:\Program Files\MSI-Toolkit\.
    Never touches msiapcfg.dll or any system driver.
#>
[CmdletBinding()]
param(
    [switch]$PurgeConfig
)

$ErrorActionPreference = 'Stop'

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"")
    if ($PurgeConfig) { $argList += '-PurgeConfig' }
    $proc = Start-Process -FilePath 'powershell.exe' -Verb RunAs -ArgumentList $argList -PassThru
    $null = $proc.Handle
    $proc.WaitForExit()
    if ($null -eq $proc.ExitCode) { exit 0 }
    exit $proc.ExitCode
}

Write-Host '[1/3] Stopping MSI-Toolkit...' -ForegroundColor Cyan
$assocCli = Join-Path $env:ProgramFiles 'MSI-Toolkit\msilt-cli.exe'
if ((Test-Path -LiteralPath $assocCli -PathType Leaf) -and (Get-Process -Name 'msilt-daemon' -ErrorAction SilentlyContinue)) {
    # The live backend refreshes timestamp-bound hashes when removing the pinned ACLs.
    try { & $assocCli assoc guard off *> $null } catch { Write-Verbose $_.Exception.Message }
}
Get-Process -Name 'msilt-ui', 'msilt-daemon' -ErrorAction SilentlyContinue | ForEach-Object {
    $_.CloseMainWindow() | Out-Null
}
Start-Sleep -Milliseconds 700
Get-Process -Name 'msilt-ui', 'msilt-daemon' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

# Preserve Windows' SetValue-only deny and every allow/inherited ACE.
$assocUserSid = [Security.Principal.WindowsIdentity]::GetCurrent().User
$assocBasePath = 'Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts'
$assocBase = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($assocBasePath)
if ($null -ne $assocBase) {
    try {
        foreach ($assocExt in $assocBase.GetSubKeyNames()) {
            foreach ($assocSuffix in @('UserChoice', 'UserChoiceLatest', 'UserChoiceLatest\ProgId')) {
                $assocKey = $null
                try {
                    $assocPath = $assocBasePath + '\' + $assocExt + '\' + $assocSuffix
                    $assocRights = [Security.AccessControl.RegistryRights]::ReadPermissions -bor [Security.AccessControl.RegistryRights]::ChangePermissions
                    $assocKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($assocPath, [Microsoft.Win32.RegistryKeyPermissionCheck]::ReadWriteSubTree, $assocRights)
                    if ($null -eq $assocKey) { continue }
                    $assocAcl = $assocKey.GetAccessControl([Security.AccessControl.AccessControlSections]::Access)
                    $assocChanged = $false
                    foreach ($assocRule in $assocAcl.GetAccessRules($true, $false, [Security.Principal.SecurityIdentifier])) {
                        if ($assocRule.IdentityReference -eq $assocUserSid -and
                            $assocRule.AccessControlType -eq [Security.AccessControl.AccessControlType]::Deny -and
                            -not $assocRule.IsInherited -and
                            ($assocRule.RegistryRights -band [Security.AccessControl.RegistryRights]::Delete) -ne 0) {
                            $assocAcl.RemoveAccessRuleSpecific($assocRule)
                            $assocChanged = $true
                        }
                    }
                    if ($assocChanged) { $assocKey.SetAccessControl($assocAcl) }
                } catch {
                    Write-Warning ('Could not unlock file association {0}: {1}' -f $assocPath, $_.Exception.Message)
                } finally {
                    if ($null -ne $assocKey) { $assocKey.Dispose() }
                }
            }
        }
    } finally { $assocBase.Dispose() }
}

Write-Host '[2/3] Removing startup task, shortcuts & Windows Apps entry...' -ForegroundColor Cyan
Unregister-ScheduledTask -TaskPath '\MSI-Toolkit\' -TaskName 'Daemon' -Confirm:$false -ErrorAction SilentlyContinue
try {
    $svc = New-Object -ComObject Schedule.Service
    $svc.Connect()
    $svc.GetFolder('\').DeleteFolder('MSI-Toolkit', 0)
} catch {}

Remove-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'MSIToolkit' -ErrorAction SilentlyContinue
Remove-Item -LiteralPath (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\MSI-Toolkit.lnk') -Force -ErrorAction SilentlyContinue
$desktopLnk = Join-Path ([Environment]::GetFolderPath('Desktop')) 'MSI-Toolkit.lnk'
Remove-Item -LiteralPath $desktopLnk -Force -ErrorAction SilentlyContinue
Remove-Item -Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\MSI-Toolkit' -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item -Path 'HKLM:\SOFTWARE\MSI-Toolkit' -Recurse -Force -ErrorAction SilentlyContinue

Write-Host '[3/3] Removing installation directory...' -ForegroundColor Cyan
$InstallDir = Join-Path $env:ProgramFiles 'MSI-Toolkit'
Set-Location $env:TEMP
if (Test-Path -LiteralPath $InstallDir) {
    Remove-Item -LiteralPath $InstallDir -Recurse -Force -ErrorAction SilentlyContinue
}

if ($PurgeConfig) {
    $DataDir = Join-Path $env:LOCALAPPDATA 'MSI-Toolkit'
    if (Test-Path -LiteralPath $DataDir) {
        Remove-Item -LiteralPath $DataDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Write-Host 'MSI-Toolkit uninstalled cleanly. System drivers and msiapcfg.dll were untouched.' -ForegroundColor Green
