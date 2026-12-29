# 智特 VM 一键编译（gnu 工具链，自带 mingw 组件，无需外部 MinGW / MSVC）
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot
cargo +stable-x86_64-pc-windows-gnu build --release
$exe = "target\x86_64-pc-windows-gnu\release\ztvm-gui.exe"
if (-not (Test-Path $exe)) { throw "编译失败，未找到 $exe" }
$ver = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$date = Get-Date -Format "yyyyMMdd"
$dest = "build\ZtVM-$ver-$date"
New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item $exe "$dest\ZtVM.exe" -Force
robocopy engine "$dest\engine" /E /NFL /NDL /NJH /NJS /NP | Out-Null
Copy-Item "docs\使用说明.md","docs\引擎许可说明.md" $dest -Force
Write-Host "已生成便携版：$dest"
