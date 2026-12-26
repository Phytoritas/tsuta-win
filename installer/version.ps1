# One version for the programs, the tag, the installer and the release notes.
$manifest = Get-Content -LiteralPath (Join-Path (Split-Path $PSScriptRoot) 'Cargo.toml') -Raw
$package = [regex]::Match($manifest, '(?ms)^\[workspace\.package\]\s*(.*?)(?=^\[|\z)').Groups[1].Value
$version = [regex]::Match($package, '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"').Groups[1].Value
if (!$version) { throw 'Expected a release version in [workspace.package].' }
$version
