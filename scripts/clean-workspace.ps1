#Requires -Version 5.1
<#
.SYNOPSIS
    Audits and cleans workspace build caches & ad-hoc artifacts, sending removed
    items to the Windows Recycle Bin by default so nothing is lost accidentally.

.DESCRIPTION
    Modes:
      - Smart  (default): removes target\*\incremental and stray ad-hoc entries
                          under target\, and enforces -BudgetGB (default 4 GiB)
                          on Cargo profile caches while keeping warm builds under
                          budget. Preserves dist\, target\diagnostics\, and
                          target\ChineseSimplified-6.7.3.isl.
      - All             : removes all Cargo profile caches (debug/release/doc)
                          and stray target\ entries. Still preserves dist\ and
                          target\diagnostics\ unless opted in.
      - Status          : read-only disk usage report of the workspace.

.EXAMPLE
    .\scripts\clean-workspace.ps1
    .\scripts\clean-workspace.ps1 -Mode Status
    .\scripts\clean-workspace.ps1 -Mode All
    .\scripts\clean-workspace.ps1 -Mode All -Permanent
    .\scripts\clean-workspace.ps1 -DryRun
#>
[CmdletBinding()]
param(
    [ValidateSet('Smart', 'All', 'Status')]
    [string]$Mode = 'Smart',

    [ValidateRange(0.5, 100.0)]
    [double]$BudgetGB = 4.0,

    [switch]$IncludeDiagnostics,
    [switch]$IncludeDist,
    [switch]$Permanent,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path -LiteralPath (Split-Path -Parent $PSScriptRoot)).Path
$TargetDir = Join-Path $Root 'target'
$DistDir = Join-Path $Root 'dist'

