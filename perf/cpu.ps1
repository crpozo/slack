# CPU de un programa y de todos sus procesos hijos durante unos segundos (Windows), en JSON.
# 100 = un hilo del procesador ocupado del todo. Con -Threads, también por hilo del proceso
# que dibuja la app (Chromium les pone nombre: EncoderQueue, DecodingQueue, CrRendererMain...).
# Uso: powershell -File perf/cpu.ps1 -Root <pid> -Seconds 60 -Threads
param([int]$Root, [int]$Seconds = 60, [switch]$Threads)
$ErrorActionPreference = "SilentlyContinue"
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class Th {
  [DllImport("kernel32.dll")] static extern IntPtr OpenThread(uint a, bool i, uint id);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll")] static extern int GetThreadDescription(IntPtr h, out IntPtr s);
  [DllImport("kernel32.dll")] static extern IntPtr LocalFree(IntPtr p);
  public static string Name(uint id) {
    IntPtr h = OpenThread(0x0800, false, id); if (h == IntPtr.Zero) return "?";
    IntPtr s; GetThreadDescription(h, out s); string n = Marshal.PtrToStringUni(s);
    LocalFree(s); CloseHandle(h); return string.IsNullOrEmpty(n) ? "(sin nombre)" : n;
  }
}
"@

function Get-Tree([int]$r) {
  $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name, CommandLine
  $ids = @($r); $found = @($all | Where-Object ProcessId -eq $r)
  do {
    $next = @($all | Where-Object { $ids -contains $_.ParentProcessId -and $ids -notcontains $_.ProcessId })
    $ids += $next.ProcessId; $found += $next
  } while ($next.Count)
  $found
}
function Get-Role($p) {
  if ($p.CommandLine -match 'utility-sub-type=(\S+)') { ($Matches[1] -split '\.')[-1] }
  elseif ($p.CommandLine -match '--type=(\S+)') { $Matches[1] }
  elseif ($p.ProcessId -eq $Root) { "app" } else { "browser" }
}
function Read-Cpu($tree) {
  $cpu = @{}; $byThread = @{}
  foreach ($p in $tree) {
    $q = Get-Process -Id $p.ProcessId; if (-not $q) { continue }
    $cpu[[int]$p.ProcessId] = $q.TotalProcessorTime.TotalMilliseconds
    if ($Threads -and (Get-Role $p) -match 'renderer|gpu-process') {
      foreach ($t in $q.Threads) { $byThread["$($p.ProcessId)|$($t.Id)"] = $t.TotalProcessorTime.TotalMilliseconds }
    }
  }
  @{ cpu = $cpu; threads = $byThread }
}

$a = Read-Cpu (Get-Tree $Root)
$sw = [Diagnostics.Stopwatch]::StartNew(); $gpu = @{}; $n = 0; $speed = 0; $busy = 0
# La carga de todo el ordenador y la velocidad a la que va: sin ellas dos medidas no se comparan.
$counters = '\GPU Engine(*)\Utilization Percentage', '\Processor Information(_Total)\% Processor Performance', '\Processor Information(_Total)\% Processor Time'
while ($sw.Elapsed.TotalSeconds -lt $Seconds - 3) {
  $n++
  foreach ($c in (Get-Counter $counters).CounterSamples) {
    if ($c.Path -like '*processor performance') { $speed += $c.CookedValue; continue }
    if ($c.Path -like '*processor time') { $busy += $c.CookedValue; continue }
    if ($c.CookedValue -gt 0 -and $c.InstanceName -match 'pid_(\d+)_.*engtype_(.+)$') { $gpu["$($Matches[1])|$($Matches[2])"] += $c.CookedValue }
  }
  Start-Sleep -Seconds 4
}
while ($sw.Elapsed.TotalSeconds -lt $Seconds) { Start-Sleep -Milliseconds 20 }
$tree = Get-Tree $Root; $b = Read-Cpu $tree; $ms = $sw.Elapsed.TotalMilliseconds
$pct = { param($v) [math]::Round(100 * $v / $ms, 1) }

$processes = foreach ($p in $tree) {
  $id = [int]$p.ProcessId; if (-not $b.cpu.ContainsKey($id)) { continue }
  $engines = @{}; foreach ($k in $gpu.Keys) { if ($k -like "$id|*") { $engines[($k -split '\|')[1]] = [math]::Round($gpu[$k] / $n, 1) } }
  [pscustomobject]@{ pid = $id; role = (Get-Role $p); cpu = (& $pct ($b.cpu[$id] - [double]$a.cpu[$id])); gpu = $engines }
}
$names = @{}
foreach ($k in $b.threads.Keys) {
  $spent = $b.threads[$k] - [double]$a.threads[$k]; if ($spent -le 0) { continue }
  $id, $tid = $k -split '\|'; $role = ($processes | Where-Object pid -eq $id).role
  $names["$role/$([Th]::Name([uint32]$tid) -replace '[/\d]+$')"] += $spent
}
$top = @($names.GetEnumerator() | Sort-Object Value -Descending | Select-Object -First 24 | ForEach-Object { [pscustomobject]@{ name = $_.Key; cpu = (& $pct $_.Value) } })
[pscustomobject]@{
  speed     = [math]::Round($speed / $n)
  computer  = [math]::Round($busy / $n, 1)
  seconds   = [math]::Round($ms / 1000, 1)
  total     = [math]::Round(($processes | Measure-Object cpu -Sum).Sum, 1)
  processes = @($processes | Sort-Object cpu -Descending)
  threads   = $top
} | ConvertTo-Json -Depth 5 -Compress
