[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$raw = [Console]::In.ReadToEnd()
$ctx = $null
try {
  if ($raw) { $ctx = $raw | ConvertFrom-Json }
} catch {
  $ctx = $null
}

$items = @()
$roots = @()
if ($ctx -and $ctx.roots) { $roots = @($ctx.roots) }

foreach ($root in $roots) {
  if (-not $root -or -not (Test-Path -LiteralPath $root -PathType Container)) { continue }
  $candidates = Get-ChildItem -LiteralPath $root -Directory -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -in @("logs-archive", "stale-logs", ".dustpan-sample-logs") }
  foreach ($dir in $candidates) {
    $sum = (Get-ChildItem -LiteralPath $dir.FullName -File -Recurse -ErrorAction SilentlyContinue |
      Measure-Object -Property Length -Sum).Sum
    if (-not $sum) { $sum = 0 }
    if ($sum -gt 0) {
      $items += [ordered]@{
        id         = "stale-log-" + ($dir.FullName.GetHashCode() -band 0x7fffffff)
        title      = "过期归档日志：" + $dir.Name
        label      = $dir.Name
        path       = $dir.FullName
        kind       = "dev-cache"
        tier       = "regenerable"
        size_bytes = [int64]$sum
        reason     = "由 sample-stale-logs 插件只读发现的归档日志目录"
        restore    = "移入回收站，需要时可从回收站还原"
      }
    }
  }
}

$payload = [ordered]@{
  api_version = "plugin-api/v1"
  items       = $items
}
$payload | ConvertTo-Json -Depth 6 -Compress
