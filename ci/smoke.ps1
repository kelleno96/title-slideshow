# Double-click test: runs the exe next to some pictures, and checks that it fills
# the screen, that the title can be dragged, and that Esc quits.
param([string]$Exe, [string]$Pictures, [string]$Out)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public struct RECT { public int L, T, R, B; }
public static class U {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, uint d, UIntPtr e);
}
'@
[void][U]::SetProcessDPIAware()
New-Item -ItemType Directory -Force $Out | Out-Null
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
function Shot($name) {
  $b = New-Object System.Drawing.Bitmap $screen.Width, $screen.Height
  [System.Drawing.Graphics]::FromImage($b).CopyFromScreen(0, 0, 0, 0, $b.Size)
  $b.Save((Join-Path (Resolve-Path $Out) "$name.png"))
}
function Settings { Get-Content "$env:APPDATA\TitleSlideshow\settings.json" -Raw | ConvertFrom-Json }

Copy-Item $Exe $Pictures
$p = Start-Process (Join-Path $Pictures (Split-Path $Exe -Leaf)) -PassThru
Start-Sleep 5
$p.Refresh()
if ($p.HasExited) { throw "Exited early with code $($p.ExitCode)" }
$r = New-Object RECT
[void][U]::GetWindowRect($p.MainWindowHandle, [ref]$r)
Write-Host "Screen $($screen.Width)x$($screen.Height), window $($r.L),$($r.T) to $($r.R),$($r.B)"
Shot '0-launch'
if ($r.L -gt 0 -or $r.T -gt 0 -or $r.R -lt $screen.Width -or $r.B -lt $screen.Height) { throw 'Not full screen' }
[void][U]::SetForegroundWindow($p.MainWindowHandle)
[System.Windows.Forms.SendKeys]::SendWait(' ')   # pause
[System.Windows.Forms.SendKeys]::SendWait('{HOME}')
Start-Sleep 1
Shot '1-start'

$x = [int]($screen.Width / 2); $y = [int]($screen.Height * 0.05)
[void][U]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 300
[U]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 200
foreach ($i in 1..10) {
  [void][U]::SetCursorPos($x - 15 * $i, $y + [int]($screen.Height * 0.03 * $i)); Start-Sleep -Milliseconds 40
}
Shot '2-dragging'
[U]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep 1
Shot '3-dragged'
$pos = (Settings).title_pos
Write-Host "Title position after drag: $pos"
if ($pos[1] -lt 0.2 -or $pos[0] -ge 0.5) { throw 'Dragging did not move the title' }

foreach ($want in 'Description', 'TitleAndDescription', 'FileName', 'DateTaken', 'Title') {
  [System.Windows.Forms.SendKeys]::SendWait('d'); Start-Sleep 1
  $got = (Settings).text
  if ($got -ne $want) { throw "Expected to show $want, got $got" }
  Shot "text-$want"
}

[System.Windows.Forms.SendKeys]::SendWait('{RIGHT}'); Start-Sleep 4
Shot '4-long-title'
# Speak commands. Default output and microphone are two ends of a virtual cable.
Add-Type -AssemblyName System.Speech
$speech = New-Object System.Speech.Synthesis.SpeechSynthesizer
$speech.Rate = -2
function Say-Until($words, $title) {
  foreach ($try in 1..5) {
    $speech.Speak($words); Start-Sleep 3
    [void][U]::SetCursorPos(200 + $try, 60); Start-Sleep -Milliseconds 500
    Shot "voice-$($words -replace ' ', '-')-$try"
    $p.Refresh()
    if ($p.MainWindowTitle -eq $title) { Write-Host "'$words' worked on try $try"; return }
  }
  throw "'$words' was not recognised; the title is '$($p.MainWindowTitle)'"
}
if ($p.MainWindowTitle -ne 'Title Slideshow (paused)') { throw "Expected to be paused: $($p.MainWindowTitle)" }
Say-Until 'slideshow play' 'Title Slideshow'
Say-Until 'slideshow pause' 'Title Slideshow (paused)'

# The last file is a 3 second movie, red on the left and blue on the right.
function Is-Movie {
  $b = New-Object System.Drawing.Bitmap $screen.Width, $screen.Height
  [System.Drawing.Graphics]::FromImage($b).CopyFromScreen(0, 0, 0, 0, $b.Size)
  $l = $b.GetPixel([int]($screen.Width * 0.1), [int]($screen.Height / 2))
  $r = $b.GetPixel([int]($screen.Width * 0.9), [int]($screen.Height / 2))
  Write-Host "Left $l, right $r"
  $l.R -gt 200 -and $l.B -lt 60 -and $r.B -gt 200 -and $r.R -lt 60
}
[System.Windows.Forms.SendKeys]::SendWait('{HOME}'); Start-Sleep 1
[System.Windows.Forms.SendKeys]::SendWait('{LEFT}'); Start-Sleep 5
Shot '5-movie-paused'
if (-not (Is-Movie)) { throw 'The movie is not shown, or did not wait' }
[System.Windows.Forms.SendKeys]::SendWait(' '); Start-Sleep -Milliseconds 1500
Shot '6-movie-playing'
if (-not (Is-Movie)) { throw 'The movie did not play' }
Start-Sleep 4
Shot '7-after-movie'
if (Is-Movie) { throw 'The show did not move on after the movie' }

[System.Windows.Forms.SendKeys]::SendWait('{ESC}')
if (-not $p.WaitForExit(5000)) { $p.Kill(); throw 'Esc did not quit' }
Write-Host 'All good'
