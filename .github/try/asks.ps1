# Temporary: how often a datagram gets nowhere, and which ports Windows keeps.
"tcp and udp"; netsh int ipv4 show dynamicport udp; netsh int ipv4 show excludedportrange protocol=tcp; netsh int ipv4 show excludedportrange protocol=udp
# Two hundred right where the next ones come from, as Windows does for its own.
$t = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0); $t.Start(); $at = $t.LocalEndpoint.Port; $t.Stop()
if ($at -gt 63000) { $at = 50000 }; "from $at"
netsh int ipv4 add excludedportrange protocol=udp startport=$($at + 400) numberofports=200
netsh int ipv4 show excludedportrange protocol=udp
cargo test --no-default-features --test sandbox -- asks 2>&1
netsh int ipv4 show excludedportrange protocol=udp
Get-NetUDPEndpoint | Where-Object LocalPort -gt 40000 | Format-Table LocalAddress, LocalPort, OwningProcess
exit 0