function Get-PathSizeBytes {
    param([Parameter(Mandatory)][string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { return [int64]0 }
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if ($null -eq $item) { return [int64]0 }
    if (-not $item.PSIsContainer) { return [int64]$item.Length }
    $sum = (Get-ChildItem -LiteralPath $Path -Recurse -Force -File -ErrorAction SilentlyContinue |
        Measure-Object -Property Length -Sum).Sum
    if ($null -eq $sum) { return [int64]0 }
    return [int64]$sum
}

function Format-Size {
    param([int64]$Bytes)
    if ($Bytes -ge 1GB) { return ('{0:N2} GiB' -f ($Bytes / 1GB)) }
    if ($Bytes -ge 1MB) { return ('{0:N2} MiB' -f ($Bytes / 1MB)) }
    if ($Bytes -ge 1KB) { return ('{0:N1} KiB' -f ($Bytes / 1KB)) }
    return "$Bytes B"
}

function Remove-WorkspacePath {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][string]$Reason
    )
    if (-not (Test-Path -LiteralPath $Path)) { return [int64]0 }
    $item = Get-Item -LiteralPath $Path -Force
    $bytes = Get-PathSizeBytes -Path $Path
    $rel = $Path
    if ($Path.StartsWith($Root + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
        $rel = $Path.Substring($Root.Length + 1)
    }

    if ($DryRun) {
        $action = if ($Permanent) { '[DRY-RUN delete]' } else { '[DRY-RUN recycle]' }
        Write-Host ("  {0,-18} {1,-36} {2,10}  ({3})" -f $action, $rel, (Format-Size $bytes), $Reason) -ForegroundColor Yellow
        return $bytes
    }

    try {
        if ($Permanent) {
            Remove-Item -LiteralPath $Path -Recurse -Force
            Write-Host ("  [deleted]          {0,-36} {1,10}  ({2})" -f $rel, (Format-Size $bytes), $Reason) -ForegroundColor Green
        } else {
            Add-Type -AssemblyName Microsoft.VisualBasic
            if ($item.PSIsContainer) {
                [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory(
                    $Path,
                    [Microsoft.VisualBasic.FileIO.UIOption]::OnlyErrorDialogs,
                    [Microsoft.VisualBasic.FileIO.RecycleOption]::SendToRecycleBin,
                    [Microsoft.VisualBasic.FileIO.UICancelOption]::ThrowException
                )
            } else {
                [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile(
                    $Path,
                    [Microsoft.VisualBasic.FileIO.UIOption]::OnlyErrorDialogs,
                    [Microsoft.VisualBasic.FileIO.RecycleOption]::SendToRecycleBin,
                    [Microsoft.VisualBasic.FileIO.UICancelOption]::ThrowException
                )
            }
            Write-Host ("  [recycled]         {0,-36} {1,10}  ({2})" -f $rel, (Format-Size $bytes), $Reason) -ForegroundColor Green
        }
        return $bytes
    } catch {
        Write-Warning "Failed to remove '$rel': $($_.Exception.Message)"
        return [int64]0
    }
}

function Show-WorkspaceSummary {
    param([string]$Heading)
    Write-Host "`n$Heading" -ForegroundColor Cyan
    $topRows = Get-ChildItem -LiteralPath $Root -Force | ForEach-Object {
        $bytes = Get-PathSizeBytes -Path $_.FullName
        [pscustomobject]@{
            Item = $_.Name
            Type = if ($_.PSIsContainer) { 'Dir' } else { 'File' }
            Size = Format-Size $bytes
            Bytes = $bytes
        }
    } | Sort-Object Bytes -Descending

    $totalBytes = ($topRows | Measure-Object -Property Bytes -Sum).Sum
    $topRows | Select-Object Item, Type, Size | Format-Table -AutoSize | Out-Host

    if (Test-Path -LiteralPath $TargetDir) {
        $targetChildren = Get-ChildItem -LiteralPath $TargetDir -Force | ForEach-Object {
            $bytes = Get-PathSizeBytes -Path $_.FullName
            [pscustomobject]@{
                'target/*' = $_.Name
                Type = if ($_.PSIsContainer) { 'Dir' } else { 'File' }
                Size = Format-Size $bytes
                Bytes = $bytes
            }
        } | Sort-Object Bytes -Descending
        if ($targetChildren) {
            Write-Host 'target\ breakdown:' -ForegroundColor DarkCyan
            $targetChildren | Select-Object 'target/*', Type, Size | Format-Table -AutoSize | Out-Host
        }
    }

    $driveName = (Split-Path -Qualifier $Root).TrimEnd(':')
    $drive = Get-PSDrive -Name $driveName -ErrorAction SilentlyContinue
    $freeInfo = if ($drive) { " | ${driveName}: free = $(Format-Size ([int64]$drive.Free))" } else { '' }
    Write-Host ("Workspace total: {0}{1}" -f (Format-Size ([int64]$totalBytes)), $freeInfo) -ForegroundColor Cyan
}

if ($Mode -eq 'Status') {
    Show-WorkspaceSummary -Heading 'Workspace disk usage (read-only)'
    exit 0
}

$standardProfiles = @('debug', 'release-diagnostics', 'doc', 'release')
$keepInSmart = @(
    'debug',
    'release',
    'release-diagnostics',
    'doc',
    'diagnostics',
    'ChineseSimplified-6.7.3.isl',
    '.rustc_info.json',
    'CACHEDIR.TAG'
)

$reclaimedBytes = [int64]0
$removedCount = 0

Write-Host ("Cleaning workspace ({0} mode, budget = {1:N1} GiB, target = {2})..." -f $Mode, $BudgetGB, $(if ($Permanent) { 'permanent delete' } else { 'Recycle Bin' })) -ForegroundColor Cyan

if (Test-Path -LiteralPath $TargetDir) {
    # 1. Remove stray ad-hoc files/folders placed directly inside target\
    foreach ($entry in (Get-ChildItem -LiteralPath $TargetDir -Force)) {
        if ($entry.Name -notin $keepInSmart) {
            $bytes = Remove-WorkspacePath -Path $entry.FullName -Reason 'stray ad-hoc target artifact'
            if ($bytes -gt 0 -or $DryRun -or -not (Test-Path -LiteralPath $entry.FullName)) {
                $reclaimedBytes += $bytes
                $removedCount++
            }
        }
    }

    if ($Mode -eq 'All') {
        foreach ($name in @('debug', 'release', 'release-diagnostics', 'doc', '.rustc_info.json', 'CACHEDIR.TAG')) {
            $p = Join-Path $TargetDir $name
            if (Test-Path -LiteralPath $p) {
                $bytes = Remove-WorkspacePath -Path $p -Reason 'Cargo build cache (-Mode All)'
                $reclaimedBytes += $bytes
                $removedCount++
            }
        }
    } else {
        # 2. Always prune non-empty Cargo incremental caches (primary bloat vector)
        foreach ($profile in $standardProfiles) {
            $incPath = Join-Path (Join-Path $TargetDir $profile) 'incremental'
            if ((Test-Path -LiteralPath $incPath) -and @(Get-ChildItem -LiteralPath $incPath -Force -ErrorAction SilentlyContinue).Count -gt 0) {
                $bytes = Remove-WorkspacePath -Path $incPath -Reason 'incremental cache'
                $reclaimedBytes += $bytes
                $removedCount++
            }
        }

        # 3. Enforce Cargo build-cache size budget (GiB)
        $budgetBytes = [int64]($BudgetGB * 1GB)
        $profileSizes = [ordered]@{}
        $cacheBytes = [int64]0
        foreach ($profile in $standardProfiles) {
            $p = Join-Path $TargetDir $profile
            if (Test-Path -LiteralPath $p) {
                $sz = Get-PathSizeBytes -Path $p
                if ($DryRun) {
                    $incPath = Join-Path $p 'incremental'
                    if (Test-Path -LiteralPath $incPath) {
                        $sz = [Math]::Max([int64]0, $sz - (Get-PathSizeBytes -Path $incPath))
                    }
                }
                $profileSizes[$profile] = $sz
                $cacheBytes += $sz
            }
        }

        if ($cacheBytes -gt $budgetBytes) {
            Write-Host ("  Cargo build cache ({0}) exceeds {1:N1} GiB budget; pruning profiles..." -f (Format-Size $cacheBytes), $BudgetGB) -ForegroundColor Yellow
            foreach ($profile in $standardProfiles) {
                if ($cacheBytes -le $budgetBytes) { break }
                if (-not $profileSizes.Contains($profile)) { continue }
                $p = Join-Path $TargetDir $profile
                $bytes = Remove-WorkspacePath -Path $p -Reason ("exceeds {0:N1} GiB cache budget" -f $BudgetGB)
                $cacheBytes = [Math]::Max([int64]0, $cacheBytes - $profileSizes[$profile])
                $reclaimedBytes += $bytes
                $removedCount++
            }
        }
    }

    if ($IncludeDiagnostics) {
        $diagPath = Join-Path $TargetDir 'diagnostics'
        if (Test-Path -LiteralPath $diagPath) {
            $bytes = Remove-WorkspacePath -Path $diagPath -Reason 'diagnostics (-IncludeDiagnostics)'
            $reclaimedBytes += $bytes
            $removedCount++
        }
    }
}

if ($IncludeDist -and (Test-Path -LiteralPath $DistDir)) {
    $bytes = Remove-WorkspacePath -Path $DistDir -Reason 'packaged dist (-IncludeDist)'
    $reclaimedBytes += $bytes
    $removedCount++
}

if ($removedCount -eq 0) {
    Write-Host '  Nothing to clean — workspace is already within budget.' -ForegroundColor Green
} else {
    $verb = if ($DryRun) { 'Would remove' } elseif ($Permanent) { 'Deleted' } else { 'Moved to Recycle Bin' }
    Write-Host ("`n{0}: {1} item(s), {2}" -f $verb, $removedCount, (Format-Size $reclaimedBytes)) -ForegroundColor Green
    if (-not $DryRun -and -not $Permanent -and $reclaimedBytes -ge 100MB) {
        Write-Host 'Note: items in the Recycle Bin still occupy disk space on this drive until emptied (or re-run with -Permanent).' -ForegroundColor DarkYellow
    }
}

Show-WorkspaceSummary -Heading $(if ($DryRun) { 'Current workspace usage (dry run)' } else { 'Workspace usage after cleanup' })
