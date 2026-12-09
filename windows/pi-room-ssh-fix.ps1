<#
.SYNOPSIS
    Makes SSH answer on a Pi Room Windows board, and keep answering after a reboot,
    without opening the box to the whole VLAN.

.DESCRIPTION
    WHY THIS SCRIPT EXISTS

    Three different silences look identical from the network, and only two of them are
    a service problem:

      * TCP connect returns in ~1 ms with RST  -> the host is up, sshd is NOT listening.
      * TCP connect times out at the full bound, and the router's ARP entry for the
        address is REACHABLE                      -> the host is up and the packet is
        being dropped by the inbound filter.
      * TCP connect times out, and the router's ARP entry is FAILED/INCOMPLETE
                                                 -> nobody owns that address right now:
        the board is off, asleep, or on another VLAN.

    `common/dns-records.nix` holds the reservation and the MACs; `just
    pi-room-win-check` asks all three questions and prints one verdict per board, so an
    unpowered desk is never counted as a failure or a pass (AGENTS.md rule 31: silence
    is `unknown`, never `ok`). This script fixes the middle two.

    WHY THE FIREWALL GETS PUT BACK ON, NOT OFF

    The state this replaced was "the firewall profile is disabled", which did make ping
    and 22 answer -- and it also answered 135, 139, 445 and 3389 from a LAN position
    within a millisecond on every live board. That is the RPC/SMB/RDP surface, on a
    box whose local `hackspacer` account mirrors the space's directory, on a VLAN that
    `machines/pi-room-sys/README.md` describes as reachable by "anyone who can PXE
    gets an initrd with an SSH server ... a root shell on the emergency console with no
    password". So this script re-enables the profile and opens exactly two things, to
    exactly two subnets: inbound TCP 22 and inbound ICMP echo.

    WHY A REBOOT USED TO BREAK IT

    `Add-WindowsCapability -Online -GroupName OpenSSH~~~~Server` installs `sshd` with
    StartType Manual and stopped. Installing the server is not starting it, and nothing
    survives a boot until the start type is Automatic -- which is why "I made sure every
    install had OpenSSH" and "it stopped working after the reboot" are both true.

    WHAT IT DELIBERATELY DOES NOT DO

      * It never disables host key verification, and never writes
        `StrictHostKeyChecking=no` anywhere. The pin is `common/ssh-known-hosts.nix`,
        rendered to `/etc/ssh/ssh_known_hosts` -- the one file every ssh reads.
      * It does not create a user, set a password, or print a secret.
      * It does not rewrite `administrators_authorized_keys`' ACL unless -FixAcl is
        passed, because that ACL being wrong is a *different* fault (22 answers, then
        "Permission denied" for an admin) and fixing it is a visible decision.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\pi-room-ssh-fix.ps1

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\pi-room-ssh-fix.ps1 -LanSubnets 10.3.14.0/24,10.3.1.0/24
#>
#Requires -RunAsAdministrator
[CmdletBinding()]
param(
    [string[]]$LanSubnets = @('10.3.14.0/24', '10.3.1.0/24'),
    [switch]$FixAcl
)

$ErrorActionPreference = 'Stop'
$failures = @()

Write-Output '== 1. sshd: present, running, and Automatic (the reboot-surviving part) =='
$sshd = Get-Service -Name 'sshd' -ErrorAction SilentlyContinue
if ($null -eq $sshd) {
    $failures += 'no "sshd" service: the OpenSSH Server capability is not installed on this install'
    Write-Output '  service "sshd": MISSING -- Add-WindowsCapability -Online -GroupName OpenSSH~~~~Server, then re-run'
}
else {
    Write-Output ("  service ""sshd"": Status={0} StartType={1}" -f $sshd.Status, $sshd.StartType)
    if ($sshd.StartType -ne 'Automatic') {
        Set-Service -Name 'sshd' -StartupType Automatic
        Write-Output '  StartType -> Automatic (this is the half that survives a reboot)'
    }
    if ($sshd.Status -ne 'Running') {
        Start-Service -Name 'sshd'
        Write-Output '  Start-Service'
    }
    $after = Get-Service -Name 'sshd'
    if ($after.StartType -ne 'Automatic') { $failures += "sshd StartType read back $($after.StartType)" }
    if ($after.Status -ne 'Running')      { $failures += "sshd Status read back $($after.Status)" }
}

Write-Output '== 2. Firewall profiles: back ON (a disabled profile is how 135/139/445/3389 got exposed) =='
foreach ($p in Get-NetFirewallProfile) {
    $state = if ($p.Enabled) { 'True' } else { 'False  <-- re-enabling' }
    Write-Output ("  profile {0,-8} Enabled={1}" -f $p.Name, $state)
    if (-not $p.Enabled) { Set-NetFirewallProfile -Name $p.Name -Enabled True }
}
foreach ($p in Get-NetFirewallProfile) {
    if (-not $p.Enabled) { $failures += "profile $($p.Name) still disabled after Set-NetFirewallProfile" }
}

