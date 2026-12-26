# Build both engines with one driver. Only the generated table is searched.
param(
    [string]$Before = 'b7c7cfc',
    [int[]]$Entries = @(1000000, 3000000, 10000000),
    [string]$Output = 'target/index-comparison'
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Use the hosted Windows runner for this comparison'
}
Push-Location (Join-Path $PSScriptRoot '../../..')
$savedTarget = $env:CARGO_TARGET_DIR
try {
    $results = New-Item -ItemType Directory -Path $Output
    $private = Join-Path $env:RUNNER_TEMP ([guid]::NewGuid().ToString())
    [void](New-Item -ItemType Directory -Path $private)
    $source = Join-Path $private 'before'
    $archive = Join-Path $private 'before.zip'
    git archive --format=zip --output=$archive $Before Cargo.toml Cargo.lock crates/index crates/words
    if ($LASTEXITCODE -ne 0) { throw 'The reference revision must be in the checkout (fetch-depth 0)' }
    Expand-Archive -LiteralPath $archive -DestinationPath $source
    Copy-Item -LiteralPath 'crates/index/examples/measure_index.rs' -Destination (Join-Path $source 'crates/index/examples')
    $rows = foreach ($state in 'before', 'after') {
        $root = if ($state -eq 'before') { $source } else { (Get-Location).Path }
        $manifest = Join-Path $root 'Cargo.toml'
        $env:CARGO_TARGET_DIR = Join-Path $private "$state-target"
        foreach ($count in $Entries) {
            $log = Join-Path $results.FullName "$state-$count.txt"
            $lines = cargo run --manifest-path $manifest --release --package tsuta-index --example measure_index -- --entries $count
            if ($LASTEXITCODE -ne 0) { throw "Measurement failed ($state, $count)" }
            $lines | Set-Content -LiteralPath $log -Encoding utf8
            $full = $lines | Where-Object { $_ -match '^all\s+' }
            $pattern = '^all\s+(\d+) questions,\s+(\d+) hits.*?%: ([\d.]+) / ([\d.]+) / ([\d.]+) / ([\d.]+)'
            if ($full -notmatch $pattern) { throw "Missing percentiles ($state, $count)" }
            Write-Host "$state $count $full"
            [pscustomobject]@{
                Engine = $state
                Entries = $count
                Queries = [int]$Matches[1]
                MeanHits = [int]$Matches[2]
                P50ms = [double]$Matches[3]
                P95ms = [double]$Matches[4]
                P99ms = [double]$Matches[5]
                MaxMs = [double]$Matches[6]
            }
        }
    }
    $rows | Export-Csv -LiteralPath (Join-Path $results.FullName 'summary.csv') -NoTypeInformation
    foreach ($count in $Entries) {
        $old, $new = $rows | Where-Object Entries -EQ $count
        if ($old.MeanHits -ne $new.MeanHits -or $old.Queries -ne $new.Queries) {
            throw "Different query or hit counts for $count"
        }
    }
} finally {
    $env:CARGO_TARGET_DIR = $savedTarget
    Pop-Location
}
