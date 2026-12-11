<#
.SYNOPSIS
  Import past Claude Code sessions into worktrail (Windows PowerShell 5.1 or later).

.DESCRIPTION
  Uploads the session transcripts Claude Code keeps on this machine to
  POST /api/v1/ingest/claude-code/transcript, so the journal entries land on the days the
  work really happened. Safe to run again: the server stores each event once.

  The token is read from the WORKTRAIL_TOKEN environment variable, or from the first line of
  standard input with -TokenStdin. It is never taken from the command line.

.EXAMPLE
  $env:WORKTRAIL_TOKEN = Read-Host "token"; .\import-sessions.ps1 -Server http://192.0.2.10:8787 -All

.EXAMPLE
  $env:WORKTRAIL_TOKEN = "wt_..."; .\import-sessions.ps1 -Server http://192.0.2.10:8787 -Project C:\work\shop-api -WithSubagents
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)][string]$Server,
  [switch]$All,
  [string]$Project = "",
  [switch]$WithSubagents,
  [switch]$Force,
  [switch]$DryRun,
  [string]$ConfigDir = "",
  [switch]$TokenStdin
)

$ErrorActionPreference = "Stop"

if ($All -and $Project) { Write-Error "-All 과 -Project 는 함께 쓸 수 없습니다."; exit 2 }
if (-not $All -and -not $Project) { Write-Error "-All 또는 -Project <폴더> 중 하나가 필요합니다."; exit 2 }

$token = $env:WORKTRAIL_TOKEN
if ($TokenStdin) { $token = [Console]::In.ReadLine() }
if ($token) { $token = $token.Trim() }
if (-not $token) { Write-Error "토큰이 없습니다. WORKTRAIL_TOKEN 환경 변수에 넣거나 -TokenStdin 으로 넘기세요."; exit 2 }

if (-not $ConfigDir) {
  if ($env:CLAUDE_CONFIG_DIR) { $ConfigDir = $env:CLAUDE_CONFIG_DIR } else { $ConfigDir = Join-Path $HOME ".claude" }
}
$projects = Join-Path $ConfigDir "projects"
if (-not (Test-Path -LiteralPath $projects -PathType Container)) { Write-Error "Claude Code 세션 기록 폴더가 없습니다: $projects"; exit 1 }

$query = "format=text"
if ($Force) { $query += "&force=1" }
if ($DryRun) { $query += "&dry_run=1" }
$url = $Server.TrimEnd("/") + "/api/v1/ingest/claude-code/transcript?" + $query
$headers = @{ Authorization = "Bearer $token" }

# The server is usually on a private address: never go through a system proxy.
$requestExtra = @{}
if ($PSVersionTable.PSVersion.Major -ge 6) { $requestExtra["NoProxy"] = $true }
else { [System.Net.WebRequest]::DefaultWebProxy = New-Object System.Net.WebProxy }

$script:files = 0; $script:imported = 0; $script:unchanged = 0; $script:skipped = 0; $script:failed = 0

function Send-Transcript([string]$file) {
  $info = Get-Item -LiteralPath $file
  if ($info.Length -eq 0) { return }
  $script:files++
  try {
    $resp = Invoke-WebRequest -Uri $url -Method Post -InFile $file -Headers $headers `
      -ContentType "application/x-ndjson" -UseBasicParsing -TimeoutSec 600 @requestExtra
    $text = $resp.Content
    if ($text -is [byte[]]) { $text = [System.Text.Encoding]::UTF8.GetString($text) }
  } catch {
    $script:failed++
    Write-Host ("실패  {0}`n    {1}" -f $file, $_.Exception.Message)
    return
  }
  $rows = 0
  foreach ($line in ($text -split "`n")) {
    $line = $line.TrimEnd("`r")
    if (-not $line -or $line.StartsWith("#")) { continue }
    $c = $line -split "`t"
    if ($c.Count -lt 9) { continue }
    $rows++
    switch ($c[1]) {
      "imported" { $script:imported++ }
      "unchanged" { $script:unchanged++ }
      default { $script:skipped++ }
    }
    Write-Host ("{0,-14} 새 이벤트 {1,-5} 중복 {2,-5} 날짜 {3,-23} {4}  ({5})" -f $c[1], $c[2], ([int]$c[3] + [int]$c[4]), $c[7], $c[8], $c[0])
  }
  if ($rows -eq 0) { $script:skipped++; Write-Host ("{0,-14} {1}" -f "기록 없음", $file) }
}

function Import-Folder([string]$folder) {
  Get-ChildItem -LiteralPath $folder -Filter "*.jsonl" -File | Sort-Object Name | ForEach-Object { Send-Transcript $_.FullName }
  if ($WithSubagents) {
    Get-ChildItem -LiteralPath $folder -Recurse -Filter "agent-*.jsonl" -File |
      Where-Object { $_.FullName -match "[\\/]subagents[\\/]" } | Sort-Object FullName |
      ForEach-Object { Send-Transcript $_.FullName }
  }
}

# The transcript folder of a project: Claude Code names it after the working folder with
# every character that is not a letter or digit replaced by "-".
function Resolve-ProjectFolder([string]$dir) {
  if (Test-Path -LiteralPath $dir -PathType Container) {
    if (Get-ChildItem -LiteralPath $dir -Filter "*.jsonl" -File | Select-Object -First 1) { return $dir }
    $dir = (Resolve-Path -LiteralPath $dir).ProviderPath
  }
  $encoded = [regex]::Replace($dir, "[^A-Za-z0-9]", "-")
  $candidate = Join-Path $projects $encoded
  if (Test-Path -LiteralPath $candidate -PathType Container) { return $candidate }
  # Fall back on what the transcripts say about their working folder.
  $needle = '"cwd":' + (ConvertTo-Json $dir -Compress)
  foreach ($folder in (Get-ChildItem -LiteralPath $projects -Directory)) {
    foreach ($f in (Get-ChildItem -LiteralPath $folder.FullName -Filter "*.jsonl" -File)) {
      if (Select-String -LiteralPath $f.FullName -SimpleMatch -Pattern $needle -List -Quiet) { return $folder.FullName }
    }
  }
  return $null
}

if ($All) {
  Get-ChildItem -LiteralPath $projects -Directory | Sort-Object Name | ForEach-Object { Import-Folder $_.FullName }
} else {
  $folder = Resolve-ProjectFolder $Project
  if (-not $folder) { Write-Error "이 프로젝트의 세션 기록 폴더를 찾지 못했습니다: $Project (찾은 곳: $projects)"; exit 1 }
  Import-Folder $folder
}

Write-Host ""
if ($DryRun) { Write-Host "(-DryRun: 서버에 저장하지 않았습니다)" }
Write-Host ("파일 {0}개 · 가져온 세션 {1}개 · 이미 있던 세션 {2}개 · 건너뜀 {3}개 · 실패 {4}개" -f $script:files, $script:imported, $script:unchanged, $script:skipped, $script:failed)
if ($script:failed -gt 0) { exit 1 }
