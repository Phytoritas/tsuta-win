# Dot-sourced by test-shell.ps1 on a disposable Actions desktop only.
if (!$Hosted -or $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_ACTIONS -ne 'true' -or
    $env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Hosted shell test required.' }

function Open-Snip($Window, [switch]$PrintScreen) {
    Assert-ShellOwner
    $owner = $script:activeProbe.process.Id
    if ([ShellProbe]::Capture($owner) -ne [IntPtr]::Zero) { throw 'A previous snip stayed open.' }
    if (!(Set-ProbeFocus $Window)) { throw 'No focus on the capture fixture.' }
    $Window.Refresh()
    [void][DesktopPixels]::DwmFlush()
    [ShellProbe]::SnipKey($PrintScreen.IsPresent)
    if (!(Wait-Probe {
        $panel = [ShellProbe]::Capture($owner)
        $panel -ne [IntPtr]::Zero -and $panel -eq [ShellProbe]::GetForegroundWindow()
    } 5)) {
        Show-Probe 'missing capture overlay' -List
        throw 'No focused Tsuta capture overlay.'
    }
    return [ShellProbe]::Capture($owner)
}

function Test-SnipAction($Data, [string]$Name, [scriptblock]$Scenario) {
    Test-Feature $Data $Name {
        try { & $Scenario }
        finally {
            # One failed action must not leave its overlay over the next fixture.
            Assert-ShellOwner
            $owner = $script:activeProbe.process.Id
            $left = [ShellProbe]::Capture($owner)
            if ($left -ne [IntPtr]::Zero -and [ShellProbe]::Escape($left,$owner)) {
                [void](Wait-Probe { [ShellProbe]::Capture($owner) -eq [IntPtr]::Zero } 2)
            }
        }
    }
}

function Get-SnipImage([uint32]$Sequence) {
    if (!(Wait-Probe {
        [ShellProbe]::Capture($script:activeProbe.process.Id) -eq [IntPtr]::Zero -and
        [ShellProbe]::GetClipboardSequenceNumber() -ne $Sequence -and [ShellProbe]::IsClipboardFormatAvailable(8)
    } 4)) { throw 'Expected a fresh CF_DIB after release.' }
    $picture = [Windows.Forms.Clipboard]::GetImage()
    if (!$picture) { throw 'Clipboard image could not be read by a client.' }
    return $picture
}

function Test-SnipTarget($Data, $Window, $Patch, [switch]$Monitor) {
    $point = $Window.PointToScreen([Drawing.Point]::new(165,110))
    $bounds = if ($Monitor) { [Windows.Forms.Screen]::FromPoint($point).Bounds } else { $Window.Bounds }
    $key = if ($Monitor) { 0x4d } else { 0x57 } # M / W
    $owner = $script:activeProbe.process.Id
    Move-Pointer $point.X $point.Y
    [Windows.Forms.Clipboard]::SetText('replace on click')
    $sequence = [ShellProbe]::GetClipboardSequenceNumber()
    $overlay = Open-Snip $Window
    if (![ShellProbe]::PanelKey($overlay,$owner,$key)) { throw 'Could not select the capture mode.' }
    Move-Pointer $point.X $point.Y
    if (![DesktopPixels]::Over($overlay,$point.X,$point.Y) -or [ShellProbe]::GetForegroundWindow() -ne $overlay) {
        throw 'The overlay does not cover the target.'
    }
    [DesktopPixels]::Button($true)
    try {
        Start-Sleep -Milliseconds 100
        Assert-ShellOwner
        if ([ShellProbe]::GetClipboardSequenceNumber() -ne $sequence) { throw 'Copied before the confirmation click finished.' }
    } finally { [DesktopPixels]::Button($false) }
    $picture = Get-SnipImage $sequence
    try {
        $field = if ($Monitor) { 'snipMonitorSize' } else { 'snipWindowSize' }
        $Data[$field] = @($picture.Width,$picture.Height)
        $mark = $Patch.PointToScreen([Drawing.Point]::new(25,25))
        $picture.Width -eq $bounds.Width -and $picture.Height -eq $bounds.Height -and
            (Test-Pixel $picture ($point.X-$bounds.Left) ($point.Y-$bounds.Top) $Window.BackColor) -and
            (Test-Pixel $picture ($mark.X-$bounds.Left) ($mark.Y-$bounds.Top) $Patch.BackColor)
    } finally { $picture.Dispose() }
}

function Test-Capture($Data) {
    if (!$script:activeProbe) { throw 'No test-owned process.' }
    $owner = $script:activeProbe.process.Id
    $sample = [Windows.Forms.Form]::new()
    try {
        # Two solid colours with an off-centre corner expose a shifted crop,
        # swapped channels, upside-down rows or copying the dimmed overlay.
        $sample.Text = 'Shell capture probe'
        $sample.AutoScaleMode = 'None'
        # Keep the visible frame identical to the WinForms bounds at every DPI.
        $sample.FormBorderStyle = 'None'
        $sample.StartPosition = 'CenterScreen'
        $sample.ClientSize = [Drawing.Size]::new(240,160)
        $sample.BackColor = [Drawing.Color]::FromArgb(24,107,190)
        $patch = [Windows.Forms.Panel]::new()
        $patch.Size = [Drawing.Size]::new(110,78)
        $patch.BackColor = [Drawing.Color]::FromArgb(202,67,18)
        $sample.Controls.Add($patch)
        $sample.Show()

        Test-SnipAction $Data 'snipCancel' {
            [Windows.Forms.Clipboard]::SetText('keep this sample')
            $sequence = [ShellProbe]::GetClipboardSequenceNumber()
            $overlay = Open-Snip $sample
            # A shortcut pressed again, even the other shortcut, must leave
            # this one window in front without a native Print Screen copy.
            [ShellProbe]::SnipKey($false)
            [ShellProbe]::SnipKey($true)
            $watch = [Diagnostics.Stopwatch]::StartNew()
            do {
                Assert-ShellOwner
                if ([ShellProbe]::Capture($owner) -ne $overlay -or [ShellProbe]::GetForegroundWindow() -ne $overlay) {
                    throw 'Repeated shortcuts replaced the overlay or moved focus.'
                }
                [Windows.Forms.Application]::DoEvents()
                Start-Sleep -Milliseconds 25
            } while ($watch.ElapsedMilliseconds -lt 400)
            if (![ShellProbe]::Escape($overlay,$owner)) { throw 'Could not send Escape to the overlay.' }
            if (!(Wait-Probe { [ShellProbe]::Capture($owner) -eq [IntPtr]::Zero } 4)) { throw 'Escape did not close the overlay.' }
            [ShellProbe]::GetClipboardSequenceNumber() -eq $sequence -and [Windows.Forms.Clipboard]::GetText() -eq 'keep this sample'
        }

        Test-SnipAction $Data 'snipRectangle' {
            $corner = $patch.PointToScreen([Drawing.Point]::new($patch.Width,$patch.Height))
            $x = $corner.X - 33
            $y = $corner.Y - 21
            [Windows.Forms.Clipboard]::SetText('replace on release')
            $sequence = [ShellProbe]::GetClipboardSequenceNumber()
            $overlay = Open-Snip $sample -PrintScreen
            try {
                # Reverse drag in physical pixels. The helper checks both endpoints
                # belong to the overlay before pressing the mouse button.
                Start-DesktopDrag $overlay ($x+83) ($y+57) $x $y
                if ([ShellProbe]::GetClipboardSequenceNumber() -ne $sequence) { throw 'Clipboard changed before release.' }
            } finally { [DesktopPixels]::Button($false) }
            $picture = Get-SnipImage $sequence
            try {
                $Data.snipSize = @($picture.Width,$picture.Height)
                $picture.Width -eq 83 -and $picture.Height -eq 57 -and
                    (Test-Pixel $picture 32 20 $patch.BackColor) -and
                    (Test-Pixel $picture 33 20 $sample.BackColor) -and
                    (Test-Pixel $picture 32 21 $sample.BackColor)
            } finally { $picture.Dispose() }
        }
        Test-SnipAction $Data 'snipWindow' { Test-SnipTarget $Data $sample $patch }
        Test-SnipAction $Data 'snipMonitor' { Test-SnipTarget $Data $sample $patch -Monitor }
    } finally { $sample.Dispose() }
}

function Test-ReplacementBar {
    if (!(Test-Owner 'explorer') -or (Test-RunnerActive)) { throw 'Need Explorer alone before testing the bar.' }
    $record = [ordered]@{ phase='replaceBar'; explorer=[ShellProbe]::Shell(); relay=$null }
    $child = [Diagnostics.Process]::Start((New-ProbeStart '--replace-bar'))
    $record.bar = $child.Id
    $script:activeProbe = @{ process=$child; stage='bar startup'; data=$record; explorer=$record.explorer }
    try {
        if (!(Wait-Probe {
            $record.relay -eq $child.Id -and [ShellProbe]::SettingsReceiver($child.Id) -and
                [ShellProbe]::AppWindow($child.Id) -ne [IntPtr]::Zero
        } 20)) { throw 'No visible companion bar with a tray relay and Settings listener.' }
        Test-Feature $record 'displayCommand' { Test-SettingsHub $child.Id 'ms-settings:display' }
        Test-Capture $record
        Assert-ShellOwner
    } finally {
        # The outer Restore-Explorer stops the bar even after a failed check.
        $script:activeProbe = $null
        $child.Dispose()
        Write-Host ($record | ConvertTo-Json -Depth 5 -Compress)
    }
}
