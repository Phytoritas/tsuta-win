# Dot-sourced only by the disposable Windows desktop probe.
# Keep crash capture local to the two shell images. Restore per-image
# overrides even if the test fails midway through configuring the second one.
$dumpRoot = 'SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps'
$dumpSettings = @{}
$startedAt = Get-Date
function Enable-ShellDumps {
    if (!$Hosted -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_ACTIONS -ne 'true') {
        throw 'Crash capture is restricted to the hosted shell probe.'
    }
    foreach ($image in 'tsuta-win.exe','explorer.exe') {
        $path = "$dumpRoot\$image"
        $key = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($path,$true)
        $saved = @{ existed=[bool]$key; values=@{} }
        if (!$key) { $key = [Microsoft.Win32.Registry]::LocalMachine.CreateSubKey($path) }
        try {
            foreach ($name in 'DumpFolder','DumpType') {
                if ($name -in $key.GetValueNames()) {
                    $saved.values[$name] = @{
                        value=$key.GetValue($name,$null,[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
                        kind=$key.GetValueKind($name)
                    }
                }
            }
            $dumpSettings[$path] = $saved
            $key.SetValue('DumpType',1,[Microsoft.Win32.RegistryValueKind]::DWord)
            $key.SetValue('DumpFolder',$outDirectory,[Microsoft.Win32.RegistryValueKind]::ExpandString)
            Write-Host "LocalDumps $image type=$($key.GetValue('DumpType'))"
        } finally { $key.Dispose() }
    }
}
function Disable-ShellDumps {
    foreach ($path in $dumpSettings.Keys) {
        Invoke-Check 'restore crash capture' {
            $saved = $dumpSettings[$path]
            $key = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($path,$true)
            if (!$key) { return }
            try {
                foreach ($name in 'DumpFolder','DumpType') {
                    $old = $saved.values[$name]
                    if ($old) { $key.SetValue($name,$old.value,$old.kind) }
                    else { $key.DeleteValue($name,$false) }
                }
                $empty = !$key.ValueCount -and !$key.SubKeyCount
            } finally { $key.Dispose() }
            if (!$saved.existed -and $empty) {
                [Microsoft.Win32.Registry]::LocalMachine.DeleteSubKey($path,$false)
            }
        }
    }
}
function Read-ShellDump($File) {
    # Windows Error Reporting can still own a new dump when the last
    # desktop switch finishes. Wait for the writer, never read a partial file.
    $limit = [TimeSpan]::FromSeconds(15)
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        try {
            $stream = $File.OpenRead()
            break
        } catch [IO.IOException] {
            $code = $_.Exception.GetBaseException().HResult -band 0xffff
            if ($code -notin 32,33 -or $watch.Elapsed -ge $limit) { throw }
            Start-Sleep -Milliseconds 100
        }
    }
    # MINIDUMP_HEADER -> directory -> ExceptionStream and ModuleListStream.
    # Read the fixed headers, not the stack or any private process memory.
    $reader = [IO.BinaryReader]::new($stream)
    try {
        if ($reader.ReadUInt32() -ne 0x504d444d) { throw 'No minidump signature.' }
        $reader.BaseStream.Position = 8
        $count = $reader.ReadUInt32()
        $reader.BaseStream.Position = $reader.ReadUInt32()
        $streams = @{}
        for ($i=0; $i -lt $count; $i++) {
            $type = $reader.ReadUInt32()
            $size = $reader.ReadUInt32()
            $rva = $reader.ReadUInt32()
            if ([long]$rva+$size -gt $reader.BaseStream.Length) { throw 'Truncated minidump.' }
            $streams[[int]$type] = [long]$rva
        }
        if (!$streams[6] -or !$streams[4]) { throw 'Missing exception or module stream.' }
        $reader.BaseStream.Position = $streams[6]+8
        $code = $reader.ReadUInt32()
        $reader.BaseStream.Position = $streams[6]+24
        $address = $reader.ReadUInt64()
        $reader.BaseStream.Position = $streams[4]
        $modules = $reader.ReadUInt32()
        $detail = [ordered]@{ dump=$File.Name; code='0x{0:X8}' -f $code; module=$null; offset=$null }
        for ($i=0; $i -lt $modules; $i++) {
            $entry = $streams[4]+4+108L*$i
            $reader.BaseStream.Position = $entry
            $base = $reader.ReadUInt64()
            $size = $reader.ReadUInt32()
            if ($address -lt $base -or $address -ge $base+$size) { continue }
            $reader.BaseStream.Position = $entry+20
            $reader.BaseStream.Position = $reader.ReadUInt32()
            $bytes = $reader.ReadUInt32()
            if ($bytes -gt $reader.BaseStream.Length-$reader.BaseStream.Position) { throw 'Truncated module name.' }
            $name = [Text.Encoding]::Unicode.GetString($reader.ReadBytes($bytes))
            $detail.module = [IO.Path]::GetFileName($name)
            $detail.offset = '0x{0:X}' -f ($address-$base)
            break
        }
        return $detail
    } finally { $reader.Dispose() }
}
function Show-ShellErrors {
    $records = [Collections.Generic.List[object]]::new()
    Invoke-Check 'shell events' {
        $query = @{LogName='Application'; StartTime=$startedAt; Id=1000,1001,1026}
        try { $events = @(Get-WinEvent -FilterHashtable $query -ErrorAction Stop) }
        catch {
            if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound*') { throw }
            $events = @()
        }
        Write-Host "Application 1000/1001/1026 count=$($events.Count)"
        foreach ($entry in $events) {
            $row = [ordered]@{
                id=$entry.Id; time=$entry.TimeCreated.ToUniversalTime().ToString('o')
                provider=$entry.ProviderName; message=$entry.Message
            }
            Write-Host ($row | ConvertTo-Json -Compress)
            if ($entry.Id -eq 1000) {
                $fields = @{}
                foreach ($field in ([xml]$entry.ToXml()).Event.EventData.Data) {
                    $fields[$field.Name] = $field.InnerText
                }
                $records.Add([ordered]@{
                    image=$fields.AppName; pid=$fields.ProcessId; code=$fields.ExceptionCode
                    module=$fields.ModuleName; offset=$fields.FaultingOffset; time=$row.time
                })
            }
        }
    }
    foreach ($file in Get-ChildItem -LiteralPath $outDirectory -File) {
        if ($file.Name -match '^shell-\d+\.log$') {
            Write-Host "[$($file.Name)]"
            Get-Content -LiteralPath $file.FullName | Write-Host
        } elseif ($file.Name -match '^(tsuta-win|explorer)\.exe\.\d+\.dmp$') {
            Invoke-Check "exception $($file.Name)" {
                $records.Add((Read-ShellDump $file))
            }
        }
    }
    $report = ConvertTo-Json -InputObject $records.ToArray() -Compress
    Write-Host "Shell exceptions $report"
    $report | Set-Content -LiteralPath (Join-Path $outDirectory 'shell-exceptions.json') -Encoding utf8NoBOM
}

