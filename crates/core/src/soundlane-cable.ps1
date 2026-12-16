# Manages only Soundlane's devices and the four attach tasks from its legacy build.
param([string]$User, [ValidateRange(0,2)][int]$Cables, [ValidateSet('configure','repair')][string]$Action)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$result = Join-Path $PSScriptRoot 'result.txt'

function Remove-Task([string]$Name) {
    if (Get-ScheduledTask -TaskPath '\' -TaskName $Name -ErrorAction SilentlyContinue) {
        Unregister-ScheduledTask -TaskPath '\' -TaskName $Name -Confirm:$false
    }
}

function Remove-CableDevice([string]$Serial, [string]$Product) {
    # Match the precise USB instance serial. MMDevice entries can outlive the USB composite node.
    $root = "USB\VID_1209&PID_0001\$Serial"
    $endpointPattern = '\((?:\d+- )?' + [regex]::Escape($Product) + '\)$'
    $devices = @($script:inventory | Where-Object {
        $_.InstanceId -eq $root -or (
            $_.InstanceId -like 'SWD\MMDEVAPI\*' -and $_.FriendlyName -match $endpointPattern
        )
    })
    foreach ($device in $devices | Sort-Object { $_.InstanceId -eq $root }) {
        $instance = $device.InstanceId
        $output = & pnputil.exe /remove-device $instance 2>&1
        if ($LASTEXITCODE -ne 0 -and (Get-PnpDevice -InstanceId $instance -ErrorAction SilentlyContinue)) {
            throw "Windows could not remove $Product. $($output -join ' ')"
        }
    }
}

try {
    $usbip = Join-Path $env:ProgramFiles 'USBip\usbip.exe'
    $script:inventory = @(Get-PnpDevice -ErrorAction Stop)
    for ($i = 4; $i -ge 1; $i--) {
        $legacy = if ($i -eq 1) { 'Faderust Cable' } else { "Faderust Cable $i" }
        Remove-Task $legacy
        Remove-CableDevice ('{0:0000}' -f $i) $legacy
        if ($i -gt $Cables -or $Action -eq 'repair') {
            $name = "Soundlane Virtual $i"
            Remove-Task $name
            Remove-CableDevice ('SL{0:0000}' -f $i) $name
        }
    }
    if ($Cables -eq 0) { exit 0 }
    if (!(Test-Path -LiteralPath $usbip)) {
        $url = 'https://github.com/vadimgrn/usbip-win2/releases/download/v.0.9.8.1/USBip-0.9.8.1-x64.exe'
        $sha = '38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a'
        $file = Join-Path $PSScriptRoot 'usbip-setup.exe'
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $file
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash -ne $sha) {
            throw 'The virtual audio driver download did not match its verified checksum.'
        }
        $p = Start-Process -FilePath $file -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-' -Wait -PassThru
        if ($p.ExitCode -ne 0 -or !(Test-Path -LiteralPath $usbip)) {
            throw "The virtual audio driver could not be installed. Exit code $($p.ExitCode)."
        }
    }
    $principal = New-ScheduledTaskPrincipal -UserId $User -LogonType Interactive -RunLevel Highest
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Minutes 5)
    for ($i = 1; $i -le $Cables; $i++) {
        $name = "Soundlane Virtual $i"
        if (Get-ScheduledTask -TaskPath '\' -TaskName $name -ErrorAction SilentlyContinue) { continue }
        $task = New-ScheduledTaskAction -Execute $usbip -Argument "attach -r 127.0.0.1 -b 1-$i"
        Register-ScheduledTask -TaskPath '\' -TaskName $name -Action $task -Principal $principal -Settings $settings | Out-Null
    }
} catch {
    $_.Exception.Message | Set-Content -LiteralPath $result -Encoding UTF8
    exit 1
}
