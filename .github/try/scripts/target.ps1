# target.ps1 [files]: whether a drop would reach Minecraft's window, and with `files` has it take them the older way.
Add-Type @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class T {
  [DllImport("user32", CharSet=CharSet.Unicode)] public static extern IntPtr GetPropW(IntPtr w, string n);
  [DllImport("user32")] public static extern IntPtr GetWindowLongPtrW(IntPtr w, int i);
  [DllImport("shell32")] public static extern void DragAcceptFiles(IntPtr w, bool yes);
  [DllImport("user32", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr w, StringBuilder s, int n);
  delegate bool Each(IntPtr w, IntPtr l); delegate int Prop(IntPtr w, IntPtr n, IntPtr v, IntPtr l);
  [DllImport("user32")] static extern int EnumPropsExW(IntPtr w, Prop f, IntPtr l);
  public static string Props(IntPtr w) { var s = new StringBuilder(); EnumPropsExW(w, (a, n, v, l) => { s.Append((n.ToInt64() >> 16) == 0 ? "#" + n : Marshal.PtrToStringUni(n)).Append('=').Append(v).Append(' '); return 1; }, IntPtr.Zero); return s.ToString(); }
}
'@
$w = (Get-Process java, javaw -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle -like 'Minecraft*' } | Select-Object -First 1).MainWindowHandle
$c = New-Object System.Text.StringBuilder 200; [T]::GetClassNameW($w, $c, 200) | Out-Null
if ($args -contains 'files') { [T]::DragAcceptFiles($w, $true) }
"class $c, OLE target $([T]::GetPropW($w, 'OleDropTargetInterface')), takes files $(([long][T]::GetWindowLongPtrW($w, -20) -band 0x10) -ne 0), has $([T]::Props($w))"
