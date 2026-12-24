# Temporary: the driver for controllers that are not there, and what plugs them in.
mkdir C:\vigem -Force | Out-Null
gh release download v1.22.0 --repo nefarius/ViGEmBus --pattern ViGEmBus_1.22.0_x64_x86_arm64.exe --dir C:\vigem
if ((Get-FileHash C:\vigem\ViGEmBus_1.22.0_x64_x86_arm64.exe).Hash -ne '89220A7865076B342892F98865F3499FB7C4CFD673159E89D352C360FD014C6A') { throw 'not that driver' }
"driver: $((Start-Process C:\vigem\ViGEmBus_1.22.0_x64_x86_arm64.exe -ArgumentList '/exenoui /qn /norestart /l*v C:\vigem\msi.txt' -PassThru -Wait).ExitCode)"
# Its installer does not know this Windows by name, and the driver in it is the same.
if (-not (Get-PnpDevice -FriendlyName '*ViGEm*' -ErrorAction SilentlyContinue)) {
  Start-Process C:\vigem\ViGEmBus_1.22.0_x64_x86_arm64.exe -ArgumentList '/extract:C:\vigem\msi' -Wait
  Select-String -Path C:\vigem\msi.txt -Pattern '\.msi' | Select-Object -First 6 | ForEach-Object Line
  $msi = (Get-ChildItem C:\vigem, C:\ProgramData -Recurse -Filter ViGEmBus.x64.msi -ErrorAction SilentlyContinue | Select-Object -First 1).FullName; "from $msi"
  Start-Process msiexec -ArgumentList '/a', "`"$msi`"", '/qn', 'TARGETDIR=C:\vigem\files', '/l*v', 'C:\vigem\a.txt' -Wait
  Get-ChildItem C:\vigem\msi, C:\vigem\files -Recurse -File | ForEach-Object { $_.FullName }
  $inf = (Get-ChildItem C:\vigem\files, C:\vigem\msi -Recurse -Filter ViGEmBus.inf | Where-Object FullName -NotMatch 'arm64|x86|32-bit' | Select-Object -First 1).FullName; "inf $inf"
  Get-AuthenticodeSignature (Join-Path (Split-Path $inf) 'ViGEmBus.sys') | Format-List Status, @{ n = 'by'; e = { $_.SignerCertificate.Subject } }
  Add-Type @"
using System; using System.Runtime.InteropServices;
public class Root {
  [StructLayout(LayoutKind.Sequential)] public struct D { public int size; public Guid cls; public int inst; public IntPtr r; }
  [DllImport("setupapi.dll", SetLastError = true)] static extern IntPtr SetupDiCreateDeviceInfoList(ref Guid g, IntPtr h);
  [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool SetupDiCreateDeviceInfoW(IntPtr l, string name, ref Guid g, string d, IntPtr h, int flags, ref D data);
  [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool SetupDiSetDeviceRegistryPropertyW(IntPtr l, ref D data, int what, string v, int n);
  [DllImport("setupapi.dll", SetLastError = true)] static extern bool SetupDiCallClassInstaller(int f, IntPtr l, ref D data);
  [DllImport("newdev.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool UpdateDriverForPlugAndPlayDevicesW(IntPtr h, string id, string inf, int flags, out bool reboot);
  public static string Add(string id, string inf) {
    var g = new Guid("4d36e97d-e325-11ce-bfc1-08002be10318"); var l = SetupDiCreateDeviceInfoList(ref g, IntPtr.Zero); var d = new D(); d.size = Marshal.SizeOf(typeof(D));
    if (!SetupDiCreateDeviceInfoW(l, "System", ref g, null, IntPtr.Zero, 1, ref d)) return "1: " + Marshal.GetLastWin32Error();
    if (!SetupDiSetDeviceRegistryPropertyW(l, ref d, 1, id + "\0\0", (id.Length + 2) * 2)) return "2: " + Marshal.GetLastWin32Error();
    if (!SetupDiCallClassInstaller(0x19, l, ref d)) return "3: " + Marshal.GetLastWin32Error();
    bool r; return UpdateDriverForPlugAndPlayDevicesW(IntPtr.Zero, id, inf, 1, out r) ? "installed, restart " + r : "4: " + Marshal.GetLastWin32Error();
  }
}
"@
  if ($inf) { pnputil /add-driver $inf; [Root]::Add('Nefarius\ViGEmBus\Gen1', $inf) }
  Get-PnpDevice -FriendlyName '*ViGEm*' | Format-Table -AutoSize
  Get-Content C:\Windows\INF\setupapi.dev.log -Tail 40
}
Invoke-WebRequest https://api.nuget.org/v3-flatcontainer/nefarius.vigem.client/1.21.256/nefarius.vigem.client.1.21.256.nupkg -OutFile C:\vigem\client.zip
if ((Get-FileHash C:\vigem\client.zip).Hash -ne 'FF460031B33E0882CD1166FE2D072D0FE97578480C61ED85DCCFA6C930FDB55E') { throw 'not that client' }
Expand-Archive C:\vigem\client.zip C:\vigem\client -Force
