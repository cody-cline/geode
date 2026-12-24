# Temporary: who may open a device, and starting something as somebody with no rights.
Add-Type @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class N {
  [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)] static extern IntPtr CreateFileW(string n, uint a, uint s, IntPtr sa, uint c, uint f, IntPtr t);
  [DllImport("kernel32")] static extern bool CloseHandle(IntPtr h);
  [DllImport("advapi32")] static extern int GetSecurityInfo(IntPtr h, int type, int what, IntPtr o, IntPtr g, IntPtr d, IntPtr s, out IntPtr sd);
  [DllImport("advapi32", CharSet=CharSet.Unicode)] static extern bool ConvertSecurityDescriptorToStringSecurityDescriptorW(IntPtr sd, int rev, int what, out IntPtr s, out int len);
  public static string Who(string path) {
    IntPtr h = CreateFileW(path, 0x20000, 7, IntPtr.Zero, 3, 0, IntPtr.Zero);
    if (h == new IntPtr(-1)) return "cannot open: " + Marshal.GetLastWin32Error();
    IntPtr sd, s; int len;
    int e = GetSecurityInfo(h, 1, 0x17, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, out sd);
    CloseHandle(h);
    if (e != 0) return "cannot read: " + e;
    ConvertSecurityDescriptorToStringSecurityDescriptorW(sd, 1, 0x17, out s, out len);
    return Marshal.PtrToStringUni(s);
  }
  [DllImport("cfgmgr32", CharSet=CharSet.Unicode)] static extern int CM_Get_Device_Interface_List_SizeW(out int len, ref Guid g, string id, int flags);
  [DllImport("cfgmgr32", CharSet=CharSet.Unicode)] static extern int CM_Get_Device_Interface_ListW(ref Guid g, string id, char[] buf, int len, int flags);
  public static string[] Paths(string guid) {
    Guid g = new Guid(guid); int len;
    if (CM_Get_Device_Interface_List_SizeW(out len, ref g, null, 0) != 0) return new string[0];
    char[] buf = new char[len];
    if (CM_Get_Device_Interface_ListW(ref g, null, buf, len, 0) != 0) return new string[0];
    return new string(buf).Split(new[]{'\0'}, StringSplitOptions.RemoveEmptyEntries);
  }
  [DllImport("user32")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32")] public static extern void mouse_event(int what, int x, int y, int d, IntPtr e);
  [DllImport("user32", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string n);
  [DllImport("user32")] public static extern IntPtr GetForegroundWindow();
  [DllImport("advapi32", SetLastError=true)] static extern bool SaferCreateLevel(int scope, int level, int flags, out IntPtr h, IntPtr r);
  [DllImport("advapi32", SetLastError=true)] static extern bool SaferComputeTokenFromLevel(IntPtr level, IntPtr token, out IntPtr made, int flags, IntPtr r);
  [DllImport("advapi32", CharSet=CharSet.Unicode)] static extern bool ConvertStringSidToSidW(string s, out IntPtr sid);
  [DllImport("advapi32", SetLastError=true)] static extern bool SetTokenInformation(IntPtr t, int what, ref LABEL l, int len);
  struct LABEL { public IntPtr sid; public int attributes; }
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] struct SI { public int cb; public string a, b, c; public int d, e, f, g, h, i, j, k; public short l, m; public IntPtr n, o, p, q; }
  struct PI { public IntPtr p, t; public int pid, tid; }
  [DllImport("advapi32", CharSet=CharSet.Unicode, SetLastError=true)] static extern bool CreateProcessAsUserW(IntPtr t, string app, StringBuilder line, IntPtr pa, IntPtr ta, bool inherit, int flags, IntPtr env, string dir, ref SI si, out PI pi);
  [DllImport("kernel32")] static extern int WaitForSingleObject(IntPtr h, int ms);
  public static string Plain(string line, int ms) {
    IntPtr level, token;
    if (!SaferCreateLevel(2, 0x20000, 1, out level, IntPtr.Zero)) return "level " + Marshal.GetLastWin32Error();
    if (!SaferComputeTokenFromLevel(level, IntPtr.Zero, out token, 0, IntPtr.Zero)) return "token " + Marshal.GetLastWin32Error();
    LABEL l = new LABEL(); ConvertStringSidToSidW("S-1-16-8192", out l.sid); l.attributes = 0x20;
    if (!SetTokenInformation(token, 25, ref l, Marshal.SizeOf(typeof(LABEL)) + 12)) return "label " + Marshal.GetLastWin32Error();
    SI si = new SI(); si.cb = Marshal.SizeOf(typeof(SI)); PI pi;
    if (!CreateProcessAsUserW(token, null, new StringBuilder(line), IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, "C:\\try", ref si, out pi)) return "start " + Marshal.GetLastWin32Error();
    return WaitForSingleObject(pi.p, ms) == 0 ? "ended" : "still running";
  }
}
'@
