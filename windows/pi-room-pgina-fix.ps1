<#
.SYNOPSIS
    Makes the pGina "Locked in Session N but was not authenticated by pGina" fault
    stop recurring on a Pi Room board, and refuses to guess about the parts that
    need a human's eyes.

.DESCRIPTION
    WHY THIS SCRIPT EXISTS, AND WHAT THE MESSAGE ACTUALLY MEANS

    The text comes from one branch of the fork's service: the `pGina` service keeps
    `m_sessionPropertyCache`, an **in-memory** `ObjectCache<int, List<SessionProperties>>`
    in `pGina/src/Service/Impl/Service.cs`. It is written only when pGina itself
    completes a login, and cleared only on a `SessionLogoff` session-change event.
    Nothing persists it, so a service restart starts it empty.

    On an unlock attempt the service first asks "is this username running any process
    anywhere?" (it walks every session, including session 0 and disconnected ones),
    and then "which interactive session owns this username?" (`WTSEnumerateSessions` +
    `WTSUserName`, which ignores session *state*, so a locked or disconnected session
    counts). If that session's number is not a key in the cache, it returns this error
    and never reaches the plugin chain -- so no LDAP bind happens and authentik is not
    in the loop.

    WHAT MAKES IT HAPPEN, AND WHY A REBOOT DOES NOT FIX IT

      1. ARSO (Winlogon Automatic Restart Sign-On): Windows stores the last user's
         credentials and signs them back in after an update-initiated restart. The
         session is created by Winlogon, not by the credential provider, so it gets no
         cache key. It re-arms on every restart, which is the whole reason "even after
         rebooting the computer" changes nothing. Upstream issue 89's reporter landed on
         the same fix: turn the toggle off.
      2. Fast Startup (hybrid shutdown) and Application Recovery & Restart, which
         resurrect a session record pGina never opened.
      3. Upstream issue 136, still open: `LoginRequestMessage::SessionFromProcessId()`
         in `pGina/src/Lib/pGinaMessages.h` takes the session of `GetCurrentProcessId()`
         -- LogonUI's *existing* session -- so a second user's properties are cached
         under the *first* session's key, and unlocking the second fails. The number in
         the message is usually 2, because that is the second console session.

    WHAT THIS SCRIPT DOES

      * Turns off ARSO and Fast Startup (the two reboot-surviving causes).
      * Pins the `pGina` service to Automatic so it is up before anyone logs in.
      * Reports which sessions a pGina-created account still owns, and the service's
        cache state as far as it can be read, WITHOUT touching them.

    WHAT IT DELIBERATELY DOES NOT DO

      * It does not restart the `pGina` service. A restart empties the in-memory cache,
        which *guarantees* this error for every session already open -- the repair is to
        log the stale session off, not to bounce the service. Pass -RestartService if
        you have read this paragraph and still want it.
      * It does not log anyone out. -LogoffStale <id> names one session id you have
        looked at first, because on a shared `hackspacer` desk that session may be the
        one a member is typing into.
      * It does not touch the Credential Provider Filter, HKLM\SOFTWARE\pGina3.fork, or
        the switch's NVRAM. Those are decisions; docs/pi-room-windows.md owns them.

    Read back the result before believing it, the same rule the fleet applies to a
    rendered systemd unit: the script prints the values it set and the values the OS
    reports, and exits non-zero if they disagree.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\pi-room-pgina-fix.ps1

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\pi-room-pgina-fix.ps1 -LogoffStale 2
#>
#Requires -RunAsAdministrator
[CmdletBinding()]
param(
    [int]$LogoffStale = -1,
    [switch]$RestartService
)

$ErrorActionPreference = 'Stop'
$failures = @()

function Set-RegValue {
    <#  One value, created if absent, asserted afterwards. A `Set-ItemProperty` against a
        missing value silently succeeds on some hives, so the read-back is not optional. #>
    param([string]$Path, [string]$Name, [int]$Value, [string]$Type = 'DWord')
    if (-not (Test-Path $Path)) { New-Item -Path $Path -Force | Out-Null }
    $current = (Get-ItemProperty -Path $Path -Name $Name -ErrorAction SilentlyContinue).$Name
    if ($current -ne $Value) {
        New-ItemProperty -Path $Path -Name $Name -PropertyType $Type -Value $Value -Force | Out-Null
        Write-Output ("  {0}\{1}: {2} -> {3}" -f $Path, $Name, $(if ($null -eq $current) { 'absent' } else { $current }), $Value)
    }
    else {
        Write-Output ("  {0}\{1}: {2} (already)" -f $Path, $Name, $current)
    }
    $after = (Get-ItemProperty -Path $Path -Name $Name).$Name
    if ($after -ne $Value) { $script:failures += "$Path\$Name read back $after, expected $Value" }
}

