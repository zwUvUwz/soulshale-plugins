<#
.SYNOPSIS
    Builds Soulshale native Rust community plugins and optionally installs
    {plugin.toml, <lib>.dll} into a target plugins directory without overwriting
    existing configs, language files, or databases.

.EXAMPLE
    .\scripts\build_all.ps1
    .\scripts\build_all.ps1 -Plugins chunkforge,permcore -TargetDir "C:\soulshale\plugins"
    .\scripts\build_all.ps1 -Profile debug -Plugins mcmmo-stats
#>
param(
    [string[]]$Plugins = @(),
    [string]$TargetDir = "",
    [ValidateSet("release", "debug")]
    [string]$Profile = "release"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$workspaceRoot = Split-Path -Parent $PSScriptRoot
Push-Location $workspaceRoot
try {
    $cargoArgs = @("build")
    if ($Profile -eq "release") {
        $cargoArgs += "--release"
    }
    if ($Plugins.Count -eq 0) {
        $cargoArgs += "--workspace"
        $installList = Get-ChildItem -LiteralPath (Join-Path $workspaceRoot "plugins") -Directory |
            Sort-Object Name | Select-Object -ExpandProperty Name
    } else {
        foreach ($p in $Plugins) {
            $cargoArgs += @("-p", $p)
        }
        $installList = $Plugins
    }

    Write-Host "[build_all] cargo $($cargoArgs -join ' ')" -ForegroundColor Cyan
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    if ($TargetDir -ne "") {
        $resolvedTarget = [System.IO.Path]::GetFullPath($TargetDir)
        $binDir = Join-Path $workspaceRoot (Join-Path "target" $Profile)
        foreach ($p in $installList) {
            $manifestSrc = Join-Path $workspaceRoot (Join-Path "plugins\$p" "plugin.toml")
            $libName = "$($p.Replace('-', '_')).dll"
            $libSrc = Join-Path $binDir $libName
            if (-not (Test-Path $manifestSrc)) { throw "Missing manifest: $manifestSrc" }
            if (-not (Test-Path $libSrc)) { throw "Missing built library: $libSrc" }

            $destDir = Join-Path $resolvedTarget $p
            New-Item -ItemType Directory -Path $destDir -Force | Out-Null
            Copy-Item -LiteralPath $manifestSrc -Destination (Join-Path $destDir "plugin.toml") -Force
            Copy-Item -LiteralPath $libSrc -Destination (Join-Path $destDir $libName) -Force
            Write-Host "[build_all] Installed $p -> $destDir" -ForegroundColor Green
        }
    }
}
finally {
    Pop-Location
}
