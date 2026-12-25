# Temporary: the laptop kit from start to finish, on a machine with no graphics card and the firewall of somebody's own PC.
$ErrorActionPreference = 'Continue'; $ProgressPreference = 'SilentlyContinue'
mkdir C:\mesa, C:\mesa7z, C:\shots -Force | Out-Null
gh release download 26.3.2 --repo pal1000/mesa-dist-win --pattern mesa3d-26.3.2-release-msvc.7z --dir C:\mesa7z
if ((Get-FileHash C:\mesa7z\mesa3d-26.3.2-release-msvc.7z).Hash -ne 'C84F03AB5732298821E9D72C9D459F5301A1F1A98CE9A195F0E5FABFC8056D08') { throw 'not that Mesa' }
7z x -y C:\mesa7z\mesa3d-26.3.2-release-msvc.7z -oC:\mesa7z\out | Out-Null
foreach ($one in 'opengl32.dll', 'libgallium_wgl.dll', 'dxil.dll') { Copy-Item "C:\mesa7z\out\x64\$one" C:\mesa -ErrorAction Continue }
$env:GEODE_TEST_MESA = 'C:\mesa'; $env:GALLIUM_DRIVER = 'llvmpipe'
Set-NetFirewallProfile -All -Enabled True -DefaultInboundAction Block -NotifyOnListen True
# A screen as laptops have it, where Windows makes everything larger.
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Larger {
  [StructLayout(LayoutKind.Sequential)] public struct DM { [MarshalAs(UnmanagedType.ByValTStr, SizeConst=32)] public string name; public ushort a, b, size, extra; public uint fields; public int x, y; public uint o, f; public short c, d, yr, tt, col; [MarshalAs(UnmanagedType.ByValTStr, SizeConst=32)] public string form; public ushort log; public uint bits, wide, high, flags, hz; public uint r1, r2, r3, r4, r5, r6, r7, r8; }
  [DllImport("user32", CharSet=CharSet.Unicode)] static extern bool EnumDisplaySettingsW(string d, int n, ref DM m);
  [DllImport("user32", CharSet=CharSet.Unicode)] static extern int ChangeDisplaySettingsW(ref DM m, uint f);
  [DllImport("user32")] static extern int GetDisplayConfigBufferSizes(uint f, out uint p, out uint m);
  [DllImport("user32")] static extern int QueryDisplayConfig(uint f, ref uint p, [Out] byte[] paths, ref uint m, [Out] byte[] modes, IntPtr t);
  [DllImport("user32")] static extern int DisplayConfigSetDeviceInfo(byte[] what);
  [DllImport("user32")] static extern int DisplayConfigGetDeviceInfo(byte[] what);
  public static string Do(uint wide, uint high, int steps) {
    var m = new DM(); m.size = (ushort)Marshal.SizeOf(typeof(DM)); EnumDisplaySettingsW(null, -1, ref m); m.wide = wide; m.high = high; m.fields = 0x180000;
    int set = ChangeDisplaySettingsW(ref m, 0); uint p, q; GetDisplayConfigBufferSizes(2, out p, out q);
    var paths = new byte[p * 72]; var modes = new byte[q * 64]; int asked = QueryDisplayConfig(2, ref p, paths, ref q, modes, IntPtr.Zero);
    var get = new byte[32]; BitConverter.GetBytes(-3).CopyTo(get, 0); BitConverter.GetBytes(32).CopyTo(get, 4); Array.Copy(paths, 0, get, 8, 12); int got = DisplayConfigGetDeviceInfo(get);
    var say = new byte[24]; BitConverter.GetBytes(-4).CopyTo(say, 0); BitConverter.GetBytes(24).CopyTo(say, 4); Array.Copy(paths, 0, say, 8, 12); BitConverter.GetBytes(BitConverter.ToInt32(get, 20) + steps).CopyTo(say, 20);
    return "screen " + set + ", asked " + asked + ", steps from " + BitConverter.ToInt32(get, 20) + " now " + BitConverter.ToInt32(get, 24) + " to " + BitConverter.ToInt32(get, 28) + " (" + got + "), larger " + DisplayConfigSetDeviceInfo(say);
  }
}
'@
[Larger]::Do(1920, 1080, 2); Start-Sleep 3
powershell -NoProfile -Command "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; `$g = [Drawing.Graphics]::FromHwnd([IntPtr]::Zero); 'a program that does not know sees ' + [Windows.Forms.Screen]::PrimaryScreen.Bounds.Width"
$shots = Start-Job {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  while ($true) {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height; $g = [System.Drawing.Graphics]::FromImage($i)
    try { $g.CopyFromScreen(0, 0, 0, 0, $i.Size); $i.Save("C:\shots\$(Get-Date -Format HHmmss).png") } catch { "$_" }
    Start-Sleep 8
  }
}
Remove-Item env:GITHUB_ACTIONS
# What is there of this user's before it and after it, apart from the kit's own folder.
function names { reg export HKCU C:\hkcu.reg /y | Out-Null; $key = ''; $all = New-Object Collections.Generic.HashSet[string]
  foreach ($line in [IO.File]::ReadLines('C:\hkcu.reg')) { if ($line.StartsWith('[')) { $key = $line; [void]$all.Add($key) } elseif ($line -match '^("(\\.|[^"])*"|@)=') { [void]$all.Add("$key $($matches[1])") } }; ,$all }
$had = names; $start = Get-Date
cmd /c C:\kit\test.cmd
"exit $LASTEXITCODE"; Stop-Job $shots
Get-ChildItem C:\kit
'== new in the registry of this user'
$has = names; $has | Where-Object { -not $had.Contains($_) } | Select-Object -First 150
'== new files of this user'
Get-ChildItem $env:USERPROFILE, $env:TEMP -Recurse -Force -File -ErrorAction SilentlyContinue | Where-Object CreationTime -gt $start | Select-Object -Unique -ExpandProperty FullName | Where-Object { $_ -notmatch 'Edge|Chrome|\\INetCache\\|\\\.cargo\\' } | Select-Object -First 150
'== that is all'
Get-Content C:\kit\result.txt | Select-Object -First 60
if ((Get-Content C:\kit\result.txt | Select-Object -First 1) -notlike 'ALL WELL*') { exit 1 }
