[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$target = "x86_64-pc-windows-msvc"
$previousEncoding = [Console]::OutputEncoding
Push-Location $root
try {
    [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
    $messages = & cargo build --locked --release --target $target -p unplot-gui --bin Unplot --message-format=json-render-diagnostics
    if ($LASTEXITCODE -ne 0) { throw "Не удалось собрать Unplot.exe" }
    $artifact = $messages | ForEach-Object { ConvertFrom-Json $_ } |
        Where-Object { $_.reason -eq "compiler-artifact" -and $_.target.name -ceq "Unplot" -and $_.executable } |
        Select-Object -Last 1
    if (!$artifact) { throw "Cargo не сообщил путь к Unplot.exe" }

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
    if ($dumpbin) {
        $imports = & $dumpbin /nologo /dependents $artifact.executable
    } elseif ($readobj) {
        $imports = & $readobj --coff-imports $artifact.executable
    } else {
        throw "Для проверки библиотек нужны dumpbin из Visual Studio или llvm-readobj"
    }
    if ($LASTEXITCODE -ne 0) { throw "Не удалось прочитать зависимости Unplot.exe" }
    if (!($imports -match '(?i)\.dll\s*$')) { throw "В таблице импорта не найдены библиотеки" }
    $dynamic = $imports | Where-Object { $_ -match '^\s*(?:Name:\s*)?(vcruntime|msvcp|msvcr\d|concrt|vcomp|ucrtbase|api-ms-win-crt-).*\.dll\s*$' }
    if ($dynamic) { throw "Требуются внешние библиотеки CRT: $($dynamic -join ', ')" }

    $dir = New-Item -ItemType Directory -Force -Path (Join-Path $root "dist\windows")
    $exe = Join-Path $dir.FullName "Unplot.exe"
    Copy-Item -LiteralPath $artifact.executable -Destination $exe -Force
    Write-Host "Готово: $exe ($((Get-Item -LiteralPath $exe).Length) байт)"
} finally {
    [Console]::OutputEncoding = $previousEncoding
    Pop-Location
}
