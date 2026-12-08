# Fails if anything a Windows release ships is not Authenticode-signed. release-windows.yml runs it after each
# installer is built, only when the repository variable WINDOWS_SIGNING is on.
# Checks:
#   - the installer itself, and that the updater signature (.sig) was written after it,
#   - the MCP server sidecar and every .exe/.dll staged in bundle-resources (Tauri signs these in place),
#   - when 7-Zip is on the runner, every .exe/.dll inside the installer, which covers the app itself
#     (Tauri restores the unsigned app binary in the target directory after bundling, so it can't be checked there).
param(
  [Parameter(Mandatory = $true)][string]$Installer,
  [ValidateSet('x64', 'arm64')][string]$Arch = 'x64'
)
$ErrorActionPreference = 'Stop'

$bad = New-Object System.Collections.Generic.List[string]
$checked = 0
function Test-Signed([string]$path) {
  $sig = Get-AuthenticodeSignature -LiteralPath $path
  $script:checked++
  if ($sig.Status -ne 'Valid') { $script:bad.Add("$($sig.Status): $path") }
}

if (-not (Test-Path -LiteralPath $Installer)) { throw "No installer at $Installer" }
Test-Signed $Installer
$sig = Get-AuthenticodeSignature -LiteralPath $Installer
if ($sig.Status -eq 'Valid') {
  Write-Host "Installer signed by: $($sig.SignerCertificate.Subject)"
  if ($sig.SignerCertificate.Subject -match 'O=Microsoft Corporation') { $bad.Add("Signed by Microsoft, not by us: $Installer") }
  if (-not $sig.TimeStamperCertificate) { $bad.Add("No timestamp: $Installer") }
}

# The updater signature (.sig) must be made over the signed installer, so it must be written after it.
$updaterSig = "$Installer.sig"
if (-not (Test-Path -LiteralPath $updaterSig)) { $bad.Add("Missing updater signature: $updaterSig") }
elseif ((Get-Item -LiteralPath $updaterSig).LastWriteTimeUtc -lt (Get-Item -LiteralPath $Installer).LastWriteTimeUtc) {
  $bad.Add("The updater signature is older than the installer, so it was made before Authenticode signing: $updaterSig")
}

$tauri = Join-Path $PSScriptRoot '..\src-tauri'
$triple = if ($Arch -eq 'arm64') { 'aarch64-pc-windows-msvc' } else { 'x86_64-pc-windows-msvc' }
$sidecar = Join-Path $tauri "binaries\whimbrel-mcp-server-$triple.exe"
if (Test-Path -LiteralPath $sidecar) { Test-Signed $sidecar } else { $bad.Add("Missing sidecar: $sidecar") }

$resources = Join-Path $tauri 'bundle-resources'
if (Test-Path $resources) {
  Get-ChildItem -Path $resources -Recurse -File -Include *.exe, *.dll | ForEach-Object { Test-Signed $_.FullName }
}

$sevenZip = @((Join-Path $env:ProgramFiles '7-Zip\7z.exe'), (Get-Command 7z.exe -ErrorAction SilentlyContinue).Source) |
  Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if ($sevenZip) {
  $out = Join-Path $env:RUNNER_TEMP "verify-signed-$Arch"
  if (Test-Path $out) { Remove-Item -Recurse -Force $out }
  & $sevenZip x -y "-o$out" $Installer | Out-Null
  if ($LASTEXITCODE -ne 0) { throw "7-Zip could not unpack $Installer" }
  $inner = @(Get-ChildItem -Path $out -Recurse -File -Include *.exe, *.dll)
  if ($inner.Count -eq 0) { $bad.Add("7-Zip found no .exe or .dll inside $Installer") }
  $inner | ForEach-Object { Test-Signed $_.FullName }
  Remove-Item -Recurse -Force $out
} else {
  Write-Host "::warning::7-Zip isn't on this runner, so the files inside the installer weren't checked one by one (winget install 7zip.7zip)."
}

Write-Host "Checked $checked files."
if ($bad.Count -gt 0) {
  $bad | ForEach-Object { Write-Host "::error::not signed - $_" }
  throw "$($bad.Count) shipped file(s) are not signed"
}
