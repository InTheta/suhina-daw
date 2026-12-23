# Copyright (C) 2026 The Suhina contributors
# SPDX-License-Identifier: GPL-3.0-or-later
# Install a staged package at the existing endpoint. Never terminate stdio clients.
[CmdletBinding(DefaultParameterSetName="All")]
param(
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][string]$Staging,
    [Parameter(ParameterSetName="CLI")][switch]$CliOnly,
    [Parameter(ParameterSetName="Runtime")][switch]$RuntimeOnly
)
$ErrorActionPreference = 'Stop'
$root = (Get-Item -LiteralPath $Package).FullName
$stage = (Get-Item -LiteralPath $Staging).FullName
if ($stage -eq $root) { throw 'Use a separate staging folder' }
$names = @('suhina-cli.exe')
if ($RuntimeOnly) {
    $names = @('pressure-runtime.exe')
} elseif (!$CliOnly) {
    $names += @('pressure-runtime.exe','suhina-plugin-host.exe','suhina-lua-runner.exe','Pressure.exe')
    if (Get-Process -Name Pressure -ErrorAction SilentlyContinue | Where-Object Path -eq (Join-Path $root 'Pressure.exe')) {
        throw 'Save projects and exit the editor before a full update. Leave MCP clients running.'
    }
}
$backup = Join-Path (Split-Path -Parent $root) ('rollback-studio-' + [guid]::NewGuid().ToString('N'))
$pending = Join-Path $backup 'staging'
New-Item -ItemType Directory -Path $pending | Out-Null
foreach ($name in $names) {
    $source = Join-Path $stage $name
    $copy = Join-Path $pending $name
    if (!(Test-Path -LiteralPath (Join-Path $root $name) -PathType Leaf)) {throw "Missing installed $name"}
    Copy-Item -LiteralPath $source -Destination $copy
    if ((Get-FileHash -LiteralPath $source).Hash -ne (Get-FileHash -LiteralPath $copy).Hash) {
        throw "Staging mismatch for $name"
    }
}
$changed = @()
try {
    foreach ($name in $names) {
        $dest = Join-Path $root $name
        $copy = Join-Path $pending $name
        $hash = (Get-FileHash -LiteralPath $copy).Hash
        if ((Get-FileHash -LiteralPath $dest).Hash -eq $hash) {continue}
        if ($name -eq 'suhina-cli.exe') {
            # Windows changes the process image path when the running file moves.
            # Retain only exact process lifetimes, never a general trust rule for backups.
            $clients = @(Get-Process -Name suhina-cli -ErrorAction SilentlyContinue | ForEach-Object {
                if ($_.Path -eq $dest -and !$_.HasExited) { "$($_.Id) $($_.StartTime.ToFileTimeUtc())" }
            })
            if ($clients.Count) {
                $id = (Split-Path -Leaf $backup).Substring('rollback-studio-'.Length)
                [IO.File]::WriteAllLines((Join-Path $root ".clients-$id"), [string[]]$clients)
            }
        }
        [IO.File]::Move($dest, (Join-Path $backup $name))
        $changed = @($name) + $changed
        [IO.File]::Move($copy, $dest)
        if ((Get-FileHash -LiteralPath $dest).Hash -ne $hash) {throw "Installation mismatch for $name"}
    }
} catch {
    foreach ($name in $changed) {
        $dest = Join-Path $root $name
        if (Test-Path -LiteralPath $dest) { [IO.File]::Move($dest, (Join-Path $pending $name)) }
        [IO.File]::Move((Join-Path $backup $name), $dest)
    }
    throw
}
[pscustomobject]@{Backup=$backup; Replaced=$changed -join ', '; Package=$root}
