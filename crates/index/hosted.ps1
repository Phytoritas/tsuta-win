# Called by scripts/test-takeover.ps1 while the protected reader is running.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Only for a disposable hosted Windows runner'
}
$temp = $env:TEMP
$tmp = $env:TMP
Push-Location (Join-Path $PSScriptRoot '../..')
try {
    # The marker and the protected profile must be on the very same volume.
    $env:TEMP = Join-Path $env:LOCALAPPDATA 'Temp'
    $env:TMP = $env:TEMP
    cargo test --release --package tsuta-index --lib --locked -- tables::tests::hosted_reader --exact --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw 'The protected reader check failed' }
    cargo test --release --package tsuta-index --lib --locked -- tests::the_journal_spares_quiet_folders --exact
    if ($LASTEXITCODE -ne 0) { throw 'Saved journal catch-up failed' }
    cargo test --release --package tsuta-index --lib --locked -- tests::a_folder_search_uses_the_shared_index --exact
    if ($LASTEXITCODE -ne 0) { throw 'Trellis pipe check failed' }
} finally {
    $env:TEMP = $temp
    $env:TMP = $tmp
    Pop-Location
}
