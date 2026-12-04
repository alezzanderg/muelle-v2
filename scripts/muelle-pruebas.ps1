<#
.SYNOPSIS
  Sends commands to the dock's test channel and prints the answers.

.DESCRIPTION
  The dock listens only when started with MUELLE_PRUEBAS=1 (see
  apps/dock/src/app/probe.rs). -Start launches it that way.

.EXAMPLE
  ./scripts/muelle-pruebas.ps1 -Start
  ./scripts/muelle-pruebas.ps1 inicio 'escribir conf' 'tecla abajo' estado memoria 'tecla esc'
#>
param(
    [Parameter(Position = 0, ValueFromRemainingArguments)]
    [string[]]$Commands = @('estado'),
    # Starts the dock with the channel on (closing a running one first).
    [switch]$Start,
    [string]$Exe = (Join-Path $PSScriptRoot '..\target\debug\muelle.exe'),
    # Pause after each command, so animations and icon loads settle.
    [int]$PauseMs = 400
)
$ErrorActionPreference = 'Stop'

if ($Start) {
    if (Get-Process muelle -ErrorAction SilentlyContinue) {
        & $Exe --quit
        Start-Sleep -Seconds 3
    }
    $env:MUELLE_PRUEBAS = '1'
    Start-Process -FilePath (Resolve-Path $Exe) -WindowStyle Hidden | Out-Null
    Remove-Item Env:MUELLE_PRUEBAS
    Start-Sleep -Seconds 6
}

function Send-MuelleCommand([string]$Command) {
    $pipe = New-Object System.IO.Pipes.NamedPipeClientStream('.', 'muelle-pruebas', [System.IO.Pipes.PipeDirection]::InOut)
    try {
        $pipe.Connect(5000)
        $bytes = [Text.Encoding]::UTF8.GetBytes($Command)
        $pipe.Write($bytes, 0, $bytes.Length)
        $pipe.Flush()
        $reader = New-Object System.IO.StreamReader($pipe, [Text.Encoding]::UTF8)
        $reader.ReadToEnd()
    } finally {
        $pipe.Dispose()
    }
}

foreach ($command in $Commands) {
    "> $command"
    Send-MuelleCommand $command
    ''
    Start-Sleep -Milliseconds $PauseMs
}
