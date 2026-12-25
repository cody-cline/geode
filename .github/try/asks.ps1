# Temporary: how often a datagram gets nowhere, and which ports Windows keeps.
"tcp and udp"; netsh int ipv4 show dynamicport udp; netsh int ipv4 show excludedportrange protocol=tcp; netsh int ipv4 show excludedportrange protocol=udp
cargo test --no-default-features --test sandbox -- asks 2>&1
netsh int ipv4 show excludedportrange protocol=udp
Get-NetUDPEndpoint | Where-Object LocalPort -gt 40000 | Format-Table LocalAddress, LocalPort, OwningProcess
exit 0
