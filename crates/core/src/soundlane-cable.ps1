# Manages only Soundlane's devices and the four attach tasks from its legacy build.
param([string]$User, [ValidateRange(0,15)][int]$Mask, [ValidateSet('configure','uninstall')][string]$Action,
    [int]$EnginePid, [ValidateRange(0,15)][int]$RepairMask)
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

function Assert-UsbipNotShared([string]$Usbip) {
    $persistent = @(& $Usbip list --persistent 2>&1)
    if ($LASTEXITCODE -ne 0) { throw 'Windows could not check for persistent USB/IP devices.' }
    if ($persistent.Count) { throw 'The USB/IP driver is shared with one or more persistent devices.' }

    foreach ($task in Get-ScheduledTask) {
        foreach ($entry in $task.Actions) {
            if ("$($entry.Execute) $($entry.Arguments)" -notmatch '(?i)\b(?:w?usbip(?:\.exe)?|usbip2_(?:ude|filter))\b') { continue }
            if ($task.TaskPath -eq '\' -and $entry.Execute -eq $Usbip) {
                if ($task.TaskName -match '^Soundlane Virtual ([1-4])$' -and $entry.Arguments -eq "attach -r 127.0.0.1 -b 1-$($Matches[1])") { continue }
                if ($task.TaskName -eq 'USBip Detach All On Reboot Or Shutdown' -and $entry.Arguments -eq 'detach --all=closeonly') { continue }
            }
            throw "The USB/IP driver may be shared with scheduled task '$($task.TaskPath)$($task.TaskName)'."
        }
    }

    $devices = @(Get-PnpDevice -PresentOnly | Select-Object -ExpandProperty InstanceId)
    if ($devices.Count) {
        $filters = Get-PnpDeviceProperty -InstanceId $devices -KeyName DEVPKEY_Device_UpperFilters,DEVPKEY_Device_LowerFilters
        $bound = $filters | Where-Object { @($_.Data) -contains 'usbip2_filter' } | Select-Object -First 1
        if ($bound) { throw "The USB/IP filter driver is in use by device '$($bound.InstanceId)'." }
    }

    $ownedAttach = '^(?:"' + [regex]::Escape($Usbip) + '"|' + [regex]::Escape($Usbip) + ')\s+attach -r 127\.0\.0\.1 -b 1-[1-4]\s*$'
    $clients = Get-CimInstance Win32_Process -Filter "Name = 'usbip.exe' OR Name = 'wusbip.exe'"
    if ($clients | Where-Object { $_.CommandLine -notmatch $ownedAttach }) {
        throw 'Another USB/IP client is running and may be using the driver.'
    }

    $ports = @(& $Usbip port 2>&1)
    if ($LASTEXITCODE -ne 0) { throw 'Windows could not check which devices are connected through USB/IP.' }
    if (!$ports.Count) { return }
    $entries = @($ports -match '^Port \d+:')
    $addresses = @($ports -match '^\s*-> usbip://')
    if (!$entries.Count -or $entries.Count -ne $addresses.Count) { throw 'The USB/IP device list could not be verified.' }
    $foreign = @($addresses -notmatch '^\s*-> usbip://127\.0\.0\.1:3240/1-[1-4]\s*$')
    if ($foreign) { throw "Other devices are connected through USB/IP. $($foreign[0].Trim())" }
    $owner = Get-NetTCPConnection -State Listen | Where-Object {
        $_.LocalAddress -eq '127.0.0.1' -and $_.LocalPort -eq 3240 -and $_.OwningProcess -eq $EnginePid
    }
    if (!$owner -or @($addresses | Sort-Object -Unique).Count -ne $entries.Count) {
        throw 'Soundlane could not verify that all connected USB/IP devices belong to it.'
    }
}

function Get-UsbipDriverPackages {
    Get-WindowsDriver -Online | Where-Object { $_.OriginalFileName -match '(?:^|\\)usbip2_(?:ude|filter)\.inf$' }
}

function Uninstall-Usbip([string]$Usbip) {
    $appId = '{199505b0-b93d-4521-a8c7-897818e0205a}_is1'
    $entries = foreach ($root in @('HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall',
                                   'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall')) {
        $key = Join-Path $root $appId
        if (Test-Path -LiteralPath $key) { Get-ItemPropertyValue -LiteralPath $key -Name UninstallString }
    }
    if (!(Test-Path -LiteralPath $Usbip) -and !$entries -and !(Get-UsbipDriverPackages)) { return }

    try { Assert-UsbipNotShared $Usbip }
    catch { throw "USB/IP driver removal was blocked. $($_.Exception.Message)" }

    $folder = [regex]::Escape((Split-Path -Parent $Usbip))
    $registered = @($entries | Sort-Object -Unique)
    if ($registered.Count -ne 1 -or $registered[0] -notmatch ('^"(' + $folder + '\\unins\d+\.exe)"(?:\s|$)')) {
        throw 'The USB/IP uninstaller could not be verified.'
    }
    $uninstaller = $Matches[1]
    if (!(Test-Path -LiteralPath $uninstaller -PathType Leaf)) { throw 'The registered USB/IP uninstaller is missing.' }
    $process = Start-Process -FilePath $uninstaller -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait -PassThru
    if ($process.ExitCode -ne 0 -or (Test-Path -LiteralPath $Usbip) -or (Get-UsbipDriverPackages)) {
        throw "USB/IP driver removal did not complete (uninstaller exit code $($process.ExitCode))."
    }
}

try {
    $usbip = Join-Path $env:ProgramFiles 'USBip\usbip.exe'
    if ($Action -eq 'uninstall') {
        if ($Mask -ne 0) { throw 'The USB/IP driver can only be uninstalled when stopping all cables.' }
        Uninstall-Usbip $usbip
    }
    $script:inventory = @(Get-PnpDevice -ErrorAction Stop)
    for ($i = 4; $i -ge 1; $i--) {
        $legacy = if ($i -eq 1) { 'Faderust Cable' } else { "Faderust Cable $i" }
        Remove-Task $legacy
        Remove-CableDevice ('{0:0000}' -f $i) $legacy
        $bit = 1 -shl ($i - 1)
        if (!(($Mask -band $bit)) -or ($RepairMask -band $bit)) {
            $name = "Soundlane Virtual $i"
            Remove-Task $name
            Remove-CableDevice ('SL{0:0000}' -f $i) $name
        }
    }
    if ($Mask -eq 0) { exit 0 }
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
    for ($i = 1; $i -le 4; $i++) {
        if (!(($Mask -band (1 -shl ($i - 1))))) { continue }
        $name = "Soundlane Virtual $i"
        if (Get-ScheduledTask -TaskPath '\' -TaskName $name -ErrorAction SilentlyContinue) { continue }
        $task = New-ScheduledTaskAction -Execute $usbip -Argument "attach -r 127.0.0.1 -b 1-$i"
        Register-ScheduledTask -TaskPath '\' -TaskName $name -Action $task -Principal $principal -Settings $settings | Out-Null
    }
} catch {
    $_.Exception.Message | Set-Content -LiteralPath $result -Encoding UTF8
    exit 1
}
