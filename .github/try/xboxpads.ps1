# Temporary: what Geode itself reads of a real kind of Xbox controller that is not there.
$ErrorActionPreference = 'Continue'
Add-Content src\launch\pads.rs @'

#[cfg(test)]
#[test]
fn what_there_is() {
    let mut plugged = Plugged::default();
    let (mut last, mut said) = (Vec::new(), 0);
    for turn in 0..600u32 {
        let how = if turn % 100 < 50 { [0xff, 0xff, 0xff, 0x7f] } else { [0; 4] };
        let mut shakes = [0; SLOTS * 4];
        shakes[..4].copy_from_slice(&how);
        let from = std::time::Instant::now();
        let now = plugged.turn(&shakes);
        if now != last && said < 60 {
            println!("{turn} after {:?}: {:02x?}", from.elapsed(), &now[..32]);
            said += 1;
        }
        last = now;
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
'@
cargo test --no-default-features --lib --no-run
. "$PSScriptRoot\driver.ps1"
$pad = Start-Process C:\Windows\SysWOW64\WindowsPowerShell\v1.0\powershell.exe -ArgumentList '-ExecutionPolicy', 'Bypass', '-File', "$PSScriptRoot\pads.ps1", '-Only', 'xbox' -PassThru -NoNewWindow -RedirectStandardOutput C:\vigem\pads.txt -RedirectStandardError C:\vigem\pads.err
Start-Sleep 30
Get-Content C:\vigem\pads.txt, C:\vigem\pads.err
cargo test --no-default-features --lib what_there_is -- --nocapture
Get-Content C:\vigem\shakes.txt -ErrorAction SilentlyContinue | Select-Object -First 12
Stop-Process -Id $pad.Id -Force
exit 0
