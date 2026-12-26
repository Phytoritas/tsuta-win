# Run from test-shell.ps1 in Windows PowerShell 5.1 for its WinRT projection.
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_ACTIONS -ne 'true') {
    throw 'This notification belongs on a disposable Windows Actions runner.'
}
$result = [ordered]@{ submitted = $false; history = 'unavailable' }
try {
    [void][Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]
    [void][Windows.Data.Xml.Dom.XmlDocument,Windows.Data.Xml.Dom.XmlDocument,ContentType=WindowsRuntime]
    $id = (Get-StartApps | Where-Object AppID -Match 'WindowsPowerShell' | Select-Object -First 1).AppID
    if (!$id) { throw 'No registered test sender.' }
    $document = [Windows.Data.Xml.Dom.XmlDocument]::new()
    $document.LoadXml('<toast><visual><binding template="ToastGeneric"><text>Desktop notification check</text></binding></visual></toast>')
    $notice = [Windows.UI.Notifications.ToastNotification]::new($document)
    $notice.Tag = [guid]::NewGuid().ToString('N').Substring(0, 12)
    $sender = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($id)
    $result.permission = [string]$sender.Setting
    $sender.Show($notice)
    $result.submitted = $true
    $history = [Windows.UI.Notifications.ToastNotificationManager]::History
    $until = [DateTime]::UtcNow.AddSeconds(5)
    do {
        $result.history = @($history.GetHistory($id) | Where-Object Tag -EQ $notice.Tag).Count -ne 0
        if ($result.history) { break }
        Start-Sleep -Milliseconds 150
    } until ([DateTime]::UtcNow -ge $until)
    $history.Remove($notice.Tag, '', $id)
} catch {
    $result.code = $_.Exception.HResult
}
$result | ConvertTo-Json -Compress
