# Build with cargo first. All three programs and their licenses travel together.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = Split-Path $PSScriptRoot
$version = & (Join-Path $PSScriptRoot 'version.ps1')
$dist = Join-Path $root 'dist'
$release = Join-Path $root 'target\release'
$programs = 'tsuta-win.exe', 'tsuta-trellis.exe', 'tsuta-tools.exe'
foreach ($name in $programs) {
    if ((Get-Item -LiteralPath (Join-Path $release $name)).VersionInfo.ProductVersion -cne $version) {
        throw "Rebuild $name for version $version."
    }
}
# Built in one command with Trellis, Tsuta Win gets the document readers of Trellis and 30 MB more.
if ((Get-Item -LiteralPath (Join-Path $release 'tsuta-win.exe')).Length -gt 36MB) {
    throw 'Build tsuta-win in a command of its own.'
}

$inno = '7.1.1'
$known = '116CC1548C861F2F9BB9AEF9B3017ED834E49804B6435853A8B6BA2E8F76BA67'
$tool = Join-Path $root "target\inno-setup-$inno"
$compiler = Join-Path $tool 'tools\ISCC.exe'
if (!(Test-Path -LiteralPath $compiler)) {
    $archive = "$tool.zip"
    Invoke-WebRequest "https://api.nuget.org/v3-flatcontainer/tools.innosetup/$inno/tools.innosetup.$inno.nupkg" -UseBasicParsing -OutFile $archive
    if ((Get-FileHash -LiteralPath $archive).Hash -ne $known) { throw "Unexpected download of Inno Setup $inno." }
    Expand-Archive -LiteralPath $archive -DestinationPath $tool -Force
}

[void] [IO.Directory]::CreateDirectory($dist)
$winHash = (Get-FileHash -LiteralPath (Join-Path $release 'tsuta-win.exe')).Hash
$toolsHash = (Get-FileHash -LiteralPath (Join-Path $release 'tsuta-tools.exe')).Hash
$bundle = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::ASCII.GetBytes($winHash + $toolsHash)))
& $compiler /Q "/DVersion=$version" "/DBundle=$bundle" "/DWinHash=$winHash" "/DToolsHash=$toolsHash" (Join-Path $PSScriptRoot 'components.iss')
if ($LASTEXITCODE -ne 0) { throw 'The optional Windows components were not built.' }
& $compiler /Q "/DVersion=$version" (Join-Path $PSScriptRoot 'tsuta-win.iss')
if ($LASTEXITCODE -ne 0) { throw 'The installer was not built.' }

# Include only the named files, even when an older build left other files in dist.
Add-Type -AssemblyName System.IO.Compression.FileSystem
$setup = Join-Path $dist 'Tsuta-Win-Setup.exe'
$portable = Join-Path $dist 'Tsuta-Win-Portable.zip'
$stream = [IO.File]::Create($portable)
try {
    $zip = [IO.Compression.ZipArchive]::new($stream, 'Create')
    try {
        function Add-File([string] $File, [string] $Name) {
            [void] [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $File, "Tsuta Win/$Name")
        }
        foreach ($name in $programs) { Add-File (Join-Path $release $name) $name }
        Add-File (Join-Path $release 'tsuta-components.exe') 'tsuta-components.exe'
        Add-File (Join-Path $root 'LICENSE') 'LICENSE.txt'
        Add-File (Join-Path $root 'THIRD-PARTY-LICENSES.md') 'THIRD-PARTY-LICENSES.md'
        foreach ($font in Get-ChildItem -LiteralPath (Join-Path $root 'crates\win\assets') -Filter '*-OFL.txt' -File) {
            Add-File $font.FullName "licenses/$($font.Name)"
        }
    } finally { $zip.Dispose() }
} finally { $stream.Dispose() }

$checksums = Join-Path $dist 'SHA256SUMS.txt'
$sums = $portable, $setup | ForEach-Object {
    '{0}  {1}' -f (Get-FileHash -LiteralPath $_ -Algorithm SHA256).Hash.ToLowerInvariant(), (Split-Path -Leaf $_)
}
Set-Content -LiteralPath $checksums -Value $sums -Encoding ascii
Get-Item -LiteralPath $setup, $portable, $checksums | Select-Object Name, Length
