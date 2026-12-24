# Drops a file on Minecraft's window, as Explorer would.
param([string]$File)
Add-Type @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class Drop {
  [DllImport("user32")] static extern bool PostMessageW(IntPtr w, uint m, IntPtr a, IntPtr b);
  [DllImport("kernel32", SetLastError=true)] static extern IntPtr GlobalAlloc(uint f, UIntPtr n);
  [DllImport("kernel32")] static extern IntPtr GlobalLock(IntPtr h);
  [DllImport("kernel32")] static extern bool GlobalUnlock(IntPtr h);
  public static bool It(IntPtr window, string file) {
    byte[] name = Encoding.Unicode.GetBytes(file + "\0\0");
    IntPtr h = GlobalAlloc(0x2042, (UIntPtr)(20 + name.Length)); IntPtr p = GlobalLock(h);
    Marshal.WriteInt32(p, 0, 20); Marshal.WriteInt32(p, 4, 50); Marshal.WriteInt32(p, 8, 50); Marshal.WriteInt32(p, 12, 0); Marshal.WriteInt32(p, 16, 1);
    Marshal.Copy(name, 0, p + 20, name.Length); GlobalUnlock(h);
    return PostMessageW(window, 0x233, h, IntPtr.Zero);
  }
}
'@
$game = Get-Process java, javaw -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle -like 'Minecraft*' } | Select-Object -First 1
"dropped on $($game.MainWindowTitle): $([Drop]::It($game.MainWindowHandle, $File))"
