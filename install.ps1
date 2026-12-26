# Build the programs, then use the same per-user installer as a release.
# -Built reuses the executables in target\release.
param([switch] $Built)

$ErrorActionPreference = 'Stop'
if ($env:TSUTA_HOME -or $env:TRELLIS_HOME -or $env:TRELLIS_TEST_PIPE) {
    throw 'Install from a new terminal outside the trial environment.'
}
if (!$Built) {
    # One command for both would put the document readers of Trellis into Tsuta Win, too.
    foreach ($program in 'tsuta-win', 'tsuta-trellis', 'tsuta-tools') {
        cargo build --release --locked -p $program --target-dir (Join-Path $PSScriptRoot 'target') --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml')
        if ($LASTEXITCODE -ne 0) { throw 'The build failed.' }
    }
}

& (Join-Path $PSScriptRoot 'installer\pack.ps1')
$setup = Join-Path $PSScriptRoot 'dist\Tsuta-Win-Setup.exe'
$process = Start-Process -FilePath $setup -PassThru
# The installer may start either program. Only wait for the installer itself.
$process.WaitForExit()
if ($process.ExitCode -ne 0) { throw "Setup ended with code $($process.ExitCode)." }
