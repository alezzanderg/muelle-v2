<#
.SYNOPSIS
  Summarizes the dock's memory metrics (%LOCALAPPDATA%\Muelle\memoria.csv).

.DESCRIPTION
  The dock writes a row every minute (MUELLE_MEMORIA_SEGUNDOS changes it, 0
  turns it off) and at the Start menu's events. This prints, per column, the
  minimum, average, maximum and last value, the growth of the periodic
  samples per hour (a steady rise points at a leak), and the rows of each
  event.

.EXAMPLE
  ./scripts/memory-report.ps1 -Hours 24
#>
param(
    [string]$Path = (Join-Path $env:LOCALAPPDATA 'Muelle\memoria.csv'),
    # Only the last hours (0: everything).
    [double]$Hours = 0
)
$ErrorActionPreference = 'Stop'
if (-not (Test-Path $Path)) { throw "No existe ${Path}: inicia el dock y espera un minuto." }

$culture = [Globalization.CultureInfo]::InvariantCulture
$rows = @(Import-Csv $Path | ForEach-Object {
    $_ | Add-Member -NotePropertyName instante -NotePropertyValue ([datetime]::ParseExact($_.fecha, 'yyyy-MM-dd HH:mm:ss', $culture)) -PassThru
})
if ($Hours -gt 0) {
    $since = (Get-Date).AddHours(-$Hours)
    $rows = @($rows | Where-Object instante -ge $since)
}
if ($rows.Count -eq 0) { throw 'Sin muestras en ese intervalo.' }

$columns = 'privada_mb', 'ram_fisica_mb', 'rust_mb', 'hilos', 'handles', 'gdi', 'user', 'visuales_dock', 'visuales_barra', 'iconos', 'iconos_kb', 'assets_dock', 'iconos_inicio'
"Muestras: $($rows.Count), de $($rows[0].fecha) a $($rows[-1].fecha)"
''
$periodic = @($rows | Where-Object evento -eq 'periodico')
$hours = if ($periodic.Count -ge 2) { ($periodic[-1].instante - $periodic[0].instante).TotalHours } else { 0 }
$columns | ForEach-Object {
    $column = $_
    $values = @($rows | ForEach-Object { $_.$column } | Where-Object { $_ -ne '' } | ForEach-Object { [double]::Parse($_, $culture) })
    if ($values.Count -eq 0) { return }
    $stats = $values | Measure-Object -Minimum -Average -Maximum
    $growth = ''
    if ($hours -gt 0.25) {
        $first = [double]::Parse($periodic[0].$column, $culture)
        $last = [double]::Parse($periodic[-1].$column, $culture)
        $growth = '{0:+0.00;-0.00;0}' -f (($last - $first) / $hours)
    }
    [pscustomobject]@{
        columna = $column
        minimo = $stats.Minimum
        media = [math]::Round($stats.Average, 1)
        maximo = $stats.Maximum
        ultimo = $values[-1]
        'cambio/hora' = $growth
    }
} | Format-Table -AutoSize

'Eventos:'
$rows | Where-Object evento -ne 'periodico' |
    Select-Object fecha, evento, privada_mb, ram_fisica_mb, iconos, iconos_kb, iconos_inicio |
    Format-Table -AutoSize
