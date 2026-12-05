[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$target = "x86_64-pc-windows-msvc"
$previousEncoding = [Console]::OutputEncoding
$work = $null
Push-Location $root
try {
    [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
    $messages = & cargo build --locked --release --target $target -p unplot-gui -p replot-gui --bins --message-format=json-render-diagnostics
    if ($LASTEXITCODE -ne 0) { throw "Не удалось собрать Unplot и Replot" }
    $artifacts = $messages | ForEach-Object { ConvertFrom-Json $_ } |
        Where-Object { $_.reason -eq "compiler-artifact" -and $_.executable }

    # Inspect imports and delay imports from the linked PE, before publishing it.
    $dumpbin = (Get-Command dumpbin.exe -ErrorAction SilentlyContinue).Source
    $readobj = (Get-Command llvm-readobj -ErrorAction SilentlyContinue).Source
    if (!$dumpbin -and !$readobj -and ${env:ProgramFiles(x86)}) {
        $finder = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
        if (Test-Path -LiteralPath $finder) {
            $dumpbin = & $finder -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' |
                Select-Object -Last 1
        }
    }
    if (!$dumpbin -and !$readobj) {
        throw "Для проверки библиотек нужны dumpbin из Visual Studio или llvm-readobj"
    }
    $dir = (New-Item -ItemType Directory -Force -Path (Join-Path $root "dist/windows")).FullName
    $work = (New-Item -ItemType Directory -Path (Join-Path $dir ([Guid]::NewGuid().ToString()))).FullName
    $targets = [ordered]@{ "Unplot" = "Unplot.exe"; "replot-gui" = "Replot.exe" }
    foreach ($targetName in $targets.Keys) {
        $name = $targets[$targetName]
        $binary = ($artifacts | Where-Object { $_.target.name -ceq $targetName }).executable
        if (!$binary) { throw "Cargo не сообщил путь к $name" }
        if ($dumpbin) {
            $imports = & $dumpbin /nologo /dependents $binary
        } else {
            $imports = & $readobj --coff-imports $binary
        }
        if ($LASTEXITCODE -ne 0 -or !($imports -match '(?i)\.dll\s*$')) {
            throw "Не удалось прочитать таблицу импорта $name"
        }
        $dynamic = $imports | Where-Object { $_ -match '^\s*(?:Name:\s*)?(vcruntime|msvcp|msvcr\d|concrt|vcomp|ucrtbase|api-ms-win-crt-).*\.dll\s*$' }
        if ($dynamic) { throw "Для $name нужны внешние библиотеки CRT: $($dynamic -join ', ')" }
        Copy-Item -LiteralPath $binary -Destination (Join-Path $work $name)
    }

    $archive = "Unplot-windows.zip"
    $licenses = (New-Item -ItemType Directory -Path (Join-Path $work "licenses")).FullName
    Copy-Item -LiteralPath "LICENSE" -Destination (Join-Path $licenses "LICENSE.txt")
    Copy-Item -LiteralPath "replot/fonts/LICENSE" -Destination (Join-Path $licenses "Liberation-LICENSE.txt")
    $files = @($targets.Values | ForEach-Object { Join-Path $work $_ })
    Compress-Archive -LiteralPath ($files + $licenses) -DestinationPath (Join-Path $work $archive)

    # Keep the two executables and archive from the same build on replacement.
    $names = @("Unplot.exe", "Replot.exe", $archive)
    $published = @()
    $mutex = [Threading.Mutex]::new($false, "Unplot.Windows.Package")
    try {
        try { [void]$mutex.WaitOne() } catch [Threading.AbandonedMutexException] {}
        try {
            foreach ($name in $names) {
                $dest = Join-Path $dir $name
                $src = Join-Path $work $name
                if ([IO.File]::Exists($dest)) {
                    [IO.File]::Replace($src, $dest, (Join-Path $work "$name.bak"))
                } else {
                    [IO.File]::Move($src, $dest)
                }
                $published += $name
            }
        } catch {
            foreach ($name in $published) {
                $dest = Join-Path $dir $name
                $backup = Join-Path $work "$name.bak"
                if ([IO.File]::Exists($backup)) { [IO.File]::Copy($backup, $dest, $true) }
                else { [IO.File]::Delete($dest) }
            }
            throw
        } finally { $mutex.ReleaseMutex() }
    } finally { $mutex.Dispose() }
    foreach ($name in $names) {
        $file = Get-Item -LiteralPath (Join-Path $dir $name)
        Write-Host "Готово: $($file.FullName) ($($file.Length) байт)"
    }
} finally {
    if ($work) { Remove-Item -Recurse -Force -LiteralPath $work }
    [Console]::OutputEncoding = $previousEncoding
    Pop-Location
}
