# What only a real Windows can show, for the virtual machine: that the setup
# puts the effect on a microphone when the window tells it to, that the window
# looks after it, and that it comes off again. Everything is told from exit
# codes, from what the setup's `status` prints, and from the window as a screen
# reader sees it, or from the setup's own test of the microphone.
#
# NEVER on a PC somebody uses: all sound stops several times, and it takes
# the settings of whoever is logged on for a trial of its own. Take a
# snapshot of the machine first, and give it a sound system of its own.
#
# In a PowerShell with administrator rights, on the desktop of the user who is
# logged on (the window is started without those rights), in the folder of the
# package:
#
#   powershell -ExecutionPolicy Bypass -File windows-trial.ps1 -Voice voice.wav
#   (log off and on again)
#   powershell -ExecutionPolicy Bypass -File windows-trial.ps1 -Part Remove
#
# A third part needs nobody: it installs, replaces and removes in each of the four
# slots, and has the microphone tested in between. Nothing may be installed.
#
#   powershell -ExecutionPolicy Bypass -File windows-trial.ps1 -Part Slots `
#       -Other C:\other [-Microphone 1] [-Refused C:\refused.dll] [-Rounds 10]
#
# -Other is the folder of a package with another build of the effect. -Microphone
# is the one to install on, by its number or its name as the setup's `list` shows
# them; without it, the first. -Refused is a library that Windows does not load,
# to see an update refused. Where a slot does not run with the driver of this
# machine, its checks fail. What a microphone does without the effect, and after a
# restart of Windows, is to be tried by hand.
#
# For the other two, stay with it: Windows asks for permission once in each,
# when the window has the setup begin, and no script can answer that. Choose
# Yes. The effect goes on the microphone that is Windows' default.
#
# -Voice is a file with somebody speaking for half a minute, which has to
# reach the microphone when it is played: through a cable, or in the host's
# sound system. Without it the calibration is left out.
#
# The exit code is the number of checks that failed. None failing is not all:
# to be tried by hand are:
#
# * A calibration while another program records, one with the window minimised,
#   and one during which the screen is locked.
# * Whether the levels and the spectrum move.
# * What the program needs. In silence it draws one picture a second, which
#   without a graphics card keeps about one core busy. Minimised or behind a
#   locked screen it draws none, and needs next to nothing.
# * Behind the lock it also stops recording. It draws at once when the user is
#   back, and closes if it is told to meanwhile. All this depends on what eframe
#   does when a picture it asked for does not come
#   (crates/deinklang/src/native/messages.rs): try it after every update of it.
#   It is the same if the screen is locked right after a click in the window.
# * Quick turns of the controls, with a mouse, real or emulated, and not with a
#   script that sets the pointer: each ends where the button was let go, also
#   if the same control is clicked right after it. Without a graphics card it
#   can take about a second until that is seen.
# * The question of Windows: No, no answer for more than two minutes, and one
#   that lies behind other windows. After each the next click works, also with
#   the pointer still where it was.
# * Whether the window is in front and has the keyboard once that question is
#   gone, whatever the answer was: started from a folder that covers it, and with
#   a browser open. It stays minimised if it was. When the setup is done while
#   somebody types in another program, only its button in the taskbar flashes.
# * The window while a setup works that it has not begun, also one that replaces
#   an installation and has a step that takes longer than five seconds. While
#   the backup names no slot, or the sound is off, it says that a setup is at
#   work and how far that is; in the first moment, until it has seen the beat in
#   progress.toml go up, it is connecting. It never says that something is
#   partly set up. If the setup is ended by force in the middle, it says so some
#   five seconds later, and has the button that repairs it.
# * Closing the window, minimising it, locking the screen and logging off while
#   its setup works. The setup goes on, and the next look of the window shows
#   what is in place.
# * Another program that has the shared block to itself while the window opens,
#   for some 45 seconds: the window stops complaining soon after that is over.
param(
    [string]$Package = (Get-Location).Path,
    [string]$Voice = "",
    [ValidateSet("Trial", "Remove", "Slots")][string]$Part = "Trial",
    [string]$Other = "",
    [string]$Microphone = "1",
    [string]$Refused = "",
    [int]$Rounds = 1
)
Set-StrictMode -Version 2
$ErrorActionPreference = "Stop"

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -Namespace Deinklang -Name Native -MemberDefinition @"
[DllImport("user32.dll", SetLastError = true)]
public static extern bool PostMessage(IntPtr window, uint message, IntPtr first, IntPtr second);
"@
$Setup = Join-Path $Package "deinklang-apo-setup.exe"
$Program = Join-Path $Package "deinklang.exe"
$Task = "Deinklang trial"
$Config = Join-Path $env:TEMP "deinklang-trial.toml"
$script:Failed = 0

