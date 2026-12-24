# How loud what Minecraft plays is, and how loud the microphone is while somebody listens to it.
# It reads the meters Windows has for both. Nothing is recorded.
param([int]$Seconds = 6)
Add-Type @'
using System; using System.Runtime.InteropServices; using System.Diagnostics;
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class Enumerator {}
[Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IEnumerator { int a(); [PreserveSig] int GetDefaultAudioEndpoint(int flow, int role, out IDevice it); }
[Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IDevice { [PreserveSig] int Activate(ref Guid id, int ctx, IntPtr p, [MarshalAs(UnmanagedType.IUnknown)] out object it); }
[Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMeter { [PreserveSig] int GetPeakValue(out float peak); }
[Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IManager { int a(); int b(); [PreserveSig] int GetSessionEnumerator(out ISessions all); }
[Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface ISessions { [PreserveSig] int GetCount(out int n); [PreserveSig] int GetSession(int nth, [MarshalAs(UnmanagedType.IUnknown)] out object it); }
[Guid("bfb7ff88-7239-4fc9-8fa2-07c950be9c6d"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface ISession { int a(); int b(); int c(); int d(); int e(); int f(); int g(); int h(); int i(); int j(); int k(); [PreserveSig] int GetProcessId(out int id); }
public static class Heard {
  static object Get(int flow, string id) {
    IDevice at; if (((IEnumerator)new Enumerator()).GetDefaultAudioEndpoint(flow, 0, out at) != 0) return null;
    Guid what = new Guid(id); object it; return at.Activate(ref what, 23, IntPtr.Zero, out it) == 0 ? it : null;
  }
  public static float Game() {
    float loudest = -1; object m = Get(0, "77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"); if (m == null) return -2;
    ISessions all; ((IManager)m).GetSessionEnumerator(out all); int n; all.GetCount(out n);
    for (int i = 0; i < n; i++) { object one; all.GetSession(i, out one); int id; ((ISession)one).GetProcessId(out id);
      try { if (!Process.GetProcessById(id).ProcessName.StartsWith("java")) continue; } catch { continue; }
      float p; ((IMeter)one).GetPeakValue(out p); loudest = Math.Max(loudest, p); }
    return loudest;
  }
  public static float Microphone() { object m = Get(1, "C02216F6-8C67-4B5B-9D00-D008E73E0064"); if (m == null) return -2; float p; ((IMeter)m).GetPeakValue(out p); return p; }
}
'@
$game = -1.0; $mic = -1.0
$till = (Get-Date).AddSeconds($Seconds)
while ((Get-Date) -lt $till) { $game = [Math]::Max($game, [Heard]::Game()); $mic = [Math]::Max($mic, [Heard]::Microphone()); Start-Sleep -Milliseconds 50 }
"what the game plays: loudest {0:F3} of 1 (0 is silence, -1 means it plays nothing, -2 that there is no loudspeaker)" -f $game
"the microphone: loudest {0:F3} of 1 (-2 means there is none)" -f $mic
