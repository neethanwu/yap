# yap installer for Windows:  irm https://raw.githubusercontent.com/neethanwu/yap/main/install.ps1 | iex
$ErrorActionPreference = "Stop"
$repo = if ($env:YAP_REPO) { $env:YAP_REPO } else { "neethanwu/yap" }
$dir = Join-Path $HOME ".yap\bin"
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$exe = Join-Path $dir "yap.exe"
Write-Host "Installing yap..." -ForegroundColor White
Invoke-WebRequest "https://github.com/$repo/releases/latest/download/yap-windows-x64.exe" -OutFile $exe
$path = [Environment]::GetEnvironmentVariable("Path", "User")
if ($path -notlike "*$dir*") { [Environment]::SetEnvironmentVariable("Path", "$dir;$path", "User"); $env:Path = "$dir;$env:Path" }
& $exe setup
Write-Host "`nDone. Run 'yap' any time to open settings. Restart your agent to give it a voice."