function Check([string]$What, [bool]$Holds) {
    if ($Holds) { Write-Host "ok      $What" }
    else { Write-Host "FAILED  $What"; $script:Failed++ }
}

# Whether $Look comes to something within $Seconds.
function Wait-Until([scriptblock]$Look, [int]$Seconds = 15) {
    $end = (Get-Date).AddSeconds($Seconds)
    do {
        if (& $Look) { return $true }
        Start-Sleep -Milliseconds 250
    } while ((Get-Date) -lt $end)
    return $false
}

# Runs the setup, shows what it says, and returns its exit code.
function Invoke-Setup([string[]]$Arguments) {
    & $Setup @Arguments | Out-Host
    return $LASTEXITCODE
}

function Test-Status([string]$Words) {
    $said = (& $Setup status) -join "`n"
    return $said.Contains($Words)
}

# Started by the task planner, so that it has the rights of an ordinary user
# although this script has more.
function Start-Window([string]$OnClose) {
    # Without a byte order mark, which the program would not read past.
    $text = "language = `"en`"`non_close = `"$OnClose`"`n"
    [IO.File]::WriteAllText($Config, $text)
    Start-Program
    $there = Wait-Until { $null -ne (Get-Window) } 30
    Check "the window opens ($OnClose)" $there
}

function Start-Program {
    $action = New-ScheduledTaskAction -Execute $Program -Argument "--config `"$Config`""
    $user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
    $who = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    $settings = New-ScheduledTaskSettingsSet -MultipleInstances Parallel -AllowStartIfOnBatteries
    Register-ScheduledTask -TaskName $Task -Action $action -Principal $who `
        -Settings $settings -Force | Out-Null
    Start-ScheduledTask -TaskName $Task
}

# The windows of the program that a user sees. Not by MainWindowHandle: the
# program also has a tiny window that nobody sees, for messages, and Windows
# may name that one.
function Get-Windows {
    $children = [Windows.Automation.TreeScope]::Children
    $desktop = [Windows.Automation.AutomationElement]::RootElement
    foreach ($process in @(Get-Process deinklang -ErrorAction SilentlyContinue)) {
        $its = New-Object Windows.Automation.PropertyCondition(
            [Windows.Automation.AutomationElement]::ProcessIdProperty, $process.Id)
        foreach ($window in $desktop.FindAll($children, $its)) {
            try {
                $size = $window.Current.BoundingRectangle
                if ($size.Width -gt 50 -and $size.Height -gt 50) { $window }
            }
            catch [Windows.Automation.ElementNotAvailableException] { }
        }
    }
}

# "#32770" is what Windows calls the class of its message boxes.
function Test-Box($Window) {
    try { return $Window.Current.ClassName -eq "#32770" }
    catch [Windows.Automation.ElementNotAvailableException] { return $false }
}

function Get-Window {
    foreach ($window in @(Get-Windows)) {
        if (-not (Test-Box $window)) { return $window }
    }
    return $null
}

