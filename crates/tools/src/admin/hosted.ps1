# Run only on an elevated, disposable Windows Actions image. The executable is
# the test target from cargo test -p tsuta-tools --no-run, not the installed app.
param(
    [Parameter(Mandatory)][string]$Tests,
    [string]$Tools
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_OS -ne 'Windows' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'These checks require an isolated GitHub-hosted Windows runner.'
}
$Tests = (Resolve-Path -LiteralPath $Tests).Path
$token = [guid]::NewGuid().ToString('N')
$work = Join-Path $env:RUNNER_TEMP "TsutaAdmin-$token"
New-Item -ItemType Directory -Path $work | Out-Null
$key = "HKCU\Software\Tsuta Test\Tools-$token"
$hive = Join-Path $work 'Test.hiv'
$archive = Join-Path $work 'Event.evtx'
$disk = Join-Path $work 'Test.vhdx'
$script = Join-Path $work 'Create.txt'
$import = Join-Path $work 'Import.reg'
$export = Join-Path $work 'Export.reg'
function Invoke-AdminCheck([string]$TestName) {
    $output = & $Tests --exact $TestName --ignored --nocapture
    $output | Write-Host
    if ($LASTEXITCODE -ne 0 -or !($output -match '1 passed')) {throw "Failed $TestName"}
}
function Invoke-RegistryTool([string[]]$Arguments) {
    $p = [Diagnostics.ProcessStartInfo]::new($Tools)
    $p.UseShellExecute = $false
    $p.CreateNoWindow = $true
    foreach ($arg in $Arguments) { $p.ArgumentList.Add($arg) }
    $run = [Diagnostics.Process]::Start($p)
    try {
        if (!$run.WaitForExit(30000)) { $run.Kill(); throw 'Registry command timed out.' }
        if ($run.ExitCode) { throw 'Registry command returned an error.' }
    } finally { $run.Dispose() }
}
try {
    Invoke-AdminCheck 'admin::render_four_tools'
    $env:TSUTA_ADMIN_ARCHIVE = $archive
    Invoke-AdminCheck 'events::log::tests::page_system_events'
    Invoke-AdminCheck 'devices::setup::tests::enumerate_and_reopen'
    Invoke-AdminCheck 'disks::storage::tests::storage_inventory'
    $native = Join-Path $env:SystemRoot 'System32\reg.exe'
    & $native add $key /v TestValue /t REG_SZ /d Example /f | Out-Null
    if ($LASTEXITCODE) {throw 'Creating a test key failed.'}
    try {
        if ($Tools) {
            $full = $key.Replace('HKCU\', 'HKEY_CURRENT_USER\')
            @('Windows Registry Editor Version 5.00', '', "[$full]", '"Sample"=dword:12345678','') |
                Set-Content -LiteralPath $import -Encoding Unicode
            Invoke-RegistryTool @('registry','/s',$import)
            Invoke-RegistryTool @('registry','/e',$export,$full)
            if (!(Select-String -LiteralPath $export -SimpleMatch '"Sample"=dword:12345678')) {throw 'Registry round trip failed.'}
        }
        & $native save $key $hive | Out-Null
        if ($LASTEXITCODE) {throw 'Preparing the test hive failed.'}
        $env:TSUTA_ADMIN_HIVE = $hive
        Invoke-AdminCheck 'registry::tests::hosted_hive'
    } finally {
        $env:TSUTA_ADMIN_HIVE = $null
        & $native delete $key /f | Out-Null
    }
    @(
        ('create vdisk file="{0}" maximum=256 type=expandable' -f $disk)
        ('select vdisk file="{0}"' -f $disk)
        'attach vdisk'
    ) | Set-Content -LiteralPath $script -Encoding ASCII
    & (Join-Path $env:SystemRoot 'System32\diskpart.exe') /s $script | Out-Null
    if ($LASTEXITCODE) {throw 'Could not attach the disposable disk.'}
    $image = Get-DiskImage -ImagePath $disk
    $target = @($image | Get-Disk)
    if ($target.Count -ne 1 -or !$image.Attached -or $target[0].IsBoot -or $target[0].IsSystem -or
        $target[0].Size -ne 256MB -or $target[0].PartitionStyle -ne 'RAW' -or !$target[0].UniqueId) {
        throw 'The disposable disk was not identified unambiguously.'
    }
    $env:TSUTA_ADMIN_VHD = [string]$target[0].Number
    $env:TSUTA_ADMIN_DISK_ID = [string]$target[0].UniqueId
    Invoke-AdminCheck 'disks::storage::tests::hosted_disk'
} finally {
    $env:TSUTA_ADMIN_ARCHIVE = $null
    $env:TSUTA_ADMIN_VHD = $null
    $env:TSUTA_ADMIN_DISK_ID = $null
    if ((Test-Path -LiteralPath $disk) -and (Get-DiskImage -ImagePath $disk).Attached) {
        Dismount-DiskImage -ImagePath $disk | Out-Null
    }
    foreach ($file in @($archive,$hive,$disk,$script,$import,$export)) {
        if (Test-Path -LiteralPath $file) {Remove-Item -LiteralPath $file}
    }
    if (!(Get-ChildItem -LiteralPath $work)) {Remove-Item -LiteralPath $work}
}
