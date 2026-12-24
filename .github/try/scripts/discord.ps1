# TEMPORARY: a Discord that is not one, which writes down what it hears.
param([string]$Out)
Add-Type -TypeDefinition @'
using System; using System.IO; using System.IO.Pipes; using System.Text; using System.Text.RegularExpressions; using System.Threading;
public static class Discord {
  static object turn = new object();
  static void Note(string file, string what) { lock (turn) File.AppendAllText(file, DateTime.Now.ToString("HH:mm:ss") + " " + what + "\n"); }
  static byte[] Get(Stream s, int n) { var b = new byte[n]; for (int at = 0; at < n;) { int m = s.Read(b, at, n - at); if (m <= 0) throw new EndOfStreamException(); at += m; } return b; }
  static void Put(Stream s, int op, string t) { var b = Encoding.UTF8.GetBytes(t); var all = new byte[8 + b.Length]; BitConverter.GetBytes(op).CopyTo(all, 0); BitConverter.GetBytes(b.Length).CopyTo(all, 4); b.CopyTo(all, 8); s.Write(all, 0, all.Length); s.Flush(); }
  public static void Listen(string file) {
    Note(file, "started"); int all = 0;
    for (int n = 0; n < 8; n++) new Thread(() => { while (true) {
      var pipe = new NamedPipeServerStream("discord-ipc-0", PipeDirection.InOut, 16, PipeTransmissionMode.Byte, PipeOptions.None);
      int nth = 0;
      try {
        pipe.WaitForConnection(); nth = Interlocked.Increment(ref all);
        while (true) {
          int op = BitConverter.ToInt32(Get(pipe, 4), 0), length = BitConverter.ToInt32(Get(pipe, 4), 0);
          string said = Encoding.UTF8.GetString(Get(pipe, length)); Note(file, "#" + nth + " op " + op + " " + said);
          if (op == 0) Put(pipe, 1, "{\"cmd\":\"DISPATCH\",\"data\":{\"v\":1,\"config\":{\"cdn_host\":\"cdn.discordapp.com\",\"api_endpoint\":\"//discord.com/api\",\"environment\":\"production\"},\"user\":{\"id\":\"53908232506183680\",\"username\":\"made.up\",\"discriminator\":\"0\",\"global_name\":\"Made Up\",\"avatar\":null,\"bot\":false,\"flags\":0,\"premium_type\":0}},\"evt\":\"READY\",\"nonce\":null}");
          if (op == 1) Put(pipe, 1, "{\"cmd\":" + Regex.Match(said, "\"cmd\"\\s*:\\s*(\"[^\"]*\")").Groups[1].Value + ",\"data\":null,\"evt\":null,\"nonce\":" + (Regex.IsMatch(said, "\"nonce\"") ? Regex.Match(said, "\"nonce\"\\s*:\\s*(\"[^\"]*\"|-?\\d+)").Groups[1].Value : "null") + "}");
          if (op == 3) Put(pipe, 4, said);
        }
      } catch (Exception e) { Note(file, "#" + nth + " over " + e.GetType().Name); }
      pipe.Dispose();
    } }).Start();
    Thread.Sleep(-1);
  }
}
'@
[Discord]::Listen($Out)
