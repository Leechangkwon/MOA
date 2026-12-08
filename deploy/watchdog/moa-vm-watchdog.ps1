# MOA Windows Host Watchdog (Hyper-V / WSL2 -> MOA webhook).
# Config-driven replacement for standalone vm-watchdog.ps1.
# Reads settings from C:\ProgramData\moa-watchdog\config.json (no embedded secrets).
param(
    [string]$ConfigPath = 'C:\ProgramData\moa-watchdog\config.json',
    [switch]$Once,
    [switch]$Force
)

$ErrorActionPreference = 'Continue'

function Write-WatchdogLog {
    param([string]$LogFile, [string]$Message)
    $line = "$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') $Message"
    $dir = Split-Path -Parent $LogFile
    if (-not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
    }
    $line | Out-File -FilePath $LogFile -Append -Encoding utf8
}

function Send-MoaWatchdogEvent {
    param(
        [string]$WebhookUrl,
        [string]$Token,
        [string]$Source,
        [string]$Target,
        [string]$EventType,
        [string]$Severity,
        [string]$Title,
        [string]$Detail,
        [string]$RecoveryAction
    )
    if (-not $WebhookUrl -or -not $Token) { return $false }
    $payload = @{
        event_id        = [guid]::NewGuid().ToString()
        event_type      = $EventType
        severity        = $Severity
        source          = $Source
        target          = $Target
        title           = $Title
        detail          = $Detail
        recovery_action = $RecoveryAction
        timestamp       = (Get-Date).ToString('yyyy-MM-ddTHH:mm:ssK')
    } | ConvertTo-Json -Compress

    try {
        Invoke-RestMethod -Uri $WebhookUrl -Method Post `
            -Headers @{ Authorization = "Bearer $Token" } `
            -ContentType 'application/json; charset=utf-8' `
            -Body $payload -TimeoutSec 10 | Out-Null
        return $true
    } catch {
        return $false
    }
}

function Test-TcpPort {
    param([string]$HostName, [int]$Port)
    $client = New-Object Net.Sockets.TcpClient
    try {
        $ar = $client.BeginConnect($HostName, $Port, $null, $null)
        $ok = $ar.AsyncWaitHandle.WaitOne(2000)
        return ($ok -and $client.Connected)
    } catch {
        return $false
    } finally {
        $client.Close()
    }
}

if (-not (Test-Path -LiteralPath $ConfigPath)) {
    Write-Output "Config file not found: $ConfigPath (see deploy/watchdog/config.example.json)"
    exit 0
}

$cfg = Get-Content -LiteralPath $ConfigPath -Raw -Encoding utf8 | ConvertFrom-Json
$logFile = if ($cfg.log_file) { $cfg.log_file } else { 'C:\ProgramData\moa-watchdog\watchdog.log' }
$stateFile = if ($cfg.state_file) { $cfg.state_file } else { 'C:\ProgramData\moa-watchdog\state.json' }
$source = if ($cfg.source_name) { $cfg.source_name } else { $env:COMPUTERNAME }
$webhookUrl = $cfg.webhook_url
$token = if ($cfg.webhook_token_env) { [Environment]::GetEnvironmentVariable($cfg.webhook_token_env) } else { '' }
$cooldownMin = if ($cfg.cooldown_min) { [int]$cfg.cooldown_min } else { 15 }

$state = @{}
if (Test-Path -LiteralPath $stateFile) {
    try {
        $raw = Get-Content -LiteralPath $stateFile -Raw -Encoding utf8 | ConvertFrom-Json
        foreach ($p in $raw.PSObject.Properties) { $state[$p.Name] = $p.Value }
    } catch { }
}

if ($cfg.wsl_distro) {
    $isRunning = $false
    $runningList = & wsl.exe -l --running -q 2>$null
    foreach ($line in $runningList) {
        if (($line -replace "`0", '').Trim() -eq $cfg.wsl_distro) { $isRunning = $true }
    }
    $prevWsl = if ($state['wsl']) { $state['wsl'].status } else { 'ok' }
    if (-not $isRunning) {
        Write-WatchdogLog -LogFile $logFile -Message "WSL $($cfg.wsl_distro) not running; attempting start"
        if ($cfg.wsl_keepalive_task) {
            try { Start-ScheduledTask -TaskName $cfg.wsl_keepalive_task -ErrorAction Stop } catch { }
        }
        $null = Send-MoaWatchdogEvent -WebhookUrl $webhookUrl -Token $token -Source $source `
            -Target $cfg.wsl_distro -EventType 'incident' -Severity 'crit' `
            -Title "WSL 배포($($cfg.wsl_distro)) 중단 감지" `
            -Detail 'MOA-WSL2-KeepAlive 재기동을 시도했습니다.' -RecoveryAction 'start-scheduled-task'
        $state['wsl'] = @{ status = 'down'; last_at = (Get-Date).ToString('o') }
    } else {
        if ($prevWsl -eq 'down') {
            $null = Send-MoaWatchdogEvent -WebhookUrl $webhookUrl -Token $token -Source $source `
                -Target $cfg.wsl_distro -EventType 'recovery' -Severity 'ok' `
                -Title "WSL 배포($($cfg.wsl_distro)) 복구 완료" `
                -Detail 'Running 상태 복귀를 확인했습니다.' -RecoveryAction 'start-scheduled-task'
        }
        $state['wsl'] = @{ status = 'ok'; last_at = (Get-Date).ToString('o') }
    }
}