# What the X of a window does.
function Send-Close($Window) {
    try { $handle = [IntPtr]$Window.Current.NativeWindowHandle }
    catch [Windows.Automation.ElementNotAvailableException] { return }
    $close = 0x0010 # WM_CLOSE
    [Deinklang.Native]::PostMessage($handle, $close, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
}

# What is called $Name in any window of the program.
function Find-Element([string]$Name) {
    $named = New-Object Windows.Automation.PropertyCondition(
        [Windows.Automation.AutomationElement]::NameProperty, $Name)
    $below = [Windows.Automation.TreeScope]::Descendants
    foreach ($window in @(Get-Windows)) {
        try {
            $found = $window.FindFirst($below, $named)
            if ($null -ne $found) { return $found }
        }
        catch [Windows.Automation.ElementNotAvailableException] { }
    }
    return $null
}

function Push-Button([string]$Name) {
    $there = Wait-Until {
        $button = Find-Element $Name
        $null -ne $button -and $button.Current.IsEnabled
    }
    Check "there is a button `"$Name`" to press" $there
    if ($there) {
        # What has just come up, or has just become usable, takes no press.
        Start-Sleep -Seconds 1
        $press = [Windows.Automation.InvokePattern]::Pattern
        (Find-Element $Name).GetCurrentPattern($press).Invoke()
    }
}

# Closes the window the way its X does, and waits until the program is gone.
function Close-Window([string]$OnClose) {
    $window = Get-Window
    if ($null -ne $window) { Send-Close $window }
    $gone = Wait-Until { $null -eq (Get-Process deinklang -ErrorAction SilentlyContinue) } 20
    Check "the program ends with its window ($OnClose)" $gone
}

function Test-Calibration {
    Push-Button "Calibrate"
    Push-Button "Start measuring"
    $speech = Wait-Until { $null -ne (Find-Element "Speak now") } 30
    Check "the calibration hears the silence" $speech
    $player = New-Object Media.SoundPlayer $Voice
    $player.Play()
    $measured = Wait-Until { $null -ne (Find-Element "Apply") } 60
    $player.Stop()
    Check "the calibration comes to a result" $measured
    if ($measured) {
        $before = [IO.File]::ReadAllText($Config)
        Push-Button "Apply"
        $kept = Wait-Until { [IO.File]::ReadAllText($Config) -ne $before }
        Check "the result is in the configuration" $kept
    }
}

function Invoke-Trial {
    if ($null -ne (Get-Process deinklang -ErrorAction SilentlyContinue)) {
        throw "Close Deinklang first."
    }
    Check "nothing is installed yet" (Test-Status "Not installed (there is no backup).")
    Start-Window "background"
    Push-Button "Set up"
    Write-Host "Windows asks for permission now, maybe behind another window: choose Yes."
    # The button that puts the calibration off is there once the microphone is
    # set up and answers.
    Check "the window has the effect attached" `
        (Wait-Until { $null -ne (Find-Element "Later") } 600)
    Check "status names the microphone" (Test-Status "Installed on ")
    Push-Button "Later"
    Check "the window switches to the voice chain" `
        (Wait-Until { Test-Status "Shared block: mode chain" })
    Check "its own recording makes the effect work" `
        (Wait-Until { Test-Status "processing audio right now: the voice chain" })
    Push-Button "Hear original"
    Check "the original is asked for" (Wait-Until { Test-Status "The original is asked for" })
    Push-Button "Original on"
    Check "and not any more" (Wait-Until { -not (Test-Status "The original is asked for") })

    Start-Program
    # The words are in a message box, which stays until it is closed. Its
    # button cannot be pressed from here: seen from outside it is a surface
    # without a way to press it.
    Check "a second start says that it is open" `
        (Wait-Until { $null -ne (Find-Element "Deinklang is already open.") })
    foreach ($window in @(Get-Windows)) {
        if (Test-Box $window) { Send-Close $window }
    }
    Check "and leaves the first one alone" `
        (Wait-Until { @(Get-Process deinklang -ErrorAction SilentlyContinue).Count -eq 1 })

    if ($Voice) { Test-Calibration }
    else { Write-Host "left out: the calibration (no -Voice)" }

    # What was put there by somebody else does not stay.
    Invoke-Setup "mode", "probe" | Out-Null
    Check "the window puts its settings back" `
        (Wait-Until { Test-Status "Shared block: mode chain" })
    Check "the effect can be replaced under it" ((Invoke-Setup "install", "--replace") -eq 0)
    Check "and the window looks after the new one" `
        (Wait-Until { Test-Status "processing audio right now: the voice chain" } 30)
    # Whoever closes the window cannot turn the original off any more.
    Push-Button "Hear original"
    Check "the original is asked for once more" `
        (Wait-Until { Test-Status "The original is asked for" })
    Close-Window "background"
    Check "the original ends with the window" (-not (Test-Status "The original is asked for"))
    Check "the voice stays processed" (Test-Status "Shared block: mode chain")

    Start-Window "quit"
    Check "the window finds the effect again" `
        (Wait-Until { Test-Status "processing audio right now: the voice chain" })
    Close-Window "quit"
    Check "quitting gives the microphone back" (Test-Status "Shared block: mode bypass")
    # Closed as soon as it is there: it may still be opening the block. That
    # says chain before, so that somebody has to write what is looked for.
    Invoke-Setup "mode", "chain" | Out-Null
    Check "the effect is told to process again" (Test-Status "Shared block: mode chain")
    Start-Window "quit"
    Close-Window "quit"
    Check "so does quitting at once" (Test-Status "Shared block: mode bypass")

    # For the second part: logging off with the window open.
    Start-Window "quit"
    Check "the voice is processed before logging off" `
        (Wait-Until { Test-Status "Shared block: mode chain" })
    Write-Host "Now log off with the window open, log on again, and run -Part Remove."
}

function Invoke-Removal {
    Check "the voice is processed after logging off" (Test-Status "Shared block: mode chain")
    Start-Window "background"
    Push-Button "Settings"
    # Windows PowerShell does not read the three dots right from a file like this.
    Push-Button "Remove from the microphone $([char]0x2026)"
    Push-Button "Remove"
    Write-Host "Windows asks for permission now, maybe behind another window: choose Yes."
    Check "the window has the effect removed" `
        (Wait-Until { $null -ne (Find-Element "Deinklang is off the microphone") } 600)
    Check "status says so" (Test-Status "Not installed (there is no backup).")
    Close-Window "background"
    Unregister-ScheduledTask -TaskName $Task -Confirm:$false -ErrorAction SilentlyContinue
    Remove-Item $Config -ErrorAction SilentlyContinue
}

# Whether every kind of recording opens and the effect runs, which is what the
# setup's own test goes by.
function Test-Slot([string]$When) {
    Check "$When, the microphone works" ((Invoke-Setup "selftest") -eq 0)
}

function Invoke-Slots {
    $second = Join-Path $Other "deinklang-apo-setup.exe"
    if (-not $Other -or -not (Test-Path $second)) { throw "-Other names no package." }
    if ($Refused -and -not (Test-Path $Refused)) { throw "-Refused names no file." }
    if (-not (Test-Status "Not installed (there is no backup).")) { throw "Remove Deinklang first." }
    $log = Join-Path $env:ProgramData "Deinklang\setup.log"
    foreach ($round in 1..$Rounds) {
        foreach ($slot in "lfx", "sfx", "mfx", "efx") {
            $name = "$slot, round $round"
            # Only the first installation has to name the microphone.
            $ended = Invoke-Setup "install", "--endpoint", $Microphone, "--slot", $slot
            Check "${name}: it installs" ($ended -eq 0)
            Test-Slot "${name}: installed"
            & $second install --slot $slot | Out-Host
            Check "${name}: another build replaces it" ($LASTEXITCODE -eq 0)
            Test-Slot "${name}: replaced"
            if ($Refused) {
                $ended = Invoke-Setup "install", "--slot", $slot, "--library", $Refused
                Check "${name}: one that does not load is refused" ($ended -eq 15)
                Test-Slot "${name}: refused"
            }
            Restart-Service AudioEndpointBuilder -Force
            Start-Service Audiosrv
            Test-Slot "${name}: after a restart of the sound"
            Check "${name}: it goes" ((Invoke-Setup "uninstall") -eq 0)
            Check "${name}: status says so" (Test-Status "Not installed (there is no backup).")
        }
    }
    # What Windows itself keeps of a microphone is none of the setup's business.
    $touched = Select-String -Path $log -Pattern "\Properties" -SimpleMatch
    Check "the log names no key of Windows' own" ($null -eq $touched)
}

switch ($Part) {
    "Trial" { Invoke-Trial }
    "Remove" { Invoke-Removal }
    "Slots" { Invoke-Slots }
}
Write-Host "$script:Failed failed"
exit $script:Failed
