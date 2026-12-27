# Writes the text of a release, the part of CHANGELOG.md about the current version and how to get the files.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$version = & (Join-Path $PSScriptRoot 'version.ps1')
$changes = Get-Content -Raw (Join-Path $root 'CHANGELOG.md')
$part = [regex]::Match($changes, "(?ms)^## $([regex]::Escape($version))\s*(.*?)\s*(?=^## |\z)").Groups[1].Value
if (-not $part) { throw "CHANGELOG.md says nothing about version $version." }

@"
$part

### Download

| File | |
| --- | --- |
| **Tsuta-Win-Setup.exe** | Installs Tsuta Win, Tsuta Trellis and the eight tools for your account. Upgrades Trellis 0.1.x in place. |
| **Tsuta-Win-Portable.zip** | Extract the whole folder and keep its files together. Open tsuta-win.exe. |

For Windows 11 on x64. The files have no code signature yet. Windows may show a warning when you open them.

SHA256SUMS.txt holds the checksums. The [GitHub CLI](https://cli.github.com) can confirm that a file was built from this repository.

~~~
gh attestation verify Tsuta-Win-Setup.exe --repo Phytoritas/tsuta-win
~~~
"@