Write-Output '== 3. Inbound SSH: only TCP 22, only from the subnets this flake owns =='
$rule = Get-NetFirewallRule -Name 'OpenSSH-Server-In-TCP' -ErrorAction SilentlyContinue
if ($null -eq $rule) {
    $failures += 'no OpenSSH-Server-In-TCP rule: sshd is installed without its firewall rule, or it was removed'
    Write-Output '  rule OpenSSH-Server-In-TCP: MISSING'
}
else {
    Write-Output ("  rule: Enabled={0} Profile={1} RemoteAddress={2}" -f $rule.Enabled, $rule.Profile, ($rule.RemoteAddress -join ','))
    Set-NetFirewallRule -Name 'OpenSSH-Server-In-TCP' -Enabled True -Profile Any -RemoteAddress $LanSubnets
    $r = Get-NetFirewallRule -Name 'OpenSSH-Server-In-TCP'
    Write-Output ("  after: Enabled={0} Profile={1} RemoteAddress={2}" -f $r.Enabled, $r.Profile, ($r.RemoteAddress -join ','))
    if (-not $r.Enabled)                     { $failures += 'OpenSSH-Server-In-TCP still disabled' }
    if ($r.Profile -ne 'Any')                { $failures += "OpenSSH-Server-In-TCP Profile=$($r.Profile), expected Any (Public boxes read neither Domain nor Private)" }
    if (@($r.RemoteAddress) -notcontains '10.3.14.0/24') { $failures += "OpenSSH-Server-In-TCP RemoteAddress=$($r.RemoteAddress -join ',') did not take" }
}

Write-Output '== 4. ICMP echo: enabled on the private profiles, by discovery, not by guessed name =='
# The rule name differs between Windows versions, so it is looked up by display group
# rather than hardcoded. Enabling the whole group would also open 139/445, so only the
# four echo-request rows are touched.
$icmp = Get-NetFirewallRule -DisplayGroup 'File and Printer Sharing' | Where-Object { $_.Name -like '*ICMP4-ER-Req*' }
if (@($icmp).Count -eq 0) {
    $failures += 'no *ICMP4-ER-Req* rule found under "File and Printer Sharing": the group name differs on this build'
    Write-Output '  ICMPv4 echo-request: NOT FOUND'
}
else {
    foreach ($r in $icmp) {
        Write-Output ("  {0,-34} Enabled={1,-7} Profile={2}" -f $r.Name, $r.Enabled, $r.Profile)
        if ($r.Profile -eq 'Disabled') { continue }
        Enable-NetFirewallRule -Name $r.Name -Profile Private,Domain
    }
    foreach ($r in (Get-NetFirewallRule -DisplayGroup 'File and Printer Sharing' | Where-Object { $_.Name -like '*ICMP4-ER-Req*' })) {
        if (-not $r.Enabled) { $failures += "$($r.Name) still disabled" }
    }
}

Write-Output '== 5. administrators_authorized_keys: present? ACL tight? (a wrong ACL is a different fault) =='
$ak = Join-Path $env:ProgramData 'ssh\administrators_authorized_keys'
if (Test-Path $ak) {
    $acl = Get-Acl $ak
    $bad = $acl.Access | Where-Object { $_.IdentityReference -notmatch 'NT AUTHORITY\\(SYSTEM|Administrators)|BUILTIN\\Administrators' -and $_.AccessControlType -eq 'Allow' }
    Write-Output ("  {0}: exists, {1} access entry(ies), {2} not SYSTEM/Administrators" -f $ak, @($acl.Access).Count, @($bad).Count)
    if (@($bad).Count -gt 0) {
        Write-Output '  !! Windows OpenSSH refuses an admin key file readable by anyone else: 22 answers, then "Permission denied".'
        if ($FixAcl) {
            $na = New-Object System.Security.AccessControl.FileSecurity
            $na.SetSecurityDescriptorSddlForm('O:BAD:(A;;GA;;;SY)(A;;GA;;;BA)')
            Set-Acl -Path $ak -AclObject $na
            Write-Output '  ACL -> O:BAD:(A;;GA;;;SY)(A;;GA;;;BA)'
        }
        else { $failures += "$ak grants access outside SYSTEM/Administrators; pass -FixAcl after reading this" }
    }
}
else {
    Write-Output "  $ak: absent -- key logins for admin accounts will not work (password or a non-admin account still can)"
}

Write-Output '== 6. Read back: what the OS reports it is listening on =='
$listen = @(Get-NetTCPConnection -LocalPort 22 -State Listen -ErrorAction SilentlyContinue)
if ($listen.Count -eq 0) {
    $failures += 'nothing is LISTENing on 22 although sshd reports Running'
    Write-Output '  Listen 0.0.0.0:22: NONE'
}
else {
    foreach ($l in $listen) { Write-Output ("  Listen {0}:{1} pid={2}" -f $l.LocalAddress, $l.LocalPort, $l.OwningProcess) }
}

Write-Output '== 7. Verdict =='
foreach ($f in $failures) { Write-Output "  FAIL $f" }
if ($failures.Count -gt 0) { exit 1 }
Write-Output '  sshd Automatic+Running, profile on, 22 open to the LAN subnets only, echo enabled, socket bound.'
Write-Output ''
Write-Output 'Next (from a flake box, never with host-key checking relaxed): just pi-room-win-check'
Write-Output 'and then enroll the key with `just known-hosts` so the pin in common/ssh-known-hosts.nix'
Write-Output 'names this address. Until then `REMOTE HOST IDENTIFICATION HAS CHANGED!` is expected here:'
Write-Output 'the address used to answer as the netboot image, whose host key is a committed constant.'