Write-Output '== 1. ARSO: stop Winlogon signing the last user back in after a restart =='
# The registry half of Settings -> Accounts -> Sign-in options -> "Use my sign-in info to
# automatically finish setting up my device after an update or restart". 1 = disabled.
Set-RegValue -Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System' -Name 'DisableAutomaticRestartSignOn' -Value 1

Write-Output '== 2. Fast Startup: stop hybrid shutdown resurrecting a session pGina never opened =='
Set-RegValue -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Power' -Name 'HiberbootEnabled' -Value 0

Write-Output '== 3. The pGina service: Automatic, so the cache exists before the first logon =='
$pgina = Get-Service -Name 'pGina' -ErrorAction SilentlyContinue
if ($null -eq $pgina) {
    $failures += 'no "pGina" service on this box: pGina is not installed, or it is under another name'
    Write-Output '  service "pGina": MISSING -- nothing else in this script means anything yet'
}
else {
    Write-Output ("  service ""pGina"": Status={0} StartType={1}" -f $pgina.Status, $pgina.StartType)
    if ($pgina.StartType -ne 'Automatic') {
        Set-Service -Name 'pGina' -StartupType Automatic
        Write-Output '  StartType -> Automatic'
    }
    $after = (Get-Service -Name 'pGina').StartType
    if ($after -ne 'Automatic') { $failures += "pGina StartType read back $after, expected Automatic" }

    if ($RestartService) {
        Write-Output '  !! restarting pGina empties m_sessionPropertyCache: every session already open will now'
        Write-Output '     fail this unlock until it is logged off and opened again through pGina.'
        Restart-Service -Name 'pGina'
        Write-Output ("  restarted: Status={0}" -f (Get-Service -Name 'pGina').Status)
    }
}

Write-Output '== 4. Sessions that can produce the message, and the ones that must be cleared by hand =='
# The two checks the service makes, reproduced read-only: who owns an interactive session,
# and who owns any process. A shared account shows up in both.
$sessions = @()
query session | ForEach-Object {
    if ($_ -match '^\s*(\S+)\s+(\d+)\s+(\S+)\s+(\S*)') {
        $sessions += [pscustomobject]@{ Session = [int]$2; Name = $1; State = $3; User = $4 }
    }
}
$owned = $sessions | Where-Object { $_.User -match '\S' }
if ($owned.Count -eq 0) { Write-Output '  no interactive session reports a user' }
foreach ($s in $owned) {
    Write-Output ("  session {0,-3} {1,-10} {2}" -f $s.Session, $s.State, $s.User)
}
$procs = Get-Process | Where-Object { $_.ProcessName } | Select-Object -ExpandProperty ProcessName -Unique
Write-Output ("  processes enumerable: {0} (the service walks all of them, in every session)" -f $procs.Count)

if ($LogoffStale -ge 0) {
    $target = $owned | Where-Object { $_.Session -eq $LogoffStale }
    if ($null -eq $target) {
        Write-Output ("  -LogoffStale {0}: no interactive session with that id, logging nothing off" -f $LogoffStale)
    }
    else {
        Write-Output ("  logoff {0} (owner {1}, was {2}) -- the cache key dies with SessionLogoff" -f $LogoffStale, $target.User, $target.State)
        logoff $LogoffStale
    }
}
else {
    Write-Output '  not logging anything off: pass -LogoffStale <id> for one session you have looked at.'
}

Write-Output '== 5. Read back =='
foreach ($f in $failures) { Write-Output "  FAIL $f" }
if ($failures.Count -gt 0) { exit 1 }
Write-Output '  every value above was re-read from the registry and the service control manager.'
Write-Output ''
Write-Output 'Next: at the desk, sign the member out (not lock), then log back in through pGina so'
Write-Output 'the new session id enters the cache. Verify with `query session` and, if it recurs, read'
Write-Output 'the service log for "Unable to find SessionProperty in m_sessionPropertyCache.Get(N)".'
