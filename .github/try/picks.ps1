# Temporary: the windows for a mod's files, by Geode's own code, with something else in front.
$dir = 'C:\t\her files'; $shots = 'C:\t\shots'; New-Item -ItemType Directory -Force $dir, $shots | Out-Null
Set-Content "$dir\one.txt" one; Set-Content "$dir\two.txt" two; Set-Content "$dir\other.png" x
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @'
using System; using System.Text; using System.Runtime.InteropServices;
public class F {
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  public static string Now() { var s = new StringBuilder(300); GetWindowText(GetForegroundWindow(), s, 300); return s.ToString(); }
}
'@
function shot($name) {
  $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  [System.Drawing.Graphics]::FromImage($i).CopyFromScreen(0, 0, 0, 0, $i.Size); $i.Save("$shots\$name.png")
}
$exe = (Get-ChildItem target\debug -Recurse -Filter pick_try-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1).FullName
"it is $exe"
# As tauri-build does for Geode itself: a test has no manifest, and without one there is no TaskDialog.
Set-Content "$exe.manifest" '<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0"><dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency></assembly>'
$env:PICK_WAIT = 12
foreach ($how in $(if ($args -contains 'ask') { @() } else { 'open', 'many', 'save' })) {
  "== $how"
  $p = Start-Process $exe -ArgumentList $how, "`"$dir`"" -RedirectStandardOutput "C:\t\$how.txt" -RedirectStandardError "C:\t\$how.err" -PassThru -NoNewWindow; $null = $p.Handle
  Start-Sleep 3; $n = Start-Process notepad -PassThru; Start-Sleep 5
  "in front before: $([F]::Now())"
  [System.Windows.Forms.SendKeys]::SendWait('playing'); "typed into it"
  Start-Sleep 9; "in front after: $([F]::Now())"; shot "$how-0"
  if ($how -eq 'open') { [System.Windows.Forms.SendKeys]::SendWait('one.txt{ENTER}') }
  if ($how -eq 'many') { [System.Windows.Forms.SendKeys]::SendWait('"one.txt" "two.txt"{ENTER}') }
  if ($how -eq 'save') { [System.Windows.Forms.SendKeys]::SendWait('{ENTER}') }
  Start-Sleep 4; "in front, the second: $([F]::Now())"; shot "$how-1"
  [System.Windows.Forms.SendKeys]::SendWait('{ESC}'); Start-Sleep 3
  "in front in the end: $([F]::Now())"; Start-Sleep 5; "over: $($p.HasExited) $('{0:x}' -f $p.ExitCode)"
  Get-Content "C:\t\$how.txt", "C:\t\$how.err"
  if (!$p.HasExited) { Stop-Process -Id $p.Id }; Stop-Process -Id $n.Id -ErrorAction SilentlyContinue
}
foreach ($keys in '{ENTER}', '{ESC}', ' ', '{LEFT}{ENTER}') {
  "== the question, key $keys"; $name = $keys -replace '\W', ''
  $p = Start-Process $exe -ArgumentList 'ask', "`"$dir`"" -RedirectStandardOutput C:\t\ask.txt -RedirectStandardError C:\t\ask.err -PassThru -NoNewWindow; $null = $p.Handle
  Start-Sleep 3; $n = Start-Process notepad -PassThru; Start-Sleep 5; "in front before: $([F]::Now())"
  [System.Windows.Forms.SendKeys]::SendWait('playing'); Start-Sleep 9; "in front after: $([F]::Now())"; shot "ask-$name"
  1..3 | ForEach-Object { [System.Windows.Forms.SendKeys]::SendWait($keys); Start-Sleep 2 }
  "in front in the end: $([F]::Now())"; Get-Content C:\t\ask.txt, C:\t\ask.err; Start-Sleep 4; "over: $($p.HasExited)"
  if (!$p.HasExited) { Stop-Process -Id $p.Id }; Stop-Process -Id $n.Id -ErrorAction SilentlyContinue
}
exit 0
