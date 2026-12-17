#!/usr/bin/env pwsh
#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+-[0-9]+\z')][string]$Version,
    [Parameter(Mandatory)][string]$GuiExe,
    [Parameter(Mandatory)][string]$ConsoleExe,
    [Parameter(Mandatory)][string]$MemoryExe,
    [Parameter(Mandatory)][string]$OutDir
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$files = [ordered]@{
    'squirreldisk.exe' = $GuiExe
    'squirreldisk.com' = $ConsoleExe
    'memory-mcp.exe' = $MemoryExe
    'LICENSE-Ferrotop' = Join-Path $repo 'crates/ferrotop-sys/LICENSE'
    'README.md' = Join-Path $repo 'README.md'
    'LICENSE' = Join-Path $repo 'LICENSE'
}
foreach ($name in @($files.Keys)) {
    $item = Get-Item -LiteralPath $files[$name]
    if ($item.PSIsContainer -or $item.PSProvider.Name -ne 'FileSystem') { throw "无效文件：$name" }
    $files[$name] = $item.FullName
}
$output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
[System.IO.Directory]::CreateDirectory($output) | Out-Null
$zipName = "OsMCP-$Version-Windows-x64.zip"
$zipPath = Join-Path $output $zipName
$tempPath = Join-Path $output ([guid]::NewGuid().ToString() + '.tmp')
try {
    $archive = [System.IO.Compression.ZipFile]::Open($tempPath, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($name in $files.Keys) {
            [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $files[$name], $name) | Out-Null
        }
        $entry = $archive.CreateEntry('portable/README.txt')
        $writer = [System.IO.StreamWriter]::new($entry.Open(), [System.Text.UTF8Encoding]::new($false))
        try { $writer.WriteLine('此目录保存本地配置与缓存，可能包含隐私信息。分享或备份前请检查内容。') }
        finally { $writer.Dispose() }
    } finally { $archive.Dispose() }
    $check = [System.IO.Compression.ZipFile]::OpenRead($tempPath)
    try {
        $expected = @($files.Keys) + 'portable/README.txt'
        $actual = @($check.Entries | ForEach-Object FullName)
        if ($actual.Count -ne $expected.Count -or @(Compare-Object $expected $actual -CaseSensitive).Count) {
            throw 'ZIP 文件列表不符合预期。'
        }
        foreach ($entry in $check.Entries) {
            $stream = $entry.Open()
            try { $stream.CopyTo([System.IO.Stream]::Null) } finally { $stream.Dispose() }
        }
    } finally { $check.Dispose() }
    [System.IO.File]::Move($tempPath, $zipPath, $true)
    $hash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    [System.IO.File]::WriteAllText("$zipPath.sha256", "$hash  $zipName`n", [System.Text.Encoding]::ASCII)
    Write-Output "已生成 $zipPath 和 $zipPath.sha256"
} finally {
    if ([System.IO.File]::Exists($tempPath)) { [System.IO.File]::Delete($tempPath) }
}
