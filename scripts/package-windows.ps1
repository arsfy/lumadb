# Builds the Windows installer and a zip of LumaDB into dist\.
# Needs Inno Setup (iscc.exe) on PATH for the installer. The icon is the committed
# packaging\windows\lumadb.ico (generated from assets\icon.png).
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value
$numericVersion = ($version -split '-')[0]
cargo build --locked --release -p lumadb
if ($LASTEXITCODE -ne 0) { throw "Build failed" }
New-Item -ItemType Directory -Force dist | Out-Null
$exe = Resolve-Path "target\release\lumadb.exe"

Compress-Archive -Force -Path $exe.Path, "assets\THIRD-PARTY-NOTICES.txt" -DestinationPath "dist\LumaDB-$version-windows-x86_64.zip"

$compiler = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (!$compiler) { $compiler = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" }
if (Test-Path $compiler) {
    $source = $exe.Path
    $output = (Resolve-Path dist).Path
    & $compiler "/DVersion=$version" "/DNumericVersion=$numericVersion" "/DSource=$source" "/DOutput=$output" packaging\windows\lumadb.iss
    if ($LASTEXITCODE -ne 0) { throw "Installer build failed" }
} else {
    if ($env:GITHUB_ACTIONS) { throw "Inno Setup 6 is required for release builds" }
    Write-Warning "iscc (Inno Setup) not found; only the zip was built"
}
Get-ChildItem dist
