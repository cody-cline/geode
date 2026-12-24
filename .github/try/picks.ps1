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
$env:PICK_WAIT = 12
foreach ($how in 'open', 'many', 'save') {
  "== $how"
  $p = Start-Process $exe -ArgumentList $how, "`"$dir`"" -RedirectStandardOutput "C:\t\$how.txt" -RedirectStandardError "C:\t\$how.err" -PassThru -WindowStyle Hidden
  Start-Sleep 3; $n = Start-Process notepad -PassThru; Start-Sleep 5
  "in front before: $([F]::Now())"
  [System.Windows.Forms.SendKeys]::SendWait('playing'); "typed into it"
  Start-Sleep 9; "in front after: $([F]::Now())"; shot "$how-0"
  if ($how -eq 'open') { [System.Windows.Forms.SendKeys]::SendWait('one.txt{ENTER}') }
  if ($how -eq 'many') { [System.Windows.Forms.SendKeys]::SendWait('"one.txt" "two.txt"{ENTER}') }
  if ($how -eq 'save') { [System.Windows.Forms.SendKeys]::SendWait('{ENTER}') }
  Start-Sleep 4; "in front, the second: $([F]::Now())"; shot "$how-1"
  [System.Windows.Forms.SendKeys]::SendWait('{ESC}'); Start-Sleep 3
  "in front in the end: $([F]::Now())"; "over: $($p.HasExited)"
  Get-Content "C:\t\$how.txt", "C:\t\$how.err"
  if (!$p.HasExited) { Stop-Process -Id $p.Id }; Stop-Process -Id $n.Id -ErrorAction SilentlyContinue
}