foreach ($vmName in @($cfg.hyperv_vms)) {
    if (-not $vmName) { continue }
    $vm = Get-VM -Name $vmName -ErrorAction SilentlyContinue
    if (-not $vm -or $vm.State -ne 'Running') { continue }
    $ad = Get-VMNetworkAdapter -VMName $vmName -ErrorAction SilentlyContinue | Select-Object -First 1
    $ip = @($ad.IPAddresses | Where-Object { $_ -match '^\d+\.' })[0]
    $ok = $false
    if ($ip) { $ok = Test-TcpPort -HostName $ip -Port 22 }
    $prev = if ($state[$vmName]) { $state[$vmName].status } else { 'ok' }
    $prevBounceStr = if ($state[$vmName] -and $state[$vmName].last_bounce) { [string]$state[$vmName].last_bounce } else { '' }

    if (-not $ok) {
        $lastBounce = if ($prevBounceStr) { [datetime]$prevBounceStr } else { [datetime]::MinValue }
        $canBounce = $Force -or (((Get-Date) - $lastBounce).TotalMinutes -ge $cooldownMin)
        $nextBounceStr = $prevBounceStr
        if ($canBounce -and $cfg.vm_switch) {
            Disconnect-VMNetworkAdapter -VMName $vmName -ErrorAction SilentlyContinue
            Start-Sleep -Seconds 2
            Connect-VMNetworkAdapter -VMName $vmName -SwitchName $cfg.vm_switch -ErrorAction SilentlyContinue
            Write-WatchdogLog -LogFile $logFile -Message "Reconnected VM adapter: $vmName"
            $nextBounceStr = (Get-Date).ToString('o')
        }
        $state[$vmName] = @{ status = 'down'; last_bounce = $nextBounceStr }
        if ($prev -eq 'ok') {
            $null = Send-MoaWatchdogEvent -WebhookUrl $webhookUrl -Token $token -Source $source `
                -Target $vmName -EventType 'incident' -Severity 'crit' `
                -Title "Hyper-V VM($vmName) SSH 응답 없음" `
                -Detail '네트워크 어댑터 재연결을 수행했습니다.' -RecoveryAction 'reconnect-vm-nic'
        }
    } else {
        if ($prev -eq 'down') {
            $null = Send-MoaWatchdogEvent -WebhookUrl $webhookUrl -Token $token -Source $source `
                -Target $vmName -EventType 'recovery' -Severity 'ok' `
                -Title "Hyper-V VM($vmName) 연결 복구 완료" `
                -Detail "SSH(${ip}:22) 정상 응답 확인" -RecoveryAction 'reconnect-vm-nic'
        }
        $state[$vmName] = @{ status = 'ok'; last_bounce = $prevBounceStr }
    }
}

$stateDir = Split-Path -Parent $stateFile
if (-not (Test-Path -LiteralPath $stateDir)) {
    New-Item -ItemType Directory -Force -Path $stateDir | Out-Null
}
$state | ConvertTo-Json -Depth 4 | Out-File -FilePath $stateFile -Encoding utf8
