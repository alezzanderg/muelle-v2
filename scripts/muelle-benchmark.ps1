<#
.SYNOPSIS
  Runs the dock's benchmarks through the test channel and keeps a history.

.DESCRIPTION
  Each run measures the dock (magnification frames, full recomposition),
  the menu bar (refresh, full redraw), the Start menu (open, page, search,
  close) and memory, prints a table and appends one row per measurement to
  %LOCALAPPDATA%\Muelle\rendimiento.csv, labelled with -Label. Comparing two
  labels shows what a change gained or lost.

  The dock must be listening (MUELLE_PRUEBAS=1); -Start launches it so.

.EXAMPLE
  ./scripts/muelle-benchmark.ps1 -Start -Label antes
  ./scripts/muelle-benchmark.ps1 -Label despues -Compare antes
#>
param(
    [string]$Label = (Get-Date -Format 'yyyy-MM-dd HH:mm'),
    [switch]$Start,
    # A label from earlier runs to compare against.
    [string]$Compare,
    [string]$History = (Join-Path $env:LOCALAPPDATA 'Muelle\rendimiento.csv')
)
$ErrorActionPreference = 'Stop'
$send = Join-Path $PSScriptRoot 'muelle-pruebas.ps1'

function Invoke-Probe([string]$Command, [int]$PauseMs = 300) {
    $answer = & $send $Command -PauseMs $PauseMs | Out-String
    $values = @{}
    foreach ($line in $answer -split "`r?`n") {
        if ($line -match '^([a-z0-9_]+)=(.*)$') { $values[$Matches[1]] = $Matches[2] }
    }
    $values
}

if ($Start) { & $send -Start estado | Out-Null }

$culture = [Globalization.CultureInfo]::InvariantCulture
$rows = [System.Collections.Generic.List[object]]::new()
function Add-Result([string]$Test, [hashtable]$Values) {
    foreach ($key in 'mediana_us', 'p95_us', 'max_us', 'asignaciones_por_fotograma') {
        if ($Values.ContainsKey($key)) {
            $rows.Add([pscustomobject]@{ etiqueta = $Label; prueba = $Test; medida = $key; valor = [double]::Parse($Values[$key], $culture) })
        }
    }
}

# Warm up: the first frames pay for loading fonts and icons.
Invoke-Probe 'dock medir 30' | Out-Null
Add-Result 'dock_aumento' (Invoke-Probe 'dock medir 600')
Add-Result 'dock_recomponer' (Invoke-Probe 'dock recomponer 40')
Add-Result 'barra_actualizar' (Invoke-Probe 'barra medir 300')
Add-Result 'barra_redibujo' (Invoke-Probe 'barra medir 20 redibujo' 1500)

# The Start menu, when Muelle's own is on.
$state = Invoke-Probe 'estado'
if ($state['config'] -and $state['config'] -ne 'Windows') {
    $opened = [Diagnostics.Stopwatch]::StartNew()
    Invoke-Probe 'inicio' 0 | Out-Null
    $rows.Add([pscustomobject]@{ etiqueta = $Label; prueba = 'inicio_abrir'; medida = 'ms_ida_y_vuelta'; valor = $opened.ElapsedMilliseconds })
    Start-Sleep -Milliseconds 1500
    foreach ($step in 'rueda -120', 'rueda -120', 'escribir con', 'tecla esc', 'tecla esc') {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        Invoke-Probe $step 0 | Out-Null
        $rows.Add([pscustomobject]@{ etiqueta = $Label; prueba = "inicio_$($step -replace '[^a-z]', '')"; medida = 'ms_ida_y_vuelta'; valor = $clock.ElapsedMilliseconds })
        Start-Sleep -Milliseconds 400
    }
    Invoke-Probe 'liberar' | Out-Null
}

Start-Sleep -Seconds 2
$memory = (& $send memoria -PauseMs 0 | Out-String) -split "`r?`n" | Where-Object { $_ }
$header = $memory | Where-Object { $_ -like 'evento,*' } | Select-Object -First 1
$sample = $memory | Where-Object { $_ -like 'prueba,*' } | Select-Object -Last 1
if ($header -and $sample) {
    $names = $header -split ','
    $values = $sample -split ','
    foreach ($name in 'privada_mb', 'rust_mb', 'hilos', 'handles', 'visuales_dock', 'visuales_barra') {
        $index = [array]::IndexOf($names, $name)
        if ($index -ge 0) {
            $rows.Add([pscustomobject]@{ etiqueta = $Label; prueba = 'memoria'; medida = $name; valor = [double]::Parse($values[$index], $culture) })
        }
    }
}

$rows | Export-Csv -Path $History -Append -NoTypeInformation -Encoding UTF8

if ($Compare) {
    $before = @(Import-Csv $History | Where-Object etiqueta -eq $Compare)
    $rows | ForEach-Object {
        $row = $_
        $old = $before | Where-Object { $_.prueba -eq $row.prueba -and $_.medida -eq $row.medida } | Select-Object -Last 1
        $then = if ($old) { [double]::Parse($old.valor, $culture) } else { $null }
        [pscustomobject]@{
            prueba = $row.prueba
            medida = $row.medida
            $Compare = $then
            $Label = $row.valor
            cambio = if ($then) { '{0:+0;-0;0}%' -f (100 * ($row.valor - $then) / $then) } else { '' }
        }
    } | Format-Table -AutoSize
} else {
    $rows | Format-Table prueba, medida, valor -AutoSize
}
